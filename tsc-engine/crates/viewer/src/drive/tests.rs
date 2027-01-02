//! Tests of driving a train: doors, AWS, sounds, the cab mouse, scripts and animations.

use world::VehicleBlueprint;

#[test]
fn the_doors_open_on_the_platform_side() {
    use super::doors::on_right;
    // Facing +Z the right hand is +X.
    let right = glam::Vec3::X;
    assert!(on_right([0.0, 0.0], right, [3.0, 20.0]));
    assert!(!on_right([0.0, 0.0], right, [-3.0, 20.0]));
    // Turned round, the same platform is on the left.
    assert!(!on_right([0.0, 0.0], glam::Vec3::NEG_X, [3.0, 0.0]));
}

#[test]
fn the_aws_warning_brakes_after_3_7_seconds_unless_reset() {
    let mut aws = super::Aws::Warning(super::AWS_TIME);
    for _ in 0..36 {
        aws = aws.step(0.1, false);
    }
    assert!(matches!(aws, super::Aws::Warning(_)));
    aws = aws.step(0.2, false);
    assert_eq!(aws, super::Aws::Braking);
    // The brake stays on until the driver resets.
    assert_eq!(aws.step(1.0, false), super::Aws::Braking);
    assert_eq!(aws.step(0.016, true), super::Aws::Idle);
    let early = super::Aws::Warning(2.0);
    assert_eq!(early.step(0.016, true), super::Aws::Idle);
}

use super::*;
use crate::fleet;

fn assets() -> String {
    world::install_dir().join("Assets").display().to_string()
}

/// A mapper that holds `entries` of button, modifier, button state, action and control.
fn mapper_xml(name: &str, entries: &[[&str; 5]]) -> String {
    let entries: String = entries
        .iter()
        .map(|[button, shift, state, action, control]| {
            format!(
                r#"<iInputMapper-cInputMapEntry><State d:type="sInt32">0</State>
                <Device d:type="cDeltaString">Keyboard</Device>
                <ButtonState d:type="cDeltaString">{state}</ButtonState>
                <Button d:type="cDeltaString">{button}</Button>
                <ShiftButton d:type="cDeltaString">{shift}</ShiftButton>
                <Axis d:type="cDeltaString">NoAxis</Axis>
                <Name d:type="cDeltaString">{action}</Name>
                <Parameter d:type="cDeltaString">{control}</Parameter>
                </iInputMapper-cInputMapEntry>"#
            )
        })
        .collect();
    format!(
        r#"<cBlueprintLoader xmlns:d="http://www.kuju.com/TnT/2003/Delta"><Blueprint>
        <cInputMapperBlueprint><RemapperName d:type="cDeltaString">{name}</RemapperName>
        <Map>{entries}</Map></cInputMapperBlueprint></Blueprint></cBlueprintLoader>"#
    )
}

/// The Class 317 asks for `317_AP`, which is in `Common/InputMappers/317.bin`.
#[test]
fn a_mapper_is_found_by_the_name_inside_it() {
    let root = std::env::temp_dir().join(format!("viewer-mapper-{}", std::process::id()));
    let write = |path: &str, name: &str, control: &str| {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let entry = ["Key_A", "NoShift", "ButtonDown", "ToggleControl", control];
        std::fs::write(file, mapper_xml(name, &[entry])).unwrap();
    };
    write("Maker/Pack/Common/InputMappers/unit.bin", "Unit", "unit");
    // In a folder of any name, however deep.
    write("Maker/Pack/a/b/c/d/e/f/g/h/Unit keys.bin", "Loose", "loose");
    // Another provider's, which is in use or not.
    write("alpha/Used/m.bin", "Shared", "alpha");
    write("Beta/Used/n/m.bin", "Shared", "beta");
    write("Aaa/Unused/m.bin", "Shared", "unused");
    write("Aaa/Unused/PreLoad/m.bin", "Ready", "ready");
    write("Kuju/RailSimulatorCore/x/m.bin", "Default_Expert", "core");
    // With the language behind the name.
    write("Beta/Used/n/o.bin", "Both", "any");
    write("Beta/Used/n/p.bin", "Both_en", "english");
    // The first blueprint of a later pack wins.
    write("alpha/Used/n.bin", "Quirk", "alpha");
    write("Beta/Used/a.bin", "Quirk", "beta");

    let library = Library::new(&root);
    library.use_pack_of(&root.join("Maker/Pack/Liveries/Blue/unit_cab.bin"));
    library.use_pack("Beta", "used");
    library.use_pack("Alpha", "Used");
    let find = |name: &str| {
        let names = [String::new(), String::new(), name.to_owned()];
        find_mapper(&library, &names, &mut HashMap::new())
            .map(|mapper| mapper.entries[0].control.clone())
    };
    let names = [
        "Unit", "Loose", "Shared", "Ready", "", "Both", "Quirk", "unit", "Missing",
    ];
    let found = names.map(find);
    std::fs::remove_dir_all(&root).unwrap();
    let expected = [
        Some("unit"),
        Some("loose"),
        Some("alpha"),
        Some("ready"),
        Some("core"),
        Some("english"),
        Some("beta"),
        // The case of the name counts, and the file's name does not.
        None,
        None,
    ];
    assert_eq!(found.each_ref().map(Option::as_deref), expected);
}

/// A button that springs back does so with the entry for the modifiers held.
#[test]
fn letting_go_of_a_key_counts_the_modifiers() {
    let xml = mapper_xml(
        "Unit",
        &[
            ["Key_P", "NoShift", "ButtonUp", "DecreaseControlStart", "Up"],
            ["Key_P", "Shift", "ButtonUp", "DecreaseControlStart", "Down"],
            [
                "Key_A",
                "NoShift",
                "ButtonUp",
                "IncreaseControlStop",
                "Lever",
            ],
        ],
    );
    let mapper = InputMapper::read(xml.as_bytes()).unwrap();
    let shift = Modifiers {
        shift: true,
        control: false,
    };
    let acts = |button, modifiers| -> Vec<_> {
        super::input::acting(&mapper, button, modifiers, false)
            .map(|entry| entry.control.as_str())
            .collect()
    };
    assert_eq!(acts("Key_P", Modifiers::default()), ["Up"]);
    assert_eq!(acts("Key_P", shift), ["Down"]);
    // A lever stops moving whatever is held.
    assert_eq!(acts("Key_A", shift), ["Lever"]);
}

/// Drives the Class 166 for a few seconds: its own script has to turn `ThrottleAndBrake`
/// into `Regulator`. `LOCO=file.bin` or `TRAIN=name` (a menu name) try other vehicles, with
/// `SET=Control=1,...` to move levers first and `CONTROLS=1` to print them. Needs the game:
/// The Class 156 sets `InCab` when told the camera came into its cab, and clears it when told
/// it left; its sounds pick cab or outside samples by it.
/// Cab sounds exist only with the camera in that cab, and the bogies count rail joints.
#[test]
#[ignore = "needs the game's files"]
fn the_156_sounds_follow_the_camera() {
    let library = Arc::new(Library::new(assets()));
    let choices = fleet::list(&library, &["Steam"]);
    let choice = choices
        .iter()
        .find(|choice| choice.file.to_string_lossy().contains("Class156Pack01"))
        .expect("no Class 156 installed");
    let train = fleet::open(&library, &choice.file).unwrap();
    let vehicles: Vec<_> = train
        .vehicles
        .iter()
        .map(|vehicle| Vehicle {
            blueprint: vehicle.blueprint.clone(),
            flipped: vehicle.flipped,
            number: None,
            cargo: None,
            disabled: false,
        })
        .collect();
    let mut drive = Drive::open_consist(&library, &vehicles, train.driver, 1.0).unwrap();
    let places = drive.bogie_places().to_vec();
    println!("bogies at {places:?} of {} m", drive.length());
    let end = crate::consist_sound::TrackEnd {
        sound: Some(0),
        joint_distance: 18.0,
        ..Default::default()
    };
    let camera = render::Camera {
        position: glam::DVec3::new(9.0, 3.0, 0.0),
        yaw: 0.0,
        pitch: 0.0,
        roll: 0.0,
        fov: 1.0,
    };
    for frame in 0..1200 {
        let under = crate::audio::Under {
            ends: [end.clone(), end.clone()],
            curvatures: vec![0.0; places.len()],
        };
        drive.set_track(None, under);
        drive.advance(1.0 / 60.0, 0.0);
        // As if it ran at 10 m/s: 200 m in all.
        drive.audio.as_mut().unwrap().feed(0.0, 10.0, &[10.0]);
        let in_cab = frame >= 600;
        drive.listen(&camera, in_cab.then_some((drive.driver(), true)));
        // Forwards and full power, as the driver would: moving the levers, so that the
        // script hears of it.
        let mut levers = drive.controls_mut();
        if frame == 30 {
            levers.set_target("MasterKey", 1.0);
        }
        if frame == 60 {
            levers.set_target("VirtualReverser", 3.0);
            levers.set_target("VirtualBrake", 0.0);
            levers.set_target("DRA", 0.0);
        }
        // The AWS self-test sounds after the reverser leaves off, and brakes unless answered.
        if frame == 150 {
            levers.set_target("MyAWSReset", 1.0);
        }
        if frame == 165 {
            levers.set_target("MyAWSReset", 0.0);
        }
        if frame == 180 {
            levers.set_target("VirtualThrottle", 1.0);
        }
        drop(levers);
        if frame == 1199 {
            let rpm = |index: usize| {
                drive.fleet[index]
                    .object
                    .borrow()
                    .controls
                    .value("AudioRPM")
            };
            println!("AudioRPM front {:?}, rear {:?}", rpm(0), rpm(1));
            assert!(rpm(0).unwrap() > 1000.0, "front {:?}", rpm(0));
            assert!(rpm(1).unwrap() > 1000.0, "rear {:?}", rpm(1));
        }
        if frame == 599 || frame == 1199 {
            let (components, bogies) = drive.audio.as_ref().unwrap().running();
            let cab_sounds = components
                .iter()
                .filter(|(_, name)| name.contains("Cab"))
                .count();
            assert_eq!(cab_sounds > 0, in_cab, "{components:?}");
            println!("in cab {in_cab}: {bogies:?}");
            // Joints 18 m apart: 100 m is about five of them over each of two axles.
            let joints = bogies[0].expect("the first bogie is heard");
            assert!(joints >= 8.0, "{bogies:?}");
        }
    }
}

#[test]
#[ignore = "needs the game's files"]
fn the_156_knows_when_the_camera_is_in_its_cab() {
    let library = Arc::new(Library::new(assets()));
    let choices = fleet::list(&library, &["Steam"]);
    let choice = choices
        .iter()
        .find(|choice| choice.file.to_string_lossy().contains("Class156Pack01"))
        .expect("no Class 156 installed");
    let train = fleet::open(&library, &choice.file).unwrap();
    let vehicles: Vec<_> = train
        .vehicles
        .iter()
        .map(|vehicle| Vehicle {
            blueprint: vehicle.blueprint.clone(),
            flipped: vehicle.flipped,
            number: None,
            cargo: None,
            disabled: false,
        })
        .collect();
    let mut drive = Drive::open_consist(&library, &vehicles, train.driver, 0.0).unwrap();
    let in_cab = |drive: &Drive| drive.controls().value("InCab");
    drive.advance(0.1, 0.0);
    assert_eq!(in_cab(&drive), Some(0.0));
    drive.tell_camera(Some((drive.driver(), true)));
    drive.advance(0.1, 0.0);
    assert_eq!(in_cab(&drive), Some(1.0));
    drive.tell_camera(None);
    drive.advance(0.1, 0.0);
    assert_eq!(in_cab(&drive), Some(0.0));
}

/// Points from the driver's seat of the Class 166 at each of its levers and buttons, then
/// works what is hit. `cargo test -p viewer cab_mouse -- --ignored --nocapture`.
#[test]
#[ignore = "needs the game's files"]
fn cab_mouse_works_the_166() {
    use glam::{Mat4, Vec3};

    let library = Arc::new(Library::new(assets()));
    let loco = format!(
        "{}/Kuju/RailSimulator/RailVehicles/Diesel/Class166/Default/DMOS/class166_dmos.bin",
        assets()
    );
    let mut drive = Drive::open(&library, Path::new(&loco), 0.0).unwrap();
    let model = assets::read_model(&std::fs::read(drive.cab_model().unwrap()).unwrap()).unwrap();
    let mesh = render::PickMesh::new(&model);
    let to_model = |mut node: Option<usize>| {
        let mut matrix = Mat4::IDENTITY;
        while let Some(index) = node {
            matrix = Mat4::from_cols_array(&model.transforms[index].local) * matrix;
            node = model.transforms[index].parent;
        }
        matrix
    };
    let eye = Vec3::from(drive.cab().unwrap().viewpoints[0].offset);
    let blueprint = VehicleBlueprint::read(&std::fs::read(&loco).unwrap()).unwrap();
    let mut hit = std::collections::BTreeSet::new();
    for element in &blueprint.cab_elements {
        // Aim at the corners and middles of the node's triangles until one is in sight.
        let found = model.draws.iter().any(|draw| {
            let Some(node) = draw.transform else {
                return false;
            };
            if model.transforms[node].name != element.node {
                return false;
            }
            let vertices = &model.vertex_buffers[draw.vertex_buffer].vertices;
            let range = draw.first_index as usize..;
            model.indices[range][..draw.index_count as usize]
                .chunks(3)
                .any(|corners| {
                    let middle = corners
                        .iter()
                        .map(|&i| Vec3::from(vertices[(draw.base_vertex + i) as usize].position))
                        .sum::<Vec3>()
                        / 3.0;
                    let target = to_model(draw.transform).transform_point3(middle);
                    let direction = (target - eye).normalize();
                    mesh.pick(eye, direction, 50.0, to_model) == Some(element.node.as_str())
                })
        });
        println!(
            "{:16} {:20} {:?} {:?} {}",
            element.node,
            element.control,
            element.movement,
            element.difficulty,
            if found { "in sight" } else { "NOT HIT" }
        );
        if found {
            hit.insert(element.node.clone());
        }
    }
    assert!(hit.contains("throttle_brake") && hit.contains("reverser") && hit.contains("horn"));

    drive.advance(0.05, 0.0);
    let value = |drive: &Drive, name: &str| drive.controls().value(name).unwrap();
    // Pull the combined lever back (towards power), a little at a time.
    let start = value(&drive, "ThrottleAndBrake");
    assert!(drive.cab_press(Some("throttle_brake"), [0.5, 0.5]));
    assert!(drive.cab_grabbed());
    for step in 1..=12 {
        drive.cab_drag([0.5, 0.5 - 0.0006 * step.min(11) as f32]);
        drive.advance(0.05, 0.0);
    }
    let dragged = value(&drive, "ThrottleAndBrake");
    drive.cab_release();
    for _ in 0..60 {
        drive.advance(0.05, 0.0);
    }
    let settled = value(&drive, "ThrottleAndBrake");
    println!("lever {start} -> {dragged} -> {settled}");
    assert!(dragged != start, "the drag did nothing");
    assert!(settled != start, "it went back");
    assert!(settled != dragged, "it did not settle in a notch");
    println!(
        "tooltip: {:?}",
        drive.cab_hover("throttle_brake").expect("no tooltip")
    );

    // Held buttons rise while held and spring back.
    assert!(drive.cab_press(Some("aws_reset"), [0.5, 0.5]));
    for _ in 0..30 {
        drive.advance(0.05, 0.0);
    }
    assert_eq!(value(&drive, "AWSReset"), 1.0);
    drive.cab_release();
    for _ in 0..30 {
        drive.advance(0.05, 0.0);
    }
    assert_eq!(value(&drive, "AWSReset"), 0.0);
}

/// `cargo test -p viewer scripts_drive -- --ignored --nocapture`.
#[test]
#[ignore = "needs the game's files"]
fn scripts_drive_the_train() {
    let library = Arc::new(Library::new(assets()));
    let default = format!(
        "{}/Kuju/RailSimulator/RailVehicles/Diesel/Class166/Default/DMOS/class166_dmos.bin",
        assets()
    );
    let mut drive = if let Ok(wanted) = std::env::var("TRAIN") {
        let choices = fleet::list(&library, &["Steam"]);
        let choice = choices
            .iter()
            .find(|choice| choice.name.contains(&wanted))
            .expect("no such train");
        println!("{}", choice.name);
        let train = fleet::open(&library, &choice.file).unwrap();
        let vehicles: Vec<_> = train
            .vehicles
            .iter()
            .map(|vehicle| Vehicle {
                blueprint: vehicle.blueprint.clone(),
                flipped: vehicle.flipped,
                number: None,
                cargo: None,
                disabled: false,
            })
            .collect();
        Drive::open_consist(&library, &vehicles, train.driver, 0.0).unwrap()
    } else {
        let loco = std::env::var("LOCO").unwrap_or(default);
        Drive::open(&library, Path::new(&loco), 0.0).unwrap()
    };
    assert!(drive.scripted, "the driven vehicle has no script");
    for name in std::env::var("SET").unwrap_or_default().split(',') {
        if let Some((name, value)) = name.split_once('=') {
            drive
                .controls_mut()
                .set_target(name, value.parse().unwrap());
        }
    }
    if std::env::var("NOKEY").is_err() {
        drive.key(KeyCode::KeyA, Modifiers::default());
    }
    for frame in 0..1800 {
        // KEYS=frame:Q,frame:-Q,...: a letter key goes down, or up with a `-`.
        for item in std::env::var("KEYS").unwrap_or_default().split(',') {
            if let Some((at, key)) = item.split_once(':')
                && at.parse() == Ok(frame)
            {
                let (up, letter) = key.strip_prefix('-').map_or((false, key), |k| (true, k));
                let code = match letter {
                    "A" => KeyCode::KeyA,
                    "D" => KeyCode::KeyD,
                    "E" => KeyCode::KeyE,
                    "Q" => KeyCode::KeyQ,
                    "R" => KeyCode::KeyR,
                    _ => panic!("KEYS: unknown key {letter}"),
                };
                if up {
                    drive.key_up(code, Modifiers::default());
                } else {
                    drive.key(code, Modifiers::default());
                }
            }
        }
        drive.advance(1.0 / 30.0, 0.0);
        if std::env::var("LEVER").is_ok() && frame < 6 {
            let controls = drive.controls();
            println!(
                "frame {frame}: value {:?} target {:?}",
                controls.value("ThrottleAndBrake"),
                controls.target("ThrottleAndBrake")
            );
        }
        if frame
            == std::env::var("HOLD")
                .ok()
                .and_then(|h| h.parse().ok())
                .unwrap_or(60)
        {
            drive.key_up(KeyCode::KeyA, Modifiers::default());
        }
        if frame % 300 == 0
            || frame < 40 && frame % 5 == 0
            || std::env::var("DENSE").is_ok() && frame % 20 == 0 && frame < 400
        {
            println!("{frame:5} {}", drive.status());
            if std::env::var("CONTROLS").is_ok() {
                let controls = drive.controls();
                let list: Vec<_> = controls
                    .names()
                    .filter_map(|name| Some(format!("{name}={:.2}", controls.value(name)?)))
                    .collect();
                println!("      {}", list.join(" "));
            }
        }
    }
    if std::env::var("CONTROLS").is_ok() {
        let mut driven: Vec<_> = drive
            .vehicle
            .borrow()
            .driven_by_script
            .iter()
            .cloned()
            .collect();
        driven.sort();
        println!("controls the script wrote: {}", driven.join(" "));
    }
    if std::env::var("TRAIN").is_err() {
        let regulator = drive.controls().value("Regulator").unwrap_or(0.0);
        assert!(regulator > 0.9, "the script left Regulator at {regulator}");
    }
}

/// The Class 375 opens its left doors when the control goes to 1, shows its lamps by the
/// headlight switch and moves its cab needles; needs the game's files.
#[test]
#[ignore = "needs the game's files"]
fn animations_follow_controls() {
    let library = Arc::new(Library::new(assets()));
    let blueprint = format!(
        "{}/DTG/Class375Pack01/RailVehicles/Electric/Class375/SE-Grey-8/Class375_DMOC.bin",
        assets()
    );
    let mut drive = Drive::open(&library, Path::new(&blueprint), 0.0).unwrap();
    drive.advance(1.0 / 30.0, 0.0);
    let first = drive.take_updates();
    let (_, _, start) = first.iter().find(|(_, vehicle, _)| *vehicle == 0).unwrap();
    println!(
        "at the start: {} poses, {} shown",
        start.poses.len(),
        start.shown.len()
    );
    for (name, _) in &start.shown {
        println!("  node {name}");
    }
    drive.controls_mut().set_value("DoorsOpenCloseLeft", 1.0);
    let mut moved = Vec::new();
    for _ in 0..90 {
        drive.advance(1.0 / 30.0, 0.0);
        for (_, _, update) in drive.take_updates() {
            moved.extend(
                update
                    .poses
                    .into_iter()
                    .map(|pose| (pose.node, pose.translation)),
            );
        }
    }
    let door = moved
        .iter()
        .filter(|(node, _)| node.starts_with("door"))
        .count();
    println!(
        "{} poses after the doors opened, {door} on door nodes",
        moved.len()
    );
    assert!(door > 0, "no door node moved");
    let last = moved
        .iter()
        .rev()
        .find(|(node, _)| node.starts_with("door"))
        .unwrap();
    println!("last door pose: {last:?}");
}

/// The Class 375's bogies name wheel nodes, which turn with the distance run; needs the
/// game's files.
#[test]
#[ignore = "needs the game's files"]
fn wheels_follow_distance() {
    let library = Arc::new(Library::new(assets()));
    let blueprint = format!(
        "{}/DTG/Class375Pack01/RailVehicles/Electric/Class375/SE-Grey-8/Class375_DMOC.bin",
        assets()
    );
    let bytes = std::fs::read(&blueprint).unwrap();
    let vehicle = VehicleBlueprint::read(&bytes).unwrap();
    let wheels = wheels_of(&library, &vehicle);
    println!("{wheels:?}");
    assert!(wheels.len() >= 4, "{wheels:?}");
    let (node, radius) = wheels[0].clone();
    let mut object = VehicleObject::new(ControlSet::new(vehicle.controls.clone()));
    let mut animator = Animator::new(&library, &vehicle.animations, wheels, &mut object);
    let update = animator.step(
        0.1,
        std::f32::consts::PI as f64 * f64::from(radius),
        false,
        LEVEL,
        &mut object,
    );
    let spin = update.spins.iter().find(|(n, _)| *n == node).unwrap().1;
    assert!((spin - std::f32::consts::PI).abs() < 1e-3, "{spin}");
}

/// All the AP Class 317's cars have the engine, but only the MSO has powered bogies; needs the
/// game's files.
#[test]
#[ignore = "needs the game's files"]
fn only_the_motor_car_of_a_class_317_pulls() {
    let library = Library::new(assets());
    let pulls = |file: &str| {
        let path = format!(
            "{}/AP/Class317Pack01/RailVehicles/Class317_1/Liveries/WAGN/{file}.bin",
            assets()
        );
        let (car, ..) = open_car(&library, path.as_ref()).unwrap();
        (car.engine.is_some(), car.powered)
    };
    assert_eq!(pulls("DTSO/Class317_DTSOA"), (true, false));
    assert_eq!(pulls("MSO/Class317_MSO"), (true, true));
    assert_eq!(pulls("TCO/Class317_TCO"), (true, false));
    assert_eq!(pulls("DTSO/Class317_DTSOB"), (true, false));
}

/// Pulls away, brakes to a stand and waits, with the couplings the vehicles really have.
#[test]
#[ignore = "needs the game's files"]
fn hauled_trains_run_smoothly_on_their_couplers() {
    for name in [
        "OxfoPadd/Class 47 TTA Rake",
        "OxfoPadd/HST FGW",
        "NewcYork/Class 37 PCA Rake",
        "NewcYork/Class 37 4 Blue Mk2s",
    ] {
        let assets = PathBuf::from(assets());
        let library = Arc::new(Library::new(&assets));
        let file = assets.join(format!("Kuju/RailSimulator/PreLoad/{name}.bin"));
        let train = fleet::open(&library, &file).unwrap();
        let vehicles: Vec<_> = train
            .vehicles
            .iter()
            .map(|vehicle| Vehicle {
                blueprint: vehicle.blueprint.clone(),
                flipped: vehicle.flipped,
                number: None,
                cargo: None,
                disabled: false,
            })
            .collect();
        let mut consist = Drive::open_consist(&library, &vehicles, train.driver, 0.0)
            .unwrap()
            .consist;
        let closed = consist.gaps().to_vec();
        let mut levers = Controls {
            reverser: 1.0,
            ..Controls::default()
        };
        // How far any gap moves in a frame, at most, over the last ten seconds of a phase.
        let mut run = |levers: Controls, hand: f32, seconds: usize| {
            for car in 0..consist.cars.len() {
                consist.set_hand_brake(car, hand);
            }
            let mut most = 0.0f64;
            for frame in 0..seconds * 60 {
                let before = consist.gaps().to_vec();
                consist.advance(1.0 / 60.0, levers, 0.0);
                if frame >= (seconds - 10) * 60 {
                    for (now, before) in consist.gaps().iter().zip(before) {
                        most = most.max((now - before).abs());
                    }
                }
            }
            (consist.speed(), consist.gaps().to_vec(), most)
        };
        let (speed, gaps, _) = run(levers, 0.0, 10);
        assert_eq!((speed, &gaps), (0.0, &closed), "{name}: creeps");
        levers.throttle = 1.0;
        let (speed, gaps, most) = run(levers, 0.0, 60);
        println!("{name}: {speed:.2} m/s, gaps {gaps:.3?}, moving {most:.6} m a frame");
        assert!(speed > 1.0, "{name}: {speed}");
        assert!(most < 1e-3, "{name}: {most}");
        levers.throttle = 0.0;
        levers.brake = 1.0;
        let (speed, gaps, most) = run(levers, 1.0, 240);
        println!("{name}: {speed:.2} m/s, gaps {gaps:.3?}, moving {most:.6} m a frame");
        assert_eq!((speed, most), (0.0, 0.0), "{name}: does not stay put");
    }
}

#[test]
fn a_vacuum_brake_works_in_psi_with_the_rates_as_written() {
    let blueprint = world::AirBrakeBlueprint {
        is_vacuum: true,
        max_release_rate: 2.0,
        max_application_rate: 5.0,
        max_cylinder_pressure: 21.0,
        max_system_pressure: 21.0,
        control: Some(world::BrakeControlBlueprint {
            full_service_pressure_drop: 10.0,
            ..Default::default()
        }),
        ..Default::default()
    };
    let gear = super::brakes::brake_gear(None, Some(&blueprint), None, true).unwrap();
    let data = gear.vacuum.as_ref().unwrap().data;
    assert!((data.max_cylinder_pressure - 10.314).abs() < 0.001);
    assert_eq!(
        (data.max_release_rate, data.max_application_rate),
        (2.0, 5.0)
    );
    let valve = gear.valve.unwrap();
    assert!((valve.handle.max_usable - 10.314).abs() < 0.001);
    assert!((valve.rates.application - 2.4558).abs() < 0.001);
    assert_eq!(valve.handle.control.full_service_drop, 10.0);
}

#[test]
fn a_brake_is_worked_by_the_control_its_blueprint_names() {
    let blueprint = world::AirBrakeBlueprint {
        max_system_pressure: 70.0,
        control: Some(world::BrakeControlBlueprint {
            cab_control: "HiddenBrake".to_owned(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let control = |valves| {
        let gear = super::brakes::brake_gear(Some(&blueprint), None, None, valves).unwrap();
        gear.control
    };
    assert_eq!(control(true).as_deref(), Some("HiddenBrake"));
    assert_eq!(control(false), None);
}

#[test]
fn the_brake_in_hand_is_named_by_the_cab_lever_not_the_valve() {
    let setting = |name: &str, notches: &[(&str, f32)]| {
        let mut setting = controls::Setting::new(name, -1.0, 1.0, 0.0);
        setting.identifiers = notches.iter().map(|&(n, at)| (n.to_owned(), at)).collect();
        setting
    };
    let cab = [
        ("Release", -1.0),
        ("Release", -0.1),
        ("Hold", 0.0),
        ("Hold", 0.1),
        ("Apply", 0.9),
        ("Emergency", 1.1),
    ];
    let valve = [
        ("Release", 0.0),
        ("GraduatedSelfLap", 0.0001),
        ("FullService", 0.9),
        ("Emergency", 1.0),
    ];
    let state = |lever: f32, valve_at: f32| {
        let mut set = ControlSet::new(vec![
            setting("VirtualBrake", &cab),
            setting("TrainBrakeControl", &valve),
        ]);
        set.set_value("VirtualBrake", lever);
        set.set_value("TrainBrakeControl", valve_at);
        super::board::brake_in_hand_state(&set, "TrainBrakeControl")
    };
    // The driver on Hold, while the valve is already moving on its own notches.
    assert_eq!(state(0.0, 0.5), Some(3));
    assert_eq!(state(0.95, 0.9), Some(17));
    assert_eq!(state(-0.5, 0.0), Some(11));

    // Without a cab lever the valve's control answers, as before.
    let mut set = ControlSet::new(vec![setting("TrainBrakeControl", &valve)]);
    set.set_value("TrainBrakeControl", 0.5);
    assert_eq!(
        super::board::brake_in_hand_state(&set, "TrainBrakeControl"),
        Some(16)
    );
}

#[test]
fn the_emergency_brake_moves_the_control_of_the_train_brake() {
    let setting = |name: &str, notches: &[(&str, f32)]| {
        let mut setting = controls::Setting::new(name, 0.0, 1.0, 0.0);
        let notches = notches.iter();
        setting.identifiers = notches.map(|&(name, at)| (name.to_owned(), at)).collect();
        setting
    };
    let mut set = ControlSet::new(vec![
        setting("TrainBrakeControl", &[("Fill", 0.0), ("Middle", 0.5)]),
        setting("HiddenBrake", &[("Release", 0.0), ("Emergency", 1.0)]),
    ]);
    set.set_value("TrainBrakeControl", 0.5);
    super::brakes::brake_hardest(&mut set, "HiddenBrake");
    assert_eq!(set.value("HiddenBrake"), Some(1.0));
    assert_eq!(set.value("TrainBrakeControl"), Some(0.5));

    // The combined lever goes to the notch the brake's control has, not to one of its own.
    let combined = [("Apply", 0.0), ("Throttle", 0.5)];
    let brake = |notch| {
        let mut set = ControlSet::new(vec![
            setting("HiddenBrake", &[("Release", 0.0), (notch, 0.6)]),
            setting("CombinedThrottleBrake", &combined),
        ]);
        set.set_value("CombinedThrottleBrake", 0.75);
        super::brakes::brake_hardest(&mut set, "HiddenBrake");
        (set.value("HiddenBrake"), set.value("CombinedThrottleBrake"))
    };
    assert_eq!(brake("Apply"), (Some(1.0), Some(0.5)));
    assert_eq!(brake("Emergency"), (Some(1.0), Some(0.75)));
}

#[test]
fn a_reset_after_an_emergency_stop_releases_the_control_of_the_train_brake() {
    let mut combined = controls::Setting::new("CombinedThrottleBrake", 0.0, 1.0, 0.0);
    combined.identifiers = vec![("Apply".to_owned(), 0.0), ("Throttle".to_owned(), 0.5)];
    let set = |settings| {
        let mut set = ControlSet::new(settings);
        for name in ["HiddenBrake", "CombinedThrottleBrake", "Regulator"] {
            set.set_value(name, 0.7);
        }
        set
    };
    let plain = |name| controls::Setting::new(name, 0.0, 1.0, 0.0);

    let mut with_combined = set(vec![plain("HiddenBrake"), combined]);
    super::brakes::reset_after_stop(&mut with_combined, None);
    assert_eq!(with_combined.value("CombinedThrottleBrake"), Some(0.7));
    super::brakes::reset_after_stop(&mut with_combined, Some("HiddenBrake"));
    assert_eq!(with_combined.value("HiddenBrake"), Some(0.0));
    assert_eq!(with_combined.value("CombinedThrottleBrake"), Some(1.0));

    let mut without = set(vec![plain("HiddenBrake"), plain("Regulator")]);
    super::brakes::reset_after_stop(&mut without, None);
    assert_eq!(without.value("HiddenBrake"), Some(0.7));
    assert_eq!(without.value("Regulator"), Some(0.0));
}

/// Needs the game's files.
#[test]
#[ignore = "needs the game's files"]
fn a_156_headlight_has_a_place_of_its_own() {
    let library = Arc::new(Library::new(assets()));
    let path = format!(
        "{}/AP/Class156Pack01/RailVehicles/Diesel/Liveries/SR_Salt/156_DMSA.bin",
        assets()
    );
    let mut drive = Drive::open(&library, path.as_ref(), 0.0).unwrap();
    let mut origin = NearOrigin::default();
    origin.follow([5000.0, 3000.0]);
    drive.set_origin(origin);
    drive.set_place(None, 0, DVec3::new(5000.0, 50.0, 3000.0), Mat3::IDENTITY);
    let place = |child: &str| {
        let mut object = drive.vehicle.borrow_mut();
        let answer = script::Object::call(&mut *object, child, "getNearPosition", &[]);
        let place = answer?.ok()?;
        Some(place.iter().filter_map(Value::to_num).collect::<Vec<_>>())
    };
    assert_eq!(place(""), Some(vec![904.0, 50.0, 952.0]));
    // Its blueprint puts it at -0.93, 1.54, 11.26, and the driver's figure at the origin.
    let light = place("HL_D").unwrap();
    let expected = [903.071, 51.535, 963.256];
    let near = light
        .iter()
        .zip(expected)
        .all(|(a, b)| (a - b).abs() < 0.01);
    assert!(near, "{light:?}");
    assert_eq!(place("Driver"), place(""));
    assert_eq!(place("hl_d"), None);
    assert_eq!(place("No such child"), None);
}

/// A train's scripts see the time, season and weather from `Initialise`: the drive's scenario
/// is made with those of the moment the train is placed, before its scripts load.
#[test]
fn scripts_see_time_season_and_weather_in_initialise() {
    let opening = Opening {
        time_of_day: 9.5 * 3600.0,
        season: 3,
        weather: environment::Conditions {
            precipitation_type: 2,
            ..Default::default()
        },
    };
    let mut host = ScriptHost::new(scenario_at(opening), |_| None);
    let src = b"function Initialise()
        t = SysCall('ScenarioManager:GetTimeOfDay')
        s = SysCall('ScenarioManager:GetSeason')
        p = SysCall('WeatherController:GetCurrentPrecipitationType')
    end";
    let id = host.load("s.lua", src, ScriptKind::Scenario, None).unwrap();
    assert_eq!(host.global(id, "t").to_num(), Some(34_200.0));
    assert_eq!(host.global(id, "s").to_num(), Some(3.0));
    assert_eq!(host.global(id, "p").to_num(), Some(2.0));
}

/// Walks from one end of a Class 156 to the other and drives off:
/// `cargo test -p viewer changing_ends -- --ignored --nocapture`.
#[test]
#[ignore = "needs the game's files"]
fn changing_ends_turns_the_156_round() {
    let library = Arc::new(Library::new(assets()));
    let choices = fleet::list(&library, &["Steam"]);
    let is_156 = |choice: &&fleet::Choice| choice.file.to_string_lossy().contains("Class156Pack01");
    let choice = choices.iter().find(is_156).expect("no Class 156 installed");
    let train = fleet::open(&library, &choice.file).unwrap();
    let vehicles: Vec<_> = (train.vehicles.iter())
        .map(|vehicle| Vehicle {
            blueprint: vehicle.blueprint.clone(),
            flipped: vehicle.flipped,
            number: None,
            cargo: None,
            disabled: false,
        })
        .collect();
    let mut drive = Drive::open_consist(&library, &vehicles, train.driver, 0.0).unwrap();
    drive.advance(0.1, 0.0);
    let (first, turned) = (drive.seat(), drive.driver_turned());
    assert!(drive.can_change_cab());
    assert!(drive.change_cab(1));
    println!("{first:?} -> {:?}", drive.seat());
    assert_ne!(drive.seat(), first);
    assert_ne!(drive.driver_turned(), turned);
    // The old cab is looked from until the new one is loaded.
    assert_eq!(drive.seen_cab(), first);
    assert_ne!(drive.wanted_number(), 0);
    drive.cab_loaded();
    assert_eq!(drive.seen_cab(), drive.seat());
    let keys = |drive: &Drive| -> Vec<bool> {
        let units = drive.fleet.iter();
        units.map(|u| u.object.borrow().state.has_key).collect()
    };
    assert_eq!(keys(&drive).iter().filter(|&&key| key).count(), 1);
    assert!(keys(&drive)[drive.driver()]);
    assert!(drive.cab_model().is_some() && drive.cab().is_some());
    // Round to where it began.
    assert!(drive.change_cab(1));
    assert_eq!(drive.seat(), first);
}
