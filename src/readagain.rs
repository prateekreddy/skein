//! What a compaction wrote into a conversation's record a second time.
//!
//! Claude Code only ever appends to the record. A compaction appends a `compact_boundary`, its
//! summary, and then, when the messages it kept are not the ones it had (a plugin's
//! `session.compact` hook changed them, as skein's own does) or one had not been answered yet,
//! those messages again as new records. Such a copy has a `uuid` of its own and may have another
//! `promptId`, and an answer's copy has its `usage` zeroed. Newer versions name
//! the original in `copyOf`. The type, the time and the `message.id` stay, and nearly always the content.
//!
//! Every reader of a record that shows or counts what was said asks [`ReadAgain`], so there is one
//! rule for what a copy is.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// What tells a compaction's boundary from any other line, by its bytes alone.
pub const BOUNDARY: &str = "compact_boundary";

/// One read of a record, from any line of it on, each line given in the record's order.
#[derive(Default)]
pub struct ReadAgain {
    /// How many compactions have been read, and when the last was.
    compactions: u32,
    last: String,
    /// What was said, hashed: how many compactions had been read when it was first.
    said: HashMap<u64, u32>,
    /// Every `uuid` read, and every one a copy named, hashed.
    known: HashSet<u64>,
}

impl ReadAgain {
    /// **Whether `v` is a copy of a record this read has given already.** It names one in `copyOf`,
    /// or it says the same at the same time as one from before a compaction that lies between them.
    ///
    /// The compaction is what tells a copy from words sent twice. Two messages queued while a turn
    /// ran are sent in the same millisecond, so the same words twice differ in nothing but ids; no
    /// compaction is between those, and words sent again after one have a later time.
    pub fn is_copy(&mut self, v: &serde_json::Value) -> bool {
        let text = |key: &str| v.get(key).and_then(|t| t.as_str());
        if text("type") == Some("system") && text("subtype") == Some(BOUNDARY) {
            self.compactions += 1;
            self.last = text("timestamp").unwrap_or_default().to_string();
            return false;
        }
        let named = text("copyOf").map(hashed);
        let mut copy = named.is_some_and(|of| !self.known.insert(of));
        self.known.extend(text("uuid").map(hashed));
        if let Some(key) = what_was_said(v) {
            let first = *self.said.entry(key).or_insert(self.compactions);
            copy |= first < self.compactions;
        }
        copy
    }

    /// [`Self::is_copy`], or a record that may be one of something from before this read began: it
    /// names an original, or it follows a compaction and is older than it. A record written late
    /// is taken for a copy too, so this is for a reader who can do without it, never for what is
    /// shown.
    pub fn may_be_copy(&mut self, v: &serde_json::Value) -> bool {
        let at = v.get("timestamp").and_then(|t| t.as_str());
        self.is_copy(v)
            || v.get("copyOf").is_some_and(|of| of.is_string())
            || at.is_some_and(|at| at < self.last.as_str())
    }
}

/// The identity of what a record of the conversation says, or `None` for any other record and for
/// one with no time. An answer is known by its `message.id` and a call's result by its call, since a
/// compaction can shorten what either holds; anything else by its content.
fn what_was_said(v: &serde_json::Value) -> Option<u64> {
    let kind = v.get("type")?.as_str()?;
    let at = v.get("timestamp")?.as_str()?;
    let said = match kind {
        "user" | "assistant" => v.get("message")?,
        "attachment" => v.get("attachment")?,
        _ => return None,
    };
    let content = said.get("content").unwrap_or(said);
    let blocks = content.as_array().into_iter().flatten();
    let calls: Vec<_> = blocks.filter_map(|b| b.get("tool_use_id")).collect();
    let id = said.get("id").filter(|_| kind == "assistant");
    Some(match (id, calls.is_empty()) {
        (Some(id), _) => hashed((kind, at, id)),
        (None, false) => hashed((kind, at, calls)),
        (None, true) => hashed((kind, at, content)),
    })
}

fn hashed(what: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    what.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn user(uuid: &str, ts: &str, text: &str) -> Value {
        json!({"type": "user", "uuid": uuid, "timestamp": ts, "message": {"content": text}})
    }

    fn boundary(ts: &str) -> Value {
        json!({"type": "system", "subtype": "compact_boundary", "uuid": ts, "timestamp": ts})
    }

    fn copies(lines: &[Value]) -> Vec<bool> {
        let mut seen = ReadAgain::default();
        lines.iter().map(|v| seen.is_copy(v)).collect()
    }

    /// **The compaction between them is what makes a copy**, and nothing less: the same words in
    /// the same millisecond are two messages, both before a compaction and after it, and each is
    /// copied by the next. Words sent again later are new.
    ///
    /// What would make it fail: the time and the words alone taken for the identity.
    #[test]
    fn the_same_words_are_a_copy_only_across_a_compaction() {
        let two = || [user("a", "01Z", "yes"), user("b", "01Z", "yes")];
        let mut lines = Vec::from(two());
        lines.push(boundary("02Z"));
        lines.extend([user("c", "01Z", "yes"), user("d", "01Z", "yes")]);
        lines.extend([user("e", "03Z", "yes"), user("f", "03Z", "yes")]);
        assert_eq!(
            copies(&lines),
            [false, false, false, true, true, false, false]
        );
    }

    /// **An answer and a call's result are known by their ids**, so one that was shortened is still a
    /// copy, though it names no original. The blocks of one answer are not copies of each other.
    ///
    /// What would make it fail: the content taken for the identity of either; or an answer's id
    /// alone taken for a copy, with no compaction between.
    #[test]
    fn a_shortened_answer_or_result_is_still_a_copy() {
        let answer = |text: &str| {
            json!({"type": "assistant", "timestamp": "01Z",
                "message": {"id": "m1", "content": [{"type": "text", "text": text}]}})
        };
        let result = |text: &str| {
            json!({"type": "user", "timestamp": "02Z", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": text}]}})
        };
        let lines = [
            answer("one block"),
            answer("another"),
            result("all of it"),
            boundary("03Z"),
            answer("another, cut"),
            result("cut"),
        ];
        assert_eq!(copies(&lines), [false, false, false, false, true, true]);
    }

    /// **A copy that names its original is one though its content was changed**, and a second copy
    /// of an original from before the read is one of the first.
    ///
    /// What would make it fail: `copyOf` not read, or only held against the `uuid`s in the read.
    #[test]
    fn a_copy_that_names_its_original_is_known_by_that() {
        let of = |mut v: Value, original: &str| {
            v["copyOf"] = original.into();
            v
        };
        let lines = [
            user("a", "01Z", "a long story"),
            boundary("02Z"),
            of(user("b", "01Z", "a long…"), "a"),
            of(user("c", "00Z", "as it was"), "not read"),
            boundary("03Z"),
            of(user("d", "00Z", "as it…"), "not read"),
        ];
        assert_eq!(copies(&lines), [false, false, true, false, false, true]);
    }
}
