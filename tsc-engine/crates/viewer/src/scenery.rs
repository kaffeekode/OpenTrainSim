//! Turns placed objects into models on the GPU. Everything is loaded once and shared.
//!
//! This file holds the types and the `Loader`. The children: `sounds`, `sections`, `models` and `digits`
//! are parts of the `Loader`, and `crowd` holds all the scenery on screen.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::placed_sound::Cycle;
use assets::{Animation, Library, Model, Outline};
use glam::{Mat3, Mat4, Quat, Vec3};
use render::{GpuModel, GpuTexture, NodePose, PickMesh, Placement, Stills, Uploader};
use signalling::{Look, PlacedSound};
use world::{
    BlueprintId, Clock, Entity, Guid, JunctionProperties, ObjectBlueprint, SectionBlueprint,
    SoundPlace, StandingModels, WireKind,
};

use crate::lettering::{Lettered, Text, UNWRITTEN};
use crate::loader::Result;
use crate::route::named_texture_set;

mod crowd;
mod digits;
mod figures;
pub(crate) use digits::clock_texts;
mod models;
mod sections;
mod sounds;
use crowd::*;
pub use figures::Figure;

/// Which part of an object, as [`signalling::PartId`].
type Slots = Arc<[usize]>;

/// A model in an object.
#[derive(Clone)]
pub struct Part {
    model: Arc<GpuModel>,
    /// Its surfaces, for what can be seen past it.
    surfaces: Arc<PickMesh>,
    /// Whether a sight line stops at them.
    pickable: bool,
    /// Whether it throws shadows.
    casts: bool,
    to_object: Mat4,
    /// What its blueprint says of its [`Placement::palettes`]; `None` for any.
    palettes: [Option<u8>; 2],
    /// What it plays all the time.
    animation: Option<Arc<Animation>>,
    /// What the points move, if the object is a junction's lever.
    lever: Option<Arc<Animation>>,
    /// Set if the model shows the time.
    clock: Option<Face>,
    /// Set if a script may write text on it: the model and the blueprint that names its characters.
    text: Option<Arc<(String, Vec<u8>)>>,
    /// Which of the object's children it is in, which of that child's and so on down to its own;
    /// none for the object's own model.
    slots: Slots,
    /// Which child of the object that is, and where the blueprint puts it.
    mount: Option<(usize, Mat4)>,
}

/// What of a clock follows the time.
#[derive(Clone)]
enum Face {
    /// The animations of the hour, minute and second hands, each a whole turn.
    Hands(Arc<Vec<Option<Arc<Animation>>>>),
    Digits(Arc<Digits>),
}

/// A model's path, its blueprint, and the primary and secondary text written on it.
type Written = (String, Vec<u8>, String, String);

/// A digital clock's model before its digits are written.
struct Digits {
    model: Lettered,
    folder: String,
    primary: HashMap<String, String>,
    secondary: HashMap<String, String>,
}

/// The shapes swept along a ribbon.
pub struct Section {
    pub outlines: Vec<Outline>,
    /// Where its textures are looked for.
    pub folder: String,
    /// What it is built from in junctions. Only track has this.
    pub junction: Option<JunctionKit>,
    /// What its wires are, if it is one.
    pub wire: WireKind,
    pub standing: Standing,
}

/// The models that stand along a section, each empty if it has none there.
pub struct Standing {
    pub start: Parts,
    pub middle: Parts,
    pub end: Parts,
    /// How they are placed.
    pub rules: StandingModels,
}

/// The parts of a junction, from the track section blueprint.
pub struct JunctionKit {
    pub properties: JunctionProperties,
    /// One rail, about its own middle.
    pub rail: Vec<Outline>,
    /// Ballast without sleepers.
    pub ballast: Vec<Outline>,
    /// Where the textures of `rail` and `ballast` are looked for.
    pub folder: String,
    /// The surface of a timber, with no shape of its own.
    pub timber: Outline,
    /// Height of the timbers' tops.
    pub timber_top: f32,
}

impl JunctionKit {
    /// `junction` is the cross-section for junctions.
    fn new(properties: JunctionProperties, junction: Vec<Outline>, folder: String) -> Option<Self> {
        let extent = |outline: &Outline, axis: usize| {
            let points = outline.segments.iter().flat_map(|s| s.points);
            points.fold([f32::MAX, f32::MIN], |[low, high], point| {
                [low.min(point[axis]), high.max(point[axis])]
            })
        };
        // The pieces are lofted from the outlines named for them; a rail can be a little wider
        // than RailWidth (ATS caps reach 75 mm for 70 mm). Track that is only rails has no ballast.
        let named = |name: &str| {
            let outlines = junction
                .iter()
                .filter(|o| o.name.eq_ignore_ascii_case(name));
            outlines.cloned().collect::<Vec<_>>()
        };
        let rail = named("Rail");
        let ballast = named("Ballast");
        let [foot, _] = extent(rail.first()?, 1);
        let timber = Outline {
            name: "Timber".to_owned(),
            shader: "LoftTexDiff.fx".to_owned(),
            textures: vec![properties.sleeper_texture.clone()],
            stride: 0.0,
            visible: [0.0, f32::INFINITY],
            two_sided: true,
            segments: Vec::new(),
        };
        Some(Self {
            properties,
            rail,
            ballast,
            folder,
            timber,
            // Just above the ballast, which is level with the foot of the rail.
            timber_top: foot + 0.004,
        })
    }
}

/// A model on the GPU and its surfaces kept here.
type Solid = (Arc<GpuModel>, Arc<PickMesh>);

/// What to draw for a blueprint.
pub type Parts = Arc<Vec<Part>>;

/// The parts as this one object has them: its own model scaled, and each child moved within the
/// child's own frame.
fn adjusted(parts: Parts, scale: Vec3, matrices: &[[f32; 16]]) -> Parts {
    if matrices.is_empty() && scale == Vec3::ONE {
        return parts;
    }
    let moved = parts.iter().map(|part| {
        let mut part = part.clone();
        part.to_object = moved(part.mount, scale, matrices) * part.to_object;
        part
    });
    Arc::new(moved.collect())
}

/// What one object does to a part that is in the child `mount`, or its own model without one.
/// Children are neither scaled nor put further away with their parent (spec: `level-crossings.md`,
/// "Where the children stand").
fn moved(mount: Option<(usize, Mat4)>, scale: Vec3, matrices: &[[f32; 16]]) -> Mat4 {
    let Some((slot, mount)) = mount else {
        return Mat4::from_scale(scale);
    };
    matrices.get(slot).map_or(Mat4::IDENTITY, |matrix| {
        mount * Mat4::from_cols_array(matrix) * mount.inverse()
    })
}

/// A sound of a placed object.
pub struct SceneSound {
    pub sound: PlacedSound,
    /// The object's own animation, at its start.
    pub cycle: Option<Cycle>,
}

/// The sound components of one blueprint, and the animation they may follow.
#[derive(Default)]
struct KindSounds {
    sounds: Vec<KindSound>,
    /// The first animation of the object's set, and its length.
    animation: Option<(String, f32)>,
}

#[derive(Clone)]
struct KindSound {
    /// The direct child that holds it, and that child's matrix.
    mount: Option<(usize, Mat4)>,
    /// From the sound to the object.
    to_object: Mat4,
    /// Which part of the object it is.
    part: signalling::PartId,
    proxy: String,
    place: SoundPlace,
}

/// An object standing in the world.
pub struct Object {
    parts: Parts,
    place: Placement,
    /// The [`Placement::palettes`] of its own model that the route saved.
    palettes: Option<[u8; 2]>,
    /// Which placed object it is; null where the route does not say.
    pub id: Guid,
}

impl Object {
    /// The palettes of the copies of one of its parts.
    fn palettes_of(&self, part: &Part) -> [u8; 2] {
        match self.palettes {
            Some(saved) if part.mount.is_none() => saved,
            _ => palettes(part.palettes, self.place.position, &part.slots),
        }
    }

    /// Whether nothing of it was left out for lack of room on the GPU.
    pub fn is_whole(&self) -> bool {
        self.parts.iter().all(|part| part.model.is_whole())
    }

    /// Its first model and where that stands.
    pub fn into_model(self) -> Option<(Arc<GpuModel>, Placement)> {
        Some((self.parts.first()?.model.clone(), self.place))
    }
}

pub struct Loader {
    library: Arc<Library>,
    uploader: Uploader,
    blueprints: Shared<BlueprintId, Parts>,
    sounds: Shared<BlueprintId, Arc<KindSounds>>,
    models: Shared<String, Option<Solid>>,
    animations: Shared<String, Option<Arc<Animation>>>,
    sections: Shared<BlueprintId, Option<Arc<Section>>>,
    textures: Shared<PathBuf, Option<GpuTexture>>,
    /// Models that text is written on, by their path and the blueprint that names the characters.
    faces: Shared<(String, Vec<u8>), Option<Arc<Digits>>>,
    /// Models with text written on them, by what they are made from and the primary and
    /// secondary text.
    written: Shared<Written, Option<Arc<GpuModel>>>,
}

impl Loader {
    /// Objects that hold each other are not followed deeper than this.
    const DEPTH: usize = 8;

    pub fn library(&self) -> &Library {
        &self.library
    }

    pub fn uploader(&self) -> &Uploader {
        &self.uploader
    }

    pub fn new(library: Arc<Library>, uploader: Uploader) -> Self {
        Self {
            library,
            uploader,
            blueprints: Shared::default(),
            sounds: Shared::default(),
            models: Shared::default(),
            animations: Shared::default(),
            sections: Shared::default(),
            textures: Shared::default(),
            faces: Shared::default(),
            written: Shared::default(),
        }
    }

    /// `None` if there is nothing to draw.
    pub fn object(&self, entity: &Entity) -> Option<Object> {
        let placement = entity.placement?;
        let parts = self.parts(entity.blueprint.as_ref()?, Self::DEPTH);
        let parts = adjusted(parts, placement.scale.into(), &entity.child_matrices);
        if parts.is_empty() {
            return None;
        }
        let [x, z] = placement.position.metres();
        let place = Placement {
            position: glam::DVec3::new(x, placement.height.into(), z),
            axes: Mat3::from_cols_array_2d(&placement.axes),
            palettes: [0; 2],
        };
        Some(Object {
            parts,
            place,
            palettes: entity.palettes.map(|[first, second, _]| [first, second]),
            id: entity.id,
        })
    }

    /// The model that areas are planted with for a blueprint: only its own, without its children.
    pub fn planted_model(&self, id: &BlueprintId) -> Option<Arc<GpuModel>> {
        let read = || -> Result<ObjectBlueprint> {
            let library = &self.library;
            let bytes = library.read_blueprint(&id.provider, &id.product, &id.path);
            Ok(ObjectBlueprint::read(&bytes.ok_or("not installed")??)?)
        };
        let blueprint = read().inspect_err(|error| {
            eprintln!("{}/{}/{}: {error}", id.provider, id.product, id.path);
        });
        Some(self.model(blueprint.ok()?.geometry.as_deref()?)?.0)
    }

    /// The pictures of what grows on the ground in a season.
    pub fn flora_picture(&self, name: &str, season: i32) -> Option<GpuTexture> {
        let find = |name: &str| self.library.find_texture("", name);
        let path = assets::find_in_season(name, season, find)?;
        let read = || -> Result<_> { Ok(assets::read_texture(&assets::read_file(&path)?)?) };
        let texture = read().inspect_err(|error| eprintln!("{}: {error}", path.display()));
        self.uploader.texture(&texture.ok()?)
    }

    /// Drops what lacks something the GPU had no room for, so that it is loaded anew.
    pub fn forget_broken(&self) {
        let whole = |model: &Option<Arc<GpuModel>>| model.as_ref().is_some_and(|m| m.is_whole());
        self.written.retain(whole);
        self.faces.retain(|face| {
            face.as_ref()
                .is_some_and(|face| face.model.model().is_whole())
        });
        let all_whole = |parts: &Parts| parts.iter().all(|part| part.model.is_whole());
        self.blueprints.retain(all_whole);
        self.sections.retain(|section| {
            section.as_ref().is_none_or(|section| {
                let Standing {
                    start, middle, end, ..
                } = &section.standing;
                [start, middle, end].into_iter().all(all_whole)
            })
        });
        self.models
            .retain(|model| model.as_ref().is_some_and(|(model, _)| model.is_whole()));
        self.textures.retain(Option::is_some);
    }

    /// Drops what no object uses any more.
    pub fn forget_unused(&self) {
        // In this order, because each holds on to the next.
        self.written
            .retain(|model| model.as_ref().is_none_or(|m| Arc::strong_count(m) > 1));
        self.faces.retain(|face| {
            face.as_ref()
                .is_none_or(|face| face.model.model().shares_mesh())
        });
        self.sections
            .retain(|section| section.as_ref().is_none_or(|s| Arc::strong_count(s) > 1));
        self.blueprints.retain(|parts| Arc::strong_count(parts) > 1);
        self.models.retain(|model| {
            model
                .as_ref()
                .is_none_or(|(model, _)| Arc::strong_count(model) > 1)
        });
        self.animations
            .retain(|animation| animation.as_ref().is_none_or(|a| Arc::strong_count(a) > 1));
        self.textures
            .retain(|texture| texture.as_ref().is_none_or(|texture| !texture.is_unused()));
    }
}

/// Objects sorted by model, ready to draw.
#[derive(Default)]
pub struct Crowd {
    pub models: Vec<(Arc<GpuModel>, Vec<Placement>)>,
    /// The surfaces of each model, in the same order.
    surfaces: Vec<Option<Arc<PickMesh>>>,
    /// Whether each model throws shadows, in the same order.
    casts: Vec<bool>,
    /// For each placement of each model: what moves it, if anything. Empty for a model none of whose
    /// copies move.
    moving: Vec<Vec<Option<Moving>>>,
    /// The models that show the time, by their index in `models`.
    clocks: Vec<(usize, Face)>,
    /// Where the hands are, the same for every copy of a clock.
    hands: HashMap<usize, NodePose>,
    /// The second of the day the clocks show.
    second: Option<u32>,
    /// The copies that scripts may dress, by the object: their model, placement and part.
    known: HashMap<Guid, Vec<(usize, usize, Slots)>>,
    /// The copies of junction levers, by the object: their model, placement and animation.
    levers: HashMap<Guid, Vec<(usize, usize, Arc<Animation>)>>,
    /// Where the nodes of the copies that were dressed or thrown are, by model and then placement.
    dressed: HashMap<usize, HashMap<usize, NodePose>>,
    /// The models that scripts write text on, by their index in `models`: each is one object's own.
    texted: HashMap<usize, TextModel>,
    /// The copies that nothing ever moves, of `models`.
    pub stills: Option<Stills>,
}

/// Where the nodes of each copy of each model of a [`Crowd`] are.
#[derive(Default)]
pub struct Poses<'a> {
    all: Vec<Option<&'a NodePose>>,
    /// Where those of each model are in `all`.
    of: Vec<Range<usize>>,
}

/// A model of one object that scripts write text on.
struct TextModel {
    source: Arc<(String, Vec<u8>)>,
    /// What it shows now, the primary and the secondary text.
    shown: Option<(String, String)>,
}

/// A copy of a model that plays an animation all the time.
struct Moving {
    animation: Arc<Animation>,
    time: f32,
    pose: NodePose,
}

/// Drops all but the first of the objects with the same id. Null ids are all different.
pub fn without_copies(entities: impl Iterator<Item = Entity>) -> impl Iterator<Item = Entity> {
    let mut known = HashSet::new();
    entities.filter(move |entity| entity.id.is_null() || known.insert(entity.id))
}

/// The [`Placement::palettes`] of a copy whose blueprint says `own` of them. For those it leaves
/// open it is always the same at the same `place`, for the same child (`slots`).
// ASSUMPTION(Q146): the original draws them at random whenever it makes the object.
pub fn palettes(own: [Option<u8>; 2], place: glam::DVec3, slots: &[usize]) -> [u8; 2] {
    let mut found = [0; 2];
    for (at, (found, own)) in found.iter_mut().zip(own).enumerate() {
        *found = own.unwrap_or_else(|| {
            let place = place.to_array().map(f64::to_bits).into_iter();
            let numbers = place.chain(slots.iter().map(|&slot| slot as u64));
            // FNV-1a, a number at a time, and its upper half, which all of them reach.
            let hash =
                numbers
                    .chain([at as u64])
                    .fold(0xcbf2_9ce4_8422_2325_u64, |hash, number| {
                        let mixed = (hash ^ number).wrapping_mul(0x0100_0000_01b3);
                        mixed ^ mixed >> 32
                    });
            // The game never takes 255.
            (hash % 255) as u8
        });
    }
    found
}

/// Values made once, even when several threads ask at the same time.
struct Shared<K, V>(Mutex<HashMap<K, Arc<OnceLock<V>>>>);

impl<K, V> Default for Shared<K, V> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Eq + Hash, V: Clone> Shared<K, V> {
    fn get(&self, key: K, make: impl FnOnce() -> V) -> V {
        let slot = self.lock().entry(key).or_default().clone();
        slot.get_or_init(make).clone()
    }

    /// Keeps what is still being made.
    fn retain(&self, keep: impl Fn(&V) -> bool) {
        self.lock()
            .retain(|_, slot| Arc::strong_count(slot) > 1 || slot.get().is_none_or(&keep));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<K, Arc<OnceLock<V>>>> {
        // Nothing is made while this is locked, so it is never left half changed.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
