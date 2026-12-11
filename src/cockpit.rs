//! The page, and the joins between what the server sends and what the page reads.
//!
//! The page is one HTML file compiled into the binary, and it is here rather than in
//! `skein-server` for a reason the tests below make concrete: **nothing in the language connects a
//! field the server serialises to the name the page reads.** Rename one side and the feature does
//! not break loudly — the button never appears, the voice goes quiet — which looks exactly like
//! "nothing needed you", the state these features exist to distinguish from silence.
//!
//! So each join is asserted, in both directions, next to the asset that carries it. The browser
//! smoke tests cannot cover most of them (their fixture box belongs to no repo, so the flags are
//! always false), which is why these are here and not left to a reader.
//!
//! **Two kinds of assertion live in these tests, and they are not the same kind.**
//!
//! A **wire** assertion — "the page reads `b.foreign`", "the page reads `r.mem_anon`" — is about a
//! join between two languages, and nothing but a string match can make it. Those stay, and belong
//! here.
//!
//! A **logic** assertion — "voice and alerts are independent switches", "the keyboard shortcut does not
//! fire in a text field" — was a string match standing in for a test, because the function could not
//! be imported. Those are retired: the decisions live in `cockpit/src` and are asserted by *calling*
//! them. What is left of them here is the **join** — that the page still asks — which is the same
//! kind of assertion as the wire ones and is made the same way.
//!
//! The split that made it possible is worth stating, because it is what "not pure" actually meant:
//! deciding *what should happen* takes its inputs as arguments and returns a value; doing it needs a
//! mouth, a notification permission, and a focused element. Only the first half moved.
//!
//! The vendored scripts stay in the binary: they are bytes to hand out, and no join runs through
//! them.

/// The cockpit page (SKEIN-1587), served at `/`. One owner, so the server and the tests below
/// cannot disagree about which bytes are the page.
///
/// Assembled from `src/web/next/` by `cockpit/build.mjs` and committed, like [`BUNDLE`]: edit the
/// parts, not this file, and `the_cockpit_bundle_is_not_stale` fails when the two disagree. It
/// kept the name it had while it was served at `/next` beside the old page, which the swap
/// deleted (SKEIN-1734).
pub const NEXT: &str = include_str!("web/next.html");

/// The cockpit's pure functions, built from `cockpit/src` by `cockpit/build.mjs`.
///
/// Embedded like the vendored scripts, because it is the same kind of thing: bytes the page needs.
/// It lives in a directory of modules rather than in the page because a function that cannot be
/// imported cannot be tested except by reimplementing it — and a reimplementation agrees with the
/// code right up until one of them changes, which is the failure `src/board.rs` has string-matching
/// assertions for.
pub const BUNDLE: &str = include_str!("web/vendor/cockpit.js");

#[cfg(test)]
mod tests {
    use super::*;

    /// The browser's box-name rule and skein's are the same rule, checked by running both.
    ///
    /// `cockpit/src/naming.mjs` is a **mirror** of `util::slug` and `repos::box_name`, and a mirror
    /// is a thing that drifts. The alternative was asking the server for the name while somebody
    /// types, which is a round trip per keystroke to compute a string neither end disagrees about —
    /// and the alternative to that is a placeholder shaped like a name, which is how you end up with
    /// a box called `thing-<branch>`.
    ///
    /// So it is checked rather than trusted: node evaluates the committed bundle over a list of
    /// cases and Rust evaluates its own, and they are compared. Skipped where node is absent, like
    /// the staleness check above.
    #[test]
    fn the_browser_names_a_box_the_way_skein_does() {
        let cases = [
            "feat/auth",
            "feat/auth/v2",
            "user@host~weird",
            "keep.dots_and-dashes",
            "/leading/and/trailing/",
            "a///b",
            "///",
            "",
            "caffè",
            "日本語",
            "WIP: try 2",
            "release/2026.08.21",
        ];
        let script = format!(
            "{BUNDLE}\nconst cases = {};\nconsole.log(cases.map(c => boxNameFor('demo', c)).join('\\n'));",
            serde_json::to_string(&cases).unwrap()
        );
        let ran = node_eval(&script);
        let Ok(out) = ran else {
            crate::testutil::skip("no node on this machine to run the cockpit bundle");
            return;
        };
        assert!(
            out.status.success(),
            "the bundle would not run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let theirs: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect();
        let ours: Vec<String> = cases
            .iter()
            .map(|c| crate::repos::box_name("demo", c))
            .collect();
        assert_eq!(
            theirs, ours,
            "the browser would create a box under a different name than skein gives it"
        );
    }

    /// Run `script` in node, handed over on stdin rather than as `node -e <script>`. The script
    /// carries the whole bundle (150 KB and growing), and Linux refuses any single argument over
    /// 32 pages: 512 KB on this 16 KB-page arm box, but 128 KB on CI's x86 runners. There the
    /// spawn failed with E2BIG, which these tests read as "no node" and skipped, and the no-skip
    /// run in CI's coverage job refused them (runs 48457149490, 48474880676).
    fn node_eval(script: &str) -> std::io::Result<std::process::Output> {
        use std::io::Write;
        let mut child = std::process::Command::new("node")
            .arg("-")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(script.as_bytes())?;
        child.wait_with_output()
    }

    /// Run `call` against the served bundle in node, with `rows` bound to the JSON the server
    /// sends. `None` where node is absent.
    fn run_bundle(rows: &[crate::queue::Row], call: &str) -> Option<String> {
        let json = serde_json::to_string(rows).unwrap();
        let script = format!("{BUNDLE}\nconst rows = {json};\nprocess.stdout.write({call});");
        let out = node_eval(&script).ok()?;
        assert!(
            out.status.success(),
            "the bundle would not run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8(out.stdout).unwrap())
    }

    fn decision_row(source: crate::queue::Source, name: &str, headline: &str) -> crate::queue::Row {
        crate::queue::Row {
            source,
            need: crate::queue::Need::You,
            repo: "web".into(),
            name: name.into(),
            headline: headline.into(),
            state: "waiting".into(),
            waiting_secs: Some(60),
            url: String::new(),
            fix: String::new(),
            blocked: String::new(),
            disk: None,
            permission: None,
            rule: None,
            why: String::new(),
            id: String::new(),
            asked: String::new(),
        }
    }

    /// **A disk ask's card sends back the ask the server drew it from**, on the row the server
    /// really sends (SKEIN-1425): `Source::Disk` spelled `disk`, and `disk.id` and `disk.mb` on
    /// the wire where the card's buttons read them.
    ///
    /// What would make it fail: `Source::Disk` renamed on either side, `Row::disk` or its fields
    /// renamed, or the card not carrying them on both buttons.
    #[test]
    fn a_disk_card_sends_back_the_ask_the_server_drew_it_from() {
        let mut disk = decision_row(
            crate::queue::Source::Disk,
            "web-main",
            "asks for 20 GB disk (now 10 GB, using 12.6 GB)",
        );
        disk.why = "the index is 14G".into();
        disk.disk = Some(crate::queue::DiskRef {
            id: "d-0000aaaa".into(),
            mb: 20480,
        });
        // Drawn as an Inbox item and answered from it (SKEIN-1731). Both answers post the ask's
        // own id and size back to the box's `disk-ask` route.
        let Some(sent) = run_bundle(
            &[disk],
            "JSON.stringify(inboxAnswers(inboxItems(rows)[0], null).choices.map(c => c.send))",
        ) else {
            crate::testutil::skip("no node on this machine to run the cockpit bundle");
            return;
        };
        for approve in ["true", "false"] {
            assert!(
                sent.contains(&format!(
                    "{{\"url\":\"/api/boxes/web-main/disk-ask\",\"method\":\"POST\",\
                     \"body\":{{\"id\":\"d-0000aaaa\",\"mb\":20480,\"approve\":{approve}}}}}"
                )),
                "/next's Inbox does not send the disk ask back: {sent}"
            );
        }
        assert!(
            NEXT.contains("inboxAnswers("),
            "/next does not answer from the bundle"
        );
    }

    fn rows_of_disk() -> Vec<crate::queue::Row> {
        let mut disk = decision_row(
            crate::queue::Source::Disk,
            "web-main",
            "asks for 20 GB disk (now 10 GB, using 12.6 GB)",
        );
        disk.disk = Some(crate::queue::DiskRef {
            id: "d-0000aaaa".into(),
            mb: 20480,
        });
        vec![disk]
    }

    /// **There is no rebuild button, and no condition under which one appears** (SKEIN-467).
    ///
    /// It used to be a gate: `api_health` merged a `deployment` object onto the health report and
    /// the page branched on its `in_fleet`, hiding the destructive row until the server said
    /// pressing it was safe. That gate was the module's own failure mode at its worst — nothing in
    /// the language connected the two names, so renaming one end did not break loudly; it silently
    /// restored a button whose press destroys the machine skein is running on and then reports
    /// `resize failed:` at the moment the destroy irreversibly worked.
    ///
    /// The gate is gone because the thing it was gating on is (SKEIN-576), and this is the stronger
    /// property in its place: **the control is absent, not conditional.** `docs/architecture.md`
    /// §7.5 puts fleet lifecycle outside the fleet permanently — create and destroy both kill
    /// skein, and a resize is a destroy followed by a create — so there is no deployment for the
    /// button to be safe in and nothing for the page to ask.
    ///
    /// Asserted as absences on both sides, which is what makes this hold: a button reintroduced
    /// with any wiring at all fails here, and so does a server that starts reporting a deployment
    /// for a page to branch on again.
    ///
    /// Fails if the rebuild control comes back, if nothing stands in its place, or if the two
    /// sentences `/api/fleet/plan` carries stop being sent or stop being read.
    #[test]
    fn no_deployment_decides_whether_the_fleet_can_be_rebuilt_from_here() {
        let server = crate::testutil::server_source();
        // The wire the gate ran on, gone at the source.
        for sent in ["\"deployment\"", "\"in_fleet\"", "\"implies\""] {
            assert!(
                !server.contains(sent),
                "/api/health is reporting {sent} again — a page that can read where skein runs is \
                 a page that can offer a rebuild on the strength of it"
            );
        }
        // The affordance itself, absent — the id, the button, and the handler that pressed it.
        for gone in [
            r#"id="set-resize-field""#,
            r#"id="set-resize""#,
            "function resizeFleet",
            "applyDeployment",
        ] {
            assert!(
                !NEXT.contains(gone),
                "`{gone}` is back: pressing it destroys the sandbox this page is served from, and \
                 the last thing rendered would be `resize failed:`"
            );
        }
        // And something still stands in its place, or the pane is a dead end: a person who came
        // here to change fleet memory has to leave knowing what to do instead. That is Settings →
        // Fleet's host row (`src/web/next/fleetset.js`), drawn from `fleetHostLine`.
        assert!(
            NEXT.contains("Making it again is a job for the host")
                && NEXT.contains("const host = fleetHostLine(FS.plan);"),
            "nothing takes the rebuild row's place, so the pane offers nothing at all"
        );
        // The two sentences `/api/fleet/plan` has always carried. `why` is why sbx could not be
        // asked — in-fleet the correct answer rather than a fault — and without it an `exists` of
        // null reads as a screen that failed to load.
        assert!(
            server.contains("\"why\": skein::sbx::fleet_failure()"),
            "the plan stopped carrying why sbx could not be asked"
        );
        assert!(
            BUNDLE.contains("p.why"),
            "the page never renders why sbx could not be asked"
        );
        assert!(
            server.contains("\"lifecycle_refusal\"") && BUNDLE.contains("p.lifecycle_refusal"),
            "the in-fleet row has no lines to run on the host, which is the whole of what it can \
             usefully say"
        );
    }

    /// **There is no create-fleet dialog, and no field on the wire that could open one**
    /// (SKEIN-627).
    ///
    /// The same shape as the rebuild button above, arrived at the same way. The dialog opened on
    /// exactly one condition — `fleetPlan.exists === false`, which the page's own comment called
    /// "the only state that means 'there is none'" — and `/api/fleet/plan` fed that from
    /// `fleet::fleet_exists`. In-fleet that function is `(sandbox == fleet_sandbox()).then_some(true)`:
    /// `Some(true)` for the fleet this process is standing in, `None` for every other name, and no
    /// `Some(false)` at all. Skein's own fleet exists by construction, and it cannot see the machine
    /// to answer about a second one — so the dialog could not open, and nobody ever met it.
    ///
    /// Asserted as absences on both sides, because that is what stops it coming back by halves: a
    /// page that grows the markup again fails here even with no server field to open it on, and a
    /// server that starts sending `exists` again fails here even with no dialog to read it.
    ///
    /// **`/api/fleet/create` is deliberately NOT in this list.** Creating a *differently-named*
    /// sandbox is still coherent — the warden is on the host with the capability — and the owner's
    /// decision on SKEIN-627 declined that reading without refuting it. What went is the sizing
    /// surface, not the route.
    ///
    /// These are substring matches over the page, so the page's own **prose** must not spell them
    /// either. That is not an accident to work around: the first draft of this test failed on a
    /// comment explaining the deleted gate, and a comment that spells out a live-looking branch is
    /// the thing a reader has to check anyway. Describe what went; do not write it out.
    #[test]
    fn no_field_on_the_wire_can_offer_to_create_the_fleet_skein_is_inside() {
        let server = crate::testutil::server_source();
        assert!(
            !server.contains("\"exists\": exists"),
            "/api/fleet/plan is reporting `exists` again — the only value it can carry in here is \
             `Some(true)`, and the one branch that ever read it opened a dialog for a state that \
             cannot arise"
        );
        // The dialog itself: the modal, the handlers that opened and submitted it, and the fields
        // whose only reader was `openFleetNew`.
        for gone in [
            r#"id="fleetnew""#,
            "function openFleetNew",
            "function closeFleetNew",
            "async function createFleet",
            r#"id="fn-memory""#,
            r#"id="fn-mem-of""#,
            r#"id="fn-cpu-of""#,
        ] {
            assert!(
                !NEXT.contains(gone),
                "`{gone}` is back: it belongs to a dialog that opens on `exists === false`, which \
                 an in-fleet skein can never report about its own fleet"
            );
        }
        // And the launch is not gated on it. This is the half that mattered to a person: with the
        // gate still in the page and the field gone from the wire, `fleetPlan.exists === false`
        // would simply never be true — silently right, for a reason nothing states.
        assert!(
            !NEXT.contains("fleetPlan.exists") && !NEXT.contains("plan.exists"),
            "launching a box still branches on `fleetPlan.exists`, which no longer exists on the \
             wire — a gate that is passed because its input is missing is not a gate"
        );
    }

    /// The CPU controller is delegated wherever a weight is written, or the weight lands nowhere.
    ///
    /// `cpu.weight` on a child exists only if the parent handed the controller down, and a write to
    /// a file that does not exist is silently nothing — so a delegation that stopped mentioning
    /// `+cpu` would leave containers weighing whatever the default is, with the launcher looking
    /// like it had set them.
    #[test]
    fn the_cpu_controller_reaches_the_cgroup_whose_weight_is_set() {
        let launcher = include_str!("box-session.sh");
        assert!(
            launcher.contains(r#"echo "+memory +pids +cpu" > "$1/cgroup.subtree_control""#),
            "the cpu controller is not delegated, so `cpu.weight` has nowhere to land"
        );
        assert!(
            launcher.contains("/sys/fs/cgroup/skein/containers/cpu.weight"),
            "nothing weighs the containers against the boxes"
        );
    }

    /// The launcher covers the two shared `/run` directories, and says why it leaves the third.
    ///
    /// Every cover in that script is about a path skein chose; `/run` is not one, and everything
    /// under it is shared because every box is the same uid. `/run/user/<uid>` is empty today, which
    /// is exactly when closing it costs nothing, and `/run/secrets` is world-writable.
    ///
    /// `/run/docker.sock` is deliberately **not** covered — skein points the sandbox's dockerd at
    /// the workload cgroup so containers a box starts are accounted for — and the assertion is that
    /// the script keeps *saying* so, because an unexplained gap in a list of covers reads as an
    /// oversight and gets closed by whoever notices it next.
    #[test]
    fn the_launcher_covers_what_run_shares_and_names_what_it_does_not() {
        let launcher = include_str!("box-session.sh");
        assert!(
            launcher.contains(r#"binds+=(--tmpfs "$run_user")"#),
            "the per-user runtime directory is shared by every box and is not covered"
        );
        assert!(
            launcher.contains("binds+=(--tmpfs /run/secrets)"),
            "/run/secrets is world-writable and shared by every box"
        );
        // Under a privileged check, like every other cover — the workshop box is the escape hatch,
        // and it is the one box that has to keep reaching the fleet. Found by walking back from the
        // cover to the nearest guard, because the script has several and splitting on the first one
        // asserts something about a different block.
        let at = launcher.find("run_user=").expect("checked above");
        let guard = launcher[..at]
            .rfind("SKEIN_BOX_PRIVILEGED")
            .expect("the cover is not under any privileged check at all");
        assert!(
            launcher[guard..at].contains("!= \"1\""),
            "the /run covers are under the wrong side of the privileged check, so the workshop box \
             gets them and every ordinary box does not"
        );
        assert!(
            launcher.contains("/run/docker.sock` — **deliberately left reachable**"),
            "the one thing under /run that is left open no longer says that it is on purpose"
        );
    }

    /// **The runtime directory the cover names is the real one** (SKEIN-572).
    ///
    /// `$SKEIN_RUNTIME_DIR` exists so `tests/isolation_bwrap/` can plant a file under the runtime
    /// directory and ask a real namespace whether it is there — which against `/run/user/1000`
    /// would mean writing into the live fleet's own runtime directory, beside running agents' inbox
    /// sockets. A seam like that is only honest while the default is still the path production
    /// uses, and the whole peer-network suite runs through the override: if the fallback drifted,
    /// every one of those tests would keep passing over a directory no box has.
    ///
    /// **What would make this fail:** changing the fallback, or making the variable mandatory —
    /// which would leave production covering nothing, since nothing sets it.
    #[test]
    fn the_run_cover_still_defaults_to_the_real_runtime_directory() {
        let launcher = include_str!("box-session.sh");
        assert!(
            launcher
                .contains(r#"runtime_dir="${SKEIN_RUNTIME_DIR:-/run/user/$(id -u 2>/dev/null || echo 0)}""#),
            "the runtime directory is no longer `/run/user/<uid>` when nobody overrides it, so the \
             cover and every test of it are aimed somewhere production never looks"
        );
    }

    /// **The shell-environment file the launcher covers is the sandbox's real one** (SKEIN-1491).
    ///
    /// `$SKEIN_SHELL_ENV_FILE` exists so `tests/fleet_launch/shellenv.rs` can plant a line in a
    /// file of its own and ask a real box whether it can write or run it; the real file is the
    /// live sandbox's. The same condition as the seam above: honest only while the default is the
    /// path production has.
    ///
    /// **What would make this fail:** changing the fallback, or making the variable mandatory.
    #[test]
    fn the_shell_environment_cover_still_defaults_to_the_sandboxs_own_file() {
        let launcher = include_str!("box-session.sh");
        assert!(
            launcher.contains(
                r#"shell_env_file="${SKEIN_SHELL_ENV_FILE:-/etc/sandbox-persistent.sh}""#
            ),
            "the file the launcher covers is no longer `/etc/sandbox-persistent.sh` when nobody \
             overrides it, so the cover and its test are aimed at a file no sandbox sources"
        );
    }

    /// **Discovery and transport are never independently switchable** (§9.5 R11, SKEIN-572).
    ///
    /// The mount test in `tests/isolation_bwrap/` is the real one — it runs bwrap and asks the
    /// kernel. This is the cheap guard beside it, and it asserts the thing that argv can actually
    /// see: that both binds are made **in one block**, under one condition, rather than 800 lines
    /// apart the way they were when a `--tmpfs` silently severed a channel a comment upstream still
    /// described as shared. And that nothing switches the block off: every box, of every repo, is
    /// on the peer network (SKEIN-1618).
    ///
    /// **What would make this fail:** putting `.claude/sessions` back in `share_paths`, where
    /// nothing would tie it to the socket again; or the block reading `SKEIN_BOX_PEERS` again.
    #[test]
    fn the_peer_networks_two_halves_are_decided_in_one_place() {
        let launcher = include_str!("box-session.sh");
        assert!(
            !launcher.contains(r#"share_paths+=(".claude/sessions")"#),
            "the session registry is shared from `share_paths` again, which is the one place that \
             cannot see whether the socket directory came with it"
        );
        let at = launcher
            .find("peer_socks=")
            .expect("the peer network block is gone, so nothing binds the socket directory back");
        let block = &launcher[at..];
        let end = block
            .find("unset runtime_dir peer_socks")
            .expect("the peer network block has no end");
        let block = &block[..end];
        for bind in [
            r#"binds+=(--bind "$HOME/.claude/sessions" "$HOME/.claude/sessions")"#,
            r#"binds+=(--bind "$peer_socks" "$peer_socks")"#,
        ] {
            assert!(
                block.contains(bind),
                "`{bind}` is not decided with the other half of the peer network, so the two can \
                 drift apart again"
            );
        }
        // No switch: the per-repo one is gone, and a launcher that read it again would take a
        // repo's boxes off a network every other box believes they are on. Looked for as code, so
        // the comment that says the variable is no longer read does not trip it.
        let reads_the_switch = launcher.lines().any(|l| {
            let code = l.split('#').next().unwrap_or("");
            code.contains("SKEIN_BOX_PEERS") || code.contains("SKEIN_PEERS")
        });
        assert!(
            !reads_the_switch,
            "the launcher reads or reports a peer switch again; every box is on the peer network"
        );
    }

    /// The workshop switch names what it grants, in the launcher and on the switch alike (§9.5 R9).
    ///
    /// The risk of this one is not that somebody turns it on by accident — it is that they turn it
    /// on for a reason and then forget which box carries it. So the box says what it is at every
    /// start, and the assertion is that the wording keeps naming the grants rather than drifting
    /// into "workshop box" and a shrug. Two of the three cannot be discovered by using the box: it
    /// holds the fleet agent's token, and the mount cover is off for it — which is what the guards
    /// on the git-token directory and the resize archive lean on.
    ///
    /// **This test is about WORDS, and it was read for years as though it were about delivery**
    /// (SKEIN-846). It greps `box-session.sh` for a line and checks what that line says; it has
    /// nothing to say about whether anybody ever reads it, and for the whole of its green life
    /// nobody did — both production callers pipe the launcher's stderr and drop it on success. The
    /// wording is still worth pinning, so the check stays as it is; what changed is that it no
    /// longer stands alone. Delivery is asserted where delivery happens: `tests/fleet_launch/`
    /// starts real boxes under real bwrap and reads the banner back out of the tmux pane and out of
    /// a real `skein attach`'s stderr, and `tests/isolation_bwrap/` reads it back through
    /// `fleet::notices_from_launch`, the parser skein itself uses. If those go, this one is back to
    /// proving that a string exists in a file.
    #[test]
    fn the_workshop_switch_says_what_it_grants() {
        let launcher = include_str!("box-session.sh");
        let banner = launcher
            .lines()
            .find(|l| l.contains("DEVELOPER box"))
            .expect("a privileged box announces itself at every start");
        for term in [
            // What it is for (SKEIN-1621): skein's own developer box, not "a box with root".
            "skein's DEVELOPER box",
            "debugging skein",
            "every box's files",
            "fleet scope",
            "fleet agent token",
            "mount cover is off",
        ] {
            assert!(
                banner.contains(term),
                "the start-up banner no longer names `{term}`: {banner}"
            );
        }
        // And the switch itself, where the decision is actually made, named for its purpose: a row
        // of the box's settings (`boxSettingRows`, cockpit/src/boxview.mjs).
        assert!(
            BUNDLE.contains("key: \"privileged\", label: \"skein developer box\"")
                && NEXT.contains("boxSettingRows("),
            "the switch is not named as skein's developer box"
        );
        assert!(
            BUNDLE.contains("it reads every other box's credentials and conversations"),
            "the switch no longer says what the box can read"
        );
        // The two grants a person cannot see from inside the box (SKEIN-1763). `/next` draws the
        // hint from `boxSettingRows` in the bundle it loads, so the words are in `BUNDLE`.
        assert!(
            BUNDLE.contains("holds the fleet agent token"),
            "the switch offers a grant it does not name"
        );
        assert!(
            BUNDLE.contains("the mount cover is off for it"),
            "the one term a person cannot discover by using the box is not on the switch"
        );
    }

    /// **The page does not ask the server about a typed path, and says nothing about SSH**
    /// (SKEIN-947, SKEIN-1671).
    ///
    /// Browse needed the HOST's native dialog, a display skein in the fleet does not have
    /// (SKEIN-106), and the typed-path check that replaced it answered for whatever filesystem
    /// skein-server stands on. The SSH key path named a file on the host that skein in the fleet
    /// cannot see, so every answer was about the wrong machine; the owner removed the field, and
    /// the route with it. The sentence that replaced it, about running `ssh-add` on the host, went
    /// when skein stopped speaking SSH to git hosts at all (SKEIN-1671): no key or agent is used by
    /// skein or a box, so a Settings line about one would send the owner to set up something nothing
    /// reads.
    ///
    /// What the add-a-repo form sends — never `store`, which `POST /api/repos` refuses (SKEIN-535)
    /// — is pinned whole by `addRepoBody`'s node test (cockpit/test/addrepo.test.mjs). This test
    /// read the `/v2` form's request literal for the same property until the swap deleted that page
    /// (SKEIN-1734).
    #[test]
    fn the_page_never_asks_about_a_typed_path_or_an_ssh_key() {
        assert!(
            !NEXT.contains("/api/path?"),
            "the page asks the server about a typed path again. `/api/path` is gone (SKEIN-947): it \
             answered for the sandbox's filesystem, not the host a person types a path for"
        );
        assert!(
            !NEXT.contains("id=\"set-sshkey\""),
            "the SSH key path field is back. skein in the fleet cannot read a key file on the host, \
             so whatever it is typed into does nothing (SKEIN-947)"
        );
        assert!(
            !NEXT.contains("id=\"set-sshagent\"") && !NEXT.contains("ssh-add"),
            "the page tells the owner about an SSH key or agent again, and skein speaks only HTTPS \
             to git hosts: nothing reads one (SKEIN-1671)"
        );
        assert!(
            !NEXT.contains("pick-path"),
            "Browse came back — it needs a host display the in-fleet skein cannot have"
        );
    }

    /// The new cockpit at `/next` (SKEIN-1587) speaks the server's words: the terminal socket and
    /// its resize frame, the stream's event names, and the routes its rail and Inbox read.
    ///
    /// A wire join, so a string match is what can make it. Each fails on renaming one side: a
    /// resize frame of another shape leaves every box at 100x30, an event name the stream does not
    /// send leaves the rail frozen, and a route the page no longer asks leaves a view empty.
    #[test]
    fn the_next_cockpit_listens_and_resizes_in_the_words_the_server_uses() {
        for event in ["snapshot", "changed", "behind"] {
            assert!(
                NEXT.contains(&format!("\"{event}\"")),
                "/next ignores the {event} event, so its rail stops updating without saying so"
            );
        }
        assert!(
            NEXT.contains("JSON.stringify({ resize: { cols: s.term.cols, rows: s.term.rows } })"),
            "the resize frame on /next is not the shape the terminal route reads"
        );
        assert!(NEXT.contains("/api/boxes/${encodeURIComponent(name)}/terminal?agent="));
        for route in [
            "\"/api/boxes\"",
            "\"/api/queue\"",
            "\"/api/repos\"",
            "\"/api/fleet/resources\"",
            "\"/api/fleet/claude-limits\"",
            "\"/api/fleet/jobs\"",
            "\"/api/events\"",
            "\"/api/fleet/asks\"",
            "\"/api/fleet/substrate\"",
            "\"/api/fleet/git-grants\"",
            "/transcript?before=",
        ] {
            assert!(NEXT.contains(route), "/next no longer asks {route}");
        }
        assert!(
            NEXT.contains("body.waiting"),
            "/next does not read the queue's rows"
        );
        // The rows the Inbox draws, by the names the server serialises them under — read in the
        // bundle (`cockpit/src/inbox.mjs`), which the page calls. `r.id` and `r.asked` are what an
        // answer is sent back by and where "Leading up to this" is read from (SKEIN-1589).
        assert!(
            NEXT.contains("inboxItems("),
            "/next does not draw the Inbox from the bundle"
        );
        for field in ["r.waiting_secs", "r.headline", "r.id", "r.asked", "r.disk"] {
            assert!(BUNDLE.contains(field), "the Inbox does not read `{field}`");
        }
        // The Claude limits by the names `claude_limits::ClaudeLimits` serialises (SKEIN-1631),
        // read in the bundle (`cockpit/src/limits.mjs`): a rename on either side leaves both
        // gauges at "not read" with nothing failing.
        assert!(
            NEXT.contains("limGauge(NX.limits"),
            "/next does not draw the limits"
        );
        for field in [
            "r.read_at",
            "r.from_box",
            "win.used_percentage",
            "win.resets_at",
            "five_hour",
            "seven_day",
        ] {
            assert!(
                BUNDLE.contains(field),
                "the limit gauges do not read `{field}`"
            );
        }
    }

    /// The box view on `/next` (SKEIN-1593) asks the server's own routes in the server's words.
    ///
    /// Fails on renaming either side: the shell is the terminal route's `shell=1` (terminal.rs),
    /// the whole box is `/files` and `/file` with `scope=box` (`files::Scope::from_query`), the
    /// rules are their own route, and the header reads the row's `failure` and `engine_seen`
    /// (`board::BoxView`) through the bundle's `boxHeadState`.
    #[test]
    fn the_next_box_view_asks_the_routes_the_server_serves() {
        for asked in [
            "/terminal?shell=1",
            "/files?scope=box&path=",
            "/file?scope=box&path=",
            "/transcript?bytes=",
            "/rules`",
            "/settings`",
            "\"/api/sync\"",
            "boxHeadState(",
            "boxSettingWrite(",
            "boxSettingRows(",
        ] {
            assert!(
                NEXT.contains(asked),
                "/next's box view does not ask {asked}"
            );
        }
        for field in [
            "box.failure",
            "box.engine_seen",
            "places.checkout",
            "places.home",
        ] {
            assert!(
                BUNDLE.contains(field),
                "the box view does not read `{field}`"
            );
        }
    }

    /// `/next` is one self-contained document that takes its decisions from the bundle.
    ///
    /// Fails on: a `<script>` left open, a CDN, the fence banner's script dropped, or the rail's
    /// grouping or the palette's matching reimplemented in the page instead of called from
    /// `cockpit/src` (where `cockpit/test/rail.test.mjs` and `palette.test.mjs` test them).
    #[test]
    fn the_next_cockpit_is_one_self_contained_document() {
        assert_eq!(
            NEXT.matches("<script").count(),
            NEXT.matches("</script>").count(),
            "unbalanced <script> tags silently blank the page"
        );
        assert!(NEXT.trim_end().ends_with("</html>"));
        assert!(
            !NEXT.contains("cdn."),
            "the cockpit must work with no network"
        );
        for asset in [
            "/vendor/cockpit.js",
            "/vendor/xterm.js",
            "/vendor/xterm.css",
            "/vendor/addon-fit.js",
            "/vendor/fence.js",
        ] {
            assert!(NEXT.contains(asset), "/next does not load {asset}");
        }
        for called in [
            "railTree(",
            "railOrder(",
            "foldedNote(",
            "paletteMatches(",
            "tabShortcutFor(",
            "shortcutFor(",
            "groupOf",
            "inboxAnswers(",
            "inboxRecord(",
        ] {
            assert!(NEXT.contains(called), "/next does not call {called})");
        }
        for copy in [
            "function railTree",
            "function paletteFuzzy",
            "function groupOf",
            "function inboxAnswers",
        ] {
            assert!(
                !NEXT.contains(copy),
                "/next reimplements `{copy}` instead of calling the bundle's"
            );
        }
    }

    /// The committed bundle is what `cockpit/src` builds, and the committed page is what
    /// `src/web/next` builds.
    ///
    /// `cargo build` does not run node, so the bundle is committed — and a committed build artefact
    /// is one that can go stale silently, which here means a cockpit quietly running last week's
    /// code. So the build is run again and compared. Skipped where node is absent, which keeps a
    /// machine without it able to build skein; CI has node and does not skip.
    #[test]
    fn the_cockpit_bundle_is_not_stale() {
        let checked = std::process::Command::new("node")
            .args(["cockpit/build.mjs", "--check"])
            .output();
        let Ok(out) = checked else {
            crate::testutil::skip("no node on this machine to rebuild the cockpit bundle");
            return;
        };
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The first-run checklist reads the warden by the name the server sends it under.
    ///
    /// A wire assertion. The warden step is information rather than a gate since SKEIN-1184 — the
    /// warden is optional, and without one skein shows the person the command — so what the step
    /// needs is the check's own sentence, which says which of the two routes this fleet is on. If
    /// the field is ever renamed, this fails here rather than as a blank step on a first run.
    #[test]
    fn the_first_run_checklist_reads_the_warden_the_server_reports() {
        assert!(
            NEXT.contains("h.warden.detail"),
            "the first run does not read the warden check's sentence, so it is never told what one \
             adds"
        );
        // `warden_report` ASKS a warden, which a wire-shape assertion has no need to do — and
        // unpinned it asks whatever warden the machine running the suite can reach, which
        // `warden_client` refuses in a test process now (SKEIN-762). Pinned where nothing listens:
        // the shape of the check is the same on the reachable and unreachable arms, which is what
        // makes it safe to assert it from the arm that costs nothing.
        let _g = crate::testutil::env_lock();
        let _warden = crate::testutil::no_warden();
        let json = serde_json::to_string(&crate::health::warden_report()).unwrap();
        assert!(
            json.contains("\"level\"") && json.contains("\"detail\""),
            "the page reads `.level` and `.detail` off this check and the wire carries neither: {json}"
        );
    }

    /// A row ages itself, from the observation rather than from a string the server formatted.
    ///
    /// The stream stopped re-sending a box that only got older, so a page rendering `b.age` would
    /// freeze between real changes and a fleet quiet for ten minutes would say "2m ago" for ever.
    /// This is a wire assertion in both directions: the page must read the field the server sends
    /// (`age_secs`), and must not read the one it no longer maintains.
    #[test]
    fn the_page_ages_a_row_rather_than_reading_a_frozen_string() {
        assert!(
            NEXT.contains("b.age_secs"),
            "the page does not read the observation's age, so it cannot age the row itself"
        );
        assert!(
            !NEXT.contains(".textContent = b.age;") && !NEXT.contains("esc(b.age)"),
            "the page still renders the server's formatted string, which no longer advances"
        );
        // The page sums the age with how long ago the list arrived (`ageNow`,
        // cockpit/src/ago.mjs): each age is drawn with the moment its list arrived, and summed from
        // the two.
        assert!(
            NEXT.contains("agedSpan(b.age_secs, NX.boxesAt,")
                && NEXT.contains("ageNow(secs, Date.now() - at)")
                && NEXT.contains("NX.boxesAt = Date.now();"),
            "the page does not add how long ago the row arrived to its age_secs"
        );
        // And a timer re-draws them between events (SKEIN-1764), from the numbers the age was
        // drawn with, so a quiet fleet's ages still move.
        assert!(
            NEXT.contains("setInterval(tickAges")
                && NEXT.contains("querySelectorAll(\"[data-age-at]\")"),
            "nothing advances the ages, so they move only when something else changes"
        );
    }

    /// The page loads the bundle, and does not carry its own copy of what is in it.
    ///
    /// Two sources of truth is worse than one: the page would keep working while the tested copy
    /// drifted, and every node test would be passing against code nobody runs.
    #[test]
    fn the_page_uses_the_bundle_rather_than_a_second_copy() {
        assert!(
            NEXT.contains("/vendor/cockpit.js"),
            "the page does not load the bundle, so the tested functions are not the ones it runs"
        );
        for gone in [
            "const fmtGB =",
            "const groupOf =",
            "const NEEDS_YOU =",
            "function ago(",
            "function ageNow(",
        ] {
            assert!(
                !NEXT.contains(gone),
                "`{gone}` is still defined in the page as well as in the bundle"
            );
        }
        // And the bundle really does define them, so removing them from the page did not remove
        // them from the product.
        for defined in [
            "const fmtGB =",
            "const groupOf =",
            "const NEEDS_YOU =",
            "function ago(",
            "function ageNow(",
        ] {
            assert!(
                BUNDLE.contains(defined),
                "the bundle is missing `{defined}`"
            );
        }
    }

    /// What the old page's well-formedness test held that the page keeps (SKEIN-1731). The rest
    /// of the frame is in `the_next_cockpit_is_one_self_contained_document`.
    #[test]
    fn the_page_draws_box_glyphs_and_restarts_a_box() {
        assert!(
            NEXT.contains("customGlyphs: true"),
            "the page's terminals draw box glyphs from the font"
        );
        assert!(!NEXT.contains("/vendor/addon-webgl.js"));
        assert!(!NEXT.contains(">Create PR</button>"));
        // A box restarts from its own view (`boxRestartPlan`, cockpit/src/boxview.mjs).
        assert!(
            NEXT.contains("id=\"boxrestartbtn\"") && NEXT.contains("boxRestartPlan("),
            "a box has no restart"
        );
    }
}
