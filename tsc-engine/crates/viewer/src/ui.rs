//! The interface over the simulator: choosing a drive, pausing, settings and the list of
//! controls. It draws with the engine's own overlay, so it costs a few draw calls a frame.

mod catalog;
mod draw;
mod folder;
mod pictures;
pub mod settings;
mod setup;

use std::path::{Path, PathBuf};

use assets::Library;
use particles::Quality;
use render::{AmbientOcclusion, Antialiasing, Overlay, Renderer, ShadowLevel};
use winit::keyboard::KeyCode;

use catalog::Catalog;
pub use catalog::{ScenarioItem, read_scenarios};
use draw::*;
use folder::Folder;
pub use pictures::Pictures;
use settings::Settings;
use setup::Setup;
pub use setup::{From, Start, clock};

use crate::hud::Mode;
use crate::route::PassengerOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Nothing over the drive.
    Closed,
    Setup,
    Pause,
    /// Over the screen it was opened from.
    Settings,
    Controls,
    Loading,
    /// Asking where the game is.
    Folder,
}

/// What the program has to do for the interface.
#[derive(Debug)]
pub enum Request {
    Drive(Box<Start>),
    Resume,
    /// Save the drive.
    Save,
    Quit,
    /// The settings changed.
    Apply,
    /// Show the system's folder chooser.
    Browse,
    /// Start again, on the game folder just chosen.
    Restart,
    /// Start the updated program at this path.
    Relaunch(PathBuf),
}

pub struct Ui {
    pub screen: Screen,
    /// Where Settings and Controls go back to.
    back: Screen,
    pub settings: Settings,
    /// Whether there is a drive to go back to.
    pub driving: bool,
    setup: Setup,
    catalog: Catalog,
    pictures: Pictures,
    library: Library,
    hits: Vec<(Area, Hit)>,
    pointer: [f32; 2],
    /// The row of the pause menu the keys are on.
    cursor: usize,
    /// Wheel movement not yet a whole line.
    wheel: f32,
    /// The route being loaded.
    loading: String,
    folder: Folder,
    /// Off until the window starts it, so a screenshot asks nothing of the network.
    pub update: update::Updater,
}

const PAUSE: [(&str, Hit); 6] = [
    ("Resume", Hit::Resume),
    ("Save  (F2)", Hit::Save),
    ("Change route or train", Hit::Setup),
    ("Settings", Hit::Settings),
    ("Controls", Hit::Controls),
    ("Quit", Hit::Quit),
];

impl Ui {
    /// Starts reading what is installed in `game`.
    pub fn new(game: &Path, settings: Settings) -> Self {
        Self {
            screen: Screen::Closed,
            back: Screen::Setup,
            settings,
            driving: false,
            setup: Setup::new(),
            catalog: Catalog::open(game),
            pictures: Pictures::default(),
            library: Library::new(game.join("Assets")),
            hits: Vec::new(),
            pointer: [-1.0; 2],
            cursor: 0,
            wheel: 0.0,
            loading: String::new(),
            folder: Folder::default(),
            update: update::Updater::default(),
        }
    }

    /// Asks for the game's folder. `first` when there is none to go back to.
    pub fn ask_folder(&mut self, first: bool) {
        self.folder = Folder {
            text: if first {
                String::new()
            } else {
                world::install_dir().display().to_string()
            },
            message: String::new(),
            first,
        };
        self.open(Screen::Folder);
    }

    /// Takes what the system's folder chooser returned.
    pub fn folder_picked(&mut self, folder: &Path) -> Option<Request> {
        self.folder.text = folder.display().to_string();
        self.use_folder()
    }

    fn use_folder(&mut self) -> Option<Request> {
        let game = self.folder.accept()?;
        self.settings.game = game.display().to_string();
        self.settings.save();
        Some(Request::Restart)
    }

    fn leave_folder(&mut self) -> Option<Request> {
        if self.folder.first {
            return Some(Request::Quit);
        }
        self.open(Screen::Settings);
        None
    }

    pub fn open(&mut self, screen: Screen) {
        if matches!(screen, Screen::Settings | Screen::Controls)
            && !matches!(
                self.screen,
                Screen::Settings | Screen::Controls | Screen::Folder
            )
        {
            self.back = self.screen;
        }
        self.screen = screen;
        self.cursor = 0;
        self.hits.clear();
    }

    /// Whether the drive behind the interface can be seen.
    pub fn shows_the_drive(&self) -> bool {
        match self.screen {
            Screen::Closed | Screen::Pause => true,
            Screen::Settings | Screen::Controls => self.back == Screen::Pause,
            Screen::Setup | Screen::Loading | Screen::Folder => false,
        }
    }

    /// Picks the route in `folder`.
    pub fn show_route(&mut self, folder: &Path) {
        self.setup.show_route(folder, &mut self.settings);
    }

    /// Takes what the other threads have read. True if there is something new to draw.
    pub fn poll(&mut self) -> bool {
        let updated = self.update.poll();
        let new = self.catalog.poll();
        if new {
            self.setup
                .choose_defaults(&mut self.catalog, &self.settings);
        }
        new || updated
    }

    /// Waits until everything on the setup screen has been read.
    pub fn wait(&mut self) {
        while self.catalog.busy() {
            self.catalog.wait();
            self.setup
                .choose_defaults(&mut self.catalog, &self.settings);
        }
    }

    /// Why the last start failed.
    pub fn fail(&mut self, message: String) {
        self.screen = Screen::Setup;
        self.setup.message = message;
    }

    pub fn pointer(&mut self, at: [f64; 2]) {
        self.pointer = at.map(|v| v as f32);
    }

    fn under_pointer(&self) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(area, _)| within(*area, self.pointer))
            .map(|&(_, hit)| hit)
    }

    pub fn click(&mut self) -> Option<Request> {
        let hit = self.under_pointer()?;
        self.act(hit)
    }

    /// The wheel, in notches; positive is away from the player.
    pub fn wheel(&mut self, notches: f32) {
        self.wheel -= notches * 3.0;
        let lines = self.wheel.trunc();
        self.wheel -= lines;
        let column = self.hits.iter().find_map(|&(area, hit)| match hit {
            Hit::List(column) if within(area, self.pointer) => Some(column),
            _ => None,
        });
        if let Some(column) = column {
            self.setup.scroll(column, lines as i32);
        }
    }

    fn act(&mut self, hit: Hit) -> Option<Request> {
        match hit {
            Hit::Row(column, id) => {
                self.setup.pick(column, id);
                if column == setup::ROUTES {
                    self.setup
                        .choose_defaults(&mut self.catalog, &self.settings);
                }
            }
            Hit::Search(column) => self.setup.focus(column),
            Hit::List(_) => {}
            Hit::Drive => return self.drive(self.setup.start(&self.catalog)),
            Hit::Saved => return self.drive(self.setup.saved(&self.catalog)),
            Hit::Tab(tab) => {
                self.setup.set_tab(tab, &mut self.catalog);
                self.setup
                    .choose_defaults(&mut self.catalog, &self.settings);
            }
            Hit::TrainFilter(filter, step) => self.setup.change_filter(filter, step),
            Hit::TrainSort => self.setup.flip_trains(),
            Hit::Group(id) => self.setup.toggle_group(id, &self.catalog),
            Hit::ScenarioSort(step) => self.setup.change_sort(step),
            Hit::ScenarioOrder => self.setup.flip_scenarios(),
            Hit::Time(step) => self.setup.change_time(step),
            Hit::Season(step) => self.setup.change_season(step),
            Hit::Resume => return Some(Request::Resume),
            Hit::Save => return Some(Request::Save),
            Hit::Setup => self.open(Screen::Setup),
            Hit::Settings => self.open(Screen::Settings),
            Hit::Controls => self.open(Screen::Controls),
            Hit::Quit => return Some(Request::Quit),
            Hit::Update => return self.update.press().map(Request::Relaunch),
            Hit::Back => self.open(self.back),
            Hit::Folder => self.ask_folder(false),
            Hit::Browse => return Some(Request::Browse),
            Hit::UseFolder => return self.use_folder(),
            Hit::Leave => return self.leave_folder(),
            Hit::Change(row, step) => {
                self.change(row, step);
                return Some(Request::Apply);
            }
        }
        None
    }

    fn drive(&mut self, start: Option<Start>) -> Option<Request> {
        let start = start?;
        self.setup
            .remember(&self.catalog, &start, &mut self.settings);
        self.settings.save();
        self.loading = self
            .catalog
            .routes
            .iter()
            .flatten()
            .find(|route| route.folder == start.route)
            .map_or_else(String::new, |route| route.name.clone());
        self.setup.message.clear();
        self.open(Screen::Loading);
        Some(Request::Drive(Box::new(start)))
    }

    /// A key goes down while the interface is open. `text` is what it types.
    pub fn key(&mut self, key: KeyCode, text: Option<&str>) -> Option<Request> {
        match self.screen {
            Screen::Setup => match key {
                KeyCode::Enter | KeyCode::NumpadEnter => {
                    return self.drive(self.setup.start(&self.catalog));
                }
                _ => {
                    let used = self.setup.key(key, text, &self.catalog);
                    self.setup
                        .choose_defaults(&mut self.catalog, &self.settings);
                    if !used && self.driving {
                        return Some(Request::Resume);
                    }
                }
            },
            Screen::Pause => match key {
                KeyCode::Escape => return Some(Request::Resume),
                KeyCode::ArrowUp => self.cursor = (self.cursor + PAUSE.len() - 1) % PAUSE.len(),
                KeyCode::ArrowDown => self.cursor = (self.cursor + 1) % PAUSE.len(),
                KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => {
                    return self.act(PAUSE[self.cursor].1);
                }
                _ => {}
            },
            Screen::Settings => match key {
                KeyCode::Escape | KeyCode::Backspace => self.open(self.back),
                KeyCode::ArrowUp => self.cursor = (self.cursor + ROWS - 1) % ROWS,
                KeyCode::ArrowDown => self.cursor = (self.cursor + 1) % ROWS,
                KeyCode::ArrowLeft | KeyCode::ArrowRight | KeyCode::Enter | KeyCode::Space
                    if self.cursor == FOLDER_ROW =>
                {
                    self.ask_folder(false);
                }
                KeyCode::ArrowLeft => return self.act(Hit::Change(self.cursor, -1)),
                KeyCode::ArrowRight | KeyCode::Enter | KeyCode::Space => {
                    return self.act(Hit::Change(self.cursor, 1));
                }
                _ => {}
            },
            Screen::Controls => {
                if matches!(key, KeyCode::Escape | KeyCode::Backspace | KeyCode::Enter) {
                    self.open(self.back);
                }
            }
            Screen::Folder => match key {
                KeyCode::Escape => return self.leave_folder(),
                KeyCode::Enter | KeyCode::NumpadEnter => return self.use_folder(),
                _ => self.folder.key(key, text),
            },
            Screen::Closed | Screen::Loading => {}
        }
        None
    }

    fn change(&mut self, row: usize, step: i32) {
        let settings = &mut self.settings;
        match row {
            0 => {
                let modes = [Mode::Full, Mode::Minimal, Mode::Off];
                let at = modes.iter().position(|&m| m == settings.hud).unwrap_or(0);
                settings.hud = modes[(at as i32 + step).rem_euclid(3) as usize];
            }
            1 => settings.classic_hud = !settings.classic_hud,
            2 => settings.distance = settings.distance.saturating_add_signed(step).clamp(1, 16),
            3 => settings.step_fov(step),
            4 => {
                let levels = Antialiasing::LEVELS.len() as i32;
                let level = settings.antialiasing as i32 + step;
                settings.antialiasing = level.rem_euclid(levels) as usize;
            }
            5 => {
                let levels = settings::TEXTURES.len() as i32;
                settings.textures = (settings.textures as i32 + step).rem_euclid(levels) as usize;
            }
            6 => settings.fullscreen = !settings.fullscreen,
            7 => settings.vsync = !settings.vsync,
            8 => settings.show_fps = !settings.show_fps,
            9 => settings.exit_on_spad = !settings.exit_on_spad,
            10 => settings.couple_on_contact = !settings.couple_on_contact,
            11 => settings.couple_any_type = !settings.couple_any_type,
            14 => settings.sound_effects = !settings.sound_effects,
            15 => settings.brightness = settings.brightness.saturating_add_signed(step).min(20),
            16 => settings.contrast = settings.contrast.saturating_add_signed(step).min(20),
            17 => {
                let levels = PassengerOptions::LEVELS.len() as i32;
                let level = settings.passengers.level() as i32 + step;
                let options = PassengerOptions::of_level(level.rem_euclid(levels) as usize);
                settings.passengers = options.unwrap_or_default();
            }
            18 => {
                let levels = Quality::LEVELS.len() as i32;
                let level = settings.smoke.level() as i32 + step;
                let quality = Quality::of_level(level.rem_euclid(levels) as usize);
                settings.smoke = quality.unwrap_or_default();
            }
            19 => {
                let levels = AmbientOcclusion::LEVELS.len() as i32;
                let level = settings.ambient_occlusion as i32 + step;
                settings.ambient_occlusion = level.rem_euclid(levels) as usize;
            }
            20 => {
                let levels = ShadowLevel::LEVELS.len() as i32;
                settings.shadows = (settings.shadows as i32 + step).rem_euclid(levels) as usize;
            }
            _ => {
                let volume = if row == 12 {
                    &mut settings.volume
                } else {
                    &mut settings.ambient_volume
                };
                *volume = volume.saturating_add_signed(step * 10).min(100);
            }
        }
        settings.save();
    }

    /// The layout scale for a window `height` pixels tall.
    pub fn scale(height: u32) -> f32 {
        (height as f32 / 800.0).clamp(0.85, 2.5)
    }

    /// The scale of the in-drive HUD: 1 at 1080p, so it stays small over the view.
    pub fn hud_scale(height: u32) -> f32 {
        (height as f32 / 1080.0).clamp(0.85, 2.5)
    }

    pub fn draw(&mut self, overlay: &mut Overlay, renderer: &Renderer, size: (u32, u32)) {
        self.hits.clear();
        if self.screen == Screen::Closed {
            return;
        }
        let (width, height) = (size.0 as f32, size.1 as f32);
        let behind = self.shows_the_drive_behind();
        let mut canvas = Canvas {
            overlay,
            hits: &mut self.hits,
            pointer: self.pointer,
            scale: Self::scale(size.1),
        };
        let back = if behind {
            [0.02, 0.025, 0.03, 0.66]
        } else {
            BACK
        };
        canvas.fill([0.0, 0.0, width, height], back);
        match self.screen {
            Screen::Setup => {
                let pad = canvas.s(16.0);
                let top = canvas.s(56.0);
                let title = match update::build() {
                    Some(build) => format!("OpenTrainSim  build {build}"),
                    None => "OpenTrainSim".to_owned(),
                };
                canvas.bold(pad, canvas.s(18.0), 20.0, TEXT, &title);
                let mut right = width - pad;
                let mut buttons = vec![
                    ("Quit", Hit::Quit),
                    ("Controls", Hit::Controls),
                    ("Settings", Hit::Settings),
                ];
                if self.driving {
                    buttons.push(("Back to drive", Hit::Resume));
                }
                let update = self.update.label();
                if let Some(label) = &update {
                    buttons.push((label, Hit::Update));
                }
                for (label, hit) in buttons {
                    let wide = canvas.bold_width(15.0, label) + canvas.s(28.0);
                    right -= wide;
                    canvas.button(
                        [right, canvas.s(13.0), wide, canvas.s(32.0)],
                        label,
                        hit,
                        hit == Hit::Update,
                    );
                    right -= canvas.s(8.0);
                }
                let area = [pad, top, width - 2.0 * pad, height - top - pad];
                self.setup.draw(
                    &mut canvas,
                    area,
                    &self.catalog,
                    &mut self.pictures,
                    &self.library,
                    renderer,
                );
            }
            Screen::Pause => {
                let wide = canvas.s(300.0);
                let row = canvas.s(44.0);
                let (left, mut top) = (
                    canvas.s(48.0),
                    (height - row * (PAUSE.len() + 1) as f32) / 2.0,
                );
                canvas.bold(left, top, 28.0, TEXT, "Paused");
                top += canvas.s(52.0);
                for (index, (label, hit)) in PAUSE.into_iter().enumerate() {
                    let area = [left, top, wide, row - canvas.s(6.0)];
                    canvas.button(area, label, hit, index == self.cursor);
                    top += row;
                }
            }
            Screen::Settings => settings_page(&mut canvas, &self.settings, self.cursor, size),
            Screen::Controls => controls_page(&mut canvas, size),
            Screen::Folder => self.folder.draw(&mut canvas, size),
            Screen::Loading => {
                let text = format!("Loading {}", self.loading);
                let wide = canvas.bold_width(22.0, &text);
                canvas.bold((width - wide) / 2.0, height / 2.0, 22.0, TEXT, &text);
            }
            Screen::Closed => {}
        }
    }

    fn shows_the_drive_behind(&self) -> bool {
        self.driving && self.shows_the_drive()
    }
}

/// Rows of the settings page; the last is the game's folder.
const ROWS: usize = FOLDER_ROW + 1;
const FOLDER_ROW: usize = 21;

/// A page's card in the middle of the window, with its title and a Done button. Returns the
/// left, top and width of the room inside.
fn page(canvas: &mut Canvas, size: (u32, u32), title: &str, wide: f32, tall: f32) -> [f32; 3] {
    let (wide, tall) = (canvas.s(wide), canvas.s(tall));
    let left = ((size.0 as f32 - wide) / 2.0).floor();
    let top = ((size.1 as f32 - tall) / 2.0).floor().max(0.0);
    canvas.card([left, top, wide, tall], PANEL);
    let pad = canvas.s(24.0);
    canvas.bold(left + pad, top + pad, 22.0, TEXT, title);
    let done = [
        left + wide - pad - canvas.s(100.0),
        top + tall - pad - canvas.s(34.0),
        canvas.s(100.0),
        canvas.s(34.0),
    ];
    canvas.button(done, "Done", Hit::Back, false);
    [left + pad, top + canvas.s(70.0), wide - 2.0 * pad]
}

fn settings_page(canvas: &mut Canvas, settings: &Settings, cursor: usize, size: (u32, u32)) {
    let [left, mut top, wide] = page(canvas, size, "Settings", 560.0, 798.0);
    let on = |value: bool| if value { "On" } else { "Off" }.to_owned();
    let rows: [(&str, String); FOLDER_ROW] = [
        (
            "HUD  (F3, F4)",
            match settings.hud {
                Mode::Full => "Full",
                Mode::Minimal => "Minimal",
                Mode::Off => "Off",
            }
            .to_owned(),
        ),
        (
            "HUD style",
            if settings.classic_hud {
                "Classic"
            } else {
                "Modern"
            }
            .to_owned(),
        ),
        ("View distance", format!("{} km", settings.distance)),
        (
            "Field of view",
            settings
                .fov
                .map_or("Default".to_owned(), |degrees| format!("{degrees}°")),
        ),
        (
            "Antialiasing",
            Antialiasing::LEVELS[settings.antialiasing].0.to_owned(),
        ),
        (
            "Textures loaded from now on",
            settings::TEXTURES[settings.textures].0.to_owned(),
        ),
        ("Full screen  (F11)", on(settings.fullscreen)),
        ("Vertical sync", on(settings.vsync)),
        ("Frame rate counter", on(settings.show_fps)),
        ("Exit on signal passed at danger", on(settings.exit_on_spad)),
        (
            "Couple by hand types on contact",
            on(settings.couple_on_contact),
        ),
        ("Couple any types", on(settings.couple_any_type)),
        ("Volume", format!("{}%", settings.volume)),
        ("Ambient volume", format!("{}%", settings.ambient_volume)),
        ("Sound effects (reverb)", on(settings.sound_effects)),
        ("Brightness", settings.brightness.to_string()),
        ("Contrast", settings.contrast.to_string()),
        (
            "People on platforms",
            PassengerOptions::LEVELS[settings.passengers.level()].to_owned(),
        ),
        (
            "Smoke and steam",
            Quality::LEVELS[settings.smoke.level()].to_owned(),
        ),
        (
            "Ambient occlusion",
            AmbientOcclusion::LEVELS[settings.ambient_occlusion]
                .0
                .to_owned(),
        ),
        (
            "Shadows of the sun",
            ShadowLevel::LEVELS[settings.shadows].0.to_owned(),
        ),
    ];
    for (index, (label, value)) in rows.into_iter().enumerate() {
        if index == cursor {
            let mark = [
                left - canvas.s(12.0),
                top + canvas.s(6.0),
                canvas.s(3.0),
                canvas.s(22.0),
            ];
            canvas.fill(mark, ACCENT);
        }
        canvas.text(left, top + canvas.s(8.0), 15.0, TEXT, label);
        let stepper = [
            left + wide - canvas.s(200.0),
            top,
            canvas.s(200.0),
            canvas.s(29.0),
        ];
        canvas.stepper(
            stepper,
            &value,
            Hit::Change(index, -1),
            Hit::Change(index, 1),
        );
        top += canvas.s(30.7);
    }
    if cursor == FOLDER_ROW {
        let mark = [
            left - canvas.s(12.0),
            top + canvas.s(6.0),
            canvas.s(3.0),
            canvas.s(22.0),
        ];
        canvas.fill(mark, ACCENT);
    }
    canvas.text(left, top + canvas.s(8.0), 15.0, TEXT, "Game folder");
    let change = [
        left + wide - canvas.s(200.0),
        top,
        canvas.s(200.0),
        canvas.s(34.0),
    ];
    canvas.button(change, "Change...", Hit::Folder, false);
    let path = canvas.fit(13.0, wide, &world::install_dir().display().to_string());
    canvas.text(left, top + canvas.s(40.0), 13.0, DIM, &path);
}

/// Keys and what they do, two groups to a column.
const KEYS: [(&str, &[(&str, &str)]); 5] = [
    (
        "Cameras",
        &[
            ("1", "Cab"),
            ("2 / 3", "Outside: front, rear"),
            ("Shift + 2", "Head out of the window"),
            ("4", "Beside the track"),
            ("5", "Passenger"),
            ("6", "Coupling"),
            ("7", "Overhead"),
            ("8", "Free"),
        ],
    ),
    (
        "Driving",
        &[
            ("A / D", "Throttle and brake"),
            ("W / S", "Reverser"),
            ("Ctrl + = / -", "Next cab to the front / rear"),
            ("Ctrl + Shift + C", "Couple"),
            ("Click coupling", "Couple, uncouple"),
            ("Mouse", "Work the cab's controls"),
        ],
    ),
    (
        "Moving the camera",
        &[
            ("Right button", "Look round (hold)"),
            ("Wheel", "Zoom"),
            ("Arrows", "Move, turn or change seat"),
            ("Ctrl + arrows", "Tilt, change vehicle"),
            ("Shift", "Faster"),
        ],
    ),
    (
        "Screen",
        &[
            ("Esc", "Pause"),
            ("Ctrl + Q", "Quit"),
            ("F1", "Briefing and stops"),
            ("F2", "Save the scenario"),
            ("9", "Route map"),
            ("F3 / F4", "Minimal / full HUD"),
            ("F5", "Engine data (HUD off)"),
            ("F11", "Full screen"),
        ],
    ),
    (
        "Gamepad",
        &[
            ("Triggers", "Brake, power: up"),
            ("Shoulders", "Brake, power: down"),
            ("Left stick", "Reverser, next HUD"),
            ("  pressed", "Horn"),
            ("Right stick", "Look round"),
            ("D-pad up/down", "Gears"),
            ("  left", "Wipers"),
            ("  right", "Which brake"),
            ("A", "Answer the warning"),
            ("X", "Briefing and stops"),
            ("Y", "Next camera"),
            ("B", "Close a message"),
            ("Start / Back", "Pause / map"),
        ],
    ),
];

fn controls_page(canvas: &mut Canvas, size: (u32, u32)) {
    let [left, top, wide] = page(canvas, size, "Controls", 1080.0, 480.0);
    let third = wide / 3.0;
    for (column, groups) in KEYS.chunks(2).enumerate() {
        let x = left + column as f32 * third;
        let mut y = top;
        for (title, keys) in groups {
            canvas.bold(x, y, 13.0, ACCENT, title);
            y += canvas.s(26.0);
            for (key, does) in *keys {
                canvas.bold(x, y, 14.0, TEXT, key);
                canvas.text(x + canvas.s(112.0), y, 14.0, DIM, does);
                y += canvas.s(24.0);
            }
            y += canvas.s(20.0);
        }
    }
}
