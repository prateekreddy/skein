//! The files at the top of skein's home: its settings, its repos and identities, and the files a
//! single module owns. One function per path, each given the home, so the layout of the home is
//! written down once (SKEIN-1975). What each file holds is the reader's, in `state` for the files
//! `tools/state-paths-check.py` lists in `FORMATS`; the locks the home's writers take are
//! [`super::locks`]'.
//!
//! Each box's own state directory is [`super::boxes`]'s, the placement and start records are
//! [`super::places`]' and [`super::starts`]', what skein decided about a box is
//! [`super::declared`]'s, and the grants files are [`super::access`]'s.

use super::belongs::{self, Moves::*, Part};
use std::path::{Path, PathBuf};

/// The files and directories of the home that are no one box's and no one repo's. Each line is one of
/// them whole: its path function, its name, whether it goes with a move of the whole skein, and the
/// lock its writers take. The line is its row in [`belongs`] too, so there is no path without one.
macro_rules! home_files {
    ($($(#[$doc:meta])* $of:ident = $name:literal, $moves:expr $(, $lock:literal)?;)*) => {
        $($(#[$doc])* pub fn $of(home: &Path) -> PathBuf {
            home.join($name)
        })*

        pub(super) const FILES: &[Part] = &[$(
            belongs::of_home(concat!("home/", $name), $moves, &[$($lock)?])
        ),*];
    };
}

home_files! {
    /// skein's settings: `config.json`.
    config = "config.json", Goes, ".config.lock";
    /// The repositories skein knows: `repos.json`.
    repos = "repos.json", Goes, ".repos.lock";
    /// The git identities and their tokens: `identities.json`.
    identities = "identities.json", Goes, ".identities.json.lock";
    /// The work-tracking connections: `connections.json`.
    connections = "connections.json", Goes, ".connections.json.lock";
    /// Agent tokens still to be revoked at the connection that minted them: `tracking-revocations`.
    tracking_revocations = "tracking-revocations", Stays("work-tracking tokens still to be withdrawn, which are secrets"), ".tracking-revocations.lock";
    /// What skein's agents are called at a tracker: `tracking-names`.
    tracking_names = "tracking-names", Goes, ".tracking-names.lock";
    /// The entry each component's new boxes start on: `versions.json`.
    versions = "versions.json", Goes, ".versions.json.lock";
    /// The boxes being restarted onto this build, and each one's notice: `restarts.json`.
    restarts = "restarts.json", Stays("restarts under way: every box starts afresh on the new fleet"), ".restarts.json.lock";
    /// The sandbox's pauses skein-server has seen, whose contents `jobs::pulse` owns: `pauses.json`.
    pauses = "pauses.json", Here;
    /// `ci.json`, whose contents the `ci` module owns.
    ci = "ci.json", Here, ".ci.json.lock";
    /// `browsers.json`, whose contents `fleet::browsers` owns.
    browsers = "browsers.json", Here, ".browsers.json.lock";
    /// `substrate.json`, whose contents the `substrate` module owns.
    substrate = "substrate.json", Goes, ".substrate.json.lock";
    /// `substrate-failed.json`, whose contents `fleet::substrate` owns.
    substrate_failed = "substrate-failed.json", Here;
    /// `queue-refs.json`, whose contents the `reply` module owns.
    queue_refs = "queue-refs.json", Here, ".queue-refs.json.lock";
    /// `inbox-seen.json`, whose contents the `seen` module owns.
    inbox_seen = "inbox-seen.json", Here, ".inbox-seen.json.lock";
    /// `github-app-reads.json`, whose contents `gitgate::mint` owns.
    github_app_reads = "github-app-reads.json", Here, ".github-app-reads.json.lock";
    /// `disk-announced.json`, whose contents the `announce` module owns.
    disk_announced = "disk-announced.json", Here;
    /// `usage.json`, the tally the `usage` module keeps.
    usage = "usage.json", Goes;
    /// `usage-digests.json`, the per-file digests beside the `usage` tally.
    usage_digests = "usage-digests.json", Goes;
    /// `update.log`, the `update` module's log.
    update_log = "update.log", Here;
    /// `update.done`, which the `update` module writes when an update ends.
    update_done = "update.done", Here;
    /// `update.run`, the `update` module's record of an update under way.
    update_run = "update.run", Here;
    /// `released.json`, the latest release of skein as the `update` module last heard it.
    released = "released.json", Here;
    /// `fleet-kit/`, which `fleet::kit` owns.
    fleet_kit = "fleet-kit", Here;
    /// `moves/`, which `repos::moved` owns.
    moves = "moves", Here;
    /// `.skein-unsealed/`, which `volume::carry` owns.
    unsealed = ".skein-unsealed", Here;
    /// `.skein-import-files/`, which skein-server's repository move owns.
    import_files = ".skein-import-files", Here;
    /// `.skein-import/`: each repo's import while it lands, and its receipt, which `volume::repo` owns.
    imports = ".skein-import", Here;
    /// What no box may read, the half of the home the cover keeps from every box: `private/`.
    private = "private", Stays("tokens, logins and pairings, which never travel");
    /// The warden's home on this volume: `warden/`.
    warden = "warden", Here;
    /// The folders a person handed skein to make repos of, while they are staged: `repo-folders/`.
    repo_folders = "repo-folders", Here;
    /// The git configuration skein's own git runs with: `gitconfig`.
    gitconfig = "gitconfig", Here;
    /// The heavy-work queue's directory: `jobs/`.
    jobs = "jobs", Stays("the queue of heavy work: nothing runs across a move");
    /// The server's own log: `server.log`.
    server_log = "server.log", Here;
    /// The volume's schema version, one number: `VERSION`.
    version = "VERSION", Goes;
    /// Left in a volume by a copy an earlier skein started and did not finish: `MIGRATING`. Nothing
    /// writes it now; a volume holding it is refused (`volume::ensure_volume`).
    migrating = "MIGRATING", Here;
    /// Left in a volume an earlier skein copied elsewhere, naming where it went: `moved-to`. Nothing
    /// writes it now, and it is not a pointer skein follows: a volume holding it is refused, with the new
    /// path named.
    moved_to = "moved-to", Here;
    /// Where a volume records the path it was written at: `written-at`.
    ///
    /// A separate marker from `moved-to`, which answers the opposite question — that one is left on the
    /// volume somebody *left*, this one is on the volume somebody is using. A single file could not say
    /// both: an installation that was moved away from and then copied somewhere is two facts.
    written_at = "written-at", Here;
    /// The grants file, `git-grants.json`, on the host beside `repos.json`: never in the fleet root,
    /// which dies with the sandbox, so a rebuild does not have every box asking again for access its
    /// owner already approved.
    git_grants = "git-grants.json", Goes, ".git-grants.json.lock";
    /// The standing grants for a pair of repositories, beside [`git_grants`] and for its reasons:
    /// `git-pair-grants.json`.
    git_pair_grants = "git-pair-grants.json", Goes, ".git-pair-grants.json.lock";
}

/// A box's first task, kept by `sandbox`: `first-tasks/<name>`.
pub fn first_task(home: &Path, name: &str) -> PathBuf {
    home.join("first-tasks").join(name)
}

/// The GitHub broker's CA, book and egress logs, under [`private`]: `private/ghbroker/`.
pub fn ghbroker(home: &Path) -> PathBuf {
    private(home).join("ghbroker")
}

/// This machine's own pairing and visiting records, under [`private`]: `private/machine/`.
pub fn machine(home: &Path) -> PathBuf {
    private(home).join("machine")
}

/// The secret skein and the warden share: `warden/secret`.
pub fn warden_secret(home: &Path) -> PathBuf {
    warden(home).join("secret")
}

/// Every repo's own record of its repo-wide rules: `rules/`.
pub fn rules(home: &Path) -> PathBuf {
    home.join("rules")
}

/// Repo `repo`'s record of its repo-wide rules: `rules/<repo>.jsonl`.
pub fn repo_rules(home: &Path, repo: &str) -> PathBuf {
    rules(home).join(format!("{repo}.jsonl"))
}

/// The owner's record of the rules for every box in every repo: `rules/.person.jsonl`. Dotted, so
/// it is never a repo's: a repo id cannot start with a dot (`util::valid_name`).
pub fn person_rules(home: &Path) -> PathBuf {
    rules(home).join(".person.jsonl")
}

/// The history skein keeps of every repo's memory files: `memory-history/`.
pub fn memory_history(home: &Path) -> PathBuf {
    home.join("memory-history")
}

/// The history of repo `repo`'s memory files: `memory-history/<repo>/`.
pub fn repo_memory_history(home: &Path, repo: &str) -> PathBuf {
    memory_history(home).join(repo)
}

/// skein's decisions on each box's write requests: `gitgate/`.
pub fn gitgate(home: &Path) -> PathBuf {
    home.join("gitgate")
}

/// skein's decisions on box `name`'s write requests: `gitgate/<name>/`.
pub fn gitgate_box(home: &Path, name: &str) -> PathBuf {
    gitgate(home).join(name)
}

/// skein's decisions on each box's package requests: `substrate/`.
pub fn substrate_dir(home: &Path) -> PathBuf {
    home.join("substrate")
}

/// skein's decisions on box `name`'s package requests: `substrate/<name>/`.
pub fn substrate_box(home: &Path, name: &str) -> PathBuf {
    substrate_dir(home).join(name)
}

/// The heavy-work queue: `jobs/queue.json`.
pub fn jobs_queue(home: &Path) -> PathBuf {
    jobs(home).join("queue.json")
}

/// skein's copies of every box's envelopes, which no box can reach: `outbox/`.
pub fn outbox_copies(home: &Path) -> PathBuf {
    home.join("outbox")
}

/// Every repo skein manages: `repos/`. A repo's store is the repo's own (`Repo::store`) and is
/// not asked for here; a repo's directory under the home is.
pub fn repos_dir(home: &Path) -> PathBuf {
    home.join("repos")
}

/// Repo `id`'s directory: `repos/<id>/`.
pub fn repo(home: &Path, id: &str) -> PathBuf {
    repos_dir(home).join(id)
}

/// The receipt of the import that brought repo `id` here: `.skein-import/<id>/receipt.json`.
pub fn import_receipt(home: &Path, id: &str) -> PathBuf {
    imports(home).join(id).join("receipt.json")
}

/// Repo `id`'s mirror: `repos/<id>/mirror/`.
pub fn repo_mirror(home: &Path, id: &str) -> PathBuf {
    repo(home, id).join("mirror")
}

/// Repo `id`'s master copy, for a repo that lives on this machine only: `repos/<id>/master/`.
pub fn repo_master(home: &Path, id: &str) -> PathBuf {
    repo(home, id).join("master")
}

/// What repo `id`'s history was moved back from: `repos/<id>/moved-back.json`.
pub fn repo_moved_back(home: &Path, id: &str) -> PathBuf {
    repo(home, id).join("moved-back.json")
}

/// Repo `id`'s CI builds: `repos/<id>/ci-builds.json`.
pub fn repo_ci_builds(home: &Path, id: &str) -> PathBuf {
    repo(home, id).join("ci-builds.json")
}

/// Where a new repo `id`'s store is made, before `Repo::store` records it:
/// `repos/<id>/store/`.
pub fn repo_store(home: &Path, id: &str) -> PathBuf {
    repo(home, id).join("store")
}

/// The file a server start writes once it holds its socket and is about to serve: which process,
/// on which address, and what that start's fleet repair came to.
pub const START_RECORD: &str = "server-started.json";

/// [`START_RECORD`] under the home.
pub fn start_record(home: &Path) -> PathBuf {
    home.join(START_RECORD)
}

/// What one box is launched with, which only the host reads: `launch/<name>.json`.
pub fn launch_spec(home: &Path, name: &str) -> PathBuf {
    home.join("launch").join(format!("{name}.json"))
}

/// skein's decisions on box `name`'s questions: `asks/<name>/`.
pub fn asks_box(home: &Path, name: &str) -> PathBuf {
    home.join("asks").join(name)
}

/// One kind's per-box decision directory, `<kind>/<name>/`, for a reader that goes over every kind
/// (`asks`, `gitgate`, `substrate`): [`asks_box`], [`gitgate_box`] and [`substrate_box`] each say
/// one.
pub fn decisions_of(home: &Path, kind: &str, name: &str) -> PathBuf {
    home.join(kind).join(name)
}

/// **Credential files an older skein left at the top of the home**, which belong under
/// [`private`] (SKEIN-2002, route 5). Nothing in this tree reads or writes either: `github-pats.json`
/// was the list of stored tokens before `identities.json` (its reader and writer went in
/// SKEIN-1513), and `git-credential-pats` was a credential helper from before this repository's
/// history. Both still hold credentials on fleets that had them, at the top of the home, where the
/// workshop box sees them. So each start moves them under `private/`, which no box sees
/// (`secret::move_stray_credentials`).
pub const STRAY_CREDENTIALS: &[&str] = &["github-pats.json", "git-credential-pats"];

#[cfg(test)]
mod tests {
    use super::*;

    /// **Each file is at the name the home has always had.** An installed skein's home already
    /// holds these files; a renamed one here is a skein that reads no settings, no repos and no
    /// identities.
    ///
    /// What would make it fail: any name here changed, or a path moved out from under the home.
    #[test]
    fn each_file_is_at_its_name_under_the_home() {
        let home = Path::new("/h");
        let at = |p: PathBuf| p.strip_prefix("/h").unwrap().display().to_string();
        let names = [
            (at(config(home)), "config.json"),
            (at(repos(home)), "repos.json"),
            (at(identities(home)), "identities.json"),
            (at(connections(home)), "connections.json"),
            (at(tracking_revocations(home)), "tracking-revocations"),
            (at(tracking_names(home)), "tracking-names"),
            (at(versions(home)), "versions.json"),
            (at(pauses(home)), "pauses.json"),
            (at(ci(home)), "ci.json"),
            (at(browsers(home)), "browsers.json"),
            (at(substrate(home)), "substrate.json"),
            (at(substrate_failed(home)), "substrate-failed.json"),
            (at(queue_refs(home)), "queue-refs.json"),
            (at(inbox_seen(home)), "inbox-seen.json"),
            (at(github_app_reads(home)), "github-app-reads.json"),
            (at(disk_announced(home)), "disk-announced.json"),
            (at(usage(home)), "usage.json"),
            (at(usage_digests(home)), "usage-digests.json"),
            (at(update_log(home)), "update.log"),
            (at(update_done(home)), "update.done"),
            (at(update_run(home)), "update.run"),
            (at(released(home)), "released.json"),
            (at(first_task(home, "web-main")), "first-tasks/web-main"),
            (at(fleet_kit(home)), "fleet-kit"),
            (at(moves(home)), "moves"),
            (at(unsealed(home)), ".skein-unsealed"),
            (at(import_files(home)), ".skein-import-files"),
            (at(private(home)), "private"),
            (at(machine(home)), "private/machine"),
            (at(warden(home)), "warden"),
            (at(warden_secret(home)), "warden/secret"),
            (at(rules(home)), "rules"),
            (at(repo_rules(home, "web")), "rules/web.jsonl"),
            (at(person_rules(home)), "rules/.person.jsonl"),
            (at(repo_folders(home)), "repo-folders"),
            (at(memory_history(home)), "memory-history"),
            (at(repo_memory_history(home, "web")), "memory-history/web"),
            (at(gitgate(home)), "gitgate"),
            (at(gitgate_box(home, "web-main")), "gitgate/web-main"),
            (at(gitconfig(home)), "gitconfig"),
            (at(substrate_dir(home)), "substrate"),
            (at(substrate_box(home, "web-main")), "substrate/web-main"),
            (at(jobs(home)), "jobs"),
            (at(jobs_queue(home)), "jobs/queue.json"),
            (at(outbox_copies(home)), "outbox"),
            (at(repos_dir(home)), "repos"),
            (at(repo(home, "web")), "repos/web"),
            (at(repo_mirror(home, "web")), "repos/web/mirror"),
            (at(repo_master(home, "web")), "repos/web/master"),
            (
                at(repo_moved_back(home, "web")),
                "repos/web/moved-back.json",
            ),
            (at(repo_ci_builds(home, "web")), "repos/web/ci-builds.json"),
            (at(repo_store(home, "web")), "repos/web/store"),
            (at(start_record(home)), "server-started.json"),
            (at(server_log(home)), "server.log"),
            (at(launch_spec(home, "web-main")), "launch/web-main.json"),
            (at(asks_box(home, "web-main")), "asks/web-main"),
            (
                at(decisions_of(home, "gitgate", "web-main")),
                "gitgate/web-main",
            ),
            (at(version(home)), "VERSION"),
            (at(migrating(home)), "MIGRATING"),
            (at(moved_to(home)), "moved-to"),
            (at(written_at(home)), "written-at"),
        ];
        for (got, want) in names {
            assert_eq!(got, want);
        }
    }
}
