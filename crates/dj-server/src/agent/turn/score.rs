//! Short notation for the moves of a score. A specialist writes `[at, deck, name, ...]` instead of
//! a nested command, which takes far fewer tokens. This only reads the moves. The engine vets them.

use dj_core::performance::Move;
use dj_core::protocol::{Command, Curve, DeckId, Duration, Param};
use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

const SHAPE: &str = "a row is [at, deck, name, value?, duration_beats?, curve?]";
const PARAMS: [&str; 11] = [
    "volume", "eq_low", "eq_mid", "eq_high", "filter", "stem_vocals", "stem_drums", "stem_inst",
    "echo_wet", "echo_feedback", "tempo",
];

/// Reads each move as a row or as a full `Move` object.
pub(super) fn deserialize_moves<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Move>, D::Error> {
    Vec::<Value>::deserialize(deserializer)?
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let parsed = match v {
                Value::Array(row) => read_row(row),
                _ => Move::deserialize(v).map_err(|e| e.to_string()),
            };
            parsed.map_err(|e| D::Error::custom(format!("move {i}: {e}")))
        })
        .collect()
}

/// Schema of one row. The prompt explains the values.
pub(super) fn row_schema() -> Value {
    json!({
        "type": "array",
        "minItems": 3,
        "maxItems": 6,
        "items": { "anyOf": [{ "type": "number" }, { "type": "string" }] },
        "description": format!(
            "[at, deck, name, value?, duration_beats?, curve?]. at: beats after the start. deck: a or b. \
             name: {}. With duration_beats it ramps to value, otherwise it jumps. curve: smooth (default), \
             linear, ease_in, ease_out. Or [at, deck, name, value] for set_loop (beats), resize_loop (factor), \
             set_echo (beats), and [at, deck, name] for exit_loop, reset_channel.",
            PARAMS.join(", ")
        ),
    })
}

fn read_row(row: &[Value]) -> Result<Move, String> {
    // Models like to fill unused places with null.
    let used = row.iter().rposition(|v| !v.is_null()).map_or(0, |i| i + 1);
    let [at, deck, name, args @ ..] = &row[..used] else {
        return Err(SHAPE.into());
    };
    let at = field(at, "at")?;
    let deck: DeckId = field(deck, "deck")?;
    let name: String = field(name, "name")?;

    let command = match (name.as_str(), args) {
        ("reset_channel", []) => Command::ResetChannel { deck },
        ("exit_loop", []) => Command::ExitLoop { deck },
        ("reset_channel" | "exit_loop", _) => return Err(format!("{name} takes no value: [at, deck, name]")),
        ("set_loop", [beats]) => Command::SetLoop { deck, beats: field(beats, "beats")? },
        ("resize_loop", [factor]) => Command::ResizeLoop { deck, factor: field(factor, "factor")? },
        ("set_echo", [beats]) => Command::SetEcho { deck, beats: field(beats, "beats")? },
        ("set_loop" | "resize_loop" | "set_echo", _) => {
            return Err(format!("{name} takes one value: [at, deck, name, value]"));
        }
        (kind, _) if !PARAMS.contains(&kind) => {
            return Err(format!(
                "unknown name {kind:?}, use {}, set_loop, resize_loop, exit_loop, set_echo or reset_channel",
                PARAMS.join(", ")
            ));
        }
        (kind, [value, ramp @ ..]) if ramp.len() <= 2 => {
            let param: Param = field(&json!({ "kind": kind, "deck": deck }), "name")?;
            let value = field(value, "value")?;
            match ramp {
                [] => Command::SetParam { param, value },
                [beats, curve @ ..] => Command::Ramp {
                    param,
                    to: value,
                    duration: Duration::Beats { value: field(beats, "duration_beats")?, deck: None },
                    curve: curve.first().map_or(Ok(Curve::Smooth), |c| field(c, "curve"))?,
                },
            }
        }
        (_, []) => return Err(format!("{name} needs a value: {SHAPE}")),
        _ => return Err(format!("too many elements: {SHAPE}")),
    };
    Ok(Move { at, command })
}

fn field<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    T::deserialize(value).map_err(|e| format!("{what}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct Score {
        #[serde(deserialize_with = "deserialize_moves")]
        moves: Vec<Move>,
    }

    fn read(moves: Value) -> Result<Vec<Move>, String> {
        serde_json::from_str::<Score>(&json!({ "moves": moves }).to_string())
            .map(|s| s.moves)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn rows_read_like_full_moves() {
        let ramp = |to: f64, beats: f64, curve: &str| {
            json!({ "type": "ramp", "param": { "kind": "stem_vocals", "deck": "b" }, "to": to,
                    "duration": { "unit": "beats", "value": beats }, "curve": curve })
        };
        for (row, command) in [
            (
                json!([4, "a", "volume", 0.5]),
                json!({ "type": "set_param", "param": { "kind": "volume", "deck": "a" }, "value": 0.5 }),
            ),
            (json!([4, "b", "stem_vocals", 1, 8]), ramp(1.0, 8.0, "smooth")),
            (json!([4, "b", "stem_vocals", 0, 2.5, "ease_out"]), ramp(0.0, 2.5, "ease_out")),
            (json!([4, "a", "set_loop", 8]), json!({ "type": "set_loop", "deck": "a", "beats": 8 })),
            (json!([4, "a", "resize_loop", 0.5]), json!({ "type": "resize_loop", "deck": "a", "factor": 0.5 })),
            (json!([4, "a", "set_echo", 0.75]), json!({ "type": "set_echo", "deck": "a", "beats": 0.75 })),
            (json!([4, "a", "exit_loop"]), json!({ "type": "exit_loop", "deck": "a" })),
            (json!([4, "b", "reset_channel", null, null]), json!({ "type": "reset_channel", "deck": "b" })),
        ] {
            let full = json!({ "at": 4, "command": command });
            let moves = read(json!([row, full])).unwrap_or_else(|e| panic!("{row}: {e}"));
            assert_eq!(moves[0], moves[1], "{row}");
        }
    }

    #[test]
    fn every_parameter_reads() {
        for kind in PARAMS {
            let moves = read(json!([[0, "a", kind, 0, 4]])).unwrap_or_else(|e| panic!("{kind}: {e}"));
            assert!(matches!(moves[0].command, Command::Ramp { .. }), "{kind}");
        }
    }

    #[test]
    fn bad_rows_say_what_is_wrong() {
        for (row, error) in [
            (json!([]), SHAPE),
            (json!([0, "a"]), SHAPE),
            (json!(["0", "a", "volume", 1]), "at:"),
            (json!([0, "c", "volume", 1]), "deck:"),
            (json!([0, "a", "crossfader", 1]), "unknown name"),
            (json!([0, "a", "play"]), "unknown name"),
            (json!([0, "a", "volume"]), "needs a value"),
            (json!([0, "a", "volume", "up"]), "value:"),
            (json!([0, "a", "volume", 1, null, "smooth"]), "duration_beats:"),
            (json!([0, "a", "volume", 1, 4, "bouncy"]), "curve:"),
            (json!([0, "a", "volume", 1, 4, "smooth", 1]), "too many"),
            (json!([0, "a", "exit_loop", 1]), "no value"),
            (json!([0, "a", "set_loop"]), "one value"),
            (json!([0, "a", "set_loop", 4, 8]), "one value"),
            (json!({ "at": 0 }), "command"),
        ] {
            let e = read(json!([[0, "a", "exit_loop"], row])).unwrap_err();
            assert!(e.contains("move 1: ") && e.contains(error), "{row}: {e}");
        }
    }

    #[test]
    fn schema_stays_small() {
        let schema = row_schema();
        assert_eq!(schema["maxItems"], 6);
        assert!(schema.to_string().len() < 800, "{schema}");
    }
}
