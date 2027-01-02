//! The renderer: the device, the frame's passes, and the light and air around everything.
//!
//! This file holds the `Renderer` and `render`. The children: `pipelines` builds the render pipelines,
//! `frame` plans a frame and makes its buffers and bind groups, `post` is the antialiasing,
//! `occlusion` darkens what is near something else, `shadows` draws what the sun reaches,
//! `environment` is the light and air, and `uploader` puts things on the GPU.

use std::collections::HashMap;
use std::sync::Arc;

use assets::{AlphaBlend, NamedShaders};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3};

use crate::camera::{Camera, View};
use crate::clouds::{CloudLayer, CloudPipelines};
use crate::clusters;
use crate::detail::Detail;
use crate::flora::{Flora, Meadow};
use crate::ground::{Ground, GroundTile, PlacedGround};
use crate::lamp::{self, Flare, GpuLamp, Lamp, MAX_LAMPS, QUAD_ATTRIBUTES, Quad};
use crate::memory::{FrameCounts, MemoryReport};
use crate::model::{
    GpuDraw, GpuModel, INSTANCE_SLOT, Look, Mark, Mesh, NodePose, PipelineKey, Placement, Shape,
    Stage, layouts, pose_bones,
};
use crate::precipitation::{Particles, Precipitation};
use crate::shade::{self, GpuShade, MAX_SHADES, Shade};
use crate::shadow::{self, GpuShadows, ShadowLevel};
use crate::sky::{OpenSkyArt, SkySprite};
use crate::smoke::{Smoke, SmokePipelines};
use crate::texture;
use crate::water::{self, Water, Waters};
use crate::windscreen::{self, GlassStep, WetGlass};

mod environment;
mod flares;
mod frame;
mod grove;
mod occlusion;
mod passes;
mod pipelines;
mod post;
mod shadows;
mod skies;
mod still;
mod uploader;
pub use environment::{Environment, Light};
use flares::Flares;
pub use frame::emptied;
use frame::*;
pub use grove::Grove;
pub use occlusion::AmbientOcclusion;
use occlusion::Occlusion;
use passes::{Next, Part, scene_pass};
use pipelines::*;
pub(crate) use pipelines::{Form, layout, multisample_state};
pub(crate) use post::picture;
pub use post::{Antialiasing, most_samples};
use post::{Post, Targets};
pub(crate) use shadows::cast_pipeline;
use shadows::{Casters, Shadows};
use skies::{Eye, Skies};
pub use still::Stills;
pub use uploader::Uploader;

/// Features the device must be created with. The game's textures are block-compressed, and decals
/// need a mark beside the depth.
pub const REQUIRED_FEATURES: wgpu::Features =
    wgpu::Features::TEXTURE_COMPRESSION_BC.union(wgpu::Features::DEPTH32FLOAT_STENCIL8);

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32FloatStencil8;

/// The mark of pixels whose surface is unlit; others have 0. The bits below count panes of glass.
const UNLIT_MARK: u32 = 0x80;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct FrameUniform {
    view_projection: Mat4,
    sun_direction: [f32; 4],
    sun_colour: [f32; 4],
    ambient: [f32; 3],
    time: f32,
    camera_right: [f32; 4],
    camera_up: [f32; 4],
    fog_colour: [f32; 3],
    fog_density: f32,
    lamp_count: u32,
    pixel: f32,
    /// The part of each light's colour that reflections take.
    reflection_share: f32,
    shade_count: u32,
    fill_directions: [[f32; 4]; 2],
    fill_colours: [[f32; 4]; 2],
    eye_tile: [i32; 2],
    fog_range: [f32; 2],
    eye: [f32; 4],
    /// From a place to that of its cloud shadow.
    cloud_shadow: [[f32; 4]; 2],
    lamps: [GpuLamp; MAX_LAMPS],
    shades: [GpuShade; MAX_SHADES],
    shadows: GpuShadows,
}

/// Copies of one model.
#[derive(Clone, Copy)]
pub struct Batch<'a> {
    pub model: &'a GpuModel,
    pub placements: &'a [Placement],
    /// Where the nodes of each copy are, in the order of `placements`. A shorter list, or a
    /// `None`, leaves the copy as the model has it.
    pub poses: &'a [Option<&'a NodePose>],
    /// Whether it throws shadows.
    pub casts: bool,
}

/// Everything in one frame.
#[derive(Clone, Copy, Default)]
pub struct Scene<'a> {
    pub batches: &'a [Batch<'a>],
    /// The copies in the first batches that never move, by the number of the batch.
    pub stills: Option<&'a Stills>,
    pub groves: &'a [&'a Grove],
    pub ground: Option<(&'a Ground, &'a [&'a GroundTile])>,
    /// Lights that shine from one place. The nearest few light the frame.
    pub lamps: &'a [Lamp],
    /// Where daylight does not get. The nearest few darken the frame.
    pub shades: &'a [Shade],
    pub flares: &'a [Flare<'a>],
    pub precipitation: Option<&'a Precipitation>,
    pub smoke: Option<&'a Smoke>,
    pub meadow: Option<&'a Meadow>,
    pub waters: &'a [Water],
    /// The layers in an open sky, the farthest first.
    pub clouds: &'a [&'a CloudLayer],
    /// Whether they throw shadows.
    pub cloud_shadows: bool,
    /// Whether the camera sits in a vehicle, where the sun's shadows have to be finer.
    pub inside: bool,
    /// What the water on the windows does now. Most frames have none.
    pub glass: Option<&'a GlassStep<'a>>,
}

/// What a pipeline is made of, apart from what they all share.
pub(crate) struct Target<'a> {
    pub label: &'a str,
    pub shader: &'a str,
    pub vertex: &'a str,
    pub fragment: &'a str,
    pub form: Form,
    /// For the groups after the frame's.
    pub layouts: &'a [&'a wgpu::BindGroupLayout],
    pub buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
}

/// One copy of a draw, as the shader takes it.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Instance {
    /// From its node to the space around the camera or, with `STILL`, around the south-west corner
    /// of its tile: the axes and the origin.
    matrix: [[f32; 3]; 4],
    /// `LAMPLIT` and `STILL` of `model.wgsl`; from the ninth bit how far it is faded out, 0 to 255;
    /// and in the upper two bytes its rows in the two palettes, see [`Placement::palettes`].
    flags: u32,
    /// Where its bones begin in the list, if it is skinned; with `STILL` its tile, 16 bits east and
    /// then 16 north.
    extra: u32,
}

impl Instance {
    /// `gone` is how far it is faded out, 0 to 1.
    fn new(matrix: &Mat4, lamplit: bool, gone: f32, first_bone: u32, palettes: [u8; 2]) -> Self {
        let [first, second] = palettes;
        Self {
            matrix: matrix.to_cols_array_2d().map(|[x, y, z, _]| [x, y, z]),
            flags: u32::from_le_bytes([
                u8::from(lamplit),
                (gone * 255.0).round() as u8,
                first,
                second,
            ]),
            extra: first_bone,
        }
    }

    /// One that stays where it is.
    fn still(placement: &Placement, node: &Mat4) -> Self {
        const STILL: u32 = 2;
        let (tile, offset) = tile_of(placement.position);
        let place = Mat4::from_mat3_translation(placement.axes, offset);
        let [east, north] = tile.map(|at| {
            let near = at.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            u32::from(near.cast_unsigned())
        });
        // The palettes stay, so the flag is only added to.
        let mut instance = Self::new(
            &(place * node),
            false,
            0.0,
            east | north << 16,
            placement.palettes,
        );
        instance.flags |= STILL;
        instance
    }
}

/// One draw call.
#[derive(Clone)]
struct Call<'a> {
    model: &'a GpuModel,
    draw: &'a GpuDraw,
    /// That of the draw, or its faded form.
    key: PipelineKey,
    instances: std::ops::Range<u32>,
    /// The buffer the instances are in, where it is not the frame's.
    still: Option<&'a wgpu::Buffer>,
    /// How near the first of its copies comes to the camera.
    away: f32,
}

impl<'a> Call<'a> {
    fn still(
        model: &'a GpuModel,
        draw: &'a GpuDraw,
        instances: std::ops::Range<u32>,
        copies: &'a wgpu::Buffer,
        away: f32,
    ) -> Self {
        Self {
            model,
            draw,
            key: draw.key,
            instances,
            still: Some(copies),
            away,
        }
    }
}

/// The tile a place is in, and where in it.
fn tile_of(position: DVec3) -> ([i32; 2], Vec3) {
    const SIZE: f64 = 1024.0;
    let tile = [position.x, position.z].map(|metres| (metres / SIZE).floor());
    let corner = DVec3::new(tile[0], 0.0, tile[1]) * SIZE;
    (tile.map(|at| at as i32), (position - corner).as_vec3())
}

pub struct Renderer {
    uploader: Uploader,
    format: wgpu::TextureFormat,
    frame_layout: wgpu::BindGroupLayout,
    frame_uniform: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    /// The same for the camera's image in the water.
    mirror_uniform: wgpu::Buffer,
    mirror_bind_group: wgpu::BindGroup,
    /// What shiny surfaces reflect.
    reflection: wgpu::TextureView,
    lamp_list: wgpu::Buffer,
    bones: wgpu::Buffer,
    sampler: wgpu::Sampler,
    flares: Flares,
    particles: Particles,
    smoke: SmokePipelines,
    flora: Flora,
    waters: Waters,
    skies: Skies,
    wet_glass: WetGlass,
    shadows: Shadows,
    environment: Environment,
    instances: wgpu::Buffer,
    /// That of the last frame, emptied.
    plan: Plan<'static>,
    casters: Casters<'static>,
    antialiasing: Antialiasing,
    ambient_occlusion: AmbientOcclusion,
    /// `None` with the setting off.
    occlusion: Option<Occlusion>,
    detail: Detail,
    /// The most samples for each pixel the GPU can take.
    most_samples: u32,
    post: Post,
    targets: Option<Targets>,
    counts: FrameCounts,
}

impl Renderer {
    /// `format` is that of the views passed to [`render`](Self::render). It should not be an
    /// sRGB format, because colours are not converted. `most_samples` is from [`most_samples`].
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        most_samples: u32,
    ) -> Self {
        let antialiasing = Antialiasing::of_level(Antialiasing::DEFAULT_LEVEL);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("model"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("frame.wgsl"), include_str!("model.wgsl")).into(),
            ),
        });
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let image = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let cube = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::Cube,
            multisampled: false,
        };
        let list = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let depths = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        };
        let compare = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison);
        let frame_layout = layout(
            &device,
            "frame",
            &[uniform, sampler, cube, list, list, image, depths, compare],
        );
        let material_layout = layout(&device, "material", &[uniform, image, image, image, image]);
        let behind_layout = windscreen::behind_layout(&device);
        let groups = [&frame_layout, &material_layout, &behind_layout].map(Some);
        let pipeline_layouts = [&groups[..2], &groups[..]].map(|bind_group_layouts| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts,
                immediate_size: 0,
            })
        });

        let [frame_uniform, mirror_uniform] = ["frame", "mirrored frame"].map(|label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<FrameUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let pipelines = ModelPipelines::new(
            device.clone(),
            pipeline_layouts,
            shader,
            format,
            Form {
                samples: antialiasing.samples,
                occluded: false,
            },
        );
        let post = Post::new(&device, format);
        let lamp_list = lamp_list_buffer(&device, 4096);
        let bones = bone_buffer(&device, 256);
        let stand_in = texture::solid_cube(&device, &queue, [120, 140, 165, 255]);
        let skies = Skies::new(&device, &queue, format, &frame_layout, antialiasing.samples);
        let shadows = Shadows::new(&device);
        let [frame_bind_group, mirror_bind_group] =
            [&frame_uniform, &mirror_uniform].map(|uniform| {
                frame_bind_group(
                    &device,
                    &frame_layout,
                    uniform,
                    &sampler,
                    [&stand_in, skies.shadow()],
                    [&lamp_list, &bones],
                    shadows.bound(),
                )
            });
        let flares = Flares::new(
            &device,
            format,
            &frame_layout,
            &material_layout,
            antialiasing.samples,
        );
        let particles = Particles::new(&device, format, &frame_layout, antialiasing.samples);
        let smoke = SmokePipelines::new(
            &device,
            format,
            &frame_layout,
            &material_layout,
            antialiasing.samples,
        );
        let flora = Flora::new(&device, format, &frame_layout, antialiasing.samples);
        let waters = Waters::new(&device, &queue, format, &frame_layout, antialiasing.samples);
        let instances = instance_buffer(&device, 1024);
        let uploader = Uploader::new(device, queue, material_layout, pipelines);
        let wet_glass = WetGlass::new(uploader.device(), format);
        Self {
            flares,
            particles,
            smoke,
            flora,
            waters,
            skies,
            shadows,
            wet_glass,
            instances,
            plan: Plan::default(),
            casters: Casters::default(),
            uploader,
            format,
            frame_layout,
            frame_uniform,
            frame_bind_group,
            mirror_uniform,
            mirror_bind_group,
            reflection: stand_in,
            lamp_list,
            bones,
            sampler,
            environment: Environment::default(),
            antialiasing,
            ambient_occlusion: AmbientOcclusion::default(),
            occlusion: None,
            detail: Detail::default(),
            most_samples,
            post,
            targets: None,
            counts: FrameCounts::default(),
        }
    }

    /// What the program has on the GPU. Goes through all of it, so not for every frame.
    pub fn memory(&self) -> Option<MemoryReport> {
        MemoryReport::of(self.device())
    }

    /// The `used` of [`memory`](Self::memory) alone, which is quick.
    pub fn memory_used(&self) -> Option<u64> {
        let counted = self.device().get_internal_counters().hal;
        let bytes = counted.buffer_memory.read() + counted.texture_memory.read();
        // What every frame needs is always there, so nothing means that it is not counted.
        u64::try_from(bytes).ok().filter(|&bytes| bytes > 0)
    }

    /// Makes what every frame needs anew, after some of it may not have fitted the GPU.
    pub fn rebuild_frame(&mut self) {
        self.targets = None;
        self.wet_glass.forget();
        self.instances = instance_buffer(self.device(), 1024);
        self.lamp_list = lamp_list_buffer(self.device(), 4096);
        self.bones = bone_buffer(self.device(), 256);
        self.bind_frame();
    }

    /// What the last frame drew.
    pub fn counts(&self) -> FrameCounts {
        self.counts
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.uploader.device
    }

    /// How edges are smoothed from now on. Samples the GPU cannot take become 4.
    pub fn set_antialiasing(&mut self, mut antialiasing: Antialiasing) {
        antialiasing.samples = antialiasing.samples.min(self.most_samples);
        if antialiasing == self.antialiasing {
            return;
        }
        let samples_differ = antialiasing.samples != self.antialiasing.samples;
        self.antialiasing = antialiasing;
        self.targets = None;
        // Pipelines only fit pictures with the samples they were made for.
        if samples_differ {
            self.uploader.pipelines.set_form(self.form());
            self.make_occlusion();
            self.flares = Flares::new(
                &self.uploader.device,
                self.format,
                &self.frame_layout,
                &self.uploader.material_layout,
                antialiasing.samples,
            );
            let picture = self.particles.picture();
            self.particles = Particles::new(
                &self.uploader.device,
                self.format,
                &self.frame_layout,
                antialiasing.samples,
            );
            self.particles.set_picture(picture);
            self.smoke = SmokePipelines::new(
                &self.uploader.device,
                self.format,
                &self.frame_layout,
                &self.uploader.material_layout,
                antialiasing.samples,
            );
            let picture = self.flora.picture();
            self.flora = Flora::new(
                &self.uploader.device,
                self.format,
                &self.frame_layout,
                antialiasing.samples,
            );
            self.flora.set_picture(picture);
            let waves = self.waters.waves();
            self.waters = Waters::new(
                &self.uploader.device,
                &self.uploader.queue,
                self.format,
                &self.frame_layout,
                antialiasing.samples,
            );
            self.waters.set_waves(waves);
            self.skies.set_samples(
                &self.uploader.device,
                self.format,
                &self.frame_layout,
                antialiasing.samples,
            );
        }
    }

    /// What of the ambient light surfaces keep off each other from now on.
    pub fn set_ambient_occlusion(&mut self, level: AmbientOcclusion) {
        if level == self.ambient_occlusion {
            return;
        }
        let before = self.form();
        self.ambient_occlusion = level;
        if self.form() != before {
            self.uploader.pipelines.set_form(self.form());
        }
        self.make_occlusion();
    }

    fn make_occlusion(&mut self) {
        let (level, samples) = (self.ambient_occlusion, self.samples());
        self.occlusion = Occlusion::new(self.device(), self.format, level, samples);
    }

    /// How good the shadows of the sun are from now on, or that there are none.
    pub fn set_shadows(&mut self, level: Option<ShadowLevel>) {
        let changed = self
            .shadows
            .set_level(&self.uploader, &self.frame_layout, level);
        if changed {
            self.bind_frame();
        }
    }

    /// How far away models keep their detail from now on.
    pub fn set_detail(&mut self, detail: Detail) {
        self.detail = detail;
    }

    /// What the pipelines of solid surfaces have to be made for.
    pub(crate) fn form(&self) -> Form {
        Form {
            samples: self.samples(),
            occluded: self.ambient_occlusion != AmbientOcclusion::Off,
        }
    }

    /// Samples for each pixel of the scene.
    pub(crate) fn samples(&self) -> u32 {
        self.antialiasing.samples
    }

    /// The light and air of the frames from now on.
    pub fn set_environment(&mut self, environment: Environment) {
        self.environment = environment;
    }

    /// The dome the sky is drawn on, with its cloud layers, and the sun and moon. `textures`
    /// gives the picture of a material's texture name in the model.
    pub fn set_sky_model(
        &mut self,
        model: &assets::Model,
        textures: &mut dyn FnMut(&str) -> Option<assets::Texture>,
        sun: &SkySprite,
        moon: &SkySprite,
    ) {
        self.skies
            .set_dome(&self.uploader, model, textures, sun, moon);
    }

    /// The pictures of an open sky. Without them it is not drawn.
    pub fn set_open_sky(&mut self, art: &OpenSkyArt) {
        self.skies.set_open(&self.uploader, art);
    }

    pub(crate) fn cloud_pipelines(&self) -> &CloudPipelines {
        self.skies.cloud_pipelines()
    }

    /// The picture that the drops of rain or snow are parts of.
    pub fn set_precipitation_picture(&mut self, picture: Option<&assets::Texture>) {
        let picture = picture.and_then(|picture| self.uploader.texture(picture));
        self.particles.set_picture(picture);
    }

    /// The sixteen pictures of what grows on the ground.
    pub fn set_flora_picture(&mut self, picture: Option<texture::GpuTexture>) {
        self.flora.set_picture(picture);
    }

    /// The normals of the waves on water, with up in the green channel. Without them it is still.
    pub fn set_waves(&mut self, picture: &assets::Texture) {
        if let Some(picture) = self.uploader.texture(picture) {
            self.waters.set_waves(picture);
        }
    }

    /// The picture that shiny surfaces reflect.
    pub fn set_reflection(&mut self, map: &assets::CubeMap) {
        self.reflection = texture::cube(self.device(), self.queue(), map);
        self.bind_frame();
    }

    fn bind_frame(&mut self) {
        let group = |uniform: &wgpu::Buffer, maps: (&_, &_)| {
            frame_bind_group(
                &self.uploader.device,
                &self.frame_layout,
                uniform,
                &self.sampler,
                [&self.reflection, self.skies.shadow()],
                [&self.lamp_list, &self.bones],
                maps,
            )
        };
        self.shadows.bind(group);
        [self.frame_bind_group, self.mirror_bind_group] =
            [&self.frame_uniform, &self.mirror_uniform]
                .map(|uniform| group(uniform, self.shadows.bound()));
    }

    /// The format of the views that are drawn to.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.uploader.queue
    }

    /// The game's named shaders, from [`NamedShaders::of_game`]. Models uploaded before this
    /// draw their older blended materials by name instead.
    pub fn set_named_shaders(&mut self, shaders: NamedShaders) {
        self.uploader.named_shaders = Arc::new(shaders);
    }

    /// For loading things on other threads.
    pub fn uploader(&self) -> &Uploader {
        &self.uploader
    }

    /// Has to be called once for a model before it is drawn. Costs nothing if the model was made
    /// since the antialiasing last changed.
    pub fn prepare(&mut self, model: &GpuModel) {
        self.uploader.pipelines.prepare_model(model);
    }

    /// Moves the water on the windows on, as [`Self::render`] does, and draws nothing.
    pub fn move_glass(&mut self, step: &GlassStep) {
        let mut encoder = self.device().create_command_encoder(&Default::default());
        self.wet_glass
            .step(&self.uploader, &mut encoder, true, Some(step));
        self.uploader.queue.submit([encoder.finish()]);
    }

    /// Draws one frame into `view`, which is `size` pixels wide and high.
    ///
    /// `time` drives animated materials. It is in seconds from any start, and should stop
    /// while the game is paused.
    pub fn render(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        camera: &Camera,
        time: f64,
        scene: &Scene,
    ) {
        let mut seen = View::new(camera, size.0 as f32 / size.1 as f32);
        seen.detail = self.detail.scale(camera.fov);
        let limit = self.device().limits().max_texture_dimension_2d;
        let drawn = self.antialiasing.scene_size(size, limit);
        let surroundings = &self.environment;
        // Without deferred mode the game has no point or spot lights, and no dark boxes.
        let (lit_by, shades): (&[_], &[_]) = match surroundings.fill {
            None => (scene.lamps, scene.shades),
            Some(_) => (&[], &[]),
        };
        let (shade_count, shades) = shade::choose(&seen, shades, surroundings.ambient);
        let (lamp_count, lamps) = lamp::choose(&seen, lit_by);
        let fill = surroundings.fill.unwrap_or(
            [Light {
                towards: Vec3::ZERO,
                colour: [0.0; 3],
            }; 2],
        );
        // The game divides the sum of the lights in use by 1.33 times their number.
        // Without deferred mode those are the three that object shaders take.
        let lights = if surroundings.fill.is_some() {
            3.0
        } else {
            1.0
        };
        let (eye_tile, eye) = tile_of(camera.position);
        // Without deferred mode the game has no shadows of clouds either.
        let shadows =
            scene.cloud_shadows && !scene.clouds.is_empty() && surroundings.fill.is_none();
        let towards = surroundings.light.towards;
        let sun_view = self
            .skies
            .renew_shadow(shadows, time, camera.position, towards);
        let cover = self.shadows.cover(&seen, surroundings, scene.inside);
        let uniform = FrameUniform {
            view_projection: seen.matrix,
            sun_direction: surroundings
                .light
                .towards
                .normalize_or_zero()
                .extend(0.0)
                .to_array(),
            sun_colour: pad(surroundings.light.colour),
            ambient: surroundings.ambient,
            time: time as f32,
            camera_right: camera.right().extend(0.0).to_array(),
            camera_up: camera.up().extend(0.0).to_array(),
            fog_colour: surroundings.fog_colour,
            fog_density: surroundings.fog_density,
            lamp_count,
            pixel: seen.pixel(drawn),
            reflection_share: 1.0 / (1.33 * lights),
            shade_count,
            fill_directions: fill
                .map(|light| light.towards.normalize_or_zero().extend(0.0).to_array()),
            fill_colours: fill.map(|light| pad(light.colour)),
            eye_tile,
            fog_range: surroundings.fog_range,
            eye: pad(eye.to_array()),
            cloud_shadow: self.skies.shadow_rows(camera.position),
            lamps,
            shades,
            shadows: cover
                .as_ref()
                .map(shadow::Cast::uniform)
                .unwrap_or_default(),
        };
        let [r, g, b] = surroundings.background.map(f64::from);
        // Without deferred mode the game has no ambient occlusion either.
        let occluded = self.occlusion.is_some() && surroundings.fill.is_none();
        // The sky takes none of it: the alpha is how much a pixel can lose.
        let a = if occluded { 0.0 } else { 1.0 };
        let background = wgpu::Color { r, g, b, a };
        let [ambient, direct] = [surroundings.ambient, surroundings.light.colour]
            .map(|colour| colour.iter().sum::<f32>());
        // On average a surface gets half of the sunlight.
        let mean_share = ambient / (ambient + direct / 2.0).max(1e-3);
        self.queue()
            .write_buffer(&self.frame_uniform, 0, bytemuck::bytes_of(&uniform));

        let planted = (scene.stills, scene.groves);
        let night = self.environment.night;
        let empty = std::mem::take(&mut self.plan);
        let no_casters = std::mem::take(&mut self.casters);
        let (mut plan, mut casters) = std::thread::scope(|scope| {
            // What throws shadows is looked for meanwhile.
            let casters = cover.as_ref().map(|cover| {
                let (seen, batches) = (&seen, scene.batches);
                let empty = no_casters.emptied();
                scope.spawn(move || shadows::casters(empty, seen, cover, batches, planted, night))
            });
            let lamps = &lamps[..lamp_count as usize];
            let plan = plan(empty.emptied(), &seen, scene.batches, planted, night, lamps);
            let casters = casters.map(|found| match found.join() {
                Ok(found) => found,
                Err(panic) => std::panic::resume_unwind(panic),
            });
            (plan, casters.unwrap_or_default())
        });
        casters.append_to(&mut plan.instances, &mut plan.bones);
        let Plan {
            calls,
            instances,
            bones,
            lamp_list,
            ..
        } = &plan;
        let (solid, over_ground) = (plan.solid, plan.over_ground);
        // Few models ever fade, so theirs are made when one first does.
        for call in calls.iter().filter(|call| call.key.faded) {
            self.uploader.pipelines.prepare(call.key);
        }
        let triangles =
            |call: &Call| call.instances.len() * call.draw.range.index_count as usize / 3;
        self.counts = FrameCounts {
            calls: calls.len(),
            copies: calls.iter().map(|call| call.instances.len()).sum(),
            triangles: calls.iter().map(triangles).sum(),
        };
        if size_of_val(lamp_list.as_slice()) as u64 > self.lamp_list.size() {
            self.lamp_list = lamp_list_buffer(self.device(), lamp_list.len().next_power_of_two());
            self.bind_frame();
        }
        self.queue()
            .write_buffer(&self.lamp_list, 0, bytemuck::cast_slice(lamp_list));
        if size_of_val(bones.as_slice()) as u64 > self.bones.size() {
            self.bones = bone_buffer(self.device(), bones.len().next_power_of_two());
            self.bind_frame();
        }
        self.queue()
            .write_buffer(&self.bones, 0, bytemuck::cast_slice(bones));
        let needed = size_of_val(instances.as_slice()) as u64;
        if needed > self.instances.size() {
            self.instances = instance_buffer(self.device(), instances.len().next_power_of_two());
        }
        self.queue()
            .write_buffer(&self.instances, 0, bytemuck::cast_slice(instances));

        let flares = lamp::plan_flares(&seen, size.0 as f32 / size.1 as f32, scene.flares);
        self.flares
            .upload(&self.uploader.device, &self.uploader.queue, &flares.quads);

        self.particles.upload(&self.uploader, scene.precipitation);
        let smoke = scene.smoke.filter(|smoke| !smoke.puffs.is_empty());
        if let Some(smoke) = smoke {
            let Uploader { device, queue, .. } = &self.uploader;
            self.smoke.upload(device, queue, &smoke.puffs);
        }
        self.flora.upload(&self.uploader, scene.meadow);

        if self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.made_for != size)
        {
            let targets = self
                .post
                .targets(self.device(), self.format, self.antialiasing, size);
            self.targets = Some(targets);
            self.waters.forget_pictures();
            if let Some(occlusion) = &mut self.occlusion {
                occlusion.forget_pictures();
            }
        }
        let sky = self.environment.sky;
        let in_lens = self.skies.upload(&self.uploader.queue, &seen, sky.as_ref());
        let water = (self.waters).upload(&self.uploader, &seen, scene.waters, time);
        let mut encoder = self.device().create_command_encoder(&Default::default());
        let deferred = self.environment.fill.is_none();
        (self.wet_glass).step(&self.uploader, &mut encoder, deferred, scene.glass);
        // What shows through wet glass is drawn first, into a picture of its own.
        let (calls, panes) = calls.split_at(plan.glass);
        let bends =
            (panes.iter()).any(|call| call.key.faded || self.wet_glass.bends(call.draw.water_map));
        if bends {
            let (device, format) = (&self.uploader.device, self.format);
            self.wet_glass.prepare(device, format, drawn);
        }
        let Some(targets) = &self.targets else {
            return;
        };
        if water {
            let device = &self.uploader.device;
            self.waters
                .prepare(device, self.format, &targets.depth_read);
        }
        if let Some(occlusion) = self.occlusion.as_mut().filter(|_| occluded) {
            let Uploader { device, queue, .. } = &self.uploader;
            occlusion.prepare(device, queue, size, &targets.depth_read, camera.fov);
        }
        let scene_view = targets.scene.as_ref().unwrap_or(view);
        // The ghosts of lens flares and the smoke read the depths afterwards.
        let depths_kept = in_lens || !flares.ghosts.is_empty() || smoke.is_some();
        let end = Next::Nothing(if depths_kept {
            wgpu::StoreOp::Store
        } else {
            wgpu::StoreOp::Discard
        });
        let behind = self.wet_glass.view().filter(|_| bends);
        let unglazed = if behind.is_some() { Next::Glass } else { end };
        let begin = |encoder: &mut wgpu::CommandEncoder, view, begins, reads_depths, next| {
            let part = Part {
                begins,
                reads_depths,
                next,
            };
            let mut pass = scene_pass(encoder, targets, view, part);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_stencil_reference(UNLIT_MARK);
            pass.forget_lifetime()
        };

        let device = &self.uploader.device;
        if let Some((axes, matrix)) = sun_view {
            let uniform = FrameUniform {
                view_projection: matrix,
                camera_right: axes.x_axis.extend(0.0).to_array(),
                camera_up: axes.y_axis.extend(0.0).to_array(),
                ..uniform
            };
            let queue = &self.uploader.queue;
            self.skies
                .draw_shadow(queue, &mut encoder, &uniform, scene.clouds);
        }
        if let Some(cover) = &cover {
            let ground = scene
                .ground
                .map(|(ground, tiles)| ground.place(self, &seen, tiles));
            let drawn = (ground.as_ref(), time);
            self.shadows
                .draw(self, &mut encoder, &uniform, cover, &casters.calls, drawn);
        }
        self.skies.draw_clouds(
            device,
            &mut encoder,
            Eye::Camera,
            &self.frame_bind_group,
            scene.clouds,
            drawn,
        );
        if let Some(height) = self.waters.mirror_height().filter(|_| water) {
            let camera = water::mirrored(camera, height);
            let view = View::new(&camera, size.0 as f32 / size.1 as f32);
            let (eye_tile, eye) = tile_of(camera.position);
            let uniform = FrameUniform {
                view_projection: view.matrix,
                // Which lamps reach where is only known for the camera itself.
                lamp_count: 0,
                shade_count: 0,
                // The maps are for places around the camera itself.
                shadows: GpuShadows::default(),
                eye_tile,
                eye: pad(eye.to_array()),
                camera_right: camera.right().extend(0.0).to_array(),
                camera_up: camera.up().extend(0.0).to_array(),
                ..uniform
            };
            self.queue()
                .write_buffer(&self.mirror_uniform, 0, bytemuck::bytes_of(&uniform));
            let frame = &self.mirror_bind_group;
            let half = (size.0.div_ceil(2), size.1.div_ceil(2));
            self.skies
                .draw_clouds(device, &mut encoder, Eye::Mirror, frame, scene.clouds, half);
            let sky = self.skies.behind(sky.as_ref(), Eye::Mirror);
            self.waters
                .draw_mirrors(&mut encoder, frame, background, sky, |pass| {
                    if let Some((ground, tiles)) = scene.ground {
                        ground.draw(self, pass, &view, tiles.iter().copied(), Some(height));
                    }
                });
        }
        {
            // What is behind wet glass goes into a picture of its own.
            let picture = behind.unwrap_or(scene_view);
            let after_ground = if water { Next::More } else { unglazed };
            let next = if occluded { Next::More } else { after_ground };
            let mut pass = begin(&mut encoder, picture, Some(background), false, next);
            pass.set_blend_constant(wgpu::Color {
                a: f64::from(mean_share),
                ..wgpu::Color::BLACK
            });
            // The ground costs the most for each pixel, so what hides it comes first. Decals lie
            // on it and come after.
            self.draw_calls(&mut pass, &calls[..solid], time);
            if let Some((ground, tiles)) = scene.ground {
                ground.draw(self, &mut pass, &seen, tiles.iter().copied(), None);
            }
            // Before anything see-through, which leaves no depth to keep the sky off it.
            if let Some(sky_behind) = self.skies.behind(sky.as_ref(), Eye::Camera) {
                self.skies.draw(&mut pass, sky_behind);
            }
            self.draw_calls(&mut pass, &calls[solid..over_ground], time);
            if let Some(occlusion) = self.occlusion.as_ref().filter(|_| occluded) {
                drop(pass);
                occlusion.work_out(&mut encoder);
                let mut on_scene = begin(&mut encoder, picture, None, true, Next::More);
                occlusion.draw(&mut on_scene);
                drop(on_scene);
                pass = begin(&mut encoder, picture, None, false, after_ground);
            }
            if water {
                drop(pass);
                let mut on_water = begin(&mut encoder, picture, None, true, Next::More);
                self.waters.draw(&mut on_water);
                drop(on_water);
                pass = begin(&mut encoder, picture, None, false, unglazed);
                self.waters.draw_depth(&mut pass);
            }
            // ASSUMPTION(Q145): it leaves no depth and goes under all that is sorted.
            self.flora.draw(&mut pass);
            self.draw_calls(&mut pass, &calls[over_ground..], time);
            self.particles.draw(&mut pass);
            // Glare is added over everything but the glass, which bends it too.
            self.flares.draw_glares(&mut pass, &flares);
            if behind.is_some() {
                drop(pass);
                pass = begin(&mut encoder, scene_view, None, false, end);
                if targets.colour.is_none() {
                    self.wet_glass.draw_behind(&mut pass);
                    pass.set_bind_group(0, &self.frame_bind_group, &[]);
                }
            }
            if panes.iter().any(|call| call.key.faded) {
                self.draw_calls(&mut pass, panes, time);
            } else if !panes.is_empty() {
                pass.set_stencil_reference(1);
                for turn in 0..2 {
                    let panes = panes.iter().map(|call| Call {
                        key: call.key.of_panes(bends)[turn],
                        instances: call.instances.clone(),
                        ..*call
                    });
                    self.draw_calls(&mut pass, &panes.collect::<Vec<_>>(), time);
                }
            }
        }
        if in_lens {
            let pictures = [scene_view, &targets.depth_read];
            let device = &self.uploader.device;
            self.skies
                .draw_ghosts(device, &mut encoder, &self.frame_bind_group, pictures);
        }
        self.flares.draw_ghosts(
            &self.uploader.device,
            &mut encoder,
            &self.frame_bind_group,
            scene_view,
            &targets.depth_read,
            &flares,
        );
        self.post.run(&mut encoder, targets, view);
        if let Some(smoke) = smoke {
            self.smoke.draw(
                &self.uploader.device,
                &mut encoder,
                &self.frame_bind_group,
                [view, &targets.depth_read],
                self.environment.fill.is_none(),
                smoke,
            );
        }
        self.queue().submit([encoder.finish()]);
        self.plan = plan.emptied();
        self.casters = casters.emptied();
    }

    fn draw_calls(&self, pass: &mut wgpu::RenderPass, calls: &[Call], time: f64) {
        let pipelines = self.uploader.pipelines.made();
        // What is set already is left, as every change is checked and tracked anew.
        let mut pipeline_set: Option<(PipelineKey, &wgpu::RenderPipeline)> = None;
        let mut group_set: Option<&wgpu::BindGroup> = None;
        let mut mesh_set: Option<(&Mesh, PipelineKey)> = None;
        let mut copies_set: Option<&wgpu::Buffer> = None;
        for Call {
            model,
            draw,
            key,
            instances,
            still,
            ..
        } in calls
        {
            let same = pipeline_set.filter(|(set, _)| set == key);
            let pipeline = same
                .map(|(_, pipeline)| pipeline)
                .or_else(|| pipelines.get(&(self.form(), *key)));
            let (Some(pipeline), Some(material)) = (pipeline, &model.materials[draw.material])
            else {
                continue;
            };
            if same.is_none() {
                pass.set_pipeline(pipeline);
                if key.look == Look::WetGlass {
                    pass.set_bind_group(2, self.wet_glass.group(), &[]);
                }
                pipeline_set = Some((*key, pipeline));
            }
            let group = material.at(time);
            if !group_set.is_some_and(|set| std::ptr::eq(set, group)) {
                pass.set_bind_group(1, group, &[]);
                group_set = Some(group);
            }
            // Which of its buffers are used goes by the key.
            let mesh = &*model.mesh;
            if !mesh_set.is_some_and(|(set, of)| std::ptr::eq(set, mesh) && of == *key) {
                mesh.set(pass, key, &self.uploader.nothing);
                mesh_set = Some((mesh, *key));
            }
            let copies = still.unwrap_or(&self.instances);
            if copies_set != Some(copies) {
                pass.set_vertex_buffer(INSTANCE_SLOT as u32, copies.slice(..));
                copies_set = Some(copies);
            }
            let range = draw.range;
            let indices = range.first_index..range.first_index + range.index_count;
            pass.draw_indexed(indices, range.base_vertex, instances.clone());
        }
    }
}
