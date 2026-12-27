//! **What a move takes and a delete removes of every path skein keeps**, held as the table below and
//! read off the acts themselves: a home and a fleet root with a file at each path are packed as a
//! whole skein and as one repo, and the box and the copy a move leaves are deleted.

use super::bundle::{BundleReader, Manifest, KIND_MANIFEST};
use super::receive::{walk_units, Landing, Receipt};
use crate::testutil::{env_lock, env_pins, tempdir, EnvPins, TempDir};
use std::fs;
use std::path::{Path, PathBuf};

/// A path; whether it goes with the whole skein and whether it goes with its repo (`goes`; `named`
/// for one that stays and whose reason the report gives beside its name; `-` for one that stays and
/// is on the general list, past the five names a list shows, or told in the manifest); and whether
/// deleting its box, and deleting the copy a move left, removes it. Box `web-one` is of repo `web`.
const KEPT: &str = "
home/VERSION goes - - -
home/config.json goes - - -
home/repos.json goes - - -
home/connections.json goes - - -
home/substrate.json goes - - -
home/git-grants.json goes - - -
home/git-pair-grants.json goes - - -
home/identities.json goes - - -
home/usage.json goes - - -
home/usage-digests.json goes - - -
home/versions.json goes - - -
home/private/api-token named - - -
home/private/tokens/ours named - - -
home/private/machine/peers.json named - - -
home/private/ghbroker/boxes/web-one/key named named gone gone
home/tracking-revocations named - - -
home/jobs/queue.json named - - -
home/restarts.json named - - -
home/pauses.json - - - -
home/ci.json - - - -
home/browsers.json - - - -
home/substrate-failed.json - - - -
home/queue-refs.json - - - -
home/inbox-seen.json - - - -
home/github-app-reads.json - - - -
home/disk-announced.json - - - -
home/update.log - - - -
home/update.done - - - -
home/update.run - - - -
home/fleet-kit/kit - - - -
home/moves/web.sealed - - - -
home/.skein-unsealed/part - - - -
home/.skein-import-files/part - - - -
home/.skein-import/old/receipt.json - - - -
home/warden/secret - - - -
home/repo-folders/t1/f - - - -
home/gitconfig - - - -
home/server.log - - - -
home/server-started.json - - - -
home/written-at - - - -
home/github-pats.json - - - -
home/git-credential-pats - - - -
home/fleet-owner - - - -
home/fleet-owner.d/1 - - - -
home/fleet-owner.seen - - - -
home/.config.lock - - - -
home/.repos.lock - - - -
home/.identities.json.lock - - - -
home/locks/start/web-one.lock - - - -
home/made-up/web-one/f goes goes gone gone
home/rules/.person.jsonl goes - - -
home/rules/.lock goes - - -
home/declared/web-one/privileged goes goes gone gone
home/boxes/web-one/git-tokens/acme%2Fweb - named gone gone
home/boxes/web-one/rules.jsonl goes goes gone gone
home/boxes/web-one/permission/t1.json goes goes gone gone
home/boxes/web-one/tracking goes - gone gone
home/boxes/web-one/inbox/1.json - named gone gone
home/gitgate/web-one/r1.json goes named gone gone
home/substrate/web-one/p1.json goes named gone gone
home/asks/web-one/q1.json goes named gone gone
home/outbox/web-one/q1.json goes named gone gone
home/launch/web-one.json goes - gone gone
home/first-tasks/web-one goes - gone gone
home/places/web-one.json goes named teardown gone
home/starts/web-one.starting - named gone gone
home/starts/web-one.step - - gone gone
home/starts/web-one.err - - gone gone
home/boxes/web-one/claude-projects/p/s.jsonl goes goes - gone
home/boxes/web-one/repo-id goes goes - gone
home/boxes/web-one/repo-url goes named - gone
home/boxes/web-one/tracking-minted - named - gone
home/boxes/web-one/signals/resources.json - - - gone
home/boxes/web-one/signals.state - - - gone
home/boxes/web-one/limits.state - - - gone
home/boxes/web-one/ghbroker.route - - - gone
home/boxes/web-one/resize-1.tar - named - gone
home/repos/web/store/data/note goes goes - gone
home/repos/web/runs/journals/web-one.md goes goes - gone
home/rules/web.jsonl goes goes - gone
home/memory-history/web/HEAD goes goes - gone
fleet/.skein/outbox/web-one/q1.json goes named gone gone
fleet/.skein/substrate/requests/web-one/p1.json goes - gone gone
fleet/.skein/gitgate/requests/web-one/r1.json goes - gone gone
fleet/.skein/asks/requests/web-one/q1.json goes - gone gone
fleet/.skein/jobs/requests/web-one/j1.json - named gone gone
fleet/.skein/ports/requests/web-one/4173 - named gone gone
fleet/.skein/claims/requests/web-one/c1 - named gone gone
fleet/.skein/reports/web-one/session.json goes goes gone gone
fleet/.skein/reports/web-one/turn.json - - gone gone
fleet/.skein/private/fleet-login - - - -
fleet/.skein/box-session.sh - - - -
fleet/.skein/releases/1/skein - - - -
fleet/.repo-tools/web/bin/x - - - -
fleet/web-one/tree/f goes goes teardown gone
";

/// A path no list knows, in each kind of place one can turn up.
const UNKNOWN: &[&str] = &[
    "home/something-new.json",
    "home/boxes/web-one/something-new",
    "fleet/.skein/something-new/web-one",
];

struct Fixture {
    dir: TempDir,
    _env: EnvPins,
}

fn put(at: &Path, text: &str) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, text).unwrap();
}

/// What a file at `path` holds: what its reader takes, where one reads it on the way.
fn text_of(path: &str, home: &Path) -> String {
    match path {
        "home/VERSION" => format!("{}\n", super::SCHEMA),
        "home/repos.json" => {
            let store = crate::state::home::repo_store(home, "web").join("data");
            let to = serde_json::json!({ "machine": "mac-studio" });
            serde_json::json!([{
                "id": "web", "source": "/nowhere/web.git", "store": store, "archived": true,
                "moving": { "to": to, "at": "2026-12-11T10:00:00Z" },
            }])
            .to_string()
        }
        "home/connections.json" | "home/git-grants.json" | "home/git-pair-grants.json" => {
            "[]".into()
        }
        path if path.ends_with(".json") => "{}".into(),
        path => path.into(),
    }
}

impl Fixture {
    fn of_paths(paths: &[&str]) -> Fixture {
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", dir.join("home"))
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        for path in paths {
            put(&dir.join(path), &text_of(path, &dir.join("home")));
        }
        Fixture { dir, _env: env }
    }

    fn has(&self, path: &str) -> bool {
        fs::symlink_metadata(self.dir.join(path)).is_ok()
    }

    /// Pack with `send`, and land every unit of what it wrote: what it said, and where they landed.
    fn packed(
        &self,
        name: &str,
        send: impl Fn(&str) -> Result<String, String>,
    ) -> (String, PathBuf) {
        let file = self.dir.join(format!("{name}.skein"));
        let said = send(file.to_str().unwrap()).unwrap();
        let into = self.dir.join(name);
        let read = fs::File::open(&file).unwrap();
        let mut reader = BundleReader::open(std::io::BufReader::new(read))
            .ok()
            .unwrap();
        let (payload, _) = reader.frame(KIND_MANIFEST, "the manifest").ok().unwrap();
        let manifest: Manifest = serde_json::from_slice(&payload).unwrap();
        let landed = walk_units(
            &mut reader,
            &manifest,
            &Anywhere(into.clone()),
            &mut Receipt::default(),
            &mut 0,
        );
        assert!(landed.is_ok(), "{name} did not land");
        (said, into)
    }

    fn fleet_moved(&self) -> (String, PathBuf) {
        self.packed("whole", |file| {
            super::migrate_send(file, &Default::default())
        })
    }

    fn repo_moved(&self) -> (String, PathBuf) {
        self.packed("one", |file| {
            super::send_repo("web", file, &Default::default())
        })
    }

    /// What is left of box `web-one` once its teardown has been and its delete is done.
    fn delete_box(&self) {
        fs::remove_dir_all(self.dir.join("fleet/web-one")).unwrap();
        let _ = fs::remove_file(self.dir.join("home/places/web-one.json"));
        crate::fleet::forget_departed_box(&crate::util::Name::new("web-one").unwrap()).unwrap();
    }

    /// The paths deleting the copy of `web` left here would remove.
    fn copy(&self) -> Vec<PathBuf> {
        crate::repos::update_repos(|repos| {
            repos[0].moving.as_mut().unwrap().arrived = true;
            Ok(())
        })
        .unwrap();
        let boxes = ["web-one".to_string()];
        let listed = crate::repos::copy_left_behind("web", &boxes).unwrap();
        listed.into_iter().map(|(path, _)| path).collect()
    }
}

struct Anywhere(PathBuf);

impl Landing for Anywhere {
    fn stage(&self, _: &str) -> PathBuf {
        self.0.join("stage")
    }
    fn root(&self, top: &str) -> Option<PathBuf> {
        let at = self.0.join(top);
        fs::create_dir_all(&at).unwrap();
        Some(at)
    }
    fn save(&self, _: &Receipt) -> Result<(), String> {
        Ok(())
    }
}

/// **Every path is taken and removed exactly as the table says.**
///
/// What would make it fail: a path that goes with a move staying behind, or one that stays going; or
/// a delete that leaves what it removed, or removes what it left.
#[test]
fn each_path_is_moved_and_deleted_as_the_table_says() {
    let _lock = env_lock();
    let rows: Vec<&str> = KEPT.lines().filter(|line| !line.is_empty()).collect();
    let paths: Vec<&str> = (rows.iter())
        .map(|row| row.split_whitespace().next().unwrap())
        .chain(UNKNOWN.iter().copied())
        .collect();
    let fx = Fixture::of_paths(&paths);
    let moved = [fx.fleet_moved(), fx.repo_moved()];
    // Each is named: tokens whose row is wrong and says they go, and a file of the box no row knows.
    let named = |said: &str, label: &str, path: &str| {
        let line = said.lines().find(|line| line.contains(label));
        assert!(
            line.unwrap_or_default().contains(path),
            "{label}: {path}\n{said}"
        );
    };
    named(
        &moved[0].0,
        "Credentials, which never travel",
        "home/git-credential-pats",
    );
    let unlisted = "Not on the list of skein state that travels";
    named(&moved[1].0, unlisted, "home/boxes/web-one/something-new");
    let copy = fx.copy();
    fx.delete_box();
    let teardown = ["fleet/web-one/", "home/places/web-one"];
    let says = |path: &str| {
        let goes = |(said, into): &(String, PathBuf)| {
            // A report names what stays by the row's path, a directory where the file is in one.
            let named = Path::new(path)
                .ancestors()
                .filter_map(Path::to_str)
                .any(|at| !at.is_empty() && purposes(said).contains(&format!("{at} (")));
            match (into.join(path).exists(), named) {
                (true, _) => "goes",
                (false, true) => "named",
                (false, false) => "-",
            }
        };
        let by_box = match () {
            _ if teardown.iter().any(|t| path.starts_with(t)) => "teardown",
            _ if fx.has(path) => "-",
            _ => "gone",
        };
        let at = fx.dir.join(path);
        let by_copy = if copy.iter().any(|row| at.starts_with(row)) {
            "gone"
        } else {
            "-"
        };
        format!(
            "{path} {} {} {by_box} {by_copy}",
            goes(&moved[0]),
            goes(&moved[1])
        )
    };
    let found: Vec<String> = paths.iter().map(|path| says(path)).collect();
    let of_unknown = |path: &&str| {
        format!(
            "{path} - - - {}",
            if path.contains("boxes/") { "gone" } else { "-" }
        )
    };
    let want: Vec<String> = (rows.iter().map(|row| row.to_string()))
        .chain(UNKNOWN.iter().map(of_unknown))
        .collect();
    assert_eq!(found, want, "\n{}", found.join("\n"));
}

/// What a move's report says stays on purpose, each path followed by ` (`.
fn purposes(said: &str) -> String {
    let line = said.lines().find(|line| line.contains("Left on purpose"));
    line.unwrap_or_default().replace(", ", " (, ")
}
