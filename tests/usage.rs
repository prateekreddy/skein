//! The spend reader, checked against a tally it did not produce.
//!
//! Everything in `src/usage.rs`'s own tests is a fixture written beside the parse, which proves the
//! parse does what its author thought and nothing about whether that is what the transcripts mean.
//! `tests/data/usage-corpus/` is two invented boxes, a dozen records written to carry each rule's
//! signature, and `tests/data/usage-corpus.json` is their tally worked out by hand.
//!
//! The rules themselves were found by comparing this reader with `ccusage`, an independent reader of
//! the same format, on a real fleet's transcripts in September 2026.
//!
//! The comparison calls only `usage::cells_for`, which reads, on a path it is handed.
//!
//! # The freshness rule has to be driven through the cache instead (SKEIN-847)
//!
//! The three tests at the end of this file call `usage::refresh` and `usage::report`, which write.
//! They pin `$SKEIN_HOME` at a scratch directory and build the entire fleet inside it — one box,
//! whose name they invent, holding transcripts they wrote. `$SKEIN_FLEET_ROOT` is pinned as well, at
//! an empty directory beside it. Nothing in `usage` reads it today — `box_roots` goes through `state::boxes::root`, which is derived from
//! `$SKEIN_HOME` — and that is precisely why it is pinned rather than left alone: an unpinned
//! coupled variable is invisible only until something inside the library moves one read onto it,
//! and this one defaults to `/boxes`, the live fleet.
//!
//! **They write the stored reading's clock rather than waiting on it.** The rule's interesting
//! cases are equalities against `SystemTime::now()`, and an equality you arrive at by waiting is a
//! test whose answer depends on whether the process happened to cross a second. So these move the
//! timestamp inside `usage.json` — both copies of it, together — and choose ages where one more
//! second cannot change the answer; `src/usage.rs`'s
//! `the_freshness_window_excludes_its_own_boundary` holds the equalities themselves, with no clock
//! in them at all.

mod common;

use common::{env_lock, env_pins, Scratch};
use skein::usage;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(serde::Deserialize)]
struct Tally {
    /// By box: the name of its directory in the corpus.
    boxes: BTreeMap<String, Vec<Cell>>,
}

#[derive(serde::Deserialize)]
struct Cell {
    month: String,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

/// Every box's `(month, model)` token cell must equal the hand tally of the same bytes, and the
/// reader must find no cell the tally does not have.
///
/// What would make it fail: keeping the first copy of a duplicated request instead of the largest,
/// which drops `alpha`'s August `output` from 57 to 12; slicing the day out of the timestamp, which
/// moves `msg_a2` into September; counting each file's requests apart, which counts `msg_a1` and
/// `msg_a3` twice; and a walk that does not recurse, which finds no records at all.
#[test]
fn the_reader_reproduces_a_hand_tally_of_the_same_transcripts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/usage-corpus");
    let tally: Tally = serde_json::from_str(include_str!("data/usage-corpus.json"))
        .expect("the corpus's tally must parse");
    assert!(!tally.boxes.is_empty(), "the tally names no box");
    for (name, cells) in &tally.boxes {
        let want: BTreeMap<_, _> = cells
            .iter()
            .map(|c| {
                (
                    (c.month.clone(), c.model.clone()),
                    (c.input, c.output, c.cache_read, c.cache_write),
                )
            })
            .collect();
        let (got, _notes) = usage::cells_for(&root.join(name).join("claude-projects"));
        let got: BTreeMap<_, _> = got
            .into_iter()
            .map(|(k, t)| (k, (t.input, t.output, t.cache_read, t.cache_write)))
            .collect();
        assert_eq!(
            got, want,
            "{name}: (input, output, cache-read, cache-write) by month and model"
        );
    }
}

// ─────────────────────────────── the freshness rule ───────────────────────────────

/// The box this fixture invents. **Not a real box name, and it must never become one** — a real
/// name in the tree is SKEIN-629 and `tools/residue-check.py` is what catches it.
const FIXTURE_BOX: &str = "spend-fixture-box";

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs()
}

/// A scratch `$SKEIN_HOME` with one box's empty project directory inside it.
///
/// Returns the scratch and that directory. The scratch is returned rather than dropped here because
/// it has to outlive the `EnvPins` that names it — every call site binds it first for that reason,
/// so `$SKEIN_HOME` stops pointing at the directory before the directory goes.
fn fixture_home(prefix: &str) -> (Scratch, PathBuf) {
    let home = Scratch::temp(prefix);
    let projects = home
        .path()
        .join("boxes")
        .join(FIXTURE_BOX)
        .join("claude-projects")
        .join("a-project");
    std::fs::create_dir_all(&projects).expect("a fixture project directory");
    (home, projects)
}

/// One assistant record, which is one billable turn. The body is deliberately distinctive: if it
/// ever appears in a report, `only_counts_leave_the_transcript` is what should have caught it.
fn write_transcript(projects: &Path, session: &str, output: u64) {
    let line = serde_json::json!({
        "type": "assistant",
        "timestamp": "2026-09-01T12:00:00.000Z",
        "requestId": format!("req-{session}"),
        "isSidechain": false,
        "message": {
            "id": format!("msg-{session}"),
            "model": "claude-opus-5",
            "content": [{"type": "text", "text": "BODY-SHOULD-NEVER-LEAVE"}],
            "usage": {
                "input_tokens": 10,
                "output_tokens": output,
                "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0
            }
        }
    })
    .to_string();
    std::fs::write(projects.join(format!("{session}.jsonl")), line + "\n")
        .expect("a fixture transcript");
}

/// Move the stored reading's clock, **both copies of it together**.
///
/// `usage.json` carries the read time twice: `read_at_unix`, which `usage::cached` ages against, and
/// `report.read_at`, the RFC3339 string a page renders in its freshness sentence. Writing one and
/// leaving the other is a file no refresh could have produced, and it would leave these tests
/// asserting against the exact defect this repository keeps buying — a status display reporting on
/// something other than what it names.
fn backdate_stored_reading(home: &Path, unix: u64) {
    let path = home.join("usage.json");
    let raw = std::fs::read_to_string(&path).expect("a refresh must have written usage.json");
    let mut stored: serde_json::Value = serde_json::from_str(&raw).expect("usage.json must parse");
    stored["read_at_unix"] = serde_json::json!(unix);
    stored["report"]["read_at"] =
        serde_json::json!(chrono::DateTime::from_timestamp(unix as i64, 0)
            .expect("a representable instant")
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string());
    std::fs::write(&path, stored.to_string()).expect("the stored reading must be writable");
    let back = usage::cached().expect("the stored reading must still load after being backdated");
    assert!(
        back.read_at.starts_with("20"),
        "the backdated file no longer carries a renderable read_at: {}",
        back.read_at
    );
}

/// A reading inside the window is served, and serving it opens no transcript.
///
/// **What makes this able to fail:** a `report` that dropped its cache branch, or a rule inverted
/// so that youth means stale. Either shows up as a second transcript that was written *after* the
/// only reading and is nonetheless counted. That direction matters as much as the SKEIN-847 one:
/// the cost table in `src/usage.rs` says an unnecessary rescan is 5.2 s on a path that exists to
/// cost under a millisecond, so a fix for the boundary that rescans everything would look correct
/// from the cockpit and be the worse bug.
#[test]
fn a_reading_inside_the_window_is_served_from_the_cache() {
    let _env = env_lock();
    let (home, projects) = fixture_home("skein-usage-window-it");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));

    write_transcript(&projects, "one", 100);
    let first = usage::refresh().expect("the first count");
    assert_eq!(first.transcripts_read, 1, "one transcript, counted once");

    write_transcript(&projects, "two", 200);
    backdate_stored_reading(home.path(), now_unix() - 1800);
    let served = usage::report(Duration::from_secs(3600)).expect("a report");

    assert_eq!(
        served.transcripts_read, 1,
        "a reading half an hour old was re-read under an hour-long window, so the second \
         transcript was counted when nothing should have been opened at all"
    );
    assert!(
        served.fresh,
        "a reading inside the window is reported fresh"
    );
    assert_eq!(
        served.totals.tokens, 110,
        "the served tally is the stored one, unchanged"
    );
}

/// A reading past the window is re-read, and the new transcript appears.
///
/// **What makes this able to fail:** a rule that serves whatever is stored — the shape a
/// `young_enough` stuck at `true` produces, and the one that would make the hourly ceiling
/// permanent. It is also the test that proves the two above are not both passing because nothing
/// ever rescans.
#[test]
fn a_reading_past_the_window_is_re_read() {
    let _env = env_lock();
    let (home, projects) = fixture_home("skein-usage-stale-it");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));

    write_transcript(&projects, "one", 100);
    usage::refresh().expect("the first count");
    write_transcript(&projects, "two", 200);
    let stale_at = now_unix() - 7200;
    backdate_stored_reading(home.path(), stale_at);

    let re_read = usage::report(Duration::from_secs(3600)).expect("a report");
    assert_eq!(
        re_read.transcripts_read, 2,
        "a reading two hours old was served under an hour-long window"
    );
    assert_eq!(
        re_read.totals.tokens, 320,
        "the re-read tally includes the transcript that arrived after the first count"
    );
    assert!(
        re_read.age_secs < 3600,
        "the re-read reading still reports the age of the reading it replaced ({}s), which is \
         the freshness sentence lying about which reading it is showing",
        re_read.age_secs
    );
}

/// No window admits a reading as old as itself — which is SKEIN-847, since a window of nothing
/// therefore admits nothing at all.
///
/// **What makes this able to fail:** restoring `<=` in `usage::report`. That is the defect: a
/// person presses Refresh, presses it again because they did not believe the first, and the second
/// press lands inside the same whole second, where `age_secs == 0` and `0 <= 0` served the reading
/// they were trying to replace.
///
/// **Why a loop over three ages rather than one call with `Duration::ZERO`.** The case is an
/// equality against a clock nobody controls: backdate to exactly `age`, and if the process crosses
/// a second before `report` reads it the age is `age + 1`, which is stale under *either* rule — so
/// a single call would pass on the broken code whenever it was unlucky, and there would be no sign.
/// Three ages make that three independent sub-millisecond escapes, and `at_the_boundary` makes even
/// that loud: a run in which the clock moved under every iteration fails saying it asserted
/// nothing, in the idiom of `compared > 0` above. The equalities themselves are held without any
/// clock at all by `the_freshness_window_excludes_its_own_boundary` in `src/usage.rs`.
#[test]
fn no_window_admits_a_reading_as_old_as_itself() {
    let _env = env_lock();
    let (home, projects) = fixture_home("skein-usage-zero-it");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));
    let second = projects.join("two.jsonl");
    let mut at_the_boundary = 0usize;

    for age in [0u64, 1, 2] {
        // Back to one transcript and one reading of it, whatever the previous pass left.
        let _ = std::fs::remove_file(&second);
        write_transcript(&projects, "one", 100);
        let only = usage::refresh().expect("the count this pass starts from");
        assert_eq!(
            only.transcripts_read, 1,
            "the pass for a {age}s window did not start from a single-transcript reading"
        );

        write_transcript(&projects, "two", 200);
        backdate_stored_reading(home.path(), now_unix() - age);
        let observed = usage::cached().expect("the stored reading").age_secs;
        if observed == age {
            at_the_boundary += 1;
        }

        let got = usage::report(Duration::from_secs(age)).expect("a report");
        assert_eq!(
            got.transcripts_read, 2,
            "a window of {age}s served back a reading {observed}s old instead of re-reading: \
             the press a person makes because they did not believe the first one"
        );
        assert_eq!(
            got.totals.tokens, 320,
            "the re-read tally must include the transcript written after the stored reading"
        );
    }

    assert!(
        at_the_boundary > 0,
        "the stored reading aged past the window under all three passes, so none of them put \
         report at the boundary and this test asserted nothing about it"
    );
}

// ─────────────────────────────── the session distribution ───────────────────────────────

/// One turn of `claude-opus-5` costing `dollars` exactly: output only, at $25 a million, so 40,000
/// tokens are one dollar and every sum below is a sum of small whole numbers.
fn spend_line(id: &str, day: &str, dollars: u64) -> String {
    serde_json::json!({
        "type": "assistant",
        "timestamp": format!("{day}T12:00:00.000Z"),
        "requestId": format!("req-{id}"),
        "message": {
            "id": format!("msg-{id}"),
            "model": "claude-opus-5",
            "usage": {"input_tokens": 0, "output_tokens": dollars * 40_000,
                      "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
        }
    })
    .to_string()
        + "\n"
}

fn write_lines(path: &Path, lines: &[String]) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a fixture directory");
    std::fs::write(path, lines.concat()).expect("a fixture transcript");
}

fn close(got: Option<f64>, want: f64, what: &str) {
    let got = got.unwrap_or_else(|| panic!("{what} is absent, and it should be {want}"));
    assert!(
        (got - want).abs() < 1e-9,
        "{what} is {got}, and it should be {want}"
    );
}

/// **The session distribution is the sessions' own costs, per box and fleet-wide, inside the
/// period, with a session's subagents counted as the session** (SKEIN-838).
///
/// Two boxes. The first has five sessions costing $1, $2, $3, $4 and $10: the $4 one is $1 on the
/// first day and $3 on the second, and the $10 one is $5 of its own conversation and $5 in a
/// subagent's transcript under it. The second box has two, $1 and $3. So, sorted:
///
/// * the first box, [1, 2, 3, 4, 10]: median 3, mean 4, p90 the 5th (⌈4.5⌉), 10; top share 10/20;
/// * the second, [1, 3]: median 2, mean 2, p90 the 2nd (⌈1.8⌉), 3; top share 3/4;
/// * the fleet, [1, 1, 2, 3, 3, 4, 10]: median 3, mean 24/7, p90 the 7th (⌈6.3⌉), 10; top 10/24;
/// * the second day alone: one session, $3, the whole of it.
///
/// What would make it fail: the subagent counted as a session of its own (six sessions, and a $5
/// top on the first box); sessions keyed by file rather than by conversation; the median of an
/// even count taken as either middle value rather than their mean; p90 by another rank; the
/// distribution not restricted to the period, which leaves the second-day reading at five.
#[test]
fn the_session_distribution_is_each_sessions_own_cost() {
    let _env = env_lock();
    let (home, projects) = fixture_home("skein-usage-sessions-it");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));
    let (d1, d2) = ("2026-09-01", "2026-09-02");
    for (session, dollars) in [("s1", 1), ("s2", 2), ("s3", 3)] {
        write_lines(
            &projects.join(format!("{session}.jsonl")),
            &[spend_line(session, d1, dollars)],
        );
    }
    write_lines(
        &projects.join("s4.jsonl"),
        &[spend_line("s4a", d1, 1), spend_line("s4b", d2, 3)],
    );
    write_lines(&projects.join("s5.jsonl"), &[spend_line("s5", d1, 5)]);
    write_lines(
        &projects.join("s5").join("subagents").join("agent-x.jsonl"),
        &[spend_line("s5-sub", d1, 5)],
    );
    let other = home
        .path()
        .join("boxes")
        .join("spend-fixture-other")
        .join("claude-projects")
        .join("a-project");
    write_lines(&other.join("t1.jsonl"), &[spend_line("t1", d1, 1)]);
    write_lines(&other.join("t2.jsonl"), &[spend_line("t2", d1, 3)]);

    let all = usage::refresh().expect("the fixture fleet reads");
    close(Some(all.totals.cost), 24.0, "the fleet's total");
    let box_of = |r: &usage::UsageReport, name: &str| {
        r.boxes
            .iter()
            .find(|b| b.name == name)
            .unwrap_or_else(|| panic!("{name} is not in the report"))
            .sessions
            .clone()
    };

    let first = box_of(&all, FIXTURE_BOX);
    assert_eq!(first.count, 5, "the first box's sessions: {first:?}");
    close(first.median, 3.0, "the first box's median");
    close(first.mean, 4.0, "the first box's mean");
    close(first.p90, 10.0, "the first box's p90");
    close(first.top_share, 0.5, "the first box's top share");

    let second = box_of(&all, "spend-fixture-other");
    assert_eq!(second.count, 2, "the second box's sessions: {second:?}");
    close(
        second.median,
        2.0,
        "the second box's median, of an even count",
    );
    close(second.mean, 2.0, "the second box's mean");
    close(second.p90, 3.0, "the second box's p90");
    close(second.top_share, 0.75, "the second box's top share");

    let fleet = &all.sessions;
    assert_eq!(fleet.count, 7, "the fleet's sessions: {fleet:?}");
    close(fleet.median, 3.0, "the fleet's median");
    close(fleet.mean, 24.0 / 7.0, "the fleet's mean");
    close(fleet.p90, 10.0, "the fleet's p90");
    close(fleet.top_share, 10.0 / 24.0, "the fleet's top share");

    let later = all.within(&usage::Period::parse(Some(d2), Some(d2)).expect("a period"));
    assert_eq!(
        later.sessions.count, 1,
        "the second day: {:?}",
        later.sessions
    );
    close(later.sessions.median, 3.0, "the second day's median");
    close(later.sessions.top_share, 1.0, "the second day's top share");

    let none = all.within(&usage::Period::parse(Some("2026-10-01"), None).expect("a period"));
    assert_eq!(
        none.sessions,
        usage::SessionStats::default(),
        "a period with no spend has no session to describe, and says so with a count of 0 and \
         no figures rather than with zeros"
    );
}

// ─────────────────────────────── the digests ───────────────────────────────

/// Rewrite a transcript so that its output count changes and its length and mtime do not, which is
/// what [`usage::refresh`] cannot see: a count that stays put afterwards came from the digest.
fn change_unseen(path: &Path) {
    let mtime = std::fs::metadata(path).unwrap().modified().unwrap();
    let body = std::fs::read_to_string(path).unwrap();
    let changed = body.replace(r#""output_tokens":1"#, r#""output_tokens":9"#);
    assert_ne!(body, changed, "nothing was changed in {}", path.display());
    std::fs::write(path, changed).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(mtime).unwrap();
}

/// **An unchanged transcript is answered from its digest, whatever came or went around it**
/// (SKEIN-2179). The store is read in step with the walk, so a transcript added, removed or changed
/// before another must not cost the later one its digest, nor give it another's.
///
/// Fails if the store and the walk are in different orders or fall out of step (the unseen change
/// is counted), or if a changed transcript keeps its old digest.
#[test]
fn an_unchanged_transcript_is_answered_from_its_digest() {
    let _env = env_lock();
    let (home, projects) = fixture_home("skein-usage-digests-it");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));
    let other = home
        .path()
        .join("boxes/spend-fixture-last/claude-projects/a-project");
    std::fs::create_dir_all(&other).unwrap();
    for session in ["b", "d", "f", "h"] {
        write_transcript(&projects, session, 100);
    }
    write_transcript(&other, "z", 100);
    let output = || usage::refresh().unwrap().totals.output;
    assert_eq!(output(), 500);

    for kept in ["b", "f"] {
        change_unseen(&projects.join(format!("{kept}.jsonl")));
    }
    change_unseen(&other.join("z.jsonl"));
    write_transcript(&projects, "a", 1000);
    write_transcript(&projects, "e", 1000);
    std::fs::remove_file(projects.join("d.jsonl")).unwrap();
    write_transcript(&projects, "h", 20_000);
    // `a` and `e` new, `b`, `f` and `z` as they were, `d` gone and `h` read again.
    assert_eq!(output(), 2000 + 300 + 20_000);
    assert_eq!(output(), 2000 + 300 + 20_000, "the store kept as it was");
}

/// A store this version did not write, or one cut short, costs a reading of the transcripts it
/// does not hold and nothing else. The first is version 3's shape: one line, everything in it.
///
/// Fails if a refresh errors or panics on either, or trusts a digest from the old version.
#[test]
fn a_store_that_cannot_be_read_is_read_from_the_transcripts_again() {
    let _env = env_lock();
    let (home, projects) = fixture_home("skein-usage-oldstore-it");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));
    write_transcript(&projects, "one", 100);
    write_transcript(&projects, "two", 100);
    let store = home.path().join("usage-digests.json");
    let old = serde_json::json!({"version": 3, "read_at_unix": 1, "models": ["m"], "days": ["2026-09-01"],
        "files": {FIXTURE_BOX: {projects.join("one.jsonl").to_str().unwrap(): {"len": 1, "mtime_ns": 1,
            "rows": [[1, 0, 0, 7, 7, 7, 7, 7, 7]], "notes": {}}}}});
    std::fs::write(&store, old.to_string()).unwrap();
    let output = || usage::refresh().unwrap().totals.output;
    assert_eq!(output(), 200);

    let whole = std::fs::read(&store).unwrap();
    change_unseen(&projects.join("one.jsonl"));
    change_unseen(&projects.join("two.jsonl"));
    std::fs::write(&store, &whole[..whole.len() - 20]).unwrap();
    assert_eq!(
        output(),
        100 + 900,
        "the first digest is whole, the second is cut"
    );
    assert_eq!(
        std::fs::read(&store).unwrap().len(),
        whole.len(),
        "and is stored again"
    );
}
