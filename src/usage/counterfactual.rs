//! What a token-saving technique would have saved, replayed from transcripts already on disk.
//!
//! The offline half of SKEIN-763's harness (the design is SKEIN-1072's §2 "Offline
//! counterfactual"). **It spends nothing**: no model is called, and the only input is the
//! transcripts [`super`] already reads. For each technique it reports three numbers — what the
//! technique acts on today (the baseline), what it would have saved, and how many cases show it
//! failing (the unsafe count). The third is the one that can fail, and it is why the first two are
//! worth reading. Nothing here enforces anything: it counts.
//!
//! # Only counts leave the transcript
//!
//! The property [`super`] keeps, kept the same way: [`Counterfactual`] holds integers, dollars and
//! labels fixed in this file, and nothing that can carry a path, a command or a tool result. A
//! read's identity — its path, offset and limit — is hashed on the way in and only the hash is
//! held. The one exception is T6's, below: the part of a path from its first skipped directory on,
//! held in memory for the length of one file so a later Bash command can be searched for it, and
//! never written into the report. `nothing_from_the_transcript_reaches_the_report` fails if a field
//! ever carries text out.
//!
//! # T5, "do not re-read what has not changed"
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
//! # T6, "skip knowably irrelevant paths"
//!
//! A `Read`, `Grep`, `Glob` or `LS` whose path has a directory named in `docs/not-ours.txt` —
//! version control, installed dependencies, build output, the `upstream/` submodule — is what a
//! `PreToolUse` hook would deny. This file
//! embeds that list when skein is built, because `skein usage` runs where the checkout may not be.
//!
//! The baseline is every such result; it is a **ceiling**, since a denial still costs its own short
//! refusal. A skip is **unsafe** when a later `Bash` command in the same transcript names the same
//! path — the part from its first skipped directory on, so an absolute path in the `Read` still
//! matches a relative one in `cat` — because that is the agent going round the denial to get what
//! it needed. A `Grep` over `node_modules` followed by any command mentioning `node_modules` is
//! counted unsafe: the rule errs towards it, as T5's does.
//!
//! # T7, "read the part, not the whole"
//!
//! Measured where agents already read a part: a `Read` with an `offset` or a `limit`. The runtime
//! records how many lines the part had and how many the file had (`toolUseResult.file.numLines`
//! and `totalLines`), so the whole file's size is the part's characters scaled by the line ratio —
//! derived from the transcript, not a truncation threshold anyone chose. A whole-file read does not
//! return a whole file of any size, though: the runtime cuts it off at its own limit. So no whole
//! file is counted larger than the most any whole-file `Read` in the same transcripts returned
//! ([`Counterfactual::t7_whole_cap`]), which is that limit as measured rather than as remembered.
//! The baseline is what those files would have cost read whole; the saving is the whole less the
//! part.
//!
//! A part is **unsafe** when a whole-file `Read` (no `offset`, `limit` or `pages`) of the same path
//! follows it within [`Params::t7_within`] requests: the part was not enough, its tokens were spent
//! for nothing, and the unsafe figure is those tokens — what the technique loses, to be set against
//! its saving ("Read tokens net of the follow-up reads"). An unsafe part is not also counted as a
//! saving. The default is [`T7_WITHIN`]: wide enough for the agent to read the part, act on it, and
//! come back, narrow enough that a whole read many steps later — usually after an edit, for a
//! different reason — is not blamed on the part. It is a parameter so the sensitivity can be read
//! rather than argued.
//!
//! # T8, "compaction quality"
//!
//! The baseline is every `Read` after a compaction. One is **unsafe** when it reads a file the
//! conversation had read before the latest compaction and not since: the compaction did not carry
//! what the agent needed, which is the failure signal a `PreCompact` hook must not make worse.
//! Only the first such read of a file per compaction counts; a repeat after that is T5's.
//!
//! The saving is a ceiling drawn **from those same re-reads**: the ones of a file nothing could
//! have changed since its last read before the compaction (no edit, Bash or subagent between),
//! which a compaction that carried the file forward would have spared and been right to. A re-read
//! of a file that might have changed was needed whatever the compaction kept. So for T8 the saving
//! is part of the unsafe figure, not apart from it, and [`Technique::unsafe_by`] splits the two.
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
//! before the next compaction. A model priced by prompt length (Claude Haiku 5.5) pays each request
//! at that request's own card: the write at the first request's, and each of the `k` reads at the
//! reading request's. A model the table does not know is never priced at zero: its tokens go to
//! [`Counterfactual::unpriced_tokens`].

use super::{
    long_prompt, merge_turn, price_of, turn_of, walk_jsonl, Lines, Notes, Turn, LINE_CAP,
    PRICES_AS_OF,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// T7's default window, in requests: a whole-file read this soon after a partial read of the same
/// file says the part was not enough. Why ten is argued in the module's T7 section.
pub const T7_WITHIN: u64 = 10;

/// What the replay can be asked to vary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    /// T7's window: a whole-file `Read` at most this many requests after a partial one is unsafe.
    pub t7_within: u64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            t7_within: T7_WITHIN,
        }
    }
}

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
    /// What counts as unsafe for this technique, fixed in this file (with T7's window in it).
    pub unsafe_rule: String,
    /// Every result the technique acts on.
    pub baseline: Measure,
    /// What the technique would have saved, and been right to.
    pub saving: Measure,
    /// The cases that show the technique failing. `results` is the unsafe count.
    pub unsafe_cases: Measure,
    /// The unsafe count split by kind, labels fixed in this file: for T5 what came between the two
    /// reads (a repeat with two kinds before it is counted under both, so these can sum to more),
    /// for T8 whether the file could have changed. Empty where there is no split.
    pub unsafe_by: BTreeMap<String, u64>,
}

/// The replay's answer. Every field is a count, a dollar figure, a date or a label from this file,
/// except [`Counterfactual::skipped`], which names transcript files — the runtime's own path for a
/// conversation, never text from inside one.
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
    /// T7's window, in requests, this report was taken with.
    pub t7_within: u64,
    /// The most characters any whole-file `Read` in these transcripts returned: T7 counts no
    /// whole file as larger, because the runtime would not have returned more. 0 when there was
    /// no whole-file read to measure, and then nothing is capped.
    pub t7_whole_cap: u64,
    pub notes: Notes,
    pub techniques: Vec<Technique>,
    /// Every transcript not counted in full, by path: one that could not be read at all, or one
    /// with a line longer than `LINE_CAP` passed over. The text report names each one, because a
    /// count in `notes` is all `--json` ever said about a 596 MB transcript left out (SKEIN-1846).
    pub skipped: Vec<Skipped>,
}

/// A transcript the replay did not count in full.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: String,
    /// Its length when the walk listed it.
    pub bytes: u64,
    /// What was left out of it, as a person reads it.
    pub what: String,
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

/// The file a read is of, hashed, whatever part of it was read.
fn file_key(input: Option<&serde_json::Value>) -> u64 {
    let path = input
        .and_then(|i| i.get("file_path"))
        .and_then(|p| p.as_str())
        .unwrap_or("");
    super::fnv1a([path, "file"])
}

/// Whether a `Read` asked for a part of the file: an `offset`, a `limit` or `pages`, set.
fn is_partial(input: Option<&serde_json::Value>) -> bool {
    ["offset", "limit", "pages"]
        .iter()
        .any(|k| input.and_then(|i| i.get(*k)).is_some_and(|v| !v.is_null()))
}

// ─────────────────────────────── T6's list ───────────────────────────────

/// `docs/not-ours.txt`, the one list of directories that are not a repository's own text.
const NOT_OURS_TXT: &str = include_str!("../../docs/not-ours.txt");

fn not_ours() -> impl Iterator<Item = &'static str> {
    NOT_OURS_TXT
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// The part of `path` from its first directory in [`NOT_OURS_TXT`] on, or `None` if it has none.
fn not_ours_tail(path: &str) -> Option<&str> {
    let mut start = 0;
    for part in path.split('/') {
        if not_ours().any(|n| n == part) {
            return Some(path[start..].trim_end_matches('/'));
        }
        start += part.len() + 1;
    }
    None
}

/// The tools T6 would deny, and the path each was given.
fn skippable_path<'a>(tool: &str, input: Option<&'a serde_json::Value>) -> Option<&'a str> {
    let key = match tool {
        "Read" => "file_path",
        "Grep" | "Glob" | "LS" => "path",
        _ => return None,
    };
    input?.get(key)?.as_str()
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

/// `(numLines, totalLines)` the runtime recorded for a `Read`, when both are there and make sense.
fn line_counts(record: &serde_json::Value) -> Option<(u64, u64)> {
    let file = record.get("toolUseResult")?.get("file")?;
    let num = file.get("numLines")?.as_u64()?;
    let total = file.get("totalLines")?.as_u64()?;
    (num > 0 && total >= num).then_some((num, total))
}

// ─────────────────────────────── one transcript ───────────────────────────────

/// For T8, what a `Read` after a compaction is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterCompaction {
    /// Of a file not read before the latest compaction.
    Fresh,
    /// Of a file read before it and not since; `true` when nothing could have changed the file
    /// since that read.
    Reread(bool),
}

/// One tool result, reduced to what the totals need.
struct ResultRow {
    chars: u64,
    /// Index into [`Replayed::requests`] of the request that first carried it.
    carried_by: usize,
    class: Class,
    /// T6: `Some` when the result came from a path T6 would skip, `true` once a later Bash
    /// command named that path.
    skipped: Option<bool>,
    /// T7: for a partial read, the whole file's characters, and whether a whole read followed.
    part: Option<(u64, bool)>,
    /// T8: `Some` for a `Read` after a compaction.
    after_compaction: Option<AfterCompaction>,
}

/// What a tool call left to be filled in by its result.
struct Pending {
    class: Class,
    /// For a `Read`: its key and sequence number, and its file's key.
    read: Option<(u64, u64, u64)>,
    /// T6: the skipped part of the path, held only until the transcript ends.
    skipped: Option<String>,
    /// T7: a partial read, and the request it was asked in.
    partial_at: Option<usize>,
    after_compaction: Option<AfterCompaction>,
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
    /// The most characters a successful whole-file `Read` returned.
    whole_max: u64,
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

fn replay_one<R: std::io::BufRead>(
    lines: &mut Lines<R>,
    params: Params,
    notes: &mut Notes,
) -> std::io::Result<Replayed> {
    let mut r = Replayed::default();
    let mut seen = crate::readagain::ReadAgain::default();
    let mut seq: u64 = 0;
    let mut epoch: u32 = 0;
    let mut last_change: [Option<u64>; 4] = [None; 4];
    // A read key → the sequence number of the read whose result the conversation now holds.
    let mut held: HashMap<u64, u64> = HashMap::new();
    // A file key → the compaction epoch and sequence number of its latest successful read.
    let mut file_read: HashMap<u64, (u32, u64)> = HashMap::new();
    // A tool-use id, hashed → what its result needs.
    let mut pending: HashMap<u64, Pending> = HashMap::new();
    // T6: skipped results no Bash command has named yet, as (path tail, row).
    let mut skipped_open: Vec<(String, usize)> = Vec::new();
    // T7: a file key → its partial reads not yet followed by a whole one, as (request, row).
    let mut parts_open: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();

    while let Some(line) = lines.next_line(notes)? {
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                notes.unparsable_lines += 1;
                continue;
            }
        };
        // A call and its result that a compaction wrote again were made once.
        if seen.is_copy(&v) {
            continue;
        }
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
                let request = r.requests.len().saturating_sub(1);
                let blocks = content.and_then(|c| c.as_array());
                for block in blocks.into_iter().flatten() {
                    if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                        continue;
                    }
                    seq += 1;
                    let name = block.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    let input = block.get("input");
                    if let Some(c) = change_of(name) {
                        last_change[c as usize] = Some(seq);
                    }
                    if name == "Bash" {
                        let command = input
                            .and_then(|i| i.get("command"))
                            .and_then(|c| c.as_str())
                            .unwrap_or("");
                        skipped_open.retain(|(tail, row)| {
                            let named = command.contains(tail.as_str());
                            if named {
                                r.results[*row].skipped = Some(true);
                            }
                            !named
                        });
                    }
                    let mut p = Pending {
                        class: Class::Other,
                        read: None,
                        skipped: skippable_path(name, input)
                            .and_then(not_ours_tail)
                            .map(str::to_string),
                        partial_at: None,
                        after_compaction: None,
                    };
                    if name == "Read" {
                        let key = read_key(input);
                        let file = file_key(input);
                        let changed_since = |at: u64| {
                            CHANGES
                                .iter()
                                .filter(|c| last_change[**c as usize].is_some_and(|s| s > at))
                                .fold(0u8, |m, c| m | c.bit())
                        };
                        p.class = match held.get(&key) {
                            None => Class::FirstRead,
                            Some(&at) => match changed_since(at) {
                                0 => Class::SafeRepeat,
                                mask => Class::UnsafeRepeat(mask),
                            },
                        };
                        p.read = Some((key, seq, file));
                        if epoch > 0 {
                            p.after_compaction = Some(match file_read.get(&file) {
                                Some(&(e, at)) if e < epoch => {
                                    // Every change but the compaction itself, which is the
                                    // point here rather than a reason the file differs.
                                    let edits = Change::Compaction.bit() - 1;
                                    AfterCompaction::Reread(changed_since(at) & edits == 0)
                                }
                                _ => AfterCompaction::Fresh,
                            });
                        }
                        if is_partial(input) {
                            p.partial_at = Some(request);
                        } else if let Some(parts) = parts_open.remove(&file) {
                            for (at, row) in parts {
                                if request.saturating_sub(at) as u64 <= params.t7_within {
                                    if let Some((_, followed)) = r.results[row].part.as_mut() {
                                        *followed = true;
                                    }
                                }
                            }
                        }
                    }
                    let id = block.get("id").and_then(|i| i.as_str()).unwrap_or("");
                    pending.insert(super::fnv1a([id, ""]), p);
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
                // The runtime's own record of a result (`toolUseResult`) is per record, so it is
                // read only when the record holds one result.
                let single = blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
                    .count()
                    == 1;
                for block in blocks {
                    if block.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                        r.dirty();
                        continue;
                    }
                    let id = block
                        .get("tool_use_id")
                        .and_then(|i| i.as_str())
                        .unwrap_or("");
                    let p = pending.remove(&super::fnv1a([id, ""]));
                    let (chars, not_text) = result_chars(block.get("content"));
                    if not_text {
                        r.dirty();
                    }
                    let failed = block.get("is_error").and_then(|e| e.as_bool()) == Some(true);
                    let row = r.results.len();
                    let mut out = ResultRow {
                        chars,
                        carried_by: r.requests.len(),
                        class: Class::Other,
                        skipped: None,
                        part: None,
                        after_compaction: None,
                    };
                    if let Some(p) = p {
                        out.class = p.class;
                        out.after_compaction = p.after_compaction;
                        if let Some(tail) = p.skipped {
                            out.skipped = Some(false);
                            skipped_open.push((tail, row));
                        }
                        if let (Some((key, at, file)), false) = (p.read, failed) {
                            held.insert(key, at);
                            file_read.insert(file, (epoch, at));
                            let lines = single.then(|| line_counts(&v)).flatten();
                            if let (Some(asked_in), Some((num, total))) = (p.partial_at, lines) {
                                let whole = (chars as u128 * total as u128 / num as u128) as u64;
                                out.part = Some((whole, false));
                                parts_open.entry(file).or_default().push((asked_in, row));
                            }
                            if p.partial_at.is_none() {
                                r.whole_max = r.whole_max.max(chars);
                            }
                        }
                    }
                    if let Some(g) = r.gap_chars.last_mut() {
                        *g += chars;
                    }
                    r.results.push(out);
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
    Ok(r)
}

// ─────────────────────────────── the totals ───────────────────────────────

/// Dollars per token of a result first carried by `turn`, read by `later` requests after it, of
/// which `later_long` paid the model's higher card. `None` for a model the table does not know.
fn per_token(turn: &Turn, later: u64, later_long: u64) -> Option<f64> {
    let p = &price_of(&turn.model, long_prompt(&turn.model, &turn.tokens))?;
    let read_long = price_of(&turn.model, true)?.cache_read;
    let read_short = price_of(&turn.model, false)?.cache_read;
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
    let reads = (later - later_long) as f64 * read_short + later_long as f64 * read_long;
    Some((write + reads) / 1_000_000.0)
}

/// A [`Measure`] being summed. Tokens are summed unrounded and rounded once, so a thousand short
/// results do not each lose half a token.
#[derive(Default)]
struct Tally {
    m: Measure,
    tokens: f64,
}

impl Tally {
    /// `chars` characters at `k` tokens per character and `rate` dollars per token.
    fn add(&mut self, chars: u64, k: f64, rate: f64) {
        let tokens = chars as f64 * k;
        self.m.results += 1;
        self.m.chars += chars;
        self.m.cost += tokens * rate;
        self.tokens += tokens;
    }

    fn done(mut self) -> Measure {
        self.m.tokens = self.tokens.round() as u64;
        self.m
    }
}

/// One technique's three tallies, and its split.
#[derive(Default)]
struct Tallies {
    baseline: Tally,
    saving: Tally,
    unsafe_cases: Tally,
    unsafe_by: BTreeMap<String, u64>,
}

impl Tallies {
    fn done(self, id: &str, name: &str, unsafe_rule: String) -> Technique {
        Technique {
            id: id.into(),
            name: name.into(),
            unsafe_rule,
            baseline: self.baseline.done(),
            saving: self.saving.done(),
            unsafe_cases: self.unsafe_cases.done(),
            unsafe_by: self.unsafe_by,
        }
    }
}

/// Replay transcript bodies and total them. The seam the tests drive, below the filesystem.
#[cfg(test)]
fn replay_bodies<'a>(bodies: impl IntoIterator<Item = &'a str>, params: Params) -> Counterfactual {
    let mut notes = Notes::default();
    let replayed: Vec<Replayed> = bodies
        .into_iter()
        .map(|b| replay_one(&mut Lines::new(b.as_bytes()), params, &mut notes).unwrap())
        .collect();
    total(replayed, params, notes)
}

fn total(replayed: Vec<Replayed>, params: Params, notes: Notes) -> Counterfactual {
    let (mut ratio_tokens, mut ratio_chars, mut ratio_gaps) = (0u64, 0u64, 0u64);
    for r in &replayed {
        let (t, c, g) = r.ratio_parts();
        ratio_tokens += t;
        ratio_chars += c;
        ratio_gaps += g;
    }
    let ratio = (ratio_chars > 0).then_some(ratio_tokens as f64 / ratio_chars as f64);
    let k = ratio.unwrap_or(0.0);
    let whole_cap = replayed.iter().map(|r| r.whole_max).max().unwrap_or(0);
    let capped = |whole: u64| match whole_cap {
        0 => whole,
        cap => whole.min(cap),
    };

    let mut out = Counterfactual {
        prices_as_of: PRICES_AS_OF.to_string(),
        transcripts: replayed.len() as u64,
        tokens_per_char: ratio,
        ratio_gaps,
        t7_within: params.t7_within,
        t7_whole_cap: whole_cap,
        notes,
        ..Default::default()
    };
    let (mut all, mut unpriced) = (Tally::default(), 0.0);
    let (mut t5, mut t6, mut t7, mut t8) = (
        Tallies::default(),
        Tallies::default(),
        Tallies::default(),
        Tallies::default(),
    );
    for c in CHANGES {
        t5.unsafe_by.insert(c.label().to_string(), 0);
    }
    const UNCHANGED: &str = "file unchanged since";
    const CHANGED: &str = "file may have changed since";
    t8.unsafe_by.insert(UNCHANGED.into(), 0);
    t8.unsafe_by.insert(CHANGED.into(), 0);

    for r in &replayed {
        out.requests += r.requests.len() as u64;
        // Per request, how many later requests share its compaction epoch, and how many of those
        // paid their model's higher card.
        let mut later = vec![0u64; r.requests.len()];
        let mut later_long = vec![0u64; r.requests.len()];
        for i in (0..r.requests.len()).rev() {
            if i + 1 < r.requests.len() && r.epoch[i + 1] == r.epoch[i] {
                let next = &r.turns[&r.requests[i + 1]];
                later[i] = later[i + 1] + 1;
                later_long[i] =
                    later_long[i + 1] + u64::from(long_prompt(&next.model, &next.tokens));
            }
        }
        for row in &r.results {
            // Dollars per token for this result.
            let rate = match r.requests.get(row.carried_by) {
                None => {
                    out.never_sent += 1;
                    0.0
                }
                Some(key) => {
                    let turn = &r.turns[key];
                    let at = row.carried_by;
                    match per_token(turn, later[at], later_long[at]) {
                        Some(rate) => rate,
                        None => {
                            unpriced += row.chars as f64 * k;
                            0.0
                        }
                    }
                }
            };
            all.add(row.chars, k, rate);

            if row.class != Class::Other {
                t5.baseline.add(row.chars, k, rate);
                match row.class {
                    Class::SafeRepeat => t5.saving.add(row.chars, k, rate),
                    Class::UnsafeRepeat(mask) => {
                        t5.unsafe_cases.add(row.chars, k, rate);
                        for c in CHANGES.iter().filter(|c| mask & c.bit() != 0) {
                            *t5.unsafe_by.entry(c.label().to_string()).or_default() += 1;
                        }
                    }
                    _ => {}
                }
            }

            if let Some(circumvented) = row.skipped {
                t6.baseline.add(row.chars, k, rate);
                if circumvented {
                    t6.unsafe_cases.add(row.chars, k, rate);
                } else {
                    t6.saving.add(row.chars, k, rate);
                }
            }

            if let Some((whole, followed)) = row.part {
                // Never less than the part itself, which the runtime did return.
                let whole = capped(whole).max(row.chars);
                t7.baseline.add(whole, k, rate);
                if followed {
                    t7.unsafe_cases.add(row.chars, k, rate);
                } else {
                    t7.saving.add(whole.saturating_sub(row.chars), k, rate);
                }
            }

            if let Some(after) = row.after_compaction {
                t8.baseline.add(row.chars, k, rate);
                if let AfterCompaction::Reread(unchanged) = after {
                    t8.unsafe_cases.add(row.chars, k, rate);
                    let label = if unchanged { UNCHANGED } else { CHANGED };
                    *t8.unsafe_by.entry(label.into()).or_default() += 1;
                    if unchanged {
                        t8.saving.add(row.chars, k, rate);
                    }
                }
            }
        }
    }
    out.tool_results = all.done();
    out.unpriced_tokens = unpriced.round() as u64;
    out.techniques = vec![
        t5.done(
            "T5",
            "do not re-read what has not changed",
            "a repeat read with an edit, Bash, subagent or compaction since the first".into(),
        ),
        t6.done(
            "T6",
            "skip knowably irrelevant paths (docs/not-ours.txt)",
            "a skipped path that a later Bash command names".into(),
        ),
        t7.done(
            "T7",
            "read the part, not the whole",
            format!(
                "a whole-file Read within {} requests after a partial read of the same file; \
                 the figure is the part's own tokens, spent for nothing",
                params.t7_within
            ),
        ),
        t8.done(
            "T8",
            "compaction quality (PreCompact)",
            "a Read after a compaction of a file read before it; the saving is the unchanged \
             files among these"
                .into(),
        ),
    ];
    out
}

/// Replay every transcript under each of `roots`, at any depth, subagent files included.
///
/// Each file is its own conversation, as it is to the runtime: a subagent's reads are not repeats
/// of its parent's, because the subagent never saw them.
pub fn replay(roots: &[PathBuf], params: Params) -> Counterfactual {
    replay_with(roots, params, LINE_CAP)
}

/// [`replay`], holding no line longer than `cap`: [`LINE_CAP`] outside a test.
fn replay_with(roots: &[PathBuf], params: Params, cap: usize) -> Counterfactual {
    let mut notes = Notes::default();
    let mut files = Vec::new();
    for root in roots {
        walk_jsonl(root, &mut files, &mut notes);
    }
    let mut replayed = Vec::with_capacity(files.len());
    let mut skipped = Vec::new();
    for (path, bytes, _) in &files {
        let skip = |what: String| Skipped {
            path: path.display().to_string(),
            bytes: *bytes,
            what,
        };
        // A transcript is read a line at a time, so its size alone never leaves it out.
        let root = roots.iter().find(|root| path.starts_with(root));
        let read = Lines::open(root.unwrap_or(path), path, cap).and_then(|mut lines| {
            let r = replay_one(&mut lines, params, &mut notes)?;
            Ok((r, lines.over))
        });
        match read {
            Ok((r, over)) => {
                replayed.push(r);
                if over > 0 {
                    skipped.push(skip(format!(
                        "{over} line(s) longer than {} passed over, the rest counted",
                        bytes_named(cap)
                    )));
                }
            }
            Err(e) => {
                notes.unreadable_files += 1;
                skipped.push(skip(format!("not read: {e}")));
            }
        }
    }
    Counterfactual {
        skipped,
        ..total(replayed, params, notes)
    }
}

/// `cap` as the report says it: in MiB when it is a whole number of them, as [`LINE_CAP`] is.
fn bytes_named(cap: usize) -> String {
    match cap % (1 << 20) {
        0 => format!("{} MiB", cap >> 20),
        _ => format!("{cap} bytes"),
    }
}

/// [`replay`] over every box's transcripts, the same directories [`super::refresh`] reads.
pub fn replay_fleet(params: Params) -> Counterfactual {
    let roots: Vec<PathBuf> = super::box_roots().into_iter().map(|(_, p)| p).collect();
    replay(&roots, params)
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

    /// A `Read`'s result with the runtime's own record of how many lines it had of how many.
    fn part_result(id: &str, text: &str, num: u64, total: u64) -> String {
        serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": text}
            ]},
            "toolUseResult": {"type": "text", "file": {
                "filePath": format!("/w/{SECRET}.rs"),
                "content": text,
                "numLines": num,
                "startLine": 1,
                "totalLines": total,
            }}
        })
        .to_string()
    }

    /// The record the runtime writes in place of the conversation it compacted.
    fn compaction() -> String {
        serde_json::json!({
            "type": "user",
            "isCompactSummary": true,
            "message": {"role": "user", "content": format!("summary of {SECRET}")}
        })
        .to_string()
    }

    /// 400 characters, the file's contents as the Read returned them.
    fn contents() -> String {
        format!("{SECRET}{}", "x".repeat(400 - SECRET.len()))
    }

    fn read(id: &str) -> serde_json::Value {
        read_of(id, &format!("/w/{SECRET}.rs"))
    }

    fn read_of(id: &str, path: &str) -> serde_json::Value {
        tool_use(id, "Read", serde_json::json!({"file_path": path}))
    }

    fn bash(id: &str, command: &str) -> serde_json::Value {
        tool_use(id, "Bash", serde_json::json!({"command": command}))
    }

    /// Read a file, `sed -i` it through Bash, read it again. Request 1's prompt is 1,000 tokens and
    /// its output 10; the 400-character result then grows request 2's prompt by 100, so the
    /// measured ratio is 0.25 tokens per character.
    fn sed_then_reread() -> String {
        let sed = format!("sed -i s/{SECRET}/y/ /w/{SECRET}.rs");
        [
            request(1, 1_000, 10, serde_json::json!([read("t1")])),
            result("t1", &contents()),
            request(2, 1_110, 10, serde_json::json!([bash("t2", &sed)])),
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

    /// Three reads T6 sees: one under `node_modules` that a later `cat` goes round to read anyway,
    /// one under `.git` that nothing goes back to, and one of the repository's own source that T6
    /// leaves alone.
    fn skipped_then_cat() -> String {
        let cat = format!("cd /w && cat node_modules/{SECRET}/index.js | head");
        [
            request(
                1,
                1_000,
                10,
                serde_json::json!([read_of("t1", &format!("/w/node_modules/{SECRET}/index.js"))]),
            ),
            result("t1", "denied, say"),
            request(2, 1_110, 10, serde_json::json!([bash("t2", &cat)])),
            result("t2", &contents()),
            request(
                3,
                1_130,
                10,
                serde_json::json!([tool_use(
                    "t3",
                    "Glob",
                    serde_json::json!({"pattern": "*", "path": "/w/.git/"})
                )]),
            ),
            result("t3", &contents()),
            request(4, 1_240, 10, serde_json::json!([read("t4")])),
            result("t4", &contents()),
            request(5, 1_350, 10, serde_json::json!([bash("t5", "ls /w")])),
            result("t5", ""),
            request(6, 1_360, 10, serde_json::json!([])),
        ]
        .join("\n")
    }

    /// A 40-line part of a 400-line file, read twice over: file A is then read whole two requests
    /// later, and returns all 4,000 characters; file B never is. Then a 40-line part of a
    /// 4,000-line file C, which read whole would be 40,000 characters, more than the 4,000 the
    /// whole read of A shows the runtime returning.
    fn part_then_whole() -> String {
        let a = format!("/w/{SECRET}-a.rs");
        let b = format!("/w/{SECRET}-b.rs");
        let c = format!("/w/{SECRET}-c.rs");
        let part = |id: &str, path: &str| {
            tool_use(
                id,
                "Read",
                serde_json::json!({"file_path": path, "offset": 100, "limit": 40}),
            )
        };
        [
            request(1, 1_000, 10, serde_json::json!([part("t1", &a)])),
            part_result("t1", &contents(), 40, 400),
            request(2, 1_110, 10, serde_json::json!([part("t2", &b)])),
            part_result("t2", &contents(), 40, 400),
            request(3, 1_220, 10, serde_json::json!([read_of("t3", &a)])),
            part_result("t3", &contents().repeat(10), 400, 400),
            request(4, 2_230, 10, serde_json::json!([part("t4", &c)])),
            part_result("t4", &contents(), 40, 4_000),
            request(5, 2_340, 10, serde_json::json!([])),
        ]
        .join("\n")
    }

    /// Two files read before a compaction and again after it, one with a Bash call between that
    /// could have changed it, and one file first read after the compaction.
    fn compaction_then_reread() -> String {
        let a = format!("/w/{SECRET}-a.rs");
        let b = format!("/w/{SECRET}-b.rs");
        let c = format!("/w/{SECRET}-c.rs");
        [
            request(1, 1_000, 10, serde_json::json!([read_of("t1", &a)])),
            result("t1", &contents()),
            request(2, 1_110, 10, serde_json::json!([read_of("t2", &b)])),
            result("t2", &contents()),
            request(3, 1_220, 10, serde_json::json!([bash("t3", "make")])),
            result("t3", ""),
            compaction(),
            request(4, 300, 10, serde_json::json!([read_of("t4", &a)])),
            result("t4", &contents()),
            request(5, 410, 10, serde_json::json!([read_of("t5", &b)])),
            result("t5", &contents()),
            request(6, 520, 10, serde_json::json!([read_of("t6", &c)])),
            result("t6", &contents()),
            request(7, 630, 10, serde_json::json!([])),
        ]
        .join("\n")
    }

    fn technique<'a>(report: &'a Counterfactual, id: &str) -> &'a Technique {
        report.techniques.iter().find(|t| t.id == id).unwrap()
    }

    fn replay_one_body(body: &str) -> Counterfactual {
        replay_bodies([body], Params::default())
    }

    /// Fails if Bash stops counting as a change: the re-read after `sed -i` then reads as a safe
    /// saving, which is exactly the stale file a naive dedupe would serve.
    #[test]
    fn a_reread_after_sed_through_bash_is_unsafe() {
        let report = replay_one_body(&sed_then_reread());
        let t = technique(&report, "T5");
        assert_eq!(t.baseline.results, 2, "both reads are T5's baseline");
        assert_eq!(
            t.unsafe_cases.results, 1,
            "the re-read after `sed -i` must be UNSAFE: {t:?}"
        );
        assert_eq!(t.saving.results, 0, "and must not be counted as a saving");
        assert_eq!(t.unsafe_by["bash"], 1, "and Bash is what made it unsafe");
    }

    /// **A Claude Haiku 5.5 result is paid at each request's own card** (SKEIN-1921): written at
    /// the carrying request's, read at each reading request's. Rates in dollars per million from
    /// the pricing page: input $0.10 up to 100,000 prompt tokens and $0.50 over, cache read $0.01
    /// and $0.05. Fails if the card is chosen per model, if the carrying request's card prices the
    /// later reads, or if an unknown minor version is priced rather than left out.
    #[test]
    fn a_haiku_5_5_result_is_paid_at_each_requests_own_card() {
        let turn = |model: &str, cache_read: u64| Turn {
            key: 1,
            model: model.into(),
            day: "2026-12-01".into(),
            tokens: crate::usage::Tokens {
                input: 1_000,
                cache_read,
                ..Default::default()
            },
            session: 0,
        };
        let short = turn("claude-haiku-5-5", 99_000);
        let long = turn("claude-haiku-5-5", 99_001);
        let close = |got: Option<f64>, want: f64| {
            let got = got.expect("Claude Haiku 5.5 is priced");
            assert!((got - want / 1e6).abs() < 1e-15, "{got} != {want}e-6");
        };
        // Three later reads, two of them over the threshold.
        close(per_token(&short, 3, 2), 0.10 + 0.01 + 2.0 * 0.05);
        close(per_token(&long, 3, 2), 0.50 + 0.01 + 2.0 * 0.05);
        close(per_token(&long, 3, 0), 0.50 + 3.0 * 0.01);
        assert_eq!(per_token(&turn("claude-haiku-5-6", 0), 3, 0), None);
    }

    /// Fails if a repeat with nothing between is not counted as a saving — for instance if `Read`
    /// itself, or `Grep`, counted as a change — or if the tokens stop coming from the measured
    /// delta between requests.
    #[test]
    fn a_reread_with_only_reads_between_is_a_safe_saving() {
        let report = replay_one_body(&reads_only());
        let t = technique(&report, "T5");
        assert_eq!(
            t.saving.results, 1,
            "the repeat with only a Grep between is safe: {t:?}"
        );
        assert_eq!(t.unsafe_cases.results, 0);
        // Two gaps qualify, one after each read, each 100 tokens over 400 characters; the gap after
        // the empty Grep result is skipped for having no characters. So 0.25 exactly, and the
        // repeat is 100 tokens.
        assert_eq!(report.tokens_per_char, Some(0.25));
        assert_eq!(t.saving.tokens, 100);
        assert!(t.saving.cost > 0.0, "a priced model's saving has a cost");
        assert_eq!(report.unpriced_tokens, 0);
    }

    /// Fails if a later Bash command naming a skipped path stops making that skip unsafe — the
    /// agent going round the denial would then read as a clean saving — or if a path outside
    /// `docs/not-ours.txt` is counted, or one inside it is not.
    #[test]
    fn a_skipped_path_then_read_through_bash_is_unsafe() {
        let report = replay_one_body(&skipped_then_cat());
        let t = technique(&report, "T6");
        assert_eq!(
            t.baseline.results, 2,
            "the node_modules read and the .git glob, not the source read: {t:?}"
        );
        assert_eq!(
            t.unsafe_cases.results, 1,
            "the node_modules read that `cat` then went round to must be UNSAFE: {t:?}"
        );
        assert_eq!(t.saving.results, 1, "the .git glob nothing went back to");
    }

    /// Fails if a whole-file read soon after a partial one stops marking the part unsafe, if the
    /// whole file's size stops coming from the runtime's line counts, or if the window stops
    /// being the parameter.
    #[test]
    fn a_whole_read_soon_after_a_part_is_unsafe() {
        let report = replay_one_body(&part_then_whole());
        let t = technique(&report, "T7");
        assert_eq!(t.baseline.results, 3, "three partial reads: {t:?}");
        assert_eq!(
            report.t7_whole_cap, 4_000,
            "the whole read of A returned 4,000"
        );
        assert_eq!(
            t.baseline.chars, 12_000,
            "A's and B's parts are 40 of 400 lines, so each whole file is ten times its 400 \
             characters; C's would be a hundred times, and is held to the 4,000 a whole read \
             returned"
        );
        assert_eq!(
            t.unsafe_cases.results, 1,
            "file A was read whole two requests after its part, so the part is UNSAFE: {t:?}"
        );
        assert_eq!(
            t.unsafe_cases.chars, 400,
            "and what it lost is the part itself"
        );
        assert_eq!(t.saving.results, 2, "file B's and C's parts were enough");
        assert_eq!(t.saving.chars, 7_200, "each whole file less its part");

        let narrow = replay_bodies([part_then_whole().as_str()], Params { t7_within: 1 });
        let t = technique(&narrow, "T7");
        assert_eq!(narrow.t7_within, 1);
        assert_eq!(
            t.unsafe_cases.results, 0,
            "two requests later is outside a window of one: {t:?}"
        );
    }

    /// Fails if a read after a compaction of a file read before it stops being counted unsafe, or
    /// if the saving stops leaving out the file Bash could have changed.
    #[test]
    fn a_reread_after_compaction_is_unsafe() {
        let report = replay_one_body(&compaction_then_reread());
        let t = technique(&report, "T8");
        assert_eq!(
            t.baseline.results, 3,
            "every read after the compaction: {t:?}"
        );
        assert_eq!(
            t.unsafe_cases.results, 2,
            "files A and B were read before the compaction and again after it: {t:?}"
        );
        assert_eq!(t.unsafe_by["file may have changed since"], 2);
        assert_eq!(t.unsafe_by["file unchanged since"], 0);
        assert_eq!(
            t.saving.results, 0,
            "the Bash call before the compaction could have changed both"
        );

        // The same transcript with the Bash call made a Grep: nothing could have changed either.
        let quiet = compaction_then_reread().replace(r#""name":"Bash""#, r#""name":"Grep""#);
        assert_ne!(
            quiet,
            compaction_then_reread(),
            "the Bash call was replaced"
        );
        let report = replay_one_body(&quiet);
        let t = technique(&report, "T8");
        assert_eq!(t.unsafe_cases.results, 2);
        assert_eq!(t.unsafe_by["file unchanged since"], 2);
        assert_eq!(t.saving.results, 2, "both could have been carried forward");
    }

    /// **A read that a compaction wrote again was made once** (SKEIN-2113). Fails if the copies are
    /// replayed: each would be a read made after the compaction, of a file read before it.
    #[test]
    fn a_read_a_compaction_wrote_again_is_not_another() {
        let timed = |line: &str, s: usize| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["timestamp"] = format!("2026-12-01T12:00:{s:02}.000Z").into();
            v.to_string()
        };
        let lines: Vec<String> = compaction_then_reread()
            .lines()
            .enumerate()
            .map(|(s, l)| timed(l, s))
            .collect();
        let (before, after) = lines.split_at(6);
        let boundary = serde_json::json!({"type": "system", "subtype": "compact_boundary",
            "timestamp": "2026-12-01T12:00:05.500Z"});
        let cut = [before.join("\n"), boundary.to_string()].join("\n");
        let (summary, rest) = after.split_first().unwrap();
        let once = [cut.as_str(), summary, &rest.join("\n")].join("\n");
        let again = [cut.as_str(), summary, &before.join("\n"), &rest.join("\n")].join("\n");
        let (once, again) = (replay_one_body(&once), replay_one_body(&again));
        for id in ["T5", "T8"] {
            let (once, again) = (technique(&once, id), technique(&again, id));
            assert!(once.baseline.results > 0, "{once:?}");
            assert_eq!(format!("{again:?}"), format!("{once:?}"));
        }
    }

    /// Fails if any field of the report carries text from the transcript: the file path, the
    /// command or the file's contents, all of which hold the secret. T6 holds a path's text while
    /// it replays, so its fixture is here too.
    #[test]
    fn nothing_from_the_transcript_reaches_the_report() {
        let bodies = [
            sed_then_reread(),
            reads_only(),
            skipped_then_cat(),
            part_then_whole(),
            compaction_then_reread(),
        ];
        assert!(bodies.iter().all(|b| b.contains(SECRET)));
        let report = replay_bodies(bodies.iter().map(String::as_str), Params::default());
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains(SECRET),
            "transcript text reached the report: {json}"
        );
        assert!(!json.contains("/w/"), "a path reached the report: {json}");
        assert!(
            !json.contains("node_modules/"),
            "a skipped path reached the report: {json}"
        );
        assert_eq!(
            report.tool_results.results, 21,
            "the counts did come through"
        );
    }

    /// Two transcripts read from disk at a line limit of 1 KiB: one over twice that, read
    /// whole, and one with a line past it. Fails if the long file is left out (`transcripts` 1,
    /// or its four requests missing), or if the line passed over is not named in `skipped` with
    /// the file's path and size — the count in `notes` being all `--json` said before
    /// SKEIN-1846.
    #[test]
    fn a_long_transcript_is_replayed_and_a_line_passed_over_is_named() {
        let dir = crate::testutil::tempdir();
        let cap = 1 << 10;
        let long = dir.join("long.jsonl");
        std::fs::write(&long, reads_only()).unwrap();
        let long_len = std::fs::metadata(&long).unwrap().len();
        assert!(
            long_len > 2 * cap as u64,
            "the long file is only {long_len} bytes"
        );
        let gap = dir.join("gap.jsonl");
        let pad = format!("{{\"type\":\"user\",\"pad\":\"{}\"}}", "x".repeat(cap));
        let body = [request(9, 100, 10, serde_json::json!([])), pad].join("\n");
        std::fs::write(&gap, &body).unwrap();

        let report = replay_with(&[dir.to_path_buf()], Params::default(), cap);
        assert_eq!(report.transcripts, 2, "both files replayed");
        assert_eq!(
            report.requests, 5,
            "four requests in the long file, one beside the gap"
        );
        assert_eq!(
            report.skipped,
            vec![Skipped {
                path: gap.display().to_string(),
                bytes: body.len() as u64,
                what: format!("1 line(s) longer than {cap} bytes passed over, the rest counted"),
            }],
            "only the file with a line passed over is named, with its size"
        );
        assert_eq!(report.notes.oversized_lines, 1);
    }
}
