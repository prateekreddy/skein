//! **The board believes what skein's plugin wrote about a box, and never the box's screen**
//! (SKEIN-1360, SKEIN-1523).
//!
//! skein's mod writes the box's `mod.json` report (`skein::reports`) from inside the agent's Claude Code session
//! (`src/plugin/hooks/attention.ts`): the state the engine is in, entered on the event itself, and
//! a `seen` heartbeat. `signals::turn_state` believes it while `seen` is fresh, reads its silence as
//! `not-reporting` (or `ended`, when that was its last word) once it is not, and falls back to the
//! plugin's command-hook edge, as written, only with no signal at all, which is everything an old
//! CLI or an account with mods off still has.
//!
//! **Every board below has a screen observation beside it that contradicts the answer**: the file
//! the screen observer wrote until SKEIN-1523, fresh, naming the box, and showing a box at work or
//! a dialog no plugin signal says is open. Nothing reads it now, and each test fails if anything
//! does: a row whose answer moved with the screen is the screen being read.

mod common;

use common::{env_pins, Scratch};
use std::fs;
use std::path::Path;

const FLEET: &str = "engine-fleet";
const NAME: &str = "thing-engine";

/// The bottom of a Claude Code screen mid-turn: a status line with its spinner and elapsed time
/// directly above the composer, which the grammar removed in SKEIN-1523 read as `working`.
const BUSY: &str = "● Bash(cargo test)\n  ⎿  Running…\n\n✻ Cogitating… (2m 3s · ↓ 1.2k tokens · esc to interrupt)\n\n────────────────\n❯ \n────────────────\n  ⏵⏵ accept edits on (shift+tab to cycle)";

/// One of `name`'s own reports (SKEIN-1896), its directory made as the launcher makes it.
fn own_report(name: &str, file: &str) -> std::path::PathBuf {
    let path = skein::reports::report(name, file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

fn write_mod(signal: serde_json::Value) {
    fs::write(own_report(NAME, skein::reports::ENGINE), signal.to_string()).unwrap();
}

/// What the mod writes, as `write` in attention.ts lays it out, `seen` that many seconds ago.
fn signal(state: &str, seen_ago: i64) -> serde_json::Value {
    let now = chrono::Utc::now();
    serde_json::json!({
        "box": NAME,
        "from": "mod",
        "shape": "attention-1",
        "version": "0.1.0",
        "session": "session-1",
        "state": state,
        "at": (now - chrono::Duration::seconds(seen_ago)).to_rfc3339(),
        "seen": (now - chrono::Duration::seconds(seen_ago)).to_rfc3339(),
        "detail": "Bash",
        "stop": "",
        "agent": "",
        "limit": null,
        // Which heartbeat the file beats on (SKEIN-1677), which nothing here reads.
        "heart": { "since": now.to_rfc3339(), "by": "session.start", "why": "", "arms": 1 },
    })
}

/// A fleet in `root` with [`NAME`] placed in it, and the store directory the screen observer's
/// files were in.
/// The caller holds the environment lock, and `pins` for as long as it reads the board.
fn fleet_with_the_box(root: &Scratch, pins: &mut common::EnvPins) -> std::path::PathBuf {
    let status = root.join("status");
    fs::create_dir_all(&status).unwrap();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"));
    // The box's repo, whose store is `root`: where its registry row and `status/` are read from.
    // What the box reports is in its own reports under the fleet root (SKEIN-1896).
    common::register_store(root, &["thing"]);
    let reg = root.join("sandboxes.json");
    fs::write(
        &reg,
        format!(r#"{{"{NAME}":{{"branch":"main","lastSeen":"1","status":""}}}}"#),
    )
    .unwrap();

    let mut config = skein::config::load_config();
    config.fleet_sandbox = FLEET.into();
    skein::config::save_config(&config).expect("turn the fleet on");
    skein::place::record_place(
        NAME,
        &skein::place::PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: 1,
            home: format!("/boxes/{NAME}/home"),
            tree: format!("/boxes/{NAME}/tree"),
            sock: format!("/boxes/{NAME}/session.sock"),
            ..Default::default()
        },
    )
    .expect("place a box");
    status
}

/// A box placed at this very process, which is therefore running, as far as the board can tell.
fn place_a_running_box(name: &str) {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let stat = fs::read_to_string("/proc/self/stat").unwrap();
    // Field 22, counted after the command name's closing parenthesis, which may hold spaces.
    let start: u64 = stat[stat.rfind(')').unwrap() + 2..]
        .split(' ')
        .nth(19)
        .unwrap()
        .parse()
        .unwrap();
    skein::place::record_place(
        name,
        &skein::place::PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: std::process::id(),
            generation: boot.trim().into(),
            ns_start: start,
            home: format!("/boxes/{name}/home"),
            tree: format!("/boxes/{name}/tree"),
            sock: format!("/boxes/{name}/session.sock"),
            ..Default::default()
        },
    )
    .expect("place a running box");
}

fn busy_tail() -> Vec<String> {
    BUSY.lines().map(|l| l.replace('\t', " ")).collect()
}

/// An observation as `box-pane.sh` wrote one for `name` until SKEIN-1523, taken `ago` seconds ago:
/// the screen, planted beside every signal below to contradict it.
fn write_pane(status: &Path, name: &str, ago: i64, title: &str, title_age: i64, tail: &[String]) {
    let secs = chrono::Utc::now().timestamp() - ago;
    fs::write(
        status.join(format!("{name}.pane.json")),
        serde_json::json!({
            "contract": 1,
            "ts": secs,
            "activity": secs,
            "age": 1,
            "moving": 1,
            "dead": 0,
            "session": "skein-agent",
            "box": name,
            "title": title,
            "title_age": title_age,
            "cmd": "node",
            "tail": tail,
        })
        .to_string(),
    )
    .unwrap();
}

fn row_of(name: &str) -> skein::board::BoxView {
    skein::board::load_views()
        .into_iter()
        .find(|v| v.name == name)
        .unwrap_or_else(|| panic!("{name} is not on the board"))
}

fn row() -> skein::board::BoxView {
    row_of(NAME)
}

#[test]
fn a_fresh_mod_signal_decides_the_board_a_stale_one_is_not_reporting_and_an_absent_one_falls_back()
{
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-engine");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);

    let now = chrono::Utc::now();
    // The hook edge: `waiting`, from the Stop that ended the last turn a minute ago.
    fs::write(
        own_report(NAME, skein::reports::TURN),
        serde_json::json!({
            "status": "waiting",
            "ts": (now - chrono::Duration::minutes(1)).to_rfc3339(),
            "box": NAME,
        })
        .to_string(),
    )
    .unwrap();
    // The screen, sampled now, showing a box at work: newer than the edge, and contradicting it.
    write_pane(&status, NAME, 0, &format!("_ {NAME}"), 46923, &busy_tail());

    // With no mod signal, the board is on the plugin's hook edge as written: `waiting`. Fails if
    // the screen is read for a box with no engine signal, which made this the screen's `working`
    // (the fusion's rule 2, a fresh sample over an older edge) until SKEIN-1523.
    let absent = row();
    assert_eq!(
        (absent.state.as_str(), absent.status_from.as_str()),
        ("waiting", "edge"),
        "with no mod signal the row must be the hook edge's `waiting`, whatever the screen shows"
    );

    // The engine asked the person about a tool call. The screen still says working, and the board
    // flips on the first read after the write.
    write_mod(signal("permission", 0));
    let asked = row();
    assert_eq!(
        (
            asked.state.as_str(),
            asked.blocked_kind.as_str(),
            asked.status_from.as_str()
        ),
        ("needs-input", "permission", "engine"),
        "a fresh mod signal of a permission wait must put the box on the needs-you tier at once"
    );
    assert_eq!(asked.tier, 0, "needs-you is tier 0");
    assert_eq!(
        asked.engine_health, "",
        "a beating mod is not reported as missing"
    );

    write_mod(signal("question", 5));
    assert_eq!(row().blocked_kind, "question");

    // The turn ended with the answer: waiting on the person, where the screen still says working.
    write_mod(signal("waiting", 30));
    let waiting = row();
    assert_eq!(
        (waiting.state.as_str(), waiting.status_from.as_str()),
        ("waiting", "engine")
    );

    // The model refused the turn: the person's move, and the row says why.
    let mut refused = signal("refused", 10);
    refused["stop"] = "refusal".into();
    write_mod(refused);
    let row_refused = row();
    assert_eq!(
        (row_refused.state.as_str(), row_refused.status_from.as_str()),
        ("waiting", "engine")
    );
    assert_eq!(
        row_refused.headline.as_deref(),
        Some("The model refused the last turn. Reword it and try again."),
        "a refused turn must say so, or it reads like any answered one"
    );

    // Compacting: busy, in its own word, where the screen also says working.
    write_mod(signal("compacting", 0));
    let compacting = row();
    assert_eq!(
        (
            compacting.state.as_str(),
            compacting.tier,
            compacting.status_from.as_str()
        ),
        ("compacting", 3, "engine")
    );

    // The heartbeat stopped two minutes ago without the session saying it ended: the session may
    // be killed or hung, so the row says the engine is not reporting, and since when, rather than
    // falling back to the hooks' last word or the registry's `idle` (SKEIN-1580).
    let quiet = signal("permission", 120);
    write_mod(quiet.clone());
    let stale = row();
    assert_eq!(
        (stale.state.as_str(), stale.status_from.as_str()),
        ("not-reporting", "engine"),
        "a mod signal past its heartbeat window must read as the engine not reporting"
    );
    assert_eq!(
        stale.engine_seen,
        quiet["seen"].as_str().unwrap(),
        "the row must carry when the engine last beat"
    );
    assert_ne!(stale.tier, 3, "a quiet engine is not a box at work");

    // A session that ended stops its heartbeat on purpose: stale, and still ended.
    write_mod(signal("ended", 600));
    let ended = row();
    assert_eq!(
        (ended.state.as_str(), ended.status_from.as_str()),
        ("ended", "engine")
    );
    // And it says what to do (SKEIN-752). The hook edge above carries no detail, so this is the
    // step alone. Fails if `outcome_line` is not applied to an `ended` row: the headline is then
    // the hooks' narrative, or nothing.
    assert_eq!(
        ended.headline.as_deref(),
        Some("Its session has ended: open the box's terminal to start it again.")
    );

    // Fresh, but not this box's, or not a shape this build reads: no signal at all.
    let mut other = signal("permission", 0);
    other["box"] = "thing-other".into();
    write_mod(other);
    assert_eq!(
        row().status_from,
        "edge",
        "another box's signal was believed"
    );
    let mut newer = signal("permission", 0);
    newer["shape"] = "attention-2".into();
    write_mod(newer);
    assert_eq!(
        row().status_from,
        "edge",
        "a shape this build does not read was believed"
    );
    let mut unnamed = signal("permission", 0);
    unnamed["box"] = "".into();
    write_mod(unnamed);
    assert_eq!(
        row().status_from,
        "edge",
        "a signal naming no box was believed"
    );

    // An older mod's `loaded`: the session started and no turn has run, so the person is at the
    // prompt, whatever the screen beside it shows.
    write_mod(signal("loaded", 0));
    let loaded = row();
    assert_eq!(
        (loaded.state.as_str(), loaded.status_from.as_str()),
        ("waiting", "engine")
    );
    assert_eq!(loaded.engine_health, "");

    // A torn read of a file being rewritten is no signal for one tick, not an error.
    fs::write(
        own_report(NAME, skein::reports::ENGINE),
        r#"{"box":"thing-en"#,
    )
    .unwrap();
    assert_eq!(row().status_from, "edge");

    // **What an unattended restart reads is the engine and the process, never the row**
    // (`board::engine_state`, which the rollout's idle test asks). A box anchored to this very
    // process is running; the box above is not known to be.
    const RUNNING: &str = "thing-running";
    place_a_running_box(RUNNING);
    let write_running = |state: &str, seen_ago: i64| {
        let mut sig = signal(state, seen_ago);
        sig["box"] = RUNNING.into();
        fs::write(own_report(RUNNING, skein::reports::ENGINE), sig.to_string()).unwrap();
        skein::fleet::forget_fleet_liveness();
    };
    let running_row = || row_of(RUNNING);
    use skein::fleet::idle::{idle, Idle};

    write_running("waiting", 0);
    let at_prompt = running_row();
    assert_eq!(
        (at_prompt.state.as_str(), at_prompt.status_from.as_str()),
        ("waiting", "engine"),
        "a running Claude box with a beating mod is on the engine's word"
    );
    assert_eq!(skein::board::engine_state(RUNNING), "waiting");
    assert_eq!(idle(None, &skein::board::engine_state(RUNNING)), Idle::Idle);

    // **The engine's own turn facts, and what it holds in the background** (SKEIN-1654), from
    // the same file. A mod that writes none, as every mod did before, gives none, and an
    // unattended act then does not know: the state alone reads `waiting` under a background
    // subagent.
    use skein::fleet::idle::{unattended, ExactTurn};
    assert_eq!(skein::board::engine_exact(RUNNING), None);
    assert_eq!(
        unattended(None, &skein::board::engine_state(RUNNING)),
        Idle::Unknown
    );
    let write_facts = |turn: serde_json::Value, seen_ago: i64| {
        let mut sig = signal("waiting", seen_ago);
        sig["box"] = RUNNING.into();
        sig["turn"] = turn;
        sig["watchers"] = serde_json::json!([
            { "kind": "shell", "what": "npm run dev\n\u{1b}[31m  --port 4174" },
            { "kind": "", "what": "the log" },
            { "kind": "monitor", "what": "   " },
            { "kind": "shell", "what": "x".repeat(500) },
        ]);
        fs::write(own_report(RUNNING, skein::reports::ENGINE), sig.to_string()).unwrap();
        skein::fleet::forget_fleet_liveness();
    };
    write_facts(
        serde_json::json!({ "complete": true, "asks": 0, "subagents": 1 }),
        0,
    );
    let read = skein::board::engine_exact(RUNNING);
    assert_eq!(
        read,
        Some(ExactTurn {
            turn_complete: true,
            open_asks: 0,
            running_subagents: 1
        })
    );
    assert_eq!(
        unattended(read.as_ref(), &skein::board::engine_state(RUNNING)),
        Idle::Busy("subagents".into()),
        "a subagent running after the main loop's turn ended reads idle"
    );
    // Each watcher on one line with nothing a terminal acts on, cut to 200 characters, and one
    // that says nothing left out: these are a box's words, and they are told to its agent.
    assert_eq!(
        skein::signals::engine_watchers(RUNNING),
        [
            "shell: npm run dev [31m --port 4174".to_string(),
            "the log".to_string(),
            format!("shell: {}", "x".repeat(200)),
        ]
    );
    // An engine that could not count its agents has not said there are none.
    write_facts(
        serde_json::json!({ "complete": true, "asks": 0, "subagents": null }),
        0,
    );
    assert_eq!(skein::board::engine_exact(RUNNING), None);
    // Facts a mod stopped beating over are nobody's, and neither are its watchers.
    write_facts(
        serde_json::json!({ "complete": true, "asks": 0, "subagents": 0 }),
        300,
    );
    assert_eq!(skein::board::engine_exact(RUNNING), None);
    assert!(skein::signals::engine_watchers(RUNNING).is_empty());
    write_facts(
        serde_json::json!({ "complete": true, "asks": 0, "subagents": 0 }),
        0,
    );
    assert_eq!(
        unattended(
            skein::board::engine_exact(RUNNING).as_ref(),
            &skein::board::engine_state(RUNNING)
        ),
        Idle::Idle
    );

    write_running("working", 0);
    assert_eq!(
        idle(None, &skein::board::engine_state(RUNNING)),
        Idle::Busy("working".into())
    );

    // Its engine went quiet mid-turn: running, and not known to be idle.
    write_running("working", 300);
    assert_eq!(running_row().state, "not-reporting");
    assert_eq!(skein::board::engine_state(RUNNING), "not-reporting");
    assert_eq!(
        idle(None, &skein::board::engine_state(RUNNING)),
        Idle::Unknown
    );

    // No engine signal at all: whatever the edges say, an unattended act does not
    // know, and neither does it for the box whose process nobody can vouch for.
    fs::remove_file(own_report(RUNNING, skein::reports::ENGINE)).unwrap();
    skein::fleet::forget_fleet_liveness();
    assert_eq!(skein::board::engine_state(RUNNING), "unknown");
    write_mod(signal("waiting", 0));
    assert_eq!(skein::board::engine_state(NAME), "stale");
    assert_eq!(idle(None, &skein::board::engine_state(NAME)), Idle::Unknown);
}

/// Claude Code's folder-trust dialog, which the screen grammar read as `needs-input` / `trust`
/// until SKEIN-1523: a state the engine never writes, so no engine state can be mistaken for the
/// screen's verdict here.
fn trust_dialog() -> Vec<String> {
    [
        " Do you trust the files in this folder?",
        "",
        " /boxes/thing-engine/tree",
        "",
        " ❯ 1. Yes, proceed",
        "   2. No, exit",
    ]
    .map(String::from)
    .to_vec()
}

/// **One state at a time: what the engine wrote is what the row says, with a fresh, readable
/// screen beside it saying something no engine state is.** The first assertion is the same screen
/// with no engine signal: the trust dialog comes before the mod loads, so no plugin signal says it,
/// and the row does not either. It is a failed health check instead (SKEIN-1628, the test
/// `the_trust_and_login_prompts_are_failed_checks_without_a_screen` below).
///
/// What would make it fail: `turn_state` reading the screen for any box. The first assertion then
/// reads `needs-input` / `trust`, and with the screen read before the engine every state below
/// does, and the failure lists each of them.
#[test]
fn each_state_the_engine_writes_is_the_rows_whatever_the_screen_says() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-engine-states");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);
    write_pane(
        &status,
        NAME,
        0,
        &format!("_ {NAME}"),
        46923,
        &trust_dialog(),
    );

    let said = |v: &skein::board::BoxView| {
        (
            v.state.clone(),
            v.blocked_kind.clone(),
            v.status_from.clone(),
        )
    };
    let want = |state: &str, kind: &str, from: &str| {
        (state.to_string(), kind.to_string(), from.to_string())
    };
    let unsaid = said(&row());
    assert!(
        unsaid.0 != "needs-input" && unsaid.1.is_empty() && unsaid.2 == "edge",
        "with no engine signal and no hook edge, a trust dialog on the screen must not be the \
         row's state: {unsaid:?}"
    );

    // (what the mod wrote, seconds since its last beat, the row's state, its blocking kind)
    let states: [(&str, i64, &str, &str); 12] = [
        ("working", 0, "working", ""),
        ("compacting", 0, "compacting", ""),
        ("permission", 0, "needs-input", "permission"),
        ("question", 0, "needs-input", "question"),
        ("waiting", 0, "waiting", ""),
        ("interrupted", 0, "waiting", ""),
        ("refused", 0, "waiting", ""),
        ("loaded", 0, "waiting", ""),
        ("error", 0, "error", ""),
        ("ended", 0, "ended", ""),
        // The engine's silence is its word too: the session over, or not reporting.
        ("ended", 600, "ended", ""),
        ("working", 300, "not-reporting", ""),
    ];
    let mut wrong = Vec::new();
    for (wrote, seen_ago, state, kind) in states {
        write_mod(signal(wrote, seen_ago));
        // The screen is sampled again for each, so it is fresh and usable every time it is not read.
        write_pane(
            &status,
            NAME,
            0,
            &format!("_ {NAME}"),
            46923,
            &trust_dialog(),
        );
        let got = said(&row());
        if got != want(state, kind, "engine") {
            wrong.push(format!(
                "engine `{wrote}` beaten {seen_ago}s ago read as {got:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "the engine's state must be the row's, and the screen beside it not consulted:\n{}",
        wrong.join("\n")
    );
}

/// **The Inbox and the unattended idle test read what the plugin wrote, with the screen beside
/// them saying the opposite** (SKEIN-1523). The board row is held above; these are the two other
/// readers of a box's turn state: the Inbox's box row (`queue::who_needs_you`, from the row) and
/// the rollout's idle test (`board::engine_state` and `board::engine_exact`, from the engine alone).
///
/// What would make it fail: `turn_state` reading the screen for a box with no engine signal (the
/// Inbox row is then the screen's `working`, on the machine's tier, not the edge's `waiting`) or
/// for a box with one (its `permission` row is then a `trust` one); `board::engine_state` reading
/// the screen (the busy screen then makes the idle test busy).
#[test]
fn the_inbox_and_the_idle_test_read_the_plugin_whatever_the_screen_says() {
    use skein::fleet::idle::{idle, Idle};
    use skein::queue::{who_needs_you, Need};
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-engine-inbox");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);
    // The Inbox leads with the health report's failing checks, whose commands are not what is
    // asserted here: each fleet command runs `false`, and no cgroup is read.
    pins.set("SKEIN_TEST_CGROUP_ROOT", "/nonexistent/cgroup")
        .set("SKEIN_WARDEN", "127.0.0.1:1");
    let _seam =
        skein::place::seam::install(Box::new(|_: &[String]| Some(vec!["false".to_string()])));
    let inbox_row = || {
        who_needs_you()
            .into_iter()
            .find(|r| r.name == NAME)
            .map(|r| (r.need, r.state, r.blocked))
            .unwrap_or_else(|| panic!("{NAME} is not in the Inbox"))
    };

    // No engine signal: the hooks' `waiting` from a minute ago, and the screen at work now.
    write_edge("waiting", 60);
    write_pane(&status, NAME, 0, &format!("_ {NAME}"), 46923, &busy_tail());
    assert_eq!(
        inbox_row(),
        (Need::YourAttention, "waiting".to_string(), String::new()),
        "the Inbox must carry the hook edge's `waiting`, not the busy screen's `working`"
    );

    // The engine asks permission; the screen shows the trust dialog, which no plugin signal says.
    write_mod(signal("permission", 0));
    write_pane(
        &status,
        NAME,
        0,
        &format!("_ {NAME}"),
        46923,
        &trust_dialog(),
    );
    assert_eq!(
        inbox_row(),
        (
            Need::You,
            "needs-input".to_string(),
            "permission".to_string()
        ),
        "the Inbox must carry the engine's `permission`, not the screen's `trust`"
    );

    // The idle test, for a box that is running: the engine says it is at its prompt, the screen
    // that it is at work.
    const RUNNING: &str = "thing-idle";
    place_a_running_box(RUNNING);
    let mut sig = signal("waiting", 0);
    sig["box"] = RUNNING.into();
    sig["turn"] = serde_json::json!({ "complete": true, "asks": 0, "subagents": 0 });
    fs::write(own_report(RUNNING, skein::reports::ENGINE), sig.to_string()).unwrap();
    write_pane(
        &status,
        RUNNING,
        0,
        &format!("_ {RUNNING}"),
        46923,
        &busy_tail(),
    );
    skein::fleet::forget_fleet_liveness();
    assert_eq!(skein::board::engine_state(RUNNING), "waiting");
    assert_eq!(
        skein::fleet::idle::unattended(
            skein::board::engine_exact(RUNNING).as_ref(),
            &skein::board::engine_state(RUNNING)
        ),
        Idle::Idle,
        "the idle test must read the engine's finished turn, whatever the screen shows"
    );
    // And with no engine signal at all it does not know, busy screen or not.
    fs::remove_file(own_report(RUNNING, skein::reports::ENGINE)).unwrap();
    skein::fleet::forget_fleet_liveness();
    assert_eq!(
        idle(None, &skein::board::engine_state(RUNNING)),
        Idle::Unknown
    );
}

/// **What a box at work is working on comes from the engine: the first line of the prompt that
/// started the turn** (`onTurnStart` in attention.ts), where it was the terminal title's text read
/// off the screen. The title is not read at all (SKEIN-1523), even where the engine says nothing.
///
/// The screen in every case shows a box mid-turn under a title that changed three seconds ago, so
/// wherever the title's text is the answer below, the screen was read.
///
/// What would make each line fail is said beside it. Every one is checked before the test fails,
/// so one run shows all that are wrong.
#[test]
fn a_box_at_work_says_what_it_was_asked_from_its_engine_and_never_the_title() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-engine-task");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);
    const TITLE: &str = "Run bash command true";
    write_pane(&status, NAME, 0, &format!("⠂ {TITLE}"), 3, &busy_tail());
    let with_prompt = |state: &str, prompt: Option<&str>| {
        let mut sig = signal(state, 0);
        if let Some(text) = prompt {
            sig["prompt"] = text.into();
        }
        write_mod(sig);
        write_pane(&status, NAME, 0, &format!("⠂ {TITLE}"), 3, &busy_tail());
        row().task
    };
    let mut wrong = Vec::new();
    let mut check = |what: &str, got: Option<String>, want: Option<&str>| {
        if got.as_deref() != want {
            wrong.push(format!("{what}: got {got:?}, want {want:?}"));
        }
    };

    // No engine signal, and a hook edge saying the box is at work: no task line, since nothing the
    // plugin wrote names one. Fails if the title is read for a box the engine says nothing about.
    fs::write(
        own_report(NAME, skein::reports::TURN),
        serde_json::json!({ "status": "working", "ts": chrono::Utc::now().to_rfc3339(), "box": NAME })
            .to_string(),
    )
    .unwrap();
    check("no engine signal", row().task, None);
    // Fails if the board ignores the engine's prompt line (`engine_task`).
    check(
        "the engine at work, with the prompt",
        with_prompt("working", Some("fix the flaky board test")),
        Some("fix the flaky board test"),
    );
    check(
        "the engine compacting mid-turn",
        with_prompt("compacting", Some("fix the flaky board test")),
        Some("fix the flaky board test"),
    );
    // Fails if the title is read for a box whose mod reports the prompt: the turn was started
    // with no words, and the screen's title must not stand in for them.
    check(
        "the engine at work, a prompt of no words",
        with_prompt("working", Some("")),
        None,
    );
    // Fails if the last turn's prompt is shown once the turn is over.
    check(
        "the engine waiting, the last turn's prompt still in the file",
        with_prompt("waiting", Some("fix the flaky board test")),
        None,
    );
    // A session still on a mod from before the prompt was reported: no task line either.
    // Fails if the title is read for a session whose mod does not report the prompt.
    check("an older mod at work", with_prompt("working", None), None);
    check("an older mod waiting", with_prompt("waiting", None), None);

    assert!(wrong.is_empty(), "the task line:\n{}", wrong.join("\n"));
}

/// **Whether skein's mod loaded is judged of the current session alone** (SKEIN-1381):
/// `signals::mod_load`, whose `"absent"` the cockpit shows as "mod not loaded".
///
/// The session is the agent process the launch record names, started at `P`; the hook edge says a
/// session of it started; the mod's file counts only when it beat after `P`. What would make each
/// line fail is said beside it.
#[test]
fn mod_not_loaded_is_said_of_the_current_session_only() {
    use skein::signals::{mod_load, AgentLaunch, EngineRead, EngineSignal, LaunchEvent, ModLoad};
    let now = chrono::Utc::now().timestamp();
    let at = |ago: i64| {
        chrono::DateTime::from_timestamp(now - ago, 0)
            .unwrap()
            .to_rfc3339()
    };
    let sig = |seen_ago: i64| EngineSignal {
        seen: at(seen_ago),
        ..Default::default()
    };
    // The agent's process started 600 s ago.
    let launch = AgentLaunch {
        agent: "claude".into(),
        event: LaunchEvent::Started,
        at: now - 600,
        trust_env: None,
        resume_failed: None,
    };
    let edge = |status: &str, ago: i64| Some((status.to_string(), now - ago));
    let ask = |engine: &EngineRead, launch: Option<&AgentLaunch>, edge: Option<(String, i64)>| {
        mod_load("claude", true, engine, launch, edge.as_ref(), now)
    };
    let mut wrong = Vec::new();
    let mut check = |what: &str, got: ModLoad, want: ModLoad| {
        if got != want {
            wrong.push(format!("{what}: {got:?}, wanted {want:?}"));
        }
    };

    // Loaded: the mod beat after the process started. Fails if a fresh file is not believed.
    check(
        "a mod beating in this session",
        ask(
            &EngineRead::Fresh(sig(5)),
            Some(&launch),
            edge("waiting", 590),
        ),
        ModLoad::Loaded,
    );
    // Not loaded: the hooks saw this process's session start, long ago, and the mod wrote nothing.
    // Fails if a session with no mod file is not said.
    check(
        "a session with no mod",
        ask(&EngineRead::Absent, Some(&launch), edge("waiting", 590)),
        ModLoad::NotLoaded,
    );
    // No session yet: the process is up and no hook has said a session of it started (booting, a
    // sign-in screen). Fails if no session is read as a session without a mod.
    check(
        "a process with no session yet",
        ask(&EngineRead::Absent, Some(&launch), None),
        ModLoad::NoSession,
    );
    // Nor is the last process's edge a session of this one: `ended`, or written before `P`.
    check(
        "the last session's end",
        ask(&EngineRead::Absent, Some(&launch), edge("ended", 590)),
        ModLoad::NoSession,
    );
    check(
        "the last process's edge",
        ask(&EngineRead::Absent, Some(&launch), edge("working", 700)),
        ModLoad::NoSession,
    );
    // A restart leaves the last session's mod file, which beat until before `P`: it is not this
    // session's mod, stale or fresh. Fails if the file is believed without asking when it beat.
    check(
        "the last session's file, stale",
        ask(
            &EngineRead::Stale(sig(620)),
            Some(&launch),
            edge("waiting", 590),
        ),
        ModLoad::NotLoaded,
    );
    check(
        "the last session's file, still fresh",
        ask(
            &EngineRead::Fresh(sig(610)),
            Some(&launch),
            edge("waiting", 590),
        ),
        ModLoad::NotLoaded,
    );
    check(
        "this session's mod gone quiet",
        ask(
            &EngineRead::Stale(sig(300)),
            Some(&launch),
            edge("waiting", 590),
        ),
        ModLoad::Stale,
    );
    // The moment between the hooks' `started` and the mod's own write: within the grace of the
    // process's start, nothing is said. Fails if the grace is dropped.
    let young = AgentLaunch {
        at: now - 10,
        ..launch.clone()
    };
    check(
        "a session seconds old",
        ask(&EngineRead::Absent, Some(&young), edge("waiting", 5)),
        ModLoad::NoSession,
    );
    // No launch record (a session made before the guard wrote one): the edge alone, with its grace.
    check(
        "no launch record, an old edge",
        ask(&EngineRead::Absent, None, edge("waiting", 300)),
        ModLoad::NotLoaded,
    );
    check(
        "no launch record, a mod beating",
        ask(&EngineRead::Fresh(sig(5)), None, edge("waiting", 300)),
        ModLoad::Loaded,
    );
    // Only a running Claude box is asked at all.
    check(
        "another runtime",
        mod_load(
            "other",
            true,
            &EngineRead::Absent,
            None,
            edge("waiting", 300).as_ref(),
            now,
        ),
        ModLoad::NotExpected,
    );
    check(
        "a stopped box",
        mod_load(
            "claude",
            false,
            &EngineRead::Absent,
            None,
            edge("waiting", 300).as_ref(),
            now,
        ),
        ModLoad::NotExpected,
    );

    assert!(wrong.is_empty(), "mod_load:\n{}", wrong.join("\n"));
    assert_eq!(
        [
            ModLoad::NotLoaded,
            ModLoad::Stale,
            ModLoad::NoSession,
            ModLoad::Loaded
        ]
        .map(ModLoad::key),
        ["absent", "stale", "", ""],
        "the row's keys"
    );
}

/// **The board says "mod not loaded" off the files the box really writes** (SKEIN-1381): the
/// launch record, the hook edge and the mod's file, read by `board::load_views` for a running box.
/// Fails if `engine_health` stops reading any one of the three, or reads the wrong box's.
#[test]
fn the_board_says_mod_not_loaded_only_once_a_session_started_without_it() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-mod-loaded");
    let mut pins = env_pins();
    fleet_with_the_box(&root, &mut pins);
    const RUNNING: &str = "thing-running";
    place_a_running_box(RUNNING);
    skein::fleet::forget_fleet_liveness();
    let health = || row_of(RUNNING).engine_health;
    let edge = |state: &str, ago: i64| {
        let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
        fs::write(
            own_report(RUNNING, skein::reports::TURN),
            serde_json::json!({ "status": state, "ts": at.to_rfc3339(), "box": RUNNING })
                .to_string(),
        )
        .unwrap();
    };

    // The agent's process started 300 s ago, and has no session yet.
    write_launch_of(RUNNING, "claude", "started", None, 300);
    assert_eq!(
        health(),
        "",
        "a box with no session yet read as mod not loaded"
    );

    // Its session started, by the command hooks, and the mod never wrote.
    edge("waiting", 290);
    assert_eq!(health(), "absent", "a session with no mod was not said");

    // The last session's mod file, beating until before this process started: not this session's.
    let mut old = signal("waiting", 400);
    old["box"] = RUNNING.into();
    let file = own_report(RUNNING, skein::reports::ENGINE);
    fs::write(&file, old.to_string()).unwrap();
    assert_eq!(
        health(),
        "absent",
        "a restart's leftover mod file read as loaded"
    );

    // This session's mod, beating.
    let mut beating = signal("waiting", 0);
    beating["box"] = RUNNING.into();
    fs::write(&file, beating.to_string()).unwrap();
    assert_eq!(
        health(),
        "",
        "a mod beating in this session was said not loaded"
    );
}

/// What `probe/box-launch.sh` writes for [`NAME`], or for `name`: `event` is `started`, `exited` or
/// `closed`, `code` the exit status of an exit, written `ago` seconds ago.
fn write_launch(agent: &str, event: &str, code: Option<i64>, ago: i64) {
    write_launch_of(NAME, agent, event, code, ago)
}

fn write_launch_of(name: &str, agent: &str, event: &str, code: Option<i64>, ago: i64) {
    let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
    fs::write(
        own_report(name, skein::reports::LAUNCH),
        serde_json::json!({
            "box": name,
            "from": "launch",
            "agent": agent,
            "event": event,
            "code": code,
            "ts": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        })
        .to_string(),
    )
    .unwrap();
}

/// What `probe/box-launch.sh missing` writes for [`NAME`]: the attach shell looked for `claude` for
/// 20 s and never found it (SKEIN-1685).
fn write_missing(ago: i64) {
    let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
    fs::write(
        own_report(NAME, skein::reports::LAUNCH),
        serde_json::json!({
            "box": NAME,
            "from": "launch",
            "agent": "claude",
            "event": "missing",
            "code": null,
            "cli": "claude",
            "waited": 20,
            "ts": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        })
        .to_string(),
    )
    .unwrap();
}

fn write_edge(state: &str, ago: i64) {
    let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
    fs::write(
        own_report(NAME, skein::reports::TURN),
        serde_json::json!({ "status": state, "ts": at.to_rfc3339(), "box": NAME }).to_string(),
    )
    .unwrap();
}

/// **A box whose `claude --continue` failed says so on its row while the new conversation runs**
/// (SKEIN-1892): `interactive_resume`'s fallback writes the launch record's `started` again with
/// `--continue`'s status as `resume_failed`, and the row carries that status, and nothing else
/// about the row moves: the new session's state is its own.
///
/// What would make each line fail is said beside it. Every one is checked before the test fails.
#[test]
fn a_failed_resume_is_on_the_row_while_the_new_conversation_runs() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-resume");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);
    write_edge("working", 60);
    write_pane(&status, NAME, 0, &format!("_ {NAME}"), 46923, &busy_tail());
    let launch = |event: &str, agent: &str, resume_failed: serde_json::Value| {
        fs::write(
            own_report(NAME, skein::reports::LAUNCH),
            serde_json::json!({
                "box": NAME,
                "from": "launch",
                "agent": agent,
                "event": event,
                "code": if event == "exited" { serde_json::json!(0) } else { serde_json::Value::Null },
                "pid": 4242,
                "resume_failed": resume_failed,
                // A start two minutes ago, before the edge its session wrote a minute ago; an exit
                // now, after it.
                "ts": (chrono::Utc::now()
                    - chrono::Duration::seconds(if event == "started" { 120 } else { 0 }))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            })
            .to_string(),
        )
        .unwrap();
    };
    let said = |r: &skein::board::BoxView| {
        format!(
            "{} from {}, resume_failed {:?}",
            r.state, r.status_from, r.resume_failed
        )
    };
    let mut wrong: Vec<String> = Vec::new();
    let mut hold = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what}: `{got}`, not `{want}`"));
        }
    };

    // Fails without `resume_failed` in `agent_launch`, or without it on the row.
    launch("started", "claude", serde_json::json!(1));
    hold(
        "a new conversation where --continue exited 1",
        said(&row()),
        "working from edge, resume_failed Some(1)",
    );
    // The control: the same record without the field.
    launch("started", "claude", serde_json::Value::Null);
    hold(
        "a session that resumed",
        said(&row()),
        "working from edge, resume_failed None",
    );
    // Once the new session exits, its exit is the last word. Fails if the field is read from any
    // event rather than a `started` one.
    launch("exited", "claude", serde_json::json!(1));
    hold(
        "the new session, exited",
        said(&row()),
        "ended from launcher, resume_failed None",
    );
    // Fails if the row does not compare the record's agent with its own.
    launch("started", "codex", serde_json::json!(1));
    hold(
        "another runtime's record",
        said(&row()),
        "working from edge, resume_failed None",
    );
    // A status only: what no shell exits with is no claim.
    launch("started", "claude", serde_json::json!(0));
    hold(
        "a status of 0",
        said(&row()),
        "working from edge, resume_failed None",
    );
    // A `--continue` that failed after its first 15 s is the session's own exit, which starts
    // nothing new: the guard keeps the shell and records `exited 1`, and the row says it as any
    // exit. Fails if `launch_line` stops saying a non-zero exit.
    write_launch("claude", "exited", Some(1), 0);
    let r = row();
    hold(
        "a resumed session that exited 1 later",
        format!(
            "{} from {}, resume_failed {:?} ({})",
            r.state,
            r.status_from,
            r.resume_failed,
            r.headline.as_deref().unwrap_or("")
        ),
        "ended from launcher, resume_failed None (claude exited with status 1. Its session is a \
         shell now: read the error there, then stop and start the box.)",
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// **An agent process its own shell says is gone is `ended` on the board, with its exit status**
/// (SKEIN-1678): the launch guard writes the box's `agent.json` report when the agent's command
/// returns, and `signals::turn_state` reads it before the engine and the hook edge.
///
/// The screen in almost every case shows a box mid-turn, sampled now, which nothing reads; wherever
/// the row says `working` from the edge, the record did not decide.
///
/// What would make each line fail is said beside it. Every one is checked before the test fails.
#[test]
fn an_agent_its_shell_says_exited_is_ended_whatever_the_screen_says() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-launch");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);
    let pane = status.join(format!("{NAME}.pane.json"));
    let screen = || write_pane(&status, NAME, 0, &format!("_ {NAME}"), 46923, &busy_tail());
    let said = |r: &skein::board::BoxView| {
        format!(
            "{} from {} ({})",
            r.state,
            r.status_from,
            r.headline.as_deref().unwrap_or("")
        )
    };
    let mut wrong: Vec<String> = Vec::new();
    let mut hold = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what}: `{got}`, not `{want}`"));
        }
    };

    // The control: a hook edge from a minute ago, the busy screen, and no record. The edge's.
    write_edge("working", 60);
    screen();
    let r = row();
    hold(
        "with no launch record (the control: every `ended` below is the record's doing)",
        format!("{} from {}", r.state, r.status_from),
        "working from edge",
    );

    // The agent exited 3, after everything a session of it wrote.
    // Fails without `launch_decides` in `turn_state` (the edge's `working`), and without
    // `launch_line` on the row (the headline is not the exit status).
    write_launch("claude", "exited", Some(3), 0);
    hold(
        "an exit of 3 under a busy screen",
        said(&row()),
        "ended from launcher (claude exited with status 3. Its session is a shell now: read the \
         error there, then stop and start the box.)",
    );
    // With no observation at all: nothing was ever read off a screen.
    fs::remove_file(&pane).unwrap();
    let r = row();
    hold(
        "an exit of 3 with no status/<box>.pane.json written",
        format!("{} from {}", r.state, r.status_from),
        "ended from launcher",
    );
    screen();
    write_launch("claude", "exited", Some(0), 0);
    hold(
        "an exit of 0",
        said(&row()),
        "ended from launcher (claude exited, and its session with it. Open the box's terminal to \
         start it again.)",
    );

    // The agent's session was closed under it (`tmux kill-session`), and the watcher its start
    // left said so once the shell was gone (SKEIN-1693).
    // Fails without `closed` in `agent_launch` (no record, so the edge's `working`), and without
    // its words in `launch_line` (the headline is not what became of the agent).
    write_launch("claude", "closed", None, 0);
    hold(
        "a session closed under the agent, under a busy screen",
        said(&row()),
        "ended from launcher (claude is not running: its session was closed while it ran. Open \
         the box's terminal to start it again.)",
    );

    // The CLI was never found: the attach shell said so, and no agent ever ran (SKEIN-1685).
    // Fails without `missing` in `agent_launch` or in `launch_decides` (the edge's `working`),
    // and without its words in `launch_line` (the headline is not what is wrong).
    write_missing(0);
    hold(
        "a CLI never found, under a busy screen",
        said(&row()),
        "ended from launcher (claude never started: skein looked for the claude command in this \
         box for 20 s and did not find it. If it was being installed, stop and start the box to \
         try again; if not, install and sign in to claude from the box's shell, or create a box \
         for an agent this sandbox has.)",
    );
    // With no observation at all: the board knows it from the record alone.
    fs::remove_file(&pane).unwrap();
    let r = row();
    hold(
        "a CLI never found, with no status/<box>.pane.json written",
        format!("{} from {}", r.state, r.status_from),
        "ended from launcher",
    );
    screen();
    // A hook edge after it is a session somebody started by hand once the CLI was installed.
    // Fails if `launch_decides` takes a `missing` record whatever was written after it.
    write_missing(120);
    let r = row();
    hold(
        "a CLI never found two minutes ago, and a hook edge a minute ago",
        format!("{} from {}", r.state, r.status_from),
        "working from edge",
    );

    // A `started` record decides nothing once its session has written: a running process says its
    // own state. The agent started two minutes ago and its edge is a minute old.
    // Fails if `launch_decides` takes any record for an exit.
    write_launch("claude", "started", None, 120);
    let r = row();
    hold(
        "a record that says the agent is running",
        format!("{} from {}", r.state, r.status_from),
        "working from edge",
    );

    // Another runtime's record is not this row's agent.
    // Fails if `launch_decides` does not compare the record's agent with the box's.
    write_launch("codex", "exited", Some(3), 0);
    let r = row();
    hold(
        "another runtime's exit",
        format!("{} from {}", r.state, r.status_from),
        "working from edge",
    );

    // A hook edge written after the exit is a session the record knows nothing of: somebody
    // typed the agent's command into the shell the exit left.
    // Fails if `launch_decides` ignores the edge's time. And an edge too old to be believed as
    // `working` is still something written after the exit: fails if it reads `status_edge`, which
    // drops such an edge, in place of the edge as written.
    write_launch("claude", "exited", Some(3), 120);
    write_edge("working", 60);
    let r = row();
    hold(
        "an exit two minutes ago and a hook edge a minute ago",
        format!("{} from {}", r.state, r.status_from),
        "working from edge",
    );
    write_launch("claude", "exited", Some(3), 2 * 3600);
    write_edge("working", 3600);
    let r = row();
    hold(
        "an exit two hours ago and a `working` edge an hour ago, too old to be believed",
        format!("{} from {}", r.state, r.status_from),
        // Not `ended`: the record did not decide. And not `working`: the edge is past its age, and
        // with no screen to stand in for it the row says it does not know.
        "unknown from edge",
    );

    // The engine, with the hooks' last word older than the exit, so that it is the engine's time
    // alone that is read. Beating since the exit, it is a later session's, and decides.
    // Fails if `launch_decides` ignores `seen`.
    write_edge("working", 600);
    write_launch("claude", "exited", Some(3), 120);
    write_mod(signal("waiting", 0));
    let r = row();
    hold(
        "an exit two minutes ago and an engine beating now",
        format!("{} from {}", r.state, r.status_from),
        "waiting from engine",
    );
    // Silent since before the exit, it is the process that exited: `ended`, where the engine
    // alone could only say it had stopped reporting.
    // Fails if the record is read after the engine in `turn_state`.
    write_mod(signal("working", 300));
    let r = row();
    hold(
        "an engine silent for five minutes whose process exited two minutes ago",
        format!("{} from {}", r.state, r.status_from),
        "ended from launcher",
    );
    fs::remove_file(own_report(NAME, skein::reports::LAUNCH)).unwrap();
    let r = row();
    hold(
        "the same silent engine with no record (the control for the line above)",
        format!("{} from {}", r.state, r.status_from),
        "not-reporting from engine",
    );

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// **Claude Code's trust and login prompts are failed health checks, with no screen at all**
/// (SKEIN-1628). The kit writes `agent_trust` into the box's own reports' `boot.json` (SKEIN-1954)
/// at every start, read off the file Claude Code decides the trust dialog from; the login is read
/// from the box's own home whenever the report is made (SKEIN-1516); there is no
/// `<store>/status/<box>.pane.json` anywhere in this fleet. Each check is a fault naming the box
/// with a fix naming it, the shape the work queue's setup rows are made from; and once the box's
/// mod has reported after the record, its session is past both prompts and neither check names it.
///
/// The record carries `agent_login: absent`, as a kit from before SKEIN-1516 wrote it, and the
/// fleet then shares a working login into the box's home: the login check follows the home.
///
/// What would make it fail: either check left out of `health_report` or reading the screen (the
/// first two assertions); the login read from the record rather than the home (a box with a
/// working login still said to have none); `got_past` not consulted, so a box whose session
/// loaded stays a fault until its next restart (the last).
#[test]
fn the_trust_and_login_prompts_are_failed_checks_without_a_screen() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-prompts");
    let mut pins = env_pins();
    fleet_with_the_box(&root, &mut pins);
    let (disk, figures) = common::roomy_disk();
    // Where nothing listens: `health_report` asks the warden, and a test asks no real one.
    pins.set("SKEIN_WARDEN", "127.0.0.1:1")
        .set(disk, figures)
        // And the cgroup tree where nothing is: the report reads the fleet's resources, whose
        // script names it, and `util::cgroup_root` refuses an unpinned test (SKEIN-1840).
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    let _crossing = skein::place::seam::doing_nothing();
    // The box's repo, so its boot record and its mod's signal are read from this store.
    let store = root.join("store");
    let status = store.join("status");
    let boot = skein::reports::report(NAME, skein::reports::BOOT);
    fs::create_dir_all(boot.parent().unwrap()).unwrap();
    fs::create_dir_all(&status).unwrap();
    skein::repos::save_repos(&[skein::repos::Repo {
        id: "thing".into(),
        source: "https://github.com/a/thing".into(),
        store: store.to_string_lossy().into_owned(),
        ..Default::default()
    }])
    .unwrap();
    let booted = chrono::Utc::now() - chrono::Duration::seconds(60);
    fs::write(
        &boot,
        serde_json::json!({
            "ts": booted.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "jq": true,
            "tmux": true,
            "agent_trust": "asks",
            "agent_login": "absent",
        })
        .to_string(),
    )
    .unwrap();
    // The box's home, under the fleet root `fleet_with_the_box` pinned, with no login in it yet.
    let home = root.join("boxes").join(NAME).join("home");
    fs::create_dir_all(home.join(".claude")).unwrap();

    let report = skein::health::health_report();
    assert!(
        !status.join(format!("{NAME}.pane.json")).exists()
            && !root
                .join("status")
                .join(format!("{NAME}.pane.json"))
                .exists(),
        "this test is about having no screen, and a screen observation is there"
    );
    for (what, check) in [
        ("folder trust", &report.agent_trust),
        ("agent login", &report.agent_login),
    ] {
        assert!(
            check.is_fault() && check.detail.contains(NAME) && check.fix.contains(NAME),
            "{what}: a box whose boot record says Claude Code will ask is not a fault naming it: \
             {check:?}"
        );
        assert!(
            report
                .checks()
                .iter()
                .any(|(label, c)| *label == what && c.is_fault()),
            "`{what}` is not in the list the work queue's setup rows are made from"
        );
    }

    // The fleet shares a working login in, and Claude Code there has onboarded: the record still
    // says `absent`, and the box is no longer at the sign-in screen's door.
    let credential = home.join(".claude/.credentials.json");
    fs::write(
        &credential,
        serde_json::json!({"claudeAiOauth": {
            "accessToken": "a", "refreshToken": "r",
            "refreshTokenExpiresAt": (chrono::Utc::now() + chrono::Duration::days(30)).timestamp_millis(),
        }})
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"hasCompletedOnboarding":true}"#,
    )
    .unwrap();
    let report = skein::health::health_report();
    assert!(
        !report.agent_login.is_fault() && report.agent_trust.is_fault(),
        "a box whose home holds a working login is said to be at the sign-in screen, from the \
         word its boot record was written with: {:?}",
        report.agent_login
    );
    fs::remove_file(&credential).unwrap();

    // The shell that ran the agent says its environment (SKEIN-1705), after the boot record:
    // `CLAUDE_CODE_SANDBOXED` opens no trust dialog, `CLAUDE_CODE_IGNORE_PERSISTED_TRUST` opens it
    // whatever ~/.claude.json says. Neither touches the login half.
    let launched = |sandboxed: i64, ignore: i64| {
        let at = chrono::Utc::now() - chrono::Duration::seconds(30);
        fs::write(
            own_report(NAME, skein::reports::LAUNCH),
            serde_json::json!({
                "box": NAME, "from": "launch", "agent": "claude", "event": "started",
                "code": null,
                "env": {
                    "CLAUDE_CODE_SANDBOXED": sandboxed,
                    "CLAUDE_CODE_IGNORE_PERSISTED_TRUST": ignore,
                },
                "ts": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            })
            .to_string(),
        )
        .unwrap();
    };
    launched(1, 0);
    let report = skein::health::health_report();
    assert!(
        !report.agent_trust.is_fault() && report.agent_login.is_fault(),
        "a sandboxed agent's box is still said to be at the trust question, or its login was \
         cleared with it: {:?} {:?}",
        report.agent_trust,
        report.agent_login
    );
    launched(0, 1);
    let report = skein::health::health_report();
    assert!(
        report.agent_trust.is_fault()
            && report
                .agent_trust
                .detail
                .contains("CLAUDE_CODE_IGNORE_PERSISTED_TRUST"),
        "an agent that ignores persisted trust is not said to be asked why: {:?}",
        report.agent_trust
    );
    fs::remove_file(own_report(NAME, skein::reports::LAUNCH)).unwrap();

    // Its mod reported after the record: the session loaded, so it is past both prompts.
    write_mod(signal("waiting", 0));
    let report = skein::health::health_report();
    assert!(
        !report.agent_trust.is_fault() && !report.agent_login.is_fault(),
        "a box whose mod has reported since its start is still said to be at a setup prompt: \
         {:?} {:?}",
        report.agent_trust,
        report.agent_login
    );
}

/// **A box its engine says stopped at its usage limit says when the limit resets, with no screen
/// at all** (SKEIN-1703). Measured on Claude Code 2.1.332, a subscription's 429 reaches the mod as
/// a `session.measure` at 100% and then the turn's end with `error`; `attention.ts` writes the
/// first into the signal as `limit`. The hooks' own edge says only "API error: rate limit", and
/// there is no `<box>.pane.json` here, so the quota screen cannot be what says it.
///
/// What would make it fail: `limit` not read from the signal, or the line not put on the row
/// (the first assertion); a limit read without its mark or its reset time, so a box that errored
/// after its window reset, or below 100%, is still said to be at its limit (the rest).
#[test]
fn a_box_stopped_at_its_usage_limit_says_when_it_resets_without_a_screen() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-quota");
    let mut pins = env_pins();
    let status = fleet_with_the_box(&root, &mut pins);
    let now = chrono::Utc::now();
    // The hook edge the same turn's StopFailure wrote (box-status.sh, SKEIN-1704).
    fs::write(
        own_report(NAME, skein::reports::TURN),
        serde_json::json!({
            "status": "error",
            "detail": "API error: rate limit",
            "ts": now.to_rfc3339(),
            "box": NAME,
        })
        .to_string(),
    )
    .unwrap();
    let resets = now + chrono::Duration::hours(2);
    let at_limit = |state: &str, mark: u32, resets_at: String| {
        let mut sig = signal(state, 0);
        sig["stop"] = "error".into();
        sig["limit"] = serde_json::json!({
            "kind": "five_hour",
            "mark": mark,
            "percentUsed": mark,
            "resetsAt": resets_at,
        });
        sig
    };

    write_mod(at_limit("error", 100, resets.to_rfc3339()));
    let stopped = row();
    assert!(
        !status.join(format!("{NAME}.pane.json")).exists(),
        "this test is about having no screen, and a screen observation is there"
    );
    let line = format!(
        "Stopped at its 5-hour usage limit, which resets at {}. It needs nothing from you until \
         then.",
        resets.format("%H:%M UTC")
    );
    assert_eq!(
        (
            stopped.state.as_str(),
            stopped.status_from.as_str(),
            stopped.headline.as_deref()
        ),
        ("error", "engine", Some(line.as_str())),
        "a box at its usage limit must say when it resets"
    );

    // The hooks' reason, then the step every other `error` row says (SKEIN-752).
    const KEPT: &str = "API error: rate limit. Its turn stopped there, and it is waiting at its \
                        prompt: tell it to carry on in the box's terminal.";
    let wrong: Vec<String> = [
        ("below 100%", at_limit("error", 90, resets.to_rfc3339())),
        (
            "a window that has reset",
            at_limit(
                "error",
                100,
                (now - chrono::Duration::minutes(5)).to_rfc3339(),
            ),
        ),
        ("no reset time", at_limit("error", 100, String::new())),
    ]
    .into_iter()
    .filter_map(|(what, sig)| {
        write_mod(sig);
        let r = row();
        (r.state != "error" || r.headline.as_deref() != Some(KEPT))
            .then(|| format!("{what}: {} / {:?}", r.state, r.headline))
    })
    .collect();
    assert!(
        wrong.is_empty(),
        "an error that is not the quota must keep the hooks' reason, and say what to do: {}",
        wrong.join("; ")
    );

    // A limit long crossed, and a turn since that ended with the answer: the person's move.
    write_mod(at_limit("waiting", 100, resets.to_rfc3339()));
    let after = row();
    assert_eq!(
        (
            after.state.as_str(),
            after.headline.as_deref() == Some(line.as_str())
        ),
        ("waiting", false)
    );
}

/// **A box whose main loop's turn is over while its agents still work is at work, and says how
/// many** (SKEIN-1987): the engine writes `waiting` when the main loop stops, and `turn.subagents`
/// counts what still runs. Seven lane agents building read as "waiting" until this.
#[test]
fn a_turn_over_with_agents_still_at_work_reads_as_working_with_the_count() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-agents");
    let mut pins = env_pins();
    let _status = fleet_with_the_box(&root, &mut pins);
    let with_agents = |state: &str, subagents: serde_json::Value| {
        let mut sig = signal(state, 0);
        sig["stop"] = "answer".into();
        sig["turn"] = serde_json::json!({
            "complete": state == "waiting",
            "asks": if state == "permission" { 1 } else { 0 },
            "subagents": subagents,
        });
        write_mod(sig);
        let r = row();
        (r.state, r.blocked_kind, r.headline)
    };

    let (state, _, headline) = with_agents("waiting", 3.into());
    assert_eq!(
        (state.as_str(), headline.as_deref()),
        ("working", Some("3 agents working")),
        "a turn over with three agents at work must read as working, with the count"
    );
    let (state, _, headline) = with_agents("waiting", 1.into());
    assert_eq!(
        (state.as_str(), headline.as_deref()),
        ("working", Some("1 agent working"))
    );

    let (state, _, headline) = with_agents("waiting", 0.into());
    assert_eq!(state, "waiting", "no agents at work is the person's move");
    assert_ne!(headline.as_deref(), Some("0 agents working"));
    let (state, _, _) = with_agents("waiting", serde_json::Value::Null);
    assert_eq!(
        state, "waiting",
        "a count the engine could not take is not knowing"
    );

    // The person is needed, whatever still runs.
    let (state, kind, headline) = with_agents("permission", 3.into());
    assert_eq!(
        (state.as_str(), kind.as_str()),
        ("needs-input", "permission"),
        "a permission prompt must win over agents at work"
    );
    assert_ne!(headline.as_deref(), Some("3 agents working"));
    let (state, kind, _) = with_agents("question", 3.into());
    assert_eq!((state.as_str(), kind.as_str()), ("needs-input", "question"));
}

/// **A running box whose agent started and has said nothing since says it is starting, and then
/// what it waits on** (SKEIN-2005). The trust and sign-in screens come before any hook (docs/architecture.md §11.1), so
/// such a row used to read `live`, which the cockpit draws as a box at work with nothing to say.
///
/// The fixture is a box placed at this process, so running, whose launch record says its agent
/// started five minutes ago, and which has no hook heartbeat, no hook edge and no engine file. One
/// case each:
///
/// * nothing more known: fails if `turn_state` does not ask `before_first_hook` (the row reads
///   `live`), or the row's words are not `board::not_started_line`'s last;
/// * the boot record says the tree is not trusted: fails without the trust half of
///   `not_started_line` (the row says it has not started, or asks for sign-in);
/// * the box's home holds no Claude login: fails without the sign-in half (the row says it has not
///   started);
/// * the agent exited to a shell: fails without `launch_decides` in `turn_state` (no word at all,
///   so `live`) or the exit's words in `launch_line`.
///
/// Inside its first minute the same agent is `agent-starting`, with when it started on the row:
/// fails if the grace is gone (it reads `not-started` at once) or `agent_started` is not the launch
/// record's time. And two controls, each of which reads `not-started` if the check is too eager:
/// after a hook ran, and after the hook edge was written.
#[test]
fn an_agent_that_has_not_started_says_what_it_waits_on() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-not-started");
    let mut pins = env_pins();
    fleet_with_the_box(&root, &mut pins);
    const HELD: &str = "thing-held";
    place_a_running_box(HELD);
    skein::fleet::forget_fleet_liveness();
    let said = || {
        let r = row_of(HELD);
        format!(
            "{} from {} ({})",
            r.state,
            r.status_from,
            r.headline.as_deref().unwrap_or("")
        )
    };
    let boot = |trust: &str| {
        let at = chrono::Utc::now() - chrono::Duration::seconds(310);
        fs::write(
            own_report(HELD, skein::reports::BOOT),
            serde_json::json!({ "ts": at.to_rfc3339(), "agent_trust": trust }).to_string(),
        )
        .unwrap();
    };
    let home = root.join("boxes").join(HELD).join("home");
    let mut wrong: Vec<String> = Vec::new();
    let mut hold = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what}: `{got}`, not `{want}`"));
        }
    };

    // Nothing more known: no boot record, and no home skein can read a login from.
    write_launch_of(HELD, "claude", "started", None, 300);
    hold(
        "an agent with nothing known of why",
        said(),
        "not-started from launcher (Its agent has not started: nothing has come from it since its \
         session began. Open its terminal to see what it is showing.)",
    );

    // The kit found the tree not trusted in ~/.claude.json.
    boot("asks");
    hold(
        "an untrusted tree",
        said(),
        "not-started from launcher (Its agent is waiting for you to trust this folder: open its \
         terminal and answer Yes to \"Do you trust the files in this folder?\".)",
    );

    // The tree is trusted, and the box's home holds no Claude login.
    boot("accepted");
    fs::create_dir_all(&home).unwrap();
    hold(
        "a home with no login",
        said(),
        "not-started from launcher (Its agent is waiting for you to sign in: open its terminal and \
         sign in to Claude there.)",
    );

    // The agent exited 2, so its session is a shell.
    write_launch_of(HELD, "claude", "exited", Some(2), 0);
    hold(
        "an agent that exited to a shell",
        said(),
        "ended from launcher (claude exited with status 2. Its session is a shell now: read the \
         error there, then stop and start the box.)",
    );

    // Inside its first minute the agent is starting, and the row says when it started.
    write_launch_of(HELD, "claude", "started", None, 10);
    hold(
        "an agent started 10 s ago",
        said(),
        "agent-starting from launcher (Its agent is starting.)",
    );
    let started = chrono::DateTime::parse_from_rfc3339(&row_of(HELD).agent_started)
        .map(|t| chrono::Utc::now().timestamp() - t.timestamp());
    hold(
        "how long ago the row says that agent started",
        format!("{:?}", started.map(|s| (8..=40).contains(&s))),
        "Ok(true)",
    );

    // The controls: once anything came from the session, the row is the session's.
    // A hook ran after the agent started: its session began, whatever the edge says.
    write_launch_of(HELD, "claude", "started", None, 300);
    fs::write(
        own_report(HELD, skein::reports::HOOK_LOG),
        "{\"script\":\"box-status\",\"event\":\"started\",\"ok\":true}\n",
    )
    .unwrap();
    hold("a hook ran since the start", said(), "live from edge ()");
    fs::remove_file(own_report(HELD, skein::reports::HOOK_LOG)).unwrap();
    // The hook edge was written after the agent started: the edge's.
    let at = chrono::Utc::now() - chrono::Duration::seconds(200);
    fs::write(
        own_report(HELD, skein::reports::TURN),
        serde_json::json!({ "status": "waiting", "ts": at.to_rfc3339(), "box": HELD }).to_string(),
    )
    .unwrap();
    let r = row_of(HELD);
    hold(
        "an edge written since the start",
        format!("{} from {}", r.state, r.status_from),
        "waiting from edge",
    );

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// **How long a box has waited is counted from what it waits on** (SKEIN-2070), and the Inbox puts
/// the longest wait first by it. The box's registry entry was last written when its turn began, 40
/// minutes ago; its question came one minute ago. Each source of the row's state says its own time.
///
/// What would make it fail: the wait taken from the registry entry (40 minutes for each), or from
/// the engine's heartbeat, which is always new; or a box at work given a time that moves.
#[test]
fn a_box_has_waited_since_what_it_waits_on_and_not_since_its_turn_began() {
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-waiting-since");
    let mut pins = env_pins();
    fleet_with_the_box(&root, &mut pins);
    let now = chrono::Utc::now();
    let ago = |minutes: i64| (now - chrono::Duration::minutes(minutes)).to_rfc3339();
    fs::write(
        own_report(NAME, skein::reports::REGISTRY),
        serde_json::json!({ "branch": "main", "lastSeen": ago(40) }).to_string(),
    )
    .unwrap();
    let waited = || {
        let since = row().waiting_since;
        chrono::DateTime::parse_from_rfc3339(&since)
            .map(|t| (now - t.to_utc()).num_minutes())
            .map_err(|_| since)
    };

    // The hook edge, for a session with no mod.
    fs::write(
        own_report(NAME, skein::reports::TURN),
        serde_json::json!({ "status": "blocked", "ts": ago(3), "box": NAME }).to_string(),
    )
    .unwrap();
    assert_eq!(waited(), Ok(3), "since the hook said it was blocked");

    for state in ["question", "permission", "waiting", "error"] {
        let mut asked = signal(state, 5);
        asked["at"] = ago(1).into();
        write_mod(asked);
        assert_eq!(waited(), Ok(1), "since the engine entered {state}");
        assert!(row().age_secs.is_some_and(|s| s >= 40 * 60), "the premise");
    }

    write_mod(signal("working", 0));
    assert_eq!(
        waited(),
        Err(String::new()),
        "a box at work waits on nobody"
    );
}
