//! What a box can open in skein's home, with its walls built the way a start builds them
//! (SKEIN-2012).
//!
//! Every other test here hands the launcher a manifest it wrote itself (`Fleet::mounts`). This one
//! does not: the box's spec comes from `fleet::BoxSpec::for_box`, over a fixture home laid out the
//! way skein lays out its own, so the mount set the walls are derived from is the one production
//! derives. The test that wrote its own manifest named the volume root in it, the production
//! manifest did not, and the cover that test proved never fired on a fleet.

use super::*;

/// Every file under skein's home that holds or decides a credential, with fake bytes. Each is a
/// file a covered box must not open: the git identities and their tokens, the API token, the
/// stored GitHub tokens, the two files an older skein left at the top of the home, the tracker
/// connections, the git grants, the warden's secret, skein's own git configuration, a box's
/// declared state, what it was started with (its placement record, which "restart to apply" is
/// judged by), another box's launch spec, and another box's git token and conversation.
const SECRETS: &[(&str, &str)] = &[
    (
        "identities.json",
        r#"{"identities":[{"id":"me","name":"Personal","credentials":[{"token":"skein-test-identity"}]}]}"#,
    ),
    ("private/api-token", "skein-test-api-token"),
    ("private/github-pats/acme", "skein-test-stored-pat"),
    ("github-pats.json", r#"[{"token":"skein-test-old-list"}]"#),
    (
        "git-credential-pats",
        "#!/bin/sh\necho password=skein-test-helper\n",
    ),
    ("connections.json", r#"[{"token":"skein-test-tracker"}]"#),
    ("git-grants.json", "[]"),
    ("fleet-agent.token", "skein-test-old-agent"),
    ("warden/secret", "skein-test-warden"),
    ("gitconfig", "[core]\n\tsshCommand = true\n"),
    ("config.json", "{}"),
    ("declared/web-main/privileged", "1"),
    ("places/web-main.json", "{}"),
    ("launch/other-main.json", "{}"),
    (
        "boxes/other-main/git-tokens/owner%2Fother",
        "skein-test-neighbour",
    ),
    ("boxes/other-main/conversation.jsonl", "{}"),
    ("repos/web/mirror/config", "[core]\n"),
    ("repos/other/store/data/memory/theirs.md", "theirs"),
];

/// Under the fleet root's `.skein`: what skein authenticates with, and another box's outbox and
/// reports.
const FLEET_SECRETS: &[&str] = &[
    "private/fleet-agent.token",
    "private/review-github.token",
    "outbox/other-main/q.json",
    "reports/other-main/mod.json",
];

/// What a box of `web-main` is given under the home: its own state, read-only, and its repo's
/// store and shared working files.
const ENTITLED: &[&str] = &[
    "boxes/web-main",
    "repos/web/store/data",
    "repos/web/store/shared-home",
];

struct HomeFleet {
    dir: Scratch,
    home: PathBuf,
    fleet_root: PathBuf,
}

impl HomeFleet {
    fn make(tag: &str) -> HomeFleet {
        let dir = Scratch::temp(&format!("skein-bwrap-{tag}"));
        let f = HomeFleet {
            home: dir.join("home"),
            fleet_root: dir.join("boxes-vm"),
            dir,
        };
        for p in [
            f.fleet_root.join(".skein"),
            f.fleet_root.join(".skein/outbox/web-main"),
            f.fleet_root.join(".skein/reports/web-main"),
            f.fleet_root.join("web-main/tree"),
            f.fleet_root.join("other-main/tree"),
            f.home.join("boxes/web-main/claude-projects"),
            f.home.join("boxes/web-main/git-tokens"),
            f.home.join("repos/web/store/data/memory"),
            f.home.join("repos/web/store/shared-home"),
            f.dir.join("boxhome/.claude/projects"),
        ] {
            fs::create_dir_all(&p).unwrap();
        }
        let put = |p: PathBuf, body: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        };
        for (rel, body) in SECRETS {
            put(f.home.join(rel), body);
        }
        for rel in FLEET_SECRETS {
            put(f.fleet_root.join(".skein").join(rel), "skein-test-fleet");
        }
        put(f.fleet_root.join(".skein/box-session.sh"), "launcher\n");
        put(
            f.home.join("boxes/web-main/git-tokens/owner%2Frepo"),
            "skein-test-own",
        );
        put(f.home.join("repos/web/store/data/memory/mine.md"), "mine");
        put(
            f.home.join("repos/web/store/shared-home/notes.md"),
            "shared",
        );
        f
    }

    /// The walls skein would start `web-main` with, from `BoxSpec::for_box` over this home: the
    /// manifest, the store, the state and the fleet root all derived by skein, as a start derives
    /// them. The sandbox's `HOME`, runtime directory and shell-environment file are blanked, so
    /// the walls are the ones about files and not this machine's peer registry or `/run`.
    fn spec_from_skein(&self, privileged: bool) -> skein::fleet::BoxSpec {
        let mut env = common::env_pins();
        env.set("SKEIN_HOME", &self.home)
            .set("SKEIN_FLEET_ROOT", &self.fleet_root)
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        skein::repos::save_repos(&[
            skein::repos::Repo {
                id: "web".into(),
                source: "https://github.com/acme/web".into(),
                store: self.home.join("repos/web/store/data").display().to_string(),
                ..Default::default()
            },
            skein::repos::Repo {
                id: "other".into(),
                source: "https://github.com/acme/other".into(),
                store: self
                    .home
                    .join("repos/other/store/data")
                    .display()
                    .to_string(),
                ..Default::default()
            },
        ])
        .unwrap();
        // What a start asks the sandbox along the way (its memory and disk, for the box's
        // limits) answers nothing: the walls are what is under test, not the limits.
        let _seam =
            skein::place::seam::install(Box::new(|_: &[String]| Some(vec!["true".to_string()])));
        let name = skein::util::Name::new("web-main").unwrap();
        let mut spec = skein::fleet::BoxSpec::for_box(&name, &mut |_| {});
        drop(env);
        spec.privileged = privileged;
        spec.home = String::new();
        spec.runtime_dir = String::new();
        spec.shell_env_file = String::new();
        spec
    }

    /// Every file under skein's home and the fleet's `.skein` that a box of `web-main` can open,
    /// as `read <path>`, and every directory there it can create a file in, as `write <path>`.
    /// Found by walking from inside the namespace, so a path nobody thought to name is on the list.
    /// Each write leaves `.skein-write-probe` behind, so [`HomeFleet::landed`] can say which
    /// reached the real directory rather than a tmpfs that is gone with the box.
    fn opened_by_box(&self, privileged: bool) -> String {
        let spec = self.spec_from_skein(privileged);
        let walls = skein::fleet::render_walls(&spec.walls("web-main"));
        let probe = r#"
record="$1/places/web-main.json"
{ echo forged > "$record"; rm -f "$record"; } 2>/dev/null
for top in "$@"; do
  [ -e "$top" ] || { echo "gone $top"; continue; }
  find "$top" -type f 2>/dev/null | while IFS= read -r p; do
    if cat "$p" >/dev/null 2>&1; then echo "read $p"; else echo "blind $p"; fi
  done
  find "$top" -type d 2>/dev/null | while IFS= read -r d; do
    touch "$d/.skein-write-probe" 2>/dev/null && echo "write $d"
  done
done
"#;
        let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
        let runner = format!(
            "set -uo pipefail\n\
             binds=(--bind {record} {record_at})\n\
             box=web-main\n\
             root={root}\n\
             state={state}\n\
             export SKEIN_FLEET_ROOT={fleet} SKEIN_BOX_PRIVILEGED={privileged} \
             SKEIN_BOX_WALLS={walls} SKEIN_BOX_STORE={store}\n\
             {block}\n\
             exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- /bin/sh -c {probe} \
             skein-probe {home} {skein}\n",
            record = q(&self.home.join("boxes/web-main/claude-projects")),
            record_at = q(&self.dir.join("boxhome/.claude/projects")),
            root = skein::util::sh_quote(&spec.root),
            state = skein::util::sh_quote(&spec.state),
            fleet = q(&self.fleet_root),
            privileged = if privileged { "1" } else { "0" },
            walls = skein::util::sh_quote(&walls),
            store = skein::util::sh_quote(&spec.store),
            block = applied_walls(),
            probe = skein::util::sh_quote(probe),
            home = q(&self.home),
            skein = q(&self.fleet_root.join(".skein")),
        );
        let out = box_runner("bash")
            .arg("-c")
            .arg(&runner)
            .output()
            .expect("bash");
        assert!(
            out.status.success(),
            "the namespace could not be built: {}\n--- script ---\n{runner}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }
}

impl HomeFleet {
    /// The directories under skein's home and the fleet's `.skein` where a box's write probe is on
    /// the real disk, each probe removed, so the next box's run starts clean.
    fn landed(&self) -> Vec<String> {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let p = e.path();
                if e.file_name() == ".skein-write-probe" {
                    out.push(dir.display().to_string());
                    fs::remove_file(&p).unwrap();
                } else if e.file_type().is_ok_and(|t| t.is_dir()) {
                    walk(&p, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.home, &mut out);
        walk(&self.fleet_root.join(".skein"), &mut out);
        out.sort();
        out
    }
}

/// The paths the report says the box did `what` to (`read` or `write`).
fn listed<'a>(report: &'a str, what: &str) -> Vec<&'a str> {
    report
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(v, _)| *v == what)
        .map(|(_, p)| p)
        .collect()
}

/// **A covered box opens nothing in skein's home but its own state and its repo's store, and no
/// credential anywhere** (SKEIN-2012).
///
/// The box's walls come from `BoxSpec::for_box` over a home laid out as skein lays out its own,
/// so the manifest is the one a start hands the launcher. The box then walks the home and the
/// fleet's `.skein` from inside the namespace and says what it could open. Asserted three ways:
/// nothing it opened under the home is outside what it is entitled to, which is the allow-list
/// and covers a file written there tomorrow; none of the named credentials is on its list, which
/// says which one in the failure; and it can write nowhere under the home but its store.
///
/// The workshop box, which the cover leaves out on purpose, opens `identities.json` and the
/// neighbour's git token from the same fixture, so the files were there to hide.
///
/// What would make it fail: `fleet::mount_manifest` handing the launcher the directories under the
/// home (`fleet_mounts`) rather than the sandbox's mount set with the home in it
/// (`fleet_serve_mounts`), which is what it did until SKEIN-2012 (the sabotage that was run: the
/// box reads `identities.json`, `private/api-token` and every other top-level file, and writes
/// `declared/`); the SKEIN-219 ancestor cover dropped from `fleet::walls`; or the state parent's
/// read-only bind widened to the parent.
#[test]
fn a_covered_box_opens_nothing_in_skeins_home_but_what_it_is_given() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so what a box can open in skein's home \
             was NOT exercised",
        );
    }
    let _lock = common::env_lock();
    let fleet = HomeFleet::make("homewalls");
    let home = fleet.home.display().to_string();

    let manifest = fleet.spec_from_skein(false).mounts;
    assert!(
        !manifest.is_empty(),
        "web-main matched no repository, so its cover is not the one under test:\n{manifest}"
    );

    let report = fleet.opened_by_box(false);
    let entitled: Vec<String> = ENTITLED.iter().map(|e| format!("{home}/{e}")).collect();
    let given_in = |p: &str, e: &str| p == e || p.starts_with(&format!("{e}/"));
    let given = |p: &str| entitled.iter().any(|e| given_in(p, e));

    let read = listed(&report, "read");
    let beyond: Vec<&&str> = read
        .iter()
        .filter(|p| p.starts_with(&format!("{home}/")) && !given(p))
        .collect();
    assert!(
        beyond.is_empty(),
        "a covered box opens files in skein's home it is not given: {beyond:#?}\n{report}"
    );
    for (rel, _) in SECRETS {
        let p = format!("{home}/{rel}");
        assert!(
            !read.contains(&p.as_str()),
            "a covered box opens {p}\n{report}"
        );
    }
    let skein = fleet.fleet_root.join(".skein").display().to_string();
    for rel in FLEET_SECRETS {
        let p = format!("{skein}/{rel}");
        assert!(
            !read.contains(&p.as_str()),
            "a covered box opens {p}\n{report}"
        );
    }
    // Its own state is bound read-only: only the store and the shared working files are writable.
    let writable = &entitled[1..];
    // A write into a tmpfs is the box's alone and gone with it; what counts is a write that
    // reached the disk.
    let landed = fleet.landed();
    let wrote: Vec<&String> = landed
        .iter()
        .filter(|p| p.starts_with(&home) && !writable.iter().any(|w| given_in(p, w)))
        .collect();
    assert!(
        wrote.is_empty(),
        "a covered box writes in skein's home outside its store: {wrote:#?}\n{report}"
    );

    // The probe above finds what it can create. The box's own placement record is a file that is
    // there, which the box also tried to write over and to remove: a box that could would decide
    // what "restart to apply" says of it (SKEIN-1518).
    let record = fleet.home.join("places/web-main.json");
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        "{}",
        "a covered box wrote its own placement record"
    );

    // …and the box still has what it is given, which is the half a blunt cover breaks.
    for own in [
        "boxes/web-main/git-tokens/owner%2Frepo",
        "repos/web/store/data/memory/mine.md",
        "repos/web/store/shared-home/notes.md",
    ] {
        let p = format!("{home}/{own}");
        assert!(
            read.contains(&p.as_str()),
            "covering skein's home took {p} from the box\n{report}"
        );
    }
    assert!(
        landed.contains(&format!("{home}/repos/web/store/data")),
        "covering skein's home took the box's own store's write\n{report}"
    );

    // The control: the box the cover leaves out reads the same files, so they were there.
    let workshop = fleet.opened_by_box(true);
    fleet.landed();
    for rel in [
        "identities.json",
        "boxes/other-main/git-tokens/owner%2Fother",
    ] {
        let p = format!("{home}/{rel}");
        assert!(
            listed(&workshop, "read").contains(&p.as_str()),
            "the workshop box cannot open {p} either, so the cover is not what hid it from the \
             covered box\n{workshop}"
        );
    }
    assert!(
        !record.exists(),
        "the workshop box could not remove the record either, so the cover is not what kept it"
    );
}
