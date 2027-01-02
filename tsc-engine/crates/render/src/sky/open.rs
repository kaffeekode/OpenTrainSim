//! The open sky on the GPU: its light, the stars, the sun and the moon, the picture of its clouds, and
//! the sun's ghosts in the lens.

use atmosphere::SkyTerms;
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat3, Vec2, Vec3, Vec4};

use crate::camera::View;
use crate::renderer::{DEPTH_FORMAT, Uploader, layout, multisample_state};

/// A sky worked out from the sun and the air (spec: `tsc-spec/specs/silverlining-sky.md`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenSky {
    pub terms: SkyTerms,
    /// The colours of the sun's disc and of the moon's, and how strong the glow round the sun is.
    pub sun: [f32; 3],
    pub glow: f32,
    pub moon: [f32; 3],
    /// Whether the moon grows, so that its right is the lit side.
    pub waxing: bool,
    /// From directions among the stars, if any can be seen.
    pub stars: Option<Mat3>,
    /// The planets, among the stars.
    pub planets: [Star; PLANETS],
    /// How far into the sky the fog reaches, 0 to 1.
    pub fog_amount: f32,
}

const PLANETS: usize = 5;

/// A point of light.
#[derive(Debug, Clone, Copy, PartialEq, Default, Pod, Zeroable)]
#[repr(C)]
pub struct Star {
    /// Towards it: x to the spring point, z to the pole.
    pub towards: [f32; 3],
    pub colour: [f32; 3],
}

/// The pictures of an open sky.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenSkyArt {
    pub glow: assets::Texture,
    pub sun: assets::Texture,
    pub moon: assets::Texture,
    /// The ghosts of the lens.
    pub lens: assets::Texture,
    pub stars: Vec<Star>,
}

/// `OpenSky` in `terms.wgsl`.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Uniform {
    to_sun_low: Vec4,
    to_moon_thinned: Vec4,
    sun_overcast: Vec4,
    moon_day: Vec4,
    perez: [Vec4; 5],
    sun_scale: Vec4,
    moon_scale: Vec4,
    hosek: [Vec4; 9],
    radiances: Vec4,
    night: Vec4,
    sun_disc_glow: Vec4,
    moon_disc_fog: Vec4,
    moon_right: Vec4,
    stars: [Vec4; 3],
    flare: Vec4,
}

/// The numbers of x, y and z side by side.
fn turned<const N: usize>(channels: [[f64; N]; 3]) -> [Vec4; N] {
    std::array::from_fn(|i| Vec3::from(channels.map(|of| of[i] as f32)).extend(0.0))
}

impl Uniform {
    fn new(sky: &OpenSky, flare: Vec4) -> Self {
        let terms = &sky.terms;
        let wide = |vector: DVec3, last: f64| vector.as_vec3().extend(last as f32);
        let to_moon = terms.to_moon.as_vec3();
        // The side of the moon that faces the sun.
        let lit = terms.to_sun.as_vec3().reject_from(to_moon);
        let right = if sky.waxing { lit } else { -lit };
        let stars = sky.stars.unwrap_or_default();
        Self {
            to_sun_low: wide(terms.to_sun, terms.low),
            to_moon_thinned: wide(terms.to_moon, terms.thinned),
            sun_overcast: wide(terms.sun.colour.extend(terms.sun.light), terms.overcast),
            moon_day: wide(terms.moon.colour.extend(terms.moon.light), terms.day),
            perez: turned(terms.perez),
            sun_scale: wide(terms.sun_scale, 0.0),
            moon_scale: wide(terms.moon_scale, 0.0),
            hosek: turned(terms.hosek),
            radiances: wide(terms.radiances, 0.0),
            night: wide(terms.night, 0.0),
            sun_disc_glow: Vec3::from(sky.sun).extend(sky.glow),
            moon_disc_fog: Vec3::from(sky.moon).extend(sky.fog_amount),
            moon_right: right.normalize_or(Vec3::X).extend(0.0),
            stars: [stars.x_axis, stars.y_axis, stars.z_axis].map(|axis| axis.extend(0.0)),
            flare,
        }
    }
}

/// How many pictures there are: the glow, the sun and the moon.
const DISCS: usize = 3;
const MOON: u32 = 2;

/// What an open sky is drawn from.
pub(crate) struct OpenSkyParts {
    uniform: wgpu::Buffer,
    discs: [wgpu::BindGroup; DISCS],
    lens: wgpu::BindGroup,
    stars: wgpu::Buffer,
    /// Without the planets, which come last.
    star_count: u32,
}

impl OpenSkyParts {
    /// `None` if the GPU cannot take the pictures.
    pub fn new(uploader: &Uploader, skies: &Backdrops, art: &OpenSkyArt) -> Option<Self> {
        let device = uploader.device();
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("open sky"),
            size: size_of::<Uniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = |picture: &assets::Texture| {
            let picture = uploader.texture(picture)?;
            Some(group(device, &skies.layout, &uniform, &picture.0))
        };
        let discs = [bind(&art.glow)?, bind(&art.sun)?, bind(&art.moon)?];
        let lens = bind(&art.lens)?;
        let mut stars = art.stars.clone();
        let star_count = stars.len() as u32;
        stars.extend([Star::default(); PLANETS]);
        let usage = wgpu::BufferUsages::VERTEX;
        let stars = uploader.buffer("stars", bytemuck::cast_slice(&stars), usage)?;
        Some(Self {
            uniform,
            discs,
            lens,
            stars,
            star_count,
        })
    }

    /// Takes the sky of the next frame. Says whether the sun makes ghosts in the lens.
    pub fn upload(&self, queue: &wgpu::Queue, sky: &OpenSky, view: &View) -> bool {
        let flare = flare(sky, view);
        let uniform = Uniform::new(sky, flare.unwrap_or_default());
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let last = u64::from(self.star_count) * size_of::<Star>() as u64;
        queue.write_buffer(&self.stars, last, bytemuck::cast_slice(&sky.planets));
        flare.is_some()
    }

    /// The group with the sky itself, for the clouds.
    pub fn group(&self) -> &wgpu::BindGroup {
        &self.discs[0]
    }

    /// A group with the sky and `picture`.
    pub fn bind(
        &self,
        device: &wgpu::Device,
        skies: &Backdrops,
        picture: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        group(device, &skies.layout, &self.uniform, picture)
    }
}

/// Where the sun is on the screen, and the shape of the screen. `None` if it makes no ghosts.
fn flare(sky: &OpenSky, view: &View) -> Option<Vec4> {
    let sun = sky.terms.to_sun.as_vec3();
    let clip = view.matrix * sun.extend(1.0);
    let at = Vec2::new(clip.x, clip.y) / clip.w;
    let seen = sun.y > 0.0 && clip.w > 0.0 && at.abs().max_element() <= 1.0;
    seen.then(|| Vec4::new(at.x, at.y, 0.0, view.aspect))
}

fn group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    picture: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("open sky"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(picture),
            },
        ],
    })
}

/// The pipelines of the open sky.
pub(crate) struct Backdrops {
    layout: wgpu::BindGroupLayout,
    sky: wgpu::RenderPipeline,
    disc: wgpu::RenderPipeline,
    star: wgpu::RenderPipeline,
    clouds: wgpu::RenderPipeline,
    ghost: wgpu::RenderPipeline,
    lens_layout: wgpu::BindGroupLayout,
}

fn source() -> &'static str {
    concat!(
        include_str!("../frame.wgsl"),
        include_str!("terms.wgsl"),
        include_str!("open.wgsl")
    )
}

fn lens_source(multisampled: bool) -> String {
    let source = concat!(
        include_str!("../frame.wgsl"),
        include_str!("terms.wgsl"),
        include_str!("lens.wgsl")
    );
    if multisampled {
        source.replace("texture_depth_2d;", "texture_depth_multisampled_2d;")
    } else {
        source.to_owned()
    }
}

/// Adds its own colour times `by` to what is there times `kept`.
const fn added(by: wgpu::BlendFactor, kept: wgpu::BlendFactor) -> wgpu::BlendState {
    let part = wgpu::BlendComponent {
        src_factor: by,
        dst_factor: kept,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: part,
        alpha: part,
    }
}

impl Backdrops {
    /// `samples` is the number of samples of each pixel of the scene.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        frame_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        use wgpu::BlendFactor::{One, OneMinusSrc, OneMinusSrcAlpha, Src};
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
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let group_layout = layout(device, "open sky", &[uniform, texture(float, false)]);
        let depth = texture(wgpu::TextureSampleType::Depth, samples > 1);
        let lens_layout = layout(device, "lens", &[depth, texture(float, false)]);
        let module = |source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("open sky"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let (shader, lens) = (module(source()), module(&lens_source(samples > 1)));
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
        let stars = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Star>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        let make = |name: &str, blend| {
            let ghost = name == "ghost";
            let layouts = [Some(frame_layout), Some(&group_layout), Some(&lens_layout)];
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: &layouts[..if ghost { 3 } else { 2 }],
                immediate_size: 0,
            });
            let shader = if ghost { &lens } else { &shader };
            let star = name == "star";
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(&format!("vertex_{name}")),
                    compilation_options: Default::default(),
                    buffers: if star { &stars } else { &[] },
                },
                primitive: wgpu::PrimitiveState {
                    topology: if star {
                        wgpu::PrimitiveTopology::PointList
                    } else {
                        wgpu::PrimitiveTopology::TriangleList
                    },
                    ..Default::default()
                },
                // Behind everything; the ghosts go on the finished picture.
                depth_stencil: (!ghost).then(|| wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: multisample_state(if ghost { 1 } else { samples }),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(&format!("fragment_{name}")),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            sky: make("sky", None),
            // The library adds the square of their colours.
            disc: make("disc", Some(added(Src, One))),
            star: make("star", Some(added(One, One))),
            clouds: make("clouds", Some(added(One, OneMinusSrcAlpha))),
            ghost: make("ghost", Some(added(One, OneMinusSrc))),
            layout: group_layout,
            lens_layout,
        }
    }

    /// The layout of the group with the sky and a picture.
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Draws `sky`, as uploaded to `parts`, into a pass that has the frame bound. `clouds` is the
    /// group with their picture.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        parts: &OpenSkyParts,
        sky: &OpenSky,
        clouds: Option<&wgpu::BindGroup>,
    ) {
        pass.set_bind_group(1, &parts.discs[0], &[]);
        pass.set_pipeline(&self.sky);
        pass.draw(0..36, 0..1);
        if sky.stars.is_some() {
            pass.set_pipeline(&self.star);
            pass.set_vertex_buffer(0, parts.stars.slice(..));
            pass.draw(0..parts.star_count + PLANETS as u32, 0..1);
        }
        pass.set_pipeline(&self.disc);
        for (number, group) in (0..).zip(&parts.discs) {
            let up = match number {
                MOON => sky.terms.to_moon.y > -0.02,
                _ => sky.terms.to_sun.y > -0.03,
            };
            if up && (number != MOON || sky.moon != [0.0; 3]) {
                pass.set_bind_group(1, group, &[]);
                pass.draw(0..6, number..number + 1);
            }
        }
        if let Some(clouds) = clouds {
            pass.set_pipeline(&self.clouds);
            pass.set_bind_group(1, clouds, &[]);
            pass.draw(0..6, 0..1);
        }
    }

    /// Adds the sun's ghosts to `picture`, the scene whose depths are `depth`, with `clouds` in the sky.
    pub fn draw_ghosts(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        parts: &OpenSkyParts,
        [picture, depth, clouds]: [&wgpu::TextureView; 3],
    ) {
        /// `GHOSTS` of `lens.wgsl`.
        const GHOSTS: u32 = 16;
        let scene = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lens"),
            layout: &self.lens_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(clouds),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sun in the lens"),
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
        pass.set_bind_group(1, &parts.lens, &[]);
        pass.set_bind_group(2, &scene, &[]);
        pass.draw(0..6, 0..GHOSTS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sky::validated_size;

    /// Also checks that the shaders' uniform is laid out as [`Uniform`].
    #[test]
    fn the_open_sky_shaders_are_valid() {
        let size = size_of::<Uniform>();
        assert_eq!(validated_size(source(), "OpenSky"), size);
        for multisampled in [false, true] {
            assert_eq!(validated_size(&lens_source(multisampled), "OpenSky"), size);
        }
    }
}
