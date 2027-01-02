//! Drawing the ground: a grid of cells per tile, and the pictures laid over it.

mod cut;
mod loader;

use std::sync::OnceLock;

use assets::{PixelFormat, Texture};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Vec3};
use wgpu::util::{DeviceExt, TextureDataOrder};

use crate::camera::View;
use crate::levels::Params;
use crate::renderer::{self, Form, Renderer, Target, layout};
use crate::texture;

pub use cut::GroundCut;
use cut::HoleBounds;
pub use loader::GroundLoader;

/// Cells along each side of a tile.
const CELLS: usize = 128;
/// Vertices along each side.
const SIDE: usize = CELLS + 1;
/// Metres from one vertex to the next.
const SPACING: f32 = 8.0;
/// Parts of a cell that the place of a vertex is given in, so that holes can end inside one.
const AT: f32 = 256.0;
/// Metres along each side of a tile.
const TILE: f64 = 1024.0;
/// Width and height of the pictures in a palette.
const PICTURE: u32 = 256;
const PICTURE_MIPS: u32 = 9;

/// A ground texture: one picture, or eight that fit together at the edges.
pub type GroundPictures = Vec<Option<Texture>>;

/// The shape and the textures of a tile, 1024 m square.
pub struct GroundTileData {
    /// 129 rows of 129 from south to north, each from west to east, 8 m apart.
    pub points: Vec<GroundPoint>,
    /// 128 rows of 128: where the cell's layers are in `layers`.
    pub cells: Vec<std::ops::Range<u32>>,
    pub layers: Vec<GroundTileLayer>,
    /// Its shape instead of the one from `points`, if it has holes.
    pub cut: Option<GroundCut>,
}

#[derive(Debug, Clone, Copy)]
pub struct GroundPoint {
    pub height: f32,
    /// Metres upwards for each metre east and north.
    pub slope: [f32; 2],
}

/// A texture that shows in a cell.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct GroundTileLayer {
    /// Number in the palette, counted from 1.
    pub texture: u32,
    /// At the south-west, south-east, north-west and north-east corner.
    pub strengths: [i8; 4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Vertex {
    height: f32,
    /// East and north of the south-west corner, in parts of a cell: see [`AT`].
    at: [u16; 2],
    normal: [i16; 2],
}

/// Ground that can be seen at one time, with everything it needs to be drawn.
pub struct Ground {
    /// For 1, 2, 4 and 8 samples, without and with ambient occlusion, made when first drawn with.
    pipelines: [[OnceLock<wgpu::RenderPipeline>; 4]; 2],
    /// For its image in water.
    mirrored: OnceLock<wgpu::RenderPipeline>,
    palette_layout: wgpu::BindGroupLayout,
    tile_layout: wgpu::BindGroupLayout,
    /// For every level, each with half the detail of the one before.
    levels: Vec<(wgpu::Buffer, u32)>,
    /// What the camera sees, and its image in water.
    looks: [Look; 2],
    /// Where the tiles are that throw shadows.
    cast_origins: wgpu::Buffer,
    /// What the ground fades to beyond the widest level.
    distant: [f32; 3],
}

/// The tiles of a frame that throw shadows: the sphere around each, relative to the camera.
pub(crate) struct PlacedGround<'a> {
    ground: &'a Ground,
    tiles: Vec<(Vec3, f32, &'a GroundTile)>,
    eye: DVec3,
}

impl PlacedGround<'_> {
    /// Draws those that a shadow map `sees`, with the pipeline of [`cast_pipeline`] and its groups
    /// set.
    pub fn cast(&self, pass: &mut wgpu::RenderPass, sees: impl Fn(Vec3, f32) -> bool) {
        pass.set_vertex_buffer(1, self.ground.cast_origins.slice(..));
        for (index, (centre, radius, tile)) in (0..).zip(&self.tiles) {
            if sees(*centre, *radius) {
                // As fine as it is seen, or a coarser slope would darken a finer one.
                tile.draw(
                    &self.ground.levels,
                    pass,
                    self.eye,
                    centre.length() - radius,
                    index,
                );
            }
        }
    }
}

/// What differs between the ground and its image in water, which are drawn in the same frame.
struct Look {
    palette: wgpu::BindGroup,
    origins: wgpu::Buffer,
    /// The camera's place for the shader: see [`Params`].
    params: wgpu::Buffer,
}

impl Ground {
    /// Holes are only cut this near, in metres to each side: beyond, the original draws another
    /// mesh, which has none.
    const CUT_WITHIN: f64 = 1920.0;
    /// The finest level of detail in water.
    const MIRRORED_LEVEL: u32 = 4;
    /// The distance in metres up to which a tile has the most detail. Each level after that goes
    /// twice as far.
    const FULL_DETAIL: f32 = 1500.0;
    const LEVELS: u32 = 4;
    /// Tiles drawn in one frame at most.
    const MOST_TILES: usize = 4096;

    /// `textures` is the palette. A missing picture is shown grey. `detail` is the game's
    /// `dev/textures/detaillow.dds`, which the nearest levels have added to them; without it
    /// they stay as they are.
    pub fn new(renderer: &Renderer, textures: &[GroundPictures], detail: Option<&Texture>) -> Self {
        let device = renderer.device();
        let storage = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let palette_layout = layout(
            device,
            "ground palette",
            &[
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                storage,
                storage,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ],
        );
        let tile_layout = layout(device, "ground tile", &[storage, storage]);
        let levels = (0..Self::LEVELS)
            .map(|level| {
                let indices = indices(1 << level);
                let buffer = renderer.uploader().fixed_buffer(
                    "ground indices",
                    bytemuck::cast_slice(&indices),
                    wgpu::BufferUsages::INDEX,
                );
                (buffer, indices.len() as u32)
            })
            .collect();
        let buffer = |label, size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let params = [(); 2].map(|()| {
            let usage = wgpu::BufferUsages::UNIFORM;
            buffer("ground levels", size_of::<Params>(), usage)
        });
        let palettes = palettes(
            renderer,
            &palette_layout,
            textures,
            detail,
            params.each_ref(),
        );
        let [seen, mirrored] = params;
        let [seen_palette, mirrored_palette] = palettes;
        let looks =
            [(seen, seen_palette), (mirrored, mirrored_palette)].map(|(params, palette)| {
                let size = Self::MOST_TILES * size_of::<Vec3>();
                Look {
                    palette,
                    origins: buffer("ground origins", size, wgpu::BufferUsages::VERTEX),
                    params,
                }
            });
        Self {
            pipelines: Default::default(),
            mirrored: OnceLock::new(),
            palette_layout,
            tile_layout,
            levels,
            looks,
            cast_origins: buffer(
                "ground origins",
                Self::MOST_TILES * size_of::<Vec3>(),
                wgpu::BufferUsages::VERTEX,
            ),
            distant: [0.5; 3],
        }
    }

    /// Puts another palette in place of the first, as for another season. The tiles stay.
    pub fn set_pictures(
        &mut self,
        renderer: &Renderer,
        textures: &[GroundPictures],
        detail: Option<&Texture>,
    ) {
        let layout = &self.palette_layout;
        let params = self.looks.each_ref().map(|look| &look.params);
        let palettes = palettes(renderer, layout, textures, detail, params);
        for (look, palette) in self.looks.iter_mut().zip(palettes) {
            look.palette = palette;
        }
    }

    /// Sets the colour the ground fades to beyond 1.45 km: the terrain blueprint's
    /// `DistantTerrainColour`, or the winter one.
    pub fn set_distant(&mut self, colour: [f32; 3]) {
        self.distant = colour;
    }

    /// Puts the tiles where they throw shadows from.
    pub(crate) fn place<'a>(
        &'a self,
        renderer: &Renderer,
        view: &View,
        tiles: &[&'a GroundTile],
    ) -> PlacedGround<'a> {
        let tiles: Vec<_> = tiles
            .iter()
            .take(Self::MOST_TILES)
            .map(|&tile| {
                let (centre, radius) = tile.bounds(view.eye);
                (centre, radius, tile)
            })
            .collect();
        let origins = tiles.iter().map(|(.., tile)| tile.corner - view.eye);
        let origins: Vec<Vec3> = origins.map(|origin| origin.as_vec3()).collect();
        let bytes = bytemuck::cast_slice(&origins);
        renderer.queue().write_buffer(&self.cast_origins, 0, bytes);
        PlacedGround {
            ground: self,
            tiles,
            eye: view.eye,
        }
    }

    /// Draws the tiles that can be seen. The frame's bind group has to be set already.
    ///
    /// With `water`, the height of a surface, `view` is that of the camera's image in it, and only
    /// what lies above it is drawn.
    pub(crate) fn draw<'a>(
        &self,
        renderer: &Renderer,
        pass: &mut wgpu::RenderPass,
        view: &View,
        tiles: impl Iterator<Item = &'a GroundTile>,
        water: Option<f64>,
    ) {
        let mut visible: Vec<_> = tiles
            .filter_map(|tile| {
                let (centre, radius) = tile.bounds(view.eye);
                view.sees(centre, radius)
                    .then_some((centre.length() - radius, tile))
            })
            .collect();
        // What is near hides what is behind it.
        visible.sort_by(|a, b| a.0.total_cmp(&b.0));
        visible.truncate(Self::MOST_TILES);
        let origins: Vec<Vec3> = visible
            .iter()
            .map(|(_, tile)| (tile.corner - view.eye).as_vec3())
            .collect();
        let queue = renderer.queue();
        let look = &self.looks[usize::from(water.is_some())];
        let mut params = Params::new(view.eye, self.distant);
        if let Some(height) = water {
            params.first = Self::MIRRORED_LEVEL;
            params.floor = (height - view.eye.y) as f32;
        }
        queue.write_buffer(&look.origins, 0, bytemuck::cast_slice(&origins));
        queue.write_buffer(&look.params, 0, bytemuck::bytes_of(&params));

        let (made, fragment, form) = if water.is_some() {
            (&self.mirrored, "fragment_mirrored", Form::default())
        } else {
            let form = renderer.form();
            let made = &self.pipelines[usize::from(form.occluded)][form.samples.ilog2() as usize];
            (made, "fragment_ground", form)
        };
        let layouts = [&self.palette_layout, &self.tile_layout];
        pass.set_pipeline(made.get_or_init(|| pipeline(renderer, layouts, fragment, form)));
        pass.set_bind_group(1, &look.palette, &[]);
        pass.set_vertex_buffer(1, look.origins.slice(..));
        for (index, (distance, tile)) in (0..).zip(visible) {
            pass.set_bind_group(2, &tile.bind_group, &[]);
            tile.draw(&self.levels, pass, view.eye, distance, index);
        }
    }
}

/// How coarse to draw a tile that begins at this distance.
fn level(distance: f32) -> usize {
    let halvings = (distance / Ground::FULL_DETAIL).max(0.5).log2() + 1.0;
    (halvings as usize).min(Ground::LEVELS as usize - 1)
}

/// A tile of ground on the GPU.
pub struct GroundTile {
    corner: DVec3,
    lowest: f32,
    highest: f32,
    vertices: wgpu::Buffer,
    /// If it has holes, where they are, and its own triangles for every level of detail.
    cut: Option<(HoleBounds, Vec<(wgpu::Buffer, u32)>)>,
    bind_group: wgpu::BindGroup,
}

impl GroundTile {
    /// Draws its triangles with the origin of this `index`, as fine as for this `distance`. `whole` are those
    /// of every level for a tile without holes.
    fn draw(
        &self,
        whole: &[(wgpu::Buffer, u32)],
        pass: &mut wgpu::RenderPass,
        eye: DVec3,
        distance: f32,
        index: u32,
    ) {
        // The first vertices of one with holes are those it has without.
        let levels = self.cut_levels(eye).map_or(whole, Vec::as_slice);
        let (indices, count) = &levels[level(distance)];
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..*count, 0, index..index + 1);
    }

    /// The triangles with the holes left out, if any of those is near enough.
    fn cut_levels(&self, eye: DVec3) -> Option<&Vec<(wgpu::Buffer, u32)>> {
        let (bounds, levels) = self.cut.as_ref()?;
        let from = [eye.x - self.corner.x, eye.z - self.corner.z];
        is_near(bounds, from).then_some(levels)
    }

    /// A sphere around the tile, relative to `eye`.
    fn bounds(&self, eye: DVec3) -> (Vec3, f32) {
        let half = Vec3::new(
            TILE as f32 / 2.0,
            (self.highest - self.lowest) / 2.0,
            TILE as f32 / 2.0,
        );
        let low = self.corner + DVec3::Y * f64::from(self.lowest) - eye;
        (low.as_vec3() + half, half.length())
    }
}

/// Whether holes are near enough to be cut, seen `from` metres east and north of the tile's corner.
fn is_near([low, high]: &HoleBounds, from: [f64; 2]) -> bool {
    (0..2).all(|axis| {
        let nearest = from[axis].clamp(low[axis].into(), high[axis].into());
        (from[axis] - nearest).abs() < Ground::CUT_WITHIN
    })
}

/// The surface, then a copy of each edge let down to hide gaps between levels of detail.
fn vertices(points: &[GroundPoint]) -> Vec<Vertex> {
    const DROP: f32 = 20.0;
    let vertex = |index: usize, drop: f32| {
        let GroundPoint { height, slope } = points[index];
        let normal = Vec3::new(-slope[0], 1.0, -slope[1]).normalize();
        let pack = |v: f32| (v * f32::from(i16::MAX)).round() as i16;
        Vertex {
            height: height - drop,
            at: [index % SIDE, index / SIDE].map(|at| (at * AT as usize) as u16),
            normal: [pack(normal.x), pack(normal.z)],
        }
    };
    let surface = (0..SIDE * SIDE).map(|index| vertex(index, 0.0));
    let edges = (0..4)
        .flat_map(|edge| (0..SIDE).map(move |along| edge_point(edge, along)))
        .map(|index| vertex(index, DROP));
    surface.chain(edges).collect()
}

/// The vertex on an edge: south, north, west, east.
fn edge_point(edge: usize, along: usize) -> usize {
    match edge {
        0 => along,
        1 => CELLS * SIDE + along,
        2 => along * SIDE,
        _ => along * SIDE + CELLS,
    }
}

/// Triangles that use every `step`th vertex.
fn indices(step: usize) -> Vec<u32> {
    let mut indices = Vec::new();
    let mut square = |[a, b, c, d]: [usize; 4]| {
        indices.extend([a, b, c, c, b, d].map(|index| index as u32));
    };
    // ASSUMPTION(Q08): every square is split from its south-east to its north-west corner.
    for north in (0..CELLS).step_by(step) {
        for east in (0..CELLS).step_by(step) {
            let corner = north * SIDE + east;
            let next = corner + step * SIDE;
            square([corner, corner + step, next, next + step]);
        }
    }
    for edge in 0..4 {
        let lowered = SIDE * SIDE + edge * SIDE;
        for along in (0..CELLS).step_by(step) {
            let (from, to) = (edge_point(edge, along), edge_point(edge, along + step));
            let (from_low, to_low) = (lowered + along, lowered + along + step);
            // Seen from outside the tile.
            if matches!(edge, 0 | 3) {
                square([from_low, to_low, from, to]);
            } else {
                square([to_low, from_low, to, from]);
            }
        }
    }
    indices
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32, 1 => Uint16x2, 2 => Snorm16x2];
const ORIGIN_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![3 => Float32x3];

/// How a tile's vertices and the origins are laid out.
fn buffers() -> [Option<wgpu::VertexBufferLayout<'static>>; 2] {
    let layout = |stride: usize, step_mode, attributes| wgpu::VertexBufferLayout {
        array_stride: stride as u64,
        step_mode,
        attributes,
    };
    let vertex = wgpu::VertexStepMode::Vertex;
    let instance = wgpu::VertexStepMode::Instance;
    [
        Some(layout(size_of::<Vertex>(), vertex, &VERTEX_ATTRIBUTES)),
        Some(layout(size_of::<Vec3>(), instance, &ORIGIN_ATTRIBUTES)),
    ]
}

/// What draws the ground into the shadow maps.
pub(crate) fn cast_pipeline(
    device: &wgpu::Device,
    frame_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let source = concat!(include_str!("frame.wgsl"), include_str!("ground.wgsl"));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ground shadow"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    renderer::cast_pipeline(
        device,
        "ground shadow",
        &shader,
        [Some("cast_ground"), None],
        &[],
        &[Some(frame_layout)],
        &buffers(),
    )
}

fn pipeline(
    renderer: &Renderer,
    layouts: [&wgpu::BindGroupLayout; 2],
    fragment: &str,
    form: Form,
) -> wgpu::RenderPipeline {
    renderer.create_pipeline(&Target {
        label: "ground",
        shader: concat!(include_str!("frame.wgsl"), include_str!("ground.wgsl")),
        vertex: "vertex_ground",
        fragment,
        form,
        layouts: &layouts,
        buffers: &buffers(),
    })
}

/// The palette for each of `params`.
fn palettes(
    renderer: &Renderer,
    layout: &wgpu::BindGroupLayout,
    textures: &[GroundPictures],
    detail: Option<&Texture>,
    params: [&wgpu::Buffer; 2],
) -> [wgpu::BindGroup; 2] {
    let (device, queue) = (renderer.device(), renderer.queue());
    let most = device.limits().max_texture_array_layers;
    // They are small to begin with, so they only shrink when other textures shrink a lot.
    let largest = (renderer.uploader().largest_texture() / 4).clamp(1, PICTURE);
    let skipped = (PICTURE / largest).ilog2().min(PICTURE_MIPS - 1);
    let first = pixels_before(skipped);
    let mut data = Vec::new();
    let mut entries = Vec::new();
    let mut count = 0;
    for pictures in textures {
        if count + pictures.len() as u32 > most {
            break;
        }
        entries.push(count << 1 | u32::from(pictures.len() == 8));
        for picture in pictures {
            data.extend_from_slice(&pixels(picture.as_ref())[first..]);
            count += 1;
        }
    }
    if count == 0 {
        // A texture cannot be empty.
        data = pixels(None).split_off(first);
        entries.push(0);
        count = 1;
    }
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("ground pictures"),
            size: wgpu::Extent3d {
                width: PICTURE >> skipped,
                height: PICTURE >> skipped,
                depth_or_array_layers: count,
            },
            mip_level_count: PICTURE_MIPS - skipped,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        TextureDataOrder::LayerMajor,
        &data,
    );
    let pictures = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    });
    // Detail is added signed, so grey adds nothing.
    let detail = detail
        .and_then(|picture| texture::upload(device, queue, picture, u32::MAX))
        .unwrap_or_else(|| texture::solid(device, queue, [128, 128, 128, 255]));
    // The original sets no minifying filter for it, which Direct3D takes as nearest.
    let detail_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let storage = |contents| {
        let usage = wgpu::BufferUsages::STORAGE;
        renderer
            .uploader()
            .fixed_buffer("ground palette", contents, usage)
    };
    let entries = storage(bytemuck::cast_slice(&entries));
    let choices = choose_pictures().map(u32::from);
    let choices = storage(bytemuck::cast_slice(&choices));
    params.map(|params| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground palette"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&pictures),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entries.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: choices.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&detail.0),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&detail_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    })
}

/// The bytes of a picture's first `levels` mip levels.
fn pixels_before(levels: u32) -> usize {
    let side = |level: u32| (PICTURE >> level) as usize;
    (0..levels).map(|level| side(level).pow(2) * 4).sum()
}

/// All mip levels of a picture, with its detail in alpha. The detail is made from the lowest bits
/// of blue, separately for each level.
fn pixels(picture: Option<&Texture>) -> Vec<u8> {
    let size = |level: u32| (PICTURE >> level) as usize;
    let bytes = pixels_before(PICTURE_MIPS);
    // The original takes no other formats either.
    let usable = picture.filter(|t| matches!(t.format, PixelFormat::Bgra8 | PixelFormat::Bgrx8));
    let mips = usable.and_then(|texture| {
        let first = texture
            .mips
            .iter()
            .position(|mip| (mip.width, mip.height) == (PICTURE, PICTURE))?;
        Some(&texture.mips[first..])
    });
    let Some(mips) = mips else {
        return [128, 128, 128, 0].repeat(bytes / 4);
    };
    let mut pixels = Vec::with_capacity(bytes);
    for level in 0..PICTURE_MIPS {
        match mips.get(level as usize) {
            Some(mip) => {
                for &[b, g, r, _] in mip.data.as_chunks::<4>().0 {
                    pixels.extend([r, g, b, (b.wrapping_neg() & 31) * 8]);
                }
            }
            None => {
                // Average the level before.
                let above = size(level - 1);
                let start = pixels.len() - above * above * 4;
                for index in 0..size(level).pow(2) {
                    let (x, y) = (index % size(level) * 2, index / size(level) * 2);
                    for channel in 0..4 {
                        let sum: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                            .map(|(dx, dy)| start + ((y + dy) * above + x + dx) * 4 + channel)
                            .map(|at| u32::from(pixels[at]))
                            .iter()
                            .sum();
                        pixels.push((sum / 4) as u8);
                    }
                }
            }
        }
    }
    pixels
}

/// The colours of the edges of the eight pictures: south, east, north, west.
const EDGES: [[u8; 4]; 8] = [
    [0, 3, 1, 2],
    [1, 2, 1, 2],
    [0, 3, 0, 3],
    [1, 2, 0, 3],
    [0, 2, 1, 3],
    [1, 3, 1, 3],
    [0, 2, 0, 2],
    [1, 3, 0, 2],
];
const PATTERN: usize = 32;

/// Picks one of the eight pictures for each cell of a pattern that repeats, so that all edges fit.
fn choose_pictures() -> [u8; PATTERN * PATTERN] {
    let mut random = 0x2545_f491_u32;
    let mut pattern = [0; PATTERN * PATTERN];
    for north in 0..PATTERN {
        for east in 0..PATTERN {
            let at = |east: usize, north: usize| north * PATTERN + east;
            let south = (north > 0).then(|| pattern[at(east, north - 1)]);
            let west = (east > 0).then(|| pattern[at(east - 1, north)]);
            let next_north = (north == PATTERN - 1).then(|| pattern[at(east, 0)]);
            let next_east = (east == PATTERN - 1).then(|| pattern[at(0, north)]);
            let fits = |picture: &u8| {
                let edges = EDGES[usize::from(*picture)];
                // Each neighbour with our edge towards it, and its edge towards us.
                [
                    (south, 0, 2),
                    (west, 3, 1),
                    (next_north, 2, 0),
                    (next_east, 1, 3),
                ]
                .iter()
                .all(|&(neighbour, own, other)| {
                    neighbour.is_none_or(|n: u8| edges[own] == EDGES[usize::from(n)][other])
                })
            };
            let fitting: Vec<u8> = (0..8).filter(fits).collect();
            let fresh: Vec<u8> = fitting
                .iter()
                .copied()
                .filter(|&picture| Some(picture) != south && Some(picture) != west)
                .collect();
            let options = if fresh.is_empty() { &fitting } else { &fresh };
            // Xorshift
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            // There always is one: the edges of every picture add up to an even number.
            pattern[at(east, north)] = options[random as usize % options.len()];
        }
    }
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_together_everywhere() {
        let pattern = choose_pictures();
        let edges = |east: usize, north: usize| {
            EDGES[usize::from(pattern[north % PATTERN * PATTERN + east % PATTERN])]
        };
        for north in 0..PATTERN {
            for east in 0..PATTERN {
                assert_eq!(edges(east, north)[1], edges(east + 1, north)[3]);
                assert_eq!(edges(east, north)[2], edges(east, north + 1)[0]);
            }
        }
        let different: std::collections::HashSet<_> = pattern.iter().collect();
        assert_eq!(different.len(), 8);
    }

    #[test]
    fn detail_comes_from_the_lowest_bits_of_blue() {
        let data = [33, 2, 1, 9].repeat(256 * 256);
        let texture = Texture {
            format: PixelFormat::Bgra8,
            mips: vec![assets::Image {
                width: 256,
                height: 256,
                data,
            }],
        };
        let pixels = pixels(Some(&texture));
        assert_eq!(pixels[..4], [1, 2, 33, 31 * 8]);
        // The smallest level is made by averaging.
        assert_eq!(pixels[pixels.len() - 4..], [1, 2, 33, 31 * 8]);
        assert_eq!(pixels.len(), super::pixels(None).len());
    }

    #[test]
    fn triangles_face_up_and_edges_face_out() {
        let points = vec![
            GroundPoint {
                height: 0.0,
                slope: [0.0; 2]
            };
            SIDE * SIDE
        ];
        let vertices = vertices(&points);
        for step in [1, 8] {
            let indices = indices(step);
            let surface = (CELLS / step).pow(2) * 6;
            assert_eq!(indices.len(), surface + 4 * CELLS / step * 6);
            for (number, corners) in indices.chunks(3).enumerate() {
                let [a, b, c] = [0, 1, 2].map(|i| {
                    let vertex = vertices[corners[i] as usize];
                    Vec3::new(
                        f32::from(vertex.at[0]),
                        vertex.height,
                        f32::from(vertex.at[1]),
                    )
                });
                // Anticlockwise from the front in left-handed space, as in models.
                let normal = (c - a).cross(b - a).normalize();
                let outwards = match (number * 3).checked_sub(surface) {
                    None => Vec3::Y,
                    Some(index) => {
                        [Vec3::NEG_Z, Vec3::Z, Vec3::NEG_X, Vec3::X][index / (CELLS / step * 6)]
                    }
                };
                assert!(normal.dot(outwards) > 0.99, "{step} {number} {normal}");
            }
        }
    }

    #[test]
    fn far_tiles_are_coarser() {
        assert_eq!(
            [-700.0, 1499.0, 1501.0, 3001.0, 1e6].map(level),
            [0, 0, 1, 2, 3]
        );
    }
}
