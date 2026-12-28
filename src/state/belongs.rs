//! **Every path skein keeps**: one row for each, saying whether it is a box's, a repo's or the whole
//! home's, whether it goes with the repo to another machine, whether it goes with the whole fleet,
//! what a delete does with it, and the lock it is changed under. The rows of the home's own files are
//! beside their path functions ([`home`]); the others are [`PARTS`]. A repo's move (`volume::repo`),
//! the fleet's move (`volume::send`), the delete of a box (`fleet::disk`) and the delete of the copy a
//! move left (`repos::moved`) read them, so a path added here is in each of them, and one added to
//! `state` and not here fails this module's test. `docs/designs/state-files.md` shows the table.
//!
//! That a credential never travels is not left to a row: `volume::plan::never_packed` refuses one by
//! its path, whatever its row says.
//!
//! What every box has in one file, such as its write grants in `git-grants.json`, is that file's row.
//! A repo's move says those and the saved copies of its boxes stay (`volume::repo::stays_here`).

use super::home;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Box,
    Repo,
    /// No one box's and no one repo's: under skein's home, for all of it.
    Home,
}

/// Whether a path goes with a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moves {
    Goes,
    /// Said in the bundle's manifest and written again where it arrives, in that machine's terms.
    Told,
    /// Left behind, and why, as the move's report says it.
    Stays(&'static str),
    /// Left behind: this machine's own, or made again. The report has it among what is not on the
    /// list of what travels, as it has a path no row knows.
    Here,
}

/// What a delete of the box or the repo does with a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deleted {
    /// Goes when its box is gone, whichever way skein finds that out.
    Goes,
    /// Goes with the box, and is left when a box is about to be made under the name: it may have
    /// been chosen for that one, and what it is.
    Chosen(&'static str),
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
    /// The lock it is changed under, by its path in the home; none where [`super::locks`] has more
    /// than one for it, or its one writer needs none.
    pub lock: Option<&'static str>,
}

use Deleted::{By, Chosen, Kept};
use Moves::{Goes, Here, Stays, Told};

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
        lock: None,
    }
}

pub(super) const fn of_home(path: &'static str, fleet: Moves, lock: &[&'static str]) -> Part {
    let mut part = of_box(path, Here, fleet, Kept("it is the whole home's"));
    part.whose = Whose::Home;
    if let [lock] = lock {
        part.lock = Some(*lock);
    }
    part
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
    of_box(
        "home/declared/{}",
        Goes,
        Goes,
        Chosen("its settings can be set before it is made"),
    ),
    of_box("home/boxes/{}/git-tokens", TOKENS, TOKENS, Deleted::Goes)
        .locked("locks/refresh/{}.lock"),
    // The GitHub broker's half of those: the tokens behind their placeholders, and the box's key.
    of_box(
        "home/private/ghbroker/boxes/{}",
        TOKENS,
        TOKENS,
        Deleted::Goes,
    )
    .locked("locks/refresh/{}.lock"),
    of_box("home/boxes/{}/rules.jsonl", Goes, Goes, Deleted::Goes).locked("rules/.lock"),
    of_box("home/boxes/{}/permission", Goes, Goes, Deleted::Goes),
    of_box("home/boxes/{}/folder", RUNNING, RUNNING, Deleted::Goes),
    // The id of a connection, which is each machine's own: the gateway it is for is told.
    of_box("home/boxes/{}/tracking", Told, Goes, Deleted::Goes),
    of_box("home/boxes/{}/inbox", REBUILT, REBUILT, Deleted::Goes).locked("locks/inbox/{}.lock"),
    of_box("home/gitgate/{}", ASKED, Goes, Deleted::Goes),
    of_box("home/substrate/{}", ASKED, Goes, Deleted::Goes),
    of_box("home/asks/{}", ASKED, Goes, Deleted::Goes),
    of_box("home/outbox/{}", ASKED, Goes, Deleted::Goes).locked("locks/outbox/{}.lock"),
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
    of_box("fleet/.skein/asks/requests/{}", ASKED, Goes, Deleted::Goes),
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
    of_box(
        "home/launch/{}.json",
        Told,
        Goes,
        Chosen("the branch and agent it was asked for with"),
    ),
    of_box("home/first-tasks/{}", Told, Goes, Deleted::Goes),
    of_box("home/places/{}.json", RUNNING, Goes, By("the teardown")),
    of_box(
        "home/starts/{}.starting",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    )
    .locked("locks/start/{}.lock"),
    of_box(
        "home/starts/{}.step",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    )
    .locked("locks/start/{}.lock"),
    of_box(
        "home/starts/{}.err",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    )
    .locked("locks/start/{}.lock"),
    of_box(
        "home/starts/{}.stopped",
        RUNNING,
        RUNNING,
        By("the start records' own"),
    )
    .locked("locks/start/{}.lock"),
    // Written without the lock: a stop asks it of whoever holds that.
    of_box("home/starts/{}.stop-asked", RUNNING, RUNNING, Deleted::Goes),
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
        "home/boxes/{}/repo-url",
        Stays("skein writes it when the copy a move left is deleted"),
        Goes,
        Kept("the address of the repo the conversations kept beside it were for"),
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
    // Its mirror's, its master copy's and its runs' locks are in it.
    of_repo("home/repos/{}", Goes, Goes, REPO_STAYS),
    of_repo("home/rules/{}.jsonl", Goes, Goes, REPO_STAYS).locked("rules/.lock"),
    of_repo("home/memory-history/{}", Goes, Goes, REPO_STAYS).locked("memory-history/.lock"),
    // The owner's rules for every box of every repo.
    of_home("home/rules/.person.jsonl", Goes, &["rules/.lock"]),
    of_home("home/locks", Here, &[]),
    // Which fleet the volume is, and was (`fence`): the fleet that takes a move over says its own.
    of_home("home/fleet-owner", Here, &[]),
    of_home("home/fleet-owner.d", Here, &[]),
    of_home("home/fleet-owner.seen", Here, &[]),
    of_home("home/moving-out.json", Here, &[]),
    of_home("home/server-started.json", Here, &[]),
];

/// Rows only the tests have, each in this one line: a path made up; and a row that is wrong, whose
/// file holds tokens and must not travel for it.
#[cfg(test)]
const MADE_UP: &[Part] = &[
    of_box("home/made-up/{}", Goes, Goes, Deleted::Goes),
    of_home("home/git-credential-pats", Goes, &[]),
];

impl Part {
    /// This row's path in a bundle, for box or repo `name`.
    pub fn tar(&self, name: &str) -> String {
        self.path.replace("{}", name)
    }

    const fn locked(mut self, lock: &'static str) -> Part {
        self.lock = Some(lock);
        self
    }

    /// Whether it is the box's tokens.
    pub fn is_tokens(&self) -> bool {
        self.with_fleet == TOKENS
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
    under(home, fleet, &part.tar(name))
}

/// Where a bundle's path `tar` is on this machine.
pub fn under(home: &Path, fleet: &Path, tar: &str) -> PathBuf {
    match tar.split_once('/') {
        Some(("home", rest)) => home.join(rest),
        Some((_, rest)) => fleet.join(rest),
        None => unreachable!("a row's path begins with home/ or fleet/"),
    }
}

/// Every row.
pub fn all() -> impl Iterator<Item = &'static Part> {
    let rows = PARTS.iter().chain(home::FILES);
    #[cfg(test)]
    let rows = rows.chain(MADE_UP);
    rows
}

/// The rows of a box, of a repo, or of the home.
pub fn of(whose: Whose) -> impl Iterator<Item = &'static Part> {
    all().filter(move |part| part.whose == whose)
}

/// The row whose path is `path`, as a bundle names it.
pub fn row(path: &str) -> Option<&'static Part> {
    all().find(|part| part.path == path)
}

/// The directories directly under `under` that hold what is one box's or one repo's.
pub fn dirs(under: &'static str) -> impl Iterator<Item = (&'static str, &'static Part)> {
    all().filter_map(move |part| Some((part.path.strip_prefix(under)?.split_once('/')?.0, part)))
}

/// The directories directly under `under` (`home/`, `fleet/.skein/`) that hold what goes with the
/// whole fleet.
pub fn fleet_takes(under: &'static str) -> impl Iterator<Item = &'static str> {
    dirs(under)
        .filter(|(_, part)| part.with_fleet == Goes)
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
            boxes::repo_url("n"),
            boxes::git_tokens("n"),
            boxes::signals_state("n"),
            boxes::gh_broker_route("n"),
            boxes::limits_state("n"),
            boxes::folder("n"),
            boxes::resource_signal("n"),
            declared::of_box("n"),
            places::record("n"),
            starts::starting("n"),
            starts::step("n"),
            starts::failure("n"),
            starts::stopped("n"),
            starts::stop_asked("n"),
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
            runs::counted("n"),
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
                "state::{function} is {}, which `belongs` has no row for: say there whether \
                 it goes with a move and with a delete",
                path.display()
            );
        }
        // The directory the rows of `boxes/<box>/` are in; and a copy of a box somebody saved,
        // whose name is the save's and which nothing but its own restore removes; and what the
        // home's row of `.skein-import` has in it, which goes as its repo is removed.
        named.extend(paths![
            boxes::of_box("n"),
            boxes::archive("n", "run"),
            home::import_receipt("n"),
        ]);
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
        let rows: Vec<&Part> = all().collect();
        for (i, part) in rows.iter().enumerate() {
            let of_one = usize::from(part.whose != Whose::Home);
            assert_eq!(part.path.matches("{}").count(), of_one, "{}", part.path);
            assert!(part.in_home() || part.path.starts_with("fleet/"));
            for other in &rows[i + 1..] {
                // The broker's are in the home's `private/`.
                if part.whose != other.whose && part.path != other.path {
                    continue;
                }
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

    /// The table as `docs/designs/state-files.md` shows it.
    fn drawn(rows: impl Iterator<Item = &'static Part>) -> String {
        let moves = |moves: Moves| match moves {
            Goes => "goes".to_string(),
            Told => "told".into(),
            Stays(why) => format!("stays: {why}"),
            Here => "stays".into(),
        };
        let mut text = String::from(
            "| Path | With its repo | With the whole skein | When its box or repo is deleted | Lock |\n\
             |---|---|---|---|---|\n",
        );
        for part in rows {
            let name = if part.whose == Whose::Repo {
                "<repo>"
            } else {
                "<box>"
            };
            let deleted = match part.on_delete {
                Deleted::Goes => "goes".to_string(),
                Chosen(what) => format!("goes, but not before a new box of the name: {what}"),
                By(step) => format!("goes by {step}"),
                Kept(why) => format!("kept: {why}"),
            };
            let (repo, deleted) = match part.whose {
                Whose::Home => ("-".into(), "-".into()),
                _ => (moves(part.with_repo), deleted),
            };
            let lock = part
                .lock
                .map_or("-".into(), |l| format!("`{}`", l.replace("{}", name)));
            text += &format!(
                "| `{}` | {repo} | {} | {deleted} | {lock} |\n",
                part.tar(name),
                moves(part.with_fleet)
            );
        }
        text
    }

    /// **The document shows this table**, and `tools/state-paths-check.py` reads the names it guards
    /// from there. A row added is drawn, as the made-up one is.
    ///
    /// What would make it fail: a row changed and the document not. The table to put there is what
    /// the failure prints.
    #[test]
    fn the_document_shows_the_table() {
        let doc = include_str!("../../docs/designs/state-files.md");
        let table = drawn(PARTS.iter().chain(home::FILES));
        assert!(
            doc.contains(&format!("\n\n{table}\n")),
            "docs/designs/state-files.md does not show the table, which is:\n{table}"
        );
        assert!(drawn(all()).contains("\n| `home/made-up/<box>` | goes | goes | goes | - |\n"));
    }
}
