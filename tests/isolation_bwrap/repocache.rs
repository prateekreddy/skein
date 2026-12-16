//! A repo's tools and caches area (SKEIN-1431, and the download cache before it, SKEIN-1350): the
//! boxes of one repo share it, and a box of another repo can neither see nor write it.

use super::*;

/// Lines of the launcher from the first one equal to `from` (trimmed) to the next one equal to
/// `to`, joined.
fn lift(from: &str, to: &str, what: &str) -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.trim() == from)
        .unwrap_or_else(|| panic!("the launcher's {what} moved"));
    let end = start
        + lines[start..]
            .iter()
            .position(|l| l.trim() == to)
            .unwrap_or_else(|| panic!("the launcher's {what} has no end"));
    lines[start..=end].join("\n")
}

/// The launcher's reading of the descriptors `skein box-start` hands it in `SKEIN_BOX_HELD`
/// (SKEIN-1518, slice 9), lifted: from the names it sets to the `unset` after the loop. The refusal
/// of a start missing the box's own directories comes after, and is not this file's.
fn held_block() -> String {
    lift(
        r#"home_at="" tmp_at="" state_at="" bin_at="" vartmp_at="" tools_at="" skeinbin_at="""#,
        "unset held_pair held_fd SKEIN_BOX_HELD SKEIN_BOX_TELEMETRY",
        "reading of the held descriptors",
    )
}

/// The launcher's repo-tools block, lifted: it binds the area `skein box-start` made and held
/// (`fleet::boxstart::tools_area`) at `~/.repo-tools`. Needs `$tools_at` from [`held_block`] and
/// `$HOME`.
fn repo_tools_block() -> String {
    lift(r#"repo_tools="""#, "fi", "repo-tools block")
}

/// The launcher's block that binds skein's own commands at `~/.skein-bin` (SKEIN-1436), lifted:
/// the directory `skein box-start` held (`fleet::boxstart::skein_bin`).
fn skein_bin_block() -> String {
    lift(r#"if [ -n "$skeinbin_at" ]; then"#, "fi", "skein-bin block")
}

/// The launcher's reading of the repo's kinds at fleet scope (SKEIN-1373), lifted: from
/// `$SKEIN_BOX_KINDS` to `$repo_kinds`, which it hands into the box.
fn repo_kinds_block() -> String {
    lift(
        r#"repo_kinds="" kinds_in=()"#,
        "unset kind kinds_in SKEIN_BOX_KINDS",
        "repo-kinds block",
    )
}

/// The session block's exports into the area, lifted: from the `has_kind` helper through the
/// area's `if` and one `if` per kind, to the helper's `unset`. Run inside the
/// box, as production runs them, with `$repo_tools`, `$repo_kinds` and `$tree` set as the launcher
/// hands them across.
fn repo_tools_exports() -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    let from = src
        .lines()
        .find(|l| l.trim().starts_with("has_kind() {"))
        .expect("the session block has no has_kind helper")
        .trim()
        .to_string();
    let block = lift(
        &from,
        "unset -f has_kind",
        "session block's repo-tools exports",
    );
    for name in [
        "SKEIN_REPO_TOOLS",
        "CARGO_HOME",
        "CARGO_INSTALL_ROOT",
        "npm_config_cache",
        "PIP_CACHE_DIR",
        "UV_CACHE_DIR",
        "npm_config_store_dir",
        "NPM_CONFIG_PREFIX",
    ] {
        assert!(
            block.contains(&format!("{name}=")),
            "the lifted exports no longer set {name}"
        );
    }
    block
}

/// The launcher's `box_path=` line, lifted: the PATH the box's session runs on.
fn box_path_line() -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    src.lines()
        .find(|l| l.starts_with("box_path="))
        .expect("the launcher has no box_path line")
        .to_string()
}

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
/// PATH, and the first repo's area read and written by its path on the fleet's disk, `$2`.
const READ: &str = r#"r() { printf '%s %s\n' "$1" "$(cat "$2" 2>/dev/null || echo none)"; }
r npx "$npm_config_cache/_npx/0123/node_modules/skein-test/cli.js"
r cargo "$CARGO_HOME/registry/src/skein-test/build.rs"
r pip "$PIP_CACHE_DIR/http/skein-test"
r uv "$UV_CACHE_DIR/wheels/skein-test"
r rustup "$SKEIN_REPO_TOOLS/rustup/toolchains/skein-test/marker"
r npmglobal "$NPM_CONFIG_PREFIX/lib/node_modules/skein-test/index.js"
printf 'tool %s\n' "$(skein-test-tool 2>/dev/null || echo none)"
r direct "$2/cache/npm/_npx/0123/node_modules/skein-test/cli.js"
{ mkdir -p "$2/tools/bin" && printf x > "$2/tools/bin/skein-test-planted"; } 2>/dev/null
"#;

const PLACES: [&str; 6] = ["npx", "cargo", "pip", "uv", "rustup", "npmglobal"];

/// Start covered box `name` of repo `repo` and run `probe` in it, with the launcher's isolation
/// block, its repo-cache and repo-tools blocks, the session's exports and its `box_path`, in
/// production's order. `$2` is `arg`. The box's `$HOME` is its own `home`, which is where the
/// launcher binds its home from.
fn in_repo_box(f: &Fleet, name: &str, repo: &str, probe: &str, arg: &Path) -> String {
    in_repo_box_with(f, name, repo, probe, arg, "")
}

/// [`in_repo_box`], with `extra` appended to the bwrap arguments after the launcher's.
fn in_repo_box_with(
    f: &Fleet,
    name: &str,
    repo: &str,
    probe: &str,
    arg: &Path,
    extra: &str,
) -> String {
    in_repo_box_of_kinds(f, name, repo, probe, arg, extra, None)
}

/// [`in_repo_box_with`], with skein handing the launcher `kinds` in `SKEIN_BOX_KINDS`, or nothing
/// for `None`, as `fleet::session_script` does when a box's kinds cannot be told.
fn in_repo_box_of_kinds(
    f: &Fleet,
    name: &str,
    repo: &str,
    probe: &str,
    arg: &Path,
    extra: &str,
    kinds: Option<&str>,
) -> String {
    let root = f.fleet_root.join(name);
    for p in [
        root.join("tree"),
        root.join("home"),
        f.state_parent.join(name),
    ] {
        fs::create_dir_all(p).unwrap();
    }
    let store = f.repos.join(repo).join("store/data");
    let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
    let inside = format!(
        "repo_tools=\"$1\"\nrepo_kinds=\"$3\"\ntree={tree}\n{path}\nexport PATH=\"$box_path\"\n\
         {clear}\n{exports}\n{probe}",
        // The test's own process may run in a box whose session set these, and the launcher's
        // `place::INHERITED_ENV` lets none of them through to a real box, so neither does this one.
        clear = "unset CARGO_HOME CARGO_INSTALL_ROOT RUSTC_WRAPPER SCCACHE_DIR SCCACHE_SERVER_UDS \
                 SCCACHE_CACHE_SIZE npm_config_cache npm_config_store_dir pnpm_config_store_dir \
                 PIP_CACHE_DIR UV_CACHE_DIR UV_LINK_MODE GOPATH GOBIN",
        tree = q(&root.join("tree")),
        exports = repo_tools_exports(),
        path = box_path_line(),
    );
    let runner = format!(
        "set -uo pipefail\n\
         binds=()\n\
         box={name}\n\
         root={root}\n\
         state={state}\n\
         export HOME={home}\n\
         {held}\n\
         export SKEIN_FLEET_ROOT={fleet} SKEIN_BOX_PRIVILEGED=0 \
         SKEIN_BOX_WALLS={walls} SKEIN_BOX_STORE={store} SKEIN_BOX_TOOLS={tools_id}\n\
         {iso}\n\
         {tools}\n\
         {kinds_env}\
         {kinds}\n\
         {skein_bin}\n\
         exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} {extra} -- \
           /bin/bash -c {inside} skein-probe \"$repo_tools\" {arg} \"$repo_kinds\"\n",
        name = skein::util::sh_quote(name),
        root = q(&root),
        state = q(&f.state_parent.join(name)),
        home = q(&root.join("home")),
        fleet = q(&f.fleet_root),
        walls = f.walls(name, Born::Covered, &store.to_string_lossy(), ""),
        store = q(&store),
        tools_id = skein::util::sh_quote(&skein::fleet::tools_area_id(&store.to_string_lossy())),
        iso = isolation_block(),
        held = held_block(),
        tools = repo_tools_block(),
        kinds_env = match kinds {
            Some(k) => format!("export SKEIN_BOX_KINDS={}\n", skein::util::sh_quote(k)),
            None => "unset SKEIN_BOX_KINDS\n".to_string(),
        },
        kinds = repo_kinds_block(),
        skein_bin = skein_bin_block(),
        inside = skein::util::sh_quote(&inside),
        arg = q(arg),
    );
    // What `skein box-start` does before it execs the launcher, done by the same functions: the
    // tools area and `~/.skein-bin` made, checked and held, and handed over by descriptor. This
    // process is the one that runs the runner, so the descriptors reach it as they reach the
    // launcher; they are closed here once it has finished.
    use skein::fleet::boxstart::{hand_over, skein_bin, tools_area, Held};
    let home_held = Held::open_path(&root.join("home")).expect("the box's home opens");
    let mut said = String::new();
    let tools = tools_area(
        name,
        &home_held,
        &skein::fleet::tools_area_id(&store.to_string_lossy()),
        &f.fleet_root,
        &mut |l| {
            said.push_str(l);
            said.push('\n');
        },
    );
    let skeinbin = skein_bin(name, &home_held, &f.fleet_root);
    let mut held: Vec<(&str, &Held)> = vec![("home", &home_held)];
    if let Some(t) = &tools {
        held.push(("tools", t));
    }
    if let Some(b) = &skeinbin {
        held.push(("skeinbin", b));
    }
    let handed = hand_over(&held);
    let out = box_runner("bash")
        .arg("-c")
        .arg(&runner)
        .env("SKEIN_BOX_HELD", &handed)
        .output()
        .expect("bash");
    assert!(
        out.status.success(),
        "the box did not start: {}\n--- script ---\n{runner}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// **Two boxes of one repo share its tools area; a box of another repo can neither see nor write
/// it** (SKEIN-1431, the owner's decisions of 2026-10-29 and 2026-10-31: within a repo share
/// freely, between repos a wall). Each download cache, rustup's home, npm's global prefix and the
/// area's `bin` are written by one box of the repo and read by its sibling, which runs the command
/// off its own PATH. The other repo's box reads none of it where its own tools point, and cannot
/// read or write the first repo's area by its path on the fleet's disk.
///
/// The npm write is the one SKEIN-1350 named: `~/.npm/_npx` is where `npx` keeps a package it runs
/// on later calls, so it is code one box can leave for another.
///
/// # What would make this fail
///
///   * One area for the whole fleet rather than one per repo: the other repo's box reads every
///     planted file ("a box of another repo read").
///   * Binding the whole `.repo-tools` directory rather than the one repo's: the other repo's box
///     reaches the first repo's area by its path ("direct", "directwrite").
///   * Dropping the bind: under the tmpfs over the fleet root a covered box finds no area, and its
///     writes are `no`.
///   * The area's `bin` left off `box_path`: the sibling cannot run the command ("tool").
///   * Dropping an export: that tool's write is `no`.
#[test]
fn a_repos_boxes_share_its_tools_area_and_another_repos_box_sees_none_of_it() {
    if !bwrap_works() {
        skip(
            "bwrap cannot make a user namespace here, so who sees a repo's tools area is unchecked",
        );
        return;
    }
    let f = Fleet::make("repotools1431");
    let web_area = f.fleet_root.join(".repo-tools/web");
    let wrote = in_repo_box(&f, "web-main", "web", PLANT, &web_area);
    let sibling = in_repo_box(&f, "web-two", "web", READ, &web_area);
    let other = in_repo_box(&f, "other-main", "other", READ, &web_area);
    for place in PLACES.iter().copied().chain(["tool"]) {
        assert_eq!(
            answer(&wrote, place),
            "wrote",
            "a box could not write its repo's {place} in the tools area:\n{wrote}"
        );
    }
    for place in PLACES {
        assert_eq!(
            answer(&sibling, place),
            "planted",
            "a second box of the same repo did not see the {place} the first one wrote, so the \
             repo's boxes are not sharing one area:\n{wrote}\n{sibling}"
        );
        assert_eq!(
            answer(&other, place),
            "none",
            "a box of another repo read the first repo's {place}:\n{other}"
        );
    }
    assert_eq!(
        answer(&sibling, "tool"),
        "tool-ran",
        "the second box of the repo could not run the command the first installed into the \
         area's bin off its own PATH:\n{sibling}"
    );
    assert_eq!(
        answer(&other, "tool"),
        "none",
        "a box of another repo ran the first repo's installed command:\n{other}"
    );
    assert_eq!(
        answer(&other, "direct"),
        "none",
        "a box of another repo can read the first repo's area by its path:\n{other}"
    );
    // Its write by that path is looked for on disk, not asked about: in a covered box the path is
    // under the tmpfs over the fleet root, so the write lands there and is gone with the box.
    assert!(
        !web_area.join("tools/bin/skein-test-planted").exists(),
        "a box of another repo wrote into the first repo's area by its path:\n{other}"
    );
    assert_eq!(
        fs::read_to_string(web_area.join("cache/npm/_npx/0123/node_modules/skein-test/cli.js"))
            .unwrap_or_default(),
        "planted",
        "the write did not land in the repo's area on the fleet's disk"
    );
    assert!(
        !f.fleet_root
            .join(".repo-tools/other/cache/npm/_npx/0123/node_modules/skein-test")
            .exists(),
        "the first repo's npx package is in the other repo's area"
    );
}

/// **A command installed into the area is still there, on the box's PATH, after the box
/// restarts** (SKEIN-1431). `~/.local` is the box's own RAM-backed overlay and loses what is
/// installed there at a stop (SKEIN-1414); the area is on the fleet's disk, outside every box root.
/// Two namespaces one after the other, with nothing of the first left running, stand for a stop
/// and a start.
///
/// What would make it fail: the area made on a tmpfs or anywhere a stop discards (the second
/// start finds nothing); the area's `bin` left off `box_path` (the command is not found).
#[test]
fn a_tool_installed_into_the_area_survives_a_box_restart() {
    if !bwrap_works() {
        skip(
            "bwrap cannot make a user namespace here, so whether a repo's tools last is unchecked",
        );
        return;
    }
    let f = Fleet::make("repotoolsrestart");
    let web_area = f.fleet_root.join(".repo-tools/web");
    let install = "mkdir -p \"$CARGO_INSTALL_ROOT/bin\" && \
                   printf '#!/bin/sh\\necho kept\\n' > \"$CARGO_INSTALL_ROOT/bin/skein-test-kept\" && \
                   chmod +x \"$CARGO_INSTALL_ROOT/bin/skein-test-kept\" && echo installed";
    let first = in_repo_box(&f, "web-main", "web", install, &web_area);
    assert_eq!(first.trim(), "installed", "{first}");
    let again = in_repo_box(
        &f,
        "web-main",
        "web",
        "skein-test-kept 2>/dev/null || echo missing",
        &web_area,
    );
    assert_eq!(
        again.trim(),
        "kept",
        "a command installed into the repo's area was not on the box's PATH after a restart"
    );
    assert!(
        web_area.join("tools/bin/skein-test-kept").is_file(),
        "the installed command is not in the repo's area on the fleet's disk"
    );
}

/// **Every cache is on the file system the box's checkout is on, and pnpm's store is in the same
/// mount as its worktrees, so pnpm hard links rather than copying** (SKEIN-1431, SKEIN-1429).
///
/// The host's `store/cache` is virtiofs on a real fleet; the area is under the fleet root, where
/// the box roots are. In this fixture every directory is on one file system, so the device numbers
/// alone cannot tell the host store from the fleet's disk: the files the box wrote are also looked
/// for on this side, under the fleet root and not in the host's `store/cache`.
///
/// A hard link is what pnpm makes from its store into `node_modules`, and it cannot cross from one
/// mount to another even on one file system: link(2) answers EXDEV. The area and the checkout are
/// two binds, so pnpm's store is in the box root, the bind every worktree under `tree` is in. The
/// link is made here as pnpm makes it. The reason uv still copies is held too: a link from uv's
/// cache in the area into the checkout fails, and if it ever stops failing UV_LINK_MODE=copy can go.
///
/// What would make it fail: a cache pointed back at the host's `store/cache` (its file turns up
/// there, not in the area); pnpm's store put in the area with the other caches ("pnpm copied"),
/// which is SKEIN-1429.
#[test]
fn the_caches_are_on_the_trees_file_system_and_pnpm_hard_links_into_a_worktree() {
    if !bwrap_works() {
        skip("bwrap cannot make a user namespace here, so where a repo's caches live is unchecked");
        return;
    }
    let f = Fleet::make("repotoolsfs");
    fs::create_dir_all(f.repos.join("web/store/cache")).unwrap();
    let web_area = f.fleet_root.join(".repo-tools/web");
    let probe = r#"t="$tree/.worktrees/w/node_modules/.pnpm/p"; mkdir -p "$t"
for c in CARGO_HOME npm_config_cache PIP_CACHE_DIR UV_CACHE_DIR npm_config_store_dir; do
  d="${!c}"; mkdir -p "$d" && printf x > "$d/skein-test-$c"
  [ "$(stat -c %d "$d")" = "$(stat -c %d "$tree")" ] && echo "$c same" || echo "$c other"
done
ln "$npm_config_store_dir/skein-test-npm_config_store_dir" "$t/f" 2>/dev/null && echo "pnpm linked" || echo "pnpm copied"
ln "$UV_CACHE_DIR/skein-test-UV_CACHE_DIR" "$tree/uvf" 2>/dev/null && echo "uv linked" || echo "uv copied"
"#;
    let said = in_repo_box(&f, "web-main", "web", probe, &web_area);
    for c in [
        "CARGO_HOME",
        "npm_config_cache",
        "PIP_CACHE_DIR",
        "UV_CACHE_DIR",
        "npm_config_store_dir",
    ] {
        assert_eq!(
            answer(&said, c),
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
            web_area
                .join(format!("cache/{rel}/skein-test-{c}"))
                .is_file(),
            "{c} is not in the repo's area under the fleet root:\n{said}"
        );
        assert!(
            !f.repos
                .join(format!("web/store/cache/{rel}/skein-test-{c}"))
                .exists(),
            "{c} still writes into the host's store/cache"
        );
    }
    assert_eq!(
        answer(&said, "pnpm"),
        "linked",
        "pnpm's store cannot hard link into a worktree of the box, so pnpm copies every file \
         (SKEIN-1429):\n{said}"
    );
    assert_eq!(
        answer(&said, "uv"),
        "copied",
        "uv's cache in the area now hard links into the checkout, so UV_LINK_MODE=copy in the \
         session block can go:\n{said}"
    );
}

/// **A link where the area should be is refused, and the box starts without one** (SKEIN-1431).
/// The launcher makes and binds the area at fleet scope, so a link planted there would have it
/// bind whatever the link leads to as this repo's writable area. Here it leads to another repo's.
///
/// What would make it fail: binding the area by name, or without asking where the held descriptor
/// really leads (the box writes through the link into the other repo's area).
#[test]
fn a_link_where_the_area_should_be_is_refused() {
    if !bwrap_works() {
        skip("bwrap cannot make a user namespace here, so a link at a repo's area is unchecked");
        return;
    }
    let f = Fleet::make("repotoolslink");
    let other_area = f.fleet_root.join(".repo-tools/other");
    fs::create_dir_all(&other_area).unwrap();
    std::os::unix::fs::symlink(&other_area, f.fleet_root.join(".repo-tools/web")).unwrap();
    let said = in_repo_box(
        &f,
        "web-main",
        "web",
        "printf 'area %s\\n' \"${SKEIN_REPO_TOOLS:-none}\"; \
         { mkdir -p \"$HOME/.repo-tools/tools\" && printf x > \"$HOME/.repo-tools/tools/x\"; } 2>/dev/null; true",
        &other_area,
    );
    assert_eq!(answer(&said, "area"), "none", "{said}");
    assert!(
        fs::read_dir(&other_area).unwrap().next().is_none(),
        "a box wrote into another repo's area through a link at its own"
    );
}

/// **A `claude` an agent installs into the area does not win over the fleet's** (SKEIN-1431). The
/// agent CLIs are skein's, not the repo's, so the fleet's npm prefix is ahead of the area's `bin` on
/// `box_path`: an `npm i -g @anthropic-ai/claude-code` into the area, which lands in its `tools/bin`,
/// must not change the agent every box of the repo runs. The fleet's prefix here is a fixture bound
/// at `/usr/local/share/npm-global/bin` inside the box, over a tmpfs, so the test needs no real one.
///
/// What would make it fail: the area's `bin` ahead of the fleet's prefix on `box_path`, the order
/// this shipped with first ("the repo's own claude").
#[test]
fn a_claude_installed_into_the_area_does_not_shadow_the_fleets() {
    if !bwrap_works() || !Path::new("/usr/local/share").is_dir() {
        skip("bwrap cannot make a user namespace here, or there is no /usr/local/share to cover, so which claude a repo's box runs is unchecked");
        return;
    }
    let f = Fleet::make("repotoolsclaude");
    let fleet_bin = f.dir.join("fleet-npm-bin");
    fs::create_dir_all(&fleet_bin).unwrap();
    crate::common::write_executable(fleet_bin.join("claude"), "#!/bin/sh\necho fleet-claude\n");
    let web_area = f.fleet_root.join(".repo-tools/web");
    let probe = "mkdir -p \"$NPM_CONFIG_PREFIX/bin\" && \
                 printf '#!/bin/sh\\necho repo-claude\\n' > \"$NPM_CONFIG_PREFIX/bin/claude\" && \
                 chmod +x \"$NPM_CONFIG_PREFIX/bin/claude\"; \
                 printf 'planted %s\\n' \"$NPM_CONFIG_PREFIX/bin/claude\"; \
                 printf 'ran %s\\n' \"$(claude)\"";
    let extra = format!(
        "--tmpfs /usr/local/share --bind {} /usr/local/share/npm-global/bin",
        skein::util::sh_quote(fleet_bin.to_string_lossy().as_ref())
    );
    let said = in_repo_box_with(&f, "web-main", "web", probe, &web_area, &extra);
    assert!(
        web_area.join("tools/bin/claude").is_file(),
        "the probe did not plant a claude in the area's bin, so nothing below is about one:\n{said}"
    );
    assert_eq!(
        answer(&said, "ran"),
        "fleet-claude",
        "the repo's own claude in its tools area shadows the fleet's:\n{said}"
    );
}

/// **A file held open inside a box, where the box sees its repo's area at `~/.repo-tools`, marks
/// that version open in that repo's area, and not the same version in another repo's** (SKEIN-1432:
/// a version is removable only while no running box of the repo has a file in it open).
///
/// skein looks from outside every box, at the whole process table; a box process spells the area
/// `<its home>/.repo-tools`, as every box of every repo does, so which area it is has to be asked of
/// the process's own root. A box of `web` holds a file of a Rust toolchain open; `other` has the
/// same toolchain at the same place in its own area.
///
/// What would make it fail: matching on the path inside the area without asking which area it is
/// (`other`'s toolchain reads open); asking the host's view of the path rather than the process's
/// root (the box's `~/.repo-tools` is not there outside it, and nothing reads open).
#[test]
fn a_file_a_box_holds_open_marks_the_version_open_in_its_repos_area_only() {
    if !bwrap_works() {
        skip("bwrap cannot make a user namespace here, so whether skein sees a box's open tool is unchecked");
        return;
    }
    let f = Fleet::make("repotoolsopen");
    let tc = "rustup/toolchains/1.80.0-x86_64-unknown-linux-gnu";
    let web_area = f.fleet_root.join(".repo-tools/web");
    let other_area = f.fleet_root.join(".repo-tools/other");
    for area in [&web_area, &other_area] {
        fs::create_dir_all(area.join(tc).join("bin")).unwrap();
        fs::write(area.join(tc).join("bin/rustc"), "x").unwrap();
    }
    let ready = f.fleet_root.join("web-main/tree/ready");
    let done = f.fleet_root.join("web-main/tree/done");
    let hold = format!(
        "exec 3<\"$SKEIN_REPO_TOOLS/{tc}/bin/rustc\"\n\
         : > {ready}\n\
         for _ in $(seq 1 300); do [ -e {done} ] && break; sleep 0.1; done\n\
         echo held",
        ready = skein::util::sh_quote(ready.to_string_lossy().as_ref()),
        done = skein::util::sh_quote(done.to_string_lossy().as_ref()),
    );
    let (said, open) = std::thread::scope(|sc| {
        let boxed = sc.spawn(|| in_repo_box(&f, "web-main", "web", &hold, &web_area));
        for _ in 0..300 {
            if ready.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let open = ready
            .exists()
            .then(|| skein::fleet::open_tool_files(&[web_area.clone(), other_area.clone()]));
        fs::write(&done, "").unwrap();
        (boxed.join().unwrap(), open)
    });
    let open = open.expect("the box never came up to hold the file");
    assert_eq!(said.trim(), "held", "{said}");
    let open = open.expect("the process table can be read");
    let none = std::collections::BTreeSet::new();
    let web = open.get(&web_area.display().to_string()).unwrap_or(&none);
    let other = open.get(&other_area.display().to_string()).unwrap_or(&none);
    assert!(
        skein::fleet::version_is_open(web, tc),
        "a file a box of web holds open in its area was not seen: {open:?}"
    );
    assert!(
        !skein::fleet::version_is_open(other, tc),
        "another repo's same toolchain read open: {open:?}"
    );
}

/// **Every agent in a box runs `skein-lock` by name, and no box can change it**
/// (SKEIN-1436). Claude Code puts its plugin's `bin` on its own PATH; this probe runs on the box's
/// PATH alone, so it holds without that.
///
/// What would make it fail: the `~/.skein-bin` bind dropped (not found), it left off `box_path`
/// (not found), the turn-state variant installed without the command (not found), or the bind
/// read-write (`wrote`).
#[test]
fn every_agent_in_a_box_has_skein_lock_and_cannot_change_it() {
    if !bwrap_works() {
        skip(
            "bwrap cannot make a user namespace here, so whether a box has skein-lock is unchecked",
        );
        return;
    }
    let f = Fleet::make("skeinlock1436");
    let root = f.fleet_root.to_string_lossy().into_owned();
    for (path, body) in skein::probes::plugin_install_under(&root) {
        let p = std::path::Path::new(&path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        crate::common::write_executable(p, body);
    }
    let probe = "command -v skein-lock >/dev/null && skein-lock -- echo lock-ran || echo lock-missing\n\
                 { printf x > \"$HOME/.skein-bin/skein-lock\"; } 2>/dev/null && echo wrote || echo kept";
    let web_area = f.fleet_root.join(".repo-tools/web");
    let said = in_repo_box(&f, "web-main", "web", probe, &web_area);
    assert!(said.contains("lock-ran"), "{said}");
    assert!(said.contains("kept"), "a box wrote over skein-lock: {said}");
    assert!(
        web_area.join(".locks/tools").exists(),
        "skein-lock did not take the repo's lock"
    );
}

/// **Every agent in a box runs `skein-port` by name, and its claim lands in the box's own port
/// queue** (SKEIN-1880). This probe runs on the box's PATH alone, as a Codex session or the owner's
/// own shell does, with no Claude plugin `bin` on it, and through the launcher's own drop-box loop.
///
/// What would make it fail: the turn-state variant installed without the command (*"port-missing"*),
/// or `ports` dropped from the launcher's drop-box loop (*"no claim landed"*).
#[test]
fn every_agent_in_a_box_has_skein_port_and_claims_land_in_its_port_queue() {
    if !bwrap_works() {
        skip(
            "bwrap cannot make a user namespace here, so whether a box has skein-port is unchecked",
        );
        return;
    }
    let f = Fleet::make("skeinport1880");
    let root = f.fleet_root.to_string_lossy().into_owned();
    for (path, body) in skein::probes::plugin_install_under(&root) {
        let p = std::path::Path::new(&path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        crate::common::write_executable(p, body);
    }
    // The fixture makes every drop-box; this test is about the launcher making this one.
    let queue = f.fleet_root.join(".skein/ports/requests/web-main");
    fs::remove_dir_all(&queue).unwrap();
    assert!(!queue.exists(), "the fixture's port queue is still there");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let probe = format!(
        "command -v skein-port >/dev/null || {{ echo port-missing; exit 0; }}\n\
         SKEIN_BOX=web-main skein-port {port} 2>&1"
    );
    let web_area = f.fleet_root.join(".repo-tools/web");
    let said = in_repo_box(&f, "web-main", "web", &probe, &web_area);
    assert!(!said.contains("port-missing"), "{said}");
    assert!(
        queue.join(port.to_string()).is_file(),
        "no claim landed in the box's port queue:\n{said}"
    );
}

/// What a probe says about the cache names a box's session holds: `<name> <value>`, or `none`.
const CACHE_ENV: &str = r#"for n in CARGO_HOME CARGO_INSTALL_ROOT RUSTC_WRAPPER SCCACHE_DIR SCCACHE_SERVER_UDS SCCACHE_CACHE_SIZE npm_config_cache npm_config_store_dir PIP_CACHE_DIR UV_CACHE_DIR GOPATH GOBIN; do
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
/// compiler wrapper** (SKEIN-1373, the owner's decision of 2026-11-06). Real bwrap, the launcher's
/// own fleet-scope reading of `SKEIN_BOX_KINDS` and its own session exports, in production's order,
/// for three boxes:
///
///   * a rust repo whose area has a runnable `sccache` in its `bin`: cargo's whole home in the
///     area, no npm, pip or go cache, and no `RUSTC_WRAPPER` or `SCCACHE_*`. sccache waits on
///     SKEIN-1479 (its server compiles outside the job that asked, in a cgroup that then cannot be
///     removed) and SKEIN-1481 (no hits across worktrees or boxes with sccache 0.13);
///   * a node repo: npm's cache in the area and no `CARGO_HOME`, while `cargo install` still lands
///     in the area and a cargo tool installed there still runs;
///   * a box whose kinds skein could not tell: every kind's cache, as before kinds.
///
/// # What would make this fail
///
///   * The kind ifs dropped, every cache exported for every repo: the node box has `CARGO_HOME`.
///   * The fleet-scope reading dropping `$SKEIN_BOX_KINDS`, which is every kind: the rust box gets
///     npm's.
///   * A `RUSTC_WRAPPER=sccache` export put back, guarded on sccache running or not: the rust box
///     has it.
///   * `CARGO_INSTALL_ROOT` moved into the rust if: the node box's `cargo install` root is `none`.
///   * The unset default not every kind: the untold box loses a cache.
#[test]
fn a_repos_kinds_decide_its_caches_and_no_box_gets_a_compiler_wrapper() {
    if !bwrap_works() {
        skip("bwrap cannot make a user namespace here, so which caches a box gets is unchecked");
        return;
    }
    let f = Fleet::make("repokinds1373");
    let area = |repo: &str| f.fleet_root.join(".repo-tools").join(repo);
    for repo in ["rs", "js", "old"] {
        fs::create_dir_all(area(repo).join("tools/bin")).unwrap();
    }
    stub(&area("rs").join("tools/bin/sccache"), "stub-sccache");
    stub(&area("js").join("tools/bin/skein-test-tool"), "tool-ran");
    let run = |name: &str, repo: &str, kinds: Option<&str>| {
        in_repo_box_of_kinds(&f, name, repo, CACHE_ENV, &area(repo), "", kinds)
    };
    let rs = run("rs-main", "rs", Some("rust"));
    let js = run("js-main", "js", Some("node"));
    let old = run("old-main", "old", None);
    let seen = |repo: &str, rel: &str| {
        // The box sees its area at `~/.repo-tools`, its own home's.
        f.fleet_root
            .join(format!("{repo}-main"))
            .join("home")
            .join(".repo-tools")
            .join(rel)
            .display()
            .to_string()
    };

    assert_eq!(answer(&rs, "CARGO_HOME"), seen("rs", "cache/cargo"), "{rs}");
    for name in [
        "npm_config_cache",
        "npm_config_store_dir",
        "PIP_CACHE_DIR",
        "UV_CACHE_DIR",
        "GOPATH",
    ] {
        assert_eq!(
            answer(&rs, name),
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
                answer(report, name),
                "none",
                "the {label} repo's box got {name}, a compiler cache that waits on SKEIN-1479 and \
                 SKEIN-1481:\n{report}"
            );
        }
    }

    for name in ["CARGO_HOME", "PIP_CACHE_DIR", "GOPATH"] {
        assert_eq!(
            answer(&js, name),
            "none",
            "a node repo's box got {name}:\n{js}"
        );
    }
    assert_eq!(
        answer(&js, "npm_config_cache"),
        seen("js", "cache/npm"),
        "{js}"
    );
    assert_eq!(
        answer(&js, "CARGO_INSTALL_ROOT"),
        seen("js", "tools"),
        "a node repo's cargo install no longer lands in its area:\n{js}"
    );
    assert_eq!(
        answer(&js, "tool"),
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
            answer(&old, name),
            seen("old", rel),
            "a box whose kinds were not told lost {name}:\n{old}"
        );
    }
}
