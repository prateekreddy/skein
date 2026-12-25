//! **What belongs to a box and to a repo**: one row for each path skein keeps under a box's name or
//! a repo's id, saying whether it goes with the repo to another machine, whether it goes with the
//! whole fleet, and what a delete does with it. A repo's move (`volume::repo`), the fleet's move
//! (`volume::send`), the delete of a box (`fleet::disk`) and the delete of the copy a move left
//! (`repos::moved`) read it, so a path added here is in each of them, and one added to `state` and
//! not here fails this module's test.
//!
//! What every box has in one file, such as its write grants in `git-grants.json`, is not here. A
//! repo's move says those and the saved copies of its boxes stay (`volume::repo::stays_here`).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Box,
    Repo,
}

/// Whether a path goes with a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moves {
    Goes,
    /// Said in the bundle's manifest and written again where it arrives, in that machine's terms.
    Told,
    /// Left behind, and why, as the move's report says it.
    Stays(&'static str),
}

/// What a delete of the box or the repo does with a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deleted {
    Goes,
    /// Goes, and is cleared again before a box is made under the name: what the earlier box of it
    /// was told and given, which the new one would take as its own.
    Cleared,
    /// Another step of the delete removes it: which.
    By(&'static str),
    /// Kept, and why.
    Kept(&'static str),
}

pub struct Part {
    /// Under `home/`, skein's home, or `fleet/`, the fleet root, as a bundle names it; `{}` is the
    /// box's name or the repo's id.
    pub path: &'static str,
    pub whose: Whose,
    pub with_repo: Moves,
    pub with_fleet: Moves,
    pub on_delete: Deleted,
}

use Deleted::{By, Cleared, Kept};
use Moves::{Goes, Stays, Told};

const TOKENS: Moves = Stays("tokens and where they came from: they never travel");
const RUNNING: Moves = Stays("how it runs on this machine: its next start writes it");
const ASKED: Moves =
    Stays("what it asked on this machine and was answered: it can ask again there");
const REBUILT: Moves = Stays("skein fills it again from the answers that go");
const STARTED_OVER: Deleted = Kept("the next start of the name writes it");

const fn of_box(path: &'static str, repo: Moves, fleet: Moves, on_delete: Deleted) -> Part {
    Part {
        path,
        whose: Whose::Box,
        with_repo: repo,
        with_fleet: fleet,
        on_delete,
    }
}

const fn of_repo(path: &'static str, repo: Moves, fleet: Moves, on_delete: Deleted) -> Part {
    Part {
        whose: Whose::Repo,
        ..of_box(path, repo, fleet, on_delete)
    }
}

const REPO_STAYS: Deleted = Kept("removing a repo takes its registration and leaves its files");

/// Every row. A delete goes in this order, and what skein decided about the box is first: a box
/// made later under the name would read `privileged` there as its own.
pub const PARTS: &[Part] = &[
    of_box("home/declared/{}", Goes, Goes, Deleted::Goes),
    of_box("home/boxes/{}/git-tokens", TOKENS, TOKENS, Deleted::Goes),
    of_box("home/boxes/{}/rules.jsonl", Goes, Goes, Cleared),
    of_box("home/boxes/{}/permission", Goes, Goes, Cleared),
    // The id of a connection, which is each machine's own: the gateway it is for is told.
    of_box("home/boxes/{}/tracking", Told, Goes, Cleared),
    of_box("home/boxes/{}/inbox", REBUILT, REBUILT, Cleared),
    of_box("home/gitgate/{}", ASKED, Goes, Cleared),
    of_box("home/substrate/{}", ASKED, Goes, Cleared),
    of_box("home/asks/{}", ASKED, Goes, Cleared),
    of_box("home/outbox/{}", ASKED, Goes, Deleted::Goes),
    of_box("fleet/.skein/outbox/{}", ASKED, Goes, Deleted::Goes),
    // Where boxes put their requests before the outbox.
    of_box(
        "fleet/.skein/substrate/requests/{}",
        ASKED,
        Goes,
        Deleted::Goes,
    ),
    of_box(
        "fleet/.skein/gitgate/requests/{}",
        ASKED,
        Goes,
        Deleted::Goes,
    ),
    of_box(
        "fleet/.skein/asks/requests/{}",
        ASKED,
        Goes,
        By("the server's start, once the box is gone"),
    ),
    of_box(
        "fleet/.skein/jobs/requests/{}",
        RUNNING,
        RUNNING,
        Deleted::Goes,
    ),
    of_box(
        "fleet/.skein/ports/requests/{}",
        RUNNING,
        RUNNING,
        Deleted::Goes,
    ),
    of_box(
        "fleet/.skein/claims/requests/{}",
        RUNNING,
        RUNNING,
        Deleted::Goes,
    ),
    // Of these, what `reports::travels` answers for.
    of_box("fleet/.skein/reports/{}", Goes, Goes, Deleted::Goes),
    of_box("fleet/{}", Goes, Goes, By("the teardown, first")),
    of_box("home/launch/{}.json", Told, Goes, By("the delisting")),
    of_box("home/first-tasks/{}", Told, Goes, By("the delisting")),
    of_box("home/places/{}.json", RUNNING, Goes, By("the teardown")),
    of_box(
        "home/starts/{}.starting",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    ),
    of_box(
        "home/starts/{}.step",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    ),
    of_box(
        "home/starts/{}.err",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    ),
    of_box(
        "home/boxes/{}/claude-projects",
        Goes,
        Goes,
        Kept("a box's conversations outlive it"),
    ),
    of_box(
        "home/boxes/{}/repo-id",
        Goes,
        Goes,
        Kept("which repo the conversations kept beside it were for"),
    ),
    of_box(
        "home/boxes/{}/tracking-minted",
        TOKENS,
        TOKENS,
        By("the token's revocation"),
    ),
    of_box("home/boxes/{}/signals", RUNNING, RUNNING, STARTED_OVER),
    of_box(
        "home/boxes/{}/signals.state",
        RUNNING,
        RUNNING,
        STARTED_OVER,
    ),
    of_box("home/boxes/{}/limits.state", RUNNING, RUNNING, STARTED_OVER),
    of_box(
        "home/boxes/{}/ghbroker.route",
        RUNNING,
        RUNNING,
        STARTED_OVER,
    ),
    of_repo("home/repos/{}", Goes, Goes, REPO_STAYS),
    of_repo("home/rules/{}.jsonl", Goes, Goes, REPO_STAYS),
    of_repo("home/memory-history/{}", Goes, Goes, REPO_STAYS),
];

impl Part {
    /// This row's path in a bundle, for box or repo `name`.
    pub fn tar(&self, name: &str) -> String {
        self.path.replace("{}", name)
    }

    pub fn in_home(&self) -> bool {
        self.path.starts_with("home/")
    }

    /// What of a box's own directory, `boxes/<box>/`, this row is; `None` for a row elsewhere.
    pub fn in_box_dir(&self) -> Option<&'static str> {
        self.path.strip_prefix("home/boxes/{}/")
    }
}

/// Where row `part` of box or repo `name` is on this machine. The caller has checked the name.
pub fn at(home: &Path, fleet: &Path, part: &Part, name: &str) -> PathBuf {
    let tar = part.tar(name);
    match tar.split_once('/') {
        Some(("home", rest)) => home.join(rest),
        Some((_, rest)) => fleet.join(rest),
        None => unreachable!("a row's path begins with home/ or fleet/"),
    }
}

/// The rows of a box, or of a repo.
pub fn of(whose: Whose) -> impl Iterator<Item = &'static Part> {
    PARTS.iter().filter(move |part| part.whose == whose)
}

/// The directories directly under `under` (`home/`, `fleet/.skein/`) that hold what goes with the
/// whole fleet.
pub fn fleet_takes(under: &'static str) -> impl Iterator<Item = &'static str> {
    PARTS
        .iter()
        .filter(|part| part.with_fleet == Goes)
        .filter_map(move |part| part.path.strip_prefix(under)?.split_once('/'))
        .map(|(dir, _)| dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{boxes, declared, home, places, runs, starts};

    /// `(name, path)` of each function named, for a box or repo called `n`.
    macro_rules! paths {
        ($($module:ident :: $f:ident ( $($arg:expr),* )),* $(,)?) => {
            vec![$((
                concat!(stringify!($module), "::", stringify!($f)),
                $module::$f(Path::new("/h"), $($arg),*),
            )),*]
        };
    }

    /// Every public function of `src/state/`, but this module, that answers a path under the home
    /// for a name.
    fn written_in_state() -> Vec<String> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/state");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let module = path.file_stem().unwrap().to_str().unwrap().to_string();
            if module == "belongs" {
                continue;
            }
            for text in std::fs::read_to_string(&path)
                .unwrap()
                .split("\npub fn ")
                .skip(1)
            {
                let head = text.split('{').next().unwrap();
                let (name, takes) = head.split_once('(').unwrap();
                if takes.contains("home: &Path")
                    && takes.contains(": &str")
                    && takes.contains("-> PathBuf")
                {
                    found.push(format!("{module}::{name}"));
                }
            }
        }
        found.sort();
        found
    }

    /// **Each path `state` writes down for one box or one repo is a row here, or inside one**
    /// (SKEIN-2094), so a move and a delete know of it.
    ///
    /// What would make it fail: a row taken out; or a function for a new path added to `src/state/`
    /// and not named below, or named and its path in no row.
    #[test]
    fn every_path_state_keeps_for_a_box_or_a_repo_is_in_the_table() {
        let mut named = paths![
            boxes::inbox("n"),
            boxes::projects("n"),
            boxes::rules("n"),
            boxes::permission("n"),
            boxes::tracking("n"),
            boxes::tracking_minted("n"),
            boxes::repo_id("n"),
            boxes::git_tokens("n"),
            boxes::signals_state("n"),
            boxes::gh_broker_route("n"),
            boxes::limits_state("n"),
            boxes::resource_signal("n"),
            declared::of_box("n"),
            places::record("n"),
            starts::starting("n"),
            starts::step("n"),
            starts::failure("n"),
            home::first_task("n"),
            home::launch_spec("n"),
            home::gitgate_box("n"),
            home::substrate_box("n"),
            home::asks_box("n"),
            home::decisions_of("asks", "n"),
            home::repo("n"),
            home::repo_rules("n"),
            home::repo_memory_history("n"),
            home::repo_mirror("n"),
            home::repo_master("n"),
            home::repo_moved_back("n"),
            home::repo_ci_builds("n"),
            home::repo_store("n"),
            runs::dir("n"),
            runs::journals("n"),
            runs::journal("n", "b"),
            runs::telemetry("n", "b"),
            runs::counted("n", "b"),
            runs::destroyed("n"),
            runs::handoffs("n"),
            runs::imports("n"),
        ];
        let rows: Vec<PathBuf> = PARTS
            .iter()
            .map(|part| at(Path::new("/h"), Path::new("/f"), part, "n"))
            .collect();
        for (function, path) in &named {
            assert!(
                rows.iter().any(|row| path.starts_with(row)),
                "state::{function} is {}, which `belongs::PARTS` has no row for: say there whether \
                 it goes with a move and with a delete",
                path.display()
            );
        }
        // The directory the rows of `boxes/<box>/` are in; and a copy of a box somebody saved,
        // whose name is the save's and which nothing but its own restore removes.
        named.extend(paths![boxes::of_box("n"), boxes::archive("n", "run")]);
        let mut named: Vec<String> = named.into_iter().map(|(f, _)| f.to_string()).collect();
        named.sort();
        assert_eq!(
            written_in_state(),
            named,
            "a function of src/state/ answers a path for one box or repo and is not in this test's \
             list: add it, and a row for its path"
        );
    }

    /// Two rows never say different things of one path, and what a row is of is in its path.
    #[test]
    fn each_path_has_one_row() {
        for (i, part) in PARTS.iter().enumerate() {
            assert_eq!(part.path.matches("{}").count(), 1, "{}", part.path);
            assert!(part.in_home() || part.path.starts_with("fleet/"));
            for other in &PARTS[i + 1..] {
                assert!(
                    !Path::new(part.path).starts_with(other.path)
                        && !Path::new(other.path).starts_with(part.path),
                    "{} and {}",
                    part.path,
                    other.path
                );
            }
        }
    }
}
