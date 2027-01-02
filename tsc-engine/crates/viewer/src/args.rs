//! The command line: what to open and how, parsed into `Args`.

use particles::Quality;
use std::path::PathBuf;

use glam::DVec3;
use render::{AmbientOcclusion, Antialiasing, Camera, ShadowLevel};

use crate::camera::{BASE_FOV, View};
use crate::hud::Mode;
use crate::route::PassengerOptions;

pub const USAGE: &str = "\
usage: viewer [options]                    choose a route and train in the window
       viewer MODEL.GeoPcDx [options]
       viewer RailWorks/Content/Routes/ID [options]

  --camera X,Y,Z,YAW,PITCH   start here (metres, degrees) instead of beside the model or above
                             the track. On a route, Y counts from the ground
  --distance KILOMETRES      how far to see on a route (4)
  -SetFOV=DEGREES            the game's own switch: how wide the cameras see, more than 0 and less
                             than 180. The angle is for a 4:3 screen and grows on wider ones (75 is
                             87.5 at 16:9). Without it, the angle on the
                             settings page, or by default 75 across on every screen
  --antialiasing LEVEL       the game's levels: 0 off, 1 FXAA, 2 and 3 with 4 or 8 x MSAA, 4 to 11 with SSAA
                             1x2, 2x1, 2x2, 2x3, 3x2, 3x3, 2x4, 4x2. Without it, the one on the settings page (2)
  --ambient-occlusion LEVEL  how surfaces keep ambient light off each other: 0 off, 1 low, 2 medium, 3 high.
                             Without it, the one on the settings page (0)
  --shadows LEVEL            shadows of the sun and the moon: 0 off, 1 to 5 the game's levels from the lowest.
                             Without it, the one on the settings page (3)
  --forward-lighting         light as the game does without its Deferred Mode: the sun or moon, a back
                             fill and a light from below, and no lamps (routes only)
  --hide NODE[,NODE...]      leave out these nodes of a model and everything attached to them
  --set CONTROL=VALUE        set a control of the driven vehicle at the start (e.g. DoorsOpenCloseLeft=1);
                             may be given more than once
  --anim FILE.ban[@SECONDS]  pose a model as this animation is SECONDS in (0); may be given more than once
  --train MODEL.GeoPcDx      on a route, run this model along the track from the start point
  --speed METRES_PER_SECOND  how fast the train runs; negative goes the other way (20)
  --loco VEHICLE.bin         drive the --train: its blueprint (mass, resistance, electric engine)
                             sets how it moves, and --speed is not used
  --consist TRAIN.bin        on a route, start this ready-made train (from a pack's PreLoad folder)
                             at a spawn point, and drive it. Without --consist, --scenario and
                             --loco, a menu in the window picks a scenario, a start and a train
  --number NUMBER            with --consist: the running number of the vehicle driven, with any options its
                             script reads from it (e.g. \"365533;D=KGX;GSMR=1\")
  --scenario NAME            on a route, the scenario, by the start of its folder name (the
                             first that fits). Without --consist, drive the train it has placed
                             for the player
  --resume                   with --scenario: go on from where it was saved (F2)
  --spawn N                  with --consist: which spawn point of the scenario, from 0 (0)
  --clock HH:MM              with --consist or --scenario: the time of day to start at, not the scenario's
  --season NAME              with --scenario: spring, summer, autumn or winter, not the scenario's
  --weather NAME             with --scenario: clear, overcast, rain, storm, cloudy, foggy or snow, not
                             the scenario's
  --view NAME                the camera to start with: cab, front, headout, rear, trackside,
                             passenger, coupling, yard or free. A driven train starts in the cab
  --keys KEY@START+HOLD,...  with --screenshot: press these keys (A, Shift+W, Ctrl+D, Space...) START seconds
                             in and hold them HOLD seconds (0.2); --time is how long it runs
  --clicks X,Y@START+HOLD;... with --screenshot: hold the mouse on these points of the cab in the picture
                             (pixels from the top left), as --keys does keys. Arrows among the --keys
                             are pressed first, to change seat. Enter closes a scenario's message,
                             F2 saves the scenario, Tab asks to pass a signal at danger, G switches
                             the points ahead, T works the doors
  --throttle 0..1            the throttle to start with when driving (0)
  --time SECONDS             start animated textures this far in
  --panel PORT               serve the browser control panel on this port (8787), 0 for none
  --hud full|minimal|off     which HUD a driven train starts with (full)
  --screenshot FILE.png      save one picture instead of opening a window
  --size WIDTHxHEIGHT        how large a picture is, in pixels: with --screenshot (1280x720) and with
                             --measure (1920x1080)
  --gpu-memory MB            draw less when more than this much GPU memory is used; without it, when
                             the GPU is nearly full
  --textures PIXELS          the most pixels along a side of a texture. Without it, in the window, as on the
                             settings page
  --measure SECONDS          drive for this long without a window, and print how much GPU memory and
                             time that takes, and a fingerprint that tells whether trains moved alike
  --passengers off|0|1|2     people on the platforms, and how many; 2 without this
  --smoke 0|1|2              how much smoke there is and how far away; 2 without this
  --fly METRES_PER_SECOND    with --measure: move the camera north from the train, to see tiles load
  --ui setup|pause|settings|controls|map|tasks
                             with --screenshot: the screen of the interface to show

Cameras, with the game's keys: 1 cab, 2 outside the front, Shift+2 head out of the window,
3 outside the rear, 4 beside the track, 5 passenger, 6 coupling, 7 overhead, 8 free. Hold the
right mouse button to look round; the wheel zooms. Arrows move the camera, Shift for faster:
cab: Up / Down zoom, Left / Right change seat; outside: Up / Down nearer / further, Left / Right
turn, and with Control tilt and change vehicle; head out: Left / Right change side, Up / Down
look forwards / back; passenger: as the cab, Control with Left / Right walks; coupling: Left /
Right / Up pick the side, Down zooms away, Control steps along the train; overhead: height; free:
fly, with Control Up / Down rise and sink.
G switches the next points ahead of the train, Shift+G the next behind it. Tab asks to pass the
signal ahead at danger, Control+Tab the one behind. 9 opens and closes the route map: drag to
move it, the wheel zooms, a click on points switches them, a right click closes it. F1 opens and
closes the list of stops and other tasks, with the briefing and buttons for what can be done.
Driving: the keys of the train's own input mapper, such as A / D for the throttle and brake and
W / S for the reverser. In the cab, point at a lever or switch to see its name, click a button or
switch, and drag a lever with the left button. Ctrl+= and Ctrl+- go to the next cab towards the front
and the rear of the train. The levers and buttons of the HUD work with the left button too.
Gamepad: triggers power and brake up, shoulder buttons down; left stick reverser, pressed horn, to a
side next HUD; right stick looks round; D-pad gears, wipers, which brake; A warning reset, X list of
tasks, Y next camera, Start pause, Back map.
Also: Escape pauses and leads to the choice of route and train, Ctrl+Q quits, F11 full screen,
F3 minimal HUD, F4 full HUD, F5 engine information with the HUD off.";

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    /// A model, or the folder of a route; empty to choose in the window.
    pub path: PathBuf,
    /// Metres.
    pub distance: f64,
    /// The angle of `-SetFOV`, degrees, if it is one the game takes.
    pub set_fov: Option<f32>,
    /// The antialiasing level, if given.
    pub antialiasing: Option<usize>,
    /// The ambient occlusion level, if given.
    pub ambient_occlusion: Option<usize>,
    /// The level of the shadows, if given.
    pub shadows: Option<usize>,
    pub camera: Option<Camera>,
    pub hidden: Vec<String>,
    /// Animation files, each with the second to pose the model at.
    pub poses: Vec<(PathBuf, f32)>,
    /// Controls to set on the driven vehicle at the start.
    pub set: Vec<(String, f32)>,
    /// Keys to press while a screenshot's time runs: (key, modifiers, start, hold) in seconds.
    pub keys: Vec<ScriptedKey>,
    /// Points of the picture to click while a screenshot's time runs.
    pub clicks: Vec<ScriptedClick>,
    pub time: f64,
    pub train: Option<PathBuf>,
    /// Metres per second.
    pub speed: f64,
    /// A vehicle blueprint to drive `train` with.
    pub loco: Option<PathBuf>,
    /// 0 to 1.
    pub throttle: f32,
    /// A ready-made train to start at a spawn point.
    pub consist: Option<PathBuf>,
    /// The start of a scenario folder's name.
    pub scenario: Option<String>,
    /// Go on from the saved game of the scenario.
    pub resume: bool,
    /// Light as the game does without its "Deferred Mode".
    pub forward_lighting: bool,
    /// The running number of the vehicle driven in `consist`.
    pub number: Option<String>,
    /// Which spawn point of the scenario.
    pub spawn: usize,
    /// The time of day to start at, seconds since midnight.
    pub clock: Option<u32>,
    /// `SEASON_...`, instead of the scenario's.
    pub season: Option<&'static str>,
    /// Blueprint path of the weather, in the game's core pack.
    pub weather: Option<&'static str>,
    pub screenshot: Option<PathBuf>,
    /// The screenshot's width and height, pixels.
    pub size: (u32, u32),
    /// Whether that was on the command line.
    pub size_given: bool,
    /// How much GPU memory to use, bytes.
    pub gpu_memory: Option<u64>,
    /// The people on platforms.
    pub passengers: PassengerOptions,
    /// How much smoke there is.
    pub smoke: Quality,
    /// The most pixels along a side of a texture.
    pub textures: Option<u32>,
    /// How long to measure without a window, seconds.
    pub measure: Option<f64>,
    /// How fast the camera leaves the train while measuring, metres per second.
    pub fly: f64,
    /// The camera to start with.
    pub view: Option<View>,
    /// The HUD to start with.
    pub hud: Mode,
    /// Where the control panel listens; 0 for nowhere.
    pub panel: u16,
    /// The screen of the interface to take a screenshot of.
    pub ui: Option<String>,
    /// Whether `--hud` and `--distance` were given, which then count over the settings.
    pub hud_given: bool,
    pub distance_given: bool,
}

/// A key pressed at a set time of a screenshot run.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptedKey {
    pub key: winit::keyboard::KeyCode,
    pub modifiers: world::Modifiers,
    pub start: f64,
    pub hold: f64,
}

/// A point of the picture held with the mouse at a set time of a screenshot run.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptedClick {
    /// Pixels from the top left.
    pub at: [f32; 2],
    pub start: f64,
    pub hold: f64,
}

fn parse_click(text: &str) -> Result<ScriptedClick, String> {
    let wrong = || format!("--clicks needs X,Y@START+HOLD, not {text:?}");
    let (at, timing) = text.split_once('@').ok_or_else(wrong)?;
    let (x, y) = at.split_once(',').ok_or_else(wrong)?;
    let (start, hold) = timing.split_once('+').unwrap_or((timing, "0.2"));
    let number = |text| parse_number("--clicks", text);
    Ok(ScriptedClick {
        at: [number(x)? as f32, number(y)? as f32],
        start: number(start)?,
        hold: number(hold)?,
    })
}

fn parse_key(text: &str) -> Result<ScriptedKey, String> {
    use winit::keyboard::KeyCode;
    let (keys, timing) = text.split_once('@').unwrap_or((text, "0"));
    let (start, hold) = timing.split_once('+').unwrap_or((timing, "0.2"));
    let mut modifiers = world::Modifiers::default();
    let mut name = keys;
    while let Some((modifier, rest)) = name.split_once('+') {
        match modifier.to_lowercase().as_str() {
            "shift" => modifiers.shift = true,
            "ctrl" | "control" => modifiers.control = true,
            _ => return Err(format!("--keys: unknown modifier {modifier:?}")),
        }
        name = rest;
    }
    let letter = |c: char| {
        use KeyCode::*;
        [
            KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN,
            KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
        ][(c.to_ascii_uppercase() as u8 - b'A') as usize]
    };
    let key = match name {
        n if n.len() == 1 && n.as_bytes()[0].is_ascii_alphabetic() => {
            letter(n.chars().next().unwrap())
        }
        "Space" => KeyCode::Space,
        "Left" => KeyCode::ArrowLeft,
        "Right" => KeyCode::ArrowRight,
        "Up" => KeyCode::ArrowUp,
        "Down" => KeyCode::ArrowDown,
        "Enter" => KeyCode::Enter,
        "Tab" => KeyCode::Tab,
        "F2" => KeyCode::F2,
        "Period" => KeyCode::Period,
        "Comma" => KeyCode::Comma,
        "Slash" => KeyCode::Slash,
        "Quote" => KeyCode::Quote,
        "Semicolon" => KeyCode::Semicolon,
        "BracketLeft" => KeyCode::BracketLeft,
        "BracketRight" => KeyCode::BracketRight,
        "0" => KeyCode::Digit0,
        "1" => KeyCode::Digit1,
        "2" => KeyCode::Digit2,
        "3" => KeyCode::Digit3,
        "4" => KeyCode::Digit4,
        "5" => KeyCode::Digit5,
        "6" => KeyCode::Digit6,
        "7" => KeyCode::Digit7,
        "8" => KeyCode::Digit8,
        "9" => KeyCode::Digit9,
        other => return Err(format!("--keys: unknown key {other:?}")),
    };
    Ok(ScriptedKey {
        key,
        modifiers,
        start: parse_number("--keys", start)?,
        hold: parse_number("--keys", hold)?,
    })
}

/// Default horizontal field of view in radians.
pub const FOV: f32 = BASE_FOV;

/// `None` if the user asked for help.
pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut passengers = PassengerOptions::default();
    let mut smoke = Quality::default();
    let (mut measure, mut fly, mut gpu_memory) = (None, 0.0, None);
    let mut textures = None;
    let (mut path, mut camera, mut hidden, mut screenshot) = (None, None, Vec::new(), None);
    let mut size = (1280, 720);
    let (mut poses, mut set, mut keys) = (Vec::new(), Vec::new(), Vec::new());
    let mut clicks = Vec::new();
    let mut number = None;
    let (mut panel, mut view, mut hud) = (8787, None, Mode::Full);
    let (mut time, mut distance) = (0.0, 4000.0);
    let (mut train, mut speed, mut loco, mut throttle) = (None, 20.0, None, 0.0);
    let (mut consist, mut scenario, mut spawn) = (None, None, 0);
    let mut resume = false;
    let mut forward_lighting = false;
    let (mut clock, mut ui) = (None, None);
    let mut season = None;
    let mut weather = None;
    let (mut hud_given, mut distance_given, mut size_given) = (false, false, false);
    let (mut set_fov, mut antialiasing) = (None, None);
    let (mut ambient_occlusion, mut shadows) = (None, None);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--camera" => camera = Some(parse_camera(&value()?)?),
            "--antialiasing" => {
                let text = value()?;
                let level = text
                    .parse()
                    .ok()
                    .filter(|&level| level < Antialiasing::LEVELS.len());
                antialiasing =
                    Some(level.ok_or_else(|| format!("--antialiasing is 0 to 11, not {text:?}"))?);
            }
            "--ambient-occlusion" => {
                let text = value()?;
                let known = |level: &usize| *level < AmbientOcclusion::LEVELS.len();
                let level = text.parse().ok().filter(known);
                ambient_occlusion = Some(
                    level.ok_or_else(|| format!("--ambient-occlusion is 0 to 3, not {text:?}"))?,
                );
            }
            "--shadows" => {
                let text = value()?;
                let level = text.parse().ok();
                let level = level.filter(|&level| level < ShadowLevel::LEVELS.len());
                shadows = Some(level.ok_or_else(|| format!("--shadows is 0 to 5, not {text:?}"))?);
            }
            "--hide" => hidden.extend(value()?.split(',').map(str::to_owned)),
            "--set" => {
                let text = value()?;
                let (name, number) = text
                    .split_once('=')
                    .ok_or_else(|| format!("--set needs CONTROL=VALUE, not {text:?}"))?;
                set.push((name.to_owned(), parse_number("--set", number)? as f32));
            }
            "--keys" => {
                for text in value()?.split(',') {
                    keys.push(parse_key(text)?);
                }
            }
            "--clicks" => {
                for text in value()?.split(';') {
                    clicks.push(parse_click(text)?);
                }
            }
            "--anim" => {
                let text = value()?;
                let (file, seconds) = match text.rsplit_once('@') {
                    Some((file, seconds)) => {
                        (file, parse_number("--anim", seconds)?.max(0.0) as f32)
                    }
                    None => (text.as_str(), 0.0),
                };
                poses.push((file.into(), seconds));
            }
            "--time" => {
                time = parse_number("--time", &value()?)?;
            }
            "--distance" => {
                let kilometres = parse_number("--distance", &value()?)?;
                distance = kilometres.clamp(0.0, 30.0) * 1000.0;
                distance_given = true;
            }
            "--train" => train = Some(value()?.into()),
            "--speed" => speed = parse_number("--speed", &value()?)?,
            "--throttle" => {
                throttle = parse_number("--throttle", &value()?)?.clamp(0.0, 1.0) as f32
            }
            "--clock" => clock = Some(parse_clock(&value()?)?),
            "--season" => season = Some(parse_season(&value()?)?),
            "--weather" => weather = Some(parse_weather(&value()?)?),
            "--view" => {
                let text = value()?;
                view = Some(
                    View::ALL
                        .into_iter()
                        .find(|(_, name)| *name == text)
                        .ok_or_else(|| format!("--view does not have a camera called {text:?}"))?
                        .0,
                );
            }
            "--loco" => loco = Some(value()?.into()),
            "--consist" => consist = Some(value()?.into()),
            "--number" => number = Some(value()?),
            "--scenario" => scenario = Some(value()?),
            "--resume" => resume = true,
            "--forward-lighting" => forward_lighting = true,
            "--spawn" => spawn = parse_number("--spawn", &value()?)?.max(0.0) as usize,
            "--panel" => {
                let text = value()?;
                panel = text
                    .parse()
                    .map_err(|_| format!("--panel needs a port number, not {text:?}"))?;
            }
            "--ui" => {
                let text = value()?;
                if !["setup", "pause", "settings", "controls", "map", "tasks"]
                    .contains(&text.as_str())
                {
                    return Err(format!("--ui does not have a screen called {text:?}"));
                }
                ui = Some(text);
            }
            "--hud" => {
                hud_given = true;
                hud = match value()?.as_str() {
                    "full" => Mode::Full,
                    "minimal" => Mode::Minimal,
                    "off" => Mode::Off,
                    other => return Err(format!("--hud is full, minimal or off, not {other:?}")),
                };
            }
            "--measure" => measure = Some(parse_number("--measure", &value()?)?.max(0.0)),
            "--gpu-memory" => {
                let megabytes: f64 = parse_number("--gpu-memory", &value()?)?;
                gpu_memory = Some((megabytes.max(0.0) * f64::from(1 << 20)) as u64);
            }
            "--textures" => {
                let pixels: f64 = parse_number("--textures", &value()?)?;
                textures = Some(pixels.max(1.0) as u32);
            }
            "--passengers" => {
                let text = value()?;
                let level = match text.as_str() {
                    "off" => Some(0),
                    detail => detail.parse::<usize>().ok().map(|detail| detail + 1),
                };
                passengers = level
                    .and_then(PassengerOptions::of_level)
                    .ok_or_else(|| format!("--passengers is off or 0 to 2, not {text:?}"))?;
            }
            "--smoke" => {
                let text = value()?;
                let level = text.parse().ok().and_then(Quality::of_level);
                smoke = level.ok_or_else(|| format!("--smoke is 0 to 2, not {text:?}"))?;
            }
            "--fly" => fly = parse_number("--fly", &value()?)?,
            "--size" => {
                let text = value()?;
                let sides = text.split_once('x');
                let read = |side: &str| side.parse().ok().filter(|side| (16..=8192).contains(side));
                size_given = true;
                size = sides
                    .and_then(|(wide, tall)| Some((read(wide)?, read(tall)?)))
                    .ok_or_else(|| format!("--size: {text} is not like 1920x1080"))?;
            }
            "--screenshot" => screenshot = Some(value()?.into()),
            // Spelt as the game has it, and an angle it does not take is passed over as there.
            "-SetFOV" => set_fov = None,
            _ if arg.starts_with("-SetFOV=") => set_fov = parse_fov(&arg["-SetFOV=".len()..]),
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            _ if path.is_some() => return Err("only one thing can be shown".to_owned()),
            _ => path = Some(arg.into()),
        }
    }
    // Without a route there is nothing for these to work on.
    if path.is_none()
        && (!hidden.is_empty()
            || !poses.is_empty()
            || !set.is_empty()
            || train.is_some()
            || loco.is_some()
            || consist.is_some()
            || scenario.is_some())
    {
        return Err("no model or route given".to_owned());
    }
    let path = path.unwrap_or_default();
    if loco.is_some() && train.is_none() {
        return Err("--loco needs --train, the model to drive".to_owned());
    }
    Ok(Some(Args {
        path,
        distance,
        set_fov,
        antialiasing,
        ambient_occlusion,
        shadows,
        camera,
        hidden,
        poses,
        set,
        keys,
        clicks,
        number,
        time,
        train,
        speed,
        loco,
        throttle,
        consist,
        scenario,
        resume,
        forward_lighting,
        spawn,
        clock,
        season,
        weather,
        screenshot,
        size,
        size_given,
        gpu_memory,
        passengers,
        smoke,
        textures,
        measure,
        fly,
        view,
        hud,
        panel,
        ui,
        hud_given,
        distance_given,
    }))
}

fn parse_number(option: &str, text: &str) -> Result<f64, String> {
    text.parse()
        .map_err(|_| format!("{option} needs a number, not {text:?}"))
}

/// The number `text` starts with, if it is an angle the game takes.
pub fn parse_fov(text: &str) -> Option<f32> {
    let text = text.trim_start();
    let number = (1..=text.len())
        .rev()
        .filter_map(|end| text.get(..end)?.parse::<f32>().ok())
        .next()?;
    (number > 0.0 && number < 180.0).then_some(number)
}

fn parse_season(text: &str) -> Result<&'static str, String> {
    match text {
        "spring" => Ok("SEASON_SPRING"),
        "summer" => Ok("SEASON_SUMMER"),
        "autumn" => Ok("SEASON_AUTUMN"),
        "winter" => Ok("SEASON_WINTER"),
        _ => Err(format!(
            "--season is spring, summer, autumn or winter, not {text:?}"
        )),
    }
}

/// The weathers the game's menus offer.
fn parse_weather(text: &str) -> Result<&'static str, String> {
    match text {
        "clear" => Ok(r"Weather\SL_Clear.xml"),
        "overcast" => Ok(r"Weather\SL_Overcast.xml"),
        "rain" => Ok(r"Weather\SL_Raining.xml"),
        "storm" => Ok(r"Weather\SL_Stormy.xml"),
        "cloudy" => Ok(r"Weather\SL_Cloudy.xml"),
        "foggy" => Ok(r"Weather\SL_Foggy.xml"),
        "snow" => Ok(r"Weather\SL_Snowing.xml"),
        _ => Err(format!(
            "--weather is clear, overcast, rain, storm, cloudy, foggy or snow, not {text:?}"
        )),
    }
}

/// `HH:MM` as seconds since midnight.
fn parse_clock(text: &str) -> Result<u32, String> {
    text.split_once(':')
        .and_then(|(h, m)| Some((h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)))
        .filter(|&(h, m)| h < 24 && m < 60)
        .map(|(h, m)| h * 3600 + m * 60)
        .ok_or_else(|| format!("--clock needs HH:MM, not {text:?}"))
}

fn parse_camera(text: &str) -> Result<Camera, String> {
    let numbers: Result<Vec<f64>, _> = text.split(',').map(str::parse).collect();
    match numbers.as_deref() {
        Ok(&[x, y, z, yaw, pitch]) => Ok(Camera {
            position: DVec3::new(x, y, z),
            yaw: yaw.to_radians() as f32,
            pitch: pitch.to_radians() as f32,
            roll: 0.0,
            fov: FOV,
        }),
        _ => Err(format!("--camera needs five numbers, not {text:?}")),
    }
}

/// A view of the whole model from the front right, a little above.
pub fn default_camera(min: [f32; 3], max: [f32; 3]) -> Camera {
    let (min, max) = (
        DVec3::from(min.map(f64::from)),
        DVec3::from(max.map(f64::from)),
    );
    let radius = ((max - min).length() / 2.0).max(0.5);
    let (yaw, pitch) = (-2.2_f32, -0.2_f32);
    let mut camera = Camera {
        position: DVec3::ZERO,
        yaw,
        pitch,
        roll: 0.0,
        fov: FOV,
    };
    let distance = radius / f64::from(FOV / 2.0).sin() * 0.8;
    camera.position = (min + max) / 2.0 - camera.forward().as_dvec3() * distance;
    camera
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Option<Args>, String> {
        parse(line.split(' ').map(str::to_owned))
    }

    #[test]
    fn reads_clicks() {
        let args = parsed("a.GeoPcDx --clicks 640,360@2+0.5;10,20@3")
            .unwrap()
            .unwrap();
        let click = |at, start, hold| ScriptedClick { at, start, hold };
        let wanted = [
            click([640.0, 360.0], 2.0, 0.5),
            click([10.0, 20.0], 3.0, 0.2),
        ];
        assert_eq!(args.clicks, wanted);
        assert!(parsed("a.GeoPcDx --clicks 640@2").is_err());
    }

    #[test]
    fn reads_every_option() {
        let args = parsed(
            "a.GeoPcDx --hide b,c --screenshot d.png --time 2.5 --distance 1.5 --camera 1,2,3,90,0",
        )
        .unwrap()
        .unwrap();
        assert_eq!(args.path, PathBuf::from("a.GeoPcDx"));
        assert_eq!(args.hidden, ["b", "c"]);
        assert_eq!((args.time, args.distance), (2.5, 1500.0));
        assert_eq!(args.screenshot, Some("d.png".into()));
        assert_eq!(args.size, (1280, 720));
        let camera = args.camera.unwrap();
        assert_eq!(camera.position, DVec3::new(1.0, 2.0, 3.0));
        assert!((camera.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn reads_the_antialiasing_level() {
        let level = |line: &str| parsed(line).map(|args| args.unwrap().antialiasing);
        assert_eq!(level("a"), Ok(None));
        assert_eq!(level("a --antialiasing 11"), Ok(Some(11)));
        assert!(level("a --antialiasing 12").is_err());
        assert!(level("a --antialiasing fxaa").is_err());
    }

    #[test]
    fn reads_the_ambient_occlusion_level() {
        let level = |line: &str| parsed(line).map(|args| args.unwrap().ambient_occlusion);
        assert_eq!(level("a"), Ok(None));
        assert_eq!(level("a --ambient-occlusion 3"), Ok(Some(3)));
        assert!(level("a --ambient-occlusion 4").is_err());
        assert!(level("a --ambient-occlusion on").is_err());
    }

    #[test]
    fn reads_the_level_of_the_shadows() {
        let level = |line: &str| parsed(line).map(|args| args.unwrap().shadows);
        assert_eq!(level("a"), Ok(None));
        assert_eq!(level("a --shadows 5"), Ok(Some(5)));
        assert!(level("a --shadows 6").is_err());
    }

    #[test]
    fn reads_the_field_of_view_as_the_game_does() {
        let fov = |line: &str| parsed(line).unwrap().unwrap().set_fov;
        assert_eq!(fov("a"), None);
        assert_eq!(fov("a -SetFOV=90"), Some(90.0));
        assert_eq!(fov("a -SetFOV=62.5deg"), Some(62.5));
        assert_eq!(fov("a -SetFOV=60 -SetFOV=90"), Some(90.0));
        for text in ["", "=", "=wide", "=0", "=-20", "=180", "=inf", "=nan"] {
            assert_eq!(fov(&format!("a -SetFOV{text}")), None, "{text}");
        }
        // The game compares the name letter by letter.
        assert!(parsed("a -setfov=90").is_err());
    }

    #[test]
    fn reads_a_time_of_day() {
        let clock = |line: &str| parsed(line).unwrap().unwrap().clock;
        assert_eq!(clock("a --clock 00:00"), Some(0));
        assert_eq!(clock("a --clock 23:59"), Some(86_340));
        for line in ["a --clock 24:00", "a --clock 12:60", "a --clock 12"] {
            assert!(parsed(line).is_err(), "{line}");
        }
    }

    #[test]
    fn rejects_mistakes() {
        for line in [
            "--hide a",
            "a b",
            "a --what",
            "a --hide",
            "a --time x",
            "a --distance far",
            "a --speed fast",
            "a --loco b.bin",
            "a --camera 1,2",
            "a --view roof",
        ] {
            assert!(parsed(line).is_err(), "{line}");
        }
    }

    #[test]
    fn default_camera_faces_the_model() {
        let camera = default_camera([-1.0, 0.0, -10.0], [1.0, 4.0, 10.0]);
        let to_centre = DVec3::new(0.0, 2.0, 0.0) - camera.position;
        assert!(to_centre.normalize().dot(camera.forward().as_dvec3()) > 0.999);
        assert!(camera.position.x > 0.0 && camera.position.z > 0.0);
    }

    #[test]
    fn reads_how_many_people_there_are() {
        let level = |line: &str| parsed(line).map(|args| args.unwrap().passengers.level());
        assert_eq!(level("a"), Ok(3));
        assert_eq!(level("a --passengers off"), Ok(0));
        assert_eq!(level("a --passengers 1"), Ok(2));
        assert!(level("a --passengers 3").is_err());
        let smoke = |line: &str| parsed(line).map(|args| args.unwrap().smoke.level());
        assert_eq!(smoke("a --smoke 1"), Ok(1));
        assert!(smoke("a --smoke 3").is_err());
        assert!(level("a --passengers all").is_err());
    }

    #[test]
    fn reads_a_weather() {
        let weather = |line: &str| parsed(line).unwrap().unwrap().weather;
        assert_eq!(weather("a --weather rain"), Some(r"Weather\SL_Raining.xml"));
        assert_eq!(weather("a"), None);
        assert!(parsed("a --weather mud").is_err());
    }

    #[test]
    fn reads_a_season() {
        let season = |line: &str| parsed(line).unwrap().unwrap().season;
        assert_eq!(season("a --season winter"), Some("SEASON_WINTER"));
        assert_eq!(season("a"), None);
        assert!(parsed("a --season mud").is_err());
    }
}
