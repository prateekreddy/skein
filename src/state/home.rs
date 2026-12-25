//! The files at the top of skein's home: its settings, its repos and identities, and the files a
//! single module owns. One function per path, each given the home, so the layout of the home is
//! written down once (SKEIN-1975). What each file holds is the reader's, in `state` for the files
//! `tools/state-paths-check.py` lists in `FORMATS`; the locks the home's writers take are
//! [`super::locks`]'.
//!
//! Each box's own state directory is [`super::boxes`]'s, the placement and start records are
//! [`super::places`]' and [`super::starts`]', what skein decided about a box is
//! [`super::declared`]'s, and the grants files are [`super::access`]'s.

use std::path::{Path, PathBuf};

/// skein's settings: `config.json`.
pub fn config(home: &Path) -> PathBuf {
    home.join("config.json")
}

/// The repositories skein knows: `repos.json`.
pub fn repos(home: &Path) -> PathBuf {
    home.join("repos.json")
}

/// The git identities and their tokens: `identities.json`.
pub fn identities(home: &Path) -> PathBuf {
    home.join("identities.json")
}

/// The work-tracking connections: `connections.json`.
pub fn connections(home: &Path) -> PathBuf {
    home.join("connections.json")
}

/// Agent tokens still to be revoked at the connection that minted them: `tracking-revocations`.
pub fn tracking_revocations(home: &Path) -> PathBuf {
    home.join("tracking-revocations")
}

/// The entry each component's new boxes start on: `versions.json`.
pub fn versions(home: &Path) -> PathBuf {
    home.join("versions.json")
}

/// The boxes being restarted onto this build, and each one's notice: `restarts.json`.
pub fn restarts(home: &Path) -> PathBuf {
    home.join("restarts.json")
}

/// The sandbox's pauses skein-server has seen, whose contents `jobs::pulse` owns: `pauses.json`.
pub fn pauses(home: &Path) -> PathBuf {
    home.join("pauses.json")
}

/// `ci.json`, whose contents the `ci` module owns.
pub fn ci(home: &Path) -> PathBuf {
    home.join("ci.json")
}

/// `browsers.json`, whose contents `fleet::browsers` owns.
pub fn browsers(home: &Path) -> PathBuf {
    home.join("browsers.json")
}

/// `substrate.json`, whose contents the `substrate` module owns.
pub fn substrate(home: &Path) -> PathBuf {
    home.join("substrate.json")
}

/// `substrate-failed.json`, whose contents `fleet::substrate` owns.
pub fn substrate_failed(home: &Path) -> PathBuf {
    home.join("substrate-failed.json")
}

/// `queue-refs.json`, whose contents the `reply` module owns.
pub fn queue_refs(home: &Path) -> PathBuf {
    home.join("queue-refs.json")
}

/// `inbox-seen.json`, whose contents the `seen` module owns.
pub fn inbox_seen(home: &Path) -> PathBuf {
    home.join("inbox-seen.json")
}

/// `github-app-reads.json`, whose contents `gitgate::mint` owns.
pub fn github_app_reads(home: &Path) -> PathBuf {
    home.join("github-app-reads.json")
}

/// `disk-announced.json`, whose contents the `announce` module owns.
pub fn disk_announced(home: &Path) -> PathBuf {
    home.join("disk-announced.json")
}

/// `usage.json`, the tally the `usage` module keeps.
pub fn usage(home: &Path) -> PathBuf {
    home.join("usage.json")
}

/// `usage-digests.json`, the per-file digests beside the `usage` tally.
pub fn usage_digests(home: &Path) -> PathBuf {
    home.join("usage-digests.json")
}

/// `update.log`, the `update` module's log.
pub fn update_log(home: &Path) -> PathBuf {
    home.join("update.log")
}

/// `update.done`, which the `update` module writes when an update ends.
pub fn update_done(home: &Path) -> PathBuf {
    home.join("update.done")
}

/// `update.run`, the `update` module's record of an update under way.
pub fn update_run(home: &Path) -> PathBuf {
    home.join("update.run")
}

/// A box's first task, kept by `sandbox`: `first-tasks/<name>`.
pub fn first_task(home: &Path, name: &str) -> PathBuf {
    home.join("first-tasks").join(name)
}

/// `fleet-kit/`, which `fleet::kit` owns.
pub fn fleet_kit(home: &Path) -> PathBuf {
    home.join("fleet-kit")
}

/// `moves/`, which `repos::moved` owns.
pub fn moves(home: &Path) -> PathBuf {
    home.join("moves")
}

/// `.skein-unsealed/`, which `volume::carry` owns.
pub fn unsealed(home: &Path) -> PathBuf {
    home.join(".skein-unsealed")
}

/// `.skein-import-files/`, which skein-server's repository move owns.
pub fn import_files(home: &Path) -> PathBuf {
    home.join(".skein-import-files")
}

/// What no box may read, the half of the home the cover keeps from every box: `private/`.
pub fn private(home: &Path) -> PathBuf {
    home.join("private")
}

/// The GitHub broker's CA, book and egress logs, under [`private`]: `private/ghbroker/`.
pub fn ghbroker(home: &Path) -> PathBuf {
    private(home).join("ghbroker")
}

/// This machine's own pairing and visiting records, under [`private`]: `private/machine/`.
pub fn machine(home: &Path) -> PathBuf {
    private(home).join("machine")
}

/// The warden's home on this volume: `warden/`.
pub fn warden(home: &Path) -> PathBuf {
    home.join("warden")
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

/// The folders a person handed skein to make repos of, while they are staged: `repo-folders/`.
pub fn repo_folders(home: &Path) -> PathBuf {
    home.join("repo-folders")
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

/// The git configuration skein's own git runs with: `gitconfig`.
pub fn gitconfig(home: &Path) -> PathBuf {
    home.join("gitconfig")
}

/// skein's decisions on each box's package requests: `substrate/`.
pub fn substrate_dir(home: &Path) -> PathBuf {
    home.join("substrate")
}

/// skein's decisions on box `name`'s package requests: `substrate/<name>/`.
pub fn substrate_box(home: &Path, name: &str) -> PathBuf {
    substrate_dir(home).join(name)
}

/// The heavy-work queue's directory: `jobs/`.
pub fn jobs(home: &Path) -> PathBuf {
    home.join("jobs")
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

/// The server's own log: `server.log`.
pub fn server_log(home: &Path) -> PathBuf {
    home.join("server.log")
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

/// The volume's schema version, one number: `VERSION`.
pub fn version(home: &Path) -> PathBuf {
    home.join("VERSION")
}

/// Left in a volume by a copy an earlier skein started and did not finish: `MIGRATING`. Nothing
/// writes it now; a volume holding it is refused (`volume::ensure_volume`).
pub fn migrating(home: &Path) -> PathBuf {
    home.join("MIGRATING")
}

/// Left in a volume an earlier skein copied elsewhere, naming where it went: `moved-to`. Nothing
/// writes it now, and it is not a pointer skein follows: a volume holding it is refused, with the new
/// path named.
pub fn moved_to(home: &Path) -> PathBuf {
    home.join("moved-to")
}

/// Where a volume records the path it was written at: `written-at`.
///
/// A separate marker from `moved-to`, which answers the opposite question — that one is left on the
/// volume somebody *left*, this one is on the volume somebody is using. A single file could not say
/// both: an installation that was moved away from and then copied somewhere is two facts.
pub fn written_at(home: &Path) -> PathBuf {
    home.join("written-at")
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
