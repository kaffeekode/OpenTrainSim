//! Opens the GPU and loads what the command line names: a model, a route or a drive.

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use assets::Model;
use glam::{DVec3, Mat3};
use render::{
    Batch, Camera, GpuModel, GpuTexture, NodePose, Placement, REQUIRED_FEATURES, Renderer, Scene,
    Uploader,
};

use crate::animate::{Update, apply};
use crate::args::{Args, FOV, default_camera};
use crate::camera::{Held, Rig, View};
use crate::route::{RouteView, load_reflection};
use crate::ui::ScenarioItem;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Bytes taken from the GPU at a time.
const BLOCK: u64 = 16 << 20;

/// Opens the GPU, using one that can draw to `surface` if given.
pub async fn open_gpu(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            ..Default::default()
        })
        .await?;
    let info = adapter.get_info();
    println!("GPU: {} ({:?})", info.name, info.backend);
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            // The second is for 8 samples for each pixel, where the GPU has them.
            required_features: REQUIRED_FEATURES
                | (adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES),
            required_limits: adapter.limits(),
            // Larger blocks than this mostly stay half empty once tiles come and go.
            memory_hints: wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: BLOCK..BLOCK,
            },
            ..Default::default()
        })
        .await?;
    Ok((adapter, device, queue))
}

/// What is shown.
pub enum Content {
    /// Nothing yet: the player is choosing.
    Empty,
    /// A model, and where its nodes are.
    Model(Box<(GpuModel, NodePose)>),
    Route(Box<RouteView>),
}

impl Content {
    /// Loads what is named on the command line, and the camera to start with.
    pub fn load(args: &Args, renderer: &mut Renderer) -> Result<(Self, Camera)> {
        if args.path.as_os_str().is_empty() {
            let camera = default_camera([0.0; 3], [1.0; 3]);
            return Ok((Self::Empty, camera));
        }
        if !args.path.is_dir() {
            load_reflection(renderer, &world::install_dir());
            let (model, pose, camera) = load_model(args, renderer)?;
            return Ok((Self::Model(Box::new((model, pose))), camera));
        }
        let mut route = RouteView::open(args, renderer)?;
        route.set_passengers(args.passengers);
        route.set_smoke(args.smoke);
        if args.consist.is_some() || args.scenario.is_some() {
            start_from_args(&mut route, args, renderer)?;
        }
        if let Some(drive) = route.drive_mut() {
            for (name, value) in &args.set {
                drive.set_control(name, *value);
            }
        }
        let camera = match args.camera {
            Some(mut camera) => {
                camera.position.y += route.height(camera.position).unwrap_or(0.0);
                camera
            }
            None => {
                let (position, yaw) = route.start()?;
                Camera {
                    position,
                    yaw,
                    pitch: -0.5,
                    roll: 0.0,
                    fov: FOV,
                }
            }
        };
        Ok((Self::Route(Box::new(route)), camera))
    }

    /// The route, if that is what is shown.
    pub fn route_mut(&mut self) -> Option<&mut RouteView> {
        match self {
            Self::Route(route) => Some(route),
            Self::Model(_) | Self::Empty => None,
        }
    }

    /// Moves the train.
    pub fn advance(&mut self, seconds: f64) {
        if let Self::Route(route) = self {
            route.advance(seconds);
        }
    }

    /// The driver's controls, if a train is driven.
    pub fn drive_mut(&mut self) -> Option<&mut crate::drive::Drive> {
        match self {
            Self::Route(route) => route.drive_mut(),
            Self::Model(_) | Self::Empty => None,
        }
    }

    pub fn status(&self) -> Option<String> {
        match self {
            Self::Route(route) => route.status(),
            Self::Model(_) | Self::Empty => None,
        }
    }

    /// What the HUD shows, if a train is driven.
    pub fn situation(&self) -> Option<crate::hud::Situation> {
        match self {
            Self::Route(route) => route.situation(),
            Self::Model(_) | Self::Empty => None,
        }
    }

    pub fn debug_lines(&self) -> Option<Vec<String>> {
        match self {
            Self::Route(route) => route.debug_lines(),
            Self::Model(_) | Self::Empty => None,
        }
    }

    /// Where the camera in use is after `seconds`.
    pub fn camera(&mut self, rig: &mut Rig, seconds: f64, held: Held) -> Camera {
        match self {
            Self::Route(route) => route.camera(rig, seconds as f32, held),
            Self::Model(_) | Self::Empty => rig.update(seconds as f32, held, None),
        }
    }

    /// The node of the cab model that the mouse points at.
    pub fn cab_node(&self, camera: &Camera, at: [f32; 2], aspect: f32) -> Option<String> {
        match self {
            Self::Route(route) => route.cab_node(camera, at, aspect).map(str::to_owned),
            Self::Model(_) | Self::Empty => None,
        }
    }

    /// Loads what the camera needs. With `wait`, only returns when all of it is there.
    pub fn update(&mut self, renderer: &mut Renderer, camera: &Camera, wait: bool) {
        if let Self::Route(route) = self {
            route.update(renderer, camera, wait);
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
        match self {
            Self::Empty => {}
            Self::Model(shown) => {
                let (model, pose) = &**shown;
                let poses = [Some(pose)];
                let placements = [Placement {
                    position: DVec3::ZERO,
                    axes: Mat3::IDENTITY,
                    palettes: [0; 2],
                }];
                let batches = [Batch {
                    model,
                    placements: &placements,
                    poses: &poses,
                    casts: true,
                }];
                let scene = Scene {
                    batches: &batches,
                    ground: None,
                    ..Default::default()
                };
                renderer.render(target, size, camera, time, &scene);
            }
            Self::Route(route) => route.draw(renderer, target, size, camera, time),
        }
    }
}

fn load_model(args: &Args, renderer: &mut Renderer) -> Result<(GpuModel, NodePose, Camera)> {
    let (gpu_model, model) = open_model(&args.path, &args.hidden, renderer)?;
    let mut pose = gpu_model.nodes().rest_pose();
    for (file, seconds) in &args.poses {
        let animation = assets::read_animation(&assets::read_file(file)?)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let poses = animation.sample(*seconds).map(|pose| animation::NodePose {
            node: pose.node.to_owned(),
            translation: pose.translation,
            rotation: pose.rotation,
            mirrored: pose.mirrored,
        });
        let update = Update {
            poses: poses.collect(),
            ..Update::default()
        };
        for change in &update.poses {
            if !gpu_model.nodes().has_node(&change.node) {
                eprintln!("there is no node called {}", change.node);
            }
        }
        apply(gpu_model.nodes(), &mut pose, &update);
    }
    let camera = args
        .camera
        .unwrap_or_else(|| default_camera(model.min, model.max));
    Ok((gpu_model, pose, camera))
}

/// Reads a model file of any pack.
pub fn read_model(path: &Path) -> Result<Model> {
    let bytes = assets::read_file(path).map_err(|error| format!("{}: {error}", path.display()))?;
    // Add-on packs scramble their models; the key is in the pack, found from the file's path.
    let key = pack_key(path);
    let model = assets::read_model_with_key(&bytes, key.as_deref())
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(model)
}

/// Puts the model read from `path` on the GPU, with its textures.
pub fn upload(uploader: &Uploader, path: &Path, model: &Model) -> GpuModel {
    GpuModel::new(uploader, model, |name| texture_beside(uploader, path, name))
}

/// The texture with this name in the model at `path`.
pub fn texture_beside(uploader: &Uploader, path: &Path, name: &str) -> Option<GpuTexture> {
    let folder = path.parent().unwrap_or(Path::new(""));
    load_texture(uploader, folder, name)
        .inspect_err(|error| eprintln!("texture {name}: {error}"))
        .ok()
}

/// The same, saying nothing if it cannot be read.
pub fn try_texture_beside(uploader: &Uploader, path: &Path, name: &str) -> Option<GpuTexture> {
    load_texture(uploader, path.parent().unwrap_or(Path::new("")), name).ok()
}

/// Reads a model and puts it on the GPU, leaving out the `hidden` nodes.
pub fn open_model(
    path: &Path,
    hidden: &[String],
    renderer: &mut Renderer,
) -> Result<(GpuModel, Model)> {
    let (mut gpu_model, model) = open_with(renderer.uploader(), path)?;
    renderer.prepare(&gpu_model);
    for name in hidden {
        if !gpu_model.set_visible(name, false) {
            eprintln!("there is no node called {name}");
        }
    }
    Ok((gpu_model, model))
}

/// Reads a model and puts it on the GPU, from any thread.
pub fn open_with(uploader: &Uploader, path: &Path) -> Result<(GpuModel, Model)> {
    let model = read_model(path)?;
    let gpu_model = upload(uploader, path, &model);
    let triangles: u32 = model.draws.iter().map(|draw| draw.index_count / 3).sum();
    println!(
        "{} draws, {triangles} triangles, {} materials",
        model.draws.len(),
        model.materials.len()
    );
    Ok((gpu_model, model))
}

/// The cameras at the start, with the free camera at `camera`. A driven train is seen from its
/// cab, or from outside if it has none.
pub fn start_rig(args: &Args, camera: Camera, base_fov: f32) -> Rig {
    let mut rig = Rig::new(camera, base_fov);
    let driven = args.loco.is_some() || args.consist.is_some() || args.scenario.is_some();
    let wanted = args
        .view
        .or_else(|| (driven && args.camera.is_none()).then_some(View::Cab));
    if let Some(view) = wanted {
        // The outside camera stands in for one the train does not have.
        rig.select(View::Front);
        rig.select(view);
    }
    rig
}

/// The key of the pack a model file is in, if its path is `.../Assets/<Provider>/<Product>/...`.
fn pack_key(path: &Path) -> Option<Arc<[u8]>> {
    let path = std::path::absolute(path).ok()?;
    let assets = path.ancestors().find(|folder| {
        folder
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Assets"))
    })?;
    let mut parts = path.strip_prefix(assets).ok()?.components();
    let provider = parts.next()?.as_os_str().to_str()?;
    let product = parts.next()?.as_os_str().to_str()?;
    // Finding a key goes through one of the game's programs, and a pack has many models. That there
    // is none is quickly found, and may change while this runs.
    static KEYS: LazyLock<Mutex<HashMap<PathBuf, Arc<[u8]>>>> = LazyLock::new(Mutex::default);
    let keys = || KEYS.lock().unwrap_or_else(PoisonError::into_inner);
    let pack = assets.join(provider).join(product);
    if let Some(key) = keys().get(&pack) {
        return Some(key.clone());
    }
    let key = assets::Library::new(assets).pack_key(provider, product)?;
    keys().insert(pack, key.clone());
    Some(key)
}

/// One [`assets::Library`] for each `Assets` folder, so that it lists each folder and opens each
/// archive once.
fn library_of(assets: &Path) -> Arc<assets::Library> {
    static LIBRARIES: LazyLock<Mutex<HashMap<PathBuf, Arc<assets::Library>>>> =
        LazyLock::new(Mutex::default);
    let mut libraries = LIBRARIES.lock().unwrap_or_else(PoisonError::into_inner);
    let library = libraries.entry(assets.to_owned());
    library
        .or_insert_with(|| Arc::new(assets::Library::new(assets)))
        .clone()
}

fn load_texture(uploader: &Uploader, folder: &Path, name: &str) -> Result<GpuTexture> {
    // A bare file name has the empty path as its folder, which has no parent to follow `..` to.
    let folder = std::path::absolute(folder.join("."))?;
    let library = folder
        .ancestors()
        .find(|folder| {
            folder
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Assets"))
        })
        .map(library_of);
    let find = |name: &str| {
        assets::resolve_texture(&folder, name).or_else(|| {
            // Beside the model in a folder that differs only in case, else from `Assets`.
            let library = library.as_ref()?;
            let inside = folder.strip_prefix(library.root()).ok()?.to_str()?;
            library
                .find_texture(inside, name)
                .or_else(|| library.find_texture("", name))
        })
    };
    let path = assets::find_in_season(name, uploader.season(), find).ok_or("not found")?;
    uploader.file_texture(&path, || {
        let texture = assets::read_texture(&assets::read_file(&path)?)?;
        Ok(uploader.texture(&texture).ok_or("does not fit the GPU")?)
    })
}

/// Starts what `--scenario`, `--consist` and `--spawn` ask for: the `--consist` train on a
/// spawn point, or without one the train the scenario has placed. With `--resume`, goes on with the
/// drive saved of the scenario.
fn start_from_args(route: &mut RouteView, args: &Args, renderer: &mut Renderer) -> Result<()> {
    let scenarios = crate::ui::read_scenarios(&args.path);
    let fits = |scenario: &&ScenarioItem| match &args.consist {
        _ if args.resume => {
            crate::saved::file(&args.path, &scenario.folder).is_some_and(|file| file.is_file())
        }
        Some(_) => !scenario.spawns.is_empty(),
        None => scenario.player.is_some(),
    };
    let scenario = match &args.scenario {
        Some(wanted) => scenarios.iter().filter(fits).find(|scenario| {
            scenario
                .folder
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(wanted.as_str()))
        }),
        None => scenarios.iter().find(fits),
    }
    .ok_or("the route has no scenario like that to start this way")?;
    if args.resume {
        println!("resuming {}", scenario.name);
        return route.resume(renderer, &scenario.folder);
    }
    let spawn = args
        .consist
        .as_deref()
        .map(|consist| {
            let spawn = scenario.spawns.get(args.spawn).ok_or_else(|| {
                format!(
                    "{} has {} starts, so --spawn {} is too many",
                    scenario.name,
                    scenario.spawns.len(),
                    args.spawn
                )
            })?;
            println!("starting at {} in {}", spawn.name, scenario.name);
            Ok::<_, String>((spawn, crate::fleet::open(route.library(), consist)))
        })
        .transpose()?;
    route.start_scenario(&scenario.folder, args.season, args.weather)?;
    if let Some(seconds) = args.clock {
        route.set_time_of_day(seconds);
    }
    match spawn {
        Some((spawn, train)) => {
            let mut train = train?;
            if args.number.is_some() {
                train.vehicles[train.driver].number.clone_from(&args.number);
            }
            route.spawn(renderer, &train, spawn, args.throttle)
        }
        None => {
            println!("starting the train of {}", scenario.name);
            route.drive_placed(renderer, args.throttle)
        }
    }
}
