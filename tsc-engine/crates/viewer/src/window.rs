//! The window and its event loop: input, the frame, and the screens around a drive.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use render::{
    AmbientOcclusion, Antialiasing, Camera, Overlay, Renderer, ShadowLevel, most_samples,
};
use winit::event::{ElementState, MouseButton};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::KeyCode;
use winit::window::{Cursor, CursorIcon, CustomCursor, Fullscreen, Window};

use crate::args::Args;
use crate::camera::{Arrow, Held, Rig, View as Seen, base_fov};
use crate::cursor;
use crate::dash;
use crate::fleet;
use crate::hud::{Hud, Mode};
use crate::loader::{Content, Result, open_gpu, start_rig};
use crate::panel::Panel;
use crate::route::{CouplingPick, RouteView};
use crate::route_map::RouteMap;
use crate::task_list::TaskList;
use crate::ui::settings::Settings;
use crate::ui::{From, Request, Screen, Start, Ui};

mod couplings;
mod events;
mod gamepad;
mod hud;
mod lock;
mod map;
mod picture;
mod task_list;
use events::Opening;
pub use events::run;

/// Runs the program afresh, without the command line, which may name the old game folder.
fn restart() -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .env_remove("RAILWORKS_DIR")
        .spawn()
        .map(drop)
}

/// What the window is called before there is something to say about the drive.
fn program_name(args: &Args) -> String {
    let name = args.path.file_stem().unwrap_or_default();
    let name = name.to_string_lossy();
    if name.is_empty() {
        "OpenTrainSim".to_owned()
    } else {
        name.into_owned()
    }
}

/// The game's folder: the one that holds the route named on the command line, if one is.
fn game_folder(args: &Args) -> PathBuf {
    let route = args.path.is_dir().then(|| std::path::absolute(&args.path));
    let route = route.and_then(|path| path.ok());
    // <RailWorks>/Content/Routes/<id>
    let folder = route.as_deref().and_then(|path| path.ancestors().nth(3));
    folder.map_or_else(world::install_dir, Path::to_owned)
}

struct View {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    overlay: Overlay,
    /// Only on a route.
    hud: Option<Hud>,
    /// The route map, once it has been opened.
    map: Option<RouteMap>,
    /// The task list, once it has been opened.
    tasks: Option<TaskList>,
    ui: Ui,
    /// What the command line said, for opening another route.
    args: Args,
    /// The drive to start once the loading screen is on the window.
    pending: Option<Box<Start>>,
    /// Something happened that a still screen has to show.
    dirty: bool,
    content: Content,
    camera: Camera,
    /// The size of the screen at the start, which the field of view goes by.
    screen: (u32, u32),
    /// The cameras of the game, one of which is in use.
    rig: Rig,
    keys: HashSet<KeyCode>,
    looking: bool,
    /// What the mouse holds of the HUD.
    hud_held: Option<hud::Held>,
    gamepads: Option<crate::gamepad::Gamepads>,
    pad: crate::gamepad::Pad,
    /// The next picture is to be kept in a file too.
    takes_picture: bool,
    /// Where the pointer is in the window, pixels from the top left.
    pointer: [f64; 2],
    /// What the pointer is over in the cab.
    tooltip: Option<String>,
    cursors: Cursors,
    /// Seconds until the title shows the speed again.
    title_wait: f64,
    last_frame: Instant,
    /// Seconds, for animated textures.
    time: f64,
    frames: FrameCounter,
    panel: Option<Panel>,
    name: String,
    /// Frames per second, smoothed.
    fps: f64,
    /// Seconds until the panel gets a new reading.
    panel_wait: f64,
    debug: bool,
    /// What the debug view shows of the GPU, and since when.
    gpu_lines: Option<(Instant, Vec<String>)>,
}

impl View {
    fn new(args: &Args, opening: Opening) -> Result<Self> {
        let Opening {
            window,
            instance,
            surface,
            cursors,
        } = opening;
        let name = program_name(args);
        let mut settings = Settings::load();
        if args.hud_given {
            settings.hud = args.hud;
        }
        if args.set_fov.is_some() {
            settings.fov = args.set_fov;
        }
        if let Some(level) = args.antialiasing {
            settings.antialiasing = level;
        }
        if let Some(level) = args.ambient_occlusion {
            settings.ambient_occlusion = level;
        }
        if let Some(level) = args.shadows {
            settings.shadows = level;
        }
        if args.distance_given {
            settings.distance = (args.distance / 1000.0).round().max(1.0) as u32;
        }
        let mut args = args.clone();
        args.distance = if args.distance_given {
            args.distance
        } else {
            f64::from(settings.distance) * 1000.0
        };
        let (adapter, device, queue) = pollster::block_on(open_gpu(&instance, Some(&surface)))?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the GPU cannot draw to this window")?;
        // Colours are written as they are, so an sRGB surface would brighten them.
        if let Some(format) = surface
            .get_capabilities(&adapter)
            .formats
            .into_iter()
            .find(|f| *f == f.remove_srgb_suffix())
        {
            config.format = format;
        }
        config.present_mode = present_mode(settings.vsync);
        surface.configure(&device, &config);
        if settings.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let samples = most_samples(&adapter, &device, config.format);
        let mut renderer = Renderer::new(device, queue, config.format, samples);
        crate::route::load_named_shaders(&mut renderer, &world::install_dir());
        renderer.set_antialiasing(Antialiasing::of_level(settings.antialiasing));
        renderer.set_ambient_occlusion(AmbientOcclusion::of_level(settings.ambient_occlusion));
        renderer.set_shadows(ShadowLevel::of_level(settings.shadows));
        renderer
            .uploader()
            .set_largest_texture(args.textures.unwrap_or(settings.largest_texture()));
        let (mut content, camera) = Content::load(&args, &mut renderer)?;
        // From the screen at the start only, as in the game: a window resized later keeps it.
        let screen = window
            .current_monitor()
            .filter(|_| settings.fullscreen)
            .map_or(size, |monitor| monitor.size());
        let screen = (screen.width, screen.height);
        let base_fov = base_fov(settings.fov, screen);
        let mut rig = start_rig(&args, camera, base_fov);
        let camera = content.camera(&mut rig, 0.0, Held::default());
        let overlay = Overlay::new(&renderer);
        let hud = content
            .route_mut()
            .map(|route| Hud::new(route.game_folder()));
        let game = content
            .route_mut()
            .map_or_else(world::install_dir, |route| route.game_folder().to_owned());
        let mut ui = Ui::new(&game, settings);
        ui.update.start();
        // Without a train chosen on the command line, ask.
        let ask = args.loco.is_none()
            && args.consist.is_none()
            && args.scenario.is_none()
            && matches!(content, Content::Empty | Content::Route(_));
        if !world::is_game_dir(&game) && args.path.as_os_str().is_empty() {
            ui.ask_folder(true);
        } else if ask {
            if content.route_mut().is_some() {
                ui.show_route(&std::path::absolute(&args.path)?);
            }
            ui.open(Screen::Setup);
        }
        ui.driving = content.drive_mut().is_some();
        Ok(Self {
            cursors,
            pointer: [0.0; 2],
            tooltip: None,
            window,
            surface,
            config,
            renderer,
            overlay,
            hud,
            map: None,
            tasks: None,
            ui,
            pending: None,
            dirty: true,
            content,
            camera,
            screen,
            rig,
            keys: HashSet::new(),
            looking: false,
            hud_held: None,
            gamepads: crate::gamepad::Gamepads::open(),
            pad: crate::gamepad::Pad::default(),
            takes_picture: false,
            title_wait: 0.0,
            last_frame: Instant::now(),
            time: args.time,
            frames: FrameCounter::new(),
            panel: Panel::start(args.panel),
            name,
            args,
            fps: 0.0,
            panel_wait: 0.0,
            debug: false,
            gpu_lines: None,
        })
    }

    fn open_ui(&mut self, screen: Screen) {
        self.drop_keys();
        self.looking = false;
        self.release_hud();
        self.release_cab();
        self.tooltip = None;
        self.cursors.show(&self.window, Shape::Arrow);
        self.ui.driving = self.content.drive_mut().is_some();
        self.ui.open(screen);
    }

    /// Does what the interface asked. True if the program should end.
    fn obey(&mut self, request: Request) -> bool {
        match request {
            Request::Quit => return true,
            Request::Resume => {
                self.ui.open(Screen::Closed);
                self.drop_keys();
            }
            Request::Save => {
                self.save();
                return self.obey(Request::Resume);
            }
            Request::Apply => self.apply_settings(),
            Request::Drive(start) => self.pending = Some(start),
            Request::Browse => {
                let picked = rfd::FileDialog::new()
                    .set_title("Train Simulator Classic's RailWorks folder")
                    .set_parent(&*self.window)
                    .pick_folder();
                if let Some(folder) = picked
                    && let Some(request) = self.ui.folder_picked(&folder)
                {
                    return self.obey(request);
                }
            }
            // Too much has been read from the old folder to change it in place.
            Request::Restart => match restart() {
                Ok(()) => return true,
                Err(error) => eprintln!("cannot start again: {error}"),
            },
            // The same command line and environment: only the program is newer.
            Request::Relaunch(program) => match std::process::Command::new(program)
                .args(std::env::args_os().skip(1))
                .spawn()
            {
                Ok(_) => return true,
                Err(error) => eprintln!("cannot start the update: {error}"),
            },
        }
        false
    }

    fn apply_settings(&mut self) {
        let settings = &self.ui.settings;
        let mode = present_mode(settings.vsync);
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            self.surface.configure(self.renderer.device(), &self.config);
        }
        self.window
            .set_fullscreen(settings.fullscreen.then_some(Fullscreen::Borderless(None)));
        self.renderer
            .set_antialiasing(Antialiasing::of_level(settings.antialiasing));
        self.renderer
            .set_ambient_occlusion(AmbientOcclusion::of_level(settings.ambient_occlusion));
        self.renderer
            .set_shadows(ShadowLevel::of_level(settings.shadows));
        self.renderer
            .uploader()
            .set_largest_texture(self.args.textures.unwrap_or(settings.largest_texture()));
        self.args.distance = f64::from(settings.distance) * 1000.0;
        let base_fov = base_fov(settings.fov, self.screen);
        // The paused picture changes at once too.
        self.camera.fov *= base_fov / self.rig.base_fov();
        self.rig.set_base_fov(base_fov);
        let exit_on_spad = self.ui.settings.exit_on_spad;
        let volumes = self.ui.settings.volumes();
        let sound_effects = self.ui.settings.sound_effects;
        let coupling = self.ui.settings.coupling();
        let levels = [self.ui.settings.brightness, self.ui.settings.contrast];
        let passengers = self.ui.settings.passengers;
        let smoke = self.ui.settings.smoke;
        if let Some(route) = self.content.route_mut() {
            route.set_distance(self.args.distance);
            route.set_exit_on_spad(exit_on_spad);
            route.set_coupling(coupling);
            route.set_volumes(volumes);
            route.set_sound_effects(sound_effects);
            route.set_levels(levels);
            route.set_passengers(passengers);
            route.set_smoke(smoke);
        }
        self.dirty = true;
    }

    /// Loads the route if it is not the one shown, and puts the train on it.
    fn start(&mut self, start: &Start) -> Result<()> {
        // What a route has loaded has the textures of its season, so for another season, or for
        // a saved drive, whose season is in the save, it is opened anew.
        let season = match start.from {
            From::Saved => None,
            _ => match start.season {
                Some(season) => Some(season.to_owned()),
                None => Some(world::Scenario::open(&start.scenario)?.properties.season),
            },
        };
        let same = self.content.route_mut().is_some_and(|route| {
            season.is_some_and(|season| route.season() == crate::surroundings::season_of(&season))
        }) && std::path::absolute(&self.args.path)? == start.route;
        if !same {
            let mut args = self.args.clone();
            args.path.clone_from(&start.route);
            args.train = None;
            args.loco = None;
            let mut route = RouteView::open(&args, &mut self.renderer)?;
            let hud = Hud::new(route.game_folder());
            self.map = None;
            // The old route goes only once the new one has opened.
            route.set_distance(args.distance);
            self.content = Content::Route(Box::new(route));
            self.hud.get_or_insert(hud);
            self.args = args;
        }
        let Some(route) = self.content.route_mut() else {
            return Ok(());
        };
        route.set_exit_on_spad(self.ui.settings.exit_on_spad);
        route.set_coupling(self.ui.settings.coupling());
        route.set_volumes(self.ui.settings.volumes());
        route.set_sound_effects(self.ui.settings.sound_effects);
        route.set_levels([self.ui.settings.brightness, self.ui.settings.contrast]);
        route.set_passengers(self.ui.settings.passengers);
        route.set_smoke(self.ui.settings.smoke);
        // They show the drive before.
        self.map = None;
        self.tasks = None;
        if !matches!(start.from, From::Saved) {
            route.start_scenario(&start.scenario, start.season, None)?;
            if let Some(seconds) = start.time {
                route.set_time_of_day(seconds);
            }
        }
        match &start.from {
            From::Spawn { spawn, train } => {
                let train = fleet::open(route.library(), train)?;
                route.spawn(&mut self.renderer, &train, spawn, 0.0)?;
            }
            From::Placed => route.drive_placed(&mut self.renderer, 0.0)?,
            From::Saved => route.resume(&mut self.renderer, &start.scenario)?,
        }
        // In the driver's seat. A train with no cab is seen from outside.
        self.rig = Rig::new(self.camera, self.rig.base_fov());
        self.rig.select(Seen::Front);
        self.rig.select(Seen::Cab);
        self.camera = self.content.camera(&mut self.rig, 0.0, Held::default());
        // Everything round the train is loaded before the loading screen goes.
        self.content.update(&mut self.renderer, &self.camera, true);
        Ok(())
    }

    /// Saves the drive, if there is one that can be.
    fn save(&mut self) {
        if let Some(route) = self.content.route_mut()
            && let Err(error) = route.save(&mut self.rig)
        {
            eprintln!("not saved: {error}");
        }
    }

    /// Whether the mouse works the cab: the view is from the driver's seat of a driven train.
    fn works_cab(&self) -> bool {
        self.rig.view() == Seen::Cab && self.ui.screen == Screen::Closed
    }

    /// The pointer as shares of the window, 0 to 1 from the left and from the bottom, and the
    /// window's width over its height.
    fn pointer_at(&self) -> ([f32; 2], f32) {
        let (width, height) = (f64::from(self.config.width), f64::from(self.config.height));
        let [x, y] = self.pointer;
        (
            [(x / width) as f32, (1.0 - y / height) as f32],
            (width / height) as f32,
        )
    }

    /// Whether a click closed the message shown.
    fn click_message(&mut self, button: MouseButton) -> bool {
        let at = [self.pointer[0] as f32, self.pointer[1] as f32];
        let route = self.content.route_mut();
        button == MouseButton::Left && route.is_some_and(|route| route.click_message(at))
    }

    fn click(&mut self, button: MouseButton, pressed: bool) {
        if button == MouseButton::Left {
            if !pressed {
                self.release_cab();
            } else if (!self.looking && self.press_hud()) || self.click_coupling() {
                return;
            } else if !self.looking && self.works_cab() {
                let (at, aspect) = self.pointer_at();
                let node = self.content.cab_node(&self.camera, at, aspect);
                if let Some(drive) = self.content.drive_mut()
                    && drive.cab_press(node.as_deref(), at)
                {
                    let shape = if drive.cab_grabbed() {
                        Shape::Closed
                    } else {
                        Shape::Arrow
                    };
                    self.tooltip = None;
                    self.cursors.show(&self.window, shape);
                    return;
                }
            }
        }
        // The right button turns the view while it is held.
        if button == MouseButton::Right {
            self.looking = pressed;
            if pressed {
                self.tooltip = None;
                self.cursors.show(&self.window, Shape::Arrow);
            }
        }
    }

    /// The pointer has moved: drags what is held, or says what it is over.
    fn point(&mut self) {
        if self.looking {
            return;
        }
        let cab_held = self
            .content
            .drive_mut()
            .is_some_and(|drive| drive.cab_grabbed());
        // The task list lies over the HUD.
        if !cab_held && (self.hud_held.is_some() || !self.on_tasks()) && self.point_hud() {
            return;
        }
        if !self.works_cab() {
            let shape = match self.coupling_at() {
                Some(CouplingPick::Couple) => Shape::Couple,
                Some(CouplingPick::Uncouple(_)) => Shape::Uncouple,
                None => Shape::Arrow,
            };
            self.cursors.show(&self.window, shape);
            return;
        }
        // A button held does not follow the mouse, so the tooltips go on as if nothing were held.
        let dragging = self
            .content
            .drive_mut()
            .is_some_and(|drive| drive.cab_dragging());
        // What is behind the task list is out of reach, but a lever held stays in hand.
        if !dragging && self.on_tasks() {
            self.tooltip = None;
            self.cursors.show(&self.window, Shape::Arrow);
            return;
        }
        let (at, aspect) = self.pointer_at();
        if dragging {
            if let Some(drive) = self.content.drive_mut() {
                drive.cab_drag(at);
            }
            return;
        }
        let node = self.content.cab_node(&self.camera, at, aspect);
        self.tooltip = node.and_then(|node| {
            let drive = self.content.drive_mut()?;
            drive.cab_hover(&node).map(str::to_owned)
        });
        let shape = if self.tooltip.is_some() {
            Shape::Open
        } else {
            Shape::Arrow
        };
        self.cursors.show(&self.window, shape);
    }

    /// Lets go of whatever the mouse holds in the cab.
    fn release_cab(&mut self) {
        if let Some(drive) = self.content.drive_mut()
            && drive.cab_grabbed()
        {
            drive.cab_release();
            self.cursors.show(&self.window, Shape::Arrow);
        }
    }

    /// A key goes down.
    fn press(&mut self, key: KeyCode) {
        match key {
            KeyCode::Digit9 if !self.held().fast && !self.held().ctrl => {
                return self.toggle_map();
            }
            KeyCode::F1 => return self.toggle_tasks(),
            // The game's key too.
            KeyCode::F2 => return self.save(),
            // The HUD's key only closes the map while that is open.
            KeyCode::F5 if self.map_open() => return self.close_map(),
            KeyCode::F3 | KeyCode::F4 => {
                let wanted = if key == KeyCode::F3 {
                    Mode::Minimal
                } else {
                    Mode::Full
                };
                self.ui.settings.hud = self.ui.settings.hud.toggle(wanted);
                self.ui.settings.save();
            }
            // The game's engine information, shown with the HUD off.
            KeyCode::F5 => self.debug = !self.debug,
            _ => {}
        }
        if let Some(arrow) = arrow(key) {
            self.rig.press(arrow, self.held().ctrl);
            return;
        }
        if let Some(view) = camera_key(key, self.held().fast, self.held().ctrl) {
            self.rig.select(view);
            return;
        }
        // The game's keys for the cabs: the next one to the front (`SwitchToNextFrontCab`) and to the
        // rear (`SwitchToNextRearCab`).
        if self.held().ctrl
            && let KeyCode::Equal | KeyCode::Minus = key
        {
            let by = if key == KeyCode::Equal { -1 } else { 1 };
            let drive = self.content.drive_mut();
            if drive.is_some_and(|drive| drive.change_cab(by)) {
                self.rig.select(Seen::Cab);
            }
            return;
        }
        // The game's keys for asking to pass a signal at danger: ahead, or with Control behind
        // (`PassAtDangerAhead`, `PassAtDangerBehind`).
        if key == KeyCode::Tab {
            let behind = self.held().ctrl;
            if let Some(route) = self.content.route_mut() {
                route.request_pass(behind);
            }
            return;
        }
        // The game's door key.
        if key == KeyCode::KeyT
            && !self.held().ctrl
            && !self.held().fast
            && let Some(route) = self.content.route_mut()
        {
            route.toggle_doors();
        }
        // The game's key to couple by hand (`ManualCouple`).
        if key == KeyCode::KeyC && self.held().ctrl && self.held().fast {
            if let Some(route) = self.content.route_mut()
                && let Some(said) = route.couple()
            {
                println!("{said}");
            }
            return;
        }
        // The game's keys for the points ahead and behind.
        if key == KeyCode::KeyG && !self.held().ctrl {
            let behind = self.held().fast;
            if let Some(route) = self.content.route_mut()
                && let Some(said) = route.throw_points(behind)
            {
                println!("{said}");
            }
            return;
        }
        let modifiers = self.modifiers();
        if let Some(drive) = self.content.drive_mut() {
            drive.key(key, modifiers);
        }
    }

    /// The keys held that move the camera.
    /// The modifier keys held now, as the input mappers know them.
    fn modifiers(&self) -> world::Modifiers {
        let held = self.held();
        world::Modifiers {
            shift: held.fast,
            control: held.ctrl,
        }
    }

    fn held(&self) -> Held {
        let held = |key| self.keys.contains(&key);
        Held {
            up: held(KeyCode::ArrowUp),
            down: held(KeyCode::ArrowDown),
            left: held(KeyCode::ArrowLeft),
            right: held(KeyCode::ArrowRight),
            fast: held(KeyCode::ShiftLeft) || held(KeyCode::ShiftRight),
            ctrl: held(KeyCode::ControlLeft) || held(KeyCode::ControlRight),
        }
    }

    /// Forgets the keys held, whose releases may not be seen.
    fn drop_keys(&mut self) {
        self.keys.clear();
        self.rig.release(Arrow::Up);
        self.rig.release(Arrow::Down);
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(self.renderer.device(), &self.config);
        }
    }

    fn frame(&mut self) -> Result<()> {
        let now = Instant::now();
        // Capped so that a pause does not throw the camera far away.
        let seconds = (now - self.last_frame).as_secs_f64().min(0.1);
        self.last_frame = now;
        self.run_gamepad(seconds);
        // The interface pauses the drive.
        if self.ui.screen == Screen::Closed {
            self.run_hud(seconds);
            self.run(seconds);
            self.run_map(seconds);
        } else if let Some(drive) = self.content.drive_mut() {
            drive.hold_sound();
        }
        self.run_tasks(seconds);
        let shows_the_drive = self.ui.shows_the_drive();
        if shows_the_drive {
            self.content.update(&mut self.renderer, &self.camera, false);
        }
        self.tell_panel(seconds);

        use wgpu::CurrentSurfaceTexture as Current;
        let target = match self.surface.get_current_texture() {
            Current::Success(target) | Current::Suboptimal(target) => target,
            Current::Outdated => {
                self.surface.configure(self.renderer.device(), &self.config);
                return Ok(());
            }
            Current::Timeout | Current::Occluded => return Ok(()),
            other => return Err(format!("cannot draw to the window: {other:?}").into()),
        };
        let view = target.texture.create_view(&Default::default());
        let size = (self.config.width, self.config.height);
        // The map covers all of it.
        if shows_the_drive && !self.map_open() {
            self.content
                .draw(&mut self.renderer, &view, size, &self.camera, self.time);
        }
        self.overlay.clear();
        let map_open = self.map_open();
        if let Some(route) = self.content.route_mut() {
            route.show_hud(self.ui.settings.hud);
        }
        if shows_the_drive && map_open {
            self.draw_map();
        } else if shows_the_drive
            && self.ui.settings.hud != Mode::Off
            && let Some(mut situation) = self.content.situation()
        {
            let look = self.rig.look_of();
            // Paused, the HUD would only show through the menu.
            if self.ui.screen == Screen::Closed {
                match &mut self.hud {
                    Some(hud) if self.ui.settings.classic_hud => hud.draw(
                        &mut self.overlay,
                        &self.renderer,
                        size,
                        self.ui.settings.hud,
                        look,
                        &mut situation,
                    ),
                    _ => dash::draw(
                        &mut self.overlay,
                        size,
                        Ui::hud_scale(size.1),
                        self.ui.settings.hud,
                        &situation,
                    ),
                }
            }
        }
        let hud_shown = self.ui.settings.hud != Mode::Off && !map_open;
        self.draw_tasks();
        let beside = self.beside_tasks();
        if self.ui.screen == Screen::Closed
            && let Some(route) = self.content.route_mut()
        {
            route.draw_scenario(&mut self.overlay, &self.renderer, size, hud_shown, beside);
        }
        if self.debug
            && !map_open
            && self.ui.screen == Screen::Closed
            && self.ui.settings.hud == Mode::Off
            && let Some(mut lines) = self.content.debug_lines()
        {
            // Going through all that is on the GPU takes a while, so not every frame.
            let stale = |(since, _): &(Instant, Vec<String>)| since.elapsed().as_secs() >= 1;
            if self.gpu_lines.as_ref().is_none_or(stale) {
                self.gpu_lines = Some((Instant::now(), crate::gpu_report::lines(&self.renderer)));
            }
            let gpu = self.gpu_lines.iter().flat_map(|(_, lines)| lines);
            lines.extend(gpu.cloned());
            let width = 430.0;
            let height = 24.0 + lines.len() as f32 * 18.0;
            self.overlay
                .rect(12.0, 12.0, width, height, [0.02, 0.03, 0.04, 0.88]);
            for (index, line) in lines.iter().enumerate() {
                self.overlay.text(
                    22.0,
                    18.0 + index as f32 * 18.0,
                    14.0,
                    [0.8, 0.95, 0.8, 1.0],
                    line,
                );
            }
        }
        if let Some(text) = &self.tooltip {
            draw_tooltip(&mut self.overlay, size, self.pointer, text);
        }
        self.ui.draw(&mut self.overlay, &self.renderer, size);
        if self.ui.settings.show_fps && self.ui.shows_the_drive() {
            let text = format!("{:.0} fps", self.fps);
            let width = self.overlay.text_width(14.0, &text);
            let left = size.0 as f32 - width - 20.0;
            self.overlay
                .round_rect(left, 10.0, width + 12.0, 22.0, 4.0, [0.0, 0.0, 0.0, 0.6]);
            self.overlay.text(left + 6.0, 13.0, 14.0, [1.0; 4], &text);
        }
        self.overlay.draw(&self.renderer, &view, size);
        if std::mem::take(&mut self.takes_picture) {
            self.keep_picture(size);
        }
        self.window.pre_present_notify();
        self.renderer.queue().present(target);
        self.dirty = false;
        if self.ui.shows_the_drive() {
            self.frames.count(&self.renderer);
        } else {
            self.frames.last = Instant::now();
        }
        // The loading screen is on the window now; loading may take a while.
        if let Some(start) = self.pending.take() {
            match self.start(&start) {
                Ok(()) => {
                    self.ui.driving = true;
                    self.ui.open(Screen::Closed);
                }
                Err(error) => {
                    eprintln!("{error}");
                    self.ui.fail(error.to_string());
                }
            }
            self.keys.clear();
            self.last_frame = Instant::now();
            self.dirty = true;
        }
        Ok(())
    }

    /// Moves everything on by `seconds`.
    fn run(&mut self, seconds: f64) {
        self.time += seconds;
        self.content.advance(seconds);
        let held = self.held();
        self.camera = self.content.camera(&mut self.rig, seconds, held);
        let in_cab = self.rig.view() == Seen::Cab;
        // Leaving the cab lets go of everything in it.
        if !in_cab {
            self.release_cab();
            if self.tooltip.take().is_some() {
                self.cursors.show(&self.window, Shape::Arrow);
            }
        }
        if let Some(drive) = self.content.drive_mut() {
            let inside = self.rig.inside(drive.seen_cab().vehicle);
            drive.listen(&self.camera, inside);
        }
        self.title_wait -= seconds;
        if self.title_wait <= 0.0 {
            self.title_wait = 0.25;
            if let Some(status) = self.content.status() {
                self.window.set_title(&status);
            }
        }
    }

    /// Gives the browser page a fresh reading, a few times a second.
    fn tell_panel(&mut self, seconds: f64) {
        self.fps += (1.0 / seconds.max(1e-4) - self.fps) * 0.1;
        self.panel_wait -= seconds;
        if self.panel_wait > 0.0 {
            return;
        }
        self.panel_wait = 0.05;
        let Some(panel) = &self.panel else { return };
        let position = self.camera.position;
        let drive = match self.content.drive_mut().map(|drive| drive.gauges()) {
            Some(g) => format!(
                r#"{{"speed":{},"throttle":{},"reverser":{},"effort":{},"acceleration":{}}}"#,
                g.speed, g.throttle, g.reverser, g.effort, g.acceleration
            ),
            None => "null".to_owned(),
        };
        panel.publish(format!(
            r#"{{"name":{:?},"fps":{:.1},"view":{:?},"camera":[{},{},{}],"drive":{drive}}}"#,
            self.name,
            self.fps,
            self.rig.view().name(),
            position.x,
            position.y,
            position.z
        ));
    }
}

/// The camera's arrow for a key.
pub fn arrow(key: KeyCode) -> Option<Arrow> {
    Some(match key {
        KeyCode::ArrowUp => Arrow::Up,
        KeyCode::ArrowDown => Arrow::Down,
        KeyCode::ArrowLeft => Arrow::Left,
        KeyCode::ArrowRight => Arrow::Right,
        _ => return None,
    })
}

/// The camera a number key selects, as the game's drive mapper has them.
fn camera_key(key: KeyCode, shift: bool, ctrl: bool) -> Option<Seen> {
    // A number with Shift or Control is the train's (PZB, LZB and Sifa in many key maps); Shift+2
    // alone is a camera.
    if ctrl || (shift && key != KeyCode::Digit2) {
        return None;
    }
    Some(match key {
        KeyCode::Digit1 => Seen::Cab,
        KeyCode::Digit2 if shift => Seen::HeadOut,
        KeyCode::Digit2 => Seen::Front,
        KeyCode::Digit3 => Seen::Rear,
        KeyCode::Digit4 => Seen::Trackside,
        KeyCode::Digit5 => Seen::Passenger,
        KeyCode::Digit6 => Seen::Coupling,
        KeyCode::Digit7 => Seen::Yard,
        KeyCode::Digit8 => Seen::Free,
        _ => return None,
    })
}

/// The pointers of the cab: the arrow, the open hand and the closed hand.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    Arrow,
    Open,
    Closed,
    /// The route map's: points that can be switched, and a place to go to.
    Lever,
    Cross,
    Couple,
    Uncouple,
}

struct Cursors {
    lever: Cursor,
    cross: Cursor,
    open: Cursor,
    closed: Cursor,
    couple: Cursor,
    uncouple: Cursor,
    shown: Shape,
}

impl Cursors {
    /// The game's hands, or the system's where they cannot be read.
    fn load(game: &Path, event_loop: &ActiveEventLoop) -> Self {
        let hand = |file, fallback: CursorIcon| {
            cursor::read(&game.join("data/cursors").join(file))
                .and_then(|picture| {
                    let [x, y] = picture.hotspot;
                    CustomCursor::from_rgba(picture.rgba, picture.width, picture.height, x, y).ok()
                })
                .map_or(Cursor::Icon(fallback), |source| {
                    Cursor::Custom(event_loop.create_custom_cursor(source))
                })
        };
        Self {
            lever: hand("cursor_junctionlever.ani", CursorIcon::Pointer),
            cross: hand("cursor_ctrlr_crosshair.ani", CursorIcon::Crosshair),
            open: hand("cursor_handopen.ani", CursorIcon::Grab),
            closed: hand("cursor_handclose.ani", CursorIcon::Grabbing),
            couple: hand("cursor_couple.ani", CursorIcon::Pointer),
            uncouple: hand("cursor_uncouple.ani", CursorIcon::Pointer),
            shown: Shape::Arrow,
        }
    }

    fn show(&mut self, window: &Window, shape: Shape) {
        if self.shown == shape {
            return;
        }
        self.shown = shape;
        window.set_cursor(match shape {
            Shape::Arrow => Cursor::default(),
            Shape::Open => self.open.clone(),
            Shape::Closed => self.closed.clone(),
            Shape::Lever => self.lever.clone(),
            Shape::Cross => self.cross.clone(),
            Shape::Couple => self.couple.clone(),
            Shape::Uncouple => self.uncouple.clone(),
        });
    }
}

/// The name of what the pointer is over, below and right of it, kept inside the window.
fn draw_tooltip(overlay: &mut Overlay, size: (u32, u32), [x, y]: [f64; 2], text: &str) {
    const HEIGHT: f32 = 16.0;
    let width = overlay.text_width(HEIGHT, text) + 12.0;
    let left = (x as f32 + 24.0).min(size.0 as f32 - width).max(0.0);
    let top = (y as f32 + 24.0).min(size.1 as f32 - HEIGHT - 8.0).max(0.0);
    overlay.rect(left, top, width, HEIGHT + 8.0, [0.02, 0.03, 0.04, 0.88]);
    overlay.text(left + 6.0, top + 4.0, HEIGHT, [0.95, 0.95, 0.95, 1.0], text);
}

/// Prints the frame rate every few seconds, the longest frame and the GPU memory used.
struct FrameCounter {
    since: Instant,
    last: Instant,
    longest: Duration,
    frames: u32,
}

impl FrameCounter {
    const SECONDS: f64 = 5.0;

    fn new() -> Self {
        let now = Instant::now();
        Self {
            since: now,
            last: now,
            longest: Duration::ZERO,
            frames: 0,
        }
    }

    fn count(&mut self, renderer: &Renderer) {
        self.frames += 1;
        self.longest = self.longest.max(self.last.elapsed());
        self.last = Instant::now();
        let seconds = self.since.elapsed().as_secs_f64();
        if seconds >= Self::SECONDS {
            let memory = renderer.memory().map_or(0, |memory| memory.used >> 20);
            println!(
                "{:.0} frames per second, longest {} ms, {memory} MB on the GPU",
                f64::from(self.frames) / seconds,
                self.longest.as_millis(),
            );
            *self = Self::new();
        }
    }
}

fn present_mode(vsync: bool) -> wgpu::PresentMode {
    if vsync {
        wgpu::PresentMode::AutoVsync
    } else {
        wgpu::PresentMode::AutoNoVsync
    }
}

#[cfg(test)]
mod camera_key_tests {
    use super::*;

    #[test]
    fn a_number_with_shift_or_control_is_not_a_camera() {
        for key in [KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8] {
            assert!(camera_key(key, false, false).is_some());
            assert!(camera_key(key, true, false).is_none());
            assert!(camera_key(key, false, true).is_none());
        }
        assert!(matches!(
            camera_key(KeyCode::Digit2, true, false),
            Some(Seen::HeadOut)
        ));
    }
}
