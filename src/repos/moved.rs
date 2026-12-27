//! What follows a repo's move once the copy on the other machine is checked
//! (`docs/designs/move-a-repo.md` §6 and "Never running on both"): the machine it left records the
//! arrival, the machine it reached starts it, and the copy left behind is brought back or deleted
//! only when the person says so.
//!
//! **The order is the whole safety argument.** There is no lock shared by two skeins, so the repo
//! runs on one machine at a time because each step waits for the one before it:
//!
//! 1. the target imports the repo archived and checks it (`volume::receive_repo`), and ends by
//!    naming [`arrival_code`];
//! 2. the source accepts only that code ([`confirm_arrival`]), records the move as arrived, which
//!    it can no longer call off by unarchiving ([`set_archived`]), and answers with
//!    [`arrived_code`];
//! 3. the target accepts only that answer ([`finish_arrival`]), and only then unarchives the repo
//!    and starts the boxes that were running when the move began.
//!
//! By file, and while the machines cannot reach each other, the person carries the two codes. The
//! link between paired machines carries the same two codes itself.
//!
//! **What is known of a move is its record** ([`Move`]) and nowhere else, so a skein that restarts
//! during one takes it on from there (`src/bin/skein-server/repomove.rs`). Every step is written
//! with [`update_move`], and Cancel and the arrival are both writes to that one record, so one of
//! them is refused.

use super::*;
use crate::state::belongs;
use crate::util::Sha256;

/// How many hex characters of a code the person types: 64 bits, which no guess reaches.
const CODE_LEN: usize = 16;

fn code(text: &str) -> String {
    text.trim().to_ascii_lowercase()
}

/// **The code the target's check ends with**, which the machine that packed the bundle accepts
/// ([`confirm_arrival`]): the start of the bundle's id ([`Move::bundle`]). Only a machine that
/// holds the bundle has it to show.
pub fn arrival_code(bundle: &str) -> String {
    bundle.chars().take(CODE_LEN).collect()
}

/// **The code the source answers with once it has recorded the arrival**, which the target accepts
/// ([`finish_arrival`]). Derived from the whole bundle id under a label, so it is not the arrival
/// code nor anything a person could make from it, and both machines compute the same one.
pub fn arrived_code(bundle: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"skein: a moved repo arrived and is recorded where it left\0");
    hasher.update(bundle.as_bytes());
    hasher
        .finish()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .chars()
        .take(CODE_LEN)
        .collect()
}

/// Put `on` on `repo`, which stops being one that runs here.
pub(super) fn begin(repo: &mut Repo, on: Move, running: &[String]) {
    repo.archived = true;
    repo.move_ended = None;
    repo.moving = Some(Move {
        at: chrono::Utc::now().to_rfc3339(),
        running: running.to_vec(),
        stage: Some(Stage::Stop),
        ..on
    });
}

/// **Record a move of `id` that this server goes on to make**, with the boxes that run now.
pub fn begin_move(id: &str, on: Move, running: &[String]) -> Result<(), String> {
    update_repo(id, |repo| {
        if repo.moving.is_some() || repo.archived {
            return Err(format!("{id} is already being moved."));
        }
        begin(repo, on, running);
        Ok(())
    })
    .map(|_| ())
}

/// The move of `id` from here, or `None` when it has none. A list that cannot be read is an error,
/// never no move.
pub fn move_of(id: &str) -> Result<Option<Move>, String> {
    Ok(read_repos_or_why()?
        .into_iter()
        .find(|r| r.id == id)
        .and_then(|r| r.moving))
}

/// Change the move of `id` that began `at`, unless it is called off or gone.
pub fn update_move(id: &str, at: &str, f: impl FnOnce(&mut Move)) -> Result<(), String> {
    update_repo(id, |repo| match repo.moving.as_mut() {
        Some(on) if on.at == at && !on.cancel => {
            f(on);
            Ok(())
        }
        _ => Err(format!("The move of {id} was called off.")),
    })
    .map(|_| ())
}

impl Move {
    /// It ended before it was packed, for `why`: nothing left, and Cancel still calls it off.
    pub fn not_packed(&mut self, id: &str, why: &str) {
        self.stage = Some(Stage::Failed);
        self.said = format!(
            "{why}\nNothing has left this machine. {id} stays archived for the move: Cancel \
             brings it back here."
        );
    }
}

/// **Call the move of `id` that began `at` off**: the repo runs here again, and `said` is kept as
/// what became of it. Refused once it has arrived.
pub fn call_off(id: &str, at: &str, said: String) -> Result<(), String> {
    update_repo(id, |repo| match repo.moving.take() {
        Some(on) if on.at == at && !on.arrived => {
            repo.archived = false;
            repo.move_ended = Some(MoveEnded {
                to: on.to,
                said,
                restarted: on.restarted,
            });
            Ok(())
        }
        _ => Err(format!("{id} is not in a move that can be called off.")),
    })?;
    sweep_moves();
    Ok(())
}

/// The day a move began, as a sentence says it.
fn on_day(at: &str) -> String {
    match at.get(..10) {
        Some(day) => format!(" on {day}"),
        None => String::new(),
    }
}

/// Where a move went, as "skein cannot see …" says it.
fn where_it_went(to: &MoveTo) -> String {
    match to {
        MoveTo::Machine(name) => name.clone(),
        MoveTo::File(_) => "the machine the file went to".to_string(),
    }
}

/// **Why repo `repo` must not be unarchived by hand**, if it must not ([`set_archived`]): the copy
/// left behind by a move that arrived, or a repo moved here whose arrival is not recorded where it
/// left.
pub(super) fn unarchive_refused(repo: &Repo) -> Option<String> {
    let id = &repo.id;
    if let Some(gone) = repo.moving.as_ref().filter(|m| m.arrived) {
        return Some(format!(
            "{id} was moved to {}{}, so it is not unarchived here: it may be running there. \
             Bring it back here, on its page, brings this copy back, and Delete the copy here \
             deletes it.",
            move_to_text(&gone.to),
            on_day(&gone.at)
        ));
    }
    if let Some(arrival) = &repo.arrival {
        return Some(format!(
            "{id} was moved here, and the machine it left has not recorded that yet, so it is not \
             unarchived: that machine could still call the move off and run it there. On that \
             machine, type {} into Record the arrival, on {id}'s page; it answers with a code, \
             and Start it here, on {id}'s page here, takes that code and starts it.",
            arrival_code(&arrival.bundle)
        ));
    }
    None
}

/// What recording an arrival by hand answers: the code that starts the repo there, and what is left to
/// say of its boxes' tracker tokens ([`crate::tracking::left_by_move`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedArrival {
    pub answer: String,
    pub warnings: Vec<String>,
}

/// **Record on the machine a repo left that its move arrived** (`docs/designs/move-a-repo.md` §6), given the code the
/// target's check ended with. Answers the code the target needs to start the repo.
///
/// Refused, with nothing changed, for a repo that is not moving from here, one whose pack never
/// finished, and a code that is not its bundle's. Asked again with the same code it answers the same,
/// so a person who lost the answer can ask for it again.
pub fn confirm_arrival(id: &str, given: &str) -> Result<RecordedArrival, String> {
    Ok(RecordedArrival {
        answer: record_arrival(id, given, Stage::Done)?,
        warnings: crate::tracking::left_by_move(id).into_iter().collect(),
    })
}

/// [`confirm_arrival`], with what is left to do here: nothing when the person carries the answer,
/// [`Stage::Start`] when skein does. Refused for a move that is being called off.
///
/// **The boxes' tracker tokens are revoked here, once, before the answer is given** (SKEIN-2169,
/// [`crate::tracking::revoke_for_arrival`]): the boxes there start only with the answer, and one wired
/// up there takes the token of its name over. So a second ask waits for the first, and revokes
/// nothing.
pub fn record_arrival(id: &str, given: &str, next: Stage) -> Result<String, String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (answer, first) = update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("{}. Nothing was changed.", no_such_repo(id)))?;
        let Some(moving) = repo.moving.as_mut() else {
            return Err(format!(
                "{id} is not being moved from here, so there is no arrival to record. Nothing was \
                 changed."
            ));
        };
        if moving.bundle.is_empty() {
            return Err(format!(
                "{id}'s move was never packed here, so no copy of it can have arrived anywhere. \
                 Nothing was changed."
            ));
        }
        if code(given) != arrival_code(&moving.bundle) {
            return Err(format!(
                "{:?} is not the code of {id}'s move, so the arrival was not recorded. The import \
                 on the other machine ends with the code to give here. Nothing was changed.",
                given.trim()
            ));
        }
        if moving.cancel {
            return Err(format!(
                "{id}'s move is being called off, so the arrival was not recorded. Nothing was \
                 changed."
            ));
        }
        let first = !moving.arrived;
        if first {
            (moving.arrived, moving.stage) = (true, Some(next));
            moving.said.clear();
        }
        repo.archived = true;
        Ok((arrived_code(&moving.bundle), first))
    })?;
    if first {
        crate::tracking::revoke_for_arrival(id);
    }
    // The copy is there and checked, so a sealed file of it here is a second copy (SKEIN-1806).
    sweep_moves();
    Ok(answer)
}

/// What starting a repo that arrived did: the record as it now stands, the boxes started, and the
/// ones that would not.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arrived {
    pub repo: Repo,
    pub started: Vec<String>,
    pub warnings: Vec<String>,
}

/// **Start a repo moved here, once the machine it left has recorded the arrival** (`docs/designs/move-a-repo.md` §6):
/// given that machine's answer ([`arrived_code`]), unarchive it and start the boxes that were
/// running there when the move began, and no others (owner, 2026-12-11).
///
/// `start` starts one box as `skein start` does, passed in because starting is the fleet's. The
/// record is written before any box starts, so a box that will not start does not leave the repo
/// archived: it is named in the warnings, stopped, for the person to start. That record names the
/// boxes still to be started, so a skein that stops before they all are goes on
/// ([`start_the_rest`]).
pub fn finish_arrival(
    id: &str,
    given: &str,
    start: impl FnMut(&str) -> Result<(), String>,
) -> Result<Arrived, String> {
    if !valid_name(id) {
        return Err(format!("{}. Nothing was changed.", no_such_repo(id)));
    }
    // From before the record says so, so nothing else starts what it names.
    crate::state::locks::hold(&crate::state::locks::arrival(&skein_home(), id), || {
        let repo = arrive(id, given)?;
        let (started, warnings) = start_named(id, start)?;
        Ok(Arrived {
            repo,
            started,
            warnings,
        })
    })
}

/// Take `given` for the answer to `id`'s arrival: unarchived, with its boxes to be started.
fn arrive(id: &str, given: &str) -> Result<Repo, String> {
    update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("{}. Nothing was changed.", no_such_repo(id)))?;
        let Some(arrival) = repo.arrival.clone() else {
            return Err(format!(
                "{id} has no arrival waiting here: it was not moved here, or it has already \
                 started. Unarchive, on its page, unarchives it. Nothing was changed."
            ));
        };
        if code(given) != arrived_code(&arrival.bundle) {
            return Err(format!(
                "{:?} is not the answer for {id}'s move, so it was not started. On the machine it \
                 left, typing {} into Record the arrival, on {id}'s page, gives the answer. \
                 Nothing was changed.",
                given.trim(),
                arrival_code(&arrival.bundle)
            ));
        }
        repo.arrival = None;
        repo.archived = false;
        repo.to_start = arrival.start;
        Ok(repo.clone())
    })
}

/// The boxes that started, and what is said of those that did not.
type Tried = (Vec<String>, Vec<String>);

/// Start each box [`Repo::to_start`] of `id` names, and take it off once that has ended.
fn start_named(
    id: &str,
    mut start: impl FnMut(&str) -> Result<(), String>,
) -> Result<Tried, String> {
    let mut started = Vec::new();
    let mut warnings = Vec::new();
    let left = read_repos_or_why()?.into_iter().find(|r| r.id == id);
    for name in left.map(|r| r.to_start).unwrap_or_default() {
        match start(&name) {
            Ok(()) => started.push(name.clone()),
            Err(why) => warnings.push(format!(
                "{name} was running when the move began and did not start here ({why}); start it \
                 when you want it"
            )),
        }
        update_repo(id, |repo| {
            repo.to_start.retain(|n| *n != name);
            Ok(())
        })?;
    }
    Ok((started, warnings))
}

/// **Go on starting the boxes of repo `id`, moved here, that a skein which stopped left**
/// ([`Repo::to_start`]). `None` when they are being started now.
pub fn start_the_rest(
    id: &str,
    start: impl FnMut(&str) -> Result<(), String>,
) -> Result<Option<Tried>, String> {
    let lock = crate::state::locks::arrival(&skein_home(), id);
    crate::state::locks::hold_within(&lock, std::time::Duration::ZERO, || start_named(id, start))
}

/// The move of repo `id` from here, when it has arrived, or why there is none.
fn arrived_move(id: &str) -> Result<(Repo, Move), String> {
    let repo = load_repos()
        .map_err(|why| format!("{why}. Nothing was changed."))?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("{}. Nothing was changed.", no_such_repo(id)))?;
    match repo.moving.clone() {
        Some(gone) if gone.arrived => Ok((repo, gone)),
        Some(_) => Err(format!(
            "{id} is still moving, not moved: the other machine has not confirmed it. \
             Unarchive, on its page, calls the move off. Nothing was changed."
        )),
        None => Err(format!(
            "{id} was not moved from here, so it runs here already and there is no copy of it to \
             bring back or delete: the rail lists it. Nothing was changed."
        )),
    }
}

/// What bringing a repo back did: the record as it now stands, and what is left to do.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BroughtBack {
    pub repo: Repo,
    pub warnings: Vec<String>,
}

/// **Bring back the copy a move left here** (design, "Never running on both"): the repo runs here
/// again, its boxes stopped until started.
///
/// Asking the machine it went to is not built, even for a move that went over the link (design,
/// "As built (SKEIN-1749)"), so this is always the case the design leaves to the person: `typed` must be the repo's id, given again, after the warning that both machines will
/// work on it if it runs there too. Taking over is never automatic. Its boxes are wired up to their
/// tracker again by the person ([`crate::tracking::let_go_of_brought_back`]).
pub fn bring_back(id: &str, typed: Option<&str>) -> Result<BroughtBack, String> {
    let (_, gone) = arrived_move(id)?;
    if typed.map(str::trim) != Some(id) {
        return Err(format!(
            "skein cannot see {}. If {id} runs there, both machines will work on it. Given \
             its name, {id}, to confirm, it is brought back here anyway; what was done there since \
             the move{} is not here. Nothing was changed.",
            where_it_went(&gone.to),
            on_day(&gone.at)
        ));
    }
    // While it still reads as moved, so nothing revokes one of the tokens in between.
    let tokens = crate::tracking::let_go_of_brought_back(id)
        .map_err(|why| format!("{why}. Nothing was changed."))?;
    let repo = update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| no_such_repo(id))?;
        repo.moving = None;
        repo.archived = false;
        Ok(repo.clone())
    })?;
    Ok(BroughtBack {
        repo,
        warnings: tokens.into_iter().collect(),
    })
}

/// The bytes under `path`, not following links.
fn size_of(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .map(|entries| entries.flatten().map(|entry| size_of(&entry.path())).sum())
        .unwrap_or(0)
}

/// **What deleting the copy of repo `id` left here removes, with the size of each** (design, "On
/// the source, afterwards"): the repo's directory (mirror, store, shared folder, a master copy), its
/// rules and memory history, and each of `boxes` with all that is its own ([`belongs`]). Only
/// for a move that has arrived.
pub fn copy_left_behind(id: &str, boxes: &[String]) -> Result<Vec<(PathBuf, u64)>, String> {
    arrived_move(id)?;
    let fleet = PathBuf::from(fleet_root());
    let mut paths: Vec<PathBuf> = belongs::of(belongs::Whose::Repo)
        .map(|part| crate::state::belongs::at(&skein_home(), &fleet, part, id))
        .collect();
    for key in boxes {
        // Everything of the box, what its own delete takes too: a box that never ran here has none,
        // and an import refuses to land over what is left of one.
        paths.push(crate::state::boxes::of_box(&skein_home(), key));
        paths.extend(
            belongs::of(belongs::Whose::Box)
                .filter(|part| part.in_box_dir().is_none())
                .map(|part| crate::state::belongs::at(&skein_home(), &fleet, part, key)),
        );
    }
    Ok(paths
        .into_iter()
        .filter(|p| fs::symlink_metadata(p).is_ok())
        .map(|p| {
            let size = size_of(&p);
            (p, size)
        })
        .collect())
}

/// A size as the deletion's list says it, here and on the repo page.
pub fn sized(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} KB", b.div_ceil(1 << 10)),
        b => format!("{b} bytes"),
    }
}

/// The most paths kept or said of what a move left here.
const NAMED: usize = 200;

/// `paths`, cut to what is kept or said of them, with how many more there are last.
pub fn cut_short(mut paths: Vec<String>) -> Vec<String> {
    let more = paths.len().saturating_sub(NAMED);
    paths.truncate(NAMED);
    if more > 0 {
        paths.push(format!("and {more} more"));
    }
    paths
}

/// What deleting the copy left behind did.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletedCopy {
    pub repo: Repo,
    pub removed: Vec<(PathBuf, u64)>,
    pub warnings: Vec<String>,
}

/// **Delete the copy a move left here** (design, "On the source, afterwards"): destructive, and
/// never driven by itself, only by `typed`, the repo's id given again after the list of what goes.
///
/// Each of `boxes` goes first through `destroy`, as a box's own Delete does (`sandbox::destroy_box`,
/// passed in because `sandbox` depends on this module), and the first that will not go stops it
/// with nothing else removed. `only_here` is what the move did not carry
/// ([`crate::volume::only_here`]), named in the list. Then the files of [`copy_left_behind`], and the repo's row last, so
/// a deletion that stops partway is listed again and finished by asking again. The copy on the
/// machine it went to is not touched, and the conversations of boxes deleted before stay here, with
/// whose they are written beside them ([`say_whose_conversations`]).
pub fn delete_copy(
    id: &str,
    boxes: &[String],
    only_here: &[String],
    typed: Option<&str>,
    mut destroy: impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<DeletedCopy, String> {
    let (of, gone) = arrived_move(id)?;
    let listed = copy_left_behind(id, boxes)?;
    if typed.map(str::trim) != Some(id) {
        let total: u64 = listed.iter().map(|(_, size)| size).sum();
        let lines: Vec<String> = listed
            .iter()
            .map(|(path, size)| format!("  {} ({})", path.display(), sized(*size)))
            .collect();
        let kept = match only_here {
            [] => String::new(),
            _ => format!(
                " These did not go with the move, so the only copy of each is here: {}. Copy out \
                 what you need first.",
                only_here.join(", ")
            ),
        };
        return Err(format!(
            "Deleting the copy of {id} left here removes, for good:\n{}\n{} in all.{kept} {id} on {} is \
             not touched. It is deleted only when given its name, {id}, to confirm. Nothing was \
             changed.",
            lines.join("\n"),
            sized(total),
            move_to_text(&gone.to)
        ));
    }
    let mut warnings = Vec::new();
    for name in boxes {
        match destroy(name) {
            Ok(None) => {}
            Ok(Some(warning)) => warnings.push(format!("{name} is deleted, but {warning}")),
            Err(why) => {
                return Err(format!(
                    "{name} could not be deleted ({why}), so nothing else of {id} was. Ask again \
                     once it can be."
                ))
            }
        }
    }
    // Before the mirror goes, which is what else says it.
    if let Err(why) = say_whose_conversations(&of, boxes) {
        warnings.push(why);
    }
    for (path, _) in &listed {
        if let Err(e) = crate::fleet::depot::remove_tree(path) {
            return Err(format!(
                "{} could not be removed ({e}), so {id} stays listed here. Ask again to finish.",
                path.display()
            ));
        }
    }
    let repo = remove_repo(id)?;
    Ok(DeletedCopy {
        repo,
        removed: listed,
        warnings,
    })
}

/// Where the cockpit writes a repo's sealed file for a move by file, for the person to download:
/// under skein's own home, where no box reads, and outside every repo's directory.
pub fn moves_dir() -> PathBuf {
    crate::state::home::moves(&crate::config::skein_home())
}

/// The bundle a move to a paired machine packs for repo `id` before it is streamed, in
/// [`moves_dir`], hidden ([`Move::outgoing`]): plain, so it is removed once the stream ends however
/// it ends, and by [`sweep_moves`] once no move names it.
pub fn outgoing_bundle(id: &str) -> PathBuf {
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    moves_dir().join(format!(".{id}-{stamp}.outgoing"))
}

/// **Remove what no move needs from [`moves_dir`] any more** (SKEIN-1806, the design's "By file"):
/// a file is kept exactly while a move of a repo that names it is still under way, neither arrived
/// nor called off. Once the machine it went to has recorded the arrival
/// ([`confirm_arrival`]), the copy is there and checked, so the sealed file is only a
/// second copy of conversations and `.env` files; once the move is called off
/// ([`set_archived`]), it is a file of a move that did not happen. Nothing is
/// removed by age: a file not yet imported is the only way the repo reaches the other machine.
///
/// Kept, while their move is under way: the sealed file its record names, the plain bundle and the
/// partial sealed copy written beside it (`.<name>.unsealed.<pid>`, `.<name>.partial.<pid>.<n>`),
/// and a move to a machine's bundle ([`Move::outgoing`]). Answers what it removed, by name: nothing
/// when the repo list cannot be read, since a move it holds may name any of them.
pub fn sweep_moves() -> Vec<String> {
    let dir = moves_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let Ok(repos) = read_repos_or_why() else {
        return Vec::new();
    };
    let under_way = |name: &str| {
        let on = repos.iter().filter_map(|r| r.moving.as_ref());
        on.filter(|m| !m.arrived).any(|m| {
            let path = match &m.to {
                MoveTo::File(path) => path,
                MoveTo::Machine(_) => &m.outgoing,
            };
            Path::new(path) == dir.join(name)
        })
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let keep = match name.strip_prefix('.') {
            Some(hidden) => {
                let beside = [".unsealed.", ".partial."]
                    .iter()
                    .find_map(|mark| hidden.find(mark).map(|at| &hidden[..at]));
                under_way(&name) || beside.is_some_and(under_way)
            }
            None => under_way(&name),
        };
        let is_file = entry.file_type().is_ok_and(|t| t.is_file());
        if !keep && is_file && fs::remove_file(entry.path()).is_ok() {
            removed.push(name);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    const BUNDLE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn moving(arrived: bool) -> Move {
        Move {
            to: MoveTo::Machine("mac-studio".into()),
            at: "2026-12-11T10:00:00Z".into(),
            running: Vec::new(),
            bundle: BUNDLE.into(),
            arrived,
            ..Move::default()
        }
    }

    fn one(repo: Repo) {
        save_repos(&[Repo {
            id: "acme".into(),
            source: "https://example.com/acme.git".into(),
            store: "/s".into(),
            ..repo
        }])
        .unwrap();
    }

    /// **A repo set to no identity is still so once it is brought back here** (SKEIN-2031), though an
    /// identity here holds a token ticked for it. What fails it: [`bring_back`] choosing an identity
    /// as an arrival does, or dropping the owner's choice.
    #[test]
    fn a_repo_set_to_no_identity_comes_back_with_none() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let work = crate::gitgate::create_identity(
            &serde_json::from_value(serde_json::json!({ "name": "Work" })).unwrap(),
        )
        .unwrap()
        .id;
        crate::gitgate::set_write_credential_under(
            Some(&work),
            "work-pat",
            "work",
            &["acme/acme".into()],
        )
        .unwrap();
        save_repos(&[Repo {
            id: "acme".into(),
            source: "https://github.com/acme/acme.git".into(),
            no_identity: true,
            archived: true,
            moving: Some(moving(true)),
            ..Default::default()
        }])
        .unwrap();
        bring_back("acme", Some("acme")).unwrap();
        let back = load_repos().unwrap().remove(0);
        assert!(back.moving.is_none(), "it was not brought back: {back:?}");
        assert!(back.no_identity && back.identity.is_none(), "{back:?}");
        assert!(crate::gitgate::identity_questions().is_empty());
    }

    /// **The two codes differ, are fixed by the bundle, and neither is made from the other.**
    ///
    /// What fails it: the answer being the arrival code (a person could start the target with the
    /// code it showed them), or either depending on anything but the bundle.
    #[test]
    fn the_two_codes_are_the_bundles_and_differ() {
        assert_eq!(arrival_code(BUNDLE), "0123456789abcdef");
        assert_eq!(arrived_code(BUNDLE).len(), 16);
        assert_eq!(arrived_code(BUNDLE), arrived_code(BUNDLE));
        assert_ne!(arrived_code(BUNDLE), arrival_code(BUNDLE));
        assert_ne!(
            arrived_code(BUNDLE),
            arrived_code(&BUNDLE.replace('0', "1"))
        );
    }

    /// **The source records the arrival only with its bundle's code, and then refuses to unarchive
    /// the copy left behind.**
    ///
    /// What fails it: [`confirm_arrival`] taking any code, or none for a move never packed; the
    /// arrival not written; [`set_archived`] unarchiving an arrived move (the copy runs here while
    /// the repo runs there), or refusing to call off one that has not arrived.
    #[test]
    fn the_source_records_the_arrival_only_with_its_code() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one(Repo {
            archived: true,
            moving: Some(Move {
                bundle: String::new(),
                ..moving(false)
            }),
            ..Default::default()
        });
        let never = confirm_arrival("acme", "0123456789abcdef").unwrap_err();
        assert!(never.contains("never packed"), "{never}");

        one(Repo {
            archived: true,
            moving: Some(moving(false)),
            ..Default::default()
        });
        let wrong = confirm_arrival("acme", "fedcba9876543210").unwrap_err();
        assert!(wrong.contains("not the code"), "{wrong}");
        assert!(!load_repos().unwrap()[0].moving.as_ref().unwrap().arrived);

        let answer = confirm_arrival("acme", " 0123456789ABCDEF ")
            .expect("its own code refused")
            .answer;
        assert_eq!(answer, arrived_code(BUNDLE));
        assert!(load_repos().unwrap()[0].moving.as_ref().unwrap().arrived);
        assert_eq!(
            confirm_arrival("acme", "0123456789abcdef").unwrap().answer,
            answer
        );

        let refused = set_archived("acme", false).unwrap_err();
        assert!(
            refused.contains("was moved to mac-studio on 2026-12-11")
                && refused.contains("Bring it back here, on its page"),
            "{refused}"
        );
        assert!(load_repos().unwrap()[0].archived);

        one(Repo {
            archived: true,
            moving: Some(moving(false)),
            ..Default::default()
        });
        let back = set_archived("acme", false).expect("a move not arrived was not called off");
        assert!(!back.archived && back.moving.is_none());
    }

    /// **Cancel and the arrival cannot both win** (SKEIN-2104, SKEIN-2115): each is refused once the
    /// other is on the record, which is all a skein started since has to go by.
    ///
    /// What fails it: [`record_arrival`] or [`update_move`] not reading [`Move::cancel`], so a repo
    /// called off here is started there; [`call_off`] taking a move that has arrived.
    #[test]
    fn a_move_is_called_off_or_arrives_and_never_both() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let going = |cancel| Repo {
            archived: true,
            moving: Some(Move {
                cancel,
                ..moving(false)
            }),
            ..Default::default()
        };
        let (code, at) = (arrival_code(BUNDLE), moving(false).at);

        one(going(true));
        let why = record_arrival("acme", &code, Stage::Start).unwrap_err();
        assert!(why.contains("being called off"), "{why}");
        assert!(update_move("acme", &at, |on| on.whole = true).is_err());
        call_off("acme", &at, "back".into()).unwrap();
        let back = load_repos().unwrap().remove(0);
        assert!(!back.archived && back.moving.is_none(), "{back:?}");
        assert_eq!(back.move_ended.unwrap().said, "back");

        one(going(false));
        record_arrival("acme", &code, Stage::Start).unwrap();
        assert!(call_off("acme", &at, String::new()).is_err());
        let gone = load_repos().unwrap().remove(0);
        assert!(
            gone.archived
                && gone
                    .moving
                    .is_some_and(|m| m.arrived && m.stage == Some(Stage::Start))
        );
    }

    /// **A repo moved here is not unarchived by hand, and starts only with the source's answer,
    /// and then only the boxes that were running when the move began.**
    ///
    /// What fails it: [`set_archived`] unarchiving a repo with an arrival waiting; [`finish_arrival`]
    /// taking the arrival code or any code; the record left archived or with its arrival; a box
    /// started that was not running there; a box that will not start undoing the rest.
    #[test]
    fn a_repo_moved_here_starts_only_with_the_answer_and_only_its_running_boxes() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one(Repo {
            archived: true,
            arrival: Some(Arrival {
                bundle: BUNDLE.into(),
                checked_at: String::new(),
                start: vec!["acme-one".into(), "acme-three".into()],
            }),
            ..Default::default()
        });
        let by_hand = set_archived("acme", false).unwrap_err();
        assert!(
            by_hand.contains("has not recorded that yet")
                && by_hand
                    .contains("type 0123456789abcdef into Record the arrival, on acme's page"),
            "{by_hand}"
        );
        assert!(load_repos().unwrap()[0].archived);

        let mut asked = Vec::new();
        let shown = finish_arrival("acme", &arrival_code(BUNDLE), |n| {
            asked.push(n.to_string());
            Ok(())
        })
        .unwrap_err();
        assert!(shown.contains("not the answer"), "{shown}");
        assert!(asked.is_empty() && load_repos().unwrap()[0].archived);

        let done = finish_arrival("acme", &arrived_code(BUNDLE), |n| {
            asked.push(n.to_string());
            if n == "acme-three" {
                Err("no room".into())
            } else {
                Ok(())
            }
        })
        .expect("the answer was refused");
        assert_eq!(asked, ["acme-one", "acme-three"]);
        assert_eq!(done.started, ["acme-one"]);
        assert!(done.warnings[0].contains("acme-three") && done.warnings[0].contains("no room"));
        let row = &load_repos().unwrap()[0];
        assert!(!row.archived && row.arrival.is_none(), "{row:?}");
    }

    /// **The boxes of a repo that arrived which a stopped skein had not started yet are started by the
    /// next one**, each once, and a box whose start failed is not tried for ever.
    ///
    /// What fails it: [`finish_arrival`] keeping no names (nothing is left to start), a name kept once
    /// its start has ended, or [`start_the_rest`] starting them beside the one that does.
    #[test]
    fn the_boxes_of_an_arrival_cut_short_are_started_by_the_next_skein() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let boxes = ["acme-one", "acme-two", "acme-three"];
        one(Repo {
            archived: true,
            arrival: Some(Arrival {
                bundle: BUNDLE.into(),
                checked_at: String::new(),
                start: boxes.map(String::from).to_vec(),
            }),
            ..Default::default()
        });
        let cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            finish_arrival("acme", &arrived_code(BUNDLE), |n| {
                let beside = start_the_rest("acme", |n| panic!("{n} is started twice"));
                assert!(matches!(beside, Ok(None)), "{beside:?}");
                match n {
                    "acme-one" => Ok(()),
                    _ => panic!("skein stops here"),
                }
            })
        }));
        assert!(cut.is_err() && !load_repos().unwrap()[0].archived);

        let mut asked = Vec::new();
        let rest = start_the_rest("acme", |n| {
            asked.push(n.to_string());
            match n {
                "acme-two" => Err("no room".into()),
                _ => Ok(()),
            }
        });
        let (started, warnings) = rest.unwrap().expect("nobody else starts them");
        assert_eq!(asked, ["acme-two", "acme-three"]);
        assert_eq!(started, ["acme-three"]);
        assert!(warnings[0].contains("no room"), "{warnings:?}");
        let again = start_the_rest("acme", |n| panic!("{n} is started again"));
        assert_eq!(again, Ok(Some((vec![], vec![]))));
    }

    /// **The copy left behind comes back only when its name is given again after the warning, and
    /// only for a move that arrived.**
    ///
    /// What fails it: [`bring_back`] going ahead with no name or a wrong one, saying nothing of both
    /// machines working on it, bringing back a move that has not arrived, or leaving the record.
    #[test]
    fn the_copy_left_behind_comes_back_only_by_its_name() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one(Repo {
            archived: true,
            moving: Some(moving(false)),
            ..Default::default()
        });
        assert!(bring_back("acme", Some("acme"))
            .unwrap_err()
            .contains("still moving"));

        one(Repo {
            archived: true,
            moving: Some(moving(true)),
            ..Default::default()
        });
        for typed in [None, Some("acm")] {
            let why = bring_back("acme", typed).unwrap_err();
            assert!(
                why.contains("skein cannot see mac-studio")
                    && why.contains("both machines will work on it"),
                "{why}"
            );
            assert!(load_repos().unwrap()[0].archived);
        }
        let back = bring_back("acme", Some("acme"))
            .expect("its name was refused")
            .repo;
        assert!(!back.archived && back.moving.is_none());
    }

    /// **A refusal of a repo that is not here, or was never moved, names where to look next**
    /// (SKEIN-752): `skein repos`, which lists both.
    ///
    /// What fails it: either sentence stopping at the failure, as both once did.
    #[test]
    fn a_repo_not_moved_or_not_here_is_refused_with_where_to_look() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one(Repo::default());
        let not_moved = bring_back("acme", Some("acme")).unwrap_err();
        assert!(
            not_moved.contains("was not moved from here")
                && not_moved.contains("the rail lists it"),
            "{not_moved}"
        );
        let absent = bring_back("nope", Some("nope")).unwrap_err();
        assert!(
            absent.contains("no repo with id \"nope\"") && absent.contains("the rail lists"),
            "{absent}"
        );
    }

    /// **Deleting the copy lists what goes and its size, deletes only with the name given again,
    /// stops at a box that will not go, and takes the row last.**
    ///
    /// What fails it: [`delete_copy`] removing anything without the name; the list leaving out a
    /// path or its size; a box that will not go not stopping it; the row removed before the files,
    /// or another repo's files touched.
    #[test]
    fn deleting_the_copy_lists_it_and_takes_the_name() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        one(Repo {
            archived: true,
            moving: Some(moving(true)),
            ..Default::default()
        });
        let write = |p: PathBuf, n: usize| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x".repeat(n)).unwrap();
        };
        write(
            crate::state::home::repo_mirror(&home, "acme").join("HEAD"),
            2048,
        );
        write(crate::state::home::repo_rules(&home, "acme"), 10);
        write(
            crate::state::boxes::of_box(&home, "acme-one").join("rules.jsonl"),
            10,
        );
        write(fleet.join("acme-one/tree/f"), 10);
        write(
            crate::state::home::repo_mirror(&home, "acme-api").join("HEAD"),
            10,
        );
        let boxes = vec!["acme-one".to_string()];

        let listed = delete_copy("acme", &boxes, &[], None, |_| Ok(None)).unwrap_err();
        assert!(
            listed.contains(&format!(
                "{} (2 KB)",
                crate::state::home::repo(&home, "acme").display()
            )) && listed.contains(&fleet.join("acme-one").display().to_string())
                && listed.contains("on mac-studio is not touched"),
            "{listed}"
        );
        assert!(crate::state::home::repo(&home, "acme").exists());

        let stayed =
            delete_copy("acme", &boxes, &[], Some("acme"), |_| Err("busy".into())).unwrap_err();
        assert!(
            stayed.contains("acme-one could not be deleted (busy)"),
            "{stayed}"
        );
        assert!(
            crate::state::home::repo(&home, "acme").exists() && load_repos().unwrap().len() == 1
        );

        let done = delete_copy("acme", &boxes, &[], Some("acme"), |_| Ok(None)).expect("deleted");
        assert_eq!(done.removed.len(), 4);
        for gone in [
            crate::state::home::repo(&home, "acme"),
            crate::state::home::repo_rules(&home, "acme"),
            crate::state::boxes::of_box(&home, "acme-one"),
            fleet.join("acme-one"),
        ] {
            assert!(!gone.exists(), "{} stayed", gone.display());
        }
        assert!(crate::state::home::repo_mirror(&home, "acme-api")
            .join("HEAD")
            .exists());
        assert!(load_repos().unwrap().is_empty());
    }

    /// Repo `acme` at `home`, moved from here and arrived.
    fn arrived_at(home: &Path) {
        one(Repo {
            archived: true,
            moving: Some(moving(true)),
            ..Default::default()
        });
        let head = crate::state::home::repo_mirror(home, "acme").join("HEAD");
        fs::create_dir_all(head.parent().unwrap()).unwrap();
        fs::write(head, "ref: refs/heads/main\n").unwrap();
    }

    /// **A folder nothing may write in, such as a Go module cache makes, does not stop the copy
    /// being deleted, and what a link in the copy names is left as it was.**
    ///
    /// What fails it: [`delete_copy`] removing with `fs::remove_dir_all` alone ("could not be
    /// removed", each time it is asked); or following the link (what it names gone, or writable).
    #[test]
    fn the_copy_goes_over_a_folder_nothing_may_write_in() {
        use std::os::unix::fs::PermissionsExt;
        let _g = env_lock();
        let (home, fleet, outside) = (tempdir(), tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        arrived_at(&home);
        let mode = |at: &Path, to: u32| {
            fs::set_permissions(at, fs::Permissions::from_mode(to)).unwrap();
        };
        let theirs = outside.join("theirs");
        let shut = crate::state::home::repo_store(&home, "acme").join("shared-home/mod");
        for dir in [&theirs, &shut] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("f"), "x").unwrap();
        }
        std::os::unix::fs::symlink(&theirs, shut.join("link")).unwrap();
        mode(&theirs, 0o555);
        mode(&shut, 0o555);

        let done = delete_copy("acme", &[], &[], Some("acme"), |_| Ok(None));
        let kept = theirs.join("f").exists();
        let left = fs::metadata(&theirs).unwrap().permissions().mode() & 0o777;
        mode(&theirs, 0o755);
        if shut.exists() {
            mode(&shut, 0o755);
        }
        done.expect("deleted");
        assert!(!crate::state::home::repo(&home, "acme").exists());
        assert!(kept && left == 0o555, "the link was followed: {left:o}");
    }

    /// **A repo whose copy here was deleted is added here again though a box of it was deleted long
    /// ago**, whose conversations are kept, and another repository is still not added over them.
    ///
    /// What fails it: [`delete_copy`] not writing whose they are (the repo itself is refused: nothing
    /// says which repository it was); taking them, which its list did not name; or `holder` not
    /// reading what was written, or taking it for any repository.
    #[test]
    fn a_repo_whose_copy_was_deleted_is_added_again_over_its_old_conversations() {
        let _g = env_lock();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        arrived_at(&home);
        let talk = crate::state::boxes::projects(&home, "acme-old").join("p/s.jsonl");
        fs::create_dir_all(talk.parent().unwrap()).unwrap();
        fs::write(&talk, "{}").unwrap();
        fs::write(crate::state::boxes::repo_id(&home, "acme-old"), "acme").unwrap();

        let done = delete_copy("acme", &[], &[], Some("acme"), |_| Ok(None)).unwrap();
        assert!(done.warnings.is_empty(), "{:?}", done.warnings);
        assert!(talk.exists(), "a conversation the list did not name went");
        let same = id_collision(&[], "acme", "https://example.com/acme");
        assert_eq!(same, None);
        let other = id_collision(&[], "acme", "https://example.com/other/acme.git");
        let other = other.expect("another repository was let in over them");
        assert!(other.contains("https://example.com/acme.git"), "{other}");
    }
}
