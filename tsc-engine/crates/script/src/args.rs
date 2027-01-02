//! Reading script arguments the way the game does: from the top of the stack, and leniently.

use std::borrow::Cow;

use lua::Value;

/// How many values the game reads for a function, and whether all of them must be there.
fn arity(function: &str) -> Option<(usize, bool)> {
    let all = |count| Some((count, true));
    // Numbers only: with some left out, those given are the first ones.
    let up_to = |count| Some((count, false));
    match function {
        "ActivateEntity"
        | "Activate"
        | "BeginConditionCheck"
        | "EndConditionCheck"
        | "CancelDeferredEvent"
        | "GetAnimLength"
        | "GetAnimTime"
        | "GetConditionStatus"
        | "GetCurvatureAhead"
        | "GetLocalisedString"
        | "GetStatValueFloat"
        | "GetStatValueInt"
        | "IsDialogueSoundPlaying"
        | "IsVideoMessagePlaying"
        | "LookAt"
        | "PlayDialogueSound"
        | "Reset"
        | "ResetAnim"
        | "RestoreCameraToDefault"
        | "SetDebugDisplay"
        | "SetEmitterActive"
        | "SetEmitterRate"
        | "SetInitialVelocityMultiplier"
        | "SetPenumbraAngle"
        | "SetRange"
        | "SetRVNumber"
        | "SetStateName"
        | "SetUmbraAngle"
        | "StopAnim"
        | "StopDialogueSound"
        | "StopHighlightControl"
        | "StopVideoMessage"
        | "TestCondition"
        | "TriggerScenarioComplete"
        | "TriggerScenarioFailure"
        | "UnhideDriverInstruction" => all(1),
        "ActivateCamera"
        | "ActivateNode"
        | "AddAnimTime"
        | "AddTime"
        | "ControlExists"
        | "GetControlMaximum"
        | "GetControlMinimum"
        | "GetControlTargetValue"
        | "GetControlValue"
        | "GetWiperValue"
        | "IsAtDestination"
        | "IsControlLocked"
        | "SetAnimTime"
        | "SetBrakeFailureValue"
        | "SetParameter"
        | "SetPowerProportion"
        | "SetStatValueFloat"
        | "SetStatValueInt"
        | "SetText"
        | "SetTime"
        | "TriggerDeferredEvent" => all(2),
        "JumpTo"
        | "LockControl"
        | "PlayAnim"
        | "RegisterRecordedMessage"
        | "SendConsistMessage"
        | "SetColour"
        | "SetControlTargetValue"
        | "SetControlValue"
        | "SetFailureValue"
        | "SetWiperValue"
        | "setNearPosition" => all(3),
        "LookAtControl" => all(4),
        "AddTenderWater"
        | "GetCurrentSpeedLimit"
        | "GetCurvature"
        | "GetGradient"
        | "SetCurrentWeatherEventChain" => up_to(1),
        "GetNextRestrictiveSignal" | "GetNextSpeedLimit" => up_to(3),
        "SetEmitterColour" => up_to(4),
        _ => None,
    }
}

/// What the game takes for one argument.
#[derive(Clone, Copy)]
enum Kind {
    Text,
    Number,
}

/// The arguments of the functions that have some of each kind and let some be left out.
fn signature(function: &str) -> Option<&'static [Kind]> {
    use Kind::{Number as N, Text as T};
    Some(match function {
        "HighlightControl" => &[T, N, N],
        "ShowMessage" => &[T, T, N],
        "ShowAlertMessageExt" => &[T, T, N, T],
        "PlayVideoMessage" => &[T, N, N, N, T],
        "ShowInfoMessageExt" => &[T, T, N, N, N, N],
        _ => return None,
    })
}

/// Reads from the top of the stack, the last argument first. A value of the wrong kind stays
/// there for the next read, and the argument it was tried for is left as nil.
fn read_typed(kinds: &[Kind], args: &[Value]) -> Vec<Value> {
    let mut top = args.len();
    let mut read = vec![Value::Nil; kinds.len()];
    for (slot, kind) in read.iter_mut().zip(kinds).rev() {
        let Some(value) = top.checked_sub(1).map(|at| &args[at]) else {
            break;
        };
        let fits = match kind {
            Kind::Text => matches!(value, Value::Str(_) | Value::Num(_)),
            Kind::Number => !matches!(value, Value::Bool(_)) && value.to_num().is_some(),
        };
        if fits {
            *slot = value.clone();
            top -= 1;
        }
    }
    read
}

/// The arguments of `function` as the game reads them: from the top of the stack, the last one
/// first. So extra ones at the front are never read, and missing ones are the first ones, read
/// as nil (spec: lua-runtime, "Argument order in native functions").
pub fn aligned<'a>(function: &str, args: &'a [Value]) -> Cow<'a, [Value]> {
    if let Some(kinds) = signature(function) {
        return Cow::Owned(read_typed(kinds, args));
    }
    let Some((count, required)) = arity(function) else {
        return Cow::Borrowed(args);
    };
    if args.len() >= count || !required {
        return Cow::Borrowed(&args[args.len().saturating_sub(count)..]);
    }
    let mut padded = vec![Value::Nil; count - args.len()];
    padded.extend_from_slice(args);
    Cow::Owned(padded)
}

pub fn num(a: &[Value], i: usize) -> Option<f32> {
    a.get(i).and_then(Value::to_num)
}

pub fn int(a: &[Value], i: usize) -> Option<i32> {
    num(a, i).map(|n| n as i32)
}

/// A string argument as the bytes it is made of, which need not be UTF-8.
pub fn bytes(a: &[Value], i: usize) -> Option<Vec<u8>> {
    match a.get(i)? {
        Value::Str(s) => Some(s.to_vec()),
        _ => text(a, i).map(String::into_bytes),
    }
}

pub fn text(a: &[Value], i: usize) -> Option<String> {
    match a.get(i)? {
        Value::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
        Value::Num(n) => Some(Value::Num(*n).to_display()),
        _ => None,
    }
}

/// Lua truth with the game's habit of writing flags as 0/1 numbers.
pub fn flag(a: &[Value], i: usize) -> bool {
    match a.get(i) {
        Some(Value::Num(n)) => *n != 0.0,
        Some(Value::Bool(b)) => *b,
        Some(Value::Nil) | None => false,
        Some(_) => true,
    }
}

pub fn n(v: f32) -> Value {
    Value::Num(v)
}

/// Functions documented as returning true/false return the numbers 1 and 0.
pub fn b(v: bool) -> Value {
    Value::Num(if v { 1.0 } else { 0.0 })
}

pub fn s(v: &str) -> Value {
    Value::str(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(function: &str, args: &[f32]) -> Vec<Option<f32>> {
        let args: Vec<_> = args.iter().copied().map(n).collect();
        aligned(function, &args).iter().map(Value::to_num).collect()
    }

    #[test]
    fn extra_arguments_in_front_are_not_read() {
        assert_eq!(
            read("GetControlValue", &[7.0, 1.0, 0.0]),
            [Some(1.0), Some(0.0)]
        );
        assert_eq!(read("GetNextSpeedLimit", &[9.0, 1.0, 2.0, 3.0]).len(), 3);
    }

    #[test]
    fn a_value_of_the_wrong_kind_waits_for_the_next_read() {
        let given = [Value::str("title"), Value::str("text"), n(8.0)];
        // The time is taken for the pause flag, as the game takes it.
        let info = aligned("ShowInfoMessageExt", &given);
        assert_eq!(info[0].to_display(), "title");
        assert_eq!(info[1].to_display(), "text");
        assert_eq!(info[2].to_num(), None);
        assert_eq!(info[5].to_num(), Some(8.0));
        // Text takes a number too, so here it is the event.
        let alert = aligned("ShowAlertMessageExt", &given);
        assert_eq!(alert[3].to_num(), Some(8.0));
        assert_eq!(alert[2].to_num(), None);
        assert_eq!(alert[1].to_display(), "text");
        let plain = aligned("ShowMessage", &given[..2]);
        assert_eq!(plain[1].to_display(), "text");
        assert_eq!(plain[2].to_num(), None);
    }

    #[test]
    fn missing_arguments_are_the_first_ones() {
        assert_eq!(read("SetControlValue", &[5.0]), [None, None, Some(5.0)]);
        // Where some may be left out, the ones given stay where they are.
        assert_eq!(read("GetNextSpeedLimit", &[1.0]), [Some(1.0)]);
        assert_eq!(read("FormatString", &[1.0, 2.0]), [Some(1.0), Some(2.0)]);
    }
}
