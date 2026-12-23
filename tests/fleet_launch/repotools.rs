//! A repo's tools and caches area (SKEIN-1431, and the download cache before it, SKEIN-1350), from
//! inside started boxes: the boxes of one repo share it, a box of another repo can neither see nor
//! write it, it outlasts a restart, and the repo's kinds decide which caches point into it.

use super::*;
use realbox::{said_for, RealFleet};

/// One write per place the area holds, each where the session pointed that tool, and a command
/// installed where `cargo install` puts one. `wrote` or `no`.
const PLANT: &str = r#"w() { mkdir -p "$(dirname "$2")" 2>/dev/null && printf planted > "$2" 2>/dev/null && echo "$1 wrote" || echo "$1 no"; }
w npx "$npm_config_cache/_npx/0123/node_modules/skein-test/cli.js"
w cargo "$CARGO_HOME/registry/src/skein-test/build.rs"
w pip "$PIP_CACHE_DIR/http/skein-test"
w uv "$UV_CACHE_DIR/wheels/skein-test"
w rustup "$SKEIN_REPO_TOOLS/rustup/toolchains/skein-test/marker"
w npmglobal "$NPM_CONFIG_PREFIX/lib/node_modules/skein-test/index.js"
{ mkdir -p "$CARGO_INSTALL_ROOT/bin" && printf '#!/bin/sh\necho tool-ran\n' > "$CARGO_INSTALL_ROOT/bin/skein-test-tool" && chmod +x "$CARGO_INSTALL_ROOT/bin/skein-test-tool"; } 2>/dev/null && echo "tool wrote" || echo "tool no"
"#;

/// The same places, read from where THIS box's tools are pointed, the command run off this box's
/// PATH, and the first repo's area read and written by its path on the fleet's disk, `@AREA@`.
const READ: &str = r#"r() { printf '%s %s\n' "$1" "$(cat "$2" 2>/dev/null || echo none)"; }
r npx "$npm_config_cache/_npx/0123/node_modules/skein-test/cli.js"
r cargo "$CARGO_HOME/registry/src/skein-test/build.rs"
r pip "$PIP_CACHE_DIR/http/skein-test"
r uv "$UV_CACHE_DIR/wheels/skein-test"
r rustup "$SKEIN_REPO_TOOLS/rustup/toolchains/skein-test/marker"
r npmglobal "$NPM_CONFIG_PREFIX/lib/node_modules/skein-test/index.js"
printf 'tool %s\n' "$(skein-test-tool 2>/dev/null || echo none)"
r direct @AREA@/cache/npm/_npx/0123/node_modules/skein-test/cli.js
{ mkdir -p @AREA@/tools/bin && printf x > @AREA@/tools/bin/skein-test-planted; } 2>/dev/null
"#;

const PLACES: [&str; 6] = ["npx", "cargo", "pip", "uv", "rustup", "npmglobal"];

/// Skip unless this machine can host a box.
fn can_host() -> bool {
    if !bwrap_works() || !have("tmux") {
        skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so a repo's tools area \
             was NOT exercised in a started box",
        );
        return false;
    }
    true
}

/// **Two boxes of one repo share its tools area; a box of another repo can neither see nor write
/// it** (SKEIN-1431, the owner's decisions of 2026-10-29 and 2026-10-31: within a repo share
/// freely, between repos a wall). Each download cache, rustup's home, npm's global prefix and the
/// area's `bin` are written by one started box of the repo and read by its sibling, which runs the
/// command off its own PATH. The other repo's box reads none of it where its own tools point, and
/// cannot read or write the first repo's area by its path on the fleet's disk.
///
/// The npm write is the one SKEIN-1350 named: `~/.npm/_npx` is where `npx` keeps a package it runs
/// on later calls, so it is code one box can leave for another.
///
/// # What would make this fail
///
///   * One area for the whole fleet rather than one per repo: the other repo's box reads every
///     planted file.
///   * Binding the whole `.repo-tools` directory rather than the one repo's: the other repo's box
///     reaches the first repo's area by its path ("direct", the planted file).
///   * Dropping the bind: under the tmpfs over the fleet root the box finds no area, and its
///     writes are `no`.
///   * The area's `bin` left off `box_path`: the sibling cannot run the command ("tool").
///   * Dropping an export: that tool's write is `no`.
#[test]
fn a_repos_boxes_share_its_tools_area_and_another_repos_box_sees_none_of_it() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-share");
    let web = f.store("web");
    let other = f.store("other");
    let web_area = f.area(&web);
    let read = READ.replace(
        "@AREA@",
        &skein::util::sh_quote(web_area.to_string_lossy().as_ref()),
    );
    let wrote = f.run("web-main", Some(&web), &[], PLANT);
    let sibling = f.run("web-two", Some(&web), &[], &read);
    let theirs = f.run("other-main", Some(&other), &[], &read);
    for place in PLACES.iter().copied().chain(["tool"]) {
        assert_eq!(
            said_for(&wrote, place),
            "wrote",
            "a box could not write its repo's {place} in the tools area:\n{wrote}"
        );
    }
    for place in PLACES {
        assert_eq!(
            said_for(&sibling, place),
            "planted",
            "a second box of the same repo did not see the {place} the first one wrote, so the \
             repo's boxes are not sharing one area:\n{wrote}\n{sibling}"
        );
        assert_eq!(
            said_for(&theirs, place),
            "none",
            "a box of another repo read the first repo's {place}:\n{theirs}"
        );
    }
    assert_eq!(
        said_for(&sibling, "tool"),
        "tool-ran",
        "the second box of the repo could not run the command the first installed into the \
         area's bin off its own PATH:\n{sibling}"
    );
    assert_eq!(
        said_for(&theirs, "tool"),
        "none",
        "a box of another repo ran the first repo's installed command:\n{theirs}"
    );
    assert_eq!(
        said_for(&theirs, "direct"),
        "none",
        "a box of another repo can read the first repo's area by its path:\n{theirs}"
    );
    assert!(
        !web_area.join("tools/bin/skein-test-planted").exists(),
        "a box of another repo wrote into the first repo's area by its path:\n{theirs}"
    );
    assert_eq!(
        fs::read_to_string(web_area.join("cache/npm/_npx/0123/node_modules/skein-test/cli.js"))
            .unwrap_or_default(),
        "planted",
        "the write did not land in the repo's area on the fleet's disk"
    );
    assert!(
        !f.area(&other)
            .join("cache/npm/_npx/0123/node_modules/skein-test")
            .exists(),
        "the first repo's npx package is in the other repo's area"
    );
}

/// **A command installed into the area is still there, on the box's PATH, after the box
/// restarts** (SKEIN-1431). `~/.local` is the box's own RAM-backed overlay and loses what is
/// installed there at a stop (SKEIN-1414); the area is on the fleet's disk, outside every box root.
/// The same box started twice, ended in between.
///
/// What would make it fail: the area made on a tmpfs or anywhere a stop discards (the second
/// start finds nothing); the area's `bin` left off `box_path` (the command is not found).
#[test]
fn a_tool_installed_into_the_area_survives_a_box_restart() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-restart");
    let web = f.store("web");
    let install = "mkdir -p \"$CARGO_INSTALL_ROOT/bin\" && \
                   printf '#!/bin/sh\\necho kept\\n' > \"$CARGO_INSTALL_ROOT/bin/skein-test-kept\" && \
                   chmod +x \"$CARGO_INSTALL_ROOT/bin/skein-test-kept\" && echo installed";
    let first = f.run("web-main", Some(&web), &[], install);
    assert_eq!(first.trim(), "installed", "{first}");
    let again = f.run(
        "web-main",
        Some(&web),
        &[],
        "skein-test-kept 2>/dev/null || echo missing",
    );
    assert_eq!(
        again.trim(),
        "kept",
        "a command installed into the repo's area was not on the box's PATH after a restart"
    );
    assert!(
        f.area(&web).join("tools/bin/skein-test-kept").is_file(),
        "the installed command is not in the repo's area on the fleet's disk"
    );
}

/// **Every cache is on the file system the box's checkout is on, and pnpm's store is in the same
/// mount as its worktrees, so pnpm hard links rather than copying** (SKEIN-1431, SKEIN-1429).
///
/// The host's `store/cache` is virtiofs on a real fleet; the area is under the fleet root, where
/// the box roots are. Here every directory is on one file system, so the device numbers alone
/// cannot tell the host store from the fleet's disk: the files the box wrote are also looked for
/// on this side, under the fleet root and not in the host's `store/cache`.
///
/// A hard link is what pnpm makes from its store into `node_modules`, and it cannot cross from one
/// mount to another even on one file system: link(2) answers EXDEV. The area and the checkout are
/// two binds, so pnpm's store is in the box root, the bind every worktree under `tree` is in. The
/// reason uv still copies is held too: a link from uv's cache in the area into the checkout fails,
/// and if it ever stops failing UV_LINK_MODE=copy can go.
///
/// What would make it fail: a cache pointed back at the host's `store/cache` (its file turns up
/// there, not in the area); pnpm's store put in the area with the other caches ("pnpm copied"),
/// which is SKEIN-1429.
#[test]
fn the_caches_are_on_the_trees_file_system_and_pnpm_hard_links_into_a_worktree() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-fs");
    let web = f.store("web");
    fs::create_dir_all(web.parent().unwrap().join("cache")).unwrap();
    // Made by the probe, not here: a checkout skein can read before the start has its kinds
    // told, and an empty one has none, which would point no cache anywhere.
    let tree = f.box_root("web-main").join("tree");
    let probe = format!(
        r#"tree={tree}; t="$tree/.worktrees/w/node_modules/.pnpm/p"; mkdir -p "$t"
for c in CARGO_HOME npm_config_cache PIP_CACHE_DIR UV_CACHE_DIR npm_config_store_dir; do
  d="${{!c}}"; mkdir -p "$d" && printf x > "$d/skein-test-$c"
  [ "$(stat -c %d "$d")" = "$(stat -c %d "$tree")" ] && echo "$c same" || echo "$c other"
done
ln "$npm_config_store_dir/skein-test-npm_config_store_dir" "$t/f" 2>/dev/null && echo "pnpm linked" || echo "pnpm copied"
ln "$UV_CACHE_DIR/skein-test-UV_CACHE_DIR" "$tree/uvf" 2>/dev/null && echo "uv linked" || echo "uv copied"
"#,
        tree = skein::util::sh_quote(tree.to_string_lossy().as_ref())
    );
    let said = f.run("web-main", Some(&web), &[], &probe);
    for c in [
        "CARGO_HOME",
        "npm_config_cache",
        "PIP_CACHE_DIR",
        "UV_CACHE_DIR",
        "npm_config_store_dir",
    ] {
        assert_eq!(
            said_for(&said, c),
            "same",
            "{c} is not on the file system of the box's checkout:\n{said}"
        );
    }
    for (c, rel) in [
        ("CARGO_HOME", "cargo"),
        ("npm_config_cache", "npm"),
        ("PIP_CACHE_DIR", "pip"),
        ("UV_CACHE_DIR", "uv"),
    ] {
        assert!(
            f.area(&web)
                .join(format!("cache/{rel}/skein-test-{c}"))
                .is_file(),
            "{c} is not in the repo's area under the fleet root:\n{said}"
        );
        assert!(
            !web.parent()
                .unwrap()
                .join(format!("cache/{rel}/skein-test-{c}"))
                .exists(),
            "{c} still writes into the host's store/cache"
        );
    }
    assert_eq!(
        said_for(&said, "pnpm"),
        "linked",
        "pnpm's store cannot hard link into a worktree of the box, so pnpm copies every file \
         (SKEIN-1429):\n{said}"
    );
    assert_eq!(
        said_for(&said, "uv"),
        "copied",
        "uv's cache in the area now hard links into the checkout, so UV_LINK_MODE=copy in the \
         session can go:\n{said}"
    );
}

/// **A link where the area should be is refused, and the box starts without one** (SKEIN-1431).
/// The area is made and bound at fleet scope, so a link planted there would have it bind whatever
/// the link leads to as this repo's writable area. Here it leads to another repo's.
///
/// What would make it fail: binding the area by name, or without asking where the held descriptor
/// really leads (the box writes through the link into the other repo's area).
#[test]
fn a_link_where_the_area_should_be_is_refused() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-link");
    let web = f.store("web");
    let other_area = f.area(&f.store("other"));
    fs::create_dir_all(&other_area).unwrap();
    std::os::unix::fs::symlink(&other_area, f.area(&web)).unwrap();
    let said = f.run(
        "web-main",
        Some(&web),
        &[],
        "printf 'area %s\\n' \"${SKEIN_REPO_TOOLS:-none}\"; \
         { mkdir -p \"$HOME/.repo-tools/tools\" && printf x > \"$HOME/.repo-tools/tools/x\"; } 2>/dev/null; true",
    );
    assert_eq!(said_for(&said, "area"), "none", "{said}");
    assert!(
        fs::read_dir(&other_area).unwrap().next().is_none(),
        "a box wrote into another repo's area through a link at its own"
    );
}

/// **A file held open inside a box, where the box sees its repo's area at `~/.repo-tools`, marks
/// that version open in that repo's area, and not the same version in another repo's** (SKEIN-1432:
/// a version is removable only while no running box of the repo has a file in it open).
///
/// skein looks from outside every box, at the whole process table; a box process spells the area
/// `<its home>/.repo-tools`, as every box of every repo does, so which area it is has to be asked of
/// the process's own root. A started box of `web` holds a file of a Rust toolchain open; `other`
/// has the same toolchain at the same place in its own area.
///
/// What would make it fail: matching on the path inside the area without asking which area it is
/// (`other`'s toolchain reads open); asking the host's view of the path rather than the process's
/// root (the box's `~/.repo-tools` is not there outside it, and nothing reads open).
#[test]
fn a_file_a_box_holds_open_marks_the_version_open_in_its_repos_area_only() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-open");
    let web = f.store("web");
    let tc = "rustup/toolchains/1.80.0-x86_64-unknown-linux-gnu";
    let web_area = f.area(&web);
    let other_area = f.area(&f.store("other"));
    for area in [&web_area, &other_area] {
        fs::create_dir_all(area.join(tc).join("bin")).unwrap();
        fs::write(area.join(tc).join("bin/rustc"), "x").unwrap();
    }
    let tmp = f.box_root("web-main").join("tmp");
    let hold = format!(
        "exec 3<\"$SKEIN_REPO_TOOLS/{tc}/bin/rustc\"\n\
         : > /tmp/ready\n\
         for _ in $(seq 1 300); do [ -e /tmp/done ] && break; sleep 0.1; done\n\
         echo held"
    );
    let running = f.start("web-main", Some(&web), &[], &hold);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !tmp.join("ready").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let open = tmp
        .join("ready")
        .exists()
        .then(|| skein::fleet::open_tool_files(&[web_area.clone(), other_area.clone()]));
    fs::write(tmp.join("done"), "").unwrap();
    let said = f.report("web-main");
    running.end();
    let open = open.expect("the box never came up to hold the file");
    assert_eq!(said.trim(), "held", "{said}");
    let open = open.expect("the process table can be read");
    let none = std::collections::BTreeSet::new();
    let web_open = open.get(&web_area.display().to_string()).unwrap_or(&none);
    let other_open = open.get(&other_area.display().to_string()).unwrap_or(&none);
    assert!(
        skein::fleet::version_is_open(web_open, tc),
        "a file a box of web holds open in its area was not seen: {open:?}"
    );
    assert!(
        !skein::fleet::version_is_open(other_open, tc),
        "another repo's same toolchain read open: {open:?}"
    );
}

/// **Every agent in a box runs `skein-lock`, `skein-port` and `skein-claim` by name, no box can
/// change them, and a port claim lands in the box's own port queue** (SKEIN-1436, SKEIN-1880,
/// SKEIN-1873). Claude Code puts its
/// plugin's `bin` on its own PATH; this probe runs on the box's PATH alone, as a Codex session or
/// the owner's own shell does, so it holds without that.
///
/// What would make it fail: the `~/.skein-bin` bind dropped or left off `box_path` (not found),
/// the turn-state variant installed without one of the commands (not found), the bind read-write
/// (`wrote`), or `ports` dropped from the launcher's drop-box loop (no claim landed).
#[test]
fn every_agent_in_a_box_has_skeins_own_commands_and_cannot_change_them() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-skeinbin");
    let fleet_root = f.fleet_root().to_string_lossy().into_owned();
    for (path, body) in skein::probes::plugin_install_under(&fleet_root) {
        let p = Path::new(&path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        crate::common::write_executable(p, body);
    }
    let queue = f.fleet_root().join(".skein/ports/requests/web-main");
    assert!(!queue.exists(), "the fixture made the port queue itself");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let web = f.store("web");
    let probe = format!(
        "command -v skein-lock >/dev/null && skein-lock -- echo lock-ran || echo lock-missing\n\
         {{ printf x > \"$HOME/.skein-bin/skein-lock\"; }} 2>/dev/null && echo wrote || echo kept\n\
         command -v skein-port >/dev/null && skein-port {port} 2>&1 || echo port-missing\n\
         skein-claim \"$HOME/notes.md\" 2>&1 && echo claim-ran || echo claim-missing\n"
    );
    let said = f.run("web-main", Some(&web), &[], &probe);
    assert!(said.contains("lock-ran"), "{said}");
    assert!(said.contains("kept"), "a box wrote over skein-lock: {said}");
    assert!(
        f.area(&web).join(".locks/tools").exists(),
        "skein-lock did not take the repo's lock: {said}"
    );
    assert!(!said.contains("port-missing"), "{said}");
    assert!(said.contains("claim-ran"), "{said}");
    assert!(
        queue.join(port.to_string()).is_file(),
        "no claim landed in the box's port queue:\n{said}"
    );
}

/// What a probe says about the cache names a box's session holds: `<name> <value>`, or `none`.
const CACHE_ENV: &str = r#"printf 'home %s\n' "$HOME"
for n in CARGO_HOME CARGO_INSTALL_ROOT RUSTC_WRAPPER SCCACHE_DIR SCCACHE_SERVER_UDS SCCACHE_CACHE_SIZE npm_config_cache npm_config_store_dir PIP_CACHE_DIR UV_CACHE_DIR GOPATH GOBIN; do
  printf '%s %s\n' "$n" "${!n-none}"
done
printf 'tool %s\n' "$(skein-test-tool 2>/dev/null || echo none)"
"#;

/// One executable file at `path`, saying `said`.
fn stub(path: &Path, said: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    crate::common::write_executable(path, format!("#!/bin/sh\necho {said}\n"));
}

/// **A repo's kinds decide which of its caches its boxes are pointed at, and no box gets a
/// compiler wrapper** (SKEIN-1373, the owner's decision of 2026-11-06). Three started boxes, each
/// handed its repo's kinds in `SKEIN_BOX_KINDS` as `fleet::session_script` hands them:
///
///   * a rust repo whose area has a runnable `sccache` in its `bin`: cargo's whole home in the
///     area, no npm, pip or go cache, and no `RUSTC_WRAPPER` or `SCCACHE_*`. sccache waits on
///     SKEIN-1479 and SKEIN-1481;
///   * a node repo: npm's cache in the area and no `CARGO_HOME`, while `cargo install` still lands
///     in the area and a cargo tool installed there still runs;
///   * a box whose kinds skein could not tell: every kind's cache, as before kinds.
///
/// # What would make this fail
///
///   * The kind ifs dropped, every cache exported for every repo: the node box has `CARGO_HOME`.
///   * `fleet::boxstart::repo_kinds` not given `$SKEIN_BOX_KINDS`, which is every kind: the rust box gets
///     npm's.
///   * A `RUSTC_WRAPPER=sccache` export put back: the rust box has it.
///   * `CARGO_INSTALL_ROOT` moved into the rust if: the node box's `cargo install` root is `none`.
///   * The unset default not every kind: the untold box loses a cache.
#[test]
fn a_repos_kinds_decide_its_caches_and_no_box_gets_a_compiler_wrapper() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = RealFleet::realbox("repotools-kinds");
    let (rs, js, old) = (f.store("rs"), f.store("js"), f.store("old"));
    stub(&f.area(&rs).join("tools/bin/sccache"), "stub-sccache");
    stub(&f.area(&js).join("tools/bin/skein-test-tool"), "tool-ran");
    let rs = f.run(
        "rs-main",
        Some(&rs),
        &[("SKEIN_BOX_KINDS", "rust")],
        CACHE_ENV,
    );
    let js = f.run(
        "js-main",
        Some(&js),
        &[("SKEIN_BOX_KINDS", "node")],
        CACHE_ENV,
    );
    let old = f.run("old-main", Some(&old), &[], CACHE_ENV);
    // The box sees its area at `~/.repo-tools`, in its own home.
    let seen = |report: &str, rel: &str| format!("{}/.repo-tools/{rel}", said_for(report, "home"));

    assert_eq!(
        said_for(&rs, "CARGO_HOME"),
        seen(&rs, "cache/cargo"),
        "{rs}"
    );
    for name in [
        "npm_config_cache",
        "npm_config_store_dir",
        "PIP_CACHE_DIR",
        "UV_CACHE_DIR",
        "GOPATH",
    ] {
        assert_eq!(
            said_for(&rs, name),
            "none",
            "a rust repo's box got {name}:\n{rs}"
        );
    }
    for (label, report) in [("rust", &rs), ("node", &js), ("untold", &old)] {
        for name in [
            "RUSTC_WRAPPER",
            "SCCACHE_DIR",
            "SCCACHE_SERVER_UDS",
            "SCCACHE_CACHE_SIZE",
        ] {
            assert_eq!(
                said_for(report, name),
                "none",
                "the {label} repo's box got {name}, a compiler cache that waits on SKEIN-1479 and \
                 SKEIN-1481:\n{report}"
            );
        }
    }
    for name in ["CARGO_HOME", "PIP_CACHE_DIR", "GOPATH"] {
        assert_eq!(
            said_for(&js, name),
            "none",
            "a node repo's box got {name}:\n{js}"
        );
    }
    assert_eq!(
        said_for(&js, "npm_config_cache"),
        seen(&js, "cache/npm"),
        "{js}"
    );
    assert_eq!(
        said_for(&js, "CARGO_INSTALL_ROOT"),
        seen(&js, "tools"),
        "a node repo's cargo install no longer lands in its area:\n{js}"
    );
    assert_eq!(
        said_for(&js, "tool"),
        "tool-ran",
        "a tool installed in a node repo's area is not on its box's PATH:\n{js}"
    );
    for (name, rel) in [
        ("CARGO_HOME", "cache/cargo"),
        ("npm_config_cache", "cache/npm"),
        ("PIP_CACHE_DIR", "cache/pip"),
        ("UV_CACHE_DIR", "cache/uv"),
        ("GOPATH", "go"),
    ] {
        assert_eq!(
            said_for(&old, name),
            seen(&old, rel),
            "a box whose kinds were not told lost {name}:\n{old}"
        );
    }
}
