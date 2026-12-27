//! The conversation as the box's own **record** has it, not as the screen had it.
//!
//! tmux repaints only the visible pane, so a reboot, a server restart or a reattach loses the
//! scrollback — while the runtime's JSONL record on the box's disk survives all three. This reads
//! that, tail-first, so a huge session opens instantly and pages backwards on demand.

use crate::place::located;
use crate::place::shared_record;
use crate::readagain::{ReadAgain, BOUNDARY};
use crate::repos::agent_for_box;
use crate::util::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::Duration;

/// One message as the transcript recorded it — human-readable parts only. Tool payloads are
/// summarised, never inlined: a single tool_result can be megabytes.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TranscriptMsg {
    /// Whose words these are: `user` the person's, `assistant` the agent's, and `harness` what was
    /// written into the conversation in the person's place ([`whose`]).
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ts: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// compact `name(detail)` summaries of the tools this turn called
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// a subagent's chatter, not the main thread
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sidechain: bool,
    /// The byte offset of this message's line in its record: what a search result names, and what
    /// the transcript route is handed back to open the record at this message.
    pub at: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscriptView {
    pub path: String,
    /// The record's session id — its file name without `.jsonl`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// true when this is the record of the session the box runs ([`current_record`])
    pub current: bool,
    /// size of the record on disk
    pub size: u64,
    /// how much of the record we read
    pub scanned: u64,
    /// where in the record the read began
    pub from: u64,
    /// true when `scanned` reached the beginning — there is nothing older to ask for
    pub complete: bool,
    /// true when the read reached the end — false only for a window opened at an older message
    pub latest: bool,
    pub messages: Vec<TranscriptMsg>,
    /// why there is nothing to show, when there isn't
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// Newest-first per message cap and per-message text cap: the cockpit renders a conversation, not a
/// core dump, and the payload crosses a websocket to a browser.
pub(crate) const TRANSCRIPT_MAX_MSGS: usize = 400;

pub(crate) const TRANSCRIPT_MAX_TEXT: usize = 4000;

pub const TRANSCRIPT_MIN_BYTES: u64 = 32 * 1024;

pub const TRANSCRIPT_MAX_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) const TRANSCRIPT_HEADER: &str = "SKEIN_TX ";

pub(crate) const TRANSCRIPT_NONE: &str = "SKEIN_TX_NONE";

/// Summarise a tool call as `name(detail)` — the detail being whichever well-known input field says
/// what it acted on. Never the whole input: a file write's input is the entire file.
pub(crate) fn tool_summary(block: &serde_json::Value) -> String {
    let name = block
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("tool")
        .to_string();
    let input = block.get("input");
    let detail = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "description",
    ]
    .iter()
    .find_map(|k| input?.get(*k)?.as_str())
    .map(|d| clip(d.split('\n').next().unwrap_or(d), 60));
    match detail {
        Some(d) if !d.is_empty() => format!("{name}({d})"),
        _ => name,
    }
}

/// Whose words a record of the user's side holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The person's, or not told apart from theirs.
    Person,
    /// What Claude Code, a plugin or another agent put where the person's words go.
    Harness,
}

/// What Claude Code wraps around what it writes itself. A record that is one of these from its
/// first character to its last, and says nothing of where it came from, is Claude Code's.
const HARNESS_TAGS: [&str; 6] = [
    "task-notification",
    "system-reminder",
    "local-command-stdout",
    "local-command-stderr",
    "bash-stdout",
    "bash-stderr",
];

/// How the message that skein's own plugin ends a compaction with begins: `KEPT_HEADING` in
/// `src/plugin/hooks/keeper.ts`. The record of it is not marked as anyone's.
const KEPT_HEADING: &str =
    "skein: what this box must not forget, read again as the conversation was compacted.";

/// What Claude Code delivered to a turn already running: the `attachment` of kind `queued_command`,
/// which holds the words in `prompt` and the marks a `user` record has at its top. It is the only
/// record of what the person typed mid-turn and the turn took in; what the turn ended without
/// taking in, or was interrupted before it took, is a `user` record of its own instead.
fn queued(v: &serde_json::Value) -> Option<&serde_json::Value> {
    let a = v.get("attachment")?;
    (a.get("type")?.as_str()? == "queued_command").then_some(a)
}

/// **Whose words a `user` or a [`queued`] record holds**, for every reader of one: Claude Code gives
/// either to what the person typed and to what it, a plugin or another agent says to the agent.
///
/// The record's own marks decide, the person's first: `origin.kind` and `promptSource`, then
/// `isMeta` and `isCompactSummary`. Only a record with no mark is judged by its text, and only by
/// text that Claude Code or skein writes whole. **What cannot be told is the person's**, a kind
/// of origin not known here included: their words read as someone else's is the worse mistake.
///
/// `/compact` and `! ls` as typed, and "[Request interrupted by user]", are the person's: the first
/// two are what they typed, and the third is what they did.
fn whose(v: &serde_json::Value, text: &str) -> Whose {
    let marks = queued(v).unwrap_or(v);
    let is = |key: &str| [v, marks].map(|m| m.get(key)).contains(&Some(&true.into()));
    let origin = |key: &str| marks.get("origin").and_then(|o| o.get(key));
    let kind = origin("kind").and_then(|k| k.as_str());
    let source = marks.get("promptSource").and_then(|s| s.as_str());
    let mode = marks.get("commandMode").and_then(|m| m.as_str());
    if kind == Some("human")
        || matches!(source, Some("typed" | "queued" | "suggestion_accepted"))
        // A plugin's control that the person pressed, which sends its words as theirs.
        || origin("asUser").and_then(|b| b.as_bool()) == Some(true)
    {
        return Whose::Person;
    }
    let theirs = match kind {
        Some("task-notification" | "peer" | "coordinator" | "plugin" | "auto-continuation") => true,
        Some(_) => false,
        // A subagent is given its words by the agent that started it.
        None => {
            is("isMeta")
                || is("isCompactSummary")
                || is("isSidechain")
                || source == Some("system")
                || mode == Some("task-notification")
        }
    };
    let unmarked = kind.is_none() && source.is_none();
    match theirs || (unmarked && harness_wrote(v, text.trim())) {
        true => Whose::Harness,
        false => Whose::Person,
    }
}

/// Whether `text`, of a record that carries no mark, is one that Claude Code or skein writes whole.
fn harness_wrote(v: &serde_json::Value, text: &str) -> bool {
    let tagged = |tag: &&str| text.starts_with(&format!("<{tag}>"));
    let closed = |tag: &&str| text.ends_with(&format!("</{tag}>"));
    // Beside the result of the call that loads a tool.
    let loaded = || text == "Tool loaded." && results(v);
    (HARNESS_TAGS.iter().any(tagged) && HARNESS_TAGS.iter().any(closed))
        || text.starts_with(KEPT_HEADING)
        || loaded()
}

/// What a notice that something in the background finished says, `text` being the whole of one: its
/// `<summary>`, a sentence, with what Claude Code escaped in it put back. `None` for any other text.
fn notice_summary(text: &str) -> Option<String> {
    let inside = text
        .trim()
        .strip_prefix("<task-notification>")?
        .strip_suffix("</task-notification>")?;
    let (_, from) = inside.split_once("<summary>")?;
    let (summary, _) = from.split_once("</summary>")?;
    let said = summary
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    Some(said).filter(|s| !s.trim().is_empty())
}

/// Whether a record carries a tool's result.
fn results(v: &serde_json::Value) -> bool {
    let content = v.get("message").and_then(|m| m.get("content"));
    content.and_then(|c| c.as_array()).is_some_and(|blocks| {
        blocks
            .iter()
            .any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
    })
}

/// One line of a runtime's JSONL record as a readable message, with its text whole — unclipped,
/// because search reads it — or `None` for a line that is not the conversation. A notice from the
/// harness reads as its [`notice_summary`].
///
/// A copy a compaction wrote is read like any other: each reader asks [`ReadAgain`] first.
/// Of what a running turn was given ([`queued`]), only the person's words are the conversation.
fn parse_line(v: &serde_json::Value, at: u64) -> Option<TranscriptMsg> {
    let role = match v.get("type").and_then(|t| t.as_str()) {
        Some(r @ ("user" | "assistant")) => r,
        Some("attachment") if queued(v).is_some() => "user",
        // every other line type is bookkeeping (mode, last-prompt, file-history-*…)
        _ => return None,
    };
    let content = match queued(v) {
        Some(a) => a.get("prompt"),
        None => v.get("message").and_then(|m| m.get("content")),
    };
    let mut text = String::new();
    let mut tools = Vec::new();
    match content {
        Some(serde_json::Value::String(s)) => text.push_str(s),
        Some(serde_json::Value::Array(blocks)) => {
            for block in blocks {
                match block.get("type").and_then(|t| t.as_str()) {
                    Some("text") => {
                        if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(t);
                        }
                    }
                    Some("tool_use") => tools.push(tool_summary(block)),
                    // tool_result and thinking are deliberately dropped: the first is the bulk
                    // of the file and unreadable, the second isn't the conversation.
                    _ => {}
                }
            }
        }
        _ => {}
    }
    if text.trim().is_empty() && tools.is_empty() {
        return None;
    }
    let role = match role == "user" && whose(v, &text) == Whose::Harness {
        true if queued(v).is_some() => return None,
        true => "harness",
        false => role,
    };
    if role == "harness" {
        text = notice_summary(&text).unwrap_or(text);
    }
    Some(TranscriptMsg {
        role: role.to_string(),
        ts: v
            .get("timestamp")
            .and_then(|t| t.as_str())
            .unwrap_or_default()
            .to_string(),
        text: text.trim().to_string(),
        tools,
        sidechain: v
            .get("isSidechain")
            .and_then(|s| s.as_bool())
            .unwrap_or(false),
        at,
    })
}

/// Parse a runtime's JSONL record into readable messages. Pure, so the shapes are unit-tested
/// against lines taken from a real transcript rather than from an assumption about them.
#[cfg(test)]
pub(crate) fn parse_transcript_jsonl(body: &str) -> Vec<TranscriptMsg> {
    parse_records(body.as_bytes(), 0, None).0
}

/// [`parse_transcript_jsonl`] over raw bytes that begin `base` bytes into the record, so each
/// message carries its line's offset in the file. Bytes rather than text because the offsets are
/// the file's: a lossy conversion of the whole read would move every one after an invalid byte.
///
/// Keeps [`TRANSCRIPT_MAX_MSGS`]: the newest, or — when `target` names a message in the read —
/// the ones around it, so a window opened at an older message still holds that message. The second
/// answer is whether every message older than those is in them: `false` when some were left out.
fn parse_records(body: &[u8], base: u64, target: Option<u64>) -> (Vec<TranscriptMsg>, bool) {
    let mut out: Vec<TranscriptMsg> = Vec::new();
    let mut seen = ReadAgain::default();
    let mut at = base;
    for line in body.split_inclusive(|b| *b == b'\n') {
        let here = at;
        at += line.len() as u64;
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue; // a half-written last line, or a shape we don't read
        };
        if seen.is_copy(&v) {
            continue;
        }
        if let Some(mut msg) = parse_line(&v, here) {
            msg.text = clip(&msg.text, TRANSCRIPT_MAX_TEXT);
            out.push(msg);
        }
    }
    let mut from_the_first = true;
    if out.len() > TRANSCRIPT_MAX_MSGS {
        let keep_from = match target.and_then(|t| out.iter().position(|m| m.at == t)) {
            Some(i) => i
                .saturating_sub(TRANSCRIPT_MAX_MSGS / 2)
                .min(out.len() - TRANSCRIPT_MAX_MSGS),
            None => out.len() - TRANSCRIPT_MAX_MSGS,
        };
        from_the_first = keep_from == 0;
        out.drain(..keep_from);
        out.truncate(TRANSCRIPT_MAX_MSGS);
    }
    (out, from_the_first)
}

/// Read a fleet box's conversation straight off the host.
///
/// The box binds `~/.claude/projects` in from `box_state`, so the record under it is the same
/// file the agent is writing — live, with no `sbx exec` in the way, and readable whether the box is
/// running, stopped, or its whole sandbox is gone.
///
/// Seeks to the tail rather than reading the file: these transcripts reach tens of megabytes, and
/// the cockpit only ever wants the end of one — or, from a search result, the stretch around one
/// message: `session` names the record and `at` the message's offset in it, and the window is
/// `bytes` wide around that message rather than at the end.
fn read_host_transcript(
    name: &Name,
    bytes: u64,
    session: Option<&str>,
    at: Option<u64>,
) -> Result<TranscriptView, String> {
    use std::io::{Read, Seek, SeekFrom};
    let records = session_records(&box_records(name));
    let current = current_record(name, &records);
    let chosen = match session {
        None => current.clone(),
        Some(id) => records
            .iter()
            .filter(|(path, _)| session_of(path) == id)
            .max_by_key(|(_, mtime)| *mtime)
            .map(|(path, _)| path.clone()),
    };
    let Some(path) = chosen else {
        return Ok(empty_view(if session.is_some() {
            "that session is no longer in this box's record"
        } else {
            "no conversation record found for this box yet — the agent writes one as it runs"
        }));
    };
    // Through `boxfile`: the box writes this directory, and a FIFO or a link to a device here
    // parked or exhausted the request (SKEIN-1257). Read no further than the window either, so a
    // file still being appended to cannot grow the read.
    let (mut file, meta) =
        open_record(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let size = meta.len();
    let (from, mut to) = match at {
        None => (size.saturating_sub(bytes), size),
        Some(at) if at >= size => return Err("that message is past the end of its record".into()),
        Some(at) => {
            let to = size.min(at.saturating_sub(bytes / 2).saturating_add(bytes));
            (to.saturating_sub(bytes), to)
        }
    };
    file.seek(SeekFrom::Start(from))
        .map_err(|e| format!("seek {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    (&mut file)
        .take(to - from)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    // A window opened at a message must hold that message's whole line, which can be longer than
    // half the window: read on to its newline, but never more than the largest window again.
    if let Some(at) = at {
        let mut more = 0u64;
        let mut chunk = Vec::new();
        while to < size
            && more < TRANSCRIPT_MAX_BYTES
            && buf
                .get((at - from) as usize..)
                .is_some_and(|rest| !rest.contains(&b'\n'))
        {
            chunk.clear();
            let want = (size - to).min(64 * 1024);
            (&mut file)
                .take(want)
                .read_to_end(&mut chunk)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            if chunk.is_empty() {
                break;
            }
            buf.extend_from_slice(&chunk);
            to += chunk.len() as u64;
            more += chunk.len() as u64;
        }
    }
    let to = from + buf.len() as u64;
    let complete = from == 0;
    let latest = to >= size;
    // A window almost always starts mid-line; that fragment is not a record and must not be parsed
    // as one (it would render as a half message with no role). One that stops short of the end
    // stops mid-line too.
    let mut start = 0;
    if !complete {
        start = buf
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buf.len(), |i| i + 1);
    }
    let mut stop = buf.len();
    if !latest {
        stop = buf
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |i| i + 1)
            .max(start);
    }
    let (messages, from_the_first) = parse_records(&buf[start..stop], from + start as u64, at);
    Ok(TranscriptView {
        path: path.to_string_lossy().into_owned(),
        session: session_of(&path),
        current: current.as_ref() == Some(&path),
        size,
        scanned: (buf.len() as u64).min(size),
        from,
        complete: complete && from_the_first,
        latest,
        messages,
        note: String::new(),
    })
}

/// Where a fleet box's records are on the host: its bound-in `~/.claude/projects`.
fn box_records(name: &Name) -> std::path::PathBuf {
    crate::state::boxes::projects(&crate::config::skein_home(), name.as_str())
}

/// A record's session id: its file name without `.jsonl`.
fn session_of(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A session id as a request may name one: a file stem, which a path separator or a dot is not.
fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn empty_view(note: &str) -> TranscriptView {
    TranscriptView {
        path: String::new(),
        session: String::new(),
        current: true,
        size: 0,
        scanned: 0,
        from: 0,
        complete: true,
        latest: true,
        messages: vec![],
        note: note.to_string(),
    }
}

/// A box's conversation records, `<slug>/<session>.jsonl`, with their mtimes: one per session,
/// and nothing below a slug (SKEIN-1699).
///
/// Claude Code writes each subagent's record a level deeper, at
/// `<slug>/<session>/subagents/agent-*.jsonl` (the layout `crate::usage` documents, which counts
/// them, as spend must). This walk stops at the slug, because a subagent that is running, or has
/// just finished, writes the newest file in the tree: the Transcript tab, "what led up to this" and
/// search open the newest record where the box's engine names none ([`current_record`]), and would
/// open the subagent's turn in place of the box's own conversation. Measured on this box: one session record under the slug and 841
/// subagent records below it. Search's `all` reads every session the same way, and so
/// no subagent's record: what a subagent said reaches the conversation as its result.
///
/// `DirEntry::metadata` does not follow a link, and `Path::is_dir` did: a slug a box linked to its
/// own parent was walked again at every level, down to the kernel's limit on links in one path,
/// and each further such link multiplied that walk (SKEIN-1257). Real directories and regular
/// files only, and each directory is listed through [`crate::boxfile::Dir`], held open: a link the
/// box puts in its place after it was looked at is refused, not listed.
fn session_records(root: &std::path::Path) -> Vec<(std::path::PathBuf, std::time::SystemTime)> {
    use crate::boxfile::Dir;
    let entries = |dir: &Dir| {
        fs::read_dir(dir.path(""))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((e.file_name(), e.metadata().ok()?)))
    };
    let Ok(held) = Dir::open(root) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for (name, _) in entries(&held).filter(|(_, meta)| meta.is_dir()) {
        let slug = root.join(&name);
        crate::boxfile::between("listing", &slug);
        let Ok(dir) = Dir::open(&held.path(&name)) else {
            continue;
        };
        records.extend(entries(&dir).filter_map(|(file, meta)| {
            let path = slug.join(file);
            let record = meta.is_file() && path.extension().is_some_and(|e| e == "jsonl");
            record.then_some((path, meta.modified().ok()?))
        }));
    }
    records
}

/// Open one of [`session_records`], `<records>/<slug>/<session>.jsonl`: the slug opened first and the
/// record in it, neither through a link, since the box writes both.
fn open_record(path: &std::path::Path) -> std::io::Result<(fs::File, fs::Metadata)> {
    crate::boxfile::between("reading", path);
    let slug = crate::boxfile::Dir::open(path.parent().unwrap_or(path))?;
    crate::boxfile::open(&slug.path(path.file_name().unwrap_or_default()))
}

/// Read the tail of a box's conversation record. `bytes` is how much of the end to read — the
/// cockpit doubles it to page backwards, so a 14MB transcript never crosses the wire whole.
pub fn read_transcript(name: &str, bytes: u64) -> Result<TranscriptView, String> {
    read_transcript_at(&Name::checked(name)?, bytes, None, None)
}

/// [`read_transcript`], or — with `session` and `at`, as a search result names them — the window
/// of that session's record around the message at that offset, however old it is.
pub fn read_transcript_at(
    name: &Name,
    bytes: u64,
    session: Option<&str>,
    at: Option<u64>,
) -> Result<TranscriptView, String> {
    if session.is_some_and(|id| !valid_session(id)) {
        return Err("invalid session".into());
    }
    let bytes = bytes.clamp(TRANSCRIPT_MIN_BYTES, TRANSCRIPT_MAX_BYTES);
    let empty = empty_view;
    let runtime = agent_for_box(name);
    // Claude keeps `~/.claude/projects/<slug>/<session>.jsonl`. Another runtime's files would be a
    // different shape and are NOT read here rather than guessed at — see docs/architecture.md §11.1 for
    // why skein captures a runtime's format from a real box before claiming to understand it.
    if runtime != "claude" {
        return Ok(empty(&format!(
            "the transcript reader is wired for Claude only — {runtime}'s record has a different shape and hasn't been captured yet"
        )));
    }
    // A fleet box keeps its record on the HOST (box-session.sh binds it in), so read it from there.
    // Not an optimisation: shelling into the box would report a STOPPED box as having "no
    // conversation record", right when what it had been doing matters most.
    if shared_record(name).is_some() {
        return read_host_transcript(name, bytes, session, at);
    }
    let script = format!(
        "p=\"$(find \"$HOME/.claude/projects\" -type f -name '*.jsonl' -printf '%T@ %p\\n' 2>/dev/null | sort -nr | head -n1 | cut -d' ' -f2-)\"; \
         [ -n \"$p\" ] && [ -r \"$p\" ] || {{ echo '{TRANSCRIPT_NONE}'; exit 0; }}; \
         printf '{TRANSCRIPT_HEADER}%s %s\\n' \"$(wc -c <\"$p\")\" \"$p\"; \
         tail -c {bytes} \"$p\""
    );
    let raw = located(name)?.exec(&script, Duration::from_secs(60))?;
    let (header, body) = raw.split_once('\n').unwrap_or((raw.trim_end(), ""));
    if header.trim() == TRANSCRIPT_NONE {
        return Ok(empty(
            "no conversation record found in this box yet — the agent writes one as it runs",
        ));
    }
    let Some(rest) = header.strip_prefix(TRANSCRIPT_HEADER) else {
        return Err("could not locate the box's conversation record".into());
    };
    let (size_text, path) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
    let size: u64 = size_text.parse().unwrap_or(0);
    let scanned = (body.len() as u64).min(size);
    let complete = scanned >= size;
    // A tail almost always starts mid-line; that fragment is not a record and must not be parsed
    // as one (it would render as a half message with no role).
    let from = size.saturating_sub(scanned);
    let (skipped, body) = if complete {
        (0, body)
    } else {
        body.split_once('\n')
            .map(|(cut, rest)| (cut.len() as u64 + 1, rest))
            .unwrap_or((0, ""))
    };
    let (messages, from_the_first) = parse_records(body.as_bytes(), from + skipped, None);
    // Inside the box there is only ever the newest record's tail: search, and so a window opened
    // at an older message, reads a fleet box's record off the host.
    Ok(TranscriptView {
        path: path.to_string(),
        session: session_of(std::path::Path::new(path)),
        current: true,
        size,
        scanned,
        from,
        complete: complete && from_the_first,
        latest: true,
        messages,
        note: String::new(),
    })
}

// ---------- what led up to a moment ----------

/// Most messages [`read_transcript_before`] returns: "the last few steps", not a page of history.
pub const BEFORE_MAX_STEPS: usize = 50;

/// **The last `steps` messages of a box's conversation before `before`** — what led up to an ask,
/// for the Inbox's "Leading up to this" (SKEIN-1590). The main thread only: a subagent's chatter is
/// not a step the box took in front of the person.
///
/// Read off the host like [`search_transcript`], from the same record, and for the same reason
/// only for a fleet box: the window has to reach back past whatever came after `before`, and only
/// the host side can seek. It reads the tail and doubles it until it holds `steps` messages older
/// than `before`, or the whole record, or [`TRANSCRIPT_MAX_BYTES`]. Every line in the window is
/// parsed — not [`parse_records`], whose cap keeps the newest messages and so drops exactly the
/// older ones asked for here when a busy turn followed the ask.
///
/// A message whose time cannot be read is left out: there is no saying whether it came before.
pub fn read_transcript_before(
    name: &Name,
    before: chrono::DateTime<chrono::Utc>,
    steps: usize,
) -> Result<TranscriptView, String> {
    use std::io::{Read, Seek, SeekFrom};
    let steps = steps.clamp(1, BEFORE_MAX_STEPS);
    let runtime = agent_for_box(name);
    if runtime != "claude" {
        return Ok(empty_view(&format!(
            "the transcript reader is wired for Claude only — {runtime}'s record has a different shape and hasn't been captured yet"
        )));
    }
    if shared_record(name).is_none() {
        return Ok(empty_view(
            "what led up to a moment is read from a fleet box's record, and this box keeps its record inside itself",
        ));
    }
    let Some(path) = current_record(name, &session_records(&box_records(name))) else {
        return Ok(empty_view(
            "no conversation record found for this box yet — the agent writes one as it runs",
        ));
    };
    let (mut file, meta) =
        open_record(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let size = meta.len();
    let mut bytes = 256 * 1024u64;
    loop {
        let from = size.saturating_sub(bytes);
        file.seek(SeekFrom::Start(from))
            .map_err(|e| format!("seek {}: {e}", path.display()))?;
        let mut buf = Vec::new();
        (&mut file)
            .take(size - from)
            .read_to_end(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        let complete = from == 0;
        // The window's first line is a fragment unless it starts the record.
        let start = match complete {
            true => 0,
            false => buf
                .iter()
                .position(|b| *b == b'\n')
                .map_or(buf.len(), |i| i + 1),
        };
        let mut earlier = Vec::new();
        let mut later = false;
        let mut seen = ReadAgain::default();
        let mut at = from + start as u64;
        for line in buf[start..].split_inclusive(|b| *b == b'\n') {
            let here = at;
            at += line.len() as u64;
            let Some(msg) = serde_json::from_slice::<serde_json::Value>(line)
                .ok()
                .filter(|v| !seen.is_copy(v))
                .and_then(|v| parse_line(&v, here))
                .filter(|m| !m.sidechain)
            else {
                continue;
            };
            match chrono::DateTime::parse_from_rfc3339(&msg.ts) {
                Ok(t) if t < before => earlier.push(msg),
                Ok(_) => later = true,
                Err(_) => {}
            }
        }
        let enough = earlier.len() >= steps;
        if enough || complete || bytes >= TRANSCRIPT_MAX_BYTES {
            let keep = earlier.len().saturating_sub(steps);
            let messages: Vec<TranscriptMsg> = earlier
                .into_iter()
                .skip(keep)
                .map(|mut m| {
                    m.text = clip(&m.text, TRANSCRIPT_MAX_TEXT);
                    m
                })
                .collect();
            return Ok(TranscriptView {
                path: path.to_string_lossy().into_owned(),
                session: session_of(&path),
                current: true,
                size,
                scanned: buf.len() as u64,
                from: messages.first().map_or(from, |m| m.at),
                // Nothing older to ask for when the window is the whole record and it is all here.
                complete: complete && keep == 0,
                latest: !later,
                messages,
                note: String::new(),
            });
        }
        bytes = (bytes * 2).min(TRANSCRIPT_MAX_BYTES);
    }
}

// ---------- whether the box has moved on since a moment ----------

/// **Whether box `name` has started another turn since `since`** — the turn it was in at that
/// moment is over and a new prompt is being, or has been, worked on. What marks an answer to a
/// question late (`asks::answer`, SKEIN-1634): the box asked, and by the time the owner answered,
/// it had gone on to something else.
///
/// Read from the record rather than the engine signal. The engine's `at` is when its state was
/// entered, and a permission or a question that settles mid-turn moves it to `working` again with a
/// new `at`, so "working since after the ask" does not mean "a new turn"; and once a later turn has
/// ended the engine reads `waiting`, as it does for the turn that asked. The record names each
/// turn: every main-thread `user` line carries the `promptId` of the prompt whose turn it is in,
/// the person's, a plugin's, a peer's or a task notification's alike. So the turns up to `since` are
/// the `promptId`s of the lines at or before it, and the box has moved on when a line after it
/// names another **that the harness did not begin** ([`whose`]): a subagent that finished, or a
/// conversation compacted, starts a turn of its own while the box still waits on what it asked.
///
/// `None` when it cannot be said: a runtime other than Claude, a box whose record is not on the
/// host, no record, or a window of [`TRANSCRIPT_MAX_BYTES`] that is all after `since` and holds no
/// turn of its own to compare with. The box's own **session** record only, `<slug>/<session>.jsonl`:
/// a subagent's record beside it, `<session>/subagents/agent-*.jsonl`, is not the box's turn, and a
/// session record that begins after `since` is a new session, which is moving on.
pub fn moved_on_since(name: &str, since: chrono::DateTime<chrono::Utc>) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let name = Name::new(name)?;
    if agent_for_box(&name) != "claude" || shared_record(&name).is_none() {
        return None;
    }
    let name = &name;
    let root = box_records(name);
    let path = current_record(name, &session_records(&root))?;
    let (mut file, meta) = open_record(&path).ok()?;
    let size = meta.len();
    let mut bytes = 256 * 1024u64;
    loop {
        let from = size.saturating_sub(bytes);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut buf = Vec::new();
        (&mut file).take(size - from).read_to_end(&mut buf).ok()?;
        let complete = from == 0;
        let start = match complete {
            true => 0,
            false => buf
                .iter()
                .position(|b| *b == b'\n')
                .map_or(buf.len(), |i| i + 1),
        };
        let mut then: HashSet<String> = HashSet::new();
        // Each turn after, and whether it is only the harness's: no line of it is the person's.
        let mut after: HashMap<String, bool> = HashMap::new();
        let mut seen = ReadAgain::default();
        for line in buf[start..].split_inclusive(|b| *b == b'\n') {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) else {
                continue;
            };
            // A copy has the time of what it copies, and may name the turn it was copied in.
            if seen.may_be_copy(&v) {
                continue;
            }
            let Some((at, turn, by)) = turn_of(&v) else {
                continue;
            };
            if at <= since {
                then.insert(turn);
                continue;
            }
            let harness = after.entry(turn).or_insert(by == Some(Whose::Harness));
            match by {
                Some(Whose::Person) => *harness = false,
                Some(Whose::Harness) | None => {}
            }
        }
        if !then.is_empty() || complete || bytes >= TRANSCRIPT_MAX_BYTES {
            return match (then.is_empty(), complete) {
                (false, _) => Some(
                    after
                        .iter()
                        .any(|(t, harness)| !harness && !then.contains(t)),
                ),
                // The whole session is after `since`: it began after, which is a turn of its own.
                (true, true) => Some(!after.is_empty()),
                (true, false) => None,
            };
        }
        bytes = (bytes * 2).min(TRANSCRIPT_MAX_BYTES);
    }
}

/// **Whether the agent session `session` of box `name` has ended** (SKEIN-1566): the box's engine
/// names another session, or has stopped beating, so the session that asked is not the one
/// running. A conversation cleared, or resumed under another id, runs a new session. A box
/// restarted does not, once it beats again: it starts its agent with `claude --continue`, which
/// goes on writing the same transcript, and the session its engine names is that transcript's
/// (`$.session.id()`, "the transcript file's name" in the engine's types), so an ask made before
/// the restart is not late for its session's sake (SKEIN-1956). While the box is down nothing
/// beats, and an answer then is late. A restart whose `--continue` failed starts a new
/// conversation, and that is a new session.
///
/// `None` when it cannot be said: no session named, no engine reader set ([`ENGINE_SESSION`]), or
/// no engine signal that names one (a runtime other than Claude, or a mod that predates the field).
pub fn session_ended(name: &str, session: &str) -> Option<bool> {
    if session.is_empty() {
        return None;
    }
    let (running, beating, _) = ENGINE_SESSION.get()?(name)?;
    match (running.is_empty(), beating) {
        (true, _) => None,
        (false, true) => Some(running != session),
        (false, false) => Some(true),
    }
}

/// **What a box's engine says of its session**: the session it names and whether it is beating,
/// or `None` with no engine signal. `signals::engine_session`, set once by the server as it starts.
///
/// Handed in rather than called, because `signals` reads it and this module is in the knot of
/// modules docs/modules.toml records: an edge from here to `signals` would pull `signals` and
/// `digest` back into it, which SKEIN-1735 cut them out of. Unset, as in a process that is not the
/// server, no session is ever read as ended, and only [`moved_on_since`] marks an answer late.
pub static ENGINE_SESSION: std::sync::OnceLock<EngineSession> = std::sync::OnceLock::new();

/// [`ENGINE_SESSION`]'s reader: box name in, what its engine says of its session out.
pub type EngineSession = fn(&str) -> Option<NamedSession>;

/// The session a box's engine names, whether it beats, and when it last did. It is the one in the
/// box's terminal: no other session of the box writes that signal (attention.ts, "One writer").
pub type NamedSession = (String, bool, Option<std::time::SystemTime>);

/// **The record of the session the box runs, or last ran** (SKEIN-2143): the one its engine names.
/// A `claude -p` in the box, or one a person runs in its shell, is a session with a record beside it,
/// and the newer file as long as it writes. With no engine signal, or a session named that has no
/// record yet, the most recently written, across every project slug: a rebuilt box can carry an older
/// slug beside the current one.
fn current_record(
    name: &Name,
    records: &[(std::path::PathBuf, std::time::SystemTime)],
) -> Option<std::path::PathBuf> {
    let named = ENGINE_SESSION.get().and_then(|of| of(name.as_str()));
    chosen_record(named, records)
}

/// How long after an engine's last beat something may still be written while its session runs.
const STILL_ITS: Duration = Duration::from_secs(90);

/// [`current_record`]'s choice. An engine that stopped beating names the box's last session only
/// while nothing was written well after it: a session whose mod did not load says nothing.
fn chosen_record(
    named: Option<NamedSession>,
    records: &[(std::path::PathBuf, std::time::SystemTime)],
) -> Option<std::path::PathBuf> {
    let newest = records.iter().max_by_key(|(_, at)| *at)?;
    let named = named
        .filter(|(_, beats, seen)| *beats || seen.is_some_and(|at| newest.1 <= at + STILL_ITS))
        .and_then(|(session, ..)| {
            let of_it = records.iter().filter(|(p, _)| session_of(p) == session);
            of_it.max_by_key(|(_, at)| *at)
        });
    Some(named.unwrap_or(newest).0.clone())
}

/// **Whether an answer to what box `name` asked at `asked` (RFC 3339), from agent session
/// `session`, comes late** (SKEIN-1566, TARGET 2d): the session that asked has ended
/// ([`session_ended`]), or the box has started another turn since it asked ([`moved_on_since`]).
/// What a box's answer is marked late on, for every kind the owner answers (`asks::answer`,
/// `substrate::decide`, `gitgate::decide`, `diskask::decide`). Either one unreadable counts as not
/// late: only the words of an answer turn on it, and a late answer is delivered as any other.
pub fn answered_late(name: &str, asked: &str, session: &str) -> bool {
    session_ended(name, session) == Some(true)
        || chrono::DateTime::parse_from_rfc3339(asked)
            .is_ok_and(|at| moved_on_since(name, at.with_timezone(&chrono::Utc)) == Some(true))
}

/// A main-thread `user` record's time, the turn it is in and whose words it holds
/// ([`moved_on_since`]), or `None` for any other: the assistant's, a subagent's, bookkeeping,
/// one with no `promptId` or no time. A tool's result is nobody's words.
fn turn_of(
    v: &serde_json::Value,
) -> Option<(chrono::DateTime<chrono::Utc>, String, Option<Whose>)> {
    if v.get("type")?.as_str()? != "user"
        || v.get("isSidechain").and_then(|s| s.as_bool()) == Some(true)
    {
        return None;
    }
    let turn = v.get("promptId")?.as_str().filter(|p| !p.is_empty())?;
    let at = chrono::DateTime::parse_from_rfc3339(v.get("timestamp")?.as_str()?).ok()?;
    let by = parse_line(v, 0).map(|m| match m.role == "harness" {
        true => Whose::Harness,
        false => Whose::Person,
    });
    Some((at.with_timezone(&chrono::Utc), turn.to_string(), by))
}

// ---------- search: the whole record, not the loaded tail ----------

/// Most messages one search returns. The cockpit draws each as a row, and past a couple of hundred
/// a list is not being read — the search wants narrowing.
pub const SEARCH_MAX_HITS: usize = 200;

/// Most bytes one search reads across every record it opens. A box's records together can be
/// gigabytes; the newest session is always read whole, and older ones until this is spent.
pub const SEARCH_MAX_SCAN: u64 = 512 * 1024 * 1024;

/// Longest line a search parses. A conversation line is kilobytes; a line past this is a tool's
/// output, which search does not read, and holding it whole would be the box choosing our memory.
const SEARCH_MAX_LINE: usize = 4 * 1024 * 1024;

/// Longest query, in characters.
pub const SEARCH_MAX_QUERY: usize = 200;

/// How much of a message stands either side of the match in a result.
const SNIPPET_BEFORE: usize = 60;
const SNIPPET_AFTER: usize = 120;

/// Whose words a search reads: the person's, the agent's, or everyone's, the harness's included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    User,
    Assistant,
    Both,
}

impl Who {
    pub fn parse(text: &str) -> Option<Who> {
        match text {
            "user" => Some(Who::User),
            "assistant" => Some(Who::Assistant),
            "" | "both" => Some(Who::Both),
            _ => None,
        }
    }
    fn takes(self, role: &str) -> bool {
        match self {
            Who::User => role == "user",
            Who::Assistant => role == "assistant",
            Who::Both => true,
        }
    }
}

/// One message a search found: where it is, who said it, and the stretch around the first match,
/// cut in three so the page can mark the match without parsing anything.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SearchHit {
    pub session: String,
    pub at: u64,
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ts: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sidechain: bool,
    pub before: String,
    pub matched: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscriptSearch {
    /// The session the box runs first, then the newest; and the newest message first within each.
    pub hits: Vec<SearchHit>,
    /// true when there were more matches than [`SEARCH_MAX_HITS`]
    pub capped: bool,
    /// the id of the session the box runs ([`current_record`]), so a result can say "this session"
    pub current: String,
    /// how many records were read, and how many were left unread by [`SEARCH_MAX_SCAN`]
    pub sessions: usize,
    pub unread: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// Search a box's conversation for `query`: case-insensitive plain text, in `who`'s messages, in
/// the session it runs or — `all` — in every session it has. Only what the Transcript tab shows as
/// text is read: tool calls, their output and thinking are not.
///
/// Reads the same tree [`read_transcript`] does, the same way: off the host, through
/// [`crate::boxfile`] — no link followed, no FIFO waited on, each file no further than the length
/// it had when it was opened.
pub fn search_transcript(
    name: &Name,
    query: &str,
    who: Who,
    all: bool,
) -> Result<TranscriptSearch, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("nothing to search for".into());
    }
    if query.chars().count() > SEARCH_MAX_QUERY {
        return Err(format!("a search is at most {SEARCH_MAX_QUERY} characters"));
    }
    let empty = |note: String| TranscriptSearch {
        hits: vec![],
        capped: false,
        current: String::new(),
        sessions: 0,
        unread: 0,
        note,
    };
    let runtime = agent_for_box(name);
    if runtime != "claude" {
        return Ok(empty(format!(
            "search reads Claude's record only — {runtime}'s has a different shape"
        )));
    }
    if shared_record(name).is_none() {
        return Ok(empty(
            "search reads a fleet box's record, and this box keeps its record inside itself".into(),
        ));
    }
    let mut records = session_records(&box_records(name));
    let of_the_box = current_record(name, &records);
    // The box's own session first, then the newest.
    records.sort_by_key(|(path, at)| (Some(path) != of_the_box.as_ref(), std::cmp::Reverse(*at)));
    let current = of_the_box.as_deref().map(session_of).unwrap_or_default();
    if !all {
        records.truncate(1);
    }
    let needle = Needle::new(query);
    let mut out = TranscriptSearch {
        hits: vec![],
        capped: false,
        current,
        sessions: 0,
        unread: 0,
        note: String::new(),
    };
    let mut budget = SEARCH_MAX_SCAN;
    for (i, (path, _)) in records.iter().enumerate() {
        // Full is not cut short: an older session is still read for one match more, which is what
        // says there are more than are shown.
        if out.capped {
            break;
        }
        // The box's own session is read whole whatever its size; an older one only while the budget
        // lasts, and never begun past it.
        if i > 0 && budget == 0 {
            out.unread = records.len() - i;
            break;
        }
        let keep = SEARCH_MAX_HITS - out.hits.len();
        let Ok((found, total, read)) = search_record(path, &needle, who, keep) else {
            continue; // a FIFO, a link or a device where a record should be: not a record
        };
        out.sessions += 1;
        budget = budget.saturating_sub(read);
        if total > found.len() {
            out.capped = true;
        }
        out.hits.extend(found.into_iter().rev());
    }
    if out.unread > 0 {
        out.note = format!(
            "{} older sessions were not searched — a search reads {}M at most",
            out.unread,
            SEARCH_MAX_SCAN >> 20
        );
    }
    Ok(out)
}

/// The query, ready to be looked for: lower-cased by character for the match itself, and — when it
/// is plain ASCII with nothing JSON escapes — as bytes, to skip a line without parsing it.
struct Needle {
    lower: String,
    chars: Vec<char>,
    raw: Option<Vec<u8>>,
}

impl Needle {
    fn new(query: &str) -> Needle {
        let lower: String = query.chars().flat_map(char::to_lowercase).collect();
        // A JSON writer escapes `"`, `\` and control characters, and Claude Code `&`, `<` and `>` in a
        // notice, so a query holding one is not in the line as typed; without one, an ASCII query is in the line's bytes exactly when it is
        // in the message, give or take case.
        let plain = query.is_ascii()
            && !query
                .chars()
                .any(|c| matches!(c, '"' | '\\' | '&' | '<' | '>') || c.is_control());
        Needle {
            chars: lower.chars().collect(),
            raw: plain.then(|| query.to_ascii_lowercase().into_bytes()),
            lower,
        }
    }

    /// Whether a raw line could hold the query at all.
    fn may_be_in(&self, line: &[u8]) -> bool {
        let Some(raw) = &self.raw else {
            return true;
        };
        line.windows(raw.len())
            .any(|w| w.iter().zip(raw).all(|(a, b)| a.to_ascii_lowercase() == *b))
    }

    /// The byte range of the first case-insensitive match in `text`.
    fn find(&self, text: &str) -> Option<(usize, usize)> {
        if !text.to_lowercase().contains(&self.lower) {
            return None;
        }
        let at: Vec<(usize, char)> = text.char_indices().collect();
        'start: for i in 0..at.len() {
            let mut k = 0;
            let mut j = i;
            while k < self.chars.len() {
                let Some((_, c)) = at.get(j) else {
                    continue 'start;
                };
                for lc in c.to_lowercase() {
                    if self.chars.get(k) != Some(&lc) {
                        continue 'start;
                    }
                    k += 1;
                }
                j += 1;
            }
            let end = at.get(j).map_or(text.len(), |(b, _)| *b);
            return Some((at[i].0, end));
        }
        None
    }
}

/// Search one record. Returns the last `keep` hits in record order, how many there were in all,
/// and how many bytes were read.
fn search_record(
    path: &std::path::Path,
    needle: &Needle,
    who: Who,
    keep: usize,
) -> std::io::Result<(std::collections::VecDeque<SearchHit>, usize, u64)> {
    use std::io::{BufRead, Read};
    let (file, meta) = open_record(path)?;
    let session = session_of(path);
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, file.take(meta.len()));
    let mut found = std::collections::VecDeque::new();
    let mut seen = ReadAgain::default();
    let boundary = Needle::new(BOUNDARY);
    let mut total = 0;
    let mut offset = 0u64;
    let mut line = Vec::new();
    loop {
        line.clear();
        let start = offset;
        let mut over = false;
        loop {
            let buf = reader.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            let (take, ends) = match buf.iter().position(|b| *b == b'\n') {
                Some(i) => (i, true),
                None => (buf.len(), false),
            };
            if !over {
                if line.len() + take <= SEARCH_MAX_LINE {
                    line.extend_from_slice(&buf[..take]);
                } else {
                    over = true;
                    line.clear();
                }
            }
            let used = take + usize::from(ends);
            reader.consume(used);
            offset += used as u64;
            if ends {
                break;
            }
        }
        if offset == start {
            break;
        }
        // A boundary is a short line, and says it is one near its start.
        let head = &line[..line.len().min(4096)];
        if over || !(needle.may_be_in(&line) || boundary.may_be_in(head)) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        let copy = seen.is_copy(&v);
        let Some(msg) = parse_line(&v, start).filter(|_| !copy) else {
            continue;
        };
        if !who.takes(&msg.role) {
            continue;
        }
        let Some((from, to)) = needle.find(&msg.text) else {
            continue;
        };
        total += 1;
        if keep == 0 {
            continue;
        }
        if found.len() == keep {
            found.pop_front();
        }
        found.push_back(SearchHit {
            session: session.clone(),
            at: start,
            role: msg.role,
            ts: msg.ts,
            sidechain: msg.sidechain,
            before: snippet_before(&msg.text[..from]),
            matched: one_line(&msg.text[from..to]),
            after: snippet_after(&msg.text[to..]),
        });
    }
    Ok((found, total, offset))
}

/// Whitespace runs — newlines included — as one space, so a snippet is one line. A run at either
/// end is kept as its space: it is what separates a snippet's halves from the match.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space && !out.is_empty() {
        out.push(' ');
    }
    out
}

fn snippet_before(text: &str) -> String {
    let flat = one_line(text);
    let n = flat.chars().count();
    if n <= SNIPPET_BEFORE {
        // the leading space a run collapsed to is kept: it separates the snippet from the match
        return flat.trim_start().to_string();
    }
    let tail: String = flat.chars().skip(n - SNIPPET_BEFORE).collect();
    format!("…{tail}")
}

fn snippet_after(text: &str) -> String {
    let flat = one_line(text);
    if flat.chars().count() <= SNIPPET_AFTER {
        return flat.trim_end().to_string();
    }
    let head: String = flat.chars().take(SNIPPET_AFTER).collect();
    format!("{head}…")
}

// ---------- history: the verification that briefly lived here ----------
#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::testutil::*;
    #[allow(unused_imports)]
    use std::{env, fs};

    // A box that is stopped, or whose sandbox is gone, still has its record, and that is precisely
    // when you most want to see what it had been doing. A fleet box binds its record in from the
    // host, so it is readable with nothing running at all.
    #[test]
    fn a_stopped_boxs_conversation_is_still_readable() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        // A placement whose anchor pid is long dead: the box is stopped, and place_of would refuse
        // to enter it. shared_record still identifies it as a fleet box, which is the distinction.
        crate::place::record_place(
            "web-main",
            &crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 0,
                home: String::new(),
                tree: "/boxes/web-main/tree".into(),
                sock: "/boxes/web-main/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let slug = crate::state::boxes::of_box(&crate::config::skein_home(), "web-main")
            .join("claude-projects/-boxes-web-main-tree");
        fs::create_dir_all(&slug).unwrap();
        fs::write(
            slug.join("s.jsonl"),
            "{\"type\":\"user\",\"message\":{\"content\":\"ship it\"}}\n\
             {\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n",
        )
        .unwrap();

        let view = read_transcript("web-main", TRANSCRIPT_MIN_BYTES).expect("read");
        assert_eq!(
            view.messages
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            ["ship it", "done"],
            "a stopped box's conversation must still render: {}",
            view.note
        );
        assert!(
            view.complete,
            "a short record was reported as a partial tail, so the cockpit would page for more"
        );

        // Read whole, with more messages than are shown: the oldest shown is not the record's first.
        let many: String = (0..=TRANSCRIPT_MAX_MSGS)
            .map(|i| format!("{{\"type\":\"user\",\"message\":{{\"content\":\"say {i}\"}}}}\n"))
            .collect();
        std::fs::write(slug.join("s.jsonl"), many).unwrap();
        let view = read_transcript("web-main", TRANSCRIPT_MAX_BYTES).expect("read");
        assert_eq!((view.from, view.messages[0].text.as_str()), (0, "say 1"));
        assert!(
            !view.complete,
            "the page says this is the beginning of the record"
        );
        env::remove_var("SKEIN_HOME");
    }

    #[test]
    fn the_transcript_reader_keeps_the_conversation_and_drops_the_bookkeeping() {
        // Line shapes taken from a real 14MB Claude Code record, whose 3800 lines are: user,
        // assistant, system, mode, permission-mode, last-prompt, file-history-snapshot,
        // file-history-delta, attachment, queue-operation, bridge-session. Only two are the
        // conversation; 913 of the "user" lines are tool_result payloads that would drown it.
        let body = concat!(
            r#"{"type":"mode","mode":"default"}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-07-31T08:10:00Z","message":{"role":"user","content":"restart the server"}}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-07-31T08:10:05Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"long private reasoning"},{"type":"text","text":"On it."},{"type":"tool_use","name":"Bash","input":{"command":"cargo build --bins","description":"build"}}]}}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-07-31T08:10:09Z","message":{"role":"user","content":[{"type":"tool_result","content":"<12MB of build output>"}]}}"#,
            "\n",
            r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-07-31T08:11:00Z","message":{"role":"assistant","content":[{"type":"text","text":"subagent says hi"}]}}"#,
            "\n",
            r#"{"type":"file-history-snapshot","messageId":"x"}"#,
            "\n",
        );
        let msgs = parse_transcript_jsonl(body);
        assert_eq!(
            msgs.len(),
            3,
            "two conversation turns + one subagent line: {msgs:#?}"
        );
        assert_eq!(msgs[0].role, "user");
        assert_eq!(
            msgs[0].text, "restart the server",
            "a string content body is the human's message"
        );
        assert_eq!(
            msgs[1].text, "On it.",
            "thinking is not the conversation and is dropped"
        );
        assert_eq!(
            msgs[1].tools,
            vec!["Bash(cargo build --bins)"],
            "tool calls are summarised, not inlined"
        );
        assert!(
            msgs[2].sidechain,
            "subagent chatter is marked so the UI can dim it"
        );
        // a tool_result-only turn carries no human-readable content and must not become a message
        assert!(
            !msgs.iter().any(|m| m.text.contains("12MB")),
            "tool results stay out of the view"
        );
    }

    #[test]
    fn a_half_line_from_the_tail_is_never_parsed_as_a_message() {
        // Reading the last N bytes of a JSONL file almost always lands mid-line. That fragment is
        // not a record; parsing it would render a message with no role and half a sentence.
        let fragment =
            r#"pe":"assistant","message":{"content":[{"type":"text","text":"...half a line"}]}}"#;
        assert!(parse_transcript_jsonl(fragment).is_empty());
        let after = format!(
            "{fragment}\n{}",
            r#"{"type":"user","message":{"content":"whole line"}}"#
        );
        // the reader drops everything up to the first newline when it tailed; the parser also
        // refuses the fragment on its own, so both halves of the defence hold
        assert_eq!(parse_transcript_jsonl(&after).len(), 1);
    }

    #[test]
    fn long_messages_and_tool_details_are_clipped_not_dumped() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(clip("abcdefghij", 4), "abcd…");
        let huge = "x".repeat(TRANSCRIPT_MAX_TEXT + 500);
        let line = format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{huge}"}}]}}}}"#
        );
        let msgs = parse_transcript_jsonl(&line);
        assert_eq!(
            msgs[0].text.chars().count(),
            TRANSCRIPT_MAX_TEXT + 1,
            "clipped, with the ellipsis"
        );
        // a write tool's input is the whole file — the summary must take the path, not the content
        let write = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"/src/lib.rs","content":"...entire file..."}}]}}"#;
        assert_eq!(
            parse_transcript_jsonl(write)[0].tools,
            vec!["Write(/src/lib.rs)"]
        );
    }

    // The cockpit reads the newest `*.jsonl` under a fleet box's `claude-projects/`, which the box
    // writes. Planted: a FIFO newer than the real record, and a slug linked to a directory outside
    // holding a newer record still. Fails if the tail read opens plainly (the FIFO is newer than
    // the real record, so the open waits for a writer and `within` fails), or if the walk follows
    // the link (the outside record is the newest and the path below is not the real one).
    #[test]
    fn a_fifo_or_a_linked_slug_in_a_boxs_record_is_not_followed() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        crate::place::record_place(
            "web-main",
            &crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 0,
                home: String::new(),
                tree: "/boxes/web-main/tree".into(),
                sock: "/boxes/web-main/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let projects = crate::state::boxes::of_box(&crate::config::skein_home(), "web-main")
            .join("claude-projects");
        let slug = projects.join("-boxes-web-main-tree");
        fs::create_dir_all(&slug).unwrap();
        fs::write(
            slug.join("s.jsonl"),
            "{\"type\":\"user\",\"message\":{\"content\":\"ship it\"}}\n",
        )
        .unwrap();
        let outside = home.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("newest.jsonl"),
            "{\"type\":\"user\",\"message\":{\"content\":\"not this box's\"}}\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, slug.join("linked")).unwrap();
        // The FIFO is the newest file: the record is stamped a minute into the past.
        let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(slug.join("s.jsonl"))
            .and_then(|f| f.set_times(fs::FileTimes::new().set_modified(earlier)))
            .unwrap();
        let fifo = slug.join("z.jsonl");
        crate::boxfile::plant_fifo(&fifo);
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(outside.join("newest.jsonl"))
            .and_then(|f| f.set_times(fs::FileTimes::new().set_modified(later)))
            .unwrap();

        let view = crate::boxfile::within(&fifo, "the transcript tail", || {
            read_transcript("web-main", TRANSCRIPT_MIN_BYTES)
        })
        .expect("read");
        assert_eq!(view.path, slug.join("s.jsonl").to_string_lossy());
        assert_eq!(
            view.messages
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            ["ship it"]
        );
    }

    // ---------- search ----------

    /// A placed fleet box `web-main` whose `claude-projects/` is returned, under pinned homes.
    fn searchable_box(home: &std::path::Path) -> std::path::PathBuf {
        crate::place::record_place(
            "web-main",
            &crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 0,
                home: String::new(),
                tree: "/boxes/web-main/tree".into(),
                sock: "/boxes/web-main/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let _ = home;
        let slug = crate::state::boxes::of_box(&crate::config::skein_home(), "web-main")
            .join("claude-projects/-boxes-web-main-tree");
        fs::create_dir_all(&slug).unwrap();
        slug
    }

    /// **A record is read from the box's own directory** (SKEIN-2039), when its slug becomes a link
    /// after the records were listed.
    ///
    /// **What would make it fail**: opening the record by its whole path.
    #[test]
    fn a_record_is_only_ever_read_from_the_boxs_own_directory() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let beside = home.join("beside");
        fs::create_dir_all(&beside).unwrap();
        fs::write(slug.join("s.jsonl"), user("2026-10-01T00:00:00Z", "ours")).unwrap();
        fs::write(
            beside.join("s.jsonl"),
            user("2026-10-01T00:00:00Z", "beside"),
        )
        .unwrap();
        let name = Name::new("web-main").unwrap();
        let find = |what| {
            search_transcript(&name, what, Who::Both, false)
                .unwrap()
                .hits
                .len()
        };
        assert_eq!(find("ours"), 1);
        let swapping = crate::boxfile::swap::link_at("reading", slug, beside);
        assert_eq!(find("beside"), 0, "a record beside the box's own was read");
        drop(swapping);
    }

    /// **Records are listed from the box's own directory**, when its slug becomes a link after it
    /// was seen to be a directory and before it is listed.
    ///
    /// **What would make it fail**: listing the slug by its path, which gives the names and times
    /// in the directory the link leads to.
    #[test]
    fn records_are_only_ever_listed_from_the_boxs_own_directory() {
        let home = tempdir();
        let (records, beside) = (home.join("records"), home.join("beside"));
        let slug = records.join("-work");
        for (dir, file) in [(&slug, "ours.jsonl"), (&beside, "beside.jsonl")] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(file), "{}\n").unwrap();
        }
        let listed = || -> Vec<_> {
            let found = session_records(&records).into_iter();
            found.map(|(path, _)| path).collect()
        };
        assert_eq!(listed(), [slug.join("ours.jsonl")]);
        let swapping = crate::boxfile::swap::link_at("listing", slug, beside);
        assert_eq!(listed(), Vec::<std::path::PathBuf>::new());
        drop(swapping);
    }

    fn user(ts: &str, text: &str) -> String {
        serde_json::json!({"type": "user", "timestamp": ts, "message": {"role": "user", "content": text}})
            .to_string()
    }

    fn claude(ts: &str, text: &str) -> String {
        serde_json::json!({"type": "assistant", "timestamp": ts, "message": {"role": "assistant",
            "content": [{"type": "text", "text": text}]}})
        .to_string()
    }

    fn stamp(path: &std::path::Path, secs_ago: u64) {
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(secs_ago);
        fs::File::options()
            .write(true)
            .open(path)
            .and_then(|f| f.set_times(fs::FileTimes::new().set_modified(when)))
            .unwrap();
    }

    /// Two sessions: an older one, and the newest — which has the parser mentioned once by each
    /// side and again in a tool call, a tool's output and a thought, none of which is the
    /// conversation.
    fn two_sessions(slug: &std::path::Path) {
        let old = [
            user("2026-10-01T09:00:00Z", "is the parser done?"),
            claude("2026-10-01T09:00:05Z", "Not yet."),
        ];
        fs::write(slug.join("older.jsonl"), old.join("\n") + "\n").unwrap();
        stamp(&slug.join("older.jsonl"), 3600);
        let new = [
            user("2026-10-02T09:00:00Z", "Where does the PARSER live?"),
            serde_json::json!({"type": "assistant", "timestamp": "2026-10-02T09:00:03Z", "message": {"content": [
                {"type": "thinking", "thinking": "the parser is in src"},
                {"type": "tool_use", "name": "Grep", "input": {"pattern": "parser"}}]}})
            .to_string(),
            serde_json::json!({"type": "user", "timestamp": "2026-10-02T09:00:04Z", "message": {"content": [
                {"type": "tool_result", "content": "src/parser.rs: fn parser()"}]}})
            .to_string(),
            claude("2026-10-02T09:00:05Z", "The parser lives in `src/transcript.rs`."),
        ];
        fs::write(slug.join("newest.jsonl"), new.join("\n") + "\n").unwrap();
    }

    fn said(found: &TranscriptSearch) -> Vec<(String, String, String)> {
        found
            .hits
            .iter()
            .map(|h| (h.session.clone(), h.role.clone(), h.matched.clone()))
            .collect()
    }

    // Fails if a filter is ignored (the user and Claude lists come back with both sides), if the
    // tool call, its output or the thought is searched (a third hit, matching `parser` in them), or
    // if the match is case-sensitive (the user's `PARSER` is missed).
    #[test]
    fn each_filter_reads_only_whose_words_it_names_and_never_a_tool() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        two_sessions(&slug);
        let s = |who| {
            said(
                &search_transcript(
                    &crate::util::Name::new("web-main").unwrap(),
                    "parser",
                    who,
                    false,
                )
                .unwrap(),
            )
        };
        let me = (
            "newest".to_string(),
            "user".to_string(),
            "PARSER".to_string(),
        );
        let it = (
            "newest".to_string(),
            "assistant".to_string(),
            "parser".to_string(),
        );
        assert_eq!(s(Who::User), std::slice::from_ref(&me));
        assert_eq!(s(Who::Assistant), std::slice::from_ref(&it));
        assert_eq!(s(Who::Both), [it, me], "both sides, the newest first");
    }

    // Fails if `all` is ignored (the older session's question is missing), or if the default
    // scope reads more than the newest session (it is there without `all`).
    #[test]
    fn the_default_scope_is_the_newest_session_and_all_reads_every_one() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        two_sessions(&slug);
        let this = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "parser",
            Who::User,
            false,
        )
        .unwrap();
        assert_eq!(this.sessions, 1);
        assert_eq!(this.current, "newest");
        assert!(this.hits.iter().all(|h| h.session == "newest"));
        let every = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "parser",
            Who::User,
            true,
        )
        .unwrap();
        assert_eq!(
            said(&every),
            [
                ("newest".into(), "user".into(), "PARSER".into()),
                ("older".into(), "user".into(), "parser".into()),
            ],
            "every session, the newest first"
        );
        assert_eq!(every.sessions, 2);
        assert_eq!(every.hits[1].before, "is the ");
        assert_eq!(every.hits[1].after, " done?");
    }

    // The whole session, not the window the tab has loaded: the message the search must find is
    // the first line, behind more than the largest tail the tab ever reads. Fails if search reads
    // through `read_transcript`'s tail. And opening the record at that hit's offset must return a
    // window holding that very message — fails if `at` is ignored (the window is the tail, which
    // does not hold it).
    #[test]
    fn a_match_older_than_any_tail_is_found_and_opened_where_it_is() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let filler = serde_json::json!({"type": "mode", "pad": "y".repeat(1000)}).to_string();
        let mut lines = vec![user(
            "2026-10-02T08:00:00Z",
            "the very first ask: rename the widget",
        )];
        lines.extend(std::iter::repeat_n(filler, 40));
        lines.push(user("2026-10-02T09:00:00Z", "and the last one"));
        fs::write(slug.join("long.jsonl"), lines.join("\n") + "\n").unwrap();
        let tail = read_transcript("web-main", TRANSCRIPT_MIN_BYTES).unwrap();
        assert!(
            !tail.messages.iter().any(|m| m.text.contains("widget")),
            "the control: the tail does not reach the first message"
        );
        let found = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "WIDGET",
            Who::Both,
            false,
        )
        .unwrap();
        assert_eq!(
            said(&found),
            [("long".into(), "user".into(), "widget".into())]
        );
        let hit = &found.hits[0];
        let opened = read_transcript_at(
            &crate::util::Name::new("web-main").unwrap(),
            TRANSCRIPT_MIN_BYTES,
            Some(&hit.session),
            Some(hit.at),
        )
        .unwrap();
        let there = opened.messages.iter().find(|m| m.at == hit.at);
        assert_eq!(
            there.map(|m| m.text.as_str()),
            Some("the very first ask: rename the widget")
        );
        assert!(
            !opened.latest,
            "a window at an old message is not the end of the record"
        );
        assert!(opened.current);
    }

    /// **The last few steps before an ask** (SKEIN-1590): the messages before that time, newest
    /// last, at most `steps` of them, the main thread only — and found however busy the turn after
    /// the ask was.
    ///
    /// What would make it fail: a message at or after `before` returned (the ask's own answer, or
    /// what came after it); more than `steps`, or the oldest instead of the newest; a subagent's
    /// message counted as a step; the window cut to the newest messages before it is filtered, so
    /// that the 500 messages after the ask push the ones before it out (`parse_records`'s cap).
    #[test]
    fn the_steps_before_an_ask_are_the_last_ones_before_it() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let mut lines = vec![
            user("2026-10-02T09:00:00Z", "step one"),
            claude("2026-10-02T09:00:01Z", "step two"),
            serde_json::json!({"type": "assistant", "timestamp": "2026-10-02T09:00:02Z",
                "isSidechain": true, "message": {"content": [{"type": "text", "text": "a subagent"}]}})
            .to_string(),
            serde_json::json!({"type": "assistant", "timestamp": "2026-10-02T09:00:03Z",
                "message": {"content": [{"type": "tool_use", "name": "Bash",
                    "input": {"command": "make test"}}]}})
            .to_string(),
            claude("2026-10-02T09:00:04Z", "step four"),
            claude("2026-10-02T09:00:05Z", "the ask itself"),
        ];
        // A busy turn after the ask: more messages than any one read keeps, and more bytes than
        // the first window, so the steps are only reached by reading further back.
        let pad = "x".repeat(600);
        lines.extend(
            (0..TRANSCRIPT_MAX_MSGS + 100)
                .map(|i| claude("2026-10-02T09:10:00Z", &format!("after the ask {i} {pad}"))),
        );
        fs::write(slug.join("newest.jsonl"), lines.join("\n") + "\n").unwrap();
        let ask = chrono::DateTime::parse_from_rfc3339("2026-10-02T09:00:05Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        let view =
            read_transcript_before(&crate::util::Name::new("web-main").unwrap(), ask, 3).unwrap();
        let said: Vec<(String, String)> = view
            .messages
            .iter()
            .map(|m| (m.text.clone(), m.tools.join(",")))
            .collect();
        assert_eq!(
            said,
            [
                ("step two".to_string(), String::new()),
                (String::new(), "Bash(make test)".to_string()),
                ("step four".to_string(), String::new()),
            ]
        );
        assert!(!view.latest, "the record goes on past the ask");
        assert!(!view.complete, "there is an older step than these");

        let all =
            read_transcript_before(&crate::util::Name::new("web-main").unwrap(), ask, 10).unwrap();
        assert_eq!(all.messages.len(), 4, "{:?}", all.messages);
        assert!(all.complete);
    }

    /// **A box has moved on when a turn after the moment names another prompt**, and only then:
    /// the same turn going on (its tool results), a subagent's lines in the record, and a newer
    /// subagent record beside it are not the box moving on; a new prompt is, and so is a session
    /// begun after the moment.
    ///
    /// What would make it fail: `moved_on_since` counting any line after the moment (the same
    /// turn's tool result reads as moved on); not skipping `isSidechain`; reading the newest
    /// `*.jsonl` at any depth (the subagent record, all after the moment and of another prompt, is
    /// read instead of the session's); or a session that begins after the moment read as not
    /// knowing.
    #[test]
    fn a_box_has_moved_on_when_a_later_line_names_another_prompt() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let turn = |ts: &str, prompt: &str, sidechain: bool| {
            serde_json::json!({"type": "user", "timestamp": ts, "promptId": prompt,
                "isSidechain": sidechain, "message": {"content": [{"type": "tool_result", "content": "ok"}]}})
            .to_string()
        };
        let ask = chrono::DateTime::parse_from_rfc3339("2026-10-02T09:00:05Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let write = |lines: &[String]| {
            fs::write(slug.join("session.jsonl"), lines.join("\n") + "\n").unwrap();
            stamp(&slug.join("session.jsonl"), 60);
        };
        let asking = vec![
            turn("2026-10-02T09:00:00Z", "p-ask", false),
            claude("2026-10-02T09:00:04Z", "asking"),
            turn("2026-10-02T09:00:06Z", "p-ask", false),
            turn("2026-10-02T09:00:07Z", "p-sub", true),
        ];
        write(&asking);
        // A subagent's own record, newer than the session's and all of another prompt.
        let sub = slug.join("session/subagents");
        fs::create_dir_all(&sub).unwrap();
        fs::write(
            sub.join("agent-a1.jsonl"),
            turn("2026-10-02T09:00:30Z", "p-other", false) + "\n",
        )
        .unwrap();
        assert_eq!(
            moved_on_since("web-main", ask),
            Some(false),
            "the same turn"
        );

        let mut later = asking.clone();
        later.push(user("2026-10-02T09:01:00Z", "something else"));
        later.push(turn("2026-10-02T09:01:01Z", "p-next", false));
        write(&later);
        assert_eq!(moved_on_since("web-main", ask), Some(true), "a new prompt");

        write(&[turn("2026-10-02T09:02:00Z", "p-new-session", false)]);
        assert_eq!(moved_on_since("web-main", ask), Some(true), "a new session");
    }

    /// **What the harness writes in the person's place is never told as theirs, and theirs always
    /// is** (SKEIN-2104). Each shape is one Claude Code writes, with made-up words.
    ///
    /// What would make it fail: `whose` not asked, or one of its marks not read; a mark of the
    /// person's losing to the look of what they typed; or a record that cannot be told taken from
    /// them.
    #[test]
    fn a_user_record_is_told_as_the_persons_or_the_harnesss() {
        use serde_json::json;
        let notice = "<task-notification>\n<task-id>a1</task-id>\n</task-notification>";
        let kept = format!("{KEPT_HEADING}\n\nTracker items you hold: none");
        let cases = [
            // The harness's, by their marks.
            (
                "harness",
                json!({"origin": {"kind": "task-notification"}, "promptSource": "system"}),
                notice,
            ),
            (
                "harness",
                json!({"origin": {"kind": "task-notification"}, "isMeta": true}),
                "keep going",
            ),
            (
                "harness",
                json!({"origin": {"kind": "peer", "from": "b2"}, "isMeta": true}),
                "Another Claude session sent a message",
            ),
            (
                "harness",
                json!({"origin": {"kind": "coordinator"}, "isMeta": true}),
                "one more thing",
            ),
            (
                "harness",
                json!({"origin": {"kind": "plugin", "name": "skein"}, "promptSource": "system"}),
                "The skein plugin sent a message",
            ),
            ("harness", json!({"promptSource": "system"}), "a wakeup"),
            (
                "harness",
                json!({"isMeta": true}),
                "Stop hook feedback:\nnot yet",
            ),
            (
                "harness",
                json!({"isCompactSummary": true}),
                "This session is being continued",
            ),
            ("harness", json!({"isSidechain": true}), "find every widget"),
            // The harness's with no mark, by text it writes whole.
            ("harness", json!({}), notice),
            (
                "harness",
                json!({}),
                "<system-reminder>\nthe date changed\n</system-reminder>",
            ),
            (
                "harness",
                json!({}),
                "<bash-stdout>ok</bash-stdout><bash-stderr></bash-stderr>",
            ),
            ("harness", json!({}), kept.as_str()),
            // The person's, by their marks, whatever they typed.
            (
                "user",
                json!({"origin": {"kind": "human"}, "promptSource": "typed"}),
                notice,
            ),
            (
                "user",
                json!({"origin": {"kind": "human"}, "isMeta": true}),
                "stop there",
            ),
            (
                "user",
                json!({"origin": {"kind": "human"}, "isSidechain": true}),
                "look in tests too",
            ),
            ("user", json!({"promptSource": "queued"}), kept.as_str()),
            (
                "user",
                json!({"origin": {"kind": "plugin", "asUser": true}, "promptSource": "system"}),
                "start the plan",
            ),
            // What cannot be told.
            ("user", json!({}), "rename the widget"),
            ("user", json!({}), "why does <task-notification> show here?"),
            ("user", json!({}), "<task-notification> is what I see"),
            ("user", json!({}), "Tool loaded."),
            (
                "user",
                json!({"origin": {"kind": "not known here"}, "isMeta": true}),
                "hello",
            ),
            ("user", json!({"promptSource": "sdk"}), "rename the widget"),
            ("user", json!({}), "<command-name>/compact</command-name>"),
            ("user", json!({}), "[Request interrupted by user]"),
        ];
        let mut wrong = Vec::new();
        for (role, marks, text) in cases {
            let mut line = json!({"type": "user", "message": {"content": text}});
            for (k, v) in marks.as_object().unwrap() {
                line[k] = v.clone();
            }
            let said = parse_transcript_jsonl(&line.to_string());
            if said.len() != 1 || said[0].role != role || said[0].text != text {
                wrong.push(format!("{marks} {text:?}, wanted {role}: {said:?}"));
            }
        }
        let loaded = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "content": "found"}, {"type": "text", "text": "Tool loaded."}]}});
        let said = parse_transcript_jsonl(&loaded.to_string());
        if said.len() != 1 || said[0].role != "harness" {
            wrong.push(format!("beside a tool's result: {said:?}"));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        // The plugin writes the heading in a language of its own.
        assert!(include_str!("plugin/hooks/keeper.ts").contains(&format!("'{KEPT_HEADING}'")));
    }

    /// A `queued_command` record as Claude Code writes one, with made-up words: `a` over the marks
    /// of what a person typed.
    fn taken_in(ts: &str, prompt: serde_json::Value, a: serde_json::Value) -> String {
        let mut attachment = serde_json::json!({"type": "queued_command", "prompt": prompt,
            "source_uuid": ts, "commandMode": "prompt", "origin": {"kind": "human"}, "timestamp": ts});
        for (k, v) in a.as_object().unwrap() {
            attachment[k] = v.clone();
        }
        serde_json::json!({"type": "attachment", "timestamp": ts, "isSidechain": false,
            "attachment": attachment, "rendered": [{"content": "<system-reminder>\nas the agent read it"}]})
        .to_string()
    }

    /// **What the person typed while a turn ran is in the conversation once, where the turn took it
    /// in**, in the tab, in "what led up to this" and in search (SKEIN-2108), though a compaction
    /// wrote it into the record again. What else such a record can hold is not told as theirs.
    ///
    /// What would make it fail: `queued_command` not read; one written again shown again, by any of
    /// the three; the two times the person typed the same words taken for one; or `whose` not
    /// reading the marks where such a record has them.
    #[test]
    fn what_was_typed_while_a_turn_ran_is_the_persons_words_once() {
        use serde_json::json;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let typed = taken_in("2026-10-02T09:00:02Z", "check the hinges".into(), json!({}));
        let blocks = json!([{"type": "text", "text": "like this hinge"}, {"type": "image"}]);
        let lines = [
            user("2026-10-02T09:00:00Z", "paint the door"),
            claude("2026-10-02T09:00:01Z", "painting"),
            typed.clone(),
            taken_in("2026-10-02T09:00:03Z", blocks, json!({"origin": null})),
            taken_in(
                "2026-10-02T09:00:04Z",
                "<agent-message from=\"a1\">\na hinge squeaks\n</agent-message>".into(),
                json!({"origin": {"kind": "peer"}, "isMeta": true}),
            ),
            taken_in(
                "2026-10-02T09:00:05Z",
                "the hinge plugin speaks".into(),
                json!({"origin": {"kind": "plugin", "name": "p"}}),
            ),
            taken_in(
                "2026-10-02T09:00:06Z",
                "a hinge was oiled".into(),
                json!({"origin": null, "commandMode": "task-notification"}),
            ),
            claude("2026-10-02T09:00:07Z", "done"),
            compacted("2026-10-02T09:00:08Z"),
            typed,
            taken_in("2026-10-02T09:00:09Z", "check the hinges".into(), json!({})),
        ];
        fs::write(slug.join("session.jsonl"), lines.join("\n") + "\n").unwrap();
        stamp(&slug.join("session.jsonl"), 60);
        let want = [
            ("user", "paint the door"),
            ("assistant", "painting"),
            ("user", "check the hinges"),
            ("user", "like this hinge"),
            ("assistant", "done"),
            ("user", "check the hinges"),
        ];
        let said = |v: &TranscriptView| -> Vec<(String, String)> {
            v.messages
                .iter()
                .map(|m| (m.role.clone(), m.text.clone()))
                .collect()
        };
        let want: Vec<(String, String)> = want.map(|(r, t)| (r.into(), t.into())).into();
        assert_eq!(
            said(&read_transcript("web-main", 1 << 20).unwrap()),
            want,
            "the tab"
        );
        let name = crate::util::Name::new("web-main").unwrap();
        let ask = chrono::DateTime::parse_from_rfc3339("2026-10-02T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let led = read_transcript_before(&name, ask, 20).unwrap();
        assert_eq!(said(&led), want, "what led up to it");
        let hits = search_transcript(&name, "hinge", Who::Both, false)
            .unwrap()
            .hits;
        let hits: Vec<(&str, &str)> = hits
            .iter()
            .map(|h| (h.role.as_str(), h.ts.as_str()))
            .collect();
        assert_eq!(
            hits,
            [
                ("user", "2026-10-02T09:00:09Z"),
                ("user", "2026-10-02T09:00:03Z"),
                ("user", "2026-10-02T09:00:02Z"),
            ],
            "search"
        );
    }

    /// The line a compaction leaves where it cut the conversation.
    fn compacted(ts: &str) -> String {
        serde_json::json!({"type": "system", "subtype": "compact_boundary", "timestamp": ts,
            "content": "Conversation compacted"})
        .to_string()
    }

    /// `line` as a compaction writes it again: a record of its own, in the turn it is written in,
    /// which newer versions of Claude Code say is a copy, and of what.
    fn again(line: &str, of: Option<&str>) -> String {
        let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
        v["uuid"] = format!("again-{}", v["uuid"]).into();
        v["promptId"] = "p-latest".into();
        if v["type"] == "assistant" {
            v["message"]["usage"] = serde_json::json!({"input_tokens": 0, "output_tokens": 0});
        }
        if let Some(of) = of {
            v["copyOf"] = of.into();
        }
        v.to_string()
    }

    /// **What a compaction kept is shown once** (SKEIN-2113), where it was said: in the tab, in
    /// "what led up to this" and in search, whether or not the copy says it is one. What was said
    /// twice is shown twice: queued together, so sent in the same millisecond, or said again after
    /// the compaction. **A part of the record that starts after the original shows the copy**, and
    /// one that reaches back to the original shows that and not the copy, so nothing kept is
    /// missing from either.
    ///
    /// What would make it fail: a reader of the three not asking what is a copy; the words and the
    /// time alone taken for one; or a copy left out whose original was not read.
    #[test]
    fn what_a_compaction_kept_is_shown_once() {
        use serde_json::json;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let record = searchable_box(&home).join("session.jsonl");
        let name = crate::util::Name::new("web-main").unwrap();
        let with_id = |line: String, id: &str| {
            let mut v: serde_json::Value = serde_json::from_str(&line).unwrap();
            v["uuid"] = id.into();
            v.to_string()
        };
        let call = json!({"type": "assistant", "timestamp": "2026-10-02T09:00:03Z", "message": {
            "id": "m2", "content": [{"type": "tool_use", "name": "Bash",
                "input": {"command": "oil the hinge"}}]}});
        let kept = [
            with_id(user("2026-10-02T09:00:01Z", "the same hinge"), "u1"),
            with_id(user("2026-10-02T09:00:01Z", "the same hinge"), "u2"),
            with_id(claude("2026-10-02T09:00:02Z", "oiling the hinge"), "a1"),
            with_id(call.to_string(), "a2"),
        ];
        // More than the smallest part of a record that is read.
        let bulk = json!({"type": "user", "timestamp": "2026-10-02T09:00:04Z", "message": {
            "content": [{"type": "tool_result", "content": "x".repeat(300 * 1024)}]}});
        let after = [
            user("2026-10-02T09:00:07Z", "the same hinge"),
            claude("2026-10-02T09:00:08Z", "oiled"),
        ];
        let said = |v: TranscriptView| -> Vec<String> {
            let one = |m: TranscriptMsg| format!("{} {}{}", m.ts, m.text, m.tools.join(","));
            v.messages.into_iter().map(one).collect()
        };
        let four = [
            "2026-10-02T09:00:01Z the same hinge",
            "2026-10-02T09:00:01Z the same hinge",
            "2026-10-02T09:00:02Z oiling the hinge",
            "2026-10-02T09:00:03Z Bash(oil the hinge)",
        ];
        let two = [
            "2026-10-02T09:00:07Z the same hinge",
            "2026-10-02T09:00:08Z oiled",
        ];
        for marked in [false, true] {
            let mut lines = Vec::from(kept.clone());
            lines.push(bulk.to_string());
            lines.push(compacted("2026-10-02T09:00:05Z"));
            for (line, id) in kept.iter().zip(["u1", "u2", "a1", "a2"]) {
                lines.push(again(line, marked.then_some(id)));
            }
            lines.extend(after.clone());
            fs::write(&record, lines.join("\n") + "\n").unwrap();
            stamp(&record, 60);
            let once = [&four[..], &two[..]].concat();

            let whole = read_transcript("web-main", 1 << 20).unwrap();
            assert!(whole.complete);
            assert_eq!(said(whole), once, "the tab, marked: {marked}");
            let part = read_transcript("web-main", TRANSCRIPT_MIN_BYTES).unwrap();
            assert!(!part.complete, "the original is not in this part");
            assert_eq!(said(part), once, "a part of it, marked: {marked}");

            let at = |s: &str| {
                chrono::DateTime::parse_from_rfc3339(s)
                    .unwrap()
                    .with_timezone(&chrono::Utc)
            };
            let led = read_transcript_before(&name, at("2026-10-02T09:00:09Z"), 20).unwrap();
            assert_eq!(said(led), once, "what led up to it, marked: {marked}");

            let hits = search_transcript(&name, "hinge", Who::Both, false)
                .unwrap()
                .hits;
            let times: Vec<&str> = hits.iter().map(|h| &h.ts[17..19]).collect();
            assert_eq!(times, ["07", "02", "01", "01"], "search, marked: {marked}");
            let original = fs::read_to_string(&record).unwrap();
            assert!(
                hits.iter()
                    .skip(1)
                    .all(|h| h.at < original.find(&"x".repeat(9)).unwrap() as u64),
                "a result opens the record where it was said: {hits:?}"
            );
        }
    }

    /// **What a compaction wrote again does not hide that a box moved on** (SKEIN-2113): a copy has
    /// its original's time and can name the turn it was copied in, which began after the question.
    ///
    /// What would make it fail: `moved_on_since` reading a copy as a line of its turn, whether its
    /// original is in the part that was read or before it.
    #[test]
    fn a_copy_does_not_put_a_later_turn_before_the_question() {
        use serde_json::json;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let record = searchable_box(&home).join("session.jsonl");
        let line = |s: u32, id: &str, prompt: &str, content: serde_json::Value| {
            json!({"type": "user", "uuid": id, "promptId": prompt,
                "timestamp": format!("2026-10-02T09:00:{s:02}Z"), "message": {"content": content}})
            .to_string()
        };
        let result = |of: &str| json!([{"type": "tool_result", "content": of}]);
        let ask = chrono::DateTime::parse_from_rfc3339("2026-10-02T09:00:05Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        for marked in [false, true] {
            for bulk in [1, 300 * 1024] {
                let kept = line(1, "r1", "p-ask", result("ok"));
                let lines = [
                    line(0, "u0", "p-ask", "paint the door".into()),
                    kept.clone(),
                    line(6, "r2", "p-ask", result(&"x".repeat(bulk))),
                    line(10, "u1", "p-latest", "now the window".into()),
                    compacted("2026-10-02T09:00:11Z"),
                    again(&kept, marked.then_some("r1")),
                    line(12, "r3", "p-latest", result("ok")),
                ];
                fs::write(&record, lines.join("\n") + "\n").unwrap();
                stamp(&record, 60);
                assert_eq!(
                    moved_on_since("web-main", ask),
                    Some(true),
                    "marked: {marked}, {bulk} bytes between"
                );
            }
        }
    }

    /// **A notice reads as its summary sentence** (SKEIN-2108), as it was before Claude Code escaped
    /// it, in the tab and to search. The person's own words that look like one are left as typed,
    /// and so is a notice with no summary.
    ///
    /// What would make it fail: the notice's markup shown; the summary left escaped, or a search for
    /// what it shows skipping its line; a `<summary>` in the agent's result taken for the notice's;
    /// or what a person pasted cut down to its summary.
    #[test]
    fn a_notice_reads_as_its_summary_sentence() {
        use serde_json::json;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let notice = "<task-notification>\n<task-id>a1</task-id>\n<status>completed</status>\n\
                      <summary>Agent \"sand &amp; varnish\" finished</summary>\n\
                      <result><summary>all smooth</summary></result>\n</task-notification>";
        let bare = "<task-notification>\n<task-id>a1</task-id>\n</task-notification>";
        let line = |ts: &str, kind: &str, text: &str| {
            json!({"type": "user", "timestamp": ts, "origin": {"kind": kind},
                "message": {"role": "user", "content": text}})
            .to_string()
        };
        let lines = [
            line("2026-10-02T09:00:00Z", "task-notification", notice),
            line("2026-10-02T09:00:01Z", "human", notice),
            line("2026-10-02T09:00:02Z", "task-notification", bare),
        ];
        fs::write(slug.join("session.jsonl"), lines.join("\n") + "\n").unwrap();
        stamp(&slug.join("session.jsonl"), 60);
        let view = read_transcript("web-main", 1 << 20).unwrap();
        let said: Vec<(&str, &str)> = view
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.text.as_str()))
            .collect();
        let sentence = "Agent \"sand & varnish\" finished";
        assert_eq!(
            said,
            [("harness", sentence), ("user", notice), ("harness", bare)]
        );
        let name = crate::util::Name::new("web-main").unwrap();
        let found = search_transcript(&name, "sand & varnish", Who::Both, false).unwrap();
        assert_eq!(found.hits.len(), 1, "{:?}", found.hits);
        assert_eq!(found.hits[0].role, "harness");
    }

    /// **A turn the harness began is not the box moving on** (SKEIN-2104): its own subagent
    /// finishing, or its conversation compacted, while it waits for the answer. The person's next
    /// words are, though they came in a turn the harness began.
    ///
    /// What would make it fail: `moved_on_since` taking any new `promptId`; only the last turn
    /// before the moment remembered, so the asking turn going on after a notice reads as another;
    /// or the person's words in a turn that a notice began not counted.
    #[test]
    fn a_turn_the_harness_began_is_not_the_box_moving_on() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let record = searchable_box(&home).join("session.jsonl");
        let line = |s: u32, prompt: &str, kind: Option<&str>, content: serde_json::Value| {
            let mut v = serde_json::json!({"type": "user", "promptId": prompt,
                "timestamp": format!("2026-10-02T09:00:{s:02}Z"), "message": {"content": content}});
            if let Some(kind) = kind {
                v["origin"] = serde_json::json!({ "kind": kind });
            }
            v.to_string()
        };
        let result = || serde_json::json!([{"type": "tool_result", "content": "ok"}]);
        let ask = chrono::DateTime::parse_from_rfc3339("2026-10-02T09:00:05Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let mut lines = vec![
            line(0, "p-ask", Some("human"), "tidy the widgets".into()),
            line(
                3,
                "p-notice",
                Some("task-notification"),
                "one finished".into(),
            ),
        ];
        let mut moved = |more: Vec<String>| {
            lines.extend(more);
            fs::write(&record, lines.join("\n") + "\n").unwrap();
            stamp(&record, 60);
            moved_on_since("web-main", ask)
        };
        assert_eq!(
            moved(vec![line(10, "p-ask", None, result())]),
            Some(false),
            "the asking turn going on"
        );
        assert_eq!(
            moved(vec![
                line(
                    20,
                    "p-done",
                    Some("task-notification"),
                    "another finished".into()
                ),
                line(21, "p-done", None, result()),
            ]),
            Some(false),
            "a subagent finished"
        );
        assert_eq!(
            moved(vec![line(
                30,
                "p-done",
                Some("human"),
                "do this instead".into()
            )]),
            Some(true),
            "the person's words"
        );
    }

    /// **A box's transcript is its own conversation, however recently a subagent wrote**
    /// (SKEIN-1699): the session record `<slug>/<session>.jsonl` beside a newer subagent record
    /// at `<slug>/<session>/subagents/agent-*.jsonl`, the layout Claude Code writes.
    ///
    /// Fails if any of the three readers takes a record from below the slug: the Transcript tab
    /// opens the subagent's file (its path, its session `agent-a1`, its words), "what led up to
    /// this" reads the subagent's steps, and search's newest session is the subagent's and `all`
    /// counts two sessions, finding the subagent's `widget`.
    #[test]
    fn a_newer_subagent_record_is_not_read_as_the_boxs_conversation() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let own = slug.join("s1.jsonl");
        fs::write(
            &own,
            [
                user("2026-10-02T09:00:00Z", "rename the widget"),
                claude("2026-10-02T09:00:05Z", "renaming it now"),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        stamp(&own, 60);
        let sub = slug.join("s1/subagents");
        fs::create_dir_all(&sub).unwrap();
        let sidechain = |role: &str, ts: &str, text: &str| {
            serde_json::json!({"type": role, "timestamp": ts, "isSidechain": true,
                "message": {"role": role, "content": [{"type": "text", "text": text}]}})
            .to_string()
        };
        fs::write(
            sub.join("agent-a1.jsonl"),
            [
                sidechain("user", "2026-10-02T09:00:06Z", "find every widget"),
                sidechain("assistant", "2026-10-02T09:00:07Z", "the subagent's turn"),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        let texts = |view: &TranscriptView| -> Vec<String> {
            view.messages.iter().map(|m| m.text.clone()).collect()
        };
        let mut wrong: Vec<String> = Vec::new();

        let view = read_transcript("web-main", TRANSCRIPT_MIN_BYTES).unwrap();
        if (view.path.as_str(), view.session.as_str(), texts(&view))
            != (
                own.to_str().unwrap(),
                "s1",
                vec![
                    "rename the widget".to_string(),
                    "renaming it now".to_string(),
                ],
            )
        {
            wrong.push(format!(
                "the Transcript tab opened {} ({}): {:?}",
                view.path,
                view.session,
                texts(&view)
            ));
        }

        let later = chrono::DateTime::parse_from_rfc3339("2026-10-02T09:10:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let before =
            read_transcript_before(&crate::util::Name::new("web-main").unwrap(), later, 10)
                .unwrap();
        if texts(&before) != ["rename the widget", "renaming it now"] {
            wrong.push(format!(
                "what led up to this was read from {}: {:?}",
                before.path,
                texts(&before)
            ));
        }

        let newest = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "widget",
            Who::Both,
            false,
        )
        .unwrap();
        if newest.current != "s1" || said(&newest).iter().any(|(s, _, _)| s != "s1") {
            wrong.push(format!(
                "search's newest session was {}: {:?}",
                newest.current,
                said(&newest)
            ));
        }
        let every = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "widget",
            Who::Both,
            true,
        )
        .unwrap();
        if every.sessions != 1 || said(&every).iter().any(|(s, _, _)| s != "s1") {
            wrong.push(format!(
                "search across every session read {} of them: {:?}",
                every.sessions,
                said(&every)
            ));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    // Opening a result in another session: fails if `session` is ignored (the newest record is
    // read and the older message is not in it), and a session named with a path is refused.
    #[test]
    fn a_result_in_another_session_opens_that_session() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        two_sessions(&slug);
        let every = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "done",
            Who::User,
            true,
        )
        .unwrap();
        let hit = &every.hits[0];
        assert_eq!(hit.session, "older");
        let opened = read_transcript_at(
            &crate::util::Name::new("web-main").unwrap(),
            TRANSCRIPT_MIN_BYTES,
            Some("older"),
            Some(hit.at),
        )
        .unwrap();
        assert!(!opened.current);
        assert!(opened.path.ends_with("older.jsonl"));
        assert!(opened
            .messages
            .iter()
            .any(|m| m.at == hit.at && m.text == "is the parser done?"));
        assert!(read_transcript_at(
            &crate::util::Name::new("web-main").unwrap(),
            TRANSCRIPT_MIN_BYTES,
            Some("../older"),
            Some(0)
        )
        .is_err());
    }

    // Planted where the box can: a slug linked to a directory outside holding a matching record,
    // a record-named link to it, and a FIFO named like a record. Fails if the walk follows a link
    // (the outside line comes back). The FIFO is refused twice — the walk keeps regular files only,
    // and the open is `boxfile`'s — so it takes both undone to fail: then the open waits for a
    // writer and `within` fails.
    #[test]
    fn search_follows_no_link_and_waits_on_no_fifo_in_a_boxs_record() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        two_sessions(&slug);
        let outside = home.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("x.jsonl"),
            user("2026-10-03T00:00:00Z", "the parser, from outside") + "\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, slug.join("linked")).unwrap();
        std::os::unix::fs::symlink(outside.join("x.jsonl"), slug.join("link.jsonl")).unwrap();
        let fifo = slug.join("zz.jsonl");
        crate::boxfile::plant_fifo(&fifo);
        let found = crate::boxfile::within(&fifo, "the transcript search", || {
            search_transcript(
                &crate::util::Name::new("web-main").unwrap(),
                "parser",
                Who::Both,
                true,
            )
        })
        .unwrap();
        assert!(
            !found.hits.iter().any(|h| h.after.contains("outside")),
            "a record outside the box was searched: {:?}",
            said(&found)
        );
        assert_eq!(found.hits.len(), 3);
    }

    // Fails if the cap is not applied (250 come back), if `capped` is not said, or if the ones kept
    // are not the newest (the first hit would be message 0, not message 249).
    #[test]
    fn results_stop_at_the_cap_keep_the_newest_and_say_so() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let lines: Vec<String> = (0..250)
            .map(|i| user("2026-10-02T09:00:00Z", &format!("deploy number {i}")))
            .collect();
        fs::write(slug.join("many.jsonl"), lines.join("\n") + "\n").unwrap();
        let found = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "deploy",
            Who::Both,
            false,
        )
        .unwrap();
        assert_eq!(found.hits.len(), SEARCH_MAX_HITS);
        assert!(found.capped);
        assert_eq!(found.hits[0].after, " number 249");
        let few = search_transcript(
            &crate::util::Name::new("web-main").unwrap(),
            "number 7",
            Who::Both,
            false,
        )
        .unwrap();
        assert!(!few.capped, "{} matches is not capped", few.hits.len());
    }

    // Fails if a full list is taken for one cut short (`capped` with nothing left out), or if the
    // older session is not read once the list is full (a match there is not said) (SKEIN-2147).
    #[test]
    fn a_list_that_is_just_full_is_cut_short_only_when_an_older_session_holds_more() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let slug = searchable_box(&home);
        let lines: Vec<String> = (0..SEARCH_MAX_HITS)
            .map(|i| user("2026-10-02T09:00:00Z", &format!("wombat number {i}")))
            .collect();
        fs::write(slug.join("many.jsonl"), lines.join("\n") + "\n").unwrap();
        let older = slug.join("older.jsonl");
        let search = |older_says: &str| {
            fs::write(&older, user("2026-10-01T09:00:00Z", older_says) + "\n").unwrap();
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 86400);
            fs::File::options()
                .append(true)
                .open(&older)
                .and_then(|f| f.set_modified(then))
                .unwrap();
            let name = crate::util::Name::new("web-main").unwrap();
            let found = search_transcript(&name, "wombat", Who::Both, true).unwrap();
            assert_eq!(found.hits.len(), SEARCH_MAX_HITS);
            assert!(found.hits.iter().all(|h| h.session == "many"));
            found.capped
        };
        assert!(!search("nothing of the kind"), "there are no more");
        assert!(search("one wombat more"), "there is one more");
    }

    // The byte prefilter is for an ASCII query only. Fails if a non-ASCII query goes through it, or
    // the match is not case-folded by character: `CAFÉ` is not `café` in bytes.
    #[test]
    fn a_query_outside_ascii_is_matched_by_character_case() {
        let n = Needle::new("café");
        assert!(n.raw.is_none());
        assert_eq!(n.find("au CAFÉ ce soir"), Some((3, 8)));
        let a = Needle::new("Parser");
        assert!(a.may_be_in(br#"{"text":"the PARSER"}"#));
        assert!(!a.may_be_in(br#"{"text":"the lexer"}"#));
        assert_eq!(
            Needle::new("x\"y").raw,
            None,
            "a quote is escaped in the line"
        );
    }
}
