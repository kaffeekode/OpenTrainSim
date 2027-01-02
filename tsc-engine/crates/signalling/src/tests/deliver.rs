//! Messages that signals pass on: the order scripts see, and long lines.

use super::*;

/// `count` signals in a line on the first ribbon, all with this script.
fn line(count: usize, script: &str) -> Signalling {
    let script = script.as_bytes().to_vec();
    let read = move |_: &str| Some(script.clone());
    let mut signals = Signalling::new(graph(), Vec::new(), ScenarioState::new().into_ref(), read);
    let places = (0..count).map(|n| place(1, 1.0 + 0.5 * n as f32));
    signals.load(places.map(|place| signal(&[place])).collect());
    signals
}

fn shown(signals: &Signalling, signal: usize, name: &str) -> String {
    signals.global(signal, name).to_display()
}

/// Passes a message on, and notes what it sees once that call has returned.
const RELAY: &str = r#"
    function OnSignalMessage(message, argument, direction, link)
        local mine = argument .. "."
        found, ended = Call("SendSignalMessage", message, mine, -direction, 1, link)
        after = mine
    end
"#;

/// Longer than any limit on nested calls, on far less stack than a program has.
#[test]
fn a_message_passes_a_line_of_any_length() {
    let run = || {
        let mut signals = line(1500, RELAY);
        tell(&mut signals, 0, "OnSignalMessage(20, '', -1, 0)");
        assert_eq!(signals.take_log(), Vec::<String>::new());
        assert_eq!(shown(&signals, 1499, "after").len(), 1500);
        assert_eq!(shown(&signals, 1499, "found"), "0");
        assert_eq!(shown(&signals, 1, "after"), "..");
        assert_eq!(shown(&signals, 1, "found"), "1");
    };
    let thread = std::thread::Builder::new().stack_size(512 << 10);
    thread.spawn(run).unwrap().join().unwrap();
}

/// Each receiver has run to its end before its sender goes on, also where the sender returns
/// what the call does, and where it cannot be left waiting.
#[test]
fn a_receiver_runs_inside_the_call_that_sent() {
    let sends = [
        "Call('SendSignalMessage', 20, argument .. 'x', 1, 1, 0)",
        "pass(argument .. 'x')",
        "pcall(Call, 'SendSignalMessage', 20, argument .. 'x', 1, 1, 0)",
        "coroutine.wrap(function() pass(argument .. 'x') end)()",
    ];
    for send in sends {
        let mut signals = line(
            4,
            &format!(
                r#"
                function pass(text) return Call("SendSignalMessage", 20, text, 1, 1, 0) end
                function OnSignalMessage(message, argument)
                    if message ~= 20 then return end
                    Print("in " .. argument)
                    {send}
                    Print("out " .. argument)
                end
                "#
            ),
        );
        tell(&mut signals, 0, "OnSignalMessage(20, '')");
        let log = signals.take_log().join("|").replace("signal s: ", "");
        assert_eq!(
            log, "in |in x|in xx|in xxx|out xxx|out xx|out x|out ",
            "{send}"
        );
    }
}

/// An answer arrives while the sender is still in its call, whose local variables stay its own.
#[test]
fn a_signal_hears_an_answer_while_it_sends() {
    let mut signals = line(
        3,
        r#"
        function OnSignalMessage(message, argument, direction, link)
            local mine = message
            if message == 20 then Call("SendSignalMessage", 21, "", 1, 1, 0) end
            if message == 21 then Call("SendSignalMessage", 22, "", -1, 1, 0) end
            heard = (heard or "") .. mine .. " "
        end
        "#,
    );
    tell(
        &mut signals,
        0,
        "Call('SendSignalMessage', 20, '', 1, 1, 0)",
    );
    assert_eq!(shown(&signals, 1, "heard"), "22 20 ");
    assert_eq!(signals.take_log(), Vec::<String>::new());
}

/// An error, or a yield with nothing to go back to, ends that script's part only.
#[test]
fn a_sender_goes_on_after_a_receiver_fails() {
    let fails = [
        ("error('no', 0)", "no"),
        (
            "coroutine.yield()",
            "attempt to yield across metamethod/C-call boundary",
        ),
    ];
    for (fail, text) in fails {
        let mut signals = line(3, &format!("{RELAY} function fail() {fail} end"));
        tell(&mut signals, 2, "OnSignalMessage = fail");
        tell(&mut signals, 0, "OnSignalMessage(20, '', -1, 0)");
        assert_eq!(
            signals.take_log(),
            [format!("signal s: OnSignalMessage: {text}")]
        );
        assert_eq!(shown(&signals, 1, "after"), "..");
        assert_eq!(shown(&signals, 1, "found"), "1");
        // The next message finds everything as it was.
        tell(
            &mut signals,
            0,
            "after = nil OnSignalMessage(20, '', -1, 0)",
        );
        assert_eq!(shown(&signals, 0, "after"), ".");
    }
}

/// Two signals that answer each other for ever stop at the game's limit for one script: its 200th
/// call fails.
#[test]
fn signals_that_answer_without_end_are_stopped() {
    let mut signals = line(
        2,
        r#"
        count = 0
        function OnSignalMessage(message, argument, direction, link)
            count = count + 1
            Call("SendSignalMessage", message, "", direction, 1, link)
        end
        "#,
    );
    tell(
        &mut signals,
        0,
        "Call('SendSignalMessage', 20, '', 1, 1, 0)",
    );
    // One of its calls is the one from this test.
    assert_eq!(shown(&signals, 0, "count"), "198");
    assert_eq!(shown(&signals, 1, "count"), "199");
    assert_eq!(
        signals.take_log(),
        ["signal s: OnSignalMessage: C stack overflow"]
    );
}

/// What else a script has open counts too: here a `pcall` for each message.
#[test]
fn every_open_call_of_a_script_counts() {
    let mut signals = line(
        2,
        r#"
        count = 0
        function OnSignalMessage(message, argument, direction, link)
            count = count + 1
            pcall(Call, "SendSignalMessage", message, "", direction, 1, link)
        end
        "#,
    );
    tell(
        &mut signals,
        0,
        "Call('SendSignalMessage', 20, '', 1, 1, 0)",
    );
    assert_eq!(shown(&signals, 1, "count"), "100");
    assert_eq!(shown(&signals, 0, "count"), "99");
}

/// Asking on works along a line of any length as well.
#[test]
fn a_question_passes_a_line_of_any_length() {
    let mut signals = line(
        500,
        r#"
        function GetSignalState()
            local next = Call("GetNextSignalState", "", 1, 1, 0)
            if next == -1 then return 1 end
            return next + 1
        end
        "#,
    );
    tell(&mut signals, 0, "answer = GetSignalState()");
    assert_eq!(signals.take_log(), Vec::<String>::new());
    assert_eq!(shown(&signals, 0, "answer"), "500");
}

/// A number put into one byte with `string.char` arrives as it was sent, over 127 too.
#[test]
fn a_message_keeps_its_bytes() {
    let mut signals = line(
        2,
        r#"
        function OnSignalMessage(message, argument)
            first, second = string.byte(argument, 1, 2)
            Call("Set2DMapSignalState", first + second)
        end
        "#,
    );
    tell(
        &mut signals,
        0,
        "Call('SendSignalMessage', 20, table.concat({ string.char(130), string.char(200) }), 1, 1, 0)",
    );
    assert_eq!(shown(&signals, 1, "first"), "130");
    assert_eq!(shown(&signals, 1, "second"), "200");
}
