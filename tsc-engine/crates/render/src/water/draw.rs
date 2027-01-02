//! The water's pipelines, the pictures of what it mirrors, and its draws.

use glam::DVec3;

use super::{Seen, Surface, Water, Waves, in_view};
use crate::camera::{Camera, View};
use crate::renderer::{DEPTH_FORMAT, Uploader, layout, multisample_state, picture};
use crate::sky::{Behind, SkyPipelines};
use crate::texture::{self, GpuTexture};

/// What water is drawn with.
pub(crate) struct Waters {
    /// The two looks: with the sky mirrored in it, and with the fixed picture.
    mirror: wgpu::RenderPipeline,
    plain: wgpu::RenderPipeline,
    /// Only leaves its depth.
    depth: wgpu::RenderPipeline,
    /// The sky, for a picture with one sample for each pixel.
    sky: SkyPipelines,
    group_layout: wgpu::BindGroupLayout,
    waves: wgpu::Buffer,
    /// The normals of the waves.
    wave_picture: GpuTexture,
    surfaces: wgpu::Buffer,
    /// How many there are this frame, and how many of them, the first, mirror the sky.
    count: u32,
    mirrors: u32,
    /// How high the mirror with the ground in it is, if any mirrors the sky.
    height: Option<f64>,
    /// Made when there is water to see for the first time, and again for another size.
    pictures: Option<Pictures>,
}

struct Pictures {
    /// The sky in the water, and its depths, which are not used.
    sky: [wgpu::TextureView; 2],
    /// The ground and the sky, and the depths.
    ground: [wgpu::TextureView; 2],
    group: wgpu::BindGroup,
}

fn source(samples: u32) -> String {
    let source = concat!(include_str!("../frame.wgsl"), include_str!("../water.wgsl"));
    if samples > 1 {
        source.replace("texture_depth_2d;", "texture_depth_multisampled_2d;")
    } else {
        source.to_owned()
    }
}

/// Normals that all point up: still water.
const STILL: [u8; 4] = [128, 255, 128, 255];

fn surface_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water"),
        size: (count * size_of::<Surface>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Waters {
    /// Pixels across the picture of the ground and the sky in the water, at the original's level 2,
    /// however large the screen is. That of the sky alone is half as wide.
    const MIRROR: u32 = 256;

    /// `samples` is the number of samples of each pixel of the scene.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        frame_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        let image = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let group_layout = layout(
            device,
            "water",
            &[
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                image,
                image,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: samples > 1,
                },
                image,
            ],
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("water"),
            source: wgpu::ShaderSource::Wgsl(source(samples).into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("water"),
            bind_group_layouts: &[Some(frame_layout), Some(&group_layout)],
            immediate_size: 0,
        });
        // That for the depths must not have the group that reads them.
        let layout_without = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("water depth"),
            bind_group_layouts: &[Some(frame_layout)],
            immediate_size: 0,
        });
        let constants = [
            ("NEAR", f64::from(Camera::NEAR)),
            ("SAMPLES", f64::from(samples)),
        ];
        let make = |fragment: &str, leaves_depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(if leaves_depth {
                    &layout_without
                } else {
                    &layout
                }),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex_water"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<Surface>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x3,
                            4 => Float32, 5 => Float32
                        ],
                    })],
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(leaves_depth),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: multisample_state(samples),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &constants,
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: if leaves_depth {
                            wgpu::ColorWrites::empty()
                        } else {
                            wgpu::ColorWrites::COLOR
                        },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            mirror: make("fragment_mirror", false),
            plain: make("fragment_plain", false),
            depth: make("fragment_nothing", true),
            sky: SkyPipelines::new(device, format, frame_layout, 1),
            group_layout,
            waves: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("waves"),
                size: size_of::<Waves>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            wave_picture: texture::solid(device, queue, STILL),
            surfaces: surface_buffer(device, 16),
            count: 0,
            mirrors: 0,
            height: None,
            pictures: None,
        }
    }

    /// The normals of the waves: Y, up, is in the green channel.
    pub fn set_waves(&mut self, picture: GpuTexture) {
        self.wave_picture = picture;
        self.pictures = None;
    }

    pub fn waves(&self) -> GpuTexture {
        self.wave_picture.clone()
    }

    /// Has to be called when the pictures the scene is drawn to are made anew.
    pub fn forget_pictures(&mut self) {
        self.pictures = None;
    }

    /// Takes the frame's water. Whether any of it is in view.
    pub fn upload(
        &mut self,
        uploader: &Uploader,
        view: &View,
        waters: &[Water],
        time: f64,
    ) -> bool {
        let Seen {
            surfaces,
            mirrors,
            height,
        } = in_view(view, waters);
        (self.count, self.mirrors) = (surfaces.len() as u32, mirrors);
        self.height = height;
        if surfaces.is_empty() {
            return false;
        }
        if size_of_val(surfaces.as_slice()) as u64 > self.surfaces.size() {
            let room = surfaces.len().next_power_of_two();
            self.surfaces = surface_buffer(uploader.device(), room);
        }
        let queue = &uploader.queue;
        queue.write_buffer(&self.surfaces, 0, bytemuck::cast_slice(&surfaces));
        let eye: DVec3 = view.eye;
        queue.write_buffer(&self.waves, 0, bytemuck::bytes_of(&Waves::new(eye, time)));
        true
    }

    /// How high the mirror with the ground in it is. `None` if no water in view mirrors the sky.
    pub fn mirror_height(&self) -> Option<f64> {
        self.height
    }

    /// Makes the pictures for a scene with these depths, if there are none.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        scene_depth: &wgpu::TextureView,
    ) {
        if self.pictures.is_some() {
            return;
        }
        let scene = scene_depth.texture();
        let high = Self::MIRROR * scene.height() / scene.width().max(1);
        let make = |parts: u32| {
            let size = [Self::MIRROR, high].map(|side| (side / parts).max(1));
            [format, DEPTH_FORMAT].map(|format| picture(device, size.into(), format, 1))
        };
        let (ground, sky) = (make(1), make(2));
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let view = wgpu::BindingResource::TextureView;
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water"),
            layout: &self.group_layout,
            entries: &[
                entry(0, self.waves.as_entire_binding()),
                entry(1, view(&self.wave_picture.0)),
                entry(2, view(&sky[0])),
                entry(3, view(scene_depth)),
                entry(4, view(&ground[0])),
            ],
        });
        self.pictures = Some(Pictures { sky, ground, group });
    }

    /// Draws what the water mirrors: the sky alone, and with what `draw_ground` draws in front.
    /// `frame` is that of the [mirrored](super::mirrored) camera.
    pub fn draw_mirrors(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        background: wgpu::Color,
        sky: Option<Behind>,
        draw_ground: impl FnOnce(&mut wgpu::RenderPass),
    ) {
        let Some(pictures) = &self.pictures else {
            return;
        };
        let draw_sky = |pass: &mut wgpu::RenderPass| {
            if let Some(sky) = sky {
                self.sky.draw(pass, sky);
            }
        };
        draw_sky(&mut begin(encoder, &pictures.sky, frame, background));
        let mut pass = begin(encoder, &pictures.ground, frame, background);
        draw_ground(&mut pass);
        draw_sky(&mut pass);
    }

    /// Draws the water into a pass that has the frame bound and cannot change the depths.
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        let Some(pictures) = &self.pictures else {
            return;
        };
        pass.set_bind_group(1, &pictures.group, &[]);
        pass.set_vertex_buffer(0, self.surfaces.slice(..));
        for (pipeline, surfaces) in [
            (&self.mirror, 0..self.mirrors),
            (&self.plain, self.mirrors..self.count),
        ] {
            if !surfaces.is_empty() {
                pass.set_pipeline(pipeline);
                pass.draw(0..6, surfaces);
            }
        }
    }

    /// Leaves the depths of the water, so that it hides what is drawn later and lies below.
    pub fn draw_depth(&self, pass: &mut wgpu::RenderPass) {
        pass.set_vertex_buffer(0, self.surfaces.slice(..));
        pass.set_pipeline(&self.depth);
        pass.draw(0..6, 0..self.count);
    }
}

/// Starts a picture of what the water mirrors, and its depths.
fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    [colour, depth]: &[wgpu::TextureView; 2],
    frame: &wgpu::BindGroup,
    background: wgpu::Color,
) -> wgpu::RenderPass<'a> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("mirror in water"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: colour,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(background),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0.0),
                store: wgpu::StoreOp::Discard,
            }),
            stencil_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0),
                store: wgpu::StoreOp::Discard,
            }),
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_bind_group(0, frame, &[]);
    pass
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_water_shader_is_valid() {
        for samples in [1, 4] {
            let source = source(samples);
            let module = wgpu::naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            let mut validator = wgpu::naga::valid::Validator::new(
                wgpu::naga::valid::ValidationFlags::all(),
                wgpu::naga::valid::Capabilities::all(),
            );
            validator.validate(&module).unwrap();
        }
    }
}
