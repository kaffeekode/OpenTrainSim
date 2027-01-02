//! What the player chose last time, kept in `opentrainsim/settings` in the config folder
//! (`%APPDATA%` on Windows).

use particles::Quality;
use std::path::{Path, PathBuf};

use render::{AmbientOcclusion, Antialiasing, ShadowLevel};

use crate::hud::Mode;
use crate::route::PassengerOptions;

/// How detailed textures are: the name, and the most pixels along a side.
pub const TEXTURES: [(&str, u32); 4] = [
    ("Full", u32::MAX),
    ("Up to 2048", 2048),
    ("Up to 1024", 1024),
    ("Up to 512", 512),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub hud: Mode,
    /// The HUD drawn with the game's own pictures instead of ours.
    pub classic_hud: bool,
    /// How far to see on a route, kilometres.
    pub distance: u32,
    /// The angle of the game's `-SetFOV`, degrees; `None` for the game's default.
    pub fov: Option<f32>,
    /// Which of [`Antialiasing::LEVELS`].
    pub antialiasing: usize,
    /// Which of [`AmbientOcclusion::LEVELS`].
    pub ambient_occlusion: usize,
    /// Which of [`ShadowLevel::LEVELS`].
    pub shadows: usize,
    /// Which of [`TEXTURES`].
    pub textures: usize,
    pub vsync: bool,
    pub fullscreen: bool,
    pub show_fps: bool,
    /// The game's `GameplayExitOnSPAD`: passing a signal at danger ends the drive.
    pub exit_on_spad: bool,
    /// The game's `GameplayAutoCoupling`: couplings joined by hand join on contact too.
    pub couple_on_contact: bool,
    /// The game's `GameplayCouplingOverride`: any two types of coupling can be joined.
    pub couple_any_type: bool,
    /// The people on platforms.
    pub passengers: PassengerOptions,
    /// The game's `DetailParticles`: how much smoke there is, and how far away.
    pub smoke: Quality,
    /// Of everything that is heard, per cent.
    pub volume: u32,
    /// The game's `SoundAmbientVolume`: of the sounds of places, per cent.
    pub ambient_volume: u32,
    /// The game's `SoundEAX`: reverb, and sounds dulled by the cab and by the air.
    pub sound_effects: bool,
    /// The game's `AmbientLevel`, 0 to 20: how strongly the route is lit.
    pub brightness: u32,
    /// The game's `ContrastLevel`, 0 to 20.
    pub contrast: u32,
    /// The game's folder, if the player chose it; empty to look for it.
    pub game: String,
    /// Folder name of the route picked last.
    pub route: String,
    /// The consist's `.bin` picked last.
    pub train: String,
    /// Scenario folder name and spawn number picked last.
    pub start: (String, usize),
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hud: Mode::Full,
            classic_hud: false,
            distance: 4,
            fov: None,
            antialiasing: Antialiasing::DEFAULT_LEVEL,
            ambient_occlusion: 0,
            shadows: ShadowLevel::DEFAULT_LEVEL,
            textures: 0,
            vsync: true,
            fullscreen: false,
            show_fps: false,
            exit_on_spad: false,
            couple_on_contact: false,
            couple_any_type: false,
            passengers: PassengerOptions::default(),
            smoke: Quality::default(),
            volume: 100,
            ambient_volume: 50,
            sound_effects: false,
            brightness: 10,
            contrast: 10,
            game: String::new(),
            route: String::new(),
            train: String::new(),
            start: (String::new(), 0),
        }
    }
}

fn percent(value: &str, otherwise: u32) -> u32 {
    value.parse().map_or(otherwise, |value: u32| value.min(100))
}

fn level(value: &str, otherwise: u32) -> u32 {
    value.parse().map_or(otherwise, |value: u32| value.min(20))
}

/// `None` where there is no home folder.
pub fn file() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = set("XDG_CONFIG_HOME")
        .or_else(|| cfg!(windows).then(|| set("APPDATA")).flatten())
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|home| Path::new(&home).join(".config")))?;
    Some(config.join("opentrainsim/settings"))
}

impl Settings {
    /// How the player's train couples to others.
    pub fn coupling(&self) -> crate::route::CouplingOptions {
        crate::route::CouplingOptions {
            on_contact: self.couple_on_contact,
            any_type: self.couple_any_type,
        }
    }

    /// Lines of `key=value`; what cannot be read keeps its default.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let on = value == "true";
            match key {
                "hud" => {
                    settings.hud = match value {
                        "minimal" => Mode::Minimal,
                        "off" => Mode::Off,
                        _ => Mode::Full,
                    }
                }
                "classic_hud" => settings.classic_hud = on,
                "distance" => {
                    if let Ok(distance) = value.parse::<u32>() {
                        settings.distance = distance.clamp(1, 16);
                    }
                }
                "fov" => settings.fov = crate::args::parse_fov(value),
                "antialiasing" => {
                    if let Some(level) = value
                        .parse()
                        .ok()
                        .filter(|&level| level < Antialiasing::LEVELS.len())
                    {
                        settings.antialiasing = level;
                    }
                }
                "ambient_occlusion" => {
                    let known = |&level: &usize| level < AmbientOcclusion::LEVELS.len();
                    let level = value.parse().ok().filter(known);
                    settings.ambient_occlusion = level.unwrap_or(settings.ambient_occlusion);
                }
                "shadows" => {
                    let level = value.parse().ok();
                    let known = level.filter(|&level| level < ShadowLevel::LEVELS.len());
                    settings.shadows = known.unwrap_or(settings.shadows);
                }
                "textures" => {
                    let known = value.parse().ok().filter(|&level| level < TEXTURES.len());
                    settings.textures = known.unwrap_or(settings.textures);
                }
                "vsync" => settings.vsync = on,
                "fullscreen" => settings.fullscreen = on,
                "show_fps" => settings.show_fps = on,
                "exit_on_spad" => settings.exit_on_spad = on,
                "couple_on_contact" => settings.couple_on_contact = on,
                "couple_any_type" => settings.couple_any_type = on,
                "passengers" => {
                    let level = value.parse().ok().and_then(PassengerOptions::of_level);
                    settings.passengers = level.unwrap_or(settings.passengers);
                }
                "smoke" => {
                    let level = value.parse().ok().and_then(Quality::of_level);
                    settings.smoke = level.unwrap_or(settings.smoke);
                }
                "volume" => settings.volume = percent(value, settings.volume),
                "ambient_volume" => {
                    settings.ambient_volume = percent(value, settings.ambient_volume);
                }
                "sound_effects" => settings.sound_effects = on,
                "brightness" => settings.brightness = level(value, settings.brightness),
                "contrast" => settings.contrast = level(value, settings.contrast),
                "game" => settings.game = value.to_owned(),
                "route" => settings.route = value.to_owned(),
                "train" => settings.train = value.to_owned(),
                "scenario" => settings.start.0 = value.to_owned(),
                "spawn" => settings.start.1 = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        settings
    }

    pub fn write(&self) -> String {
        let hud = match self.hud {
            Mode::Full => "full",
            Mode::Minimal => "minimal",
            Mode::Off => "off",
        };
        let fov = self
            .fov
            .map_or("default".to_owned(), |degrees| degrees.to_string());
        format!(
            "hud={hud}\nclassic_hud={}\ndistance={}\nfov={fov}\nantialiasing={}\nambient_occlusion={}\nshadows={}\ntextures={}\nvsync={}\nfullscreen={}\nshow_fps={}\n\
             exit_on_spad={}\ncouple_on_contact={}\ncouple_any_type={}\npassengers={}\nsmoke={}\nvolume={}\nambient_volume={}\nsound_effects={}\nbrightness={}\ncontrast={}\ngame={}\nroute={}\ntrain={}\nscenario={}\nspawn={}\n",
            self.classic_hud,
            self.distance,
            self.antialiasing,
            self.ambient_occlusion,
            self.shadows,
            self.textures,
            self.vsync,
            self.fullscreen,
            self.show_fps,
            self.exit_on_spad,
            self.couple_on_contact,
            self.couple_any_type,
            self.passengers.level(),
            self.smoke.level(),
            self.volume,
            self.ambient_volume,
            self.sound_effects,
            self.brightness,
            self.contrast,
            self.game,
            self.route,
            self.train,
            self.start.0,
            self.start.1,
        )
    }

    /// The most pixels along a side of a texture.
    pub fn largest_texture(&self) -> u32 {
        TEXTURES[self.textures].1
    }

    /// The volume of everything and of ambient sounds, 0 to 1.
    pub fn volumes(&self) -> [f32; 2] {
        [self.volume, self.ambient_volume].map(|percent| percent as f32 / 100.0)
    }

    /// Steps the field of view through every 5 degrees and the default, which sits where it looks
    /// alike on a 16:9 screen.
    pub fn step_fov(&mut self, step: i32) {
        const ALIKE: f32 = 64.3;
        let mut angles: Vec<_> = (8..=24).map(|n| Some(n as f32 * 5.0)).collect();
        angles.insert(5, None);
        let key = |angle: Option<f32>| angle.unwrap_or(ALIKE);
        let now = key(self.fov);
        let next = if step < 0 {
            angles.iter().rev().find(|&&angle| key(angle) < now)
        } else {
            angles.iter().find(|&&angle| key(angle) > now)
        };
        if let Some(&next) = next {
            self.fov = next;
        }
    }

    pub fn load() -> Self {
        file()
            .and_then(|file| std::fs::read_to_string(file).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    pub fn save(&self) {
        let Some(file) = file() else { return };
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, self.write()));
        if let Err(error) = written {
            eprintln!("{}: {error}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_as_written() {
        let settings = Settings {
            hud: Mode::Minimal,
            classic_hud: true,
            distance: 7,
            fov: Some(62.5),
            antialiasing: 6,
            ambient_occlusion: 2,
            shadows: 5,
            textures: 2,
            vsync: false,
            fullscreen: true,
            show_fps: true,
            exit_on_spad: true,
            couple_on_contact: true,
            couple_any_type: true,
            passengers: PassengerOptions {
                shown: true,
                detail: 1,
            },
            smoke: Quality::Medium,
            volume: 30,
            ambient_volume: 0,
            sound_effects: true,
            brightness: 4,
            contrast: 17,
            game: r"D:\Steam Games\RailWorks".to_owned(),
            route: "a-b".to_owned(),
            train: "/x/y=z.bin".to_owned(),
            start: ("s".to_owned(), 3),
        };
        assert_eq!(Settings::parse(&settings.write()), settings);
    }

    #[test]
    fn the_field_of_view_steps_through_the_default() {
        let step = |fov, step| {
            let mut settings = Settings {
                fov,
                ..Settings::default()
            };
            settings.step_fov(step);
            settings.fov
        };
        assert_eq!(step(None, 1), Some(65.0));
        assert_eq!(step(None, -1), Some(60.0));
        assert_eq!(step(Some(60.0), 1), None);
        assert_eq!(step(Some(65.0), -1), None);
        // One set by hand goes to the nearest step, and the ends hold.
        assert_eq!(step(Some(92.5), 1), Some(95.0));
        assert_eq!(step(Some(120.0), 1), Some(120.0));
        assert_eq!(step(Some(40.0), -1), Some(40.0));
    }

    #[test]
    fn keeps_defaults_for_nonsense() {
        let settings = Settings::parse(
            "distance=far\nfov=200\nantialiasing=12\nambient_occlusion=4\nshadows=6\ntextures=4\npassengers=4\nsmoke=3\nwhat\nhud=loud\n",
        );
        assert_eq!(settings, Settings::default());
    }
}
