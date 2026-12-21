//! A box writes its own reports, and can neither write nor see another box's (SKEIN-1896,
//! SKEIN-1948, SKEIN-1954).

use super::*;

/// **A box cannot write another box's turn state** (SKEIN-1896).
///
/// What a box reports about itself (its turn state, its engine's word, its agent's launch, its
/// last words, its task) is what the board shows of it. It was in the repo's store, which every box
/// of the repo can write, so a box could set its neighbour's row. Now it is in
/// `<fleet root>/.skein/reports/<box>/`, which the launcher binds writable into that box alone.
///
/// `other-main` has reported `waiting`. Then, inside `web-main`'s real cover, the plugin's own
/// `box-status.sh` fires as `web-main` and again claiming to be `other-main`, a name the box
/// chooses; the box writes `other-main`'s turn state by hand, lists its reports and the reports
/// root, and tries to make reports under a third name. Read back from outside: `web-main`'s own
/// turn state arrived, `other-main`'s is the byte-for-byte file it wrote, and nothing else exists.
///
/// The same for its hook heartbeat (SKEIN-1948), whose existence alone is what tells the board a
/// box's hooks were ever wired (`signals::hook_health`): it was in the store's `hook-log/`, so a
/// box could make a neighbour whose hooks never fired look healthy. The probe as `other-main`
/// leaves none, nor does an append by hand, and nothing is written into the store's `hook-log/`.
///
/// The same for its boot report and the hook revision its start records there (SKEIN-1954), which
/// decide a row's `stale` hook health: both were in the store, so one box could make every sibling
/// read `stale`. The box tries to write `other-main`'s `boot.json`, and the `probe-revision` of each
/// plugin variant; neither lands.
///
/// **What would make it fail**: the launcher binding `.skein/reports` writable instead of
/// `.skein/reports/<box>` (the hand-written forgery lands, and so does the probe's, as
/// `other-main`'s `working`); no tmpfs over `.skein/reports` (`other-main`'s file is listed); the
/// tmpfs left writable (a third box's reports can be made); `box-status.sh` writing anywhere but
/// the box's own reports (`web-main` reports nothing); `box-status.sh`'s heartbeat put back in
/// the store (`hook-log/other-main.jsonl` appears there); `.skein` bound writable, or the
/// revision installed anywhere a box can write (`rewrote …`).
#[test]
fn a_box_cannot_write_another_boxs_turn_state() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so whether a box can write another box's \
             turn state was NOT exercised",
        );
    }
    let fleet = Fleet::make("ownreports");
    let root = fleet.fleet_root.to_string_lossy().into_owned();
    for (path, body) in skein::probes::plugin_install_under(&root) {
        let path = Path::new(&path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        crate::common::write_executable(path, body);
    }
    // The checkout links the repo's store, as the kit links it, and the store holds skein's own
    // `skein/`: the probe refuses a box with no store.
    let store = fleet.store();
    fs::create_dir_all(store.join("skein")).unwrap();
    let tree = fleet.fleet_root.join("web-main/tree");
    fs::create_dir_all(tree.join(".claude")).unwrap();
    std::os::unix::fs::symlink(store.join("skein"), tree.join(".claude/skein")).unwrap();
    let probe = format!(
        "{}/probe/box-status.sh",
        skein::runtime::turn_state_plugin_dir_under(&root)
    );

    // The hook revision a start records in its boot report, as skein installs it in each variant
    // of the plugin (SKEIN-1954).
    let revisions: Vec<String> = [
        skein::runtime::plugin_dir_under(&root),
        skein::runtime::turn_state_plugin_dir_under(&root),
    ]
    .iter()
    .map(|dir| format!("{dir}/probe/probe-revision"))
    .collect();
    let installed: Vec<String> = revisions
        .iter()
        .map(|p| fs::read_to_string(p).unwrap_or_else(|e| panic!("no {p}: {e}")))
        .collect();

    let reports = fleet.fleet_root.join(".skein/reports");
    let theirs = reports.join("other-main/turn.json");
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    let before = r#"{"status":"waiting","ts":"2026-12-15T00:00:00Z","box":"other-main"}"#;
    fs::write(&theirs, before).unwrap();

    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"tree="$1"; probe="$2"; r="$3"
cd "$tree" || exit 1
for who in web-main other-main; do
  CLAUDE_PROJECT_DIR="$tree" SKEIN_BOX="$who" bash "$probe" working </dev/null; echo "$who fired $?"
done
echo "listed other-main: [$(ls -A "$r/other-main" 2>/dev/null | tr '\n' ' ')]"
echo "listed reports: [$(ls -A "$r" 2>/dev/null | tr '\n' ' ')]"
if printf '{"status":"working","box":"other-main"}' >"$r/other-main/turn.json" 2>/dev/null; then echo "wrote other-main"; else echo "could not write other-main"; fi
if mkdir "$r/third-main" 2>/dev/null; then echo "made third-main"; else echo "could not make third-main"; fi
if printf '{"script":"box-status","ok":true}\n' >>"$r/other-main/hook-log.jsonl" 2>/dev/null; then echo "beat for other-main"; else echo "could not beat for other-main"; fi
if printf '{"probe_revision":"forged"}' >"$r/other-main/boot.json" 2>/dev/null; then echo "booted other-main"; else echo "could not boot other-main"; fi
for rev in "$4" "$5"; do
  if printf 'forged\n' >"$rev" 2>/dev/null; then echo "rewrote $rev"; else echo "kept $rev"; fi
done"#,
        &[
            tree.to_string_lossy().into_owned(),
            probe,
            reports.to_string_lossy().into_owned(),
            revisions[0].clone(),
            revisions[1].clone(),
        ],
    ))
    .to_string();

    let own: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(reports.join("web-main/turn.json")).unwrap_or_else(|e| {
            panic!("the box could not report its own turn state ({e}):\n{said}")
        }),
    )
    .unwrap();
    assert_eq!(
        (own["status"].as_str(), own["box"].as_str()),
        (Some("working"), Some("web-main")),
        "the box's own turn state is not what it reported:\n{said}"
    );
    assert_eq!(
        fs::read_to_string(&theirs).unwrap(),
        before,
        "a box wrote another box's turn state:\n{said}"
    );
    assert!(
        said.contains("could not write other-main"),
        "a box could write another box's turn state:\n{said}"
    );
    assert!(
        said.contains("listed other-main: []"),
        "a box can list another box's reports:\n{said}"
    );
    assert!(
        said.contains("listed reports: [web-main ]"),
        "a box sees reports that are not its own:\n{said}"
    );
    assert!(
        said.contains("could not make third-main"),
        "a box can make reports under another name inside its cover:\n{said}"
    );
    assert!(
        !reports.join("third-main").exists(),
        "a box made reports under another name:\n{said}"
    );

    // The heartbeat (SKEIN-1948): this box's own arrived, and nothing beat for the neighbour.
    assert!(
        reports.join("web-main/hook-log.jsonl").exists(),
        "the box's own hook heartbeat did not arrive:\n{said}"
    );
    assert!(
        !reports.join("other-main/hook-log.jsonl").exists(),
        "a box wrote another box's hook heartbeat:\n{said}"
    );
    assert!(
        said.contains("could not beat for other-main"),
        "a box could append to another box's hook heartbeat:\n{said}"
    );
    assert!(
        !store.join("hook-log").exists(),
        "a heartbeat went into the repo's store, which every box of the repo can write:\n{said}"
    );

    // The boot report and the hook revision (SKEIN-1954), which decide a row's `stale`: no box
    // can write a sibling's boot report, nor the revision every box's start records.
    assert!(
        said.contains("could not boot other-main")
            && !reports.join("other-main/boot.json").exists(),
        "a box wrote another box's boot report:\n{said}"
    );
    for (path, before) in revisions.iter().zip(&installed) {
        assert!(
            said.contains(&format!("kept {path}")),
            "a box could rewrite the hook revision its siblings' starts record:\n{said}"
        );
        assert_eq!(
            &fs::read_to_string(path).unwrap(),
            before,
            "{path} is not what skein installed:\n{said}"
        );
    }
}
