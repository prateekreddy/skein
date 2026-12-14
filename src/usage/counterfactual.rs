//! What a token-saving technique would have saved, replayed from transcripts already on disk.
//!
//! The offline half of SKEIN-763's harness (the design is SKEIN-1072's, §2 "Offline
//! counterfactual"). **It spends nothing**: no model is called, and the only input is the
//! transcripts [`super`] already reads. For each technique it reports three numbers — what the
//! technique acts on today (the baseline), what removing it would have saved, and how many of
//! those removals would have been **wrong** (the unsafe count). The third is the one that can
//! fail, and it is why the first two are worth reading.
//!
//! # Only counts leave the transcript
//!
//! The property [`super`] keeps, kept the same way: [`Counterfactual`] holds integers, dollars and
//! two fixed labels per technique, and nothing that can carry a path, a command or a tool result.
//! A read's identity — its path, offset and limit — is hashed on the way in and only the hash is
//! held, in memory, for the length of one file. `nothing_from_the_transcript_reaches_the_report`
//! fails if a field ever carries text out.
//!
//! # The one technique so far: T5, "do not re-read what has not changed"
//!
//! A `Read` repeats when the same `(file_path, offset, limit, pages)` was read successfully earlier
//! in the same transcript. A repeat is **safe** to have skipped only when nothing between the two
//! reads could have changed the file or taken the first result out of the conversation:
//!
//! * `Edit`, `Write`, `MultiEdit`, `NotebookEdit` — of any path. The design's strict rule, and
//!   deliberately not narrowed to the same path: the point of the count is the case a naive
//!   dedupe gets wrong, so the rule errs towards calling a repeat unsafe.
//! * `Bash`, which can write any file (`sed -i`). This is the gap between the design's loose and
//!   strict counts — 360 repeats in its sample — and the reason the fixture that must fail is a
//!   `sed -i` followed by a re-read.
//! * `Agent` and `Task`, because a subagent can edit files too.
//! * A compaction, after which the first result is no longer in the conversation at all.
//!
//! **What it cannot see**: a file changed by something outside this transcript — another agent in
//! the same checkout, a person in an editor — and a tool from an MCP server that writes. Neither
//! leaves a mark this file can read, so the unsafe count is a floor, not a ceiling.
//!
//! The saving for a safe repeat is the whole of its result as it was recorded. The design found
//! the runtime already answering most unchanged re-reads with a short result, so that is the
//! honest counterfactual: what the repeat actually cost, not what a full read would have.
//!
//! # Characters become tokens by measurement, and the result is approximate
//!
//! A transcript records each tool result's text, not its token count. The tokens come from the
//! requests on either side of it: for two consecutive requests in one transcript, the second's
//! prompt (input + cache read + cache write) less the first's prompt and the first's output is
//! what was added between them. Over every gap that holds tool results and nothing else — no
//! person's text, no attachment, no compaction — the sum of those deltas over the sum of the
//! characters is one tokens-per-character figure, and every result is converted with it.
//!
//! It is **approximate** and is labelled so wherever it is shown: a request's output carries its
//! thinking, which a later prompt may not, and the runtime adds its own wrapping round each result.
//! A figure is printed with the number of gaps behind it, so a ratio taken from three gaps does not
//! read like one taken from three thousand.
//!
//! # Dollars, from [`super`]'s price table
//!
//! A tool result is paid for more than once. It is written to the cache by the request that first
//! carries it, then read from the cache by every later request in the transcript until a
//! compaction removes it. So a result of `t` tokens costs `t × (write + k × read)`, where `write`
//! is that first request's own rate (its 5-minute and 1-hour cache-write split, or the input rate
//! if it wrote nothing), `read` is the cache-read rate, and `k` is the number of requests after it
//! before the next compaction. A model the table does not know is never priced at zero: its tokens
//! go to [`Counterfactual::unpriced_tokens`].

use super::{
    merge_turn, price_of, turn_of, walk_jsonl, Notes, Price, Turn, PRICES_AS_OF,
    TRANSCRIPT_READ_CAP,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// What one slice of tool results amounts to: how many, how long, and what they cost.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub results: u64,
    pub chars: u64,
    /// Approximate: [`Counterfactual::tokens_per_char`] times `chars`, rounded.
    pub tokens: u64,
    /// Dollars, for the priced models only.
    pub cost: f64,
}

/// One technique through the replay.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Technique {
    /// `T5`. A label fixed in this file, never read from a transcript.
    pub id: String,
    /// What the technique does, fixed in this file.
    pub name: String,
    /// Every result the technique acts on.
    pub baseline: Measure,
    /// The results it would have removed and been right to.
    pub saving: Measure,
    /// The results a naive version would have removed and been wrong to. `results` is the unsafe
    /// count.
    pub unsafe_repeats: Measure,
    /// The unsafe count by what came between the two reads. A repeat with two kinds of change
    /// before it is counted under both, so these can sum to more than the unsafe count.
    pub unsafe_after: BTreeMap<String, u64>,
}

/// The replay's answer. Every field is a count, a dollar figure, a date or a label from this file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Counterfactual {
    pub prices_as_of: String,
    pub transcripts: u64,
    /// Distinct requests, after the `(message.id, requestId)` dedupe [`super`] uses.
    pub requests: u64,
    /// Every tool result, of any tool.
    pub tool_results: Measure,
    /// The measured ratio, or `None` when no gap qualified, in which case every token figure is 0.
    pub tokens_per_char: Option<f64>,
    /// How many gaps between consecutive requests the ratio was taken from.
    pub ratio_gaps: u64,
    /// Tool-result tokens carried by a model the price table does not know, priced at nothing and
    /// counted here instead.
    pub unpriced_tokens: u64,
    /// Results no later request carried: the transcript ends on them. Counted in tokens, not in
    /// dollars, because no request paid for them.
    pub never_sent: u64,
    pub notes: Notes,
    pub techniques: Vec<Technique>,
}

// ─────────────────────────────── T5's rule ───────────────────────────────

/// What came between two reads of the same thing that could make the second one different.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Edit,
    Bash,
    Agent,
    Compaction,
}

const CHANGES: [Change; 4] = [
    Change::Edit,
    Change::Bash,
    Change::Agent,
    Change::Compaction,
];

impl Change {
    fn label(self) -> &'static str {
        match self {
            Change::Edit => "edit or write",
            Change::Bash => "bash",
            Change::Agent => "subagent",
            Change::Compaction => "compaction",
        }
    }

    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// The change a tool call can make to a file the conversation has already read, if any.
fn change_of(tool: &str) -> Option<Change> {
    match tool {
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => Some(Change::Edit),
        "Bash" => Some(Change::Bash),
        "Agent" | "Task" => Some(Change::Agent),
        _ => None,
    }
}

/// What a tool result is, for T5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Not a `Read`.
    Other,
    /// A `Read` of something not read before in this transcript.
    FirstRead,
    /// A repeat with nothing in between.
    SafeRepeat,
    /// A repeat with a change in between: a bit per [`Change`].
    UnsafeRepeat(u8),
}

/// The identity of a read, hashed: `(file_path, offset, limit, pages)`. The text is never kept.
fn read_key(input: Option<&serde_json::Value>) -> u64 {
    let field = |k: &str| {
        input
            .and_then(|i| i.get(k))
            .map(|v| v.to_string())
            .unwrap_or_default()
    };
    let path = field("file_path");
    let rest = format!(
        "{}\u{1}{}\u{1}{}",
        field("offset"),
        field("limit"),
        field("pages")
    );
    super::fnv1a([&path, &rest])
}

/// The characters of a tool result's text, and whether it also carried a block that is not text.
///
/// An image, or the reference to a tool that a tool search answers with, costs tokens and has no
/// characters, so a gap holding one would inflate the ratio; the second value keeps such a gap
/// out of it. On one box's 990 transcripts it moved the ratio only from 0.461 to 0.459, so it is
/// not what makes that ratio high; dense code and JSON in the results are the likelier reason, and
/// that is untested.
fn result_chars(content: Option<&serde_json::Value>) -> (u64, bool) {
    match content {
        Some(serde_json::Value::String(s)) => (s.chars().count() as u64, false),
        Some(serde_json::Value::Array(blocks)) => {
            let mut chars = 0;
            let mut other = false;
            for b in blocks {
                match b.get("text").and_then(|t| t.as_str()) {
                    Some(t) if b.get("type").and_then(|t| t.as_str()) == Some("text") => {
                        chars += t.chars().count() as u64
                    }
                    _ => other = true,
                }
            }
            (chars, other)
        }
        _ => (0, false),
    }
}

// ─────────────────────────────── one transcript ───────────────────────────────

/// One tool result, reduced to what the totals need.
struct ResultRow {
    chars: u64,
    /// Index into [`Replayed::requests`] of the request that first carried it.
    carried_by: usize,
    class: Class,
}

/// One transcript, replayed.
#[derive(Default)]
struct Replayed {
    /// Request keys in the order each first appeared.
    requests: Vec<u64>,
    turns: HashMap<u64, Turn>,
    /// Per request, how many compactions came before it.
    epoch: Vec<u32>,
    /// Per request, the characters of tool results between it and the next one, and whether
    /// anything else came between them too.
    gap_chars: Vec<u64>,
    gap_dirty: Vec<bool>,
    results: Vec<ResultRow>,
}

impl Replayed {
    fn dirty(&mut self) {
        if let Some(d) = self.gap_dirty.last_mut() {
            *d = true;
        }
    }

    /// `(prompt, output)` of request `i`, in tokens.
    fn sizes(&self, i: usize) -> (u64, u64) {
        let t = &self.turns[&self.requests[i]].tokens;
        (t.input + t.cache_read + t.cache_write, t.output)
    }

    /// `(tokens added, characters of tool results)` summed over every gap that held tool results
    /// and nothing else, and how many gaps that was.
    fn ratio_parts(&self) -> (u64, u64, u64) {
        let (mut tokens, mut chars, mut gaps) = (0, 0, 0);
        for i in 0..self.requests.len().saturating_sub(1) {
            if self.gap_dirty[i] || self.gap_chars[i] == 0 {
                continue;
            }
            let (p0, o0) = self.sizes(i);
            let (p1, _) = self.sizes(i + 1);
            let Some(delta) = p1.checked_sub(p0 + o0).filter(|d| *d > 0) else {
                continue;
            };
            tokens += delta;
            chars += self.gap_chars[i];
            gaps += 1;
        }
        (tokens, chars, gaps)
    }
}

fn replay_one(body: &str, notes: &mut Notes) -> Replayed {
    let mut r = Replayed::default();
    let mut seq: u64 = 0;
    let mut epoch: u32 = 0;
    let mut last_change: [Option<u64>; 4] = [None; 4];
    // A read key → the sequence number of the read whose result the conversation now holds.
    let mut held: HashMap<u64, u64> = HashMap::new();
    // A tool-use id, hashed → (class, read key and sequence number if a Read).
    let mut pending: HashMap<u64, (Class, Option<(u64, u64)>)> = HashMap::new();

    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                notes.unparsable_lines += 1;
                continue;
            }
        };
        let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let content = v.get("message").and_then(|m| m.get("content"));
        match kind {
            "assistant" => {
                if let Some(turn) = turn_of(&v, notes) {
                    if !r.turns.contains_key(&turn.key) {
                        r.requests.push(turn.key);
                        r.epoch.push(epoch);
                        r.gap_chars.push(0);
                        r.gap_dirty.push(false);
                    }
                    merge_turn(&mut r.turns, turn, notes);
                }
                let blocks = content.and_then(|c| c.as_array());
                for block in blocks.into_iter().flatten() {
                    if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                        continue;
                    }
                    seq += 1;
                    let name = block.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    if let Some(c) = change_of(name) {
                        last_change[c as usize] = Some(seq);
                    }
                    let (class, read) = if name == "Read" {
                        let key = read_key(block.get("input"));
                        let class = match held.get(&key) {
                            None => Class::FirstRead,
                            Some(&at) => {
                                let mask = CHANGES
                                    .iter()
                                    .filter(|c| last_change[**c as usize].is_some_and(|s| s > at))
                                    .fold(0u8, |m, c| m | c.bit());
                                if mask == 0 {
                                    Class::SafeRepeat
                                } else {
                                    Class::UnsafeRepeat(mask)
                                }
                            }
                        };
                        (class, Some((key, seq)))
                    } else {
                        (Class::Other, None)
                    };
                    let id = block.get("id").and_then(|i| i.as_str()).unwrap_or("");
                    pending.insert(super::fnv1a([id, ""]), (class, read));
                }
            }
            "user" => {
                if v.get("isCompactSummary").and_then(|b| b.as_bool()) == Some(true) {
                    seq += 1;
                    epoch += 1;
                    last_change[Change::Compaction as usize] = Some(seq);
                    r.dirty();
                    continue;
                }
                let Some(blocks) = content.and_then(|c| c.as_array()) else {
                    // A person's message as a plain string.
                    r.dirty();
                    continue;
                };
                for block in blocks {
                    if block.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                        r.dirty();
                        continue;
                    }
                    let id = block
                        .get("tool_use_id")
                        .and_then(|i| i.as_str())
                        .unwrap_or("");
                    let (class, read) = pending
                        .remove(&super::fnv1a([id, ""]))
                        .unwrap_or((Class::Other, None));
                    let (chars, not_text) = result_chars(block.get("content"));
                    if not_text {
                        r.dirty();
                    }
                    let failed = block.get("is_error").and_then(|e| e.as_bool()) == Some(true);
                    if let (Some((key, at)), false) = (read, failed) {
                        held.insert(key, at);
                    }
                    if let Some(g) = r.gap_chars.last_mut() {
                        *g += chars;
                    }
                    r.results.push(ResultRow {
                        chars,
                        carried_by: r.requests.len(),
                        class,
                    });
                }
            }
            "system" if v.get("subtype").and_then(|s| s.as_str()) == Some("compact_boundary") => {
                seq += 1;
                epoch += 1;
                last_change[Change::Compaction as usize] = Some(seq);
                r.dirty();
            }
            "attachment" => r.dirty(),
            _ => {}
        }
    }
    r
}

// ─────────────────────────────── the totals ───────────────────────────────

/// Dollars per token of a result first carried by `turn`, read by `later` requests after it.
fn per_token(p: &Price, turn: &Turn, later: u64) -> f64 {
    let t = &turn.tokens;
    let write = if t.cache_write == 0 {
        p.input
    } else {
        let unattributed = t.unattributed_write();
        (t.cache_write_5m as f64 * p.cache_write_5m
            + t.cache_write_1h as f64 * p.cache_write_1h
            + unattributed as f64 * p.cache_write_5m)
            / t.cache_write as f64
    };
    (write + later as f64 * p.cache_read) / 1_000_000.0
}

fn add(m: &mut Measure, chars: u64, cost: f64) {
    m.results += 1;
    m.chars += chars;
    m.cost += cost;
}

/// Replay transcript bodies and total them. The seam the tests drive, below the filesystem.
#[cfg(test)]
fn replay_bodies<'a>(bodies: impl IntoIterator<Item = &'a str>) -> Counterfactual {
    let mut notes = Notes::default();
    let replayed: Vec<Replayed> = bodies
        .into_iter()
        .map(|b| replay_one(b, &mut notes))
        .collect();
    total(replayed, notes)
}

fn total(replayed: Vec<Replayed>, notes: Notes) -> Counterfactual {
    let (mut ratio_tokens, mut ratio_chars, mut ratio_gaps) = (0u64, 0u64, 0u64);
    for r in &replayed {
        let (t, c, g) = r.ratio_parts();
        ratio_tokens += t;
        ratio_chars += c;
        ratio_gaps += g;
    }
    let ratio = (ratio_chars > 0).then(|| ratio_tokens as f64 / ratio_chars as f64);
    let tokens_of = |chars: u64| ratio.map_or(0.0, |k| chars as f64 * k);

    let mut out = Counterfactual {
        prices_as_of: PRICES_AS_OF.to_string(),
        transcripts: replayed.len() as u64,
        tokens_per_char: ratio,
        ratio_gaps,
        notes,
        ..Default::default()
    };
    let mut t5 = Technique {
        id: "T5".into(),
        name: "do not re-read what has not changed".into(),
        ..Default::default()
    };
    for c in CHANGES {
        t5.unsafe_after.insert(c.label().to_string(), 0);
    }
    // Tokens are summed unrounded and rounded once, so a thousand short results do not each lose
    // half a token.
    let (mut all_t, mut base_t, mut save_t, mut unsafe_t, mut unpriced_t) =
        (0.0, 0.0, 0.0, 0.0, 0.0);

    for r in &replayed {
        out.requests += r.requests.len() as u64;
        // Per request, how many later requests share its compaction epoch.
        let mut later = vec![0u64; r.requests.len()];
        for i in (0..r.requests.len()).rev() {
            if i + 1 < r.requests.len() && r.epoch[i + 1] == r.epoch[i] {
                later[i] = later[i + 1] + 1;
            }
        }
        for row in &r.results {
            let tokens = tokens_of(row.chars);
            let cost = match r.requests.get(row.carried_by) {
                None => {
                    out.never_sent += 1;
                    0.0
                }
                Some(key) => {
                    let turn = &r.turns[key];
                    match price_of(&turn.model) {
                        Some(p) => tokens * per_token(&p, turn, later[row.carried_by]),
                        None => {
                            unpriced_t += tokens;
                            0.0
                        }
                    }
                }
            };
            add(&mut out.tool_results, row.chars, cost);
            all_t += tokens;
            if row.class == Class::Other {
                continue;
            }
            add(&mut t5.baseline, row.chars, cost);
            base_t += tokens;
            match row.class {
                Class::SafeRepeat => {
                    add(&mut t5.saving, row.chars, cost);
                    save_t += tokens;
                }
                Class::UnsafeRepeat(mask) => {
                    add(&mut t5.unsafe_repeats, row.chars, cost);
                    unsafe_t += tokens;
                    for c in CHANGES.iter().filter(|c| mask & c.bit() != 0) {
                        *t5.unsafe_after.entry(c.label().to_string()).or_default() += 1;
                    }
                }
                _ => {}
            }
        }
    }
    out.tool_results.tokens = all_t.round() as u64;
    t5.baseline.tokens = base_t.round() as u64;
    t5.saving.tokens = save_t.round() as u64;
    t5.unsafe_repeats.tokens = unsafe_t.round() as u64;
    out.unpriced_tokens = unpriced_t.round() as u64;
    out.techniques.push(t5);
    out
}

/// Replay every transcript under each of `roots`, at any depth, subagent files included.
///
/// Each file is its own conversation, as it is to the runtime: a subagent's reads are not repeats
/// of its parent's, because the subagent never saw them.
pub fn replay(roots: &[PathBuf]) -> Counterfactual {
    let mut notes = Notes::default();
    let mut files = Vec::new();
    for root in roots {
        walk_jsonl(root, &mut files, &mut notes);
    }
    let mut replayed = Vec::with_capacity(files.len());
    for (path, _, _) in &files {
        match crate::boxfile::read_text(path, TRANSCRIPT_READ_CAP) {
            Ok(body) => replayed.push(replay_one(&body, &mut notes)),
            Err(_) => notes.unreadable_files += 1,
        }
    }
    total(replayed, notes)
}

/// [`replay`] over every box's transcripts, the same directories [`super::refresh`] reads.
pub fn replay_fleet() -> Counterfactual {
    let roots: Vec<PathBuf> = super::box_roots().into_iter().map(|(_, p)| p).collect();
    replay(&roots)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "TRANSCRIPT-TEXT-MUST-NOT-LEAVE";
    const MODEL: &str = "claude-opus-5";

    /// One assistant record: a request with the given prompt and output size, and its tool calls.
    fn request(n: u32, prompt: u64, output: u64, tools: serde_json::Value) -> String {
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-12-01T12:00:00.000Z",
            "requestId": format!("req_{n}"),
            "message": {
                "id": format!("msg_{n}"),
                "model": MODEL,
                "content": tools,
                "usage": {
                    "input_tokens": 0,
                    "output_tokens": output,
                    "cache_read_input_tokens": prompt,
                    "cache_creation_input_tokens": 0,
                }
            }
        })
        .to_string()
    }

    fn tool_use(id: &str, name: &str, input: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"type": "tool_use", "id": id, "name": name, "input": input})
    }

    fn result(id: &str, text: &str) -> String {
        serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": text}
            ]}
        })
        .to_string()
    }

    /// 400 characters, the file's contents as the Read returned them.
    fn contents() -> String {
        format!("{SECRET}{}", "x".repeat(400 - SECRET.len()))
    }

    fn read(id: &str) -> serde_json::Value {
        tool_use(
            id,
            "Read",
            serde_json::json!({"file_path": format!("/w/{SECRET}.rs")}),
        )
    }

    /// Read a file, `sed -i` it through Bash, read it again. Request 1's prompt is 1,000 tokens and
    /// its output 10; the 400-character result then grows request 2's prompt by 100, so the
    /// measured ratio is 0.25 tokens per character.
    fn sed_then_reread() -> String {
        let sed = format!("sed -i s/{SECRET}/y/ /w/{SECRET}.rs");
        [
            request(1, 1_000, 10, serde_json::json!([read("t1")])),
            result("t1", &contents()),
            request(
                2,
                1_110,
                10,
                serde_json::json!([tool_use("t2", "Bash", serde_json::json!({"command": sed}))]),
            ),
            result("t2", ""),
            request(3, 1_130, 10, serde_json::json!([read("t3")])),
            result("t3", &contents()),
            request(4, 1_240, 10, serde_json::json!([])),
        ]
        .join("\n")
    }

    /// The same file read twice, with only a `Grep` between: nothing that could change it.
    fn reads_only() -> String {
        [
            request(1, 1_000, 10, serde_json::json!([read("t1")])),
            result("t1", &contents()),
            request(
                2,
                1_110,
                10,
                serde_json::json!([tool_use(
                    "t2",
                    "Grep",
                    serde_json::json!({"pattern": SECRET})
                )]),
            ),
            result("t2", ""),
            request(3, 1_130, 10, serde_json::json!([read("t3")])),
            result("t3", &contents()),
            request(4, 1_240, 10, serde_json::json!([])),
        ]
        .join("\n")
    }

    fn t5(report: &Counterfactual) -> &Technique {
        report.techniques.iter().find(|t| t.id == "T5").unwrap()
    }

    /// Fails if Bash stops counting as a change: the re-read after `sed -i` then reads as a safe
    /// saving, which is exactly the stale file a naive dedupe would serve.
    #[test]
    fn a_reread_after_sed_through_bash_is_unsafe() {
        let report = replay_bodies([sed_then_reread().as_str()]);
        let t = t5(&report);
        assert_eq!(t.baseline.results, 2, "both reads are T5's baseline");
        assert_eq!(
            t.unsafe_repeats.results, 1,
            "the re-read after `sed -i` must be UNSAFE: {t:?}"
        );
        assert_eq!(t.saving.results, 0, "and must not be counted as a saving");
        assert_eq!(t.unsafe_after["bash"], 1, "and Bash is what made it unsafe");
    }

    /// Fails if a repeat with nothing between is not counted as a saving — for instance if `Read`
    /// itself, or `Grep`, counted as a change — or if the tokens stop coming from the measured
    /// delta between requests.
    #[test]
    fn a_reread_with_only_reads_between_is_a_safe_saving() {
        let report = replay_bodies([reads_only().as_str()]);
        let t = t5(&report);
        assert_eq!(
            t.saving.results, 1,
            "the repeat with only a Grep between is safe: {t:?}"
        );
        assert_eq!(t.unsafe_repeats.results, 0);
        // Two gaps qualify, one after each read, each 100 tokens over 400 characters; the gap after
        // the empty Grep result is skipped for having no characters. So 0.25 exactly, and the
        // repeat is 100 tokens.
        assert_eq!(report.tokens_per_char, Some(0.25));
        assert_eq!(t.saving.tokens, 100);
        assert!(t.saving.cost > 0.0, "a priced model's saving has a cost");
        assert_eq!(report.unpriced_tokens, 0);
    }

    /// Fails if any field of the report carries text from the transcript: the file path, the
    /// command or the file's contents, all of which hold the secret.
    #[test]
    fn nothing_from_the_transcript_reaches_the_report() {
        let a = sed_then_reread();
        let b = reads_only();
        assert!(a.contains(SECRET) && b.contains(SECRET));
        let report = replay_bodies([a.as_str(), b.as_str()]);
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains(SECRET),
            "transcript text reached the report: {json}"
        );
        assert!(!json.contains("/w/"), "a path reached the report: {json}");
        assert_eq!(
            report.tool_results.results, 6,
            "the counts did come through"
        );
    }
}
