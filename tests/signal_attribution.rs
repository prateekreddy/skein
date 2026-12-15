//! **One box's hook signals, filed under another box's name, must not become that box's row.**
//!
//! The three signals the *hooks* write, as the screen observation's attribution test was for the
//! screen until SKEIN-1523 removed both. The board
//! reads a box's `turn.json`, `session.json` and `task.json` reports (`skein::reports`, which
//! only that box can write since SKEIN-1896, but a box's probe can still name the wrong box in one)
//! and renders each as that box's turn state, its headline and what it is doing. The filename was
//! the only thing asserting whose they were, and every probe that wrote them resolved that name
//! through `${SKEIN_BOX:-${SANDBOX_VM_ID:-$(hostname)}}` — a chain that falls through to the
//! SANDBOX's name, which in a shared sandbox is one string for every box in it.
//!
//! The probes cannot write the wrong name any more; `probes::tests::
//! no_probe_files_a_signal_under_the_sandboxs_name` drives all eleven of them through the three
//! identity worlds to show it. That half fixes what is written from now on and says nothing about
//! what is already on disk — a store copied, a store restored, a box whose probes predate the fix.
//! This is the other half, end to end: real signals written under the wrong name and read back
//! through the board a browser tab renders. It is the one that would notice `signal_is_ours` being
//! dropped from `status_edge` while `signals::tests` still passes.

mod common;

use common::{env_pins, Scratch};
use std::fs;

const FLEET: &str = "sigattrib-fleet";
/// The box the signals are really about, and one they are not.
const OWNER: &str = "sigattrib-owner";
const OTHER: &str = "sigattrib-other";
/// A box whose probes predate the `box` field, which is every box until it is reattached.
const LEGACY: &str = "sigattrib-legacy";
/// A box that has never written a signal at all — the state a misfiled box was indistinguishable
/// from, and the only thing that makes "it says `misfiled`" mean anything.
const SILENT: &str = "sigattrib-silent";

/// Write one signal file exactly as the probe writes it — `box` included, or omitted for a probe
/// that predates the field — into the reports of the box it is filed as.
fn signal(file: &str, filed_as: &str, claims: Option<&str>, body: serde_json::Value) {
    let path = skein::reports::report(filed_as, file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut v = body;
    if let Some(b) = claims {
        v["box"] = serde_json::Value::String(b.to_string());
    }
    fs::write(path, serde_json::to_string(&v).unwrap()).unwrap();
}

#[test]
fn the_board_will_not_show_one_boxs_hook_signals_as_another_boxs_row() {
    let root = Scratch::boxes("skein-sigattrib");

    // The fixture recipe: the registry names the boxes, the placements make them the fleet's, and
    // one repo, `sigattrib`, owns them all, so its store is where their registry rows are read
    // from. Their signals are in each box's own reports (SKEIN-1896).
    // Bound after `root`, so every variable stops naming it before the directory goes.
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        // This suite may itself be running inside a box, which the board promotes onto itself.
        .unset("SANDBOX_VM_ID")
        .unset("SKEIN_SELF");
    let reg = root.join("sandboxes.json");
    // No `status` in the registry rows, so the ONLY turn state available is the one skein's own
    // probe wrote — which makes "the misfiling was refused" show up as a row with no state at all
    // rather than as a state that happens to match.
    let rows: Vec<String> = [OWNER, OTHER, LEGACY, SILENT]
        .iter()
        .map(|n| format!(r#""{n}":{{"branch":"main","dir":"/nowhere","lastSeen":"1"}}"#))
        .collect();
    fs::write(&reg, format!("{{{}}}", rows.join(","))).unwrap();
    common::register_store(&root, &["sigattrib"]);

    let mut config = skein::config::load_config();
    config.fleet_sandbox = FLEET.into();
    skein::config::save_config(&config).expect("turn the fleet on");
    for name in [OWNER, OTHER, LEGACY, SILENT] {
        skein::place::record_place(
            name,
            &skein::place::PlaceRecord {
                sandbox: FLEET.into(),
                ns_pid: 1,
                home: format!("/boxes/{name}/home"),
                tree: format!("/boxes/{name}/tree"),
                sock: format!("/boxes/{name}/session.sock"),
                generation: String::new(),
                ns_start: 0,
                launcher: String::new(),
                ceiling: String::new(),
                ..Default::default()
            },
        )
        .expect("place a box");
    }

    let now = chrono::Utc::now().to_rfc3339();
    let head = "the migration is finished and the tests are green";
    let doing = "Rewriting the identity chain";
    for (filed_as, claims) in [
        (OWNER, Some(OWNER)), // correctly filed
        (OTHER, Some(OWNER)), // OWNER's signals, under OTHER's name
        (LEGACY, None),       // a probe that cannot say
    ] {
        signal(
            skein::reports::TURN,
            filed_as,
            claims,
            serde_json::json!({"status": "working", "detail": "API error: rate limit", "ts": now}),
        );
        signal(
            skein::reports::SESSION,
            filed_as,
            claims,
            serde_json::json!({"ts": now, "kind": "stop", "lastMessage": head, "prompt": ""}),
        );
        signal(
            skein::reports::TASK,
            filed_as,
            claims,
            serde_json::json!({"task": doing}),
        );
    }

    let views = skein::board::load_views();
    let row = |name: &str| {
        views
            .iter()
            .find(|v| v.name == name)
            .unwrap_or_else(|| panic!("{name} is not on the board"))
    };

    // The control, and what keeps every assertion below from being vacuous: these signals really do
    // reach the board when they are the box's own.
    assert_eq!(
        row(OWNER).state,
        "working",
        "the fixture must reach the board, or nothing here is being tested"
    );
    assert_eq!(row(OWNER).task.as_deref(), Some(doing));
    // The narrative signal wins the headline over the status detail when both are present, which
    // is why the assertions below have to rule out BOTH strings rather than just this one.
    assert_eq!(row(OWNER).headline.as_deref(), Some(head));

    // The bug. The same bytes, one field different, and none of the three may be borrowed.
    assert_ne!(
        row(OTHER).state,
        "working",
        "a status naming {OWNER} was rendered as {OTHER}'s turn state. The filename is a claim \
         about whose signal it is; `signal_is_ours` is what checks it, and `status_edge` has to \
         apply it before the status is read at all."
    );
    assert_eq!(
        row(OTHER).task.as_deref(),
        None,
        "a task naming {OWNER} was rendered as what {OTHER} is doing right now"
    );
    assert_ne!(
        row(OTHER).headline.as_deref(),
        Some("API error: rate limit"),
        "a status detail naming {OWNER} became {OTHER}'s headline — the row says why a box is in \
         trouble, about a box that never was"
    );
    assert_ne!(
        row(OTHER).headline.as_deref(),
        Some(head),
        "a narrative signal naming {OWNER} became {OTHER}'s headline: this box reads as having \
         said something it never said"
    );

    // And the cost of refusing is bounded to what is actually wrong. A signal that names NOBODY
    // could not be checked — not a fault — and is still read, because every box in the fleet is
    // running such a probe until it is reattached, and treating "unknown" as "wrong" would take all
    // three signals away from all of them at once.
    assert_eq!(
        row(LEGACY).state,
        "working",
        "a status from a probe that predates the `box` field must still be read"
    );
    assert_eq!(row(LEGACY).task.as_deref(), Some(doing));

    // ---- and the refusal has to be VISIBLE, which is the other half of the same fault ----
    //
    // Refusing is right, but every assertion above is satisfied by a row that says nothing at all —
    // which is exactly how a box whose probes were never wired looks. Two states, one appearance,
    // and opposite recipes: `never` is a box to reattach, a misfiled signal is a store to clean.
    // `hook_health` is what tells them apart.
    //
    // Asked directly rather than off the row, because the row asks it only of a running box: it
    // returns "" for a box `box_liveness` cannot confirm is Running, and these
    // are placement records with no live namespace. The store it reads is the fixture's own, so
    // this is still the real files on disk being read back — only the liveness is supplied.
    use skein::signals::hook_health;
    assert_eq!(
        hook_health(OWNER, true),
        "",
        "a box whose signals are its own has a healthy hook half — if this is not empty, every \
         assertion below is about a badge that is on for everybody"
    );
    assert_eq!(
        hook_health(SILENT, true),
        "never",
        "a box that has written no signal at all is `never`, and this is the string {OTHER} must \
         NOT share: without it, `misfiled` is being compared against nothing"
    );
    assert_eq!(
        hook_health(OTHER, true),
        "misfiled",
        "{OTHER}'s signals were refused as {OWNER}'s and the row said nothing about it, so it \
         reads exactly like {SILENT} — a box that never reported. One of those wants the box \
         reattached and the other wants the store cleaned, and the board owes the difference."
    );
    assert_eq!(
        hook_health(LEGACY, true),
        "",
        "a signal that names NOBODY could not be checked, which is not the same as being wrong — \
         badging every unmigrated box as misfiled would be the fleet-wide false alarm"
    );
    assert_eq!(
        hook_health(OTHER, false),
        "",
        "a box that is not running has no hooks to be unhealthy; saying `misfiled` of a stopped \
         box would put a badge on every row the fleet has ever held"
    );
}
