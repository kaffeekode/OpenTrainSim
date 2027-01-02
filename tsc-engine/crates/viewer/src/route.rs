//! Shows a route, loading what is near the camera.
//!
//! This file holds the types and the per-frame `update` and `draw`. The work is in the children:
//! `source` reads tiles on a worker thread, `loading` reads track and rules, `build` and `cars`
//! put a train on the track, `motion` moves it, `ahead` looks down the line from it, `cab` loads
//! the cab, `stock` is what one train is on the track, `shunting` what comes of trains meeting, and
//! `scenario` runs a scenario's tasks.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use assets::{Library, Texture};
use glam::{DVec3, Mat3, Mat4, Quat, Vec3};
use gpu_memory::Gauge;
use render::{
    Batch, Camera, Detail, GpuModel, Ground, GroundCut, GroundPictures, GroundPoint, GroundTile,
    GroundTileData, GroundTileLayer, Grove, NodePose, PickMesh, Placement, Renderer, Scene, Shade,
    Water,
};
use script::TrackProfile;
use world::{
    BlueprintId, BogieBlueprint, CabCamera, Consist, Curve, Direction, End, Entity, Error,
    GroundCells, GroundHole, GroundMix, GroundStyle, GuardRules, Guid, HeadOutCamera, HeightGrid,
    JunctionSave, Layer, Property, PropertyKind, Ribbon, Route, SpawnPoint, Switch, TILE_SIZE,
    Terrain, TimberRules, TrackFollower, TrackGraph, TrackLine, TrackRules, VehicleBlueprint,
    WaterBlueprint,
};

use crate::animate;
use crate::args::Args;
use crate::audio::Under;
use crate::backstage::{Backstage, Cast};
use crate::budget::{Budget, Looks};
use crate::camera::{self, Rig};
use crate::career::Career;
use crate::coupler::{self, Couplers};
use crate::dash;
use crate::drive::{Drive, Opening, Places, Vehicle};
use crate::fittings::{Chimney, Kit};
use crate::fleet;
use crate::garage::{Garage, Stored};
use crate::hud;
use crate::lamps;
use crate::lettering::{Lettered, Text};
use crate::loader::{Result, open_model};
use crate::place;
use crate::points::{Blade, Lever, Points};
use crate::popup::{Next, Popups, Words};
use crate::route_map::Chart;
use crate::scenery::{Crowd, Loader, Object, Poses, SceneSound, without_copies};
use crate::signals::{self, Signals};
use crate::surroundings::{Shelter, Surroundings};
use crate::timetable::Timetable;
use crate::track::{self, Junctions, Piece};
use crate::track_ahead::{Line, Signs};
use crate::track_sound::TrackSounds;
use crate::ui::Ui;
use crate::work::Workers;
use render::Overlay;
use script::MessageKind;
use windscreen::Windscreens;

mod ahead;
mod build;
mod cab;
mod cars;
mod ends;
mod goal;
mod guide;
mod loading;
mod map;
mod motion;
mod people;
mod permission;
mod platforms;
mod posts;
mod requests;
mod room;
mod running;
mod saving;
mod scenario;
mod shunting;
mod signs;
mod smoke;
mod sorting;
mod source;
mod stock;
mod target;
mod task_list;
mod traffic;
mod tufts;
mod windscreen;
use ahead::*;
pub(crate) use ahead::{marker_kind, pick};
use cab::*;
use loading::*;
pub use people::PassengerOptions;
use people::{People, Seated};
pub use shunting::CouplingPick;
use shunting::Shunting;
use signs::*;
use smoke::Smoke;
use sorting::take_out;
use source::*;
use stock::Stock;

type Tile = [i32; 2];

/// What moves with the points in one tile.
type Moved = (Vec<Blade>, Vec<Lever>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Job {
    Ground(Tile),
    Scenery(Tile),
}

enum Done {
    Ground(Option<GroundTile>),
    /// The GPU had no room for the ground.
    NoRoom,
    Scenery(SceneryTile),
}

/// What stands on a tile.
struct SceneryTile {
    objects: Vec<Object>,
    moved: Moved,
    sounds: Vec<SceneSound>,
    lamps: Vec<lamps::Placed>,
    chimneys: Vec<Chimney>,
    shelters: Vec<Shelter>,
    shades: Vec<Shade>,
    groves: Vec<Grove>,
    waters: Vec<Water>,
}

/// The scenario started: what a train of it needs.
struct Started {
    /// For its script.
    folder: std::path::PathBuf,
    /// How it is scored, if it is a career scenario. A signal passed at danger ends one.
    career: Option<world::CareerRules>,
    /// A free roam scenario, in which the route map switches all points.
    free_roam: bool,
    /// How it sets the points.
    junctions: Vec<JunctionSave>,
    /// The state of all of them, in a saved game that goes on.
    states: Vec<u8>,
    /// The train it has placed for the player.
    player: Option<Consist>,
    /// What else there is to that train if it starts on the move.
    rolling: Option<world::RollingStart>,
    /// The other trains it starts with on the track, and which of those in its file each is.
    others: Vec<(Option<usize>, Consist)>,
    /// What it adds to the track.
    added: Vec<(Guid, Property)>,
    /// The ribbons it has its own speed limits and other plain values for.
    replaced: Vec<world::RibbonReplacement>,
    words: Rc<Words>,
    /// What its script can name for the camera.
    places: HashMap<String, world::Place>,
    /// `RouteView::clock` when it started.
    began: f64,
    /// Its name, its briefing by paragraphs, and when it starts, seconds since midnight.
    name: String,
    briefing: Vec<String>,
    start: f64,
}

/// The player's choices about coupling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CouplingOptions {
    /// The game's `GameplayAutoCoupling`: couplings joined by hand join on contact too.
    pub on_contact: bool,
    /// The game's `GameplayCouplingOverride`: any two types of coupling can be joined.
    pub any_type: bool,
}

/// The stretches of each named marker: ribbon, from and to.
type Markers = HashMap<String, Vec<(Guid, f32, f32)>>;

/// A platform marker's stretch of a ribbon.
struct Platform {
    ribbon: Guid,
    from: f32,
    to: f32,
}

/// What the player is doing in the scenario's own train.
struct Task {
    timetable: Timetable,
    /// For each target of the scenario's file, its place in the timetable.
    order: Vec<Option<usize>>,
    markers: Rc<Markers>,
    /// Where each marker itself stands.
    stands: HashMap<String, DVec3>,
    /// The points where a train is to stop exactly, by name.
    stopping: HashMap<String, Vec<running::Spot>>,
    /// The boards at which the horn has to sound.
    boards: Vec<running::Spot>,
    loaders: Vec<running::Loader>,
    /// The score, in a career scenario.
    career: Option<Career>,
    /// The numbers of the vehicles the train has to end with. Empty if that does not matter.
    vehicles: Vec<String>,
    /// The train moved while passengers were getting on.
    moved_off: bool,
    /// Every platform marker of the route.
    platforms: Vec<Platform>,
    /// The target picked in the task list: its instruction, and which of its targets.
    picked: Option<(usize, usize)>,
}

/// How far ahead the next stop is looked for where the way to it is not known, metres.
const STOP_REACH: f32 = 30_000.0;

/// Where a new train goes.
#[derive(Clone, Copy)]
enum Stand<'a> {
    Spawn(&'a SpawnPoint),
    /// Where the scenario has the player's train.
    Placed(&'a Consist),
}

pub struct RouteView {
    ground: Ground,
    ground_tiles: HashMap<Tile, Option<GroundTile>>,
    scenery_tiles: HashMap<Tile, Arc<Vec<Object>>>,
    /// The lights of the tiles in `scenery_tiles`.
    lamp_tiles: HashMap<Tile, Vec<lamps::Placed>>,
    /// The emitters of those tiles.
    chimney_tiles: HashMap<Tile, Vec<Chimney>>,
    smoke: Smoke,
    /// What keeps rain and snow out in the tiles in `scenery_tiles`.
    shelter_tiles: HashMap<Tile, Vec<Shelter>>,
    shade_tiles: HashMap<Tile, Vec<Shade>>,
    grove_tiles: HashMap<Tile, Vec<Grove>>,
    /// The water in the tiles in `scenery_tiles`.
    water_tiles: HashMap<Tile, Vec<Water>>,
    /// The switch blades of the tiles in `scenery_tiles`.
    blades: HashMap<Tile, Vec<Blade>>,
    /// The junction levers in those tiles.
    levers: HashMap<Tile, Vec<Lever>>,
    /// All of `scenery_tiles`, except those that `backstage` is still sorting in.
    crowd: Crowd,
    /// Those of the crowd in the last frame, emptied.
    poses: Poses<'static>,
    tufts: tufts::Tufts,
    backstage: Backstage,
    /// The tiles have changed since a crowd was last ordered.
    crowd_is_old: bool,
    /// Seconds the route has run.
    clock: f64,
    workers: Workers<Job, Done>,
    source: Arc<Source>,
    /// How far to see, in metres.
    distance: f64,
    budget: Budget,
    gauge: Gauge,
    looks: Looks,
    /// What did not fit the GPU by the last look at the budget.
    refusals: u32,
    /// The scenery tiles that lack something, to be loaded anew while they stay in place.
    broken: HashSet<Tile>,
    /// Where the camera was when the wanted tiles were last chosen.
    chosen_at: Option<Tile>,
    /// Where positions given to scripts, and the track's unevenness, are measured from.
    origin: world::NearOrigin,
    train: Option<Train>,
    /// The vehicle the camera is inside, and whether in its cab.
    inside: Option<(usize, bool)>,
    /// The passenger vehicle the camera goes into once its inside is loaded.
    awaited: Option<usize>,
    /// Frames go on while things load. Otherwise everything is waited for.
    in_play: bool,
    /// The time of day when `clock` read 0, seconds since midnight.
    midnight_offset: f64,
    scenario: Option<Started>,
    /// The player's `GameplayExitOnSPAD` option.
    exit_on_spad: bool,
    coupling: CouplingOptions,
    /// A click between two vehicles on the HUD's train uncouples them there.
    uncoupling: bool,
    /// Of everything and of ambient sounds, 0 to 1.
    volumes: [f32; 2],
    sound_effects: bool,
    task: Option<Task>,
    /// Where the player looked from in the saved game that goes on, for the camera to go there.
    saved_camera: Option<saves::Archive>,
    popups: Popups,
    people: People,
    /// Where the camera last was.
    seen_from: Option<DVec3>,
    /// The HUD the driver has now.
    hud: Option<hud::Mode>,
    surroundings: Surroundings,
    /// The season whose pictures `ground` has.
    ground_season: i32,
    library: Arc<Library>,
}

/// Gives the renderer the picture that shiny surfaces reflect, from the game's folder.
pub fn load_reflection(renderer: &mut Renderer, game: &Path) {
    let path = game.join("dev/cubemap.dds");
    let map = assets::read_file(&path)
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|bytes| Ok(assets::read_cube_map(&bytes)?));
    match map {
        Ok(map) => renderer.set_reflection(&map),
        Err(error) => eprintln!("{}: {error}", path.display()),
    }
}

/// Gives the renderer the picture of the waves on water, from the game's folder.
fn load_waves(renderer: &mut Renderer, game: &Path) {
    if let Some(waves) = load_picture(&game.join("dev/water.dds")) {
        renderer.set_waves(&waves);
    }
}

/// Gives the renderer the game's named shaders, as the game reads them when its display starts.
/// Without them, older blended materials are drawn by their names alone.
pub fn load_named_shaders(renderer: &mut Renderer, game: &Path) {
    match assets::NamedShaders::of_game(game) {
        Ok(shaders) => renderer.set_named_shaders(shaders),
        Err(error) => eprintln!("{}: {error}", game.join(assets::SHADER_FILE).display()),
    }
}

/// The picture that is added to the ground near the camera, from the game's folder.
fn load_detail(game: &Path) -> Option<assets::Texture> {
    load_picture(&game.join("dev/textures/detaillow.dds"))
}

fn load_picture(path: &Path) -> Option<assets::Texture> {
    let picture = assets::read_file(path)
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|bytes| Ok(assets::read_dds(&bytes)?));
    picture
        .inspect_err(|error| eprintln!("{}: {error}", path.display()))
        .ok()
}

/// The shape of each ribbon that has curves.
type Shapes = crate::route_map::Shapes;

/// One vehicle of a train.
/// Where `stand` put a car, and what that says about its bogies.
struct Stood {
    place: Placement,
    /// How far each bogie is turned.
    yaws: Vec<f32>,
    frames: Vec<Option<place::Frame>>,
    slopes: Vec<f32>,
    /// The roll of the front and the rear bogie.
    supports: [f32; 2],
}

#[derive(Clone, Default)]
struct TrainCar {
    /// An engine, not a wagon or a tender.
    engine: bool,
    /// `None` if the pack has no model for it.
    model: Option<Rc<Stored>>,
    /// The model with `root_text` on it.
    lettered: Option<Arc<GpuModel>>,
    /// Faces the back of the train.
    flipped: bool,
    /// Metres from the front of the train to the middle of this vehicle.
    behind: f32,
    /// Metres.
    length: f32,
    /// Metres from the front of the train to the model's origin.
    origin: f32,
    /// `behind` and `origin` with every coupler ahead of it closed.
    closed: [f32; 2],
    /// Where its nodes are once animations have moved them. `None` until they do.
    pose: Option<NodePose>,
    /// Its couplers.
    ends: coupler::Ends,
    /// Per-car procedural text surfaces attached to the vehicle blueprint.
    text_models: Vec<TextModel>,
    /// The primary named texture set on the vehicle itself.
    root_digits: HashMap<String, String>,
    /// Last root text uploaded, so the base model is rebuilt only when scripts change it.
    root_text: Option<String>,
    gear: RunningGear,
    /// Each bogie's last pose, kept for a bogie that has fewer than two axles.
    frames: Vec<Option<place::Frame>>,
    /// The slope under each bogie, rise per metre in the direction the train runs.
    slopes: Vec<f32>,
    /// Where it stands, from the last time the train was put on the track.
    place: Option<Placement>,
    /// Where its bogies hold it, and how its body rides on them.
    held: Option<stock::Held>,
    ride: stock::Ride,
    /// The physics steps it is drawn between.
    between: Option<camera::Step>,
    views: Views,
    /// Its lamps, with the children that hold them.
    lamps: Vec<lamps::Mount>,
    /// The people in it.
    seated: Seated,
}

/// What a vehicle's blueprint says about looking from it, besides the cab.
#[derive(Default, Clone)]
struct Views {
    passenger: Option<CabCamera>,
    /// The inside of the vehicle, drawn for the passenger view.
    interior: Option<std::path::PathBuf>,
    head_out: Option<HeadOutCamera>,
    /// From where the vehicle's own model is drawn.
    body: world::BodyView,
}

struct CabPart {
    /// The name scripts address it by.
    name: String,
    /// Which of the vehicle blueprint's children it is, as in [`script::Child`].
    child: Vec<usize>,
    /// From the part to the vehicle.
    matrix: Mat4,
    path: std::path::PathBuf,
    primary: HashMap<String, String>,
    secondary: HashMap<String, String>,
    /// For a digital clock, which shows the time without a script: whether it has seconds.
    clock: Option<bool>,
    /// The primary and secondary text the model shows.
    texts: [Option<String>; 2],
    /// The model as its file has it.
    blank: Lettered,
    /// The model with `texts` on it.
    model: Arc<GpuModel>,
    /// For pointing at it. The game only ever tests the cab's own model; a part right on the vehicle
    /// can be pointed at here so that packs can add controls (tasks/E48.md), others not.
    mesh: Option<PickMesh>,
    pose: NodePose,
}

#[derive(Clone)]
struct TextModel {
    name: String,
    /// Which of the vehicle blueprint's children it is.
    index: usize,
    /// From the child to the vehicle, or to `parent_node` if the vehicle's model has it.
    matrix: Mat4,
    parent_node: Option<String>,
    /// The vehicle's model is an animated one ([`render::Nodes::find_parent`]).
    on_animated: bool,
    digits: HashMap<String, String>,
    text: Option<String>,
    /// What its blueprint says of its [`Placement::palettes`]; `None` for any.
    palettes: [Option<u8>; 2],
    /// Where its file is.
    path: std::path::PathBuf,
    /// `None` until the train is put together, or if the file cannot be read.
    model: Option<Rc<Stored>>,
    /// The model with `text` on it.
    lettered: Option<Arc<GpuModel>>,
    /// A child that shows no text, such as the lights: loaded once.
    plain: bool,
    /// Only seen from inside, such as the screens of a saloon.
    internal: bool,
    /// Seen from inside and outside.
    all_views: bool,
    /// Whether it throws shadows.
    casts: bool,
    /// Where its nodes are once scripts have shown and hidden them.
    pose: Option<NodePose>,
}

/// What a vehicle's blueprints say about how it stands on the track.
#[derive(Default, Clone)]
struct RunningGear {
    /// Front first. Empty if the vehicle has none that can be placed.
    bogies: Vec<place::Bogie>,
    /// The collision box: metres up to its middle, across and along.
    collision: [f32; 3],
    /// The front and back end of the vehicle: metres along it and up from its origin.
    ends: [[f32; 2]; 2],
    /// How the body rolls, and the metres above the origin it rolls about. `None` for a vehicle
    /// whose blueprint does not give the box.
    body: Option<(physics::sway::Body, f32)>,
    /// Metres the middle of the collision box lies ahead of the origin.
    ahead: f32,
    /// The node of the model that the head in a view hangs on. Empty for none.
    body_node: String,
}

/// Models running along the track, one behind the other.
struct Train {
    /// The models of the vehicles of all trains.
    garage: Garage,
    /// The coupler models of the cars.
    couplers: Couplers,
    /// The driven train's vehicles.
    stock: Stock,
    /// The trains nobody drives, in the order the drive has them.
    others: Vec<Stock>,
    /// The highest `Stock::number` given.
    last_number: usize,
    /// An AI train's coupling job has taken the player's train: the computer drives it.
    taken: bool,
    shunting: Shunting,
    /// The player's car.
    driver: usize,
    graph: TrackGraph,
    shapes: Shapes,
    /// What holds along each ribbon, or stands beside it.
    properties: Properties,
    /// Seconds of motion behind where the cars stand: what the head in a view moves by.
    clock: f64,
    /// Metres per second, in the direction the follower faces. Used without `drive`.
    speed: f64,
    /// The speed limits where the track has none laid on it.
    rules: Rules,
    /// The origin tile as the camera last left it.
    origin: world::NearOrigin,
    signs: Signs,
    /// Whether the HUD shows kilometres, once it has looked.
    metric: Option<bool>,
    /// The zoom step of the HUD's track profile.
    zoom: Cell<usize>,
    /// The driver's `ServiceClass` is freight (4 to 7): the secondary speed limits apply.
    secondary: bool,
    /// The line read for the scripts, and the metres moved since.
    line: Option<(Rc<TrackProfile>, f32)>,
    /// Which track sounds are where, for the driven train.
    track_sounds: TrackSounds,
    /// Physics and levers, when the train is driven.
    drive: Option<Drive>,
    /// The driven car's cab seen from inside, and its surfaces for the mouse to hit.
    cab: Option<(GpuModel, PickMesh)>,
    cab_pose: Option<NodePose>,
    /// The driven vehicle's other models that are only seen from inside, such as the AP
    /// Class 365's `CabChild` with its clock and lamps.
    cab_parts: Vec<CabPart>,
    /// The rain on the windows of the vehicle looked from.
    windows: Windscreens,
    /// The passenger interiors looked from so far, by their file.
    interiors: HashMap<std::path::PathBuf, Rc<Stored>>,
    /// Loads the cabs the player goes to.
    cabs: Cabs,
    /// The route's signals, started once the train stands on it.
    signals: Option<Signals>,
    /// What the route map shows of the route.
    chart: Chart,
    whereabouts: Rc<RefCell<Whereabouts>>,
    /// The way to where the scenario sends it.
    guide: guide::Guide,
    /// The trains the computer drives.
    traffic: traffic::Traffic,
}

type Properties = HashMap<Guid, Vec<Property>>;
/// The stretches of ribbon each train stands on, with its service.
type Whereabouts = Vec<(String, Vec<(Guid, f32, f32)>)>;
type Rules = HashMap<BlueprintId, TrackRules>;
/// Of a junction: whether it is worked by hand, and its own time to move over.
type Motor = (bool, f32);

/// Metres the train moves before the line is read again for its scripts.
const LINE_STALE: f32 = 10.0;

/// The signals as the track network has them, and how each junction is worked.
type SignalSetups = (signalling::Setups, Vec<Motor>);

/// What lies ahead of the train for the HUD.
struct Ahead {
    marks: Vec<(f32, hud::Mark)>,
    /// Height of the line at distances from the leading end.
    profile: Vec<(f32, f32)>,
}

/// The part of a marker's stretch on the HUD's track profile, metres from the leading end.
struct Stretch {
    /// Negative under the train.
    start: f32,
    end: f32,
    /// Its middle, also if that is behind the train.
    middle: f32,
    name: String,
    kind: hud::MarkerKind,
}

/// The ribbon in the middle of the route's track tiles that has curves, and its first curve.
fn start_ribbon(route: &Route) -> Result<(Guid, Curve)> {
    let mut tiles = route.tiles(Layer::Track)?;
    let middle = tiles.len() / 2;
    tiles.rotate_left(middle);
    for tile in tiles {
        let ribbons = route.track_curves(tile)?;
        if let Some((id, curves)) = ribbons.into_iter().find(|(_, curves)| !curves.is_empty()) {
            return Ok((id, curves[0]));
        }
    }
    Err("the route has no track".into())
}

pub(crate) fn named_texture_set(
    library: &Library,
    blueprint_bytes: &[u8],
    field: &str,
) -> Option<HashMap<String, String>> {
    use serz::lookup::{Ids, list, text};

    let document = serz::read(blueprint_bytes).ok()??;
    let ids = Ids::new(&document.root);
    let blueprint = ids.object(&document.root, "Blueprint")?;
    // A digital clock keeps its sets with the component that updates it; a signal's render
    // blueprint is its `_object`.
    let render = ids
        .object(blueprint, "RenderComponent")
        .or_else(|| ids.object(blueprint, "UpdateComponent"))
        .or_else(|| ids.object(blueprint, "_object"))?;
    let named = ids.object(render, field)?;
    let set = ids.object(named, "BlueprintSetID")?;
    let provider = text(set, "Provider")?;
    let product = text(set, "Product")?;
    let path = text(named, "BlueprintID")?;
    if provider.is_empty() || product.is_empty() || path.is_empty() {
        return None;
    }
    let bytes = library.read_blueprint(provider, product, path)?.ok()?;
    let document = serz::read(&bytes).ok()??;
    let ids = Ids::new(&document.root);
    let blueprint = ids.object(&document.root, "Blueprint")?;
    let entries = list(blueprint, "TextureEntry")?;
    Some(
        ids.objects(entries)
            .filter_map(|entry| {
                Some((
                    text(entry, "TextureName")?.to_owned(),
                    text(entry, "TextureID")?.to_owned(),
                ))
            })
            .collect(),
    )
}

/// The detail of the game's view distance setting that sees about as far as `distance` metres: its
/// scenery is there for 1 to 2 km, and for 2 to 3 at the highest.
fn detail_at(distance: f64) -> Detail {
    match distance {
        ..1000.0 => Detail::Low,
        ..2000.0 => Detail::Medium,
        ..3000.0 => Detail::High,
        _ => Detail::Highest,
    }
}

/// What the workers read from.
struct Source {
    route: Route,
    style: GroundStyle,
    loader: Loader,
    fittings: Kit,
    /// The scenery the route keeps apart from its tiles, by the tile it stands on.
    global: OnceLock<HashMap<Tile, Vec<Entity>>>,
    /// What stands beside the track.
    trackside: OnceLock<Trackside>,
    /// The ribbons of the track network, by id.
    ribbons: OnceLock<(HashMap<Guid, Ribbon>, TrackGraph, Vec<Motor>)>,
    /// Where track lines run into each other.
    junctions: OnceLock<Junctions>,
    terrain: Cache<Terrain>,
    mixes: Cache<GroundMix>,
    /// The holes in the ground, by the tile they belong to.
    holes: Cache<Vec<GroundHole>>,
    /// What the scenario has placed besides the route's own scenery.
    added: Mutex<HashMap<Tile, Vec<Entity>>>,
    /// The textures on the ground of the loaded tiles, if something grows on any.
    flora: Mutex<HashMap<Tile, Arc<GroundCells>>>,
    openings: Mutex<tufts::Openings>,
    /// Whether a kind of volume keeps rain and snow out.
    shelters: Mutex<HashMap<BlueprintId, Option<world::OcclusionVolume>>>,
    /// Those of water. `None` for one that cannot be read.
    waters: Mutex<HashMap<BlueprintId, Option<WaterBlueprint>>>,
}

/// What stands beside the track, by tile, and what each speed sign among it shows.
struct Trackside {
    tiles: HashMap<Tile, Vec<Entity>>,
    texts: HashMap<Guid, (String, String)>,
}

/// Files of one kind by tile. `None` where there is none.
type Cache<T> = Mutex<HashMap<Tile, Option<Arc<T>>>>;

impl RouteView {
    /// How long finished tiles are taken in for in one frame, so that frames stay short. The one
    /// begun last may take longer.
    const TAKING: Duration = Duration::from_millis(1);
    /// The same while a tile is missing that can be seen.
    const TAKING_IN_HURRY: Duration = Duration::from_millis(2);

    pub fn open(args: &Args, renderer: &mut Renderer) -> Result<Self> {
        let (folder, distance) = (std::path::absolute(&args.path)?, args.distance);
        // <RailWorks>/Content/Routes/<id>
        let root = folder
            .ancestors()
            .nth(3)
            .ok_or("the route is not in a game folder")?;
        let library = Arc::new(Library::new(root.join("Assets")));
        let route = Route::open(&folder)?;
        for pack in &route.properties.products {
            library.use_pack(&pack.provider, &pack.product);
        }
        println!("{}", route.properties.name.any());
        let style = ground_style(&library, route.properties.terrain.as_ref())?;
        // A route before this one may have left its season, and the train loads by it.
        renderer
            .uploader()
            .set_season(crate::surroundings::season_of("SEASON_SUMMER"));
        let train = args
            .train
            .as_deref()
            .map(|path| Train::new(args, path, &route, &library, renderer))
            .transpose()?;
        let source = Arc::new(Source {
            route,
            style,
            loader: Loader::new(library.clone(), renderer.uploader().clone()),
            fittings: Kit::new(library.clone(), renderer.uploader().clone()),
            global: OnceLock::new(),
            trackside: OnceLock::new(),
            ribbons: OnceLock::new(),
            junctions: OnceLock::new(),
            terrain: Mutex::default(),
            mixes: Mutex::default(),
            holes: Mutex::default(),
            added: Mutex::default(),
            flora: Mutex::default(),
            openings: Mutex::default(),
            shelters: Mutex::default(),
            waters: Mutex::default(),
        });
        let mut surroundings = Surroundings::new(&library, &source.route.properties, 12.0 * 3600.0);
        surroundings.set_deferred(!args.forward_lighting);
        load_reflection(renderer, root);
        load_waves(renderer, root);
        let ground_season = surroundings.season();
        let pictures = ground_pictures(&library, &source.style, ground_season);
        let ground = Ground::new(renderer, &pictures, load_detail(root).as_ref());
        let workers = {
            let (source, loader) = (source.clone(), ground.loader(renderer));
            Workers::new(move |job| match job {
                Job::Ground(tile) => match source.ground(tile) {
                    Some(data) => loader
                        .tile(tile, &data)
                        .map_or(Done::NoRoom, |ground| Done::Ground(Some(ground))),
                    None => Done::Ground(None),
                },
                Job::Scenery(tile) => Done::Scenery(source.scenery(tile)),
            })
        };
        Ok(Self {
            people: People::new(&source),
            seen_from: None,
            ground,
            ground_season,
            ground_tiles: HashMap::new(),
            scenery_tiles: HashMap::new(),
            lamp_tiles: HashMap::new(),
            chimney_tiles: HashMap::new(),
            smoke: Smoke::default(),
            shelter_tiles: HashMap::new(),
            shade_tiles: HashMap::new(),
            grove_tiles: HashMap::new(),
            water_tiles: HashMap::new(),
            blades: HashMap::new(),
            levers: HashMap::new(),
            crowd: Crowd::default(),
            poses: Poses::default(),
            tufts: tufts::Tufts::default(),
            backstage: Backstage::new(),
            crowd_is_old: false,
            clock: 0.0,
            workers,
            source,
            distance,
            budget: Budget::new(args.gpu_memory),
            gauge: Gauge::new(renderer.device()),
            looks: Looks::default(),
            refusals: 0,
            broken: HashSet::new(),
            chosen_at: None,
            origin: world::NearOrigin::default(),
            train,
            inside: None,
            awaited: None,
            in_play: false,
            midnight_offset: 12.0 * 3600.0,
            scenario: None,
            exit_on_spad: false,
            coupling: CouplingOptions::default(),
            uncoupling: false,
            volumes: [1.0, 0.5],
            sound_effects: false,
            task: None,
            saved_camera: None,
            popups: Popups::default(),
            hud: None,
            surroundings,
            library,
        })
    }

    /// How much of the route and its trains is loaded, in words.
    pub fn loaded(&self) -> String {
        let copies: usize = self.crowd.models.iter().map(|(_, of)| of.len()).sum();
        let trains = self.train.as_ref();
        let (here, models) = trains.map_or((0, 0), |train| train.garage.count());
        format!(
            "{} tiles, {} scenery models in {copies} places, {} trains with {} of {models} models, {} people on platforms",
            self.scenery_tiles.len(),
            self.crowd.models.len(),
            trains.map_or(0, |train| 1 + train.others.len()),
            here,
            self.people.count(),
        )
    }

    /// A number made from where every vehicle is, how its nodes are posed and the lettering its
    /// scripts gave it. The same drive gives the same number unless the simulation has changed.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{DefaultHasher, Hasher};
        let mut hasher = DefaultHasher::new();
        let Some(train) = &self.train else { return 0 };
        let others = train.others.iter().enumerate();
        let others = others.map(|(index, stock)| (Some(index), stock));
        for (of, stock) in std::iter::once((None, &train.stock)).chain(others) {
            for (index, car) in stock.cars.iter().enumerate() {
                let speed = train.drive.as_ref().map(|drive| drive.speed_of(of));
                let texts = train.drive.as_ref().map(|drive| drive.texts(of, index));
                let mut texts: Vec<_> = texts.into_iter().flatten().collect();
                texts.sort();
                let children = car.text_models.iter().map(|child| &child.pose);
                let children: Vec<_> = children.collect();
                let state = format!(
                    "{speed:?}{texts:?}{:?}{:?}{children:?}",
                    car.place, car.pose
                );
                hasher.write(state.as_bytes());
            }
        }
        hasher.finish()
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    /// Whether the player's `GameplayExitOnSPAD` option is on.
    pub fn set_exit_on_spad(&mut self, on: bool) {
        self.exit_on_spad = on;
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut()) {
            drive.exit_on_spad = on;
        }
    }

    /// How the player's train couples to others.
    pub fn set_coupling(&mut self, options: CouplingOptions) {
        self.coupling = options;
        if let Some(train) = &mut self.train {
            train.shunting.auto = options.on_contact;
            if let Some(drive) = &mut train.drive {
                drive.couple_any = options.any_type;
            }
        }
    }

    /// Couples the driven train to the one by its end. Returns what to tell the player.
    pub fn couple(&mut self) -> Option<String> {
        let ready = self.train.as_mut()?.request_coupling();
        (!ready).then(|| "there is no train to couple to".to_owned())
    }

    /// The coupling at the point `at` of the picture from `camera`, as for
    /// [`cab_node`](Self::cab_node).
    pub fn pick_coupling(
        &self,
        camera: &Camera,
        at: [f32; 2],
        aspect: f32,
    ) -> Option<CouplingPick> {
        let ray = camera.ray(at[0], at[1], aspect);
        self.train.as_ref()?.pick_coupling(camera.position, ray)
    }

    /// Whether the player is choosing where to uncouple on the HUD.
    pub fn is_uncoupling(&self) -> bool {
        self.uncoupling
    }

    /// Does what a click on a coupling asks.
    pub fn work_coupling(&mut self, pick: CouplingPick) {
        self.uncoupling = false;
        let Some(train) = &mut self.train else { return };
        match pick {
            CouplingPick::Couple => {
                train.request_coupling();
            }
            CouplingPick::Uncouple(at) => train.request_uncoupling(at),
        }
    }

    /// Brightness and contrast, as the settings page gives them.
    pub fn set_levels(&mut self, levels: [u32; 2]) {
        self.surroundings.set_levels(levels);
    }

    /// The volume of everything and of ambient sounds, 0 to 1.
    pub fn set_volumes(&mut self, volumes: [f32; 2]) {
        self.volumes = volumes;
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut()) {
            drive.set_volumes(volumes);
        }
    }

    /// Turns the sound effects on or off: the game's option `SoundEAX`.
    pub fn set_sound_effects(&mut self, on: bool) {
        self.sound_effects = on;
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut()) {
            drive.set_sound_effects(on);
        }
    }

    /// How far to see, metres.
    pub fn set_distance(&mut self, distance: f64) {
        if self.distance != distance {
            self.distance = distance;
            self.chosen_at = None;
        }
    }

    /// The game's folder, which holds `Assets`.
    pub fn game_folder(&self) -> &Path {
        self.library.root().parent().unwrap_or(Path::new(""))
    }

    /// Makes the time of day now `seconds` after midnight.
    pub fn set_time_of_day(&mut self, seconds: u32) {
        self.midnight_offset = f64::from(seconds) - self.clock;
        self.surroundings.begin_at(seconds as f32);
    }

    /// Lets the train's scripts and sounds know about the time and weather `seconds` ago, and
    /// passes on what the scripts ask of the weather.
    fn tell_train(&mut self, seconds: f64) {
        let time = self.midnight_offset + self.clock - seconds;
        let season = self.surroundings.season();
        let conditions = *self.surroundings.conditions();
        let night = self.surroundings.darkness() > 0.0;
        if let Some(signals) = self.train.as_mut().and_then(|train| train.signals.as_mut()) {
            signals.set_night(night);
        }
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut()) {
            drive.set_night(night);
        }
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut())
            && let Some(chain) = drive.set_surroundings(time, season, &conditions)
        {
            self.surroundings.set_chain(&chain);
        }
    }

    /// The driver has this HUD now. The unit is read anew when it is another one.
    pub fn show_hud(&mut self, mode: hud::Mode) {
        let changed = self.hud.replace(mode) != Some(mode);
        if let Some(train) = &mut self.train
            && (changed || train.metric.is_none())
        {
            train.read_unit();
        }
    }

    /// What the HUD shows, if a train is driven.
    pub fn situation(&self) -> Option<hud::Situation> {
        let train = self.train.as_ref()?;
        Some(hud::Situation {
            clock: self.midnight_offset + self.clock,
            metric: train.metric.unwrap_or_default(),
            reading: train.drive.as_ref()?.reading(),
            track: train.line(self.source.route.properties.speed_signs),
            uncoupling: self.uncoupling,
            goal: self.goal(),
            brake_says: None,
        })
    }

    /// Puts a train on the spawn point, replacing any there, and drives it.
    pub fn spawn(
        &mut self,
        renderer: &mut Renderer,
        train: &fleet::Train,
        spawn: &SpawnPoint,
        throttle: f32,
    ) -> Result<()> {
        self.put(renderer, train, Stand::Spawn(spawn), throttle)?;
        self.begin(None);
        Ok(())
    }

    /// Drives the train the scenario started has placed for the player.
    pub fn drive_placed(&mut self, renderer: &mut Renderer, throttle: f32) -> Result<()> {
        let consist = self
            .scenario
            .as_ref()
            .and_then(|scenario| scenario.player.clone())
            .ok_or("the scenario has no train for the player")?;
        let train = fleet::placed(&self.library, &consist)?;
        self.put(renderer, &train, Stand::Placed(&consist), throttle)?;
        // The driver finds the levers where the blueprint has them, not ready to go.
        if let Some(drive) = self.drive_mut() {
            drive.leave_reverser();
        }
        self.begin(Some(&consist));
        let rolling = self.scenario.as_mut().and_then(|own| own.rolling.take());
        if let (Some(rolling), Some(drive)) = (rolling, self.drive_mut()) {
            drive.start_rolling(&rolling);
        }
        Ok(())
    }

    fn put(
        &mut self,
        renderer: &mut Renderer,
        train: &fleet::Train,
        stand: Stand<'_>,
        throttle: f32,
    ) -> Result<()> {
        self.task = None;
        self.uncoupling = false;
        self.popups.clear();
        self.people.clear();
        // The scenery is gathered again, so that the new signals can dress theirs.
        self.chosen_at = None;
        let changes = self.scenario.as_ref().map(|scenario| TrackChanges {
            points: &scenario.junctions,
            states: &scenario.states,
            replaced: &scenario.replaced,
        });
        let others = self.other_trains();
        self.train = Some(Train::standing(
            &self.source.route,
            &self.library,
            renderer,
            train,
            stand,
            &others,
            changes.unwrap_or_default(),
            throttle,
            Opening {
                time_of_day: self.midnight_offset + self.clock,
                season: self.surroundings.season(),
                weather: *self.surroundings.conditions(),
            },
        )?);
        // The route map shows what the scenario puts beside the track too.
        if let (Some(train), Some(scenario)) = (&mut self.train, &self.scenario) {
            let added = scenario.added.iter();
            let added = added.map(|(ribbon, property)| (*ribbon, property));
            train.chart.include(added, &self.library);
        }
        // Freight drivers (`ServiceClass` 4 to 7) are held to the secondary limits.
        if let Some(train) = &mut self.train {
            train.secondary = match stand {
                Stand::Placed(consist) => consist
                    .driver
                    .as_ref()
                    .is_some_and(|driver| (4..=7).contains(&driver.service_class)),
                Stand::Spawn(_) => false,
            };
        }
        // Told the time and weather first, so that the scenario script sees them as it starts.
        self.tell_train(0.0);
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut()) {
            drive.exit_on_spad = self.exit_on_spad;
            drive.couple_any = self.coupling.any_type;
            drive.set_volumes(self.volumes);
            drive.set_sound_effects(self.sound_effects);
        }
        if let Some(train) = &mut self.train {
            train.shunting.auto = self.coupling.on_contact;
        }
        if let Some(scenario) = &self.scenario
            && let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut())
        {
            drive.career = scenario.career.is_some();
        }
        Ok(())
    }

    /// A place to start: above the track in the middle of the route.
    pub fn start(&self) -> Result<(DVec3, f32)> {
        let (_, curve) = start_ribbon(&self.source.route)?;
        let [x, z] = curve.start.metres();
        let mut position = DVec3::new(x, 0.0, z);
        let yaw = curve.direction[0].atan2(curve.direction[1]);
        position.y = self.height(position).unwrap_or(0.0) + 30.0;
        Ok((position, yaw))
    }

    /// Throws the next points ahead of the driven train, or behind it, as the driver sees it.
    /// Returns what to tell the player, if anything was done.
    pub fn throw_points(&mut self, behind: bool) -> Option<String> {
        let roams = self.scenario.as_ref().is_none_or(|of| of.free_roam);
        self.train.as_mut()?.throw_points(behind, roams)
    }

    /// The height of the ground.
    pub fn height(&self, position: DVec3) -> Option<f64> {
        self.source.height(position)
    }

    pub fn advance(&mut self, seconds: f64) {
        self.popups.advance(seconds);
        // A message may hold the game until it is closed.
        if self.popups.pausing() {
            return;
        }
        self.clock += seconds;
        let time = self.midnight_offset + self.clock;
        self.surroundings.update(time.rem_euclid(86400.0) as f32);
        self.surroundings.drift(seconds as f32);
        let wind_speed = self.surroundings.conditions().wind_speed;
        self.tufts.blow(wind_speed, seconds as f32);
        self.tell_train(seconds);
        self.crowd.advance(seconds as f32);
        self.crowd.set_time(time, &self.source.loader);
        self.watch_permission();
        let began = self.scenario.as_ref().map_or(0.0, |of| of.began);
        if let Some(train) = &mut self.train {
            train.traffic.now = self.clock - began;
            train.advance(seconds);
            train.wet_windows(seconds, self.inside, &self.surroundings);
            if let Some(signals) = &mut train.signals {
                signals.dress_changed(&mut self.crowd, &self.source.loader);
            }
            for blade in self.blades.values_mut().flatten() {
                blade.advance(&train.graph, seconds as f32);
            }
            for lever in self.levers.values_mut().flatten() {
                if lever.advance(&train.graph, seconds as f32) {
                    self.crowd.throw(lever.object, lever.ratio());
                }
            }
        }
        self.blow_smoke(seconds);
        self.run_people(seconds);
        self.run_scenario(seconds);
        self.guide(seconds);
    }

    /// The driver's controls and instruments, if the train is driven.
    pub fn drive_mut(&mut self) -> Option<&mut Drive> {
        self.train.as_mut()?.drive.as_mut()
    }

    /// Speed and levers, if the train is driven.
    pub fn status(&self) -> Option<String> {
        Some(self.train.as_ref()?.drive.as_ref()?.status())
    }

    pub fn debug_lines(&self) -> Option<Vec<String>> {
        Some(self.train.as_ref()?.drive.as_ref()?.debug_lines())
    }

    /// Where the camera in use is after `seconds`. The vehicle it is inside, if any, is drawn
    /// from there.
    pub fn camera(&mut self, rig: &mut Rig, seconds: f32, held: camera::Held) -> Camera {
        self.answer(rig);
        if !self.in_play
            && let Some(drive) = self.drive_mut()
        {
            drive.enter_cab();
        }
        let speed = self.train.as_mut().map_or(0.0, Train::signed_speed);
        let source = &self.source;
        let ground = |at| source.height(at);
        let train = self.train.as_ref();
        let vehicles = train.map(Train::camera_vehicles).unwrap_or_default();
        let driver = train.map_or(0, |train| train.driver);
        let track = |front: bool, beyond: f32| {
            let train = train?;
            let behind = if front {
                -beyond
            } else {
                train.stock.length() + beyond
            };
            train.stock.on_track(train.rails(), behind, false)
        };
        let crowd = &self.crowd;
        let sees = |from: DVec3, to: DVec3| {
            // The land first, looked at every few metres, then what stands on it.
            let steps = (from.distance(to) / 5.0).ceil().max(1.0) as u32;
            let clear = (1..steps).all(|step| {
                let at = from.lerp(to, f64::from(step) / f64::from(steps));
                ground(at).is_none_or(|height| height <= at.y)
            });
            clear && !crowd.blocks(from, to)
        };
        let scene = camera::Scene {
            vehicles: &vehicles,
            driver,
            speed,
            clock: train.map_or(0.0, |train| train.clock),
            ground: &ground,
            track: &track,
            sees: &sees,
        };
        let ready = |car| !self.in_play || train.is_none_or(|train| train.has_interior(car));
        let (camera, awaited) = rig.update_when(seconds, held, &scene, ready);
        self.awaited = awaited;
        self.inside = rig.inside(train.map_or(0, |train| train.seen_cab().vehicle));
        if rig.take_no_cab() {
            self.say_no_cab();
        }
        camera
    }

    /// The node of the cab, or of a part added to it, at the point `at` of the picture from `camera` (0 to 1 from
    /// the left and from the bottom), with the cab posed as it is drawn.
    pub fn cab_node(&self, camera: &Camera, at: [f32; 2], aspect: f32) -> Option<&str> {
        /// How far the game's pointing ray reaches.
        const REACH: f32 = 50.0;
        let train = self.train.as_ref()?;
        let (model, mesh) = train.cab.as_ref()?;
        let drive = train.drive.as_ref()?;
        // Another cab than the driver's is only looked at.
        if drive.seen_cab() != drive.seat() {
            return None;
        }
        let place = train.cab_placement()?;
        let into = place.axes.inverse();
        let origin = into * (camera.position - place.position).as_vec3();
        let direction = (into * camera.ray(at[0], at[1], aspect)).normalize();
        let pose = train.cab_pose.as_ref();
        let hit = mesh.nearest(origin, direction, REACH, |node| {
            Some(model.nodes().node_matrix(node, pose))
        });
        // An added part only counts where it is shown and takes input: many are drawn over the
        // cab's own levers, which are still the ones to point at.
        let parts = train.cab_parts.iter().filter_map(|part| {
            let pose = Some(&part.pose);
            let place = |node| {
                let shown = part.model.nodes().shows_node(node, pose);
                shown.then(|| part.matrix * part.model.nodes().node_matrix(node, pose))
            };
            let (distance, node) = part
                .mesh
                .as_ref()?
                .nearest(origin, direction, REACH, place)?;
            node.is_some_and(|node| drive.cab_takes(node))
                .then_some((distance, node))
        });
        hit.into_iter()
            .chain(parts)
            .min_by(|a, b| a.0.total_cmp(&b.0))?
            .1
    }

    /// Starts the scripts of the trains the camera has come to, one a frame unless `all`.
    fn wake_trains(&mut self, eye: DVec3, all: bool) {
        /// Metres. Further off nothing scripts do can be made out.
        const SEEN: f64 = 1500.0;
        let Some(train) = &mut self.train else { return };
        let Some(drive) = &mut train.drive else {
            return;
        };
        let others = train.others.iter_mut().enumerate();
        let near = others.filter(|(_, other)| !other.awake && other.is_near(eye, SEEN));
        for (index, other) in near.take(if all { usize::MAX } else { 1 }) {
            drive.wake(index);
            other.awake = true;
        }
    }

    /// Loads what the camera needs. With `wait`, only returns when all of it is there.
    pub fn update(&mut self, renderer: &mut Renderer, camera: &Camera, wait: bool) {
        /// Times what did not fit is loaded again right away, each with less of everything.
        const AGAIN: usize = 2;
        self.load(renderer, camera, wait);
        for _ in 0..AGAIN {
            if !self.keep_within(renderer) || !wait {
                break;
            }
            self.load(renderer, camera, wait);
        }
    }

    fn load(&mut self, renderer: &mut Renderer, camera: &Camera, wait: bool) {
        self.in_play = !wait;
        self.seen_from = Some(camera.position);
        /// Metres from the camera within which the game looks for them.
        const SHELTERS: f32 = 40.0;
        let shelters = self.shelter_tiles.values().flatten();
        let near = |shelter: &&Shelter| shelter.is_near(camera.position, SHELTERS);
        self.surroundings
            .look_from(camera.position, shelters.filter(near).copied().collect());
        self.wake_trains(camera.position, wait);
        self.origin.follow([camera.position.x, camera.position.z]);
        if let Some(train) = &mut self.train {
            train.origin = self.origin;
            if let Some(signals) = &mut train.signals {
                signals.set_origin(self.origin);
            }
            if let Some(drive) = &mut train.drive {
                drive.set_origin(self.origin);
            }
        }
        let (distance, tight) = (self.seen_distance(), self.budget.level().tight);
        if let Some(train) = &mut self.train {
            let gone = train.follow_cab(wait);
            if !gone.is_empty() {
                self.backstage.drop(gone);
            }
            let passenger = self.inside.filter(|&(_, cab)| !cab).map(|(car, _)| car);
            train.want_interiors([passenger, self.awaited], tight);
            train.load_models(renderer, camera.position, distance, (wait, tight));
        }
        let here = tile_at(camera.position);
        if self.chosen_at != Some(here) {
            self.choose(here);
            self.crowd_is_old = true;
        }
        let hurry = wait || self.is_late(here);
        self.workers.hurry(hurry);
        let most = if hurry {
            Self::TAKING_IN_HURRY
        } else {
            Self::TAKING
        };
        let start = Instant::now();
        while wait || start.elapsed() < most {
            let done = if wait {
                self.workers.wait()
            } else {
                self.workers.take()
            };
            let Some((job, done)) = done else { break };
            let (Job::Ground(tile) | Job::Scenery(tile)) = job;
            if !self.is_near(tile, here, 1.0) {
                continue;
            }
            match done {
                Done::Ground(ground) => {
                    self.ground_tiles.insert(tile, ground);
                }
                // Asked for again. `keep_within` may have seen the refusal before this was taken,
                // when the tile still counted as being worked on.
                Done::NoRoom => self.chosen_at = None,
                Done::Scenery(SceneryTile {
                    objects,
                    moved: (mut blades, mut levers),
                    sounds,
                    lamps,
                    chimneys,
                    shelters,
                    shades,
                    groves,
                    waters,
                }) => {
                    self.lamp_tiles.insert(tile, lamps);
                    // Those of a tile that is loaded anew go on smoking.
                    self.chimney_tiles.entry(tile).or_insert(chimneys);
                    self.shelter_tiles.insert(tile, shelters);
                    self.shade_tiles.insert(tile, shades);
                    self.grove_tiles.insert(tile, groves);
                    self.water_tiles.insert(tile, waters);
                    // Those of a tile that is loaded anew are playing.
                    if !self.broken.remove(&tile) || !self.scenery_tiles.contains_key(&tile) {
                        self.place_sounds(tile, &sounds);
                    }
                    for blade in &mut blades {
                        renderer.prepare(&blade.model);
                        // The train's track knows how the points are set now.
                        if let Some(train) = &self.train {
                            blade.snap(&train.graph);
                        }
                    }
                    if let Some(train) = &self.train {
                        levers.iter_mut().for_each(|lever| lever.snap(&train.graph));
                    }
                    self.blades.insert(tile, blades);
                    self.levers.insert(tile, levers);
                    self.scenery_tiles.insert(tile, Arc::new(objects));
                    self.crowd_is_old = true;
                }
            }
        }
        self.sort_scenery(renderer, wait);
    }

    /// Asks for the tiles around one, and drops those far away.
    fn choose(&mut self, here: Tile) {
        self.chosen_at = Some(here);
        // A little further than needed, so that going back and forth loads nothing.
        let reach = self.seen_distance() / f64::from(TILE_SIZE);
        let near = |tile: Tile, spare: f64| is_within(tile, here, reach + spare);
        let kept = if self.budget.level().tight { 1.0 } else { 2.0 };
        let keep = |tile: Tile| near(tile, kept);
        let gone = (
            take_out(&mut self.ground_tiles, keep),
            take_out(&mut self.scenery_tiles, keep),
            take_out(&mut self.lamp_tiles, keep),
            take_out(&mut self.chimney_tiles, keep),
            take_out(&mut self.blades, keep),
            take_out(&mut self.grove_tiles, keep),
        );
        self.backstage.drop(gone);
        self.levers.retain(|&tile, _| keep(tile));
        self.shelter_tiles.retain(|&tile, _| keep(tile));
        self.shade_tiles.retain(|&tile, _| keep(tile));
        self.water_tiles.retain(|&tile, _| keep(tile));
        self.broken.retain(|&tile| keep(tile));
        if let Some(drive) = self.train.as_mut().and_then(|train| train.drive.as_mut()) {
            drive.keep_sound_tiles(keep);
        }
        let source = self.source.clone();
        let forget = move || source.forget(|tile| is_within(tile, here, reach + kept + 1.0));
        self.backstage.run(forget);

        let steps = reach.ceil() as i32 + 1;
        let mut wanted: Vec<Job> = (-steps..=steps)
            .flat_map(|x| (-steps..=steps).map(move |z| [here[0] + x, here[1] + z]))
            .filter(|&tile| near(tile, 1.0))
            .flat_map(|tile| {
                let ground = !self.ground_tiles.contains_key(&tile);
                let scenery =
                    !self.scenery_tiles.contains_key(&tile) || self.broken.contains(&tile);
                let ground = ground.then_some(Job::Ground(tile));
                ground
                    .into_iter()
                    .chain(scenery.then_some(Job::Scenery(tile)))
            })
            .collect();
        wanted.sort_by_key(|&job| match job {
            // Ground comes sooner, as if it were nearer, because it is seen first.
            Job::Ground(tile) => distance_squared(tile, here) / 4,
            Job::Scenery(tile) => distance_squared(tile, here),
        });
        self.workers.want(wanted.into_iter());
    }

    /// Gives the driven train's sound those of a scenery tile.
    fn place_sounds(&mut self, tile: Tile, sounds: &[SceneSound]) {
        let clock = self.clock as f32;
        let Some(train) = &mut self.train else { return };
        let signals = train.signals.as_ref();
        let Some(drive) = &mut train.drive else {
            return;
        };
        let sounds = sounds
            .iter()
            // What signalling runs was placed with its script's names.
            .filter(|found| !signals.is_some_and(|s| s.is_crossing(found.sound.object)))
            .map(|found| {
                let mut cycle = found.cycle.clone();
                if let Some(cycle) = &mut cycle {
                    // As far on as what is drawn.
                    cycle.time = (cycle.time + clock) % cycle.length;
                }
                (&found.sound, cycle)
            });
        drive.place_sounds(&self.library, Some(tile), sounds);
    }

    /// Whether a tile can be seen from anywhere on `here`, with `spare` tiles more.
    fn is_near(&self, tile: Tile, here: Tile, spare: f64) -> bool {
        is_within(
            tile,
            here,
            self.seen_distance() / f64::from(TILE_SIZE) + spare,
        )
    }

    /// Gives the ground the pictures and distant colour of the season it is now.
    fn show_ground_of_season(&mut self, renderer: &Renderer) {
        let season = self.surroundings.season();
        let style = &self.source.style;
        if season != self.ground_season {
            let pictures = ground_pictures(&self.library, style, season);
            let detail = load_detail(self.game_folder());
            self.ground
                .set_pictures(renderer, &pictures, detail.as_ref());
            self.ground_season = season;
        }
        self.ground.set_distant(style.distant_colour(season));
    }

    /// Moves the rain on the windows on without drawing anything, for a picture of it later.
    pub fn run_windows(&mut self, renderer: &mut Renderer) {
        let Some(train) = &mut self.train else { return };
        let uploader = renderer.uploader();
        train.ready_windows(
            &self.library,
            uploader,
            self.inside,
            &self.surroundings,
            !self.in_play,
        );
        if let Some(step) = train.windows.step() {
            renderer.move_glass(&step);
        }
    }

    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        target: &wgpu::TextureView,
        size: (u32, u32),
        camera: &Camera,
        time: f64,
    ) {
        self.show_ground_of_season(renderer);
        let second = (self.midnight_offset + self.clock).rem_euclid(86400.0) as u32;
        if let Some(train) = &mut self.train {
            train.update_text_models(renderer, camera.position, second);
            let uploader = renderer.uploader();
            train.ready_windows(
                &self.library,
                uploader,
                self.inside,
                &self.surroundings,
                !self.in_play,
            );
        }
        self.gather_smoke(camera, size);
        for (model, _) in &self.crowd.models {
            renderer.prepare(model);
        }
        let season = self.surroundings.season();
        self.tufts.update(&self.source, renderer, camera, season);
        let groves: Vec<_> = self.grove_tiles.values().flatten().collect();
        for grove in &groves {
            renderer.prepare(grove.model());
        }
        let people = self.people.drawn(camera, self.seen_distance());
        people.models().for_each(|model| renderer.prepare(model));
        let people_poses = people.poses();
        self.surroundings.prepare_sky(&self.library, renderer);
        self.surroundings
            .prepare_precipitation(&self.library, renderer);
        renderer.set_environment(self.surroundings.environment(camera));
        renderer.set_detail(detail_at(self.distance));
        let tiles: Vec<_> = self.ground_tiles.values().flatten().collect();
        let crowd_poses = self.crowd.poses(std::mem::take(&mut self.poses).emptied());
        let mut batches: Vec<_> = self
            .crowd
            .models
            .iter()
            .zip(crowd_poses.each())
            .zip(self.crowd.casts())
            .map(|(((model, placements), poses), casts)| Batch {
                model,
                placements,
                poses,
                casts: *casts,
            })
            .collect();
        batches.extend(people.batches(&people_poses));
        let vehicles = self
            .train
            .as_ref()
            .map(|train| train.placements(self.inside, camera.position, self.seen_distance()))
            .unwrap_or_default();
        let cab_place: Vec<_> = self
            .train
            .as_ref()
            .filter(|_| matches!(self.inside, Some((_, true))))
            .and_then(Train::cab_placement)
            .into_iter()
            .collect();
        let passenger = self
            .train
            .as_ref()
            .zip(self.inside)
            .and_then(|(train, at)| {
                let model = train.passenger_interior(at.0).filter(|_| !at.1)?;
                Some((model, train.stock.cars.get(at.0)?.place?))
            });
        let passenger_place: Vec<_> = passenger.iter().map(|(_, place)| *place).collect();
        let coupler_places = self
            .train
            .as_ref()
            .map(|train| train.coupler_places(camera.position, self.seen_distance()))
            .unwrap_or_default();
        let coupler_poses: Vec<Vec<Option<&NodePose>>> = coupler_places
            .iter()
            .map(|places| vec![None; places.len()])
            .collect();
        let cab_poses = [self
            .train
            .as_ref()
            .and_then(|train| train.cab_pose.as_ref())];
        if let Some(train) = &self.train {
            batches.extend(vehicles.batches());
            for ((model, placements), poses) in train
                .couplers
                .models
                .iter()
                .zip(&coupler_places)
                .zip(&coupler_poses)
            {
                batches.push(Batch {
                    model,
                    placements,
                    poses,
                    casts: true,
                });
            }
            if let Some((model, _)) = &train.cab {
                batches.push(Batch {
                    model,
                    placements: &cab_place,
                    poses: &cab_poses,
                    casts: true,
                });
            }
            if let Some((model, _)) = &passenger {
                batches.push(Batch {
                    model,
                    placements: &passenger_place,
                    poses: &[None],
                    casts: true,
                });
            }
        }
        let part_places: Vec<Vec<Placement>> = self
            .train
            .iter()
            .flat_map(|train| &train.cab_parts)
            .map(|part| {
                cab_place
                    .iter()
                    .map(|car| Placement {
                        position: car.position
                            + DVec3::from(car.axes * part.matrix.w_axis.truncate()),
                        axes: car.axes * Mat3::from_mat4(part.matrix),
                        palettes: [0; 2],
                    })
                    .collect()
            })
            .collect();
        let part_poses: Vec<_> = self
            .train
            .iter()
            .flat_map(|train| &train.cab_parts)
            .map(|part| [Some(&part.pose)])
            .collect();
        let parts = self.train.iter().flat_map(|train| &train.cab_parts);
        for ((part, placements), poses) in parts.zip(&part_places).zip(&part_poses) {
            batches.push(Batch {
                model: &part.model,
                placements,
                poses,
                casts: true,
            });
        }
        batches.extend(self.blades.values().flatten().map(|blade| Batch {
            model: &blade.model,
            placements: std::slice::from_ref(&blade.placed),
            poses: &[],
            casts: true,
        }));
        let eye = camera.position;
        let darkness = self.surroundings.darkness();
        let seconds = self.surroundings.seconds();
        let mut lamp_list = Vec::new();
        let mut flares = Vec::new();
        let signals = self.train.as_ref().and_then(|train| train.signals.as_ref());
        for lamp in self.lamp_tiles.values().flatten() {
            let slots = &lamp.mount.slots;
            let off = signals.is_some_and(|s| s.is_off(lamp.object, slots));
            let state = signals.and_then(|s| s.light(lamp.object, slots));
            let state = state.unwrap_or_default();
            if off && !state.awake {
                continue;
            }
            let shown = flares.len();
            lamp.add(eye, darkness, &state, seconds, &mut lamp_list, &mut flares);
            if off {
                flares.truncate(shown);
            }
        }
        if let Some(train) = &self.train {
            train.add_lamps(
                eye,
                self.seen_distance(),
                darkness,
                seconds,
                &mut lamp_list,
                &mut flares,
            );
        }
        let precipitation = self.surroundings.precipitation(camera);
        let waters: Vec<_> = self.water_tiles.values().flatten().copied().collect();
        let shades: Vec<_> = self.shade_tiles.values().flatten().copied().collect();
        let clouds = self.surroundings.clouds();
        let glass = self.train.as_ref().and_then(|train| train.windows.step());
        let scene = Scene {
            shades: &shades,
            waters: &waters,
            clouds: &clouds,
            cloud_shadows: self.surroundings.cloud_shadows(),
            // ASSUMPTION(Q168): only what is seen of the vehicle throws shadows.
            inside: self.inside.is_some(),
            precipitation: precipitation.as_ref(),
            smoke: Some(self.smoke.drawn()),
            batches: &batches,
            stills: self.crowd.stills.as_ref(),
            groves: &groves,
            meadow: Some(self.tufts.meadow()),
            glass: glass.as_ref(),
            ground: Some((&self.ground, &tiles)),
            lamps: &lamp_list,
            flares: &flares,
        };
        renderer.render(target, size, camera, time, &scene);
        self.poses = crowd_poses.emptied();
    }
}

#[cfg(test)]
mod limit_tests {
    use world::{Guid, Property, PropertyKind, TrackFollower};

    use super::*;

    #[test]
    fn freight_gets_the_secondary_limit() {
        let ribbon = Guid([1, 2]);
        let properties: Properties = HashMap::from([(
            ribbon,
            vec![Property {
                from: 0.0,
                to: 100.0,
                kind: PropertyKind::SpeedLimit {
                    primary: 60,
                    secondary: 45,
                },
            }],
        )]);
        let rules = Rules::new();
        let place = TrackFollower {
            ribbon,
            at: 50.0,
            forward: true,
        };
        assert_eq!(limit_at(&properties, &rules, &place, false), Some(60));
        assert_eq!(limit_at(&properties, &rules, &place, true), Some(45));
        // With no secondary value the primary one holds.
        assert_eq!(pick(60, 0, true), 60);
    }
}
