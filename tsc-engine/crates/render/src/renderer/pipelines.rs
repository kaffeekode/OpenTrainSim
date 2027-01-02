//! Building the render pipelines for models and ground, and the states they share.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard};

use super::*;

impl Renderer {
    /// Makes a pipeline for a solid surface.
    pub(crate) fn create_pipeline(&self, target: &Target) -> wgpu::RenderPipeline {
        let shader = self
            .device()
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(target.label),
                source: wgpu::ShaderSource::Wgsl(target.shader.into()),
            });
        let mut layouts = vec![Some(&self.frame_layout)];
        layouts.extend(target.layouts.iter().copied().map(Some));
        let layout = self
            .device()
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(target.label),
                bind_group_layouts: &layouts,
                immediate_size: 0,
            });
        self.device()
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(target.label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(target.vertex),
                    compilation_options: Default::default(),
                    buffers: target.buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                // Drawn after the models, but what lies exactly in it still shows.
                depth_stencil: Some(wgpu::DepthStencilState {
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    ..depth_state(true, Mark::SetLit)
                }),
                multisample: multisample_state(target.form.samples),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(target.fragment),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("SHARE", f64::from(u8::from(target.form.occluded)))],
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.format,
                        blend: None,
                        write_mask: if target.form.occluded {
                            wgpu::ColorWrites::ALL
                        } else {
                            wgpu::ColorWrites::COLOR
                        },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }
}

/// What all pipelines of the scene's solid surfaces are made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Form {
    /// For each pixel.
    pub samples: u32,
    /// Whether they leave in the alpha what of their colour is ambient light: see `occlusion.rs`.
    pub occluded: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            samples: 1,
            occluded: false,
        }
    }
}

/// The pipelines of models by their form and keys. What loads a model makes
/// those it needs, on its own thread: the driver may take many frames over one.
pub(crate) struct ModelPipelines {
    device: wgpu::Device,
    layout: wgpu::PipelineLayout,
    /// With what is behind the glass as well, for [`Look::WetGlass`].
    glass_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    form: RwLock<Form>,
    /// Goes up whenever all are made anew.
    generation: AtomicU32,
    made: RwLock<Made>,
}

/// How an [`Instance`] is laid out.
pub(super) const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    6 => Float32x3, 7 => Float32x3, 8 => Float32x3, 9 => Float32x3, 10 => Uint32, 15 => Uint32
];

type Made = HashMap<(Form, PipelineKey), wgpu::RenderPipeline>;

impl ModelPipelines {
    pub fn new(
        device: wgpu::Device,
        [layout, glass_layout]: [wgpu::PipelineLayout; 2],
        shader: wgpu::ShaderModule,
        format: wgpu::TextureFormat,
        form: Form,
    ) -> Self {
        Self {
            device,
            layout,
            glass_layout,
            shader,
            format,
            form: RwLock::new(form),
            // A model that was never prepared has 0.
            generation: AtomicU32::new(1),
            made: RwLock::default(),
        }
    }

    fn form(&self) -> Form {
        *self.form.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// What all of them are made of.
    pub fn shader(&self) -> &wgpu::ShaderModule {
        &self.shader
    }

    /// Those there are now, by form and key.
    pub fn made(&self) -> RwLockReadGuard<'_, Made> {
        self.made.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes the pipelines of a model that has not been through here since they were last all made
    /// anew.
    pub fn prepare_model(&self, model: &GpuModel) {
        let now = self.generation.load(Ordering::Relaxed);
        if model.prepared.load(Ordering::Relaxed) == now {
            return;
        }
        for draw in &model.draws {
            self.prepare(draw.key);
        }
        model.prepared.store(now, Ordering::Relaxed);
    }

    /// Makes the pipeline for `key` if there is none yet.
    pub fn prepare(&self, key: PipelineKey) {
        let form = self.form();
        if key.look == Look::WetGlass && key.mark == Mark::Ignore && !key.faded {
            let turns = [true, false].map(|wet| key.of_panes(wet));
            turns
                .as_flattened()
                .iter()
                .for_each(|&key| self.prepare(key));
        }
        if self.made().contains_key(&(form, key)) {
            return;
        }
        // Not locked meanwhile, so that drawing goes on.
        let pipeline = self.create(key, form);
        let mut made = self.made.write().unwrap_or_else(PoisonError::into_inner);
        made.entry((form, key)).or_insert(pipeline);
    }

    /// Makes all of them anew for this form.
    pub fn set_form(&self, form: Form) {
        *self.form.write().unwrap_or_else(PoisonError::into_inner) = form;
        let old = std::mem::take(&mut *self.made.write().unwrap_or_else(PoisonError::into_inner));
        for (_, key) in old.into_keys() {
            self.prepare(key);
        }
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    fn create(&self, key: PipelineKey, form: Form) -> wgpu::RenderPipeline {
        let samples = form.samples;
        let added = matches!(key.blend, AlphaBlend::Add | AlphaBlend::Subtract);
        // Which samples of a pixel a cut-out surface fills goes by its alpha.
        let solid = key.blend == AlphaBlend::None;
        let soft = key.cut_out && solid && samples > 1 && !key.faded;
        let (fade, blend) = match (key.faded, solid) {
            (false, _) => (0, key.blend),
            (true, true) => (1, AlphaBlend::Blend),
            (true, false) => (2, key.blend),
        };
        // What solid surfaces leave in the alpha. Nothing if they stand for more than they are, like
        // plants, are unlit, or are drawn after the original's lighting. Soft edges need the alpha
        // themselves, so those leave the blend constant, a mean.
        let glass = matches!(key.look, Look::Glass | Look::WetGlass | Look::DryGlass);
        let shares = form.occluded && solid && !key.faded && !glass;
        let unlit = matches!(key.look, Look::Unlit | Look::UnlitDecal);
        let turned = !matches!(key.shape, Shape::Mesh | Shape::Skinned);
        let occludable = !(unlit || turned || key.forward);
        let share_blend = (shares && (soft || !occludable)).then_some(wgpu::BlendState {
            color: wgpu::BlendComponent::REPLACE,
            alpha: wgpu::BlendComponent {
                src_factor: if occludable {
                    wgpu::BlendFactor::Constant
                } else {
                    wgpu::BlendFactor::Zero
                },
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
        });
        let (corners, [tangent, second_uv, more_uv, skin]) = layouts(&key);
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&format!("{key:?}")),
                layout: Some(match key.look {
                    Look::WetGlass => &self.glass_layout,
                    _ => &self.layout,
                }),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some(match key.shape {
                        Shape::Mesh => "vertex_mesh",
                        Shape::Skinned => "vertex_skinned",
                        Shape::Plant => "vertex_plant",
                        Shape::FacingCamera => "vertex_facing_camera",
                        Shape::AroundAxis => "vertex_around_axis",
                        Shape::Wire => "vertex_wire",
                    }),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(corners),
                        Some(wgpu::VertexBufferLayout {
                            array_stride: size_of::<Instance>() as u64,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &INSTANCE_ATTRIBUTES,
                        }),
                        Some(tangent),
                        Some(second_uv),
                        Some(more_uv),
                        Some(skin),
                    ],
                },
                primitive: wgpu::PrimitiveState {
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: (!key.two_sided).then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(depth_state(key.depth_write, key.mark)),
                multisample: wgpu::MultisampleState {
                    alpha_to_coverage_enabled: soft,
                    ..multisample_state(samples)
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(match key.look {
                        Look::Lit => "fragment_lit",
                        Look::Unlit => "fragment_unlit",
                        Look::UnlitDecal => "fragment_unlit_decal",
                        Look::LightMapped => "fragment_light_mapped",
                        Look::Glossy => "fragment_glossy",
                        Look::Bumped => "fragment_bumped",
                        Look::Glass => "fragment_glass",
                        Look::WetGlass => "fragment_wet_glass",
                        Look::DryGlass if key.mark == Mark::CountPanes => "fragment_no_glass",
                        Look::DryGlass => "fragment_dry_glass",
                        Look::Wire => "fragment_wire",
                        Look::Palettes => "fragment_palettes",
                        Look::Stages => "fragment_stages",
                        Look::Tunnel => "fragment_tunnel",
                    }),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        // What is added to or taken from the picture fades out instead of
                        // turning the colour of the fog.
                        constants: &[
                            ("FOG_TO_BLACK", f64::from(u8::from(added))),
                            ("CUT_OUT", f64::from(u8::from(key.cut_out))),
                            ("SOFT", f64::from(u8::from(soft))),
                            ("PASS", f64::from(key.pass)),
                            ("FADE", f64::from(fade)),
                            ("FORWARD", f64::from(u8::from(key.forward))),
                            (
                                "SHARE",
                                f64::from(u8::from(shares && share_blend.is_none())),
                            ),
                        ],
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.format,
                        blend: share_blend.or(blend_state(blend)),
                        write_mask: match key.mark {
                            Mark::CountPanes => wgpu::ColorWrites::empty(),
                            _ if shares => wgpu::ColorWrites::ALL,
                            _ => wgpu::ColorWrites::COLOR,
                        },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }
}

pub(super) fn blend_state(blend: AlphaBlend) -> Option<wgpu::BlendState> {
    use wgpu::{BlendFactor, BlendOperation};
    let (src_factor, dst_factor, operation) = match blend {
        AlphaBlend::None => return None,
        AlphaBlend::Blend => (
            BlendFactor::SrcAlpha,
            BlendFactor::OneMinusSrcAlpha,
            BlendOperation::Add,
        ),
        AlphaBlend::Add => (BlendFactor::SrcAlpha, BlendFactor::One, BlendOperation::Add),
        AlphaBlend::Subtract => (
            BlendFactor::SrcAlpha,
            BlendFactor::One,
            BlendOperation::ReverseSubtract,
        ),
    };
    let component = wgpu::BlendComponent {
        src_factor,
        dst_factor,
        operation,
    };
    Some(wgpu::BlendState {
        color: component,
        alpha: component,
    })
}

/// Where the mark for unlit surfaces is `UNLIT_MARK`, the surface is one.
fn stencil_state(mark: Mark) -> wgpu::StencilState {
    use wgpu::{CompareFunction, StencilOperation};
    let (compare, pass_op) = match mark {
        Mark::Ignore => return Default::default(),
        Mark::SetLit => (CompareFunction::Always, StencilOperation::Zero),
        Mark::SetUnlit => (CompareFunction::Always, StencilOperation::Replace),
        Mark::OnlyOnLit => (CompareFunction::NotEqual, StencilOperation::Keep),
        Mark::OnlyOnUnlit => (CompareFunction::Equal, StencilOperation::Keep),
        Mark::CountPanes => (CompareFunction::Always, StencilOperation::IncrementClamp),
        Mark::LastPane => (CompareFunction::Equal, StencilOperation::Keep),
    };
    let counts = matches!(mark, Mark::CountPanes | Mark::LastPane);
    let face = wgpu::StencilFaceState {
        compare,
        pass_op,
        // One pane less is to come, until the last finds 1.
        fail_op: match mark {
            Mark::LastPane => StencilOperation::DecrementClamp,
            _ => StencilOperation::Keep,
        },
        ..Default::default()
    };
    let bits = if counts {
        !UNLIT_MARK & 0xff
    } else {
        UNLIT_MARK
    };
    wgpu::StencilState {
        front: face,
        back: face,
        read_mask: bits,
        write_mask: bits,
    }
}

pub(super) fn depth_state(write: bool, mark: Mark) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
        stencil: stencil_state(mark),
        bias: Default::default(),
    }
}

pub(crate) fn multisample_state(samples: u32) -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: samples,
        ..Default::default()
    }
}

pub(crate) fn layout(
    device: &wgpu::Device,
    label: &str,
    bindings: &[wgpu::BindingType],
) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = (0..)
        .zip(bindings)
        .map(|(binding, &ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}
