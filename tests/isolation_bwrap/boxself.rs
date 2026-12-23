//! Which store a box's scripts report into, and under which name: box-self.sh's two answers, asked
//! by every script skein ships into a box (SKEIN-1174).
//!
//! Every script used to work the store out for itself, as `.claude/skein`'s target's parent, and
//! fall back to the checkout's own `.claude` when there was no link. A repo that tracks `.claude/`
//! has no link until the kit makes one, so on such a box the bootstrap pointed `$HOME/shared` into
//! the clone and wrote a boot report there, and every probe filed its signals where the host never
//! looks. These tests run the production scripts inside a box built by the launcher's own blocks,
//! and ask where what they wrote went.

use super::*;
use std::collections::BTreeMap;

/// The plugin and the kit, installed into the fixture fleet as `fleet::install_launcher` installs
/// them. Returns the turn-state variant's `probe/` directory, where every script below is run from.
fn install(fleet: &Fleet) -> String {
    let root = fleet.fleet_root.to_string_lossy().into_owned();
    let mut files = skein::probes::plugin_install_under(&root);
    files.push((
        format!("{root}/.skein/skein-startup.sh"),
        fs::read_to_string(script("kit/skein-startup.sh")).unwrap(),
    ));
    for (path, body) in files {
        let path = Path::new(&path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        crate::common::write_executable(path, body);
    }
    format!(
        "{}/probe",
        skein::runtime::turn_state_plugin_dir_under(&root)
    )
}

/// `web-main`'s checkout, the shape SKEIN-1174 was found in: a git repository that tracks
/// `.claude/` (its own settings file), with no `.claude/skein` link. Plus what three of the probes
/// need in order to have something to say: a journal, an uncommitted change for the diff, and a
/// pending hand-off brief in the store.
/// A box's `~/.claude/CLAUDE.md` as the kit wrote it until SKEIN-1615: the owner's line, then
/// skein's block.
const OLD_GUIDE: &str =
    "# mine\n\n<!-- skein:shared-home:start -->\n## old\n<!-- skein:shared-home:end -->\n";

fn tracked_checkout(fleet: &Fleet) -> PathBuf {
    let tree = fleet.fleet_root.join("web-main/tree");
    fs::create_dir_all(tree.join(".claude")).unwrap();
    fs::write(tree.join(".claude/settings.json"), "{}\n").unwrap();
    fs::write(tree.join("README.md"), "one\n").unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", ".claude/settings.json", "README.md"],
        &["commit", "-qm", "the repo ships its own .claude"],
    ] {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=example",
                "-c",
                "user.email=example@example.com",
            ])
            .arg("-C")
            .arg(&tree)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    fs::write(tree.join("README.md"), "one\ntwo\n").unwrap();
    fs::create_dir_all(tree.join(".skein")).unwrap();
    fs::write(tree.join(".skein/journal.md"), "did x / next y\n").unwrap();
    // The store's own directory, which `ensure_store` makes in every store.
    fs::create_dir_all(fleet.store().join("skein")).unwrap();
    // The box's instruction file as an older kit left it, with skein's block in it: the guide
    // refresh takes the block out only once it has found the box's store (SKEIN-1615).
    fs::create_dir_all(fleet.dir.join("home/.claude")).unwrap();
    fs::write(fleet.dir.join("home/.claude/CLAUDE.md"), OLD_GUIDE).unwrap();
    tree
}

/// Every file and link under `dir` except `.git/` (a `git diff` refreshes the index, which is not a
/// write anybody could mind), as path → contents or link target.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_path_buf();
            if rel == Path::new(".git") {
                continue;
            }
            if p.is_symlink() {
                out.insert(rel, format!("-> {}", fs::read_link(&p).unwrap().display()));
            } else if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(rel, String::from_utf8_lossy(&fs::read(&p).unwrap()).into());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Every script skein ships into a box that finds the store, run inside the box as the hooks, the
/// kit and the attach shell run them: the ten probes, the mailbox, the bootstrap, and — each by the
/// production string that runs it — the tracker's refresh, the attach shell's guide refresh and the
/// shared-home import. `$7` is `kit` to
/// run the kit first, the way `fleet::provision_script` runs it, with `$8` as its `$SKEIN_STORE`;
/// every other script runs with none. Each line of output is `<script> <exit>`; the stderr of the
/// three that speak is kept in `$HOME/said`.
const HOPS: &str = r#"
tree="$1"; probe="$2"; home="$3"; guide="$4"; import="$5"; refresh="$6"; kit="$7"; store="$8"
export HOME="$home" SKEIN_BOX=web-main SANDBOX_VM_ID=skein-fleet CLAUDE_PROJECT_DIR="$tree"
# The sandbox's own, which skein does not let into a box (`place::INHERITED_ENV`); left set,
# the tracker's scripts would take it for the project.
unset SKEIN_STORE SKEIN_TMUX_SOCK SKEIN_STATE WORKSPACE_DIR SKEIN_BRANCH SKEIN_BOX_AGENT
mkdir -p "$HOME/.tmp"
printf '%s\n%s\n' '{"type":"user","message":{"role":"user","content":"hi"}}' \
  '{"type":"assistant","message":{"usage":{"input_tokens":9,"output_tokens":3},"content":[{"type":"text","text":"done"}]}}' \
  > "$HOME/transcript.jsonl"
printf 'something of mine\n' > "$HOME/imported-thing.md"
cd "$tree" || exit 1
if [ "$kit" = kit ]; then
  SKEIN_STARTUP_MARKERS="$HOME/.tmp" SKEIN_PROVISION=1 WORKSPACE_DIR="$tree" SKEIN_STORE="$store" \
    SKEIN_BOX_AGENT=claude bash "$(dirname "$(dirname "$probe")")/skein-startup.sh" </dev/null >"$HOME/kit.out" 2>&1
  echo "kit $?"
  # The kit records the store it was given, as the launcher does; taken away, so the scripts below
  # have only the link, the fallback this run is for.
  rm -f "$tree/.git/skein-store"
  own="^(bash|timeout -k [0-9]+ [0-9]+ bash) $(dirname "$probe")/[^ ]*sync-install\.sh"
  for _ in 1 2 3 4 5 6 7 8 9 10; do pgrep -f "$own" >/dev/null || break; sleep 1; done
fi
run() { name="$1"; input="$2"; shift 2; printf '%s' "$input" | bash "$probe/$name" "$@" >/dev/null 2>>"$HOME/said"; echo "$name $?"; }
run box-status.sh '' working
run box-session.sh '{"last_assistant_message":"the turn ended"}' stop
run box-diff.sh ''
run box-journal.sh ''
run box-task.sh '{"tool_input":{"todos":[{"status":"in_progress","activeForm":"Reading"}]}}'
run box-token-usage.sh "{\"transcript_path\":\"$HOME/transcript.jsonl\"}"
run mailbox.sh '' send --to somebody --body 'a note'
run sandbox-bootstrap.sh "{\"cwd\":\"$tree\"}"
bash -c "$refresh" >/dev/null 2>>"$HOME/said"; echo "refresh $?"
bash -c "$guide" >/dev/null 2>>"$HOME/said"; echo "guide $?"
bash -c "$import" >/dev/null 2>>"$HOME/said"; echo "import $?"
"#;

/// What the shared-home import leaves beside the store it found, relative to that store.
const IMPORTED: &str = "../shared-home/imported-thing.md";

/// The files in `store` that were not in it `before`, and every one that changed.
fn new_in_store(store: &Path, before: &BTreeMap<PathBuf, String>) -> Vec<String> {
    snapshot(store)
        .into_iter()
        .filter(|(path, body)| before.get(path) != Some(body))
        .map(|(path, _)| path.display().to_string())
        .collect()
}

/// **The scripts wrote nothing into the store but the mail the box was told to send** (SKEIN-1083):
/// `mailbox/`'s lock and one message.
fn assert_only_mail_is_new(store: &Path, before: &BTreeMap<PathBuf, String>, said: &str) {
    let new = new_in_store(store, before);
    let mail: Vec<_> = (new.iter())
        .filter(|f| f.starts_with("mailbox/") && f.ends_with(".json"))
        .collect();
    assert_eq!(mail.len(), 1, "the mailbox sent nothing: {new:?}\n{said}");
    let other: Vec<_> = (new.iter())
        .filter(|f| !mail.contains(f) && *f != "mailbox/.lock")
        .collect();
    assert!(
        other.is_empty(),
        "a script wrote a record into the repo's store: {other:?}\n{said}"
    );
    // By directory too: one made and left empty is somewhere a script means to write.
    for kind in [
        "status",
        "sessions",
        "tasks",
        "hook-log",
        "diffs",
        "journals",
        "telemetry",
        "handoffs",
        "skein/boot",
        "skein/imports",
    ] {
        assert!(!store.join(kind).exists(), "{kind}/ was made in the store");
    }
}

/// What the probes and the bootstrap leave in the box's own reports instead, once they have found
/// the store: the turn state, last words and task (SKEIN-1896), and the heartbeat, the diff badge,
/// the journal and the registry entry (SKEIN-1948), the boot report (SKEIN-1954), and the whole
/// journal, the token counts and when the turn started (SKEIN-1083).
const REPORTS: [&str; 11] = [
    "turn.json",
    "session.json",
    "task.json",
    "hook-log.jsonl",
    "diff.json",
    "journal.md",
    "journal.whole.md",
    "telemetry.jsonl",
    "turn.started",
    "registry.json",
    "boot.json",
];

/// `web-main`'s own reports, under the fleet root.
fn reports(fleet: &Fleet) -> PathBuf {
    fleet.fleet_root.join(".skein/reports/web-main")
}

/// Run [`HOPS`] in a box of `web-main` born `born`, the workspace a mount when `workspace`.
/// Returns what the box said: the lines of [`HOPS`], then `--- said ---` and every script's stderr.
fn run_hops(fleet: &Fleet, born: Born, workspace: bool, kit: bool) -> Option<String> {
    if !bwrap_works() {
        skip(
            "bwrap cannot create a user namespace here, so where a box's scripts find its store \
             was NOT exercised",
        );
        return None;
    }
    if !common::have("jq") || !common::have("git") || !common::have("tmux") {
        skip(
            "no jq, git or tmux here, and the scripts under test need all three, so where a box's \
             scripts find its store was NOT exercised",
        );
        return None;
    }
    let probe = install(fleet);
    let tree = fleet.fleet_root.join("web-main/tree");
    let home = fleet.dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let guide = skein::probes::start_invocations_under(&fleet.fleet_root.to_string_lossy())
        .into_iter()
        .find(|(what, _)| *what == "the attach shell's guide refresh")
        .expect("the attach shell no longer refreshes the guide")
        .1;
    let import = skein::sharedhome::import_script(&["imported-thing.md".to_string()]);
    let refresh = skein::probes::start_invocations_under(&fleet.fleet_root.to_string_lossy())
        .into_iter()
        .find(|(what, _)| *what == "the tracker's refresh")
        .expect("the tracker no longer refreshes from a box")
        .1;
    let mounts = if workspace {
        vec![fleet.repos.clone()]
    } else {
        vec![]
    };
    let out = fleet.in_box_mounting(
        born,
        &mounts,
        "s=\"$1\"; shift; exec bash -c \"$s\" hops \"$@\"",
        &[
            HOPS.to_string(),
            tree.to_string_lossy().into_owned(),
            probe,
            home.to_string_lossy().into_owned(),
            guide,
            import,
            refresh,
            if kit { "kit" } else { "" }.to_string(),
            fleet.store().to_string_lossy().into_owned(),
        ],
    );
    let said = fs::read_to_string(home.join("said")).unwrap_or_default();
    Some(format!(
        "{}--- said ---\n{said}",
        String::from_utf8_lossy(&out)
    ))
}

/// **A box whose repo tracks `.claude/` and has no `.claude/skein` link writes nothing into its
/// checkout, and reports into its store when its start recorded it** (SKEIN-1174).
///
/// Two starts of the same checkout, before the kit has linked anything:
/// - from a launcher that was handed the box's store ([`Born::Covered`]): it records the store in
///   the checkout's git directory, and every script finds it there — each leaves its signal in the
///   box's reports, the store gains the mail the box sent and nothing else (SKEIN-1083), and the
///   checkout is exactly as it was;
/// - from one that was not ([`Born::Unmatched`]): nothing says where the store is, so every script
///   refuses — the checkout is exactly as it was, the store holds none of this box's signals, and
///   the bootstrap and the mailbox say why.
///
/// **What would make this fail**:
/// - one script given back its own inline hop (`store="$root/.claude"; if [ -L "$store/skein" ] …;
///   [ -d "$store" ]`): with no link it takes the checkout's `.claude`, and writes there (the
///   checkout changed, in both starts);
/// - `fleet::boxstart::record_store` recording nothing, or box-self.sh no longer reading it: the
///   first start's scripts find no store and write nothing (a signal is missing);
/// - any script writing a record into the store: it is named as new there;
/// - box-self.sh falling back to the checkout's `.claude` instead of refusing: the second start
///   writes into the checkout;
#[test]
fn a_box_whose_repo_tracks_claude_never_reports_into_its_checkout() {
    for born in [Born::Covered, Born::Unmatched] {
        let fleet = Fleet::make("storeone-tracked");
        let tree = tracked_checkout(&fleet);
        let before = snapshot(&tree);
        let store_before = snapshot(&fleet.store());
        let Some(said) = run_hops(&fleet, born, false, false) else {
            return;
        };
        assert_eq!(
            snapshot(&tree),
            before,
            "a script wrote into the checkout ({born:?}):\n{said}"
        );
        let store = fleet.store();
        if born == Born::Covered {
            assert_eq!(
                fs::read_to_string(tree.join(".git/skein-store")).ok(),
                Some(format!("{}\n", store.display())),
                "the start did not record the store"
            );
            assert!(
                store.join(IMPORTED).exists(),
                "{IMPORTED} is not beside the store the start recorded:\n{said}"
            );
            assert_only_mail_is_new(&store, &store_before, &said);
            for rel in REPORTS {
                assert!(
                    reports(&fleet).join(rel).exists(),
                    "{rel} is not in the box's own reports:\n{said}"
                );
            }
            assert_eq!(
                fs::read_link(fleet.dir.join("home/shared")).ok(),
                Some(store.parent().unwrap().join("shared-home")),
                "$HOME/shared is not the store's shared home, beside its .claude:\n{said}"
            );
            assert!(
                fs::read_to_string(fleet.dir.join("home/.claude/CLAUDE.md"))
                    .ok()
                    .as_deref()
                    == Some("# mine\n"),
                "the guide refresh found no store:\n{said}"
            );
            assert!(
                !said.contains("could not be found"),
                "a script said it found no store:\n{said}"
            );
        } else {
            assert!(
                !tree.join(".git/skein-store").exists(),
                "a launcher with no store recorded one"
            );
            let store_after = snapshot(&store);
            let new: Vec<_> = store_after
                .keys()
                .filter(|k| !store_before.contains_key(*k))
                .collect();
            assert!(
                new.is_empty(),
                "a script with no record and no link found a store anyway: {new:?}\n{said}"
            );
            for rel in REPORTS {
                assert!(
                    !reports(&fleet).join(rel).exists(),
                    "a script with no store reported {rel} anyway:\n{said}"
                );
            }
            assert!(
                !fleet.dir.join("home/shared").is_symlink(),
                "$HOME/shared was linked with no store found:\n{said}"
            );
            for who in ["[skein-bootstrap]", "[skein-mailbox]"] {
                assert!(
                    said.lines()
                        .any(|l| l.starts_with(who) && l.contains("could not be found")),
                    "{who} did not say it found no store:\n{said}"
                );
            }
        }
    }
}

/// **Every script finds the store the kit linked** — the kit, the ten probes, the mailbox, the
/// bootstrap, the tracker's refresh, the guide refresh and the shared-home import, on one checkout.
///
/// The workshop box restarting from a launcher that recorded nothing ([`Born::WorkshopUnmatched`]),
/// so the kit, given the store as provisioning gives it, links `.claude/skein`, and every other
/// script has only that link to go on (the record the kit also writes is taken away).
///
/// Every script's signal lands in the box's reports once it has found the store the link names, the
/// store gains the mail the box sent and nothing else (SKEIN-1083), and the checkout gains exactly what the
/// kit puts there: the link and the local settings file.
///
/// **What would make this fail**:
/// - box-self.sh reading the link's target itself rather than its parent, or resolving it anywhere
///   but where the kit pointed it: the scripts miss the store (a signal is missing);
/// - the kit's discovery and box-self.sh parting ways — say the kit linking a store the scripts
///   then refuse because it sits in the checkout: the same.
#[test]
fn every_script_reports_into_the_store_the_kit_linked() {
    let fleet = Fleet::make("storeone-agree");
    let tree = tracked_checkout(&fleet);
    let before = snapshot(&tree);
    let store_before = snapshot(&fleet.store());
    let Some(said) = run_hops(&fleet, Born::WorkshopUnmatched, true, true) else {
        return;
    };
    assert!(said.starts_with("kit 0\n"), "the kit failed:\n{said}");
    let linked = fs::read_link(tree.join(".claude/skein"))
        .unwrap_or_else(|_| panic!("the kit did not link .claude/skein:\n{said}"));
    let store = linked.parent().unwrap().to_path_buf();
    assert_eq!(store, fleet.store(), "the kit linked another store");
    assert!(
        store.join(IMPORTED).exists(),
        "{IMPORTED} is not beside the store the kit linked:\n{said}"
    );
    assert_only_mail_is_new(&store, &store_before, &said);
    for rel in REPORTS {
        assert!(
            reports(&fleet).join(rel).exists(),
            "{rel} is not in the box's own reports:\n{said}"
        );
    }
    assert!(
        fs::read_to_string(fleet.dir.join("home/.claude/CLAUDE.md"))
            .ok()
            .as_deref()
            == Some("# mine\n"),
        "the guide refresh did not find the kit's store:\n{said}"
    );
    let boot: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(reports(&fleet).join("boot.json")).unwrap())
            .unwrap();
    assert_eq!(boot["claude_link"], "merged", "{boot}");
    // The hook revision the start recorded is the one skein installed in its read-only plugin, not
    // anything out of the store (SKEIN-1954).
    let installed = fs::read_to_string(
        fleet
            .fleet_root
            .join(".skein/plugin-turn-state/probe/probe-revision"),
    )
    .unwrap();
    assert_eq!(
        boot["probe_revision"].as_str(),
        Some(installed.trim()),
        "{boot}"
    );
    let after = snapshot(&tree);
    let gained: Vec<String> = after
        .keys()
        .filter(|k| !before.contains_key(*k))
        .map(|k| k.display().to_string())
        .collect();
    assert_eq!(
        gained,
        [".claude/settings.local.json", ".claude/skein"],
        "the checkout gained something other than what the kit puts there:\n{said}"
    );
}

/// **A kit that cannot say which box it is writes no boot report**, as no probe files a signal
/// under the sandbox's name: box-self.sh's rule, which the kit alone of every script did not apply
/// (it ran on from `SKEIN_BOX` to `SANDBOX_VM_ID` whatever sandbox it was in).
///
/// A shared sandbox — the launcher is installed in the fixture fleet — and a start with no
/// `SKEIN_BOX`, from a launcher that recorded the store, so the store is found and the only thing
/// between the kit and a boot report is the name.
///
/// **What would make this fail**: the kit's old chain put back (`SKEIN_BOX`, else
/// `SANDBOX_VM_ID`): it writes a boot report for `skein-fleet`, a box that does not exist.
#[test]
fn a_kit_that_cannot_name_its_box_reports_under_no_name() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so what the kit does without a box name \
             was NOT exercised",
        );
    }
    if !common::have("jq") || !common::have("git") || !common::have("tmux") {
        return skip(
            "no jq, git or tmux here, and the kit needs all three, so what it does without a box \
             name was NOT exercised",
        );
    }
    let fleet = Fleet::make("storeone-noname");
    let probe = install(&fleet);
    let tree = tracked_checkout(&fleet);
    let home = fleet.dir.join("home");
    let start = r#"
tree="$1"; home="$2"; kit="$3"
unset SKEIN_STORE SKEIN_BOX
export HOME="$home" SANDBOX_VM_ID=skein-fleet; mkdir -p "$HOME/.tmp"
SKEIN_STARTUP_MARKERS="$HOME/.tmp" SKEIN_PROVISION=1 WORKSPACE_DIR="$tree" \
  bash "$kit" </dev/null >"$HOME/kit.out" 2>&1
echo "kit $?"; cat "$HOME/kit.out"
own="^(bash|timeout -k [0-9]+ [0-9]+ bash) $(dirname "$kit")/[^ ]*sync-install\.sh"
for _ in 1 2 3 4 5 6 7 8 9 10; do pgrep -f "$own" >/dev/null || break; sleep 1; done
"#;
    let kit = Path::new(&probe)
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("skein-startup.sh");
    let said = fleet.in_box(
        Born::Workshop,
        start,
        &[
            tree.to_string_lossy().into_owned(),
            home.to_string_lossy().into_owned(),
            kit.to_string_lossy().into_owned(),
        ],
    );
    let said = String::from_utf8_lossy(&said).into_owned();
    assert!(
        fs::read_link(tree.join(".claude/skein")).ok() == Some(fleet.store().join("skein")),
        "the kit did not find the store the start recorded, so the name was never the \
         question:\n{said}"
    );
    // Wherever a boot report could go: the reports of every box (SKEIN-1954), and the store's old
    // `skein/boot/`.
    let reports: Vec<String> = fs::read_dir(fleet.fleet_root.join(".skein/reports"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("boot.json"))
        .chain(
            fs::read_dir(fleet.store().join("skein/boot"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path()),
        )
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .collect();
    assert!(
        reports.is_empty(),
        "a kit with no box name wrote a boot report under some name: {reports:?}\n{said}"
    );
}

/// **A covered box reaches its repo's store at `store/data` and its shared home beside it, and
/// writes its memory, mailbox and `~/shared` there** — SKEIN-1330, measured in the namespace the
/// launcher's own blocks build rather than read from its arguments.
///
/// This test also held the launcher's binds of the files a store's `shared-paths.txt` named. That
/// list is gone (SKEIN-1619), and `fleet_launch` runs the whole launcher against a store that still
/// holds one.
///
/// What would make this fail: the launcher's shared-home bind not knowing `store/data` (`shared`
/// fails); the store not bound back over the cover (`memory` and `mail` fail); another repo's store
/// left uncovered (`other seen`).
#[test]
fn a_covered_box_writes_its_store_at_data_and_its_shared_home_beside_it() {
    if !bwrap_works() {
        return skip("bwrap cannot make a namespace here");
    }
    let fleet = Fleet::make("storedata");
    let store = fleet.store();
    let shared = store.parent().unwrap().join("shared-home");
    fs::create_dir_all(store.join("mailbox")).unwrap();

    let probe = r#"
st="$1"; sh="$2"; other="$3"
printf 'm\n' > "$st/memory/new.md" && echo "memory written"
printf '{}\n' > "$st/mailbox/1.json" && echo "mail written"
printf 's\n' > "$sh/new.md" && echo "shared written"
cat "$other/memory/theirs.md" >/dev/null 2>&1 && echo "other seen" || echo "other hidden"
"#;
    let out = fleet.in_box(
        Born::Covered,
        probe,
        &[
            store.to_string_lossy().into_owned(),
            shared.to_string_lossy().into_owned(),
            fleet
                .repos
                .join("other/store/data")
                .to_string_lossy()
                .into_owned(),
        ],
    );
    let said = String::from_utf8_lossy(&out).into_owned();
    for line in [
        "memory written",
        "mail written",
        "shared written",
        "other hidden",
    ] {
        assert!(
            said.lines().any(|l| l == line),
            "expected {line:?}:\n{said}"
        );
    }
    assert!(store.join("memory/new.md").is_file() && store.join("mailbox/1.json").is_file());
    assert!(shared.join("new.md").is_file());
}
