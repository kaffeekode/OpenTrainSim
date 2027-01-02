//! Drawing glares over the scene, and the ghosts of lens flares over all of it.

use super::*;

/// The pipelines and the quads of the glares.
pub(super) struct Flares {
    /// Drawn in the scene, hidden by what is nearer.
    glare: wgpu::RenderPipeline,
    /// Drawn after the scene, whose depths it reads.
    ghost: wgpu::RenderPipeline,
    depth_layout: wgpu::BindGroupLayout,
    quads: wgpu::Buffer,
}

impl Flares {
    /// `samples` is the number of samples of each pixel of the scene.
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
            "flare depth",
            &[wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            }],
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("flare"),
            source: wgpu::ShaderSource::Wgsl(source(multisampled).into()),
        });
        let glare = pipeline(
            device,
            &shader,
            format,
            &[frame_layout, material_layout],
            ["vertex_glare", "fragment_glare"],
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            samples,
        );
        // The ghosts go on the finished picture, which has one sample for each pixel.
        let ghost = pipeline(
            device,
            &shader,
            format,
            &[frame_layout, material_layout, &depth_layout],
            ["vertex_ghost", "fragment_ghost"],
            None,
            1,
        );
        Self {
            glare,
            ghost,
            depth_layout,
            quads: quad_buffer(device, 64),
        }
    }

    /// Takes the quads of the frame.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, quads: &[Quad]) {
        if size_of_val(quads) as u64 > self.quads.size() {
            self.quads = quad_buffer(device, quads.len().next_power_of_two());
        }
        queue.write_buffer(&self.quads, 0, bytemuck::cast_slice(quads));
    }

    /// Draws the glares into the pass of the scene, which has the frame bound.
    pub fn draw_glares(&self, pass: &mut wgpu::RenderPass, plan: &lamp::FlarePlan) {
        pass.set_vertex_buffer(0, self.quads.slice(..));
        pass.set_pipeline(&self.glare);
        for (picture, quads) in &plan.glares {
            pass.set_bind_group(1, *picture, &[]);
            pass.draw(0..6, quads.clone());
        }
    }

    /// Draws the ghosts over `picture`, the scene whose depths are `depth`.
    pub fn draw_ghosts(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        picture: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        plan: &lamp::FlarePlan,
    ) {
        if plan.ghosts.is_empty() {
            return;
        }
        let depth = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("flare depth"),
            layout: &self.depth_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lens flare"),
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
        pass.set_pipeline(&self.ghost);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(2, &depth, &[]);
        pass.set_vertex_buffer(0, self.quads.slice(..));
        for (lens, quads) in &plan.ghosts {
            pass.set_bind_group(1, *lens, &[]);
            pass.draw(0..6, quads.clone());
        }
    }
}

fn source(multisampled: bool) -> String {
    let source = concat!(include_str!("../frame.wgsl"), include_str!("../flare.wgsl"));
    if multisampled {
        source.replace("texture_depth_2d;", "texture_depth_multisampled_2d;")
    } else {
        source.to_owned()
    }
}

fn quad_buffer(device: &wgpu::Device, quads: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("flare quads"),
        size: (quads * size_of::<Quad>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A pipeline that adds its quads to the picture.
fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    layouts: &[&wgpu::BindGroupLayout],
    [vertex, fragment]: [&str; 2],
    depth_stencil: Option<wgpu::DepthStencilState>,
    samples: u32,
) -> wgpu::RenderPipeline {
    let layouts: Vec<_> = layouts.iter().map(|layout| Some(*layout)).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("flare"),
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    let add = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vertex),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Quad>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &QUAD_ATTRIBUTES,
            })],
        },
        primitive: Default::default(),
        depth_stencil,
        multisample: multisample_state(samples),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    color: add,
                    alpha: add,
                }),
                write_mask: wgpu::ColorWrites::COLOR,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
