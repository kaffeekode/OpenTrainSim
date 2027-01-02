//! What the renderer keeps for the sky: the dome or the open sky, and the pictures of the clouds.

use glam::{DVec3, Mat3, Mat4};

use super::*;
use crate::clouds::{CloudPicture, CloudShadow};
use crate::sky::{Behind, OpenSkyParts, Sky, SkyMeshes, SkyPipelines};

/// Who looks at the clouds: the camera, or its image in the water.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Eye {
    Camera,
    Mirror,
}

pub(super) struct Skies {
    pipelines: SkyPipelines,
    dome: Option<SkyMeshes>,
    open: Option<OpenSkyParts>,
    clouds: CloudPipelines,
    /// For the camera and for its image.
    pictures: [Option<CloudPicture>; 2],
    /// In place of a picture with no clouds.
    cloudless: texture::GpuTexture,
    shadow: CloudShadow,
    /// The frame as the sun sees it, for the shadows.
    sun_uniform: wgpu::Buffer,
    sun_group: wgpu::BindGroup,
}

impl Skies {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        frame_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        let pipelines = SkyPipelines::new(device, format, frame_layout, samples);
        let sun_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("the sun's frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // The picture it draws cannot be in its own group, and the rest is not looked at.
        let nothing = texture::solid(device, queue, [255; 4]);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let (no_maps, compare) = shadows::no_shadows(device);
        let sun_group = frame_bind_group(
            device,
            frame_layout,
            &sun_uniform,
            &sampler,
            [&texture::solid_cube(device, queue, [0; 4]), &nothing.0],
            [&lamp_list_buffer(device, 4), &bone_buffer(device, 1)],
            (&no_maps, &compare),
        );
        Self {
            clouds: CloudPipelines::new(device, queue, frame_layout, &pipelines.open),
            pipelines,
            dome: None,
            open: None,
            pictures: [None, None],
            cloudless: texture::solid(device, queue, [0; 4]),
            shadow: CloudShadow::new(device),
            sun_uniform,
            sun_group,
        }
    }

    /// Pipelines only fit pictures with the samples they were made for.
    pub fn set_samples(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        frame_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) {
        self.pipelines = SkyPipelines::new(device, format, frame_layout, samples);
    }

    pub fn set_dome(
        &mut self,
        uploader: &Uploader,
        model: &assets::Model,
        textures: &mut dyn FnMut(&str) -> Option<assets::Texture>,
        sun: &SkySprite,
        moon: &SkySprite,
    ) {
        self.dome = Some(SkyMeshes::new(uploader, model, textures, sun, moon));
    }

    pub fn set_open(&mut self, uploader: &Uploader, art: &OpenSkyArt) {
        self.open = OpenSkyParts::new(uploader, &self.pipelines.open, art);
        // They are bound together with the sky.
        self.pictures = [None, None];
    }

    pub fn cloud_pipelines(&self) -> &CloudPipelines {
        &self.clouds
    }

    /// The picture of the clouds' shadows.
    pub fn shadow(&self) -> &wgpu::TextureView {
        &self.shadow.view
    }

    /// See [`CloudShadow::rows`].
    pub fn shadow_rows(&self, eye: DVec3) -> [[f32; 4]; 2] {
        self.shadow.rows(eye)
    }

    /// See [`CloudShadow::renew`]. Without `wanted` there are no shadows.
    pub fn renew_shadow(
        &mut self,
        wanted: bool,
        when: f64,
        eye: DVec3,
        towards: Vec3,
    ) -> Option<(Mat3, Mat4)> {
        if wanted && self.open.is_some() {
            self.shadow.renew(when, eye, towards)
        } else {
            self.shadow.forget();
            None
        }
    }

    /// Draws the shadows, for a `frame` whose camera is at the sun.
    pub fn draw_shadow(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameUniform,
        clouds: &[&CloudLayer],
    ) {
        queue.write_buffer(&self.sun_uniform, 0, bytemuck::bytes_of(frame));
        if let Some(open) = &self.open {
            let groups = [&self.sun_group, open.group()];
            self.clouds
                .draw(encoder, &self.shadow.view, groups, clouds, true);
        }
    }

    /// Takes the sky of the next frame, for a picture of this `size`. Says whether the sun makes
    /// ghosts in the lens.
    pub fn upload(&self, queue: &wgpu::Queue, seen: &View, sky: Option<&Sky>) -> bool {
        match sky {
            Some(Sky::Dome(sky)) => {
                if let Some(dome) = &self.dome {
                    dome.upload(queue, sky);
                }
                false
            }
            Some(Sky::Open(sky)) => self
                .open
                .as_ref()
                .is_some_and(|open| open.upload(queue, sky, seen)),
            None => false,
        }
    }

    /// Draws the clouds as `eye` sees them, on a screen of this `size`.
    pub fn draw_clouds(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        eye: Eye,
        frame: &wgpu::BindGroup,
        clouds: &[&CloudLayer],
        size: (u32, u32),
    ) {
        let picture = &mut self.pictures[eye as usize];
        let Some(open) = self.open.as_ref().filter(|_| !clouds.is_empty()) else {
            *picture = None;
            return;
        };
        if picture.as_ref().is_none_or(|made| made.made_for != size) {
            *picture = Some(CloudPicture::new(device, &self.pipelines.open, open, size));
        }
        if let Some(picture) = picture {
            self.clouds
                .draw(encoder, &picture.view, [frame, open.group()], clouds, false);
        }
    }

    /// What `eye` sees behind everything.
    pub fn behind<'a>(&'a self, sky: Option<&'a Sky>, eye: Eye) -> Option<Behind<'a>> {
        match sky? {
            Sky::Dome(sky) => Some(Behind::Dome(self.dome.as_ref()?, sky)),
            Sky::Open(sky) => {
                let clouds = self.pictures[eye as usize].as_ref();
                let clouds = clouds.map(|picture| &picture.group);
                Some(Behind::Open(self.open.as_ref()?, sky, clouds))
            }
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass, behind: Behind) {
        self.pipelines.draw(pass, behind);
    }

    /// Adds the sun's ghosts in the lens to a picture of the scene, with its depths.
    pub fn draw_ghosts(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        [picture, depth]: [&wgpu::TextureView; 2],
    ) {
        if let Some(open) = &self.open {
            let clouds = self.pictures[Eye::Camera as usize].as_ref();
            let clouds = clouds.map_or(&*self.cloudless.0, |made| &made.view);
            let pictures = [picture, depth, clouds];
            self.pipelines
                .open
                .draw_ghosts(device, encoder, frame, open, pictures);
        }
    }
}
