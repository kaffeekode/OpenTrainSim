//! The pipelines that draw smoke. It goes on the finished picture, after the antialiasing, as the
//! original draws it (spec: `particles.md`, "Drawing").

use super::{Puff, PuffLight, Smoke};
use crate::renderer::layout;

/// One for each way to light and blend, and what they draw with.
pub(crate) struct SmokePipelines {
    even: wgpu::RenderPipeline,
    glowing: wgpu::RenderPipeline,
    ball: wgpu::RenderPipeline,
    /// Without deferred mode, for those that are not intense and those that are.
    plain: [wgpu::RenderPipeline; 2],
    depth_layout: wgpu::BindGroupLayout,
    puffs: Option<wgpu::Buffer>,
}

impl SmokePipelines {
    /// `samples` is the number of samples of each pixel of the scene, whose depths are read.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        frame_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        let multisampled = samples > 1;
        let depth_layout = layout(
            device,
            "smoke depth",
            &[wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            }],
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke"),
            source: wgpu::ShaderSource::Wgsl(source(multisampled).into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke"),
            bind_group_layouts: &[
                Some(frame_layout),
                Some(material_layout),
                Some(&depth_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = |fragment, colour: wgpu::BlendFactor, intense| {
            let over = wgpu::BlendComponent {
                src_factor: colour,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<Puff>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x4, 1 => Float32, 2 => Unorm8x4, 3 => Float32x4
                        ],
                    })],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("BRIGHTNESS", if intense { 4.0 } else { 1.0 })],
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color: over,
                            alpha: over,
                        }),
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let by_alpha = wgpu::BlendFactor::SrcAlpha;
        Self {
            even: pipeline("fragment_even", by_alpha, false),
            glowing: pipeline("fragment_glowing", wgpu::BlendFactor::One, false),
            ball: pipeline("fragment_ball", by_alpha, false),
            plain: [false, true].map(|intense| pipeline("fragment_plain", by_alpha, intense)),
            depth_layout,
            puffs: None,
        }
    }

    /// Takes the squares of the frame.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, puffs: &[Puff]) {
        let needed = size_of_val(puffs) as u64;
        if needed == 0 {
            return;
        }
        let buffer = self.puffs.take().filter(|had| had.size() >= needed);
        let buffer = buffer.unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke"),
                size: needed.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        queue.write_buffer(&buffer, 0, bytemuck::cast_slice(puffs));
        self.puffs = Some(buffer);
    }

    /// Draws it over `picture`, which shows the scene whose depths are `depth`.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        [picture, depth]: [&wgpu::TextureView; 2],
        deferred: bool,
        smoke: &Smoke,
    ) {
        let Some(puffs) = self.puffs.as_ref().filter(|_| !smoke.puffs.is_empty()) else {
            return;
        };
        let depth = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smoke depth"),
            layout: &self.depth_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("smoke"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(2, &depth, &[]);
        pass.set_vertex_buffer(0, puffs.slice(..));
        for group in &smoke.groups {
            pass.set_pipeline(match group.light {
                _ if !deferred => &self.plain[usize::from(group.intense)],
                PuffLight::Even => &self.even,
                PuffLight::Glowing => &self.glowing,
                PuffLight::Ball => &self.ball,
            });
            pass.set_bind_group(1, &*group.art.0, &[]);
            pass.draw(0..6, group.puffs.clone());
        }
    }
}

fn source(multisampled: bool) -> String {
    let source = concat!(include_str!("../frame.wgsl"), include_str!("../smoke.wgsl"));
    if multisampled {
        source.replace("texture_depth_2d;", "texture_depth_multisampled_2d;")
    } else {
        source.to_owned()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shader_is_valid() {
        for multisampled in [false, true] {
            let source = super::source(multisampled);
            let module = wgpu::naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
            let mut validator = wgpu::naga::valid::Validator::new(
                wgpu::naga::valid::ValidationFlags::all(),
                wgpu::naga::valid::Capabilities::all(),
            );
            validator.validate(&module).unwrap();
        }
    }
}
