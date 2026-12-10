//! How far a film, episode, song or audiobook was played, as a record in the
//! library the file is in, so every device of the user's continues where
//! another stopped:
//!
//! - `type = media.play`
//! - `media.item`: the file's record ID
//! - `media.position`, `media.duration`: milliseconds
//! - `media.played`: true once it was played to its end (or marked so)
//! - `media.at`: when, milliseconds since the epoch (the later one wins when
//!   two devices played the same thing)
//!
//! One record per item: an app writes the one it read again. It writes when
//! playing pauses or stops and every few minutes while it plays, not at each
//! second (each write is a commit in the library's history).

use libvork::{AttrValue, RecordView};
use serde_json::{json, Value};

use crate::{attr_bool, attr_int, attr_text};

pub const TYPE: &str = "media.play";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Play {
    /// The library it's in.
    pub ns: String,
    /// Its own record's ID; None before it's written.
    pub record: Option<String>,
    /// The file's record ID.
    pub item: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub played: bool,
    pub at_ms: u64,
}

impl Play {
    pub fn of(ns: &str, r: &RecordView) -> Option<Play> {
        if attr_text(r, "type").as_deref() != Some(TYPE) {
            return None;
        }
        Some(Play {
            ns: ns.into(),
            record: Some(r.id.clone()),
            item: attr_text(r, "media.item")?,
            position_ms: attr_int(r, "media.position").unwrap_or(0).max(0) as u64,
            duration_ms: attr_int(r, "media.duration").unwrap_or(0).max(0) as u64,
            played: attr_bool(r, "media.played"),
            at_ms: attr_int(r, "media.at").unwrap_or(0).max(0) as u64,
        })
    }

    pub fn attrs(&self) -> Vec<(String, AttrValue)> {
        vec![
            ("type".into(), AttrValue::Str(TYPE.into())),
            ("media.item".into(), AttrValue::Str(self.item.clone())),
            ("media.position".into(), AttrValue::Int(self.position_ms as i64)),
            ("media.duration".into(), AttrValue::Int(self.duration_ms as i64)),
            ("media.played".into(), AttrValue::Bool(self.played)),
            ("media.at".into(), AttrValue::Int(self.at_ms as i64)),
        ]
    }

    pub fn json(&self) -> Value {
        json!({
            "ns": self.ns, "record": self.record, "item": self.item,
            "positionMs": self.position_ms, "durationMs": self.duration_ms,
            "played": self.played, "atMs": self.at_ms,
        })
    }

    pub fn from_json(v: &Value) -> Option<Play> {
        Some(Play {
            ns: v.get("ns")?.as_str()?.into(),
            record: v.get("record").and_then(|r| r.as_str()).map(String::from),
            item: v.get("item")?.as_str()?.into(),
            position_ms: v.get("positionMs").and_then(Value::as_u64).unwrap_or(0),
            duration_ms: v.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
            played: v.get("played").and_then(Value::as_bool).unwrap_or(false),
            at_ms: v.get("atMs").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

/// Of the plays of one item (two devices wrote one each, before they saw
/// each other's), the latest.
pub fn latest(plays: impl IntoIterator<Item = Play>) -> std::collections::HashMap<String, Play> {
    let mut by: std::collections::HashMap<String, Play> = std::collections::HashMap::new();
    for p in plays {
        match by.get(&p.item) {
            Some(had) if had.at_ms >= p.at_ms => {}
            _ => {
                by.insert(p.item.clone(), p);
            }
        }
    }
    by
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_latest() {
        let p = Play { ns: "m".into(), record: None, item: "ab".into(), position_ms: 61_000, duration_ms: 5_400_000, played: false, at_ms: 10 };
        let r = RecordView { id: "r1".into(), attrs: p.attrs(), blocks: vec![] };
        let back = Play::of("m", &r).unwrap();
        assert_eq!(back, Play { record: Some("r1".into()), ..p.clone() });
        assert_eq!(Play::from_json(&back.json()).unwrap(), back);
        let newer = Play { at_ms: 20, position_ms: 90_000, ..p.clone() };
        let l = latest([newer.clone(), p]);
        assert_eq!(l["ab"].position_ms, 90_000);
    }
}
