//! A `claude` installed into a repo's tools area (SKEIN-1431) does not shadow the fleet's.
//!
//! The rest of the area's behaviour is read from started boxes, in `tests/fleet_launch/repotools.rs`.
//! This one still lifts the launcher's blocks, because what it needs is the fleet's npm prefix at
//! `/usr/local/share/npm-global/bin`, the path `box_path` names, holding a `claude`: a started box
//! sees the machine's own prefix there, which a test cannot write, so the prefix is a fixture
//! bound over it here with an extra bwrap argument.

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

/// Where the launcher says the area is in the box, lifted: `$repo_tools`, which it hands to the
/// session block. Needs `$tools_at` from [`held_block`] and `$HOME`.
fn repo_tools_line() -> String {
    lift(
        r#"repo_tools="""#,
        r#"[ -z "$tools_at" ] || repo_tools="$HOME/.repo-tools""#,
        "repo-tools path",
    )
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

/// Start covered box `name` of repo `repo` and run `probe` in it, with the launcher's isolation
/// block, the tools area as a start binds it, the session's exports and its `box_path`, in production's order,
/// and `extra` appended to the bwrap arguments after the launcher's. `$2` is `arg`.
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
    let fd = |what: &str| -> Option<i32> {
        handed
            .split(' ')
            .find_map(|p| p.strip_prefix(what)?.strip_prefix('=')?.parse().ok())
    };
    let box_home = root.join("home").to_string_lossy().into_owned();
    // The binds `skein box-start --bwrap` puts after the walls, from the same builders.
    let given = [
        skein::fleet::binds::tools_area(&box_home, fd("tools")),
        skein::fleet::binds::skein_bin(&box_home, fd("skeinbin")),
    ]
    .concat();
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
         binds+=({given})\n\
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
        iso = applied_walls(),
        held = held_block(),
        tools = repo_tools_line(),
        kinds_env = match kinds {
            Some(k) => format!("export SKEIN_BOX_KINDS={}\n", skein::util::sh_quote(k)),
            None => "unset SKEIN_BOX_KINDS\n".to_string(),
        },
        kinds = repo_kinds_block(),
        given = given
            .iter()
            .map(|w| skein::util::sh_quote(w))
            .collect::<Vec<_>>()
            .join(" "),
        inside = skein::util::sh_quote(&inside),
        arg = q(arg),
    );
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
