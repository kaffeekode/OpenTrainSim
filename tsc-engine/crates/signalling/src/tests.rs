//! Hand-made signals on hand-made track.

use std::sync::Arc;

use assets::Animation;
use script::ScenarioState;
use world::{Connection, End, Guid, NearOrigin, Network, Node, Ribbon, TrackFollower, TrackGraph};

use crate::{Link, Output, Part, Place, Restrictive, Setup, Signalling, Train};

mod deliver;
mod pass;
mod points;

/// Keeps what it hears, passes message 20 on, answers a 21 with a 22.
const SCRIPT: &str = r#"
    heard = ""
    passes = ""
    state = 0
    function Initialise() Call("BeginUpdate") end
    function Update(time) updates = (updates or 0) + 1 Call("EndUpdate") end
    function GetSignalState() return state end
    function OnSignalMessage(message, argument, direction, link)
        heard = heard .. message .. "/" .. argument .. "/" .. direction .. "/" .. link .. " "
        if message == 20 then
            Call("SendSignalMessage", 20, argument, -direction, 1, link)
        end
        if message == 21 then
            found, ended = Call("SendSignalMessage", 22, "back", direction, 1, 0)
        end
        if message == 30 then state = 2 end
    end
    function OnConsistPass(prevFront, prevBack, front, back, link)
        passes = passes .. prevFront .. "," .. prevBack .. "," .. front .. "," .. back .. " "
        Call("SendConsistMessage", 15, "hello")
    end
"#;

fn ribbon(id: u64) -> Ribbon {
    Ribbon {
        id: Guid([id, 0]),
        length: 1000.0,
        heights: Vec::new(),
        properties: Vec::new(),
        curves: Vec::new(),
        superelevated: false,
        one_way: None,
        edits: 0,
    }
}

fn graph() -> TrackGraph {
    let connection = |id, end| Connection {
        ribbon: Guid([id, 0]),
        end,
    };
    TrackGraph::new(&Network {
        ribbons: vec![ribbon(1), ribbon(2)],
        nodes: vec![Node {
            connections: vec![connection(1, End::Finish), connection(2, End::Start)],
            junction: None,
        }],
        junctions: Vec::new(),
    })
}

fn place(ribbon: u64, at: f32) -> TrackFollower {
    TrackFollower {
        ribbon: Guid([ribbon, 0]),
        at,
        forward: true,
    }
}

/// A part with a model.
fn part(id: &[usize], name: &str) -> Part {
    Part {
        id: id.to_vec(),
        name: name.to_owned(),
        model: true,
        ..Part::default()
    }
}

fn sound(id: &[usize], name: &str) -> Part {
    Part {
        model: false,
        sound: true,
        ..part(id, name)
    }
}

fn signal(links: &[Place]) -> Setup {
    Setup {
        parts: [part(&[], ""), part(&[0], "Head")].into(),
        id: "s".to_owned(),
        links: links
            .iter()
            .map(|&place| Link {
                place: Some(place),
                ..Link::default()
            })
            .collect(),
        stopping: true,
        script: Some("Signal.lua".to_owned()),
        ..Setup::default()
    }
}

/// Signals at 100, 500 and (on the second ribbon) 100, all for trains going forwards.
fn three() -> Signalling {
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |p| {
        (p == "Signal.lua").then(|| SCRIPT.as_bytes().to_vec())
    });
    signals.load(vec![
        signal(&[place(1, 100.0), place(1, 110.0)]),
        signal(&[place(1, 500.0)]),
        signal(&[place(2, 100.0)]),
    ]);
    signals
}

fn started() -> Signalling {
    let mut signals = three();
    signals.start(&[]);
    signals
}

fn heard(signals: &Signalling, signal: usize) -> String {
    signals.global(signal, "heard").to_display()
}

/// Runs a line of code as signal `signal`.
fn tell(signals: &mut Signalling, signal: usize, code: &str) {
    let chunk = signals.lua.load(code.as_bytes(), "=test").unwrap();
    let globals = signals.shared.data.borrow().signals[signal].globals.clone();
    let outer = std::mem::replace(&mut signals.lua.globals, globals);
    signals.shared.current.set(signal);
    signals.lua.call(chunk, vec![]).unwrap();
    signals.lua.globals = outer;
}

#[test]
fn every_signal_is_reset_when_loaded() {
    let mut signals = started();
    assert_eq!(heard(&signals, 2), "0//1/0 ");
    signals.frame(0.1);
    signals.frame(0.1);
    assert_eq!(signals.global(1, "updates").to_display(), "1");
    assert_eq!(signals.take_log(), Vec::<String>::new());
}

#[test]
fn messages_go_to_the_next_link_and_back_again() {
    let mut signals = started();
    // Passed on by each signal until the track ends; the first hears its own link 1 first.
    tell(
        &mut signals,
        0,
        "Call('SendSignalMessage', 20, 'a', 1, 1, 0)",
    );
    assert_eq!(heard(&signals, 0), "0//1/0 20/a/-1/1 ");
    assert_eq!(heard(&signals, 1), "0//1/0 20/a/-1/0 ");
    assert_eq!(heard(&signals, 2), "0//1/0 20/a/-1/0 ");
    // A reply reaches the sender while it is still sending.
    tell(
        &mut signals,
        1,
        "found, ended = Call('SendSignalMessage', 21, '', 1, 1, 0)",
    );
    assert_eq!(heard(&signals, 1), "0//1/0 20/a/-1/0 22/back/1/0 ");
    // Nothing behind the first faces its way: the track runs out.
    tell(
        &mut signals,
        0,
        "found, ended = Call('SendSignalMessage', 5, '', -1, 1, 0)",
    );
    assert_eq!(signals.global(0, "found").to_display(), "0");
    assert_eq!(signals.global(0, "ended").to_display(), "1");
}

#[test]
fn the_next_state_is_asked_of_link_0() {
    let mut signals = started();
    tell(&mut signals, 2, "state = 1");
    tell(&mut signals, 1, "function GetSignalState() return -1 end");
    tell(
        &mut signals,
        0,
        "next = Call('GetNextSignalState', '', 1, 1, 0)\n\
         own = Call('GetConnectedLink', '10', 1, 0)",
    );
    assert_eq!(signals.global(0, "next").to_display(), "1");
    assert_eq!(signals.global(0, "own").to_display(), "1");
    assert_eq!(
        signals.restrictive_ahead(place(1, 0.0), 2000.0),
        [Restrictive {
            distance: 1100.0,
            state: 1,
            map_pro_state: -1
        }]
    );
}

#[test]
fn a_passing_train_is_told_twice_over() {
    let mut signals = started();
    let train = |at| Train {
        front: place(1, at),
        length: 60.0,
        trail: &[],
        speed: 10.0,
        class: 3,
    };
    // The first sight of a link is only remembered.
    signals.pass_train(0, &train(90.0));
    assert_eq!(signals.global(0, "passes").to_display(), "");
    signals.pass_train(0, &train(105.0));
    // Link 1 is still ahead of the front, link 0 just behind it.
    assert_eq!(
        signals.global(0, "passes").to_display(),
        "20,80,5,65 10,70,-5,55 "
    );
    assert!(signals.take_outputs().contains(&Output::Consist {
        message: 15,
        argument: b"hello".to_vec()
    }));
}

#[test]
fn a_train_put_down_takes_up_its_blocks() {
    let mut signals = three();
    // Facing back towards the train: protects the line into where it stands.
    signals.load(vec![signal(&[Place {
        forward: false,
        ..place(1, 700.0)
    }])]);
    signals.start(&[Train {
        front: place(1, 520.0),
        length: 60.0,
        trail: &[],
        speed: 0.0,
        class: 3,
    }]);
    // Ahead of the train and facing back at it.
    assert_eq!(heard(&signals, 3), "10//1/0 0//1/0 1//1/0 ");
    // Under the train: told from both ends, and not to pass it on.
    assert_eq!(
        heard(&signals, 1),
        "10/DoNotForward/1/0 0//1/0 1/DoNotForward/1/0 3/DoNotForward/-1/0 "
    );
    // Behind, the nearest link protects the way in; beyond, the next one is prepared.
    assert_eq!(heard(&signals, 0), "10//1/1 0//1/0 1//1/1 ");
    assert_eq!(heard(&signals, 2), "0//1/0 3//-1/0 ");
}

#[test]
fn trains_are_told_apart() {
    let mut signals = started();
    let train = |at| Train {
        front: place(1, at),
        length: 60.0,
        trail: &[],
        speed: 10.0,
        class: 3,
    };
    // Another train at the signal is not the first one having jumped there.
    signals.pass_train(0, &train(90.0));
    signals.pass_train(1, &train(105.0));
    assert_eq!(signals.global(0, "passes").to_display(), "");
    signals.pass_train(0, &train(90.0));
    assert_eq!(
        signals.global(0, "passes").to_display(),
        "10,70,10,70 20,80,20,80 "
    );
    // One that goes gives up its blocks and is forgotten.
    signals.vacate(1, &train(300.0));
    assert!(heard(&signals, 0).ends_with("11//1/1 "));
    signals.pass_train(1, &train(90.0));
    assert_eq!(
        signals.global(0, "passes").to_display(),
        "10,70,10,70 20,80,20,80 "
    );
    signals.occupy(1, &train(300.0));
    assert!(heard(&signals, 0).ends_with("10//1/1 "));
}

#[test]
fn lamps_and_texts_are_kept_for_drawing() {
    let mut signals = started();
    assert_eq!(signals.take_changed(), Vec::<usize>::new());
    tell(
        &mut signals,
        1,
        "Call('Head:ActivateNode', 'Red', 1) Call('ActivateNode', 'all', 0)\n\
         Call('Head:SetText', '12', 0)",
    );
    assert_eq!(signals.take_changed(), [1]);
    signals.look(1, |look| {
        let nodes: Vec<_> = look.nodes.iter().collect();
        assert_eq!(
            nodes,
            [
                (&(vec![], "all".to_owned()), &false),
                (&(vec![0], "red".to_owned()), &true)
            ]
        );
        assert_eq!(look.texts[&(vec![0], 0)], "12");
    });
}

#[test]
fn a_script_finds_out_which_parts_its_signal_has() {
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |p| {
        (p == "Signal.lua").then(|| SCRIPT.as_bytes().to_vec())
    });
    signals.load(vec![Setup {
        parts: [part(&[], ""), part(&[0], "head"), part(&[0, 0], "aspects")].into(),
        name: "post".to_owned(),
        positions: vec![[1.0, 2.0, 3.0], [1.0, 6.0, 3.0], [1500.0, 7.0, 3.0]],
        ..signal(&[place(1, 100.0)])
    }]);
    tell(
        &mut signals,
        0,
        "x, y, z = Call('aspects:getNearPosition') found = x..','..y..','..z\n\
         none = Call('aspects-led:getNearPosition') == nil\n\
         x, y, z = Call('getNearPosition') own = x..','..y..','..z\n\
         x, y, z = Call('post:getNearPosition') post = x..','..y..','..z\n\
         case = Call('Aspects:getNearPosition') == nil",
    );
    assert_eq!(signals.global(0, "found").to_display(), "1500,7,3");
    assert_eq!(signals.global(0, "own").to_display(), "1,2,3");
    assert_eq!(signals.global(0, "post").to_display(), "1,2,3");
    assert_eq!(signals.global(0, "none").to_display(), "true");
    assert_eq!(signals.global(0, "case").to_display(), "true");
    // Just into the next tile, whose corner is the nearer; then back, but not far enough.
    let mut origin = NearOrigin::default();
    for (camera, expected) in [(1030.0, "476"), (600.0, "476"), (500.0, "1500")] {
        origin.follow([camera, 0.0]);
        signals.set_origin(origin);
        tell(&mut signals, 0, "x = Call('aspects:getNearPosition')");
        assert_eq!(signals.global(0, "x").to_display(), expected, "{camera}");
    }
}

#[test]
fn a_call_reaches_the_first_part_that_answers() {
    let clip = |name: &str| {
        Arc::new(Animation {
            name: name.to_owned(),
            duration: 2.0,
            tracks: Vec::new(),
        })
    };
    let bare = Part {
        model: false,
        ..part(&[0], "arm")
    };
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |p| {
        (p == "Signal.lua").then(|| SCRIPT.as_bytes().to_vec())
    });
    signals.load(vec![Setup {
        parts: [part(&[], ""), bare, part(&[1], "arm"), part(&[2], "arm")].into(),
        // The signal itself has an animation, but not the one asked for.
        animations: vec![
            (vec![], "Other".to_owned(), clip("Other")),
            (vec![1], "Clear".to_owned(), clip("Clear")),
            (vec![2], "Clear".to_owned(), clip("Clear")),
        ],
        ..signal(&[place(1, 100.0)])
    }]);
    tell(
        &mut signals,
        0,
        "left = Call('*:AddTime', 'Clear', 0.5)\n\
         over = Call('*:AddTime', 'Clear', 2)\n\
         own = Call('AddTime', 'Clear', 1) == nil\n\
         Call('arm:ActivateNode', 'lamp', 1)\n\
         Call('Arm:ActivateNode', 'lamp', 1)\n\
         Call('arm:ActivateEntity', 0)",
    );
    assert_eq!(signals.global(0, "left").to_display(), "0");
    assert_eq!(signals.global(0, "over").to_display(), "0.5");
    assert_eq!(signals.global(0, "own").to_display(), "true");
    signals.look(0, |look| {
        let nodes: Vec<_> = look.nodes.keys().cloned().collect();
        assert_eq!(nodes, [(vec![1], "lamp".to_owned())]);
        // Every part can be switched off, so here the first counts.
        assert!(look.inactive.iter().eq([&vec![0]]));
    });
}

#[test]
fn switching_a_part_switches_what_it_holds_with_it() {
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |p| {
        (p == "Signal.lua").then(|| SCRIPT.as_bytes().to_vec())
    });
    let (head, lamp, glow) = (vec![0], vec![0, 0], vec![0, 0, 0]);
    signals.load(vec![Setup {
        parts: [
            part(&[], ""),
            part(&head, "head"),
            part(&lamp, "lamp"),
            part(&glow, "glow"),
            part(&[1], "plate"),
        ]
        .into(),
        ..signal(&[place(1, 100.0)])
    }]);
    let mut off = |code: &str| {
        tell(&mut signals, 0, code);
        let off = signals.look(0, |look| look.inactive.iter().cloned().collect::<Vec<_>>());
        off.unwrap()
    };
    let all = [head.clone(), lamp.clone(), glow.clone()];
    assert_eq!(off("Call('lamp:ActivateEntity', 0)"), all[1..]);
    assert_eq!(off("Call('head:ActivateEntity', 0)"), all);
    // One that was switched off by itself comes back with what holds it.
    assert_eq!(off("Call('head:ActivateEntity', 1)"), [[0; 0]; 0]);
    // And one may be switched on inside what is off.
    assert_eq!(off("Call('head:ActivateEntity', 0)"), all);
    assert_eq!(off("Call('glow:ActivateEntity', 1)"), all[..2]);
    // What is already as wanted is passed over with all in it.
    assert_eq!(off("Call('glow:ActivateEntity', 0)"), all);
    assert_eq!(off("Call('lamp:ActivateEntity', 1)"), all[..1]);
    assert_eq!(off("Call('glow:ActivateEntity', 0)"), [head.clone(), glow]);
    assert_eq!(off("Call('head:ActivateEntity', 1)"), [vec![0, 0, 0]]);
}

#[test]
fn a_part_switched_off_and_on_forgets_its_sounds() {
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |p| {
        (p == "Signal.lua").then(|| SCRIPT.as_bytes().to_vec())
    });
    let bell = Part {
        sound: true,
        ..part(&[0], "bell")
    };
    signals.load(vec![Setup {
        parts: [part(&[], ""), bell].into(),
        ..signal(&[place(1, 100.0)])
    }]);
    let sounds = |signals: &Signalling| signals.look(0, |look| look.sounds.len()).unwrap();
    tell(&mut signals, 0, "Call('bell:SetParameter', 'Ring', 1)");
    assert_eq!(sounds(&signals), 1);
    tell(
        &mut signals,
        0,
        "Call('bell:ActivateEntity', 0)\nCall('bell:SetParameter', 'Ring', 1)",
    );
    assert_eq!(sounds(&signals), 0);
}

/// A signal with a night light as its child, a cone unless it is a `point` light.
fn with_lamp(point: bool) -> Signalling {
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |p| {
        (p == "Signal.lua").then(|| SCRIPT.as_bytes().to_vec())
    });
    let lamp = Part {
        model: false,
        light: Some(script::LightDefaults {
            colour: [1.0; 3],
            range: 30.0,
            day_night: true,
            cone: (!point).then_some([65.0, 0.0]),
        }),
        ..part(&[0, 0], "spotlight-red")
    };
    signals.load(vec![Setup {
        // A model of the same name does not answer calls about lights.
        parts: [part(&[], ""), part(&[0], "spotlight-red"), lamp].into(),
        ..signal(&[place(1, 100.0)])
    }]);
    signals
}

#[test]
fn a_signals_lights_are_as_its_script_sets_them() {
    let mut signals = with_lamp(false);
    let light = |signals: &Signalling| {
        let light = signals.look(0, |look| look.lights.get([0, 0].as_slice()).cloned());
        light.unwrap()
    };
    assert!(light(&signals).is_none());
    tell(
        &mut signals,
        0,
        "range = Call('spotlight-red:GetRange')\n\
         Call('spotlight-red:SetUmbraAngle', 50)\n\
         Call('spotlight-red:SetRange', 45)\n\
         Call('spotlight-red:SetColour', 0.5, 0.25, 0)\n\
         Call('spotlight-red:Activate', 0)",
    );
    assert_eq!(signals.global(0, "range").to_display(), "30");
    let set = light(&signals).unwrap();
    assert_eq!((set.active, set.range), (Some(false), Some(45.0)));
    assert_eq!(set.colour, Some([0.5, 0.25, 0.0]));
    assert_eq!((set.umbra, set.penumbra), (Some(50.0), None));
    // By day too: once told, it no longer goes by the night.
    tell(&mut signals, 0, "Call('spotlight-red:Activate', 1)");
    assert_eq!(light(&signals).unwrap().active, Some(true));
}

#[test]
fn a_point_light_has_no_cone_to_set() {
    let mut signals = with_lamp(true);
    tell(&mut signals, 0, "Call('spotlight-red:SetUmbraAngle', 50)");
    assert!(signals.look(0, |look| look.lights.is_empty()).unwrap());
}

#[test]
fn a_night_light_switched_off_and_on_stays_as_the_night_made_it() {
    let mut signals = with_lamp(false);
    let active = |signals: &Signalling| {
        let light = signals.look(0, |look| look.lights[[0, 0].as_slice()].clone());
        let light = light.unwrap();
        (light.active, light.awake)
    };
    signals.set_night(true);
    tell(&mut signals, 0, "Call('spotlight-red:ActivateEntity', 0)");
    assert_eq!(active(&signals), (None, false));
    tell(&mut signals, 0, "Call('spotlight-red:ActivateEntity', 1)");
    signals.set_night(false);
    assert_eq!(active(&signals), (Some(true), false));
    // `Activate` lights it even while it is switched off.
    tell(
        &mut signals,
        0,
        "Call('spotlight-red:ActivateEntity', 0) Call('spotlight-red:Activate', 1)",
    );
    assert_eq!(active(&signals), (Some(true), true));
}

#[test]
fn a_level_crossing_is_told_how_near_the_train_is_and_no_signal_finds_it() {
    let script = r#"
        told = ""
        function OnConsistApproach(front, back, speed)
            told = told .. front .. "," .. back .. "," .. speed .. " "
            Call("*:SetCrossingState", 2)
            Call("Sound:SetParameter", "CrossingSound", 1)
        end
        function OnSignalMessage() heard = true end
    "#;
    let mut signals = Signalling::new(
        graph(),
        Vec::new(),
        ScenarioState::new().into_ref(),
        move |path| match path {
            "Signal.lua" => Some(SCRIPT.as_bytes().to_vec()),
            "Crossing.lua" => Some(script.as_bytes().to_vec()),
            _ => None,
        },
    );
    let at = |ribbon, at| Place {
        ribbon: Guid([ribbon, 0]),
        at,
        forward: true,
    };
    signals.load(vec![
        signal(&[place(1, 100.0)]),
        Setup {
            script: Some("Crossing.lua".to_owned()),
            // Only the first sound of a name is told, and only a sound.
            parts: [
                part(&[], ""),
                part(&[0], "Sound"),
                sound(&[1], "Sound"),
                sound(&[2], "Sound"),
            ]
            .into(),
            crossing: vec![at(1, 500.0)],
            ..Setup::default()
        },
    ]);
    signals.start(&[]);
    assert_eq!(signals.crossing_count(), 1);
    assert_eq!(signals.links_ahead(place(1, 0.0), 2000.0).len(), 1);
    // Told at once, coming or going, unlike a signal.
    for front in [400.0, 600.0] {
        signals.pass_train(
            0,
            &Train {
                front: place(1, front),
                length: 60.0,
                trail: &[],
                speed: -10.0,
                class: 3,
            },
        );
    }
    assert_eq!(
        signals.global(1, "told").to_display(),
        "100,160,10 -100,-40,10 "
    );
    assert!(signals.global(1, "heard").is_nil());
    assert_eq!(signals.map_states(1), Some((-1, -1, 2)));
    let key = (vec![1], "CrossingSound".to_owned());
    signals.look(1, |look| {
        assert!(look.sounds.iter().eq([(&key, &1.0)]));
    });
}

#[test]
fn link_0_speed_limit_is_the_raw_unit_and_out_of_range_is_minus_one() {
    let mut signals = started();
    {
        let mut data = signals.shared.data.borrow_mut();
        let link = &mut data.signals[0].setup.links[0];
        link.track_raw = Some(60);
        link.track_speed = Some(60.0 * 0.447_04);
        data.signals[1].setup.links[0].track_raw = None;
    }
    tell(
        &mut signals,
        0,
        "raw = Call('GetLinkSpeedLimit', 0)\n\
         metres = Call('GetTrackSpeedLimit', 0)\n\
         outside = Call('GetLinkSpeedLimit', 7)\n\
         negative = Call('GetLinkSpeedLimit', -1)",
    );
    assert_eq!(signals.global(0, "raw").to_display(), "60");
    assert_eq!(signals.global(0, "metres").to_display(), "26.822399139404");
    assert_eq!(signals.global(0, "outside").to_display(), "-1");
    assert_eq!(signals.global(0, "negative").to_display(), "-1");
    tell(&mut signals, 1, "none = Call('GetLinkSpeedLimit', 0)");
    assert_eq!(signals.global(1, "none").to_display(), "-1");
}

#[test]
fn a_link_facing_the_other_way_sees_the_train_from_its_far_side() {
    let mut signals = three();
    // Applies to trains going back along ribbon 1.
    signals.load(vec![signal(&[Place {
        forward: false,
        ..place(1, 300.0)
    }])]);
    signals.start(&[]);
    for at in [290.0, 305.0] {
        signals.pass_train(
            0,
            &Train {
                front: place(1, at),
                length: 60.0,
                trail: &[],
                speed: 10.0,
                class: 3,
            },
        );
    }
    // Both signs turned (IDA): the front crossing it reads as a train backing over it.
    assert_eq!(signals.global(3, "passes").to_display(), "-10,-70,5,-55 ");
}

#[test]
fn arguments_are_read_from_the_top_of_the_stack() {
    let mut signals = started();
    tell(&mut signals, 2, "state = 1");
    tell(
        &mut signals,
        1,
        // One too many: the first is never read. One too few: the direction is missing and
        // reads as 0, as if the walk were asked to go back.
        "Call('SendSignalMessage', 'extra', 20, 'a', 1, 1, 0)\n\
         full = Call('GetNextSignalState', '', 1, 1, 0)\n\
         short = Call('GetNextSignalState', 1, 0)\n\
         back = Call('GetNextSignalState', '', 0, 1, 0)",
    );
    assert_eq!(heard(&signals, 2), "0//1/0 20/a/-1/0 ");
    assert_eq!(signals.global(1, "full").to_display(), "1");
    assert_eq!(signals.global(1, "short").to_display(), "0");
    assert_eq!(signals.global(1, "back").to_display(), "0");
}

#[test]
fn every_script_runs_the_files_it_requires_for_itself() {
    let files = |path: &str| match path {
        "Signal.lua" => Some(b"require('Common.lua') require('Common.lua')".to_vec()),
        "Common.lua" => Some(b"FLASH = 0.5 runs = (runs or 0) + 1".to_vec()),
        _ => None,
    };
    let scenario = ScenarioState::new().into_ref();
    let mut signals = Signalling::new(graph(), Vec::new(), scenario, files);
    signals.load(vec![signal(&[place(1, 100.0)]), signal(&[place(1, 500.0)])]);
    assert!(signals.take_log().is_empty());
    for number in 0..2 {
        assert_eq!(signals.global(number, "FLASH").to_display(), "0.5");
        assert_eq!(signals.global(number, "runs").to_display(), "1");
    }
}

#[test]
fn a_speed_of_route_holds_from_the_signal_to_the_end_of_its_way() {
    let signals = started();
    let ahead = place(1, 0.0);
    assert_eq!(signals.route_speeds(ahead, 5000.0), []);
    signals.shared.data.borrow_mut().signals[0].setup.links[1]
        .record
        .speed_limit = 25;
    assert_eq!(
        signals.route_speeds(ahead, 5000.0),
        [(100.0, Some(25)), (110.0, None)]
    );
    // Not for trains going the other way.
    let mut back = place(1, 400.0);
    back.turn_round();
    assert_eq!(signals.route_speeds(back, 5000.0), []);
}

#[test]
fn a_saved_game_tells_only_the_controlled_signals_their_mode() {
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), |_| {
        Some(b"modes = '' function OnControlModeChange(mode) modes = modes .. mode end".to_vec())
    });
    let controlled = Setup {
        control_mode: 1,
        ..signal(&[place(1, 500.0)])
    };
    signals.load(vec![signal(&[place(1, 100.0)]), controlled]);
    signals.start(&[]);
    assert_eq!(signals.global(1, "modes").to_display(), "");
    signals.resume();
    assert_eq!(signals.global(0, "modes").to_display(), "");
    assert_eq!(signals.global(1, "modes").to_display(), "0");
}
