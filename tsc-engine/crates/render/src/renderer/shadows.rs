//! The maps of what the sun reaches: what is drawn into them, and how.

mod casters;

use super::*;
use crate::model::{Cast, CastShape, CastTest};
use crate::shadow::{self, MOST_PARTS, ShadowLevel};
pub(super) use casters::{Casters, casters};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The calls for each map. They share the instances and the bones of the frame.
pub(super) type CastCalls<'a> = [Vec<Call<'a>>; MOST_PARTS];

/// The maps of one level.
struct Maps {
    level: ShadowLevel,
    /// All of them, for the shaders.
    all: wgpu::TextureView,
    each: Vec<wgpu::TextureView>,
    /// The frame as the light sees it, for each map.
    uniforms: Vec<wgpu::Buffer>,
    groups: Vec<wgpu::BindGroup>,
    pipelines: HashMap<Cast, wgpu::RenderPipeline>,
    ground: wgpu::RenderPipeline,
}

/// The shadows of the sun or the moon.
pub(super) struct Shadows {
    maps: Option<Maps>,
    /// In place of the maps where there are none.
    nothing: wgpu::TextureView,
    sampler: wgpu::Sampler,
    /// The way to the light they were last drawn by.
    towards: Option<Vec3>,
}

/// Square pictures of depths. The first view is of all, the others of one each.
fn pictures(
    device: &wgpu::Device,
    pixels: u32,
    count: u32,
) -> (wgpu::TextureView, Vec<wgpu::TextureView>) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shadow maps"),
        size: wgpu::Extent3d {
            width: pixels,
            height: pixels,
            depth_or_array_layers: count,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = |dimension, first, layers| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(dimension),
            base_array_layer: first,
            array_layer_count: Some(layers),
            ..Default::default()
        })
    };
    (
        view(wgpu::TextureViewDimension::D2Array, 0, count),
        (0..count)
            .map(|layer| view(wgpu::TextureViewDimension::D2, layer, 1))
            .collect(),
    )
}

/// What a frame that has no shadows is bound with.
pub(super) fn no_shadows(device: &wgpu::Device) -> (wgpu::TextureView, wgpu::Sampler) {
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("shadow maps"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });
    (pictures(device, 1, 1).0, sampler)
}

/// How everything is drawn into the maps.
fn depth_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::Less),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// A pipeline that only writes depths.
pub(crate) fn cast_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    [vertex, fragment]: [Option<&str>; 2],
    constants: &[(&str, f64)],
    groups: &[Option<&wgpu::BindGroupLayout>],
    buffers: &[Option<wgpu::VertexBufferLayout>],
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: vertex,
            compilation_options: Default::default(),
            buffers,
        },
        // Both sides, as the walls of a cab are often only there from the inside.
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(depth_state()),
        multisample: Default::default(),
        fragment: fragment.map(|entry| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn model_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    [frame, material]: [&wgpu::BindGroupLayout; 2],
    cast: Cast,
) -> wgpu::RenderPipeline {
    let vertex = match cast.shape {
        CastShape::Mesh => "cast_mesh",
        CastShape::Skinned => "cast_skinned",
        CastShape::Facing => "cast_facing",
    };
    // Without a test there is nothing to run for a pixel, which is a lot faster.
    let groups = [Some(frame), Some(material)];
    let (fragment, test, groups) = match cast.test {
        CastTest::All => (None, 0.0, &groups[..1]),
        CastTest::Material => (Some("fragment_cast"), 1.0, &groups[..]),
        CastTest::Half => (Some("fragment_cast"), 2.0, &groups[..]),
    };
    let (corners, [tangent, second_uv, more_uv, skin]) = layouts(&cast.mesh_key());
    let instances = wgpu::VertexBufferLayout {
        array_stride: size_of::<Instance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    };
    cast_pipeline(
        device,
        &format!("{cast:?}"),
        shader,
        [Some(vertex), fragment],
        &[("CAST_TEST", test)],
        groups,
        &[
            Some(corners),
            Some(instances),
            Some(tangent),
            Some(second_uv),
            Some(more_uv),
            Some(skin),
        ],
    )
}

impl Maps {
    fn new(uploader: &Uploader, frame_layout: &wgpu::BindGroupLayout, level: ShadowLevel) -> Self {
        let device = uploader.device();
        let (all, each) = pictures(device, level.pixels, level.parts() as u32);
        let uniforms = each.iter().map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("the light's frame"),
                size: size_of::<FrameUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let shader = uploader.pipelines.shader();
        let layouts = [frame_layout, &uploader.material_layout];
        let shapes = [CastShape::Mesh, CastShape::Skinned, CastShape::Facing];
        let tests = [CastTest::All, CastTest::Material, CastTest::Half];
        let casts = shapes
            .iter()
            .flat_map(|&shape| tests.map(|test| Cast { shape, test }));
        Self {
            level,
            all,
            uniforms: uniforms.collect(),
            each,
            groups: Vec::new(),
            pipelines: casts
                .map(|cast| (cast, model_pipeline(device, shader, layouts, cast)))
                .collect(),
            ground: crate::ground::cast_pipeline(device, frame_layout),
        }
    }
}

impl Shadows {
    /// None at all, until a level is [set](Self::set_level).
    pub fn new(device: &wgpu::Device) -> Self {
        let (nothing, sampler) = no_shadows(device);
        Self {
            maps: None,
            nothing,
            sampler,
            towards: None,
        }
    }

    /// Returns whether that changed anything, so that the frame has to be bound anew.
    pub fn set_level(
        &mut self,
        uploader: &Uploader,
        frame_layout: &wgpu::BindGroupLayout,
        level: Option<ShadowLevel>,
    ) -> bool {
        if self.maps.as_ref().map(|maps| maps.level) == level {
            return false;
        }
        self.maps = level.map(|level| Maps::new(uploader, frame_layout, level));
        true
    }

    /// What the scene is drawn with.
    pub fn bound(&self) -> (&wgpu::TextureView, &wgpu::Sampler) {
        let all = self.maps.as_ref().map_or(&self.nothing, |maps| &maps.all);
        (all, &self.sampler)
    }

    /// Binds the frames of the light, with what makes a group of a uniform and the maps in it.
    pub fn bind(
        &mut self,
        group: impl Fn(&wgpu::Buffer, (&wgpu::TextureView, &wgpu::Sampler)) -> wgpu::BindGroup,
    ) {
        if let Some(maps) = &mut self.maps {
            let none = (&self.nothing, &self.sampler);
            let groups = maps.uniforms.iter().map(|uniform| group(uniform, none));
            maps.groups = groups.collect();
        }
    }

    /// What the maps of the next frame cover. `None` if nothing throws a shadow in it.
    pub fn cover(
        &mut self,
        view: &View,
        surroundings: &Environment,
        inside: bool,
    ) -> Option<shadow::Cast> {
        let light = &surroundings.light;
        // Without deferred mode the game has none.
        let lit = surroundings.fill.is_none() && light.colour.iter().any(|&part| part > 0.0);
        let maps = self.maps.as_ref().filter(|_| lit)?;
        let towards = shadow::settled(self.towards, light.towards);
        self.towards = Some(towards);
        Some(shadow::Cast::new(&maps.level, view, towards, inside))
    }

    /// Draws the maps. `frame` is the one of the scene, and `ground` draws the ground with a bind
    /// group and a pipeline that are set, where a sphere relative to the camera is in the map.
    pub fn draw(
        &self,
        renderer: &Renderer,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameUniform,
        cover: &shadow::Cast,
        calls: &CastCalls,
        (ground, time): (Option<&PlacedGround>, f64),
    ) {
        let Some(maps) = &self.maps else { return };
        let [across, up] = cover.sides().map(|side| side.extend(0.0).to_array());
        // The lamps and what comes after them are for the scene only.
        const USED: usize = std::mem::offset_of!(FrameUniform, lamps);
        for (part, calls) in calls.iter().enumerate().take(cover.count()) {
            let uniform = FrameUniform {
                view_projection: cover.matrix(part),
                camera_right: across,
                camera_up: up,
                ..*frame
            };
            let bytes = &bytemuck::bytes_of(&uniform)[..USED];
            renderer
                .queue()
                .write_buffer(&maps.uniforms[part], 0, bytes);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow map"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &maps.each[part],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &maps.groups[part], &[]);
            self.draw_calls(maps, renderer, &mut pass, calls, time);
            if let Some(ground) = ground {
                pass.set_pipeline(&maps.ground);
                ground.cast(&mut pass, |centre, radius| {
                    cover.reached(centre, radius) >> part & 1 == 1
                });
            }
        }
    }

    fn draw_calls(
        &self,
        maps: &Maps,
        renderer: &Renderer,
        pass: &mut wgpu::RenderPass,
        calls: &[Call],
        time: f64,
    ) {
        let mut cast_set = None;
        let mut mesh_set: Option<(&Mesh, CastShape)> = None;
        let mut copies_set: Option<&wgpu::Buffer> = None;
        for call in calls {
            let draw = call.draw;
            let Some(cast) = draw.cast else { continue };
            let Some(material) = &call.model.materials[draw.material] else {
                continue;
            };
            if cast_set != Some(cast) {
                pass.set_pipeline(&maps.pipelines[&cast]);
                cast_set = Some(cast);
            }
            if cast.test != CastTest::All {
                pass.set_bind_group(1, material.at(time), &[]);
            }
            let mesh = &*call.model.mesh;
            if !mesh_set.is_some_and(|(set, of)| std::ptr::eq(set, mesh) && of == cast.shape) {
                mesh.set(pass, &cast.mesh_key(), &renderer.uploader.nothing);
                mesh_set = Some((mesh, cast.shape));
            }
            let copies = call.still.unwrap_or(&renderer.instances);
            if copies_set != Some(copies) {
                pass.set_vertex_buffer(INSTANCE_SLOT as u32, copies.slice(..));
                copies_set = Some(copies);
            }
            let range = draw.range;
            let indices = range.first_index..range.first_index + range.index_count;
            pass.draw_indexed(indices, range.base_vertex, call.instances.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shaders_that_use_the_maps_are_valid() {
        macro_rules! with_frame {
            ($($file:literal),*) => {
                [$(($file, concat!(include_str!("../frame.wgsl"), include_str!($file)))),*]
            };
        }
        let sources = with_frame!(
            "../model.wgsl",
            "../ground.wgsl",
            "../flora.wgsl",
            "../water.wgsl",
            "../smoke.wgsl",
            "../flare.wgsl"
        );
        for (file, source) in sources {
            let module = wgpu::naga::front::wgsl::parse_str(source)
                .unwrap_or_else(|error| panic!("{file}: {}", error.emit_to_string(source)));
            let mut validator = wgpu::naga::valid::Validator::new(
                wgpu::naga::valid::ValidationFlags::all(),
                wgpu::naga::valid::Capabilities::all(),
            );
            if let Err(error) = validator.validate(&module) {
                panic!("{file}: {}", error.emit_to_string(source));
            }
        }
    }
}
