//! Ambient occlusion: surfaces near each other keep some of the ambient light off.
//! Spec: `tsc-spec/specs/ambient-occlusion.md`.
//!
//! There is no G-buffer to take it from. Solid surfaces leave the part of their colour that is ambient
//! light in the alpha channel of the scene, and once they are all drawn that part is darkened, at each
//! sample. With the setting off nothing of this is done.

use bytemuck::{Pod, Zeroable};

use super::*;

/// The game's setting `SSAOEnabled`: what of the ambient light surfaces keep off each other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AmbientOcclusion {
    /// Nothing, as the game starts out.
    #[default]
    Off,
    /// Only in sharp corners.
    Low,
    /// Also in shallow corners, less with distance.
    Medium,
    /// Also in shallow corners, at any distance.
    High,
}

impl AmbientOcclusion {
    /// The levels in the order of the game's numbers. The names are ours.
    pub const LEVELS: [(&'static str, Self); 4] = [
        ("Off", Self::Off),
        ("Low", Self::Low),
        ("Medium", Self::Medium),
        ("High", Self::High),
    ];

    /// The level with this number, or the last one.
    pub fn of_level(level: usize) -> Self {
        Self::LEVELS[level.min(Self::LEVELS.len() - 1)].1
    }

    /// How directly something has to be in front of a surface to count, and how much that rises
    /// from 10 to 110 m.
    fn bias(self) -> [f32; 2] {
        match self {
            Self::Off | Self::Low => [0.5, 0.0],
            Self::Medium => [0.25, 1.25],
            Self::High => [0.25, 0.0],
        }
    }
}

const DEPTHS: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// What is kept off, and the depth.
const KEPT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// `Look` of `occlusion.wgsl`.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct LookUniform {
    half_view: [f32; 2],
    near: f32,
    bias: f32,
    bias_rise: f32,
    padding: [f32; 3],
}

/// The passes, for a scene with a number of samples for each pixel.
pub(super) struct Occlusion {
    level: AmbientOcclusion,
    layout: wgpu::BindGroupLayout,
    look: wgpu::Buffer,
    nothing: wgpu::TextureView,
    /// What each pass but the last two is drawn with, in order.
    steps: [wgpu::RenderPipeline; 3],
    /// What puts the result on the scene, in order.
    on_scene: [wgpu::RenderPipeline; 2],
    pictures: Option<Pictures>,
}

struct Pictures {
    /// What each of the steps draws to, and with what.
    steps: [(wgpu::TextureView, wgpu::BindGroup); 3],
    on_scene: wgpu::BindGroup,
}

fn source(samples: u32) -> String {
    let source = include_str!("../occlusion.wgsl");
    if samples > 1 {
        source.replace("texture_depth_2d", "texture_depth_multisampled_2d")
    } else {
        source.to_owned()
    }
}

/// What the two pipelines for the scene do with its alpha and its colour.
fn on_scene(format: wgpu::TextureFormat) -> [(&'static str, wgpu::ColorTargetState); 2] {
    use wgpu::{BlendFactor, BlendOperation::Add, ColorWrites};
    let blend = |src_factor, dst_factor| wgpu::BlendComponent {
        src_factor,
        dst_factor,
        operation: Add,
    };
    let multiplied = wgpu::BlendState {
        color: blend(BlendFactor::Zero, BlendFactor::One),
        alpha: blend(BlendFactor::Zero, BlendFactor::SrcAlpha),
    };
    let taken = wgpu::BlendState {
        color: blend(BlendFactor::Zero, BlendFactor::OneMinusDstAlpha),
        alpha: blend(BlendFactor::One, BlendFactor::Zero),
    };
    [
        ("fragment_keep", multiplied, ColorWrites::ALPHA),
        ("fragment_take", taken, ColorWrites::ALL),
    ]
    .map(|(fragment, blend, write_mask)| {
        let target = wgpu::ColorTargetState {
            format,
            blend: Some(blend),
            write_mask,
        };
        (fragment, target)
    })
}

impl Occlusion {
    /// `None` if it is off.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        level: AmbientOcclusion,
        samples: u32,
    ) -> Option<Self> {
        if level == AmbientOcclusion::Off {
            return None;
        }
        let texture = |sample_type, multisampled| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let numbers = wgpu::TextureSampleType::Float { filterable: false };
        let layout = layout(
            device,
            "occlusion",
            &[
                uniform,
                texture(wgpu::TextureSampleType::Depth, samples > 1),
                texture(numbers, false),
            ],
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("occlusion"),
            source: wgpu::ShaderSource::Wgsl(source(samples).into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("occlusion"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |fragment, target: wgpu::ColorTargetState, in_scene: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex_screen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: in_scene.then(|| wgpu::DepthStencilState {
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    ..depth_state(false, Mark::Ignore)
                }),
                multisample: multisample_state(if in_scene { samples } else { 1 }),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(target)],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let steps = [
            ("fragment_depths", DEPTHS),
            ("fragment_occlusion", KEPT),
            ("fragment_smooth", KEPT),
        ];
        Some(Self {
            level,
            look: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("occlusion"),
                size: size_of::<LookUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            nothing: picture(device, (1, 1), DEPTHS, 1),
            steps: steps.map(|(fragment, format)| pipeline(fragment, format.into(), false)),
            on_scene: on_scene(format).map(|(fragment, target)| pipeline(fragment, target, true)),
            layout,
            pictures: None,
        })
    }

    /// Makes the pictures anew when they are next needed.
    pub fn forget_pictures(&mut self) {
        self.pictures = None;
    }

    /// Gets ready for a frame shown at `size` whose depths are `depths`.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        depths: &wgpu::TextureView,
        fov: f32,
    ) {
        let across = (fov / 2.0).tan();
        let [bias, bias_rise] = self.level.bias();
        let look = LookUniform {
            half_view: [across, across * size.1 as f32 / size.0 as f32],
            near: Camera::NEAR,
            bias,
            bias_rise,
            padding: [0.0; 3],
        };
        queue.write_buffer(&self.look, 0, bytemuck::bytes_of(&look));
        if self.pictures.is_some() {
            return;
        }
        // Half of what is shown, also where the scene is drawn larger.
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let [small, rough, smooth] = [DEPTHS, KEPT, KEPT].map(|of| picture(device, half, of, 1));
        let bind = |before: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("occlusion"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.look.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(depths),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(before),
                    },
                ],
            })
        };
        let groups = [bind(&self.nothing), bind(&small), bind(&rough)];
        let on_scene = bind(&smooth);
        let [first, second, third] = groups;
        self.pictures = Some(Pictures {
            steps: [(small, first), (rough, second), (smooth, third)],
            on_scene,
        });
    }

    /// Works out what is kept off, from the depths as they are by now.
    pub fn work_out(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(pictures) = &self.pictures else {
            return;
        };
        for (pipeline, (to, group)) in self.steps.iter().zip(&pictures.steps) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("occlusion"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: to,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Darkens the scene, in a pass over it that only reads the depths.
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        let Some(pictures) = &self.pictures else {
            return;
        };
        pass.set_bind_group(0, &pictures.on_scene, &[]);
        for pipeline in &self.on_scene {
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_the_games() {
        assert_eq!(AmbientOcclusion::default(), AmbientOcclusion::of_level(0));
        let bias = |level| AmbientOcclusion::of_level(level).bias();
        assert_eq!(bias(1), [0.5, 0.0]);
        assert_eq!(bias(2), [0.25, 1.25]);
        assert_eq!(bias(3), [0.25, 0.0]);
        assert_eq!(bias(9), bias(3));
    }

    #[test]
    fn the_shader_is_valid() {
        for samples in [1, 4] {
            let module = wgpu::naga::front::wgsl::parse_str(&source(samples)).unwrap();
            let mut validator = wgpu::naga::valid::Validator::new(
                wgpu::naga::valid::ValidationFlags::all(),
                wgpu::naga::valid::Capabilities::empty(),
            );
            validator.validate(&module).unwrap();
        }
    }
}
