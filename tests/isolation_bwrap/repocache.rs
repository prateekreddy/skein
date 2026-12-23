//! A `claude` installed into a repo's tools area (SKEIN-1431) does not shadow the fleet's.
//!
//! The rest of the area's behaviour is read from started boxes, in `tests/fleet_launch/repotools.rs`.
//! This one builds the start's walls, binds and exports itself, because what it needs is the fleet's npm prefix at
//! `/usr/local/share/npm-global/bin`, the path `box_path` names, holding a `claude`: a started box
//! sees the machine's own prefix there, which a test cannot write, so the prefix is a fixture
//! bound over it here with an extra bwrap argument.

use super::*;

/// What a start gives the session of a box with an area at `tools` and every kind of repo, as a
/// shell's exports: the same list the session sets (`skein::place::SESSION_NAMES`), and its PATH.
fn session_exports(home: &str, tree: &Path, tools: &str, kinds: &str) -> String {
    let env = skein::place::session_env(&skein::place::SessionOf {
        home,
        tree: &tree.to_string_lossy(),
        fleet_root: "/nonexistent",
        tools,
        area: true,
        kinds,
        rustup_home: "",
        toolchain: false,
    });
    env.iter()
        .map(|(name, value)| (*name, value.clone()))
        .chain([("PATH", skein::place::box_path(home))])
        .map(|(name, value)| format!("export {name}={}\n", skein::util::sh_quote(&value)))
        .collect()
}

/// Start covered box `name` of repo `repo` and run `probe` in it, with the launcher's isolation
/// block, the tools area as a start binds it, and the session's exports, its PATH among them, in
/// production's order, and `extra` appended to the bwrap arguments after the launcher's. `$2` is `arg`.
fn in_repo_box_with(
    f: &Fleet,
    name: &str,
    repo: &str,
    probe: &str,
    arg: &Path,
    extra: &str,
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
    let box_home = root.join("home").to_string_lossy().into_owned();
    // Every kind, which is what a box whose kinds skein could not tell is given.
    let exports = session_exports(
        &box_home,
        &root.join("tree"),
        &format!("{box_home}/.repo-tools"),
        &skein::fleet::boxstart::repo_kinds(None),
    );
    let inside = format!("{exports}\n{probe}");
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
         export SKEIN_FLEET_ROOT={fleet} SKEIN_BOX_PRIVILEGED=0 \
         SKEIN_BOX_WALLS={walls} SKEIN_BOX_STORE={store}\n\
         {iso}\n\
         binds+=({given})\n\
         exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} {extra} -- \
           /bin/bash -c {inside} skein-probe \"$HOME/.repo-tools\" {arg}\n",
        name = skein::util::sh_quote(name),
        root = q(&root),
        state = q(&f.state_parent.join(name)),
        home = q(&root.join("home")),
        fleet = q(&f.fleet_root),
        walls = f.walls(name, Born::Covered, &store.to_string_lossy(), ""),
        store = q(&store),
        iso = applied_walls(),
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
