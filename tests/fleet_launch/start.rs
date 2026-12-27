//! `start_box` leaves a box that is actually usable, and a server restart repairs a fleet that
//! predates it.

use super::*;

/// What the fixture writes into the sandbox's own work-tracker stamps, so that a copy of one inside a
/// box is told apart from a stamp the box wrote itself under the same name.
const SEEDED_STAMP: &str = "skein-test: the sandbox's stamp, not this box's";

/// What the fixture writes into every file of the sandbox's own Claude Code state, so that a copy of
/// one inside a box is found by content wherever it landed (SKEIN-1235).
const PRIVILEGED: &str = "skein-test: the privileged box's own, not skein's";

/// The account the sandbox's login belongs to, in its `~/.claude.json`: the one key of that file a
/// new box is meant to get.
const ACCOUNT: &str = "skein-test-account@example.invalid";

/// The whole of `start_box`, rather than its pieces called in the right order by hand.
///
/// The test above assembles the launch itself — install, clone, session — and that is precisely why
/// it kept passing while every real launch failed. Each bug lived in the *seams*: the placement
/// recorded an empty HOME, so provisioning resolved `$HOME/shared` to `/shared`; no launch spec was
/// written, so the box stayed on the clone's default branch; the fleet root was never created. None
/// of it is visible unless the entry point itself is the thing under test.
#[test]
fn start_box_leaves_a_box_that_is_actually_usable() {
    let _env = env_lock();
    // **The real crossing is this suite's subject**, so it says so rather than being refused:
    // `Place::spawning` turns a fleet-scope command into a panic in a test process that has
    // installed no stand-in (SKEIN-530), and a stand-in here would delete what the module note
    // above promises — a real clone, a real bwrap namespace, a real tmux server, real `nsenter`
    // re-entry. What keeps all of that inside the fixture is the `$SKEIN_FLEET_ROOT` these tests
    // pin at their own scratch tree.
    let _real = skein::place::seam::real_crossings();
    // **`python3` is new in this guard and was always needed here** (SKEIN-957). The launcher's
    // whole credential leg is python — `login_life`, `merge_login`, and now the onboarding flag
    // asserted below — so on a machine without it a box is seeded with a copy and none of the
    // judgement, which is a different thing from what this test says it starts.
    if !bwrap_works() || !have("tmux") || !have("git") || !have("python3") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux/git/python3, so it cannot \
             host a box",
        );
    }
    let root = scratch_named("start");
    let remote = write_remote(&root);
    let name = "demo-smoke";

    // Bound after `root`, so every name stops pointing into the scratch tree before the tree is
    // removed — `$HOME` below included, which the `set_var` on this test's last line put back only
    // when the test passed.
    let mut pins = env_pins();
    // And the warden, at an address where nothing listens: a box teardown reports the destroy
    // into the host audit log, and `warden_client` refuses a test process that has not said
    // which warden to ask rather than letting it reach the owner's (SKEIN-762).
    pins.set("SKEIN_WARDEN", "127.0.0.1:1");
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        // And docker: the stop and destroy below send `docker rm -f` to whatever carries this
        // box's label, which on this machine is the owner's daemon (SKEIN-1408).
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        // And skein's own cgroup paths where nothing is (SKEIN-1840): `util::cgroup_root` refuses
        // an unpinned test. The launcher's cgroup is box-session.sh's, which this does not move.
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    // Stand in for the SANDBOX's home. Without this the crossing carries this machine's real
    // $HOME, and the launcher would seed a box from — and reconcile credentials back into — the
    // developer's own ~/.claude. A test must not be able to touch that; the first run of this test
    // read a real credential file, which is exactly how it was caught.
    let sandbox_home = root.join("sandbox-home");
    fs::create_dir_all(sandbox_home.join(".claude")).unwrap();
    // Shaped like the real thing, because the sync now reads it rather than moving it about: it
    // tells a login from a husk with its tokens blanked, and it carries only the login across. A
    // placeholder like `{"tok":"…"}` passed straight through the old copy and would say nothing
    // about either. The `mcpOAuth` block is what the sandbox must KEEP when a box's login arrives —
    // those grants are per-repo, and copying the file whole used to discard the receiver's.
    fs::write(
        sandbox_home.join(".claude/.credentials.json"),
        br#"{"claudeAiOauth":{"accessToken":"SEEDED","refreshToken":"r"},"mcpOAuth":{"sync|sandbox":{"accessToken":"GRANT-SHARED"}}}"#,
    )
    .unwrap();
    // The sandbox's own work-tracker stamps, as a real one has them: one for the very tree path this
    // box is about to get, which is how a box reusing an old box's name was told "already set up"
    // (SKEIN-1234), and one for a tree path nothing here uses. Carrying `SEEDED_STAMP` so that a copy
    // can be told from a stamp the box's own `sync-install.sh` writes under the same name.
    let sandbox_state = sandbox_home.join(".local/state/skein");
    fs::create_dir_all(&sandbox_state).unwrap();
    let own_slug =
        format!("{}/tree", box_root(&skein::util::Name::new(name).unwrap())).replace('/', "-");
    let seeded_stamps = [
        format!("sync-{own_slug}.done"),
        "sync-skein-test-other-tree.done".to_string(),
    ];
    for stamp in &seeded_stamps {
        fs::write(sandbox_state.join(stamp), SEEDED_STAMP).unwrap();
    }
    // The privileged box's own Claude Code state, as a real sandbox home has it (SKEIN-1235): its
    // prompt history, its auto-memory and a conversation for the very tree path this box is about to
    // get, skein's sync-plugin marker and Claude Code's record of the plugin, its own settings and
    // personal instructions, and a `.claude.json` of its own. Every file carries `PRIVILEGED`, so a
    // copy of any of them anywhere in the new box's Claude Code home is found by content, whatever
    // it is called there. The one key a new box should get from them, the login's account, does not.
    let privileged_claude = [
        "history.jsonl".to_string(),
        format!("projects/{own_slug}/memory/MEMORY.md"),
        format!("projects/{own_slug}/a-conversation.jsonl"),
        "skein-sync-plugin.done".to_string(),
        "plugins/installed_plugins.json".to_string(),
        "settings.json".to_string(),
        "CLAUDE.md".to_string(),
    ];
    for rel in &privileged_claude {
        let at = sandbox_home.join(".claude").join(rel);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let body = match rel.as_str() {
            "plugins/installed_plugins.json" => {
                format!(r#"{{"plugins":{{"sync@sync":"{PRIVILEGED}"}}}}"#)
            }
            "settings.json" => format!(r#"{{"model":"{PRIVILEGED}"}}"#),
            _ => PRIVILEGED.to_string(),
        };
        fs::write(&at, body).unwrap();
    }
    fs::write(
        sandbox_home.join(".claude.json"),
        format!(
            r#"{{"oauthAccount":{{"emailAddress":"{ACCOUNT}"}},"userID":"{PRIVILEGED}","projects":{{"/elsewhere":{{"lastSessionId":"{PRIVILEGED}"}}}}}}"#
        ),
    )
    .unwrap();
    pins.set("HOME", &sandbox_home);

    let store = root.join("store");
    fs::create_dir_all(&store).unwrap();
    ensure_store(&store).expect("seed the store");
    ensure_probe_in(&store).expect("seed the store's scripts");
    let repo = Repo {
        id: "demo".into(),
        source: remote.clone(),
        store: store.to_string_lossy().into_owned(),
        plane_project: String::new(),
        sync_connection: String::new(),
        ..Default::default()
    };
    save_repos(std::slice::from_ref(&repo)).expect("register the repo");
    let mut config = load_config();
    config.fleet_sandbox = FLEET.into();
    save_config(&config).expect("turn the fleet on");

    // ---- the gate, warmed before the act, so the act has something wrong to settle ----
    // Read once here and once after each of the three acts below, with no `forget_fleet_liveness()`
    // in between. That is the whole test: the gate serves its last good answer while it refreshes
    // behind the caller, so the only thing that can make the second read agree with the fleet is the
    // act having invalidated it. This is also the only place the check can live — `cfg!(test)` is
    // false for the library these tests link, so the gate is real here and disabled in unit tests.
    assert_eq!(
        fleet_liveness().get(name).copied(),
        None,
        "nothing is placed under this name yet, so the warm answer must not mention it"
    );
    // The disk gate too, which `BoxLifecycle::Start` declares beside liveness (SKEIN-1887). Its
    // answer is remembered for five minutes, so without the settle the read below is this one again.
    assert!(
        !skein::fleet::fleet_disk_usage().contains_key(name),
        "nothing is placed under this name yet, so the warm disk answer must not charge it"
    );

    plant_claude_rollout();
    start_box(
        &skein::util::Name::new(name).unwrap(),
        &repo,
        "feat/smoke",
        "exec sleep 300",
        skein::place::Purpose::Manual,
    )
    .expect("start the box");

    // Remove `start_box`'s settle and this reads back the map from before the launch — no entry at
    // all for a box that is up and whose row the person who pressed the button is looking at.
    assert_eq!(
        fleet_liveness().get(name).copied(),
        Some(true),
        "starting a box must settle the liveness gate, or the board serves the pre-start picture"
    );
    // Drop `BoxDisk` from `BoxLifecycle::Start`'s declaration and this reads back the warm map
    // above: no figure at all for a box whose tree was just cloned onto the shared disk. `start_box`
    // settles the declaration through `fleet::performing`, so the list is what this exercises.
    assert!(
        skein::fleet::fleet_disk_usage().contains_key(name),
        "starting a box must settle the disk gate, which `BoxLifecycle::Start` declares, or the \
         new box has no disk figure for five minutes"
    );

    // The placement must carry a real HOME: `Place::wrap` exports it, and an empty one sends every
    // `$HOME/…` path in provisioning to the filesystem root.
    let placed = shared_record(name).expect("the box is placed");
    assert!(
        placed.home.starts_with('/') && placed.home.len() > 1,
        "a placement with no HOME makes every box command write to /: {:?}",
        placed.home
    );

    starts_as_recorded(name);

    // And which isolation it got. The whole chain, in one assertion, because every link is silent
    // on its own: `install_launcher` stamps the script it installs, the script reports the stamp it
    // was given, and `start_box` records what was reported. Break any of them and a box that IS
    // covered reads as uncovered forever — a restart that never clears the thing asking for it.
    //
    // A box keeps the mount namespace it was born with, so this is the only moment the answer
    // exists; there is nothing on the host to check it against afterwards, which is the whole
    // reason the value has to travel with the box.
    assert_eq!(
        placed.launcher,
        skein::fleet::launcher_revision(),
        "the box that this launcher just started does not know which launcher started it"
    );

    // And what bounds it. The value depends on the machine — a scratch fleet with no cgroup
    // delegation reports `uncapped no-cgroup-delegation` and that is the honest answer — so what is
    // asserted is that the box **said something**, which is the whole of the defect: a box that
    // reported nothing is a box whose ceiling is unknowable, and it used to look exactly like a
    // bounded one. And that what was recorded is what the launcher left in the box's host state,
    // the one copy a covered box cannot rewrite, now that no `SKEIN_LIMITS` line carries it
    // (SKEIN-1518, slice 5).
    assert!(
        !placed.ceiling.is_empty(),
        "the box did not say what bounds its memory, so an uncapped one is invisible again"
    );
    assert_eq!(
        placed.ceiling,
        fs::read_to_string(format!(
            "{}/limits.state",
            box_state(&skein::util::Name::new(name).unwrap())
        ))
        .unwrap_or_default()
        .trim(),
        "the record's ceiling is not the one the launcher left in the box's host state"
    );
    assert!(
        skein::fleet::is_capped(&placed.ceiling) || placed.ceiling.starts_with("uncapped "),
        "the ceiling state is neither capped nor a named reason: {:?}",
        placed.ceiling
    );

    // The launch spec is how the box, and skein, learn which branch this box is for. Asserting on
    // the checkout alone proves nothing: `clone_script` checks the branch out itself, so that stays
    // green with no spec at all — while the box's own restart falls back to the clone's default and
    // the board reports the wrong branch.
    let tree = format!("{}/tree", box_root(&skein::util::Name::new(name).unwrap()));
    assert_eq!(
        sh(&format!("git -C {tree} rev-parse --abbrev-ref HEAD")),
        "feat/smoke",
        "the box is on its own branch, not the clone's default"
    );
    assert_eq!(
        branch_of(name).as_deref(),
        Some("feat/smoke"),
        "skein must be able to read the box's branch back from its launch spec"
    );

    // Provisioning ran *inside* the box: its shared home resolves under the store, not under /.
    let boxed = place_of(&skein::util::Name::new(name).unwrap()).expect("placed");
    let link = boxed
        .exec("readlink \"$HOME/shared\" || true", Duration::from_secs(30))
        .expect("read the shared-home link");
    assert!(
        link.trim().starts_with(store.to_str().unwrap()),
        "shared home must point into the mounted store, got {link:?}"
    );

    // ---- and it starts with an empty `~/.local/state` of its own, not the sandbox's (SKEIN-1234) --
    // Asked from INSIDE the box, because that is what `sync-install.sh` reads: the sandbox's
    // `~/.local` is the overlay's lower layer, so the stamps planted above would show through if
    // the private bind were missing, as well as if the launcher copied them. What fails it: putting
    // `.local/state` back in `fleet::boxstart::SEED_PATHS`, or dropping the bind of the box's own `~/.local/state`.
    // The credential assertion further down is the presence half: the seed loop did run for this
    // box, it just no longer carries the state.
    for stamp in &seeded_stamps {
        assert!(
            sandbox_state.join(stamp).is_file(),
            "the fixture's sandbox stamp {stamp} is gone, so its absence in the box proves nothing"
        );
        let inside = boxed
            .exec(
                &format!("cat \"$HOME/.local/state/skein/{stamp}\" 2>/dev/null || echo absent"),
                Duration::from_secs(30),
            )
            .expect("read the box's own state");
        assert!(
            !inside.contains(SEEDED_STAMP),
            "a new box started with the sandbox's work-tracker stamp {stamp}, so sync-install.sh \
             treats it as already set up and never gives it its gateway URL: {inside:?}"
        );
    }
    let state = boxed
        .exec(
            "d=\"$HOME/.local/state\"; [ -d \"$d\" ] && touch \"$d/.skein-test-probe\" \
             && rm \"$d/.skein-test-probe\" && echo writable || echo unwritable",
            Duration::from_secs(30),
        )
        .expect("probe the box's own state directory");
    assert_eq!(
        state.trim(),
        "writable",
        "a new box has no writable ~/.local/state, so sync-install.sh cannot record its own setup"
    );

    // And the store is reachable from the checkout, which is what makes hooks and the probe work:
    // through `.claude/skein`, in the directory of the box's own that `.claude` is (SKEIN-1053).
    let claude = boxed
        .exec(
            &format!("readlink -f {tree}/.claude/skein || true"),
            Duration::from_secs(30),
        )
        .expect("resolve .claude");
    assert!(
        claude.trim().starts_with(store.to_str().unwrap()),
        "the box's .claude/skein must resolve into the store, got {claude:?}"
    );
    // The file only the kit writes, and the one a box with a `.claude` directory reads its status
    // line from (SKEIN-1220). Present after the first start, or the relaunch half below asserts a
    // file that was never there to come back.
    let local_settings = PathBuf::from(format!("{tree}/.claude/settings.local.json"));
    assert!(
        local_settings.is_file(),
        "the first start's kit wrote no {}, so the relaunch assertion below would be about nothing",
        local_settings.display()
    );
    let first_start = start_id_of(name);
    assert!(
        !first_start.is_empty(),
        "the launcher wrote no start id on the first start"
    );
    // ---- and its Claude Code runs without the built-in telemetry plugin (SKEIN-1225) ----
    // The repo registered above never allowed it, which is every repo's default, so the box's own
    // user settings turn `telemetry@builtin` off. What fails it: `session_script` passing `1` for
    // a repo that never said so, or the launcher's telemetry-plugin block not writing the key.
    assert_eq!(
        telemetry_plugin_in(name),
        Some(serde_json::Value::Bool(false)),
        "a new box's Claude Code would run its telemetry plugin although the fleet never allowed it"
    );
    // ---- and takes a message from another box without asking anyone first ----
    // What fails it: `fleet::boxstart::accept_peers` not writing the key.
    assert_eq!(
        peer_messages_in(name),
        Some(serde_json::json!("accept")),
        "a new box holds another box's message for an approval nobody is there to give"
    );

    // ---- the sandbox cycles: the tree survives, the session does not ----
    // Measured against a real sandbox, not imagined: after sbx restarted skein-fleet, the box's
    // checkout, private HOME and cgroup ceiling were all intact and its tmux server was gone. Every
    // such box was then unreachable, and what a user saw first was an nsenter error about a pid.
    let before = shared_record(name).unwrap().ns_pid;
    let place = sandbox_itself(FLEET);
    // A re-login inside the box, made just before the session dies. It is newer than the sandbox's
    // copy and it STAYS HERE: the file a box writes is not evidence about itself, and a box that
    // could improve the fleet's copy could also poison it. See the launcher's direction rule.
    let box_cred = PathBuf::from(format!(
        "{}/home/.claude/.credentials.json",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let seeded = fs::read_to_string(&box_cred).unwrap_or_default();
    assert!(
        seeded.contains("SEEDED"),
        "a new box inherits the sandbox's login rather than asking for its own: {seeded}"
    );
    // ---- and the login is ALL it gets of the sandbox's Claude Code home (SKEIN-1235) ----
    // The sandbox's home is the privileged box's, and a new box's `~/.claude` and `~/.claude.json`
    // hold the login plus what skein writes for every box, and nothing of that box's own. What
    // fails each assertion: `.claude` back in `SEED_PATHS` fails the walk (history, memory, the
    // plugin marker, settings, all of it), and so does any one file of it seeded alone;
    // `.claude.json` back in it fails the walk on `userID` and the project entry; dropping the
    // `oauthAccount` step fails the account check; seeding `.claude/.credentials.json` whole
    // instead of merging its login fails the grant check; dropping the `mkdir` of the box's own
    // `~/.claude` fails the mode check.
    for rel in &privileged_claude {
        let planted =
            fs::read_to_string(sandbox_home.join(".claude").join(rel)).unwrap_or_default();
        assert!(
            planted.contains(PRIVILEGED),
            "the fixture's sandbox file .claude/{rel} is gone, so its absence in the box proves \
             nothing"
        );
    }
    let box_home = PathBuf::from(format!(
        "{}/home",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let mut walked = files_under(&box_home.join(".claude"));
    walked.push(box_home.join(".claude.json"));
    let copied: Vec<String> = walked
        .iter()
        .filter(|f| {
            fs::read_to_string(f)
                .map(|t| t.contains(PRIVILEGED))
                .unwrap_or(false)
        })
        .map(|f| f.display().to_string())
        .collect();
    assert!(
        copied.is_empty(),
        "a new box started with the privileged box's own Claude Code state — its history, memory, \
         plugin marker, settings or project records — in {copied:?}"
    );
    assert!(
        walked.len() > 2,
        "the box's Claude Code home holds almost nothing, so the walk above is about nothing: \
         {walked:?}"
    );
    let account = fs::read_to_string(box_home.join(".claude.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("oauthAccount").cloned());
    assert_eq!(
        account,
        Some(serde_json::json!({ "emailAddress": ACCOUNT })),
        "a new box got the login without the account it belongs to"
    );
    assert!(
        !seeded.contains("GRANT-SHARED"),
        "a new box was handed the sandbox's per-repo MCP grant along with the login: {seeded}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(box_home.join(".claude"))
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0);
    assert_eq!(
        mode, 0o700,
        "a new box's ~/.claude holds its login and is readable by others: {mode:o}"
    );
    // ---- and it is not then asked to log in anyway (SKEIN-957) ----
    // The invariant, over a box that was really started rather than over a fixture: a box skein has
    // handed a credential to must not meet Claude Code's onboarding screen, which is gated on
    // `hasCompletedOnboarding` in `~/.claude.json` and not on the credential. Derived over every
    // home under the fleet root that the launcher's own `login_life` calls a login, so a seed path
    // that acquires a credential some other way and forgets the flag fails here too. The sandbox's
    // `.claude.json` in this fixture carries no flag, which is the state that produced the bug: the
    // flag cannot have arrived by being copied down.
    let carrying = homes_carrying_a_login(&root.join("boxes"));
    assert!(
        !carrying.is_empty(),
        "no box under the fleet root carries a login, so this assertion is about nothing — the \
         launch above did not seed the credential it was given"
    );
    for home in &carrying {
        assert_eq!(
            onboarding_flag(home),
            Some(serde_json::Value::Bool(true)),
            "{} holds a working credential and would still be asked to onboard — which is the \
             login screen on every new box",
            home.display()
        );
    }
    // ---- nor then asked to trust the tree skein cloned for it (SKEIN-959) ----
    // The same invariant over a really-started box: every box under the fleet root has ITS OWN
    // tree trusted in its own `~/.claude.json`, under the exact path its session starts in. No
    // login condition here, on purpose — trust is about the tree, not the credential.
    let mut trusted_boxes = 0;
    for at in fs::read_dir(root.join("boxes"))
        .expect("the fleet root has a boxes directory after a start")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|at| at.join("home").is_dir() && at.join("tree").is_dir())
    {
        let tree = at.join("tree").display().to_string();
        assert_eq!(
            trust_of(&at.join("home"), &tree),
            Some(serde_json::Value::Bool(true)),
            "{} was started by skein and would still ask the person to trust the tree skein cloned \
             for it",
            at.display()
        );
        trusted_boxes += 1;
    }
    assert!(
        trusted_boxes > 0,
        "no box under the fleet root has a home and a tree, so the trust assertion is about nothing"
    );
    std::thread::sleep(Duration::from_millis(1100)); // mtime granularity, not a race
                                                     // A re-login, and a grant of this box's own alongside it. Both are written here because the two
                                                     // must travel differently: the login belongs to the person and goes everywhere, the grant
                                                     // belongs to this box's repository and goes nowhere.
    fs::write(
        &box_cred,
        br#"{"claudeAiOauth":{"accessToken":"RELOGIN","refreshToken":"r"},"mcpOAuth":{"sync|box":{"accessToken":"GRANT-MINE"}}}"#,
    )
    .unwrap();
    // **Asserted, not discarded.** This used to be `.ok()`, which threw the kill's result away —
    // so a `tmux kill-server` that never reached the box left it running, and the assertion below
    // then reported `Some(true)`: correct about a live box, and silent about the sweep this test
    // is for. A kill that failed has to fail here, where the message names the kill.
    place
        .exec(
            &format!(
                "tmux -S {} kill-server",
                box_sock(&skein::util::Name::new(name).unwrap())
            ),
            Duration::from_secs(30),
        )
        .expect("the kill must reach the box's tmux server");
    // And waited out on the anchor, because the kill is not synchronous — see `anchor_gone`, which
    // is where the measurement is. One act, then one read.
    anchor_gone(before);
    // The server was killed behind skein's back, which is the one thing the gate cannot know. A warm
    // gate hands back its last picture immediately and refreshes behind the caller — deliberately,
    // so the board never blanks on a slow tick — so without this the assertion reads whatever the
    // *previous* test left there. Skein invalidates at every point it changes the fleet itself; this
    // is that, for a change skein did not make.
    forget_fleet_liveness();
    assert_eq!(
        fleet_liveness().get(name).copied(),
        Some(false),
        "a killed server is a stopped box, and the sweep must see it"
    );

    // A setting that arrived after this box's last provisioning, as SKEIN-1218's default did for
    // every box on the fleet: gone from the box's own file, so only a kit run can bring it back.
    fs::remove_file(&local_settings).expect("remove the box's settings.local.json");
    // And the telemetry-plugin default taken out of the box's user settings, as it is absent from
    // every box started before SKEIN-1225: only the relaunch's own launcher run can put it back.
    forget_telemetry_plugin_in(name);
    assert_eq!(
        telemetry_plugin_in(name),
        None,
        "the relaunch half below would be about nothing"
    );
    // And somebody in the box chose to hold other boxes' messages.
    hold_peer_messages_in(name);
    ensure_box_session(&skein::util::Name::new(name).unwrap())
        .expect("restart the session from the tree");
    assert_eq!(
        fleet_liveness().get(name).copied(),
        Some(true),
        "the box is reachable again without a re-clone"
    );

    // ---- the relaunch is a start, and the kit runs for it (SKEIN-1220) ----
    // `ensure_box_session` is the path every attach and every cockpit terminal takes to bring back
    // a box whose sandbox cycled, and it used to launch without provisioning: on the live fleet,
    // not one box had a ready marker for the start it was on. What fails each assertion: dropping
    // the provisioning from `ensure_box_session` fails the first; a kit that writes its ready
    // marker under any name but the current start's fails the third.
    assert!(
        local_settings.is_file(),
        "a box relaunched by ensure_box_session did not get its kit run, so its settings.local.json \
         (skein's status line and defaults) was not written: {}",
        local_settings.display()
    );
    let second_start = start_id_of(name);
    assert_ne!(
        first_start, second_start,
        "the relaunch did not mint a new start id, so this proves nothing about a new start"
    );
    let ready = PathBuf::from(format!(
        "{}/tmp/skein-startup.ready.{second_start}",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    assert!(
        ready.exists(),
        "a box relaunched by ensure_box_session has no ready marker for the start it is on ({}), \
         so its kit never ran for it",
        ready.display()
    );
    let after = shared_record(name).unwrap().ns_pid;
    assert_ne!(
        before, after,
        "the anchor is a new process, so the placement must name it — a stale pid addresses nothing"
    );
    starts_as_recorded(name);
    // A relaunched box has the plugin off again (SKEIN-1225). What fails it: the launcher's
    // telemetry-plugin block running only for a first start, or `ensure_box_session` launching
    // through anything but the launcher.
    assert_eq!(
        telemetry_plugin_in(name),
        Some(serde_json::Value::Bool(false)),
        "a box relaunched by ensure_box_session would run Claude Code's telemetry plugin although \
         its repo never allowed it"
    );

    // And still holds messages, as whoever uses it chose. What fails it: `accept_peers` writing
    // `accept` over a value that is there.
    assert_eq!(
        peer_messages_in(name),
        Some(serde_json::json!("hold")),
        "a relaunch turned a box that holds other boxes' messages back to accepting them"
    );

    // ---- the fleet's setting allows the plugin again, at the box's next start (SKEIN-1225) ----
    // Through the settings file a person's choice is saved in, then a real relaunch. What fails
    // it: `session_script` not reading the setting, or the launcher not taking skein's value back
    // out.
    skein::config::update_config(|c| {
        c.anthropic_telemetry = true;
        Ok(())
    })
    .expect("allow the telemetry plugin for the fleet");
    place
        .exec(
            &format!(
                "tmux -S {} kill-server",
                box_sock(&skein::util::Name::new(name).unwrap())
            ),
            Duration::from_secs(30),
        )
        .expect("the kill must reach the box's tmux server");
    anchor_gone(after);
    forget_fleet_liveness();
    ensure_box_session(&skein::util::Name::new(name).unwrap())
        .expect("restart the session with the telemetry plugin allowed");
    assert_eq!(
        telemetry_plugin_in(name),
        None,
        "the fleet allowed the telemetry plugin and the relaunched box still carries skein's \
         telemetry@builtin: false"
    );

    // ---- one login, seeded down, and never written back up ----
    // The fleet's copy is what every box is seeded from, so a box that could write it could hand
    // every later box a credential of its choosing — and the expiry it would win on is a number
    // inside a file the box writes. So the flow is one-way here: the box keeps its re-login and the
    // fleet's copy is untouched, whatever the two files claim about themselves.
    let reconciled =
        fs::read_to_string(sandbox_home.join(".claude/.credentials.json")).unwrap_or_default();
    assert!(
        reconciled.contains("SEEDED") && !reconciled.contains("RELOGIN"),
        "a box wrote the copy every later box is seeded from: {reconciled}"
    );
    // Nothing else travelled either, and this half fails silently. Copying the file whole would
    // have handed the sandbox this box's per-repo grant and destroyed the sandbox's own —
    // surfacing much later as an MCP server asking to be authorised again.
    assert!(
        reconciled.contains("GRANT-SHARED"),
        "the sandbox's own MCP grant was destroyed by a login sync: {reconciled}"
    );
    assert!(
        !reconciled.contains("GRANT-MINE"),
        "one box's per-repo MCP grant escaped into the shared copy: {reconciled}"
    );
    // And the box was not handed the fleet's older copy over its own newer one either: it keeps
    // what it has. Losing a working login to a stale one is the failure this rule replaced, not
    // one it is allowed to reintroduce.
    let kept = fs::read_to_string(&box_cred).unwrap_or_default();
    assert!(
        kept.contains("RELOGIN"),
        "the box's own login was overwritten with the fleet's older one: {kept}"
    );

    // ---- the whole-box restart, and what the box cannot forge about it (SKEIN-1326) ----
    // The box is recorded as started under an older launcher and restarted through
    // `sandbox::restart_box`, the path `skein restart` and the cockpit's Restart both take. And the
    // box is given a say it must not have: a `~/.bash_profile` in its own private home, printing a
    // revision of its own. The launcher's block inside the namespace was a login shell and sourced
    // it, onto the same stdout skein reads the launcher's off; it sources no profile now
    // (SKEIN-1492), and only the pane's own login shell runs it.
    //
    // What would make this fail: the launcher's block spelled `bash -lc` again AND
    // `launcher_from_launch` taking the last line (the record then holds the box's word,
    // `forged-by-the-box`); `restart_box` not stopping the box (the anchor is the old one) or not
    // starting it again (no record, or the old launcher still in it).
    let before = shared_record(name).expect("the box is placed");
    record_place(
        name,
        &PlaceRecord {
            launcher: "0000000000000000".into(),
            ..before.clone()
        },
    )
    .expect("record the box as started under an older launcher");
    let profile =
        Path::new(&box_root(&skein::util::Name::new(name).unwrap())).join("home/.bash_profile");
    fs::write(&profile, "printf 'SKEIN_LAUNCHER forged-by-the-box\\n'\n").unwrap();
    skein::sandbox::restart_box(
        &skein::util::Name::new(name).unwrap(),
        None,
        skein::reports::StopReason::Restart,
    )
    .expect("restart the whole box");
    anchor_gone(before.ns_pid);
    let after = shared_record(name).expect("the restarted box is placed");
    assert_ne!(
        after.ns_pid, before.ns_pid,
        "the box kept its old session, so its namespace is the one it was born with"
    );
    assert_eq!(
        after.launcher,
        skein::fleet::launcher_revision(),
        "after a whole-box restart the record does not name the launcher that started it — the \
         box's own profile wrote `forged-by-the-box` over it, or the old record survived"
    );
    starts_as_recorded(name);
    // And what it was given from the depot (SKEIN-1372): the Claude Code `plant_claude_rollout`
    // rolled out, the one entry a box can be given here. What would make this fail:
    // `restart_box`'s start not recording the spec's versions, which leaves `None`, the answer of a
    // record from before skein kept them.
    assert_eq!(
        after.versions,
        Some(std::collections::BTreeMap::from([(
            "claude".to_string(),
            format!("claude@{}", skein::fleet::versions::CLAUDE_CODE_PIN.trim()),
        )])),
        "a restarted box does not record the versions it was started on"
    );
    fs::remove_file(&profile).unwrap();

    // ---- stopping and destroying settle the gate too, and this is also the teardown ----
    // Waited out through `/proc` rather than by polling `fleet_liveness`: every extra read is a
    // chance for the refresh running behind an earlier one to land, which would hide exactly the
    // staleness under test. One act, one read.
    let anchor = shared_record(name).expect("the box is placed").ns_pid;
    stop_box(
        &skein::util::Name::new(name).unwrap(),
        skein::reports::StopReason::Cockpit,
    )
    .expect("stop the box");
    // Through `anchor_gone` rather than a loop of its own: this site had the rule and the site
    // sixty lines above did not, which is the whole of why that one raced. Two spellings of one
    // wait is two places for it to stop agreeing.
    anchor_gone(anchor);
    assert_eq!(
        fleet_liveness().get(name).copied(),
        Some(false),
        "stopping a box must settle the liveness gate, or the board keeps it running"
    );

    // The same rule with a worse failure: the box is not stopped but gone, and a gate serving its
    // last good answer leaves a destroyed box on the board for anyone to click.
    destroy_box(&skein::util::Name::new(name).unwrap()).expect("destroy the box");
    // **The post-condition of a destroy, asked before the gate is.** `destroy_script` ends
    // `rm -rf <root>/<name>; …; exit 0`, so a removal that failed — a straggler mount from the
    // box's namespace is the way it can — is swallowed, and the box's directory is one of the two
    // registers `fleet::live_box_names` and `place::local_liveness` both read. Without this the
    // symptom is `Some(false)` where `None` was expected, sixty characters of Option that name
    // neither the directory nor the removal. Asked with no wait: the removal is inside a script
    // this call already waited for, so a directory still here is a defect and not a delay.
    //
    // **Except on a starved machine, which is the one thing it says (SKEIN-942).** Before its
    // `rm -rf` the script waits on nothing but the clock: `namespace_sweep` gives the box's
    // processes a fixed `sleep 2` after TERM and does not wait for the KILLed ones to be reaped,
    // and `cgroup.kill` only signals. A machine that cannot run them in that time leaves a
    // straggler holding the tree, and that read exactly like a broken removal in a loaded run.
    let left = box_root(&skein::util::Name::new(name).unwrap());
    if Path::new(&left).exists() {
        panic!(
            "{}",
            common::unless_starved_at(
                &common::loadavg_file(),
                format!(
                    "the destroy left {left} behind, so the box still reads as live to \
                     `live_box_names` and to the sweep — the `rm -rf` in `destroy_script` failed \
                     and its `exit 0` swallowed it"
                ),
                "whether the removal works on a machine that can run the box's teardown in the \
                 two seconds `namespace_sweep` gives it"
            )
        );
    }
    assert_eq!(
        fleet_liveness().get(name).copied(),
        None,
        "destroying a box must settle the liveness gate, or the board keeps a box that is gone"
    );
    assert!(
        shared_record(name).is_none(),
        "a destroyed box is unplaced, so nothing can be sent into what used to be its namespace"
    );
}

/// A fleet outlives the skein that made it, so restarting the server has to repair one.
///
/// The sandbox keeps whichever `box-session.sh` it was last given. Upgrade the host and the two
/// disagree: this skein passes a spec the installed launcher cannot read, the launcher exits before
/// tmux, and every reconnect enters an anchor pid from the last boot — `nsenter: cannot open
/// /proc/<pid>/ns/user`, forever, because nothing on the reconnect path ever replaced the copy that
/// could not start. Nothing else in a run observes that mismatch, which is why the repair belongs to
/// the restart.
///
#[test]
fn a_server_restart_repairs_a_fleet_that_predates_it() {
    let _env = env_lock();
    // **The real crossing is this suite's subject**, so it says so rather than being refused:
    // `Place::spawning` turns a fleet-scope command into a panic in a test process that has
    // installed no stand-in (SKEIN-530), and a stand-in here would delete what the module note
    // above promises — a real clone, a real bwrap namespace, a real tmux server, real `nsenter`
    // re-entry. What keeps all of that inside the fixture is the `$SKEIN_FLEET_ROOT` these tests
    // pin at their own scratch tree.
    let _real = skein::place::seam::real_crossings();
    let root = scratch_named("box");
    // Bound after `root`, so every name stops pointing into the scratch tree before it is removed.
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        // And the warden, at an address where nothing listens, as the box-start test above pins
        // it. Nothing `heal_fleet` calls asks one today; pinned so that a change that makes it ask
        // meets a dead address rather than the default one, which is the owner's (SKEIN-762).
        .set("SKEIN_WARDEN", "127.0.0.1:1")
        // The door this test watches, on a port of its own: with none named, none is opened.
        .set("SKEIN_SERVER_PORT", common::free_port().to_string());
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        fleet_memory: "26g".into(),
        ..Config::default()
    })
    .expect("configure a fleet");

    // The launcher an older skein left behind, in the one place the sandbox looks for it.
    install_launcher(FLEET).expect("install box-session.sh");
    let launcher = box_session_path();
    let stale = "#!/usr/bin/env bash\nexit 9 # an older skein's copy\n";
    fs::write(&launcher, stale).unwrap();

    // **The sleeping half of this test is gone, and the property with it** (SKEIN-576). It asserted
    // that a fleet reported `stopped` by `sbx ls` was left alone — that starting the cockpit is not
    // a request to boot a VM — and it was a host's property: only a skein OUTSIDE the sandbox can
    // observe one that is not running. Skein runs inside the fleet now, so a fleet it can heal is
    // running by definition; there is no state in which this process exists and its sandbox does
    // not. What replaced the observation is that `sbx ls` is not asked at all from in here.
    //
    // ---- the copy out there becomes this binary's copy ----
    heal_fleet().expect("heal a running fleet");
    let now = fs::read_to_string(&launcher).unwrap();
    assert_ne!(
        now, stale,
        "a running fleet keeps the launcher it was given"
    );
    assert!(
        now.contains("box-cgroup \"$box\""),
        "the launcher installed is the embedded one, whole: {now:.120}"
    );

    // ---- and the doorway it started does not outlive the fixture ----
    //
    // **This is the producer** SKEIN-855 was looking for. `heal_fleet` reaches `ensure_fleet_door`
    // → `fleet::start_server`, which leaves a tmux server holding a loop that restarts
    // `server-doorway.py` for as long as that file exists — and nothing in this binary ever stopped
    // it. Every green `--test fleet_launch` run left one behind per fixture; the only reason they
    // were not there an hour later is that removing the fixture directory eventually took the
    // loop's own condition away with it, which is a fixture *directory* doing a teardown's job and
    // stops happening the moment a test fails and the directory is kept as evidence.
    //
    // **Presence, then absence, in that order.** An absence that was never a presence proves
    // nothing (SKEIN-833): asserted the other way round this passes on a `heal_fleet` that started
    // no server at all, which is the one outcome it must not be green about. `start_server` runs
    // `tmux new-session -d` through `sandbox_itself(..).exec(..)` and returns once tmux has taken it,
    // so this is read straight out of `/proc` with nothing waited on.
    //
    // **And presence-then-absence was still not enough** (SKEIN-919). Until the teardown was
    // reordered, the absence below was green under a `kill-server` that had been replaced by
    // `list-sessions` — run, not reasoned about: 1 passed, in 0.53s. Two things made it so, and
    // both are now gone. The script removal came first, so the loop's own exit condition was
    // already false; and the `SIGKILL` sweep ran before anything was counted, so it laundered the
    // result of a kill that had done nothing. `stop_fixture` is called by hand below for exactly
    // that reason: it returns what the kill achieved, measured before either could interfere.
    //
    // **What makes each assertion fail**, run rather than reasoned about:
    //
    // * presence: nothing needed — `heal_fleet` not reaching `start_server` empties it, which is
    //   the state this suite was in before SKEIN-855.
    // * `script_was_there`: moving the `remove_file` back above the `kill-server` in
    //   `stop_fixture`. It is what keeps the next one honest.
    // * `left` empty: `kill-server` → `list-sessions`. Fails in 5.54s naming three pids — the tmux
    //   server, the supervisor shell, and the python holding 7878 — against 23.83s green for the
    //   whole binary. The `Scratch` drop that follows the panic still cleaned the fixture up
    //   through the sweep, and `node tests/ui/harness/leaks.mjs` exited 0 after it, which is the
    //   evidence that the sweep is a fallback and this assertion is about the mechanism.
    let running = fixture_processes(&root);
    assert!(
        running
            .iter()
            .any(|(_, argv)| argv.contains("server-doorway.py")),
        "`heal_fleet` came back without leaving a doorway supervisor running, so the absence \
         asserted below would be about a process that was never started. Running out of {}: {:#?}",
        root.display(),
        running
    );
    // Dropped in the order the `Scratch` doc comment requires — the pins first, so no variable is
    // left naming a directory that is already gone — and by hand rather than at the closing brace,
    // because the point is to read `/proc` on the far side of the teardown while this test can
    // still fail about it.
    let fixture = root.to_path_buf();
    drop(pins);

    // ---- the teardown, called by hand, against a fixture that is STILL ON DISK ----
    //
    // Which is the shape of the panic path — the one that keeps the directory — without needing a
    // panic to produce it, and the only shape in which the kill can be measured at all. `drop(root)`
    // below runs the same teardown a second time and then removes the directory; it is idempotent,
    // and the assertions in between are what this call is for.
    let stopped = stop_fixture(&fixture);
    // **`left` cannot be read without this** (SKEIN-919, and SKEIN-920 before it). The script is the
    // supervisor loop's own `while [ -f … ]` exit condition: gone, the loop ends itself and an empty
    // count afterwards says nothing whatever about the kill. Measured, not argued — under the order
    // this replaces, `kill-server` swapped for `list-sessions` left this whole suite green.
    assert!(
        stopped.script_was_there,
        "{} was already gone when the teardown finished counting, so the supervisor loop's exit \
         condition was FALSE for some of the wait and the count below would be empty for a \
         `kill-server` that does nothing at all. Whatever moved the removal above the kill in \
         `stop_fixture` has to be undone, not accommodated",
        fixture.join("boxes/.skein/server-doorway.py").display()
    );
    // And now the kill, and only the kill: the script is still on disk, so the loop could not have
    // ended itself, and the `SIGKILL` sweep has not run yet, so it cannot have laundered this.
    assert!(
        stopped.left.is_empty(),
        "the teardown ran against a fixture that is still on disk, with the doorway script still \
         under it — so the loop could not have ended itself — and {} process(es) outlived its \
         `kill-server` by {KILL_WINDOW:?}. Nothing but that kill can end the loop while its exit \
         condition holds, so on the path where the directory is KEPT, which is every failing test, \
         this supervisor holds the cockpit's port and restarts a python for ever (SKEIN-645): \
         {:#?}",
        stopped.left.len(),
        stopped.left
    );

    drop(root);
    let left = fixture_processes(&fixture);
    assert!(
        left.is_empty(),
        "the fixture is gone and these are still running out of it. A box whose root is deleted \
         under it is the state nothing else in this suite can observe, and the count that would \
         report it is `node tests/ui/harness/leaks.mjs`, not this suite's own result: {left:#?}"
    );
}

/// The start a box is on, as its launcher wrote it: `<root>/tmp/skein-start-id`, the id the kit
/// suffixes its markers with. Empty when there is none.
fn start_id_of(name: &str) -> String {
    fs::read_to_string(format!(
        "{}/tmp/skein-start-id",
        box_root(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default()
    .trim()
    .to_string()
}

/// The box's own user settings, `<root>/home/.claude/settings.json`: the file every Claude session
/// in the box reads, and where the launcher writes the telemetry-plugin default (SKEIN-1225).
fn box_user_settings(name: &str) -> PathBuf {
    PathBuf::from(format!(
        "{}/home/.claude/settings.json",
        box_root(&skein::util::Name::new(name).unwrap())
    ))
}

/// Every regular file under `dir`, found without following a symlink: a link out of a box's home
/// (the memory link into the store, for one) leads to what the box shares on purpose, not to what
/// was copied into it.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => found.extend(files_under(&path)),
            Ok(m) if m.is_file() => found.push(path),
            _ => {}
        }
    }
    found
}

/// `enabledPlugins["telemetry@builtin"]` in the box's user settings, or `None` where it is not set.
fn telemetry_plugin_in(name: &str) -> Option<serde_json::Value> {
    let text = fs::read_to_string(box_user_settings(name)).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&text).ok()?;
    parsed
        .get("enabledPlugins")?
        .get("telemetry@builtin")
        .cloned()
}

/// Remove `enabledPlugins["telemetry@builtin"]` from the box's user settings, keeping the rest.
fn forget_telemetry_plugin_in(name: &str) {
    let path = box_user_settings(name);
    let mut parsed: serde_json::Value = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(plugins) = parsed
        .get_mut("enabledPlugins")
        .and_then(|p| p.as_object_mut())
    {
        plugins.remove("telemetry@builtin");
    }
    fs::write(&path, serde_json::to_string_pretty(&parsed).unwrap()).unwrap();
}

/// `crossSessionInbound` in the box's user settings: what Claude Code does with a message from
/// another session. `None` where it is not set.
fn peer_messages_in(name: &str) -> Option<serde_json::Value> {
    let text = fs::read_to_string(box_user_settings(name)).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&text).ok()?;
    parsed.get("crossSessionInbound").cloned()
}

/// Set `crossSessionInbound` to `hold` in the box's user settings, keeping the rest.
fn hold_peer_messages_in(name: &str) {
    let path = box_user_settings(name);
    let mut parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    parsed["crossSessionInbound"] = serde_json::json!("hold");
    fs::write(&path, serde_json::to_string_pretty(&parsed).unwrap()).unwrap();
}

/// **A box whose start runs out of time says on its row what happened, what to do and where the
/// start was, leaves nothing running, and starts the next time** (SKEIN-2148). The whole of
/// `start_box`, with a short limit: only `bwrap` is stood in for, by one that says a line and hangs,
/// reached by the installed launcher through its `PATH`.
///
/// What makes it fail: the limit's end told as anything but the start's own; what bwrap had said by
/// then lost anywhere between it and the row; the hung `bwrap` left running; or a start that cannot
/// follow one that was stopped.
#[test]
fn a_start_that_runs_out_of_time_says_so_on_its_row_and_where_it_was() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/git");
    }
    let root = scratch_named("late");
    let remote = write_remote(&root);
    let mut pins = env_pins();
    pins.set("SKEIN_WARDEN", "127.0.0.1:1");
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    let sandbox_home = sandbox_home_with_agent(&root);
    pins.set("HOME", &sandbox_home);
    let store = root.join("store");
    fs::create_dir_all(&store).unwrap();
    ensure_store(&store).expect("seed the store");
    ensure_probe_in(&store).expect("seed the store's scripts");
    let repo = Repo {
        id: "late".into(),
        source: remote,
        store: store.to_string_lossy().into_owned(),
        ..Default::default()
    };
    save_repos(std::slice::from_ref(&repo)).expect("register the repo");
    let mut config = load_config();
    config.fleet_sandbox = FLEET.into();
    save_config(&config).expect("turn the fleet on");
    plant_claude_rollout();

    // The launcher that is installed, with the stand-in's directory first on its `PATH`.
    let (stand_in, pid_at) = (root.join("stand-in"), root.join("hung-pid"));
    fs::create_dir_all(&stand_in).unwrap();
    let path = "export PATH=";
    let script =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/box-session.sh"))
            .unwrap();
    assert_eq!(script.matches(path).count(), 1, "the launcher's PATH moved");
    crate::common::write_executable(
        root.join("launcher.sh"),
        script.replace(path, &format!("{path}{}:", stand_in.display())),
    );
    crate::common::write_executable(
        stand_in.join("bwrap"),
        format!(
            "#!/bin/bash\n[ \"${{!#}}\" = /bin/true ] && PATH=${{PATH#*:}} exec bwrap \"$@\"\n\
             echo $$ > '{}'\necho 'waiting for the disk' >&2\nexec sleep 300\n",
            pid_at.display()
        ),
    );
    let through = root.join("through.sh");
    crate::common::write_executable(
        &through,
        format!(
            "#!/bin/bash\nif [ \"$1 $2\" = \"box-start --launch\" ]; then\n  shift 3\n  \
             set -- box-start --launch '{}' \"$@\"\nfi\nexec '{}' \"$@\"\n",
            root.join("launcher.sh").display(),
            env!("CARGO_BIN_EXE_skein")
        ),
    );
    let name = skein::util::Name::new("late-main").unwrap();
    let start = || {
        start_box(
            &name,
            &repo,
            "feat/late",
            "exec sleep 300",
            skein::place::Purpose::Manual,
        )
    };
    pins.set("SKEIN_BOX_START_BIN", &through)
        .set("SKEIN_TEST_START_LIMIT", "15");
    let why = start().expect_err("a start whose bwrap hangs came up");
    let hung = fs::read_to_string(&pid_at).expect("the start never reached bwrap");
    let row = skein::board::load_views()
        .into_iter()
        .find(|r| r.name == name.as_str())
        .expect("a box whose start failed has a row");
    assert_eq!(
        row.headline.as_deref(),
        Some("it did not finish within 15s, so skein stopped it"),
        "{why}"
    );
    let failure = row.failure.expect("the row has the whole reason");
    assert!(failure.contains("\nwaiting for the disk"), "{failure}");
    let at = row.start.expect("the row has the step it stopped at");
    assert_eq!(at.step, "launch");
    assert!(
        at.what_to_do.is_some_and(|w| w.contains("Start it again")),
        "the row does not say what to do"
    );
    assert!(
        !Path::new("/proc").join(hung.trim()).exists(),
        "the hung bwrap outlived the start that was stopped for it"
    );

    pins.set("SKEIN_BOX_START_BIN", env!("CARGO_BIN_EXE_skein"))
        .set("SKEIN_TEST_START_LIMIT", "");
    let again = start();
    let placed = shared_record(name.as_str());
    let _ = destroy_box(&name);
    again.expect("start it again");
    assert!(placed.is_some(), "the box was not placed");
}
