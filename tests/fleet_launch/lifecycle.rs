//! A box's whole life inside the fleet sandbox: created, entered, stopped, destroyed, with
//! every step asserted against the real namespace and the real tmux server.

use super::*;

/// A home for the fleet sandbox, with an agent CLI in it where the real one lives.
///
/// Two things this replaces, both of which made the launch test depend on the machine it ran on.
/// `$HOME` was the developer's own — a crossing here runs on this machine, so the box was
/// placed over a real home directory. And `command -v claude` inside the box was read as "the agent
/// survived the launch" when what it actually asked was "is Claude Code installed here": the suite
/// failed outright on a machine without it, and passed for the wrong reason on this one, where
/// `claude` is at `/usr/local/share/npm-global/bin/claude` — outside `$HOME` entirely, so replacing
/// `$HOME` wholesale would not have moved it.
///
/// The stub goes at `~/.local/bin/claude`, which is where Claude Code installs itself and therefore
/// the only placement under which that assertion means what it says: the launcher binds the box's
/// private home over `$HOME`, so a launch that replaced the home rather than binding into it takes
/// this path with it and `command -v claude` stops answering.
pub(super) fn sandbox_home_with_agent(root: &Path) -> PathBuf {
    let home = root.join("sandbox-home");
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    crate::common::write_executable(bin.join("claude"), "#!/bin/sh\necho 'stub agent'\n");
    home
}

/// Block until `anchor` is gone from `/proc`, and say so loudly, naming the pid, if it never is.
///
/// **This is the real post-condition of ending a box.** `box-session.sh` reports the tmux SERVER's
/// pid as the anchor and says why in as many words — "box alive <=> server alive <=> namespace
/// joinable" — and `place::local_liveness` decides a box by asking `/proc/<anchor>/stat` for that
/// process's start time. So "the box is down" IS "that pid is gone", and every liveness assertion
/// in this file rests on it. It is not a proxy that happens to correlate; it is the fact the sweep
/// reads.
///
/// **And it is asynchronous, measured rather than assumed.** With a probe printed at the instant
/// `place.exec("tmux -S <sock> kill-server")` returned `Ok("")`, `/proc/<anchor>` still existed —
/// and the box's socket still accepted a connection — in **2 of 15 runs** on this box. The tmux
/// client's exit says the server took the command, not that it has finished ending its panes, its
/// cgroup and its namespace. On a bare tmux server with one `sleep` pane the same probe was clean
/// 200 times out of 200, which is why this looks synchronous until it is a box.
///
/// So the wait is on the POST-CONDITION and never on the subject. `fleet_liveness()` is still read
/// exactly once after this returns, so a sweep that reports a dead box as running still fails on
/// the first and only read, with nothing retried and no budget to run out. What this removes is
/// the other failure — the one where tmux had simply not finished — which is not a fact about
/// skein at all, and which an accidental `warden_client` round trip to the host used to hide by
/// costing a few milliseconds in between (SKEIN-739's lesson, at the sixth site).
///
/// It is also **faster to fail than what it replaces**. A box that genuinely stays up fails here,
/// naming the pid and what was expected of it, rather than at a `Some(true)` against `Some(false)`
/// sixty lines away that says nothing about why. The five seconds are the failure path only: the
/// spin is a millisecond and the loop is not entered at all once the pid is gone, so the ordinary
/// case costs one `Path::exists`.
///
/// **A starved machine says so (SKEIN-942).** Five seconds is a figure about a machine that can run
/// tmux's teardown, and on one that cannot it runs out with nothing wrong with the box. The wait
/// then adds [`common::unless_starved_at`]'s sentence to its failure, still failing: the reader is
/// told the run proved nothing instead of being handed what reads as a box that would not stop.
pub(super) fn anchor_gone(anchor: u32) {
    anchor_gone_within(anchor, Duration::from_secs(5), &common::loadavg_file());
}

/// [`anchor_gone`] with its deadline and its load reading handed in, so the starved half can be
/// tested against a faked reading and a short deadline — see
/// [`a_wait_for_a_box_to_go_that_runs_out_on_a_starved_machine_says_it_proved_nothing`].
pub(super) fn anchor_gone_within(anchor: u32, wait: Duration, loadavg: &Path) {
    let deadline = std::time::Instant::now() + wait;
    let proc = format!("/proc/{anchor}");
    while Path::new(&proc).exists() {
        if std::time::Instant::now() >= deadline {
            panic!(
                "{}",
                common::unless_starved_at(
                    loadavg,
                    format!(
                        "the box's tmux server (pid {anchor}) is still in /proc {:.1}s after it \
                         was told to end, so the box is still up — `place::local_liveness` reads \
                         exactly this, and every liveness assertion after this point would be \
                         about a live box rather than about the sweep",
                        wait.as_secs_f64()
                    ),
                    "whether the box goes down"
                )
            );
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// **A wait for a box to go that runs out on a starved machine says it proved nothing, and still
/// fails** (SKEIN-942).
///
/// A `sleep` stands in for the tmux server — a pid that does not go — and the load is a fixture
/// file rather than a machine made busy. Both runs must panic: the starved one with the sentence,
/// the quiet one without it, so the sentence cannot be printed on every failure and so a starved run
/// is never turned into a pass.
///
/// # What makes it fail
///
/// - `anchor_gone_within` no longer asking [`common::unless_starved_at`], or asking it about
///   `/proc/loadavg` instead of the reading it was handed: the starved run's message lacks the
///   sentence, and the first assertion fires.
/// - [`common::starved_at`] answering starved whatever the reading: the second assertion fires.
/// - a starved wait returning instead of panicking: `catch_unwind` comes back `Ok`, and the
///   `expect_err` fires.
#[test]
fn a_wait_for_a_box_to_go_that_runs_out_on_a_starved_machine_says_it_proved_nothing() {
    // Ended on every exit path, a failing assertion included (LANE-BRIEF: a signal target from a
    // lane once ran for 3.6 hours after it).
    struct Reaped(std::process::Child);
    impl Drop for Reaped {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let target = Reaped(
        Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts"),
    );
    let pid = target.0.id();
    let root = Scratch::temp("skein-fleet-it-starved");
    let starved = root.join("loadavg-starved");
    let quiet = root.join("loadavg-quiet");
    // `/proc/loadavg`'s own shape. 100000 runnable on average is above any machine's line; 0 is
    // below every machine's.
    fs::write(&starved, "100000.00 100000.00 100000.00 9/999 1\n").unwrap();
    fs::write(&quiet, "0.00 0.00 0.00 1/999 1\n").unwrap();

    let said = |loadavg: &Path| -> String {
        let loadavg = loadavg.to_path_buf();
        let got = std::panic::catch_unwind(move || {
            anchor_gone_within(pid, Duration::from_millis(50), &loadavg)
        })
        .expect_err("a pid that never went was waited out as gone");
        got.downcast_ref::<String>()
            .cloned()
            .or_else(|| got.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    };
    let on_starved = said(&starved);
    assert!(
        on_starved.contains("still in /proc")
            && on_starved.contains("THIS RUN PROVES NOTHING")
            && on_starved.contains("100000.00"),
        "a wait that ran out on a starved machine reads as a box that would not stop, with \
         nothing to tell the reader the machine could not run its teardown: {on_starved}"
    );
    let on_quiet = said(&quiet);
    assert!(
        on_quiet.contains("still in /proc") && !on_quiet.contains("PROVES NOTHING"),
        "a wait that ran out on a quiet machine excused itself as starved, which is a real red \
         read past: {on_quiet}"
    );
    drop(target);
}

/// One box, from nothing to running to gone.
///
/// A single test rather than several: each step consumes the previous one's real side effects (the
/// anchor pid only exists once the session starts, and the placement only means anything while that
/// pid lives), so splitting them would mean either re-running the launch per assertion or sharing
/// mutable state between tests through the environment — which is exactly what makes suites flaky.
#[test]
fn a_box_lives_and_dies_inside_the_fleet_sandbox() {
    let _env = env_lock();
    // **The real crossing is this suite's subject**, so it says so rather than being refused:
    // `Place::spawning` turns a fleet-scope command into a panic in a test process that has
    // installed no stand-in (SKEIN-530), and a stand-in here would delete what the module note
    // above promises — a real clone, a real bwrap namespace, a real tmux server, real `nsenter`
    // re-entry. What keeps all of that inside the fixture is the `$SKEIN_FLEET_ROOT` these tests
    // pin at their own scratch tree.
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux/git, so it cannot host a box",
        );
    }
    let root = scratch_named("box");
    let remote = write_remote(&root);
    // Stand in for the SANDBOX's home, exactly as the sibling test below does and for the same
    // reason: a crossing here runs on this machine, so a box placed over the real `$HOME`
    // is a box driving the developer's own home directory — and this one writes a credential file
    // into `~/.claude` (below) and reads `$HOME` into three `PlaceRecord`s.
    let sandbox_home = sandbox_home_with_agent(&root);

    // Bound after `root`, so every name stops pointing into the scratch tree before the tree is
    // removed — and `$HOME` in particular goes back on the failing path, where the `set_var` on
    // this test's last line used to be unwound past. A test that leaves `$HOME` naming a deleted
    // scratch directory is the worst of these to debug: everything after it in the binary reads
    // the developer's home as gone.
    //
    // **The fixture's `~/.local/bin` is deliberately NOT on `$PATH`**, which is left as the caller's.
    // It used to be put there, and that made the `command -v claude` assertion below satisfiable two ways:
    // by the box resolving its own home, or by the spawner's PATH riding through `nsenter` into the
    // box. The second is not the property, and while it was available the assertion could not tell
    // a crossing that lands on the box's PATH from one that lands on the caller's (SKEIN-832).
    // With it gone there is exactly one path by which `claude` can answer from the fixture: the
    // PATH `Place::wrap` builds from the box's OWN home.
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        // /boxes needs root to create; the seam exists so this path is testable at all.
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        // The stop below runs the box's docker teardown, and the machine's daemon is not this
        // test's: `fleet::docker_program` refuses an unpinned test (SKEIN-1408).
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        // And skein's own cgroup paths where nothing is (SKEIN-1840): `util::cgroup_root` refuses
        // an unpinned test. The launcher's cgroup is box-session.sh's, which this does not move.
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    // **Named, because every address below is checked against it.** `Place` refuses an address for
    // a sandbox that is not the one this process is standing in — there is no `sbx` hop left to
    // reach another with (SKEIN-576) — and "the one it is standing in" is the configured fleet. A
    // fixture that left this at the default would be asking about somebody else's sandbox and
    // getting told so, which is correct and not what this test is about.
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");

    // **This fixture's box matches no repository, so it is one of the uncovered ones** — the
    // module note says so in its own words, "a sandbox that has never seen this repo", and nothing
    // here calls `save_repos`. `fleet::refuse_if_uncovered` turns that away now unless somebody has
    // said to, and `ensure_box_session` further down is on that path. Declared here, once, rather
    // than registering a repo: registering one would hand the launcher a manifest and change the
    // mounts this test is measuring, which is a different test. The refusal itself is asserted in
    // `an_uncovered_box_is_refused_until_it_is_allowed_and_then_says_so_where_someone_is_looking`.
    skein::fleet::allow_uncovered(&skein::util::Name::new(BOX).unwrap(), true)
        .expect("this fixture's box is uncovered on purpose");

    // ---- the launcher reaches a sandbox that has never seen this repo ----
    install_launcher(FLEET).expect("install box-session.sh");
    let launcher = box_session_path();
    assert!(
        Path::new(&launcher).exists(),
        "the launcher is embedded and installed over stdin, not served from a repo's store"
    );

    // ---- a checkout, from the remote at the base branch ----
    let place = sandbox_itself(FLEET);
    place
        .exec(
            &clone_script(
                &skein::util::Name::new(BOX).unwrap(),
                &remote,
                "main",
                "feat/auth",
                "",
            ),
            Duration::from_secs(120),
        )
        .expect("clone");
    let tree = format!("{}/tree", box_root(&skein::util::Name::new(BOX).unwrap()));
    assert_eq!(
        sh(&format!("git -C {tree} rev-parse --abbrev-ref HEAD")),
        "feat/auth",
        "the box starts on its own branch, cut from the remote base"
    );
    // A second box of the same name must not inherit this tree — it may hold uncommitted work.
    assert!(
        place
            .exec(
                &clone_script(
                    &skein::util::Name::new(BOX).unwrap(),
                    &remote,
                    "main",
                    "feat/auth",
                    ""
                ),
                Duration::from_secs(60)
            )
            .is_err(),
        "an existing checkout is refused, not reused"
    );

    // ---- the session, and the anchor that outlives its launcher ----
    let launched = place
        .exec(
            &session_script(
                &skein::util::Name::new(BOX).unwrap(),
                "skein-agent",
                // The agent records the environment it was STARTED with, which is the only place
                // that answer exists: a later `nsenter` gets a fresh environment, so asking the
                // running box would answer a different question. See the scratch assertion below.
                "printf '%s\\n' \"${CLAUDE_CODE_TMPDIR:-the shared /tmp}\" > /tmp/scratch.env; \
                 mkdir -p \"${CLAUDE_CODE_TMPDIR:-/tmp/nowhere}\"; \
                 echo agent-started > /tmp/agent.log; exec sleep 400",
            ),
            Duration::from_secs(60),
        )
        .expect("start the box");
    // Read off the launcher's own stdout, never out of the box's tree. The pidfile there is bound
    // read-write, so a box can put a sibling's server pid in it — and skein entering that would be
    // executing in the sibling's namespace with the box's name on it.
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    assert!(
        Path::new(&format!("/proc/{anchor}")).exists(),
        "the launcher has exited by now; the anchor must be the tmux server, which has not"
    );
    // And it is the same process the box was told to write down — the file stays for the box's own
    // use, so the two must agree while nobody is lying.
    let claimed = fs::read_to_string(skein::fleet::box_pidfile(
        &skein::util::Name::new(BOX).unwrap(),
    ))
    .map(|s| s.trim().to_string())
    .unwrap_or_default();
    assert_eq!(
        claimed,
        anchor.to_string(),
        "the launcher reported one pid and wrote another"
    );

    // ---- a second launch of the running box is refused, and leaves its start alone ----
    // SKEIN-1221. The launcher refuses a box that is already up with exit 4, and the box goes on
    // running on the start it has. That start's id is what the kit suffixes `skein-startup.ready`
    // with, so a refused launch that wrote a fresh id anyway left a working box whose `ready`
    // marker no longer matched, and the setup wait (`setup_wait_script`, which reads this file)
    // read it as not ready. Asserted on the file the real launcher writes, around a real second
    // run of it against the live box.
    // What would fail it: the `skein-start-id` write placed back before the already-running test.
    let start_id = format!(
        "{}/tmp/skein-start-id",
        box_root(&skein::util::Name::new(BOX).unwrap())
    );
    let first_start = fs::read_to_string(&start_id).expect("the launch wrote its start id");
    assert!(
        !first_start.trim().is_empty(),
        "the launch wrote an empty start id, so an unchanged one below would prove nothing"
    );
    // The id is `<seconds>-<pid>`: a second later, a rewrite cannot come out equal by accident.
    std::thread::sleep(Duration::from_millis(1100));
    let refused = place
        .exec(
            &session_script(
                &skein::util::Name::new(BOX).unwrap(),
                "skein-agent",
                "exec sleep 400",
            ),
            Duration::from_secs(60),
        )
        .expect_err("a second launch of a running box must be refused");
    assert!(
        refused.contains("is already running"),
        "the second launch failed, but not at the already-running refusal: {refused}"
    );
    assert_eq!(
        fs::read_to_string(&start_id).unwrap_or_default(),
        first_start,
        "a refused second launch gave the running box a new start id, so its kit's ready marker \
         no longer matches it"
    );
    assert!(
        Path::new(&format!("/proc/{anchor}")).exists(),
        "the refused second launch ended the running box"
    );

    // ---- a box with no ceiling is recorded as one ----
    // The launch here is given no cgroup root to make one in, so it says so: skein keeps a
    // command's stdout and drops its stderr on success, and "this box has no ceiling" would vanish
    // precisely when the box started fine. The anchor's own cgroup line has to say the same. A box
    // that does get its ceiling, on a real cgroup tree, is `crosscg.rs` and `oneceiling.rs`.
    let cgroup_of_anchor = sh(&format!("cat /proc/{anchor}/cgroup 2>/dev/null"));
    let state = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(BOX).unwrap())
    ))
    .unwrap_or_default();
    assert!(
        state.starts_with("uncapped "),
        "the launch left no readable answer to whether this box got a ceiling: {state:?}"
    );
    assert!(
        !cgroup_of_anchor.contains(&format!("/skein/{BOX}")),
        "the launch recorded {state:?} while the box sits in its own cgroup — the one record \
         anything later can read is wrong: {cgroup_of_anchor}"
    );

    // The stamp that makes the anchor an identity rather than a number, read the way skein reads
    // it — from this machine, which is the sandbox for this test.
    let generation = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .expect("a boot id")
        .trim()
        .to_string();
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .trim()
    .parse::<u64>()
    .expect("the anchor's start time");

    record_place(
        BOX,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            // The sandbox's own HOME: a box no longer gets an empty private one. `claude` lives at
            // ~/.local/bin and its credentials at ~/.claude, so replacing HOME wholesale left a box
            // with no agent to run. Privacy comes from binding the few paths that must differ.
            home: std::env::var("HOME").unwrap_or_default(),
            tree: tree.clone(),
            sock: box_sock(&skein::util::Name::new(BOX).unwrap()),
            generation: generation.clone(),
            ns_start,
            launcher: String::new(),
            ceiling: String::new(),
            ..Default::default()
        },
    )
    .unwrap();

    // The guard is not decoration, and this is the assertion that says so: the same box, one field
    // of its recorded identity wrong, is refused rather than entered. Every way of being wrong
    // means the box is gone — the pid still exists, and it belongs to something else.
    record_place(
        BOX,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: std::env::var("HOME").unwrap_or_default(),
            tree: tree.clone(),
            sock: box_sock(&skein::util::Name::new(BOX).unwrap()),
            generation,
            ns_start: ns_start + 1,
            launcher: String::new(),
            ceiling: String::new(),
            ..Default::default()
        },
    )
    .unwrap();
    let refused = place_of(&skein::util::Name::new(BOX).unwrap())
        .expect("placed")
        .exec("pwd", Duration::from_secs(30))
        .expect_err("a recycled pid must not be entered");
    assert!(
        refused.contains("is gone") && refused.contains(&anchor.to_string()),
        "the refusal says the box is gone and names the pid: {refused}"
    );

    record_place(
        BOX,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: std::env::var("HOME").unwrap_or_default(),
            tree: tree.clone(),
            sock: box_sock(&skein::util::Name::new(BOX).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .unwrap()
                .trim()
                .to_string(),
            ns_start,
            launcher: String::new(),
            ceiling: String::new(),
            ..Default::default()
        },
    )
    .unwrap();

    // ---- and now every ordinary skein call lands inside that box ----
    let boxed = place_of(&skein::util::Name::new(BOX).unwrap()).expect("placed");
    assert_eq!(
        boxed.sandbox, FLEET,
        "the box is not its own sandbox any more"
    );
    assert_eq!(
        boxed.exec("pwd", Duration::from_secs(30)).unwrap().trim(),
        tree,
        "scripts start at the repo root, which nsenter does not inherit"
    );
    // The agent and its credentials survive, because HOME is not replaced any more.
    //
    // The agent here is the stub `sandbox_home_with_agent` put at `~/.local/bin/claude`, which is
    // where Claude Code installs itself, and **the resolved path is what is asserted** rather than
    // "some claude answered".
    //
    // `command -v claude >/dev/null && echo yes` was the old spelling, and it asked the machine, not
    // the box: it fails on any machine without Claude Code installed, and on this one it stays green
    // with `.local` cut out of `share_paths` entirely, because `/usr/local/share/npm-global/bin/
    // claude` is still on the inherited PATH inside the box. The launcher binds the box's private
    // home over `$HOME` and lays `~/.local`'s overlay on top of it, so the
    // agent's own path is the one thing that says the share survived the bind.
    //
    // **It now asks about the PATH as well as the bind, because the fixture's bin directory is off
    // the spawner's PATH** (see the pin above). Two independent things have to hold for this to
    // answer: the share survived the bind, AND the crossing landed on a PATH derived from the box's
    // own home rather than on whatever the caller had. It caught the second failing on its own —
    // `Place::path_pin` put `FLEET_PATH` in front of a crossing and nothing set it back past the
    // hop, so a box answered `/usr/local/bin/claude`: the substrate's copy, with none of the
    // fleet's. That is exactly the confusion the resolved-path spelling exists to make visible.
    assert_eq!(
        boxed
            .exec("command -v claude", Duration::from_secs(30))
            .unwrap()
            .trim(),
        sandbox_home.join(".local/bin/claude").display().to_string(),
        "a box with no agent CLI cannot start one — this is what binding all of HOME broke"
    );
    // ...while the state that must differ per box really does. Two boxes sharing this file claim
    // work as the SAME agent, which silently defeats the atomic claim the tracker exists for.
    boxed
        .exec(
            "mkdir -p ~/.config/sync && echo mine > ~/.config/sync/env",
            Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(format!(
            "{}/home/.config/sync/env",
            box_root(&skein::util::Name::new(BOX).unwrap())
        ))
        .unwrap()
        .trim(),
        "mine",
        "the box's tracker identity landed in its own copy"
    );
    assert_eq!(
        boxed
            .exec("cat /tmp/agent.log", Duration::from_secs(30))
            .unwrap()
            .trim(),
        "agent-started",
        "the agent really ran inside the namespace"
    );

    // ...and it was started with a scratch directory of its own, rather than being left to derive
    // one from the shared /tmp.
    //
    // Claude Code puts its temp directory at `${os.tmpdir()}/claude-<uid>` and REFUSES to start
    // when that path is somebody else's. In a fleet that path is the sandbox's shared /tmp, and on
    // the owner's fleet something running as root got there first: every model call, and a login
    // whose OAuth had otherwise completed, came back `Temp directory /tmp/claude-1000 is owned by
    // uid 0` (SKEIN-289).
    //
    // Read off the file the AGENT wrote, never asked of the running box: `boxed.exec` enters the
    // namespace fresh through nsenter, so it would report its own environment and pass whatever
    // the launcher did. And driven through `session_script` + the real launcher + real bwrap,
    // because a grep for the string in `box-session.sh` proves the string is present, not that the
    // environment a box starts with carries it.
    let scratch = boxed
        .exec("cat /tmp/scratch.env", Duration::from_secs(30))
        .unwrap()
        .trim()
        .to_string();
    let box_home = std::env::var("HOME").unwrap_or_default();
    assert_eq!(
        scratch,
        skein::fleet::model_scratch_dir(Path::new(&box_home))
            .display()
            .to_string(),
        "the box's agent starts in the shared /tmp, where anything that got there first stops the \
         runtime from starting at all"
    );
    // And the path is the box's OWN, not one every box in the sandbox shares: the launcher binds
    // the box's private home over $HOME, so the directory the agent made inside the namespace has
    // to land under the box's root out here.
    assert!(
        Path::new(&format!(
            "{}/home/{}",
            box_root(&skein::util::Name::new(BOX).unwrap()),
            skein::fleet::MODEL_SCRATCH
        ))
        .is_dir(),
        "the agent's scratch directory is not in this box's private home, so every box in the \
         sandbox shares one — which is the thing a per-box path exists to prevent"
    );

    // ---- provisioning: the same script the kit runs, inside the box ----
    // A box that never got this comes up looking entirely healthy and simply never reports — no
    // hooks, no probe, no tracker. It is the one gap that cannot be seen from the outside, so it is
    // asserted from the inside, on the artefacts the script actually leaves.
    let store = root.join("skein/repos/web/store/data");
    ensure_store(&store).expect("a store to provision against");
    // Written by the ordinary launch path, which the fleet shares — keyed on the box name, and
    // handed to the kit by `provision_script` (SKEIN-1954).
    skein::repos::write_launch_spec_for_agent(BOX, "feat/auth", "claude").unwrap();
    boxed
        .exec(
            &provision_script(
                &skein::util::Name::new(BOX).unwrap(),
                &store.to_string_lossy(),
            ),
            Duration::from_secs(120),
        )
        .expect("provision the box");
    // `.claude` is a directory of the box's own, with the store's `skein/` and what Claude Code
    // reads linked into it and its settings files and memory left out (SKEIN-1053, SKEIN-1330);
    // `skein` is the link the probes find the store through.
    assert_eq!(
        boxed
            .exec(
                "[ -d .claude ] && [ ! -L .claude ] && [ ! -e .claude/settings.json ] \
                 && [ ! -e .claude/memory ] && readlink .claude/skein",
                Duration::from_secs(30)
            )
            .unwrap()
            .trim(),
        store.join("skein").to_string_lossy(),
        "the store link is what makes hooks, skills and the probe resolve at all"
    );
    // `shared` is scoped to a REPO, not to a sandbox — the two were one object when a box WAS a
    // sandbox. So it must be this box's own symlink into its own repo's store, not the fleet
    // sandbox's directory bound through to every box regardless of which repo they are checkouts of.
    // Binding it also failed closed: shared-home.sh refuses to replace a real path, and it gates
    // startup, so every box in the fleet would have failed to provision.
    assert_eq!(
        boxed
            .exec("readlink ~/shared", Duration::from_secs(30))
            .unwrap()
            .trim(),
        store
            .parent()
            .unwrap()
            .join("shared-home")
            .to_string_lossy(),
        "a box's shared workspace must resolve to its own repo's store, beside it and not under \
         it (SKEIN-1324)"
    );
    // The boot report is per BOX, not per sandbox. Every box here once reported the sandbox's
    // SANDBOX_VM_ID, so without an explicit identity they would overwrite each other — one box's
    // diagnosis standing in for all of them, which is worse than none.
    // In the box's own reports (SKEIN-1954).
    let boot = skein::reports::report(BOX, skein::reports::BOOT);
    let report = fs::read_to_string(&boot).expect("boot report at the box's own name");
    assert!(
        report.contains("\"claude_link\":\"linked\"")
            && report.contains("\"shared_home\":\"linked\""),
        "the report is how a dark box is diagnosed without entering it: {report}"
    );
    // The store is infrastructure that must never show up as a worktree change.
    assert_eq!(
        boxed
            .exec("git status --porcelain", Duration::from_secs(30))
            .unwrap()
            .trim(),
        "",
        "the linked store leaked into the box's diff"
    );
    // The isolation, from the other side: the box's /tmp is invisible to everyone else.
    assert!(
        !Path::new("/tmp/agent.log").exists(),
        "the box's /tmp leaked into the sandbox's"
    );
    // Bytes, not text: this is the path the Files tab serves images and PDFs down.
    boxed
        .write("cat > blob", &[0u8, 159, 146, 150], Duration::from_secs(30))
        .unwrap();
    assert_eq!(
        boxed.bytes("cat blob", Duration::from_secs(30)).unwrap(),
        vec![0u8, 159, 146, 150],
        "a lossy UTF-8 hop here corrupts every binary the box serves"
    );

    // A transcript and a credential, side by side in the box's private HOME exactly as the real
    // agent leaves them — so what is host-bound has to distinguish them rather than take the
    // directory.
    boxed
        .exec(
            "mkdir -p ~/.claude/projects/-boxes-web-main-tree \
             && echo '{\"type\":\"user\"}' > ~/.claude/projects/-boxes-web-main-tree/sess.jsonl \
             && echo 'SECRET-TOKEN' > ~/.claude/.credentials.json",
            Duration::from_secs(30),
        )
        .unwrap();

    // ---- the conversation travels; the credential does not ----
    // A rebuilt box must resume the session rather than open a new one against a familiar tree, and
    // the transcript is addressed by the cwd slug, which survives because the box comes back at the
    // same path. The credential must NOT travel: the box is re-seeded with auth from the sandbox.
    // The transcript is already on the HOST — bound in from box_state, so it survives the sandbox
    // dying, an OOM or a hand-run `sbx rm` included.
    let host_transcript = PathBuf::from(box_state(&skein::util::Name::new(BOX).unwrap()))
        .join("claude-projects/-boxes-web-main-tree/sess.jsonl");
    assert_eq!(
        fs::read_to_string(&host_transcript)
            .expect("the conversation must be readable from the host")
            .trim(),
        "{\"type\":\"user\"}",
        "the box wrote its transcript into VM-local disk, where a crash would take it"
    );
    // And the credential did NOT follow it out: only the record directories are host-bound.
    assert!(
        !PathBuf::from(box_state(&skein::util::Name::new(BOX).unwrap()))
            .join("claude-projects/.credentials.json")
            .exists()
            && !fs::read_dir(box_state(&skein::util::Name::new(BOX).unwrap()))
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().contains("credential")),
        "host-binding the record must not drag the credentials out with it"
    );

    // ---- the fleet is named from here on ----
    // A resize used to be driven here, against a box with no repo, to show the sandbox was not
    // destroyed when a box could not be saved. Both callers of that resize refused before reaching
    // it, so it ran nowhere but here, and it went with SKEIN-1811. The name it configured stays.
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..load_config()
    })
    .unwrap();
    // The fleet's name is left set from here on. This used to blank it — harmless while an address
    // for another sandbox merely grew an `sbx exec` prefix — and blanking it now names a DIFFERENT
    // sandbox: `load_config` repairs an empty name to the default (SKEIN-484), and `Place` refuses
    // an address for any sandbox but the one this process is standing in, because there is no `sbx`
    // hop left to reach one with (SKEIN-576). Every call below addresses this fixture's fleet.

    // ---- liveness, without entering anything ----
    let sock = box_sock(&skein::util::Name::new(BOX).unwrap());
    assert!(
        sh(&format!(
            "tmux -S {sock} has-session -t skein-agent && echo yes"
        )) == "yes",
        "the socket sits outside the private mounts so the fleet can be listed from outside"
    );

    // ---- teardown through skein's own lifecycle, not a hand-rolled kill ----
    // stop_box used to run `sbx stop <box>`, which for a shared box either misses or stops an
    // unrelated sandbox carrying the same name. It must reach this box's server instead.
    stop_box(
        &skein::util::Name::new(BOX).unwrap(),
        skein::reports::StopReason::Cockpit,
    )
    .expect("stop the box");
    for _ in 0..40 {
        if !Path::new(&format!("/proc/{anchor}")).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !Path::new(&format!("/proc/{anchor}")).exists(),
        "killing the server must end the box"
    );
    forget_place(BOX);
    assert!(
        place_of(&skein::util::Name::new(BOX).unwrap()).is_none(),
        "a forgotten box must resolve to nothing, not to a dead namespace — and not to a sandbox \
         named after it, which was the per-VM model and is gone"
    );
}

/// Two boxes with no cgroup to kill, `web-main`'s record from an earlier boot of the sandbox, so
/// neither the kill nor the sweep of a stop reaches its session (SKEIN-2062). Whatever is left of
/// them is ended by pid when this goes, since a session can be left without its socket.
struct Unaddressed {
    fleet: super::realbox::RealFleet,
    name: skein::util::Name,
    /// `web-main`'s server, and `web-other`'s.
    server: u32,
    other: u32,
}

impl Unaddressed {
    fn in_fleet(fleet: super::realbox::RealFleet) -> Unaddressed {
        let name = skein::util::Name::new("web-main").unwrap();
        fleet
            .start("web-other", None, &[], "true")
            .place(&fleet.sandbox_home);
        let other = shared_record("web-other").expect("placed").ns_pid;
        // With a process that left the session and ignores a polite end.
        fleet
            .start(
                "web-main",
                None,
                &[],
                "setsid bash -c 'trap \"\" TERM; while :; do sleep 0.5; done; : strayed' \
                 </dev/null >/dev/null 2>&1 &",
            )
            .place(&fleet.sandbox_home);
        fleet.report("web-main");
        let placed = shared_record("web-main").expect("placed");
        let server = placed.ns_pid;
        record_place(
            "web-main",
            &PlaceRecord {
                generation: "an-earlier-boot".into(),
                ..placed
            },
        )
        .unwrap();
        let made = Unaddressed {
            fleet,
            name,
            server,
            other,
        };
        assert_eq!(made.servers(), made.both(), "each box is one session");
        assert!(made.strayed(), "nothing left the session");
        made
    }

    fn both(&self) -> Vec<u32> {
        let mut both = vec![self.server, self.other];
        both.sort();
        both
    }

    fn servers(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = common::processes_under(&self.fleet.root)
            .into_iter()
            .map(|p| p.0)
            .filter(|pid| {
                fs::read_to_string(format!("/proc/{pid}/comm"))
                    .is_ok_and(|c| c.starts_with("tmux: server"))
            })
            .collect();
        pids.sort();
        pids
    }

    fn strayed(&self) -> bool {
        common::processes_under(&self.fleet.root)
            .iter()
            .any(|p| p.1.contains(": strayed"))
    }

    fn stop(&self) -> Result<(), String> {
        stop_box(&self.name, skein::reports::StopReason::Cockpit)
    }

    fn start(&self) -> Result<String, String> {
        sandbox_itself(FLEET).exec(
            &session_script(&self.name, "skein-agent", "exec sleep 300"),
            Duration::from_secs(60),
        )
    }

    fn sock(&self) -> PathBuf {
        PathBuf::from(box_sock(&self.name))
    }

    /// The box moves its own `/tmp` aside, so no process can be shown to be its own.
    fn hide_tmp(&self, hidden: bool) {
        let tmp = self.fleet.box_root("web-main").join("tmp");
        let aside = self.fleet.box_root("web-main").join("tmp.aside");
        match hidden {
            true => fs::rename(&tmp, &aside).unwrap(),
            false => fs::rename(&aside, &tmp).unwrap(),
        }
    }
}

impl Drop for Unaddressed {
    fn drop(&mut self) {
        for (pid, argv) in common::processes_under(&self.fleet.root) {
            let server = fs::read_to_string(format!("/proc/{pid}/comm"))
                .is_ok_and(|c| c.starts_with("tmux: server"));
            if server || argv.contains(": strayed") {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
        }
    }
}

const NOT_ENDED: &str = "skein could not end web-main's session, which still answers";

/// **A stop ends the box's session even when its record does not address it** (SKEIN-2062), with
/// what left the session, and the start after it makes the one session there then is.
///
/// What would make it fail: the stop not ending the server that answers at the socket (it fails,
/// and the start is refused); ending that server alone (what strayed goes on running).
#[test]
fn a_stop_ends_a_session_its_record_does_not_address() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux");
    }
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER", common::NO_DOCKER);
    let b = Unaddressed::in_fleet(super::realbox::RealFleet::realbox("stop-unaddressed"));
    b.stop().expect("the box's own session is ended");
    anchor_gone(b.server);
    assert!(!b.strayed(), "the stop left a process of the box running");
    assert!(!b.sock().exists(), "an ended session's socket was kept");
    let new = anchor_from_launch(&b.start().expect("the box starts again")).expect("an anchor");
    let mut expected = vec![new, b.other];
    expected.sort();
    assert_eq!(
        b.servers(),
        expected,
        "the box is not one session, the new one"
    );
}

/// **A stop signals nothing it cannot show to be the box's own, says it ended nothing, and keeps
/// the socket**, which is all a start asks, so there is no second session (SKEIN-2062). First the
/// box's own session once the box has hidden what shows it; then another box's server, at the
/// socket's own name and behind a link. A link is taken away; the server it led to stays. And a
/// socket whose session died by itself stops as before.
///
/// What would make it fail: a server ended on the kernel's word for its pid alone (the other box
/// dies); the socket removed whatever answers it (two sessions); the stop answering success.
#[test]
fn a_stop_signals_nothing_that_is_not_shown_to_be_the_boxs_own() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux");
    }
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER", common::NO_DOCKER);
    let b = Unaddressed::in_fleet(super::realbox::RealFleet::realbox("stop-not-own"));
    let theirs = PathBuf::from(box_sock(&skein::util::Name::new("web-other").unwrap()));

    b.hide_tmp(true);
    let stopped = b.stop();
    let again = b.start();
    assert_eq!(
        b.servers(),
        b.both(),
        "a start after a stop that ended nothing made a second session: {again:?}"
    );
    assert_eq!(stopped, Err(NOT_ENDED.to_string()));
    let refused = again.expect_err("the box is running, so its start is refused");
    assert!(refused.contains("web-main is already running"), "{refused}");
    assert_eq!(ensure_box_session(&b.name), Err(NOT_ENDED.to_string()));
    b.hide_tmp(false);

    let aside = b.sock().with_extension("aside");
    fs::rename(b.sock(), &aside).unwrap();
    fs::hard_link(&theirs, b.sock()).unwrap();
    let stopped = b.stop();
    assert_eq!(b.servers(), b.both(), "the stop ended another box's server");
    assert_eq!(stopped, Err(NOT_ENDED.to_string()));
    fs::remove_file(b.sock()).unwrap();
    std::os::unix::fs::symlink(&theirs, b.sock()).unwrap();
    let stopped = b.stop();
    assert_eq!(
        b.servers(),
        b.both(),
        "the stop followed a link to another box's server and ended it"
    );
    assert_eq!(stopped, Ok(()));
    assert!(!b.sock().is_symlink(), "the link was kept");
    fs::rename(&aside, b.sock()).unwrap();

    // The session dies by itself and leaves its socket.
    let _ = Command::new("kill")
        .args(["-KILL", &b.server.to_string()])
        .status();
    anchor_gone(b.server);
    assert!(b.sock().exists(), "a killed server leaves its socket");
    b.stop().expect("there is nothing left to end");
    assert!(!b.sock().exists(), "a dead session's socket was kept");
    b.start().expect("a dead session's box starts again");
}

/// **A destroy ends the session before it deletes the box, and deletes nothing of a box whose
/// session it cannot end** (SKEIN-2062): deleted under it, the session went on running with no box.
///
/// What would make it fail: the destroy deleting whatever the session's ending said (the root goes
/// with the server running); `destroy_box` not reading what the script said (it answers success and
/// forgets the box); the destroy not ending the server that answers (the second one fails).
#[test]
fn a_destroy_ends_the_session_first_and_deletes_nothing_while_it_runs() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux");
    }
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        // A destroy is reported to the warden; nothing listens here.
        .set("SKEIN_WARDEN", "127.0.0.1:1");
    let b = Unaddressed::in_fleet(super::realbox::RealFleet::realbox("destroy-unaddressed"));
    let root = b.fleet.box_root("web-main");

    b.hide_tmp(true);
    let destroyed = destroy_box(&b.name);
    assert!(
        root.join("home").is_dir() && b.sock().exists(),
        "a box whose session still runs was deleted: {destroyed:?}"
    );
    assert_eq!(destroyed, Err(NOT_ENDED.to_string()));
    assert!(
        shared_record("web-main").is_some(),
        "a box that is still there was forgotten"
    );
    b.hide_tmp(false);

    let destroyed = destroy_box(&b.name);
    assert_eq!(
        b.servers(),
        [b.other],
        "the destroyed box's session is still running: {destroyed:?}"
    );
    destroyed.expect("the box is destroyed");
    assert!(!root.exists() && !b.strayed());
}

/// **A first start that fails after its session came up and before it was recorded leaves nothing
/// that the next start, or a delete, cannot end** (SKEIN-2073). The record cannot be written because
/// a directory is where it goes.
///
/// What would make it fail: the next start keeping the session it finds (it is refused, for want of
/// a placement record); the delete forgetting the failed start alone (the session goes on running
/// with no row on the board).
#[test]
fn a_session_a_failed_start_left_unrecorded_is_ended_by_the_next_start_or_a_delete() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/git/python3");
    }
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        // A destroy is reported to the warden; nothing listens here.
        .set("SKEIN_WARDEN", "127.0.0.1:1");
    let fleet = super::realbox::RealFleet::realbox("unrecorded");
    let store = fleet.store("demo");
    ensure_probe_in(&store).expect("seed the store's scripts");
    let repo = Repo {
        id: "demo".into(),
        source: write_remote(&fleet.root),
        store: store.to_string_lossy().into_owned(),
        ..Default::default()
    };
    save_repos(std::slice::from_ref(&repo)).expect("register the repo");
    plant_claude_rollout();
    let start = |name: &skein::util::Name| {
        start_box(
            name,
            &repo,
            "",
            "exec sleep 300",
            skein::place::Purpose::Manual,
        )
    };
    let servers = || -> Vec<u32> {
        common::processes_under(&fleet.root)
            .into_iter()
            .map(|p| p.0)
            .filter(|pid| {
                fs::read_to_string(format!("/proc/{pid}/comm"))
                    .is_ok_and(|c| c.starts_with("tmux: server"))
            })
            .collect()
    };
    let left_unrecorded = |name: &skein::util::Name| -> u32 {
        let record = skein::state::places::record(&skein::config::skein_home(), name);
        fs::create_dir_all(record.join("in-the-way")).unwrap();
        let why = start(name).expect_err("the start cannot record the box");
        fs::remove_dir_all(&record).unwrap();
        let left: Vec<u32> = servers()
            .into_iter()
            .filter(|pid| {
                fs::read(format!("/proc/{pid}/cmdline"))
                    .is_ok_and(|c| String::from_utf8_lossy(&c).contains(&box_sock(name)))
            })
            .collect();
        assert_eq!(
            left.len(),
            1,
            "no session was left, so this is not it: {why}"
        );
        assert!(shared_record(name).is_none());
        left[0]
    };

    let again = skein::util::Name::new("demo-again").unwrap();
    let left = left_unrecorded(&again);
    let started = start(&again);
    let record = shared_record(&again);
    let stopped = stop_box(&again, skein::reports::StopReason::Cockpit);
    started.expect("the next start brings the box up");
    let anchor = record.expect("and records it").ns_pid;
    assert_ne!(anchor, left, "the next start kept the session it found");
    anchor_gone(left);
    stopped.expect("and it can be stopped");
    anchor_gone(anchor);

    let gone = skein::util::Name::new("demo-gone").unwrap();
    let left = left_unrecorded(&gone);
    destroy_box(&gone).expect("the failed create is removed");
    let still = servers();
    if still.contains(&left) {
        let _ = Command::new("kill")
            .args(["-KILL", &left.to_string()])
            .status();
    }
    assert_eq!(
        still,
        Vec::<u32>::new(),
        "the deleted box's session is still running"
    );
    assert!(
        !std::path::Path::new(&skein::fleet::box_root(&gone)).exists(),
        "the deleted box's folder is still there"
    );
}

/// **A box stopped at any step of its first start is a stopped box with nothing running, and deleting
/// it frees its name** (SKEIN-2066, SKEIN-2180), against the real launcher and the real teardown.
///
/// A step can end before the stop is heard, so the start may also have brought the box up; what is
/// asked of the box afterwards is the same. What would make it fail: a session or a process of the
/// start left running, a start kept as a failed one, or its folder left by the delete.
#[test]
fn a_box_stopped_while_it_starts_runs_nothing_and_its_delete_frees_its_name() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/git/python3");
    }
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        // A destroy is reported to the warden; nothing listens here.
        .set("SKEIN_WARDEN", "127.0.0.1:1");
    let fleet = super::realbox::RealFleet::realbox("startstopped");
    let store = fleet.store("demo");
    ensure_probe_in(&store).expect("seed the store's scripts");
    let repo = Repo {
        id: "demo".into(),
        source: write_remote(&fleet.root),
        store: store.to_string_lossy().into_owned(),
        ..Default::default()
    };
    save_repos(std::slice::from_ref(&repo)).expect("register the repo");
    plant_claude_rollout();
    let name = skein::util::Name::new("demo-stopped").unwrap();
    let root = std::path::PathBuf::from(skein::fleet::box_root(&name));
    for step in ["clone", "launch", "provision"] {
        skein::fleet::admit_new_box(&name, "demo")
            .map(drop)
            .unwrap_or_else(|why| panic!("{step}: the name is taken: {why:?}"));
        let start = std::thread::spawn({
            let (name, repo) = (name.clone(), repo.clone());
            move || {
                start_box(
                    &name,
                    &repo,
                    "",
                    "exec sleep 300",
                    skein::place::Purpose::Manual,
                )
            }
        });
        let until = Instant::now() + Duration::from_secs(300);
        while !start.is_finished()
            && !skein::fleet::start_step_now(&name).is_some_and(|now| now.step == step)
        {
            assert!(Instant::now() < until, "the start never got to {step}");
            std::thread::sleep(Duration::from_millis(5));
        }
        let asked = Instant::now();
        skein::sandbox::stop_box_or_its_start(&name, skein::reports::StopReason::Cockpit)
            .unwrap_or_else(|why| panic!("{step}: {why}"));
        let took = asked.elapsed();
        if let Err(why) = start.join().unwrap() {
            assert_eq!(why, skein::fleet::stopped_meanwhile(&name), "{step}");
        }
        assert!(took < Duration::from_secs(60), "{step}: it took {took:?}");
        assert_eq!(skein::fleet::start_failure_now(&name), None, "{step}");
        assert!(!skein::fleet::start_in_progress(&name), "{step}");
        let row = skein::board::load_views()
            .into_iter()
            .find(|row| row.name == name.as_str())
            .unwrap_or_else(|| panic!("{step}: the box has no row"));
        assert_eq!(row.state, "stale", "{step}");
        let left: Vec<_> = common::processes_under(&root);
        assert!(left.is_empty(), "{step}: still running: {left:?}");

        assert_eq!(destroy_box(&name), Ok(None), "{step}");
        assert!(!root.exists(), "{step}: its folder is still there");
    }
}

/// **A restart that nobody has a terminal waiting on leaves the box up with its agent open**: the
/// whole of `restart_box_and_reopen` against a real box and its real tmux server, which is what the
/// rollout runs.
///
/// What would make it fail: the reopen taking the just-started box's want of an agent session for a
/// failure (tmux exits 1 with "can't find session", SKEIN-2067), when it says the agent was not
/// reopened; the old session kept (the same anchor); or the agent never started.
#[test]
fn a_restart_with_nobody_waiting_leaves_the_box_up_with_its_agent_open() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/git/python3");
    }
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_WARDEN", "127.0.0.1:1");
    let fleet = super::realbox::RealFleet::realbox("reopened");
    let store = fleet.store("demo");
    ensure_probe_in(&store).expect("seed the store's scripts");
    let repo = Repo {
        id: "demo".into(),
        source: write_remote(&fleet.root),
        store: store.to_string_lossy().into_owned(),
        ..Default::default()
    };
    save_repos(std::slice::from_ref(&repo)).expect("register the repo");
    // An agent that stays, as one does: the fixture's own says its version and exits, and its session
    // would end with it.
    plant_claude_that("[ \"$1\" = --version ] || exec sleep 300");
    let name = skein::util::Name::new("demo-main").unwrap();
    start_box(
        &name,
        &repo,
        "",
        "exec sleep 300",
        skein::place::Purpose::Manual,
    )
    .expect("the box starts");
    let before = shared_record(&name).expect("its record").ns_pid;

    let restarted =
        skein::sandbox::restart_box_and_reopen(&name, skein::reports::StopReason::Restart);
    let after = shared_record(&name).map(|r| r.ns_pid);
    let open = sh(&format!(
        "tmux -S {} list-sessions -F '#{{session_name}}' 2>&1 | sort",
        box_sock(&name)
    ));
    let stopped = stop_box(&name, skein::reports::StopReason::Cockpit);

    if let Err(why) = restarted {
        panic!("the restart: {why}");
    }
    assert_ne!(after, Some(before), "the box was not restarted");
    assert_eq!(open, "skein-agent\nskein-shell", "what the box has open");
    stopped.expect("and it can be stopped");
    anchor_gone(after.unwrap());
}
