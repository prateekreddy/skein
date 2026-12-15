//! The page, and the joins between what the server sends and what the page reads.
//!
//! The page is one HTML file compiled into the binary, and the bundle of its pure functions beside
//! it. **Nothing in the language connects a field the server serialises to the name the page
//! reads**: rename one side and the feature goes quiet rather than failing.
//!
//! So a join is tested by running it: a value of the server's own type is serialised, the bundle's
//! function is run over it in node, and what it answers is asserted. What the page does with that
//! answer, and which routes it asks, is the browser suites' (`tests/ui/next*.mjs`), which drive the
//! page against a real `skein-server`.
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

/// Run `script` in node, handed over on stdin rather than as `node -e <script>`. The script
/// carries the whole bundle (150 KB and growing), and Linux refuses any single argument over
/// 32 pages: 512 KB on this 16 KB-page arm box, but 128 KB on CI's x86 runners. There the
/// spawn failed with E2BIG, which these tests read as "no node" and skipped, and the no-skip
/// run in CI's coverage job refused them (runs 48457149490, 48474880676).
#[cfg(test)]
pub(crate) fn node_eval(script: &str) -> std::io::Result<std::process::Output> {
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

/// What `expr` evaluates to in node with the bundle loaded, as a string; `None` where there is no
/// node. For a test elsewhere that holds a server rule against the page's: the page's side is asked
/// of the bundle, which is what the page runs, rather than read out of `cockpit/src`.
#[cfg(test)]
pub(crate) fn bundle_says(expr: &str) -> Option<String> {
    let out = node_eval(&format!("{BUNDLE}\nprocess.stdout.write(String({expr}));")).ok()?;
    assert!(
        out.status.success(),
        "the bundle would not run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(String::from_utf8(out.stdout).unwrap())
}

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
            r#ref: String::new(),
            says: String::new(),
            need: crate::queue::Need::You,
            repo: "web".into(),
            name: name.into(),
            headline: headline.into(),
            state: "waiting".into(),
            waiting_secs: Some(60),
            url: String::new(),
            fix: String::new(),
            if_declined: String::new(),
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
    /// really sends (SKEIN-1425): `Source::Disk` spelled `disk`, `disk.mb` and `ref` on the wire
    /// where the card's buttons read them.
    ///
    /// What would make it fail: `Source::Disk` renamed on either side, `Row::disk`, its fields or
    /// `Row::ref` renamed, or the card not carrying them on both buttons.
    #[test]
    fn a_disk_card_sends_back_the_ask_the_server_drew_it_from() {
        let mut disk = decision_row(
            crate::queue::Source::Disk,
            "web-main",
            "asks for 20 GB disk (now 10 GB, using 12.6 GB)",
        );
        disk.why = "the index is 14G".into();
        disk.r#ref = "a7k3m".into();
        disk.disk = Some(crate::queue::DiskRef {
            id: "d-0000aaaa".into(),
            mb: 20480,
        });
        // Drawn as an Inbox item and answered from it (SKEIN-1731). Both answers post the ask's
        // size back by the row's ref, to the one reply path (SKEIN-1563).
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
                    "{{\"url\":\"/api/queue/a7k3m\",\"method\":\"POST\",\
                     \"body\":{{\"mb\":20480,\"approve\":{approve}}}}}"
                )),
                "/next's Inbox does not send the disk ask back: {sent}"
            );
        }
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
            launcher.contains(r#""$cgroup_mount/skein/containers/cpu.weight""#),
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
    /// (SKEIN-846). It reads the sentence a workshop box's spec decides (`fleet::BoxSpec::notice`,
    /// in the launcher until SKEIN-1518) and checks what it says; it has nothing to say about
    /// whether anybody ever reads it, and for years nobody did — both production callers pipe the
    /// launcher's stderr and drop it on success. The wording is still worth pinning; what changed
    /// is that it no longer stands alone. Delivery is asserted where delivery happens:
    /// `tests/fleet_launch/` starts real boxes under real bwrap and reads the banner back out of
    /// the tmux pane and out of a real `skein attach`'s stderr, and `tests/isolation_bwrap/` runs
    /// the launcher's notice block with the spec's sentence. If those go, this one is back to
    /// proving that a string exists.
    #[test]
    fn the_workshop_switch_says_what_it_grants() {
        let workshop = crate::fleet::BoxSpec {
            privileged: true,
            ..Default::default()
        };
        let banner = workshop
            .notice("web-main")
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

    /// **An Inbox item says what the server's row says**: its headline, the id an answer is sent
    /// back by, when it was asked and how long it has waited, by the names `queue::Row` serialises
    /// them under.
    ///
    /// What would make it fail: `Row::headline`, `Row::id`, `Row::asked` or `Row::waiting_secs`
    /// renamed, or `inboxItems` reading another name.
    #[test]
    fn an_inbox_item_carries_what_the_servers_row_says() {
        let mut row = decision_row(crate::queue::Source::Question, "web-main", "which branch?");
        row.id = "q-0000bbbb".into();
        row.asked = "2026-12-15T09:00:00Z".into();
        row.waiting_secs = Some(600);
        let Some(item) = run_bundle(
            &[row],
            "JSON.stringify((i => [i.text, i.id, i.asked, i.secs, i.box])(inboxItems(rows)[0]))",
        ) else {
            crate::testutil::skip("no node on this machine to run the cockpit bundle");
            return;
        };
        assert_eq!(
            item, r#"["which branch?","q-0000bbbb","2026-12-15T09:00:00Z",600,"web-main"]"#,
            "the Inbox does not read the row the server sends"
        );
    }

    /// **A box's header says why it failed and how long its agent has been quiet**, from a
    /// `board::BoxView` as the server serialises it: `failure` and `engine_seen`, read by the
    /// bundle's `boxHeadState`.
    ///
    /// What would make it fail: `BoxView::failure` or `BoxView::engine_seen` renamed, or
    /// `engine_seen` sent in a form `boxHeadState` cannot read as a time.
    #[test]
    fn a_box_header_reads_the_failure_and_the_quiet_the_server_sends() {
        let failed = crate::board::BoxView {
            name: "web-main".into(),
            state: "failed".into(),
            failure: Some("sbx: no space left on device".into()),
            ..Default::default()
        };
        let quiet = crate::board::BoxView {
            name: "web-fix".into(),
            state: "not-reporting".into(),
            engine_seen: (chrono::Utc::now() - chrono::Duration::minutes(7)).to_rfc3339(),
            ..Default::default()
        };
        let json = serde_json::to_string(&[failed, quiet]).unwrap();
        let script = format!(
            "{BUNDLE}\nconst boxes = {json};\nconst h = b => boxHeadState(b, Date.now(), {{ groupOf, labelOf, railDot }});\n\
             process.stdout.write(JSON.stringify(boxes.map(b => [h(b).word, h(b).detail])));"
        );
        let Ok(out) = node_eval(&script) else {
            crate::testutil::skip("no node on this machine to run the cockpit bundle");
            return;
        };
        assert!(
            out.status.success(),
            "the bundle would not run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let said: Vec<(String, String)> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(said[0].0, "failed to start");
        assert!(
            said[0].1.contains("sbx: no space left on device"),
            "the header does not say why the box failed: {said:?}"
        );
        assert_eq!(said[1].0, "not reporting");
        assert!(
            said[1].1.contains("last reported 7 min ago"),
            "the header does not say how long the agent has been quiet: {said:?}"
        );
    }

    /// **The Inbox's headline is the server's standing, and it counts what the list shows**
    /// (SKEIN-1961). The page counted the rows itself, and every box in the fleet is a row, so a
    /// quiet box made "1 needs you"; and the server's standing counted a box that ended its turn,
    /// which the list leaves out. Here the body `/api/queue` sends is built as its route builds it,
    /// from the server's own rows and `queue::standing`, and the page's `inboxHeadline` and its
    /// list (`loginsAndItems` of the same rows) are run over it.
    ///
    /// **And while a login dies and comes back** (SKEIN-1964): the "Sign in" item is the queue's
    /// `login` row, so the one body decides both. `/api/health` is handed to the list as `{}` here,
    /// so an item drawn from health again lists nothing where the headline counts the login.
    ///
    /// What would make it fail: the headline taken from the rows rather than the standing (a quiet
    /// box counted), `queue::standing` counting a row the Inbox does not list or missing one it
    /// does (a box that ended its turn, a box's permission wait beside its prompt, a dead login),
    /// the login item drawn from anything but the queue's row, or the standing's or the login
    /// row's wire names changed on either side.
    #[test]
    fn the_headline_counts_what_the_inbox_lists() {
        use crate::queue::{standing, Need, Source, Standing};
        let boxed = |name: &str, need: Need| {
            let mut r = decision_row(Source::Box, name, "");
            r.need = need;
            r
        };
        let quiet = vec![
            boxed("ended-its-turn", Need::YourAttention),
            boxed("done", Need::Done),
            boxed("working", Need::Machine),
            boxed("over", Need::Quiet),
            boxed("gone", Need::Gone),
        ];
        let mut asking = boxed("asking", Need::You);
        asking.blocked = "permission".into();
        let mut prompt = decision_row(Source::Permission, "asking", "Bash: cargo test");
        prompt.id = "p-1".into();
        prompt.permission = Some(crate::queue::PermissionRef {
            tool: "Bash".into(),
            input: serde_json::json!({ "command": "cargo test" }),
            rules: vec![],
            rule_lines: vec![],
            agent: String::new(),
        });
        let mut question = decision_row(Source::Question, "web-main", "which branch?");
        question.id = "q-1".into();
        let mut check = decision_row(Source::Setup, "sbx", "sbx is not installed.");
        check.need = Need::You;
        let login = crate::queue::login_row("claude", "2026-12-15T10:00:00Z");
        let with = |more: &[&crate::queue::Row]| {
            let mut rows = quiet.clone();
            rows.extend(more.iter().map(|r| (*r).clone()));
            rows
        };
        let cases = [
            with(&[]),
            with(&[&asking]),
            with(&[&asking, &prompt]),
            with(&[&question]),
            with(&[&check, &question]),
            // A login dies, something else arrives beside it, and the login comes back.
            with(&[&login]),
            with(&[&login, &question]),
            with(&[&question]),
        ];
        for rows in cases {
            let said = standing(&rows);
            let body = serde_json::json!({ "standing": said, "waiting": rows });
            let script = format!(
                "{BUNDLE}\nconst body = {body};\nconst h = inboxHeadline(body.standing);\n\
                 const items = loginsAndItems(body.waiting, inboxItems(body.waiting), {{}});\n\
                 process.stdout.write(JSON.stringify([h.calm, h.count, items.length, h.sub]));"
            );
            let Ok(out) = node_eval(&script) else {
                crate::testutil::skip("no node on this machine to run the cockpit bundle");
                return;
            };
            assert!(
                out.status.success(),
                "the bundle would not run: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let (calm, count, listed, sub): (bool, usize, usize, String) =
                serde_json::from_slice(&out.stdout).expect("the bundle's answer is JSON");
            let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(
                calm,
                said == Standing::Calm,
                "the headline reads {sub:?} where the server's standing is {said:?}, over {names:?}"
            );
            assert_eq!(
                count, listed,
                "the headline counts {count} ({sub:?}, the server's {said:?}) over an Inbox listing \
                 {listed}, over {names:?}"
            );
        }
    }
}
