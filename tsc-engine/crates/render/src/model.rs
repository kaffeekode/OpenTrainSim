//! Models on the GPU: vertices, materials, and where each copy of a model stands.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use assets::{AlphaBlend, Draw, Material, Model, NamedShaders, Technique};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat3, Mat4, Vec2, Vec3};

use crate::camera::View;
use crate::renderer::Uploader;
use crate::stages::{MAX_TEXTURES, StageProgram, first_pass_blend, later_passes, textures_used};
use crate::texture::GpuTexture;
use crate::windscreen::map_of;

mod bones;
mod cast;
mod mesh;
mod nodes;
pub(crate) use bones::{Bone, pose as pose_bones};
pub(crate) use cast::{Cast, CastShape, CastTest};
use mesh::Range;
pub(crate) use mesh::{INSTANCE_SLOT, Mesh, NOTHING, layouts};
pub use nodes::{NodePose, Nodes};

/// Where a copy of a model stands in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub position: DVec3,
    /// The directions of the model's X, Y and Z in the world, as long as it is stretched.
    pub axes: Mat3,
    /// Which row of its first and its second palette this copy has its colours from, as with
    /// people's clothes. Beyond the last row it begins again. Only [`Look::Palettes`] uses it.
    pub palettes: [u8; 2],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct MaterialUniform {
    specular_power: f32,
    specular_exponent: f32,
    reflection: f32,
    alpha_test: f32,
    highlight_mask: f32,
    reflection_mask: f32,
    scroll: [f32; 2],
    stages: StageProgram,
}

/// The size of what a material gives its shader.
pub(crate) const MATERIAL_BYTES: u64 = size_of::<MaterialUniform>() as u64;

/// The looks we can draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Look {
    /// Lit, and blended by how much of a pixel it covers.
    Wire,
    Lit,
    Unlit,
    /// A decal on an unlit surface: the texture as it is, without the corners' colours.
    UnlitDecal,
    /// With a second texture that says how much ambient light gets there.
    LightMapped,
    /// With highlights and reflections.
    Glossy,
    /// As [`Glossy`](Self::Glossy), with a normal map.
    Bumped,
    Glass,
    /// Lit, with water on it that bends the view: see `windscreen.rs`.
    WetGlass,
    /// The same while there is no water to bend anything.
    DryGlass,
    /// Lit. The first texture says how much of either palette there is (red and green) and how
    /// light it is (alpha), and the next two are the palettes.
    Palettes,
    /// By the texture stages of one of the game's named shaders.
    Stages,
    /// Lit, with the red of each corner for how much daylight gets there.
    Tunnel,
}

/// The shader name of a material for wires. Their corners are on the middle line, which the normal
/// points along. The second texture coordinate has the radius in metres, negative on one side, and
/// how much the surfaces face outwards: 1 for a round wire, less than 0 for one seen from inside.
/// The tangent is the average of their normals, which is zero for a round wire.
pub const WIRE_SHADER: &str = "OpenTrainSimWire";

/// How the corners of the triangles are placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Shape {
    Mesh,
    /// Each corner moved by up to four bones.
    Skinned,
    /// As modelled, but lit as if everything pointed up.
    Plant,
    /// All corners of a quad are at one point and the second texture coordinate moves them
    /// apart, always facing the camera. Lit as if pointing up.
    FacingCamera,
    /// As [`FacingCamera`](Self::FacingCamera), but only turning around the normal.
    AroundAxis,
    /// A wire, turned to the camera around its length: see [`WIRE_SHADER`].
    Wire,
}

/// Everything that needs its own pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PipelineKey {
    pub look: Look,
    pub shape: Shape,
    pub blend: AlphaBlend,
    pub depth_write: bool,
    pub two_sided: bool,
    /// Whether pixels are dropped by their alpha. The GPU is faster where none can be.
    pub cut_out: bool,
    pub mark: Mark,
    /// Which pass of a named shader with more than one. The others are 0.
    pub pass: u8,
    /// Whether the original draws it after its lighting pass, so that a [`Shade`](crate::Shade)
    /// does not darken it.
    pub forward: bool,
    /// For copies that are partly faded out: see [`NodePose::set_opacity`].
    pub faded: bool,
}

impl PipelineKey {
    /// For [`Look::WetGlass`]: all panes are drawn with the first, and then again with the second.
    pub fn of_panes(self, wet: bool) -> [Self; 2] {
        let last = if wet { Look::WetGlass } else { Look::DryGlass };
        let turns = [(Look::DryGlass, Mark::CountPanes), (last, Mark::LastPane)];
        turns.map(|(look, mark)| Self { look, mark, ..self })
    }
}

/// What a draw does with the mark that each pixel has for whether its surface is unlit. The
/// original blends decals into the surface's colour before it is lit, so they are as bright as
/// what they lie on: the text on a backlit screen does not darken with the cab. Every pixel begins
/// as lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Mark {
    Ignore,
    SetLit,
    SetUnlit,
    OnlyOnLit,
    OnlyOnUnlit,
    /// Counts the panes of glass over a pixel, in the other bits of the mark, and draws nothing.
    CountPanes,
    /// Draws only the last of those counted. Each pane shows the same scene behind it, so that the
    /// original's last one hides the others.
    LastPane,
}

/// When a draw happens. Each stage needs the ones before it to be finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Solid,
    /// Blended over the solid surface it lies on.
    Decal,
    /// From back to front.
    Sorted,
    /// Among the sorted ones, after the last that leaves its depth.
    Wire,
    /// From back to front, over everything else. It shows what is behind it itself.
    Glass,
    /// Never seen: it only throws a shadow.
    ShadowOnly,
}

/// How mirror-like a surface is. The strengths are fixed in the original's shaders.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Gloss {
    highlight: Strength,
    reflection: Strength,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Strength {
    amount: f32,
    /// Multiplied by the alpha of the texture.
    masked: bool,
}

impl Strength {
    const NONE: Self = Self::even(0.0);

    const fn even(amount: f32) -> Self {
        Self {
            amount,
            masked: false,
        }
    }

    const fn masked(amount: f32) -> Self {
        Self {
            amount,
            masked: true,
        }
    }
}

/// How to draw a material.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Style<'a> {
    key: PipelineKey,
    stage: Stage,
    gloss: Gloss,
    /// For [`Look::Stages`].
    technique: Option<&'a Technique>,
    /// The shadow it throws, if any.
    cast: Option<Cast>,
}

/// Which materials of the model draw anything under a Z sorter.
fn under_sorter(materials: usize, draws: &[Draw]) -> Vec<bool> {
    let mut under = vec![false; materials];
    for draw in draws.iter().filter(|draw| draw.sort.is_some()) {
        under[draw.material] = true;
    }
    under
}

/// `None` if the material is never visible. `named` are the game's named shaders, and `sorted`
/// is whether the material is [under a Z sorter](under_sorter).
fn style<'a>(material: &Material, named: &'a NamedShaders, sorted: bool) -> Option<Style<'a>> {
    let shader = material.shader.to_ascii_lowercase();
    let mut key = PipelineKey {
        look: Look::Lit,
        shape: Shape::Mesh,
        blend: material.blend,
        depth_write: material.depth_write,
        two_sided: material.two_sided,
        cut_out: material.alpha_test.is_some(),
        mark: Mark::Ignore,
        pass: 0,
        forward: false,
        faded: false,
    };
    let mut stage = if key.blend == AlphaBlend::None {
        Stage::Solid
    } else {
        Stage::Sorted
    };
    let mut gloss = Gloss::default();
    let mut glossy = |look, highlight, reflection| {
        gloss = Gloss {
            highlight,
            reflection,
        };
        look
    };
    let (none, even, masked) = (Strength::NONE, Strength::even, Strength::masked);
    match shader.strip_suffix(".fx").unwrap_or(&shader) {
        _ if !material.visible => return None,
        // The second is for a way of casting shadows that the game no longer has.
        "invisible" | "stencilshadow" => return None,
        "trainshadowonly" | "trainshadowonlydiffuse" => stage = Stage::ShadowOnly,
        // Blended by how much of each pixel the wire covers.
        "opentrainsimwire" => {
            (key.look, key.shape) = (Look::Wire, Shape::Wire);
            key.two_sided = true;
            key.blend = AlphaBlend::Blend;
            key.depth_write = false;
            stage = Stage::Wire;
        }
        "trainlightmapwithdiffuse" => key.look = Look::LightMapped,
        "trainbumpspecenvmask" => key.look = glossy(Look::Bumped, masked(1.0), masked(0.3)),
        "trainbumpspecenv" => key.look = glossy(Look::Bumped, masked(1.0), even(0.3)),
        "trainbumpspecmask" => key.look = glossy(Look::Bumped, masked(1.0), none),
        "trainbumpspec" => key.look = glossy(Look::Bumped, even(1.0), none),
        "trainbumpenvmask" => key.look = glossy(Look::Bumped, none, masked(0.5)),
        "trainbumpenv" => key.look = glossy(Look::Bumped, none, even(0.5)),
        "trainspecenvmask" => key.look = glossy(Look::Glossy, masked(1.0), masked(0.2)),
        "trainspecenv" => key.look = glossy(Look::Glossy, even(1.0), even(0.2)),
        "trainenv" => key.look = glossy(Look::Glossy, none, even(0.2)),
        // The names are spelled so. Their normal maps are not used, as with "skinnormal".
        "skindiffusepallete2" | "skinnormalpallete2" | "trainbasicobjectdiffusepallete2" => {
            key.look = Look::Palettes;
        }
        "lofttunneltexdiff" | "lofttunneltexdifftrans" | "lofttunnelbumpspec" => {
            key.look = Look::Tunnel;
        }
        "trainpostdppobjectdiffuse" => key.forward = true,
        "trainflora" => key.shape = Shape::Plant,
        // These two do the same in the original too.
        "trainuprightviewfacingflora" | "trainviewfacingflora" => key.shape = Shape::FacingCamera,
        "prelitperpaxisviewspaceoffset" => {
            (key.look, key.shape) = (Look::Unlit, Shape::AroundAxis);
        }
        // The glow of a lamp. Whether it shows is up to the night-only node it sits in.
        "prelitviewspaceoffset" => (key.look, key.shape) = (Look::Unlit, Shape::FacingCamera),
        // The rest of the `.fx` shaders here blend whatever the material says.
        "trainglass" => {
            key.look = glossy(Look::Glass, even(1.0), none);
            key.blend = AlphaBlend::Blend;
            key.depth_write = false;
            key.two_sided = false;
            stage = Stage::Sorted;
        }
        "trainglassweathereffects" => {
            key.look = Look::WetGlass;
            key.blend = AlphaBlend::Blend;
            key.depth_write = false;
            stage = Stage::Glass;
        }
        "traindecal" => {
            key.blend = AlphaBlend::Blend;
            stage = Stage::Decal;
        }
        name if name.starts_with("unlit")
            || name.starts_with("prelit")
            || name.ends_with("unlit") =>
        {
            key.look = Look::Unlit;
        }
        // Plain lighting is also the fallback, so that no model is invisible.
        _ => {}
    }
    // The game draws the older materials that it does not replace by their named shader: animated
    // ones and those under a Z sorter, which the blended ones all are. A material without an alpha
    // mode takes the blend of the first pass (spec: formats/shaders.md). The shape stays as above.
    let kept = material.blend != AlphaBlend::None || sorted || material.animated;
    let technique = named
        .get(&material.shader)
        .filter(|_| kept && !shader.ends_with(".fx"))
        .and_then(|shader| shader.technique());
    if let Some(technique) = technique {
        key.look = Look::Stages;
        key.forward = true;
        if key.blend == AlphaBlend::None
            && let Some(blend) = first_pass_blend(technique)
        {
            key.blend = blend;
            stage = Stage::Sorted;
        }
    }
    Some(Style {
        key,
        stage,
        gloss,
        technique,
        cast: Cast::of(&shader, &key, stage),
    })
}

/// The extra draws for the later passes of a named shader. They come after everything solid,
/// and after the first pass, which has the same sort point.
fn later_pass_keys(key: PipelineKey, technique: Option<&Technique>) -> Vec<PipelineKey> {
    technique.map_or_else(Vec::new, |technique| {
        later_passes(technique)
            .into_iter()
            .map(|(pass, blend)| PipelineKey {
                pass,
                blend,
                depth_write: false,
                mark: Mark::Ignore,
                ..key
            })
            .collect()
    })
}

/// The pipelines a draw needs, now that it is known in which stage it is.
fn passes(key: PipelineKey, stage: Stage) -> Vec<PipelineKey> {
    let with = |look, mark| PipelineKey { look, mark, ..key };
    match stage {
        Stage::Solid if key.look == Look::Unlit => vec![with(key.look, Mark::SetUnlit)],
        // Nothing is marked yet where these are drawn: see `plan`.
        Stage::Solid => vec![with(key.look, Mark::Ignore)],
        // Only one of them shows in each pixel.
        Stage::Decal => vec![
            with(key.look, Mark::OnlyOnLit),
            with(Look::UnlitDecal, Mark::OnlyOnUnlit),
        ],
        Stage::Sorted | Stage::Wire | Stage::Glass | Stage::ShadowOnly => vec![key],
    }
}

fn material_uniform(material: &Material, style: &Style) -> MaterialUniform {
    let gloss = style.gloss;
    let mask = |strength: Strength| if strength.masked { 1.0 } else { 0.0 };
    // Stages move their own coordinates.
    let scrolls =
        material.shader.to_ascii_lowercase().contains("uvoffset") && style.technique.is_none();
    MaterialUniform {
        specular_power: material.specular_power * gloss.highlight.amount,
        specular_exponent: material.custom[0],
        reflection: gloss.reflection.amount,
        alpha_test: material
            .alpha_test
            .map_or(-1.0, |reference| f32::from(reference) / 255.0),
        highlight_mask: mask(gloss.highlight),
        reflection_mask: mask(gloss.reflection),
        scroll: if scrolls { material.scroll } else { [0.0; 2] },
        stages: style
            .technique
            .map(|technique| StageProgram::new(technique, material.scroll))
            .unwrap_or_default(),
    }
}

/// A material on the GPU.
#[derive(Clone)]
pub(crate) struct GpuMaterial {
    /// One for each texture it shows in turn. Never empty.
    frames: Vec<wgpu::BindGroup>,
    frames_per_second: f32,
    /// Kept so that it is known which textures are in use.
    _textures: Vec<GpuTexture>,
}

impl GpuMaterial {
    /// `time` is in seconds.
    pub fn at(&self, time: f64) -> &wgpu::BindGroup {
        &self.frames[frame_at(time, self.frames_per_second, self.frames.len())]
    }
}

/// Which of `count` frames to show.
fn frame_at(time: f64, per_second: f32, count: usize) -> usize {
    (time * f64::from(per_second)).rem_euclid(count as f64) as usize % count
}

/// Puts the materials of one model on the GPU, and each texture they share once.
struct Textures<'a, F> {
    uploader: &'a Uploader,
    load: F,
    found: HashMap<String, Option<GpuTexture>>,
}

impl<'a, F: FnMut(&str) -> Option<GpuTexture>> Textures<'a, F> {
    fn new(uploader: &'a Uploader, load: F) -> Self {
        Self {
            uploader,
            load,
            found: HashMap::new(),
        }
    }

    fn get(&mut self, name: Option<&String>, fallback: &GpuTexture) -> GpuTexture {
        let Some(name) = name else {
            return fallback.clone();
        };
        let load = &mut self.load;
        let found = self.found.entry(name.to_lowercase());
        let found = found.or_insert_with(|| load(name)).clone();
        found.unwrap_or_else(|| fallback.clone())
    }

    fn material(&mut self, material: &Material, style: &Style) -> GpuMaterial {
        let uploader = self.uploader;
        let mut others: [GpuTexture; MAX_TEXTURES - 1] =
            std::array::from_fn(|_| uploader.white.clone());
        match (style.key.look, style.technique) {
            (Look::Bumped, _) => {
                others[0] = self.get(material.textures.get(1), &uploader.flat_normal);
            }
            (Look::LightMapped, _) => {
                others[0] = self.get(material.textures.get(1), &uploader.white);
            }
            (Look::WetGlass, _) => {
                others[0] = uploader.water_maps[map_of(&material.name)].clone();
            }
            (Look::Palettes, _) => {
                for (slot, other) in others.iter_mut().take(2).enumerate() {
                    *other = self.get(material.textures.get(slot + 1), &uploader.grey);
                }
            }
            (Look::Stages, Some(technique)) => {
                let used = textures_used(technique);
                for (slot, other) in others.iter_mut().enumerate() {
                    if used[slot + 1] {
                        *other = self.get(material.textures.get(slot + 1), &uploader.white);
                    }
                }
            }
            _ => {}
        }
        let uniform = material_uniform(material, style);
        let (frames_per_second, names) = match &material.frames {
            Some(frames) => (
                frames.per_second,
                frames.textures.iter().map(Some).collect(),
            ),
            None => (0.0, vec![material.textures.first()]),
        };
        let mut textures = others.to_vec();
        let frames = names
            .into_iter()
            .map(|name| {
                let first = self.get(name, &uploader.grey);
                let [second, third, fourth] = &others;
                let group = uploader.material_bind_group(
                    bytemuck::bytes_of(&uniform),
                    [&first, second, third, fourth],
                );
                textures.push(first);
                group
            })
            .collect();
        GpuMaterial {
            frames,
            frames_per_second,
            _textures: textures,
        }
    }
}

#[derive(Clone)]
pub(crate) struct GpuDraw {
    pub key: PipelineKey,
    pub stage: Stage,
    /// The shadow it throws, if any.
    pub cast: Option<Cast>,
    pub material: usize,
    /// Which map of water it shows, if it is glass.
    pub water_map: usize,
    pub node: Option<usize>,
    /// What moves its corners, if it is skinned.
    pub bones: Arc<[Bone]>,
    pub range: Range,
    lod: Vec<Lod>,
    /// In the model's space.
    sort_point: Vec3,
    /// A sphere around it in its node's space.
    centre: Vec3,
    radius: f32,
    /// How far the shader can move a corner from there, in metres.
    spread: f32,
}

/// Limits to the depth in the picture at which something shows.
#[derive(Clone)]
struct Lod {
    /// In the model's space.
    point: Vec3,
    further_than: f32,
    nearer_than: f32,
}

/// Whether areas are planted with what has the material: not with shadows, nor with what the older
/// materials blend.
fn can_be_planted(material: &Material) -> bool {
    let shadow = material.name.get(..6);
    material.blend == AlphaBlend::None && !shadow.is_some_and(|s| s.eq_ignore_ascii_case("shadow"))
}

/// A model on the GPU, to be drawn any number of times.
pub struct GpuModel {
    pub(crate) mesh: Arc<Mesh>,
    /// `None` where nothing is ever drawn.
    pub(crate) materials: Vec<Option<GpuMaterial>>,
    /// [`under_sorter`] for each material.
    under_sorter: Vec<bool>,
    /// [`can_be_planted`] for each material.
    plantable: Vec<bool>,
    pub(crate) draws: Vec<GpuDraw>,
    nodes: Arc<Nodes>,
    /// Around everything, in the model's space.
    centre: Vec3,
    radius: f32,
    /// Nothing shows further away than this.
    visible_to: f32,
    /// Nothing was left out for lack of room.
    whole: bool,
    /// Its levels of detail go by [`View::detail`].
    scaled: bool,
    /// The generation of the pipelines among which all of its own are.
    pub(crate) prepared: AtomicU32,
}

/// Finds out whether a model was made with everything it needs.
struct Check {
    refusals: u32,
    missing: Cell<bool>,
}

impl Check {
    fn new(uploader: &Uploader) -> Self {
        Self {
            refusals: uploader.refusals(),
            missing: Cell::new(false),
        }
    }

    /// `load`, noting when it has no answer.
    fn loader(
        &self,
        mut load: impl FnMut(&str) -> Option<GpuTexture>,
    ) -> impl FnMut(&str) -> Option<GpuTexture> {
        move |name| {
            let found = load(name);
            self.missing.set(self.missing.get() || found.is_none());
            found
        }
    }

    /// Another thread may have been refused something meanwhile, or a texture may be missing for
    /// another reason. That does no harm: the model is then loaded again for nothing.
    fn is_whole(&self, uploader: &Uploader) -> bool {
        let now = uploader.refusals();
        now == self.refusals && !(self.missing.get() && now > 0)
    }
}

impl GpuModel {
    /// No point of the model at rest is further than this from its origin.
    pub fn reach(&self) -> f32 {
        self.centre.length() + self.radius
    }

    /// Uploads a model. `load_texture` gets each texture name once; where it has no answer, a
    /// plain grey, a flat normal map or a light map without shade is used. A model there is no room
    /// for on the GPU draws nothing.
    pub fn new(
        uploader: &Uploader,
        model: &Model,
        load_texture: impl FnMut(&str) -> Option<GpuTexture>,
    ) -> Self {
        let check = Check::new(uploader);
        let load_texture = check.loader(load_texture);
        let named = uploader.named_shaders();
        let under_sorter = under_sorter(model.materials.len(), &model.draws);
        let styles: Vec<_> = model
            .materials
            .iter()
            .zip(&under_sorter)
            .map(|(material, &sorted)| style(material, named, sorted))
            .collect();
        let mut textures = Textures::new(uploader, load_texture);
        let materials = model.materials.iter().zip(&styles);
        // Nothing draws with one that has no style, so its textures are not worth loading.
        let materials = materials
            .map(|(material, style)| Some(textures.material(material, style.as_ref()?)))
            .collect();

        let nodes = Nodes::new(model);
        let in_model = |point: [f32; 3], node: Option<usize>| {
            nodes
                .node_matrix(node, None)
                .transform_point3(Vec3::from(point))
        };
        // The draws of the file that show, each with what draws it and when.
        let seen: Vec<_> = model
            .draws
            .iter()
            .enumerate()
            .filter_map(|(number, draw)| {
                let mut style = styles[draw.material]?;
                if !draw.bones.is_empty() && style.key.shape == Shape::Mesh {
                    style.key.shape = Shape::Skinned;
                    let shape = CastShape::Skinned;
                    style.cast = style.cast.map(|cast| Cast { shape, ..cast });
                }
                // The model can ask for sorting where the material does not blend.
                let stage = if draw.sort.is_some() && style.stage != Stage::ShadowOnly {
                    Stage::Sorted
                } else {
                    style.stage
                };
                // One shadow is enough, whatever it takes to draw it.
                let cast = (0..).map(|pass| style.cast.filter(|_| pass == 0));
                let first = passes(style.key, stage).into_iter().zip(cast);
                let first = first.map(|(key, cast)| (key, stage, cast));
                let later = later_pass_keys(style.key, style.technique).into_iter();
                let later = later.map(|key| (key, Stage::Sorted, None));
                Some((number, first.chain(later).collect::<Vec<_>>()))
            })
            .collect();
        let keys: Vec<(usize, Vec<PipelineKey>)> = seen
            .iter()
            .map(|(number, passes)| (*number, passes.iter().map(|(key, ..)| *key).collect()))
            .collect();
        for &key in keys.iter().flat_map(|(_, keys)| keys) {
            uploader.pipelines.prepare(key);
        }
        let mesh = Mesh::new(uploader, model, &keys);
        let (mesh, ranges) = mesh.unwrap_or_else(|| (Mesh::empty(uploader), Vec::new()));
        let draws: Vec<_> = seen
            .into_iter()
            .zip(ranges)
            .flat_map(|((number, passes), range)| {
                let passes = passes.into_iter();
                passes.map(move |(key, stage, cast)| (number, range, key, stage, cast))
            })
            .map(|(number, range, key, stage, cast)| {
                let draw = &model.draws[number];
                let (centre, radius, spread) = draw_bounds(model, draw, key.shape);
                GpuDraw {
                    key,
                    centre,
                    radius,
                    spread,
                    stage,
                    cast,
                    material: draw.material,
                    water_map: map_of(&model.materials[draw.material].name),
                    node: draw.transform,
                    bones: match key.shape {
                        Shape::Skinned => bones::of_draw(model, draw),
                        _ => Arc::default(),
                    },
                    range,
                    lod: draw
                        .lod
                        .iter()
                        .map(|range| Lod {
                            point: in_model(range.point, range.transform),
                            further_than: range.further_than.unwrap_or(f32::NEG_INFINITY),
                            nearer_than: range.nearer_than,
                        })
                        .collect(),
                    sort_point: draw.sort.map_or_else(
                        || in_model([0.0; 3], draw.transform),
                        |sort| in_model(sort.point, sort.transform),
                    ),
                }
            })
            .collect();

        let (centre, mut radius) = bounds(model, &nodes);
        if draws.iter().any(|draw| !draw.bones.is_empty()) {
            // Its animations take a figure out of the sphere it has at rest: at most 1.41 times as
            // far, of the 65 that play one in a large install.
            radius *= 1.5;
        }
        Self {
            mesh: Arc::new(mesh),
            materials,
            under_sorter,
            plantable: model.materials.iter().map(can_be_planted).collect(),
            visible_to: visible_to(&draws),
            draws,
            nodes: Arc::new(nodes),
            centre,
            radius,
            whole: check.is_whole(uploader),
            scaled: true,
            prepared: AtomicU32::default(),
        }
    }

    /// This model with its detail picked by the plain depth, whatever the view, as for track: its
    /// levels are cut to fit that.
    pub fn with_plain_detail(self) -> Self {
        Self {
            scaled: false,
            ..self
        }
    }

    /// This model with other textures and some of its draws left out, as for lettering. It shares
    /// the triangles, and every material that is the same in `before`, which this model was made
    /// with, and `after`. `shows` tells whether what hangs from a node is drawn.
    pub fn dressed(
        &self,
        uploader: &Uploader,
        before: &[Material],
        after: &[Material],
        shows: impl Fn(Option<usize>) -> bool,
        load_texture: impl FnMut(&str) -> Option<GpuTexture>,
    ) -> Self {
        let check = Check::new(uploader);
        let load_texture = check.loader(load_texture);
        let named = uploader.named_shaders();
        let mut textures = Textures::new(uploader, load_texture);
        let materials = self.materials.iter().zip(before.iter().zip(after));
        let materials = materials
            .zip(&self.under_sorter)
            .map(|((own, (before, after)), &sorted)| {
                let own = own.as_ref()?;
                let style = (before != after).then(|| style(after, named, sorted));
                let style = style.flatten();
                Some(style.map_or_else(|| own.clone(), |style| textures.material(after, &style)))
            })
            .collect();
        let draws = self.draws.iter().filter(|draw| shows(draw.node));
        let draws: Vec<_> = draws.cloned().collect();
        Self {
            mesh: self.mesh.clone(),
            materials,
            under_sorter: self.under_sorter.clone(),
            plantable: self.plantable.clone(),
            visible_to: visible_to(&draws),
            draws,
            nodes: self.nodes.clone(),
            centre: self.centre,
            radius: self.radius,
            whole: self.whole && check.is_whole(uploader),
            scaled: self.scaled,
            prepared: AtomicU32::default(),
        }
    }

    /// Whether nothing of it was left out because the GPU was full. If something was, it is worth
    /// loading again once there is room.
    pub fn is_whole(&self) -> bool {
        self.whole
    }

    /// Whether another model was made from it with [`dressed`](Self::dressed), and is still there.
    pub fn shares_mesh(&self) -> bool {
        Arc::strong_count(&self.mesh) > 1
    }

    /// What can be moved and hidden in each copy of it.
    pub fn nodes(&self) -> &Arc<Nodes> {
        &self.nodes
    }

    /// Shows or hides a node in every copy, with everything below it. Returns whether there is
    /// such a node.
    pub fn set_visible(&mut self, name: &str, visible: bool) -> bool {
        Arc::make_mut(&mut self.nodes).set_visible(name, visible)
    }

    /// How near a copy of the model comes to the camera, and the matrix from it to the space
    /// around the camera. `None` if the copy cannot be seen.
    pub(crate) fn place(&self, placement: &Placement, view: &View) -> Option<(f32, Mat4)> {
        let axes = placement.axes;
        let offset = (placement.position - view.eye).as_vec3();
        let stretch = axes.x_axis.length_squared();
        let stretch = stretch.max(axes.y_axis.length_squared());
        let stretch = stretch.max(axes.z_axis.length_squared()).sqrt();
        let (centre, radius) = (offset + axes * self.centre, self.radius * stretch);
        // The points that distances are measured from can be anywhere in the model.
        let reach = self.visible_to / self.detail(view) + 2.0 * radius;
        (centre.dot(view.ahead) <= reach && view.sees(centre, radius)).then(|| {
            let matrix = Mat4::from_mat3_translation(axes, offset);
            (centre.length() - radius, matrix)
        })
    }

    /// `place` is a matrix from [`place`](Self::place). Detail goes by how deep in the picture
    /// something is and not by how far away, so turning the camera can change it, as in the game
    /// (`cHcSGNodeLODSelector::Draw` 0x180769B80).
    pub(crate) fn shows(
        &self,
        draw: &GpuDraw,
        place: &Mat4,
        view: &View,
        pose: Option<&NodePose>,
        night: bool,
    ) -> bool {
        let depth = |point: Vec3| place.transform_point3(point).dot(view.ahead);
        self.shows_by(draw, view, pose, night, depth)
    }

    /// As [`shows`](Self::shows), with the depth that each point of the model counts as having.
    pub(crate) fn shows_by(
        &self,
        draw: &GpuDraw,
        view: &View,
        pose: Option<&NodePose>,
        night: bool,
        depth: impl Fn(Vec3) -> f32,
    ) -> bool {
        self.nodes.is_visible(draw.node, pose, night)
            && draw.lod.iter().all(|range| {
                let depth = depth(range.point) * self.detail(view);
                depth <= range.nearer_than && depth > range.further_than
            })
    }

    /// A sphere around a copy, relative to the camera.
    pub(crate) fn sphere(&self, placement: &Placement, view: &View) -> (Vec3, f32) {
        let offset = (placement.position - view.eye).as_vec3();
        (
            offset + placement.axes * self.centre,
            self.radius * stretch(&placement.axes),
        )
    }

    /// Whether a draw shows in a copy whose level of detail is given, as if every point that
    /// distances are measured from were at this one.
    pub(crate) fn shows_at(&self, draw: &GpuDraw, distance: f32, night: bool) -> bool {
        self.nodes.is_visible(draw.node, None, night)
            && draw
                .lod
                .iter()
                .all(|range| distance <= range.nearer_than && distance > range.further_than)
    }

    /// Whether areas are planted with what has a material (spec: `formats/asset-blocks.md`).
    pub(crate) fn can_be_planted(&self, material: usize) -> bool {
        self.plantable[material]
    }

    /// How many materials the file has.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    /// What [`shows`](Self::shows) says for many copies as the model has them, if it is the same
    /// for all. `depths` gives the least and the most depth that a point of the model has among
    /// them.
    pub(crate) fn shows_between(
        &self,
        draw: &GpuDraw,
        view: &View,
        night: bool,
        depths: impl Fn(Vec3) -> [f32; 2],
    ) -> Option<bool> {
        if !self.nodes.is_visible(draw.node, None, night) {
            return Some(false);
        }
        let detail = self.detail(view);
        let mut all = true;
        for range in &draw.lod {
            let [least, most] = depths(range.point).map(|depth| depth * detail);
            if least > range.nearer_than || most <= range.further_than {
                return Some(false);
            }
            all &= most <= range.nearer_than && least > range.further_than;
        }
        all.then_some(true)
    }

    /// As [`reach`](Self::reach), with all that shaders move.
    pub(crate) fn full_reach(&self) -> f32 {
        let draws = self.draws.iter().map(|draw| {
            let (centre, radius) = draw.sphere(&self.nodes.node_matrix(draw.node, None));
            centre.length() + radius
        });
        draws.fold(self.reach(), f32::max)
    }

    fn detail(&self, view: &View) -> f32 {
        if self.scaled { view.detail } else { 1.0 }
    }

    /// Distance from the camera, for sorting.
    pub(crate) fn sort_distance(&self, draw: &GpuDraw, place: &Mat4) -> f32 {
        place.transform_point3(draw.sort_point).length()
    }
}

impl GpuDraw {
    /// How far each of its levels of detail goes.
    pub(crate) fn reaches(&self) -> impl Iterator<Item = f32> {
        self.lod.iter().map(|range| range.nearer_than)
    }

    /// The centre and radius of a sphere around it. `matrix` is from its node to the space around
    /// the camera.
    pub(crate) fn sphere(&self, matrix: &Mat4) -> (Vec3, f32) {
        let radius = self.radius * stretch(&Mat3::from_mat4(*matrix)) + self.spread;
        (matrix.transform_point3(self.centre), radius)
    }

    fn visible_to(&self) -> f32 {
        let limits = self.lod.iter().map(|range| range.nearer_than);
        limits.fold(f32::INFINITY, f32::min)
    }
}

/// How much longer `axes` make anything at most.
pub(crate) fn stretch(axes: &Mat3) -> f32 {
    let axes = [axes.x_axis, axes.y_axis, axes.z_axis];
    // The longest axis if they are at right angles, and never too little if they are not.
    let most = axes
        .map(|axis| axes.iter().map(|other| axis.dot(*other).abs()).sum())
        .into_iter()
        .fold(0.0, f32::max);
    most.sqrt()
}

/// The distance beyond which none of the draws shows.
fn visible_to(draws: &[GpuDraw]) -> f32 {
    draws.iter().map(GpuDraw::visible_to).fold(0.0, f32::max)
}

/// The centre and radius of a sphere around the vertices of a draw, and how far its shader can
/// move them.
fn draw_bounds(model: &Model, draw: &assets::Draw, shape: Shape) -> (Vec3, f32, f32) {
    let vertices = &model.vertex_buffers[draw.vertex_buffer].vertices;
    let range = draw.first_index as usize..(draw.first_index + draw.index_count) as usize;
    let used = || {
        let indices = model.indices[range.clone()].iter();
        indices.map(|&index| &vertices[(draw.base_vertex + index) as usize])
    };
    let (mut min, mut max, mut spread) = (Vec3::INFINITY, Vec3::NEG_INFINITY, 0.0_f32);
    for vertex in used() {
        let point = Vec3::from(vertex.position);
        (min, max) = (min.min(point), max.max(point));
        match shape {
            Shape::FacingCamera | Shape::AroundAxis => {
                spread = spread.max(Vec2::from(vertex.uv[1]).length());
            }
            Shape::Wire => spread = spread.max(vertex.uv[1][0].abs()),
            Shape::Mesh | Shape::Skinned | Shape::Plant => {}
        }
    }
    if min.x > max.x {
        return (Vec3::ZERO, 0.0, 0.0);
    }
    let centre = (min + max) / 2.0;
    let radius = used()
        .map(|vertex| centre.distance(Vec3::from(vertex.position)))
        .fold(0.0, f32::max);
    (centre, radius, spread)
}

/// The centre and radius of a sphere around all vertices.
fn bounds(model: &Model, nodes: &Nodes) -> (Vec3, f32) {
    let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for draw in &model.draws {
        let vertices = &model.vertex_buffers[draw.vertex_buffer].vertices;
        let to_model = nodes.node_matrix(draw.transform, None);
        let range = draw.first_index as usize..(draw.first_index + draw.index_count) as usize;
        for &index in &model.indices[range] {
            let vertex = &vertices[(draw.base_vertex + index) as usize];
            let mut point = Vec3::from(vertex.position);
            point = to_model.transform_point3(point);
            // Shaders that face the camera move corners by the second texture coordinate.
            // For others it is small, so this only makes the sphere a little large.
            let spread = vertex.uv[1].map(f32::abs).iter().sum::<f32>();
            let spread = Vec3::splat(if spread < 100.0 { spread } else { 0.0 });
            min = min.min(point - spread);
            max = max.max(point + spread);
        }
    }
    if min.x > max.x {
        return (Vec3::ZERO, 0.0);
    }
    ((min + max) / 2.0, (max - min).length() / 2.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sphere_of_a_draw_moves_and_grows_with_its_node() {
        let draw = GpuDraw {
            key: style(&material("TrainBasicObjectDiffuse.fx"), &NONE, false)
                .unwrap()
                .key,
            stage: Stage::Solid,
            cast: None,
            material: 0,
            water_map: 0,
            node: None,
            bones: Arc::default(),
            range: Range::default(),
            lod: Vec::new(),
            sort_point: Vec3::ZERO,
            centre: Vec3::X,
            radius: 2.0,
            spread: 0.5,
        };
        let moved = Mat4::from_translation(Vec3::Y);
        let (centre, radius) = draw.sphere(&moved);
        assert!(centre.distance(Vec3::new(1.0, 1.0, 0.0)) < 1e-5 && (radius - 2.5).abs() < 1e-5);
        let (_, radius) = draw.sphere(&(moved * Mat4::from_scale(Vec3::new(1.0, 3.0, 1.0))));
        assert!((radius - 6.5).abs() < 1e-5);
        // A sheared node stretches more than its longest axis.
        let sheared = Mat4::from_cols(
            Vec3::X.extend(0.0),
            Vec3::new(1.0, 1.0, 0.0).extend(0.0),
            Vec3::Z.extend(0.0),
            Vec3::ZERO.extend(1.0),
        );
        let farthest = sheared.transform_vector3(Vec3::new(1.0, 1.0, 0.0).normalize() * 2.0);
        assert!(draw.sphere(&sheared).1 >= farthest.length() + 0.5);
    }

    use super::*;

    static NONE: std::sync::LazyLock<NamedShaders> =
        std::sync::LazyLock::new(NamedShaders::default);

    fn material(shader: &str) -> Material {
        Material {
            name: String::new(),
            shader: shader.to_owned(),
            textures: vec![],
            blend: AlphaBlend::None,
            alpha_test: None,
            two_sided: true,
            depth_write: true,
            visible: true,
            specular_power: 0.5,
            custom: [64.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            scroll: [0.5, -0.05],
            frames: None,
            animated: false,
        }
    }

    #[test]
    fn shaders_have_the_looks_in_the_spec() {
        let drawn = |shader| {
            style(&material(shader), &NONE, false).map(|s| (s.key.look, s.key.shape, s.stage))
        };
        let cases = [
            (
                "TrainLightMapWithDiffuse.fx",
                Look::LightMapped,
                Shape::Mesh,
                Stage::Solid,
            ),
            (
                "TrainUprightViewFacingFlora.fx",
                Look::Lit,
                Shape::FacingCamera,
                Stage::Solid,
            ),
            ("TrainFlora.fx", Look::Lit, Shape::Plant, Stage::Solid),
            (
                "PrelitViewSpaceOffset",
                Look::Unlit,
                Shape::FacingCamera,
                Stage::Solid,
            ),
            (
                "PrelitPerpAxisViewSpaceOffset",
                Look::Unlit,
                Shape::AroundAxis,
                Stage::Solid,
            ),
            (
                "UnlitSingleUVOffset",
                Look::Unlit,
                Shape::Mesh,
                Stage::Solid,
            ),
            ("TrainGlass.fx", Look::Glass, Shape::Mesh, Stage::Sorted),
            (
                "TrainGlassWeatherEffects.fx",
                Look::WetGlass,
                Shape::Mesh,
                Stage::Glass,
            ),
            (
                "SkinDiffusePallete2.fx",
                Look::Palettes,
                Shape::Mesh,
                Stage::Solid,
            ),
            (
                "SkinNormalPallete2.fx",
                Look::Palettes,
                Shape::Mesh,
                Stage::Solid,
            ),
            (
                "TrainBasicObjectDiffusePallete2.fx",
                Look::Palettes,
                Shape::Mesh,
                Stage::Solid,
            ),
            ("NoSuchShader.fx", Look::Lit, Shape::Mesh, Stage::Solid),
        ];
        for (shader, look, shape, stage) in cases {
            assert_eq!(drawn(shader), Some((look, shape, stage)), "{shader}");
        }
        for shader in ["StencilShadow.fx", "Invisible"] {
            assert_eq!(drawn(shader), None, "{shader}");
        }
    }

    #[test]
    fn decals_are_as_bright_as_what_they_lie_on() {
        let marks = |shader| {
            let Style { key, stage, .. } = style(&material(shader), &NONE, false).unwrap();
            let passes = passes(key, stage).into_iter();
            passes.map(|k| (k.look, k.mark)).collect::<Vec<_>>()
        };
        assert_eq!(marks("UnlitSingle"), [(Look::Unlit, Mark::SetUnlit)]);
        assert_eq!(marks("Lit3DirSingle"), [(Look::Lit, Mark::Ignore)]);
        let both = [
            (Look::Lit, Mark::OnlyOnLit),
            (Look::UnlitDecal, Mark::OnlyOnUnlit),
        ];
        assert_eq!(marks("TrainDecal.fx"), both);
        assert_eq!(marks("TrainGlass.fx"), [(Look::Glass, Mark::Ignore)]);
    }

    #[test]
    fn masks_and_strengths_depend_on_the_shader() {
        let uniform = |shader| {
            let material = material(shader);
            let u = material_uniform(&material, &style(&material, &NONE, false).unwrap());
            [
                u.specular_power,
                u.highlight_mask,
                u.reflection,
                u.reflection_mask,
            ]
        };
        assert_eq!(uniform("TrainBumpSpecEnvMask.fx"), [0.5, 1.0, 0.3, 1.0]);
        assert_eq!(uniform("TrainBumpSpec.fx"), [0.5, 0.0, 0.0, 0.0]);
        assert_eq!(uniform("TrainEnv.fx"), [0.0, 0.0, 0.2, 0.0]);
        assert_eq!(uniform("TrainGlass.fx")[0], 0.5);
    }

    #[test]
    fn only_offset_shaders_scroll() {
        let scroll = |shader| {
            let material = material(shader);
            material_uniform(&material, &style(&material, &NONE, false).unwrap()).scroll
        };
        assert_eq!(scroll("Lit3DirSingleUVOffset"), [0.5, -0.05]);
        assert_eq!(scroll("PrelitViewSpaceOffset"), [0.0, 0.0]);
    }

    /// Two of the game's named shaders, as its file has them.
    fn named() -> NamedShaders {
        let stage = r#"<RenderStage UVChannel="0" TextureIndex="0"><D3DTextureStageVars ColorOp="2" ColorArg1="2"/></RenderStage>"#;
        NamedShaders::parse(&format!(
            r#"<ShaderFile><schema><defElement name="D3DTextureStageVars">
            <attribute name="ColorOp" default="4" ext:textureStageStatePC="1" />
            <attribute name="ColorArg1" default="0" ext:textureStageStatePC="2" />
            <attribute name="TextureTransformFlags" default="0" ext:textureStageStatePC="24" />
            </defElement></schema>
            <Shader Name="PrelitDualAdd"><PlatformShader Platform="PC"><Technique>
            <RenderPass>{stage}</RenderPass><RenderPass AlphaOp="ADD">{stage}</RenderPass>
            </Technique></PlatformShader></Shader>
            <Shader Name="PrelitViewSpaceOffset"><PlatformShader Platform="PC"><Technique>
            <RenderPass>{stage}</RenderPass></Technique></PlatformShader></Shader>
            <Shader Name="PrelitDualStencilmap"><PlatformShader Platform="PC"><Technique>
            <RenderPass AlphaOp="BLEND">{stage}</RenderPass></Technique></PlatformShader></Shader>
            </ShaderFile>"#
        ))
        .unwrap()
    }

    #[test]
    fn blended_older_materials_use_their_named_shader() {
        let named = named();
        let blended = |shader| Material {
            blend: AlphaBlend::Blend,
            ..material(shader)
        };
        let glow = style(&blended("PrelitViewSpaceOffset"), &named, true).unwrap();
        // The shape still comes from the name.
        assert_eq!(
            (glow.key.look, glow.key.shape),
            (Look::Stages, Shape::FacingCamera)
        );
        assert_eq!(later_pass_keys(glow.key, glow.technique), []);
        // Solid ones are replaced by the game, and drawn by name here.
        let solid = style(&material("PrelitViewSpaceOffset"), &named, false).unwrap();
        assert_eq!(solid.key.look, Look::Unlit);
        assert!(solid.technique.is_none());
        let added = style(&blended("prelitdualadd"), &named, true).unwrap();
        let later = later_pass_keys(added.key, added.technique);
        assert_eq!(later.len(), 1);
        assert_eq!((later[0].pass, later[0].blend), (1, AlphaBlend::Add));
        assert!(!later[0].depth_write);
        let uniform = material_uniform(&blended("PrelitDualAdd"), &added);
        // The stages move the texture, not the vertex shader.
        assert_eq!(uniform.scroll, [0.0; 2]);
        assert_eq!(uniform.stages.scroll, [0.5, -0.05]);
        assert_eq!(uniform.stages.count, 2);
        // Names of `.fx` effects are never named shaders.
        assert_eq!(
            style(&blended("PrelitDualAdd.fx"), &named, true)
                .unwrap()
                .key
                .look,
            Look::Unlit
        );
    }

    #[test]
    fn unblended_materials_under_a_z_sorter_take_the_first_pass_blend() {
        let named = named();
        let stencil = material("PrelitDualStencilmap");
        let kept = style(&stencil, &named, true).unwrap();
        assert_eq!(
            (kept.key.look, kept.key.blend, kept.stage),
            (Look::Stages, AlphaBlend::Blend, Stage::Sorted)
        );
        // Not under a sorter, the game replaces it.
        let replaced = style(&stencil, &named, false).unwrap();
        assert_eq!(
            (replaced.key.blend, replaced.stage),
            (AlphaBlend::None, Stage::Solid)
        );
        assert!(replaced.technique.is_none());
        // An alpha mode of its own wins.
        let own = Material {
            blend: AlphaBlend::Add,
            ..stencil
        };
        assert_eq!(
            style(&own, &named, true).unwrap().key.blend,
            AlphaBlend::Add
        );
        // An animated one is not replaced either, wherever it is.
        let animated = Material {
            animated: true,
            ..material("PrelitDualStencilmap")
        };
        let animated = style(&animated, &named, false).unwrap();
        assert_eq!((animated.key, animated.stage), (kept.key, kept.stage));
        // A first pass that does not blend leaves it solid, but the named shader still draws it.
        let solid = style(&material("PrelitViewSpaceOffset"), &named, true).unwrap();
        assert_eq!(
            (solid.key.look, solid.key.blend, solid.stage),
            (Look::Stages, AlphaBlend::None, Stage::Solid)
        );
        let effect = style(&material("PrelitDualStencilmap.fx"), &named, true).unwrap();
        assert_eq!(effect.key.blend, AlphaBlend::None);
        assert!(effect.technique.is_none());
    }

    #[test]
    fn one_sorted_draw_puts_a_material_under_a_z_sorter() {
        let draw = |material, sorted: bool| Draw {
            material,
            transform: None,
            bones: Vec::new(),
            vertex_buffer: 0,
            base_vertex: 0,
            first_index: 0,
            index_count: 3,
            lod: Vec::new(),
            sort: sorted.then_some(assets::SortPoint {
                point: [0.0; 3],
                transform: None,
            }),
            collidable: true,
        };
        let draws = [draw(0, false), draw(0, true), draw(1, false)];
        assert_eq!(under_sorter(3, &draws), [true, false, false]);
    }

    #[test]
    fn frames_repeat() {
        let shown = |time| frame_at(time, 9.0, 18);
        assert_eq!([0.0, 0.1, 0.12, 1.95, 2.0].map(shown), [0, 0, 1, 17, 0]);
        assert_eq!(frame_at(5.0, 0.0, 1), 0);
        assert_eq!(frame_at(5.0, f32::NAN, 3), 0);
    }
}
