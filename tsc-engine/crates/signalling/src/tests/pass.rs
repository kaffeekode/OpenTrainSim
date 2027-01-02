//! Permission to pass a signal at danger, and what it is good for.

use super::*;
use crate::{Beyond, Permission};

#[test]
fn passing_a_signal_at_danger_is_asked_of_it() {
    let mut signals = started();
    let from = place(1, 200.0);
    let ask = |signals: &mut Signalling, answer| signals.request_pass(from, 5000.0, |_| answer);
    assert_eq!(ask(&mut signals, true), Some(Permission::NotNeeded));
    tell(&mut signals, 1, "state = 2");
    assert_eq!(ask(&mut signals, false), Some(Permission::Denied));
    assert!(!heard(&signals, 1).contains("4//1/0 "));
    assert_eq!(ask(&mut signals, true), Some(Permission::Approved));
    assert!(heard(&signals, 1).ends_with("4//1/0 "));
    // From this signal to the next, and from the last to the end of the track.
    let ribbon = |id| Guid([id, 0]);
    let mut beyond = Beyond::default();
    signals.request_pass(from, 5000.0, |track| {
        beyond = track.clone();
        true
    });
    assert_eq!(
        beyond.spans,
        [(ribbon(1), 500.0, 1000.0), (ribbon(2), 0.0, 100.0)]
    );
    tell(&mut signals, 2, "state = 2");
    signals.request_pass(place(2, 0.0), 5000.0, |track| {
        beyond = track.clone();
        true
    });
    assert_eq!(beyond.spans, [(ribbon(2), 100.0, 1000.0)]);
    assert!(!beyond.points_against);
}

/// Three signals, the second one at stop, and one like a TPWS grid on the way to it that tells
/// trains `message`.
fn guarded(message: i32) -> Signalling {
    let script = format!(
        "function OnConsistPass() Call('SendConsistMessage', {message}, 'blocked') end\n\
         function GetSignalState() return -1 end"
    );
    let mut signals = Signalling::new(
        graph(),
        Vec::new(),
        ScenarioState::new().into_ref(),
        move |p| match p {
            "Signal.lua" => Some(SCRIPT.as_bytes().to_vec()),
            "Grid.lua" => Some(script.as_bytes().to_vec()),
            _ => None,
        },
    );
    let grid = Setup {
        script: Some("Grid.lua".to_owned()),
        ..signal(&[place(1, 400.0)])
    };
    signals.load(vec![
        signal(&[place(1, 500.0)]),
        signal(&[place(2, 100.0)]),
        grid,
    ]);
    signals.start(&[]);
    tell(&mut signals, 0, "state = 2 function OnConsistPass() end");
    tell(&mut signals, 1, "function OnConsistPass() end");
    signals
}

/// What the player's train hears as it goes over the grid.
fn over_the_grid(signals: &mut Signalling, number: usize) -> Vec<Output> {
    for at in [390.0, 410.0] {
        let train = Train {
            front: place(1, at),
            length: 60.0,
            trail: &[],
            speed: 10.0,
            class: 3,
        };
        signals.pass_train(number, &train);
    }
    signals.take_outputs()
}

fn ask(signals: &mut Signalling, from: TrackFollower) -> Option<Permission> {
    signals.request_pass(from, 5000.0, |_| true)
}

#[test]
fn with_permission_the_grids_of_that_signal_do_not_brake() {
    let told = [Output::Consist {
        message: 12,
        argument: b"blocked".to_vec(),
    }];
    let mut signals = guarded(12);
    assert_eq!(over_the_grid(&mut signals, 0), told);
    // Another train is not the player's.
    assert_eq!(over_the_grid(&mut signals, 1), []);

    let mut signals = guarded(12);
    assert_eq!(
        ask(&mut signals, place(1, 300.0)),
        Some(Permission::Approved)
    );
    assert_eq!(over_the_grid(&mut signals, 0), []);

    // Permission for another signal does not help.
    let mut signals = guarded(12);
    tell(&mut signals, 1, "state = 2");
    assert_eq!(ask(&mut signals, place(2, 0.0)), Some(Permission::Approved));
    assert_eq!(over_the_grid(&mut signals, 0), told);
}

#[test]
fn a_signal_passed_with_permission_does_not_count_once() {
    let mut signals = started();
    let passed = |signals: &mut Signalling, signal: usize| {
        let code = "function OnConsistPass() Call('SendConsistMessage', 14, '') end";
        tell(signals, signal, code);
        for at in [490.0, 510.0] {
            let train = Train {
                front: place(1, at),
                length: 5.0,
                trail: &[],
                speed: 10.0,
                class: 3,
            };
            signals.pass_train(0, &train);
        }
        signals.take_outputs().len()
    };
    tell(&mut signals, 1, "state = 2");
    tell(&mut signals, 0, "function OnConsistPass() end");
    tell(&mut signals, 2, "function OnConsistPass() end");
    assert_eq!(
        ask(&mut signals, place(1, 200.0)),
        Some(Permission::Approved)
    );
    assert_eq!(passed(&mut signals, 1), 0);
    assert!(passed(&mut signals, 1) > 0, "the permission is used up");
}

#[test]
fn a_permission_runs_out_after_two_minutes() {
    let mut signals = guarded(12);
    let from = place(1, 300.0);
    assert_eq!(ask(&mut signals, from), Some(Permission::Approved));
    signals.frame(119.0);
    assert!(!signals.permission_expired(from, 5000.0));
    signals.frame(2.0);
    assert!(signals.permission_expired(from, 5000.0));
    assert!(!signals.permission_expired(from, 5000.0));
    assert!(!over_the_grid(&mut signals, 0).is_empty());

    // Not worth a word once the signal has cleared or is behind.
    assert_eq!(ask(&mut signals, from), Some(Permission::Approved));
    signals.frame(121.0);
    assert!(!signals.permission_expired(place(1, 600.0), 5000.0));
}
