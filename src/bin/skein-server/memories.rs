//! A repo's memory files (SKEIN-1648): listed, opened with their history, edited and deleted by
//! the owner. The files and the history are `skein::memories`; this names the repo and turns a
//! refusal into its status. It also runs the history's own clock ([`Memories`], SKEIN-1672).
//! Beside them, the rules that reach more than one box, which the Memory page keeps
//! (`skein::box_rules::read_shared_rules`, SKEIN-1525).

use super::*;
use skein::memories::{FileView, Listing, Memory, Refused as Kept, Watch, LOOK_EVERY};

/// The memory of the repo in the URL. The repo is looked up by its id and the directory taken from
/// its own record, so no request can name a directory.
fn memory_of(id: &str) -> Result<Memory, Refused> {
    let repos = skein::repos::load_repos().map_err(failed)?;
    let repo = repos.iter().find(|r| r.id == id);
    repo.map(|r| Memory::of(&r.id, &r.store))
        .ok_or_else(|| missing(skein::repos::no_such_repo(id)))
}

/// **Every repo's memory history, taken every [`LOOK_EVERY`] with no cockpit open** (SKEIN-1672),
/// as a reconciler on the server's registry (SKEIN-1516) whose first pass runs at start. The repos
/// are read again at each pass, so one added while the server runs is watched from the next. A
/// pass that finds nothing moved runs no git and says nothing; one that leaves a repo's history
/// unkept is a failed pass that names it.
#[derive(Default)]
pub(super) struct Memories(std::sync::Mutex<Watch>);

impl skein::reconcile::Reconciler for Memories {
    fn name(&self) -> &'static str {
        "memories"
    }
    fn keeps(&self) -> &'static str {
        "each repo's memory files committed to their history as boxes change them"
    }
    fn every(&self) -> Duration {
        LOOK_EVERY
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let memories: Vec<Memory> = skein::repos::load_repos()?
            .iter()
            .map(|r| Memory::of(&r.id, &r.store))
            .collect();
        let pass = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pass(&memories);
        let failed: Vec<String> = (pass.failed.iter())
            .map(|(repo, why)| format!("no history is being kept of {repo}'s memory files: {why}"))
            .collect();
        match failed.is_empty() {
            true => Ok(Vec::new()),
            false => Err(failed.join("; ")),
        }
    }
}

/// Why a memory was not read or changed, under the status its kind is.
fn kept(r: Kept) -> Refused {
    match &r {
        Kept::Bad(_) => bad(r.words()),
        Kept::Missing(_) => missing(r.words()),
        Kept::Changed(_) => conflict(r.words()),
        Kept::Failed(_) => failed(r.words()),
    }
}

/// The repo's memory files: `memories::Listing`.
pub(super) async fn api_memory(Path(id): Path<String>) -> Answer<Listing> {
    let m = memory_of(&id)?;
    answered(kept, move || m.list()).await
}

/// One file with its history, `?name=`; with `&at=<commit>`, the text it had at that step:
/// `memories::FileView`.
pub(super) async fn api_memory_file(
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Answer<FileView> {
    let name = q.get("name").cloned().unwrap_or_default();
    let at = q.get("at").cloned().unwrap_or_default();
    let m = memory_of(&id)?;
    answered(kept, move || m.read(&name, &at)).await
}

#[derive(Deserialize)]
pub(super) struct MemoryChange {
    name: String,
    /// The file's `rev` as the page last read it; a change is refused when it has moved.
    #[serde(default)]
    base: String,
    /// The new text, for an edit.
    #[serde(default)]
    text: String,
}

/// The owner's edit: `{name, text, base}`, answered with the file after it.
pub(super) async fn api_write_memory(
    Path(id): Path<String>,
    Json(c): Json<MemoryChange>,
) -> Answer<FileView> {
    let m = memory_of(&id)?;
    answered(kept, move || m.write(&c.name, &c.text, &c.base)).await
}

/// The owner's delete: `{name, base}`, answered with the listing after it.
pub(super) async fn api_delete_memory(
    Path(id): Path<String>,
    Json(c): Json<MemoryChange>,
) -> Answer<Listing> {
    let m = memory_of(&id)?;
    answered(kept, move || m.delete(&c.name, &c.base)).await
}

/// The rules that reach past one box, beside the repo's memory files (SKEIN-1525): those for every
/// box in every repo and those for every box of this repo — `box_rules::SharedRules`. Read off the
/// host: no box is entered.
pub(super) async fn api_shared_rules(
    Path(id): Path<String>,
) -> Answer<skein::box_rules::SharedRules> {
    answered(missing, move || skein::box_rules::read_shared_rules(&id)).await
}

/// The owner's change to one of them — add, edit, retract, merge or widen (`box_rules::Change`) —
/// answered with the rules after it, or the reason it was refused.
pub(super) async fn api_change_shared_rules(
    Path(id): Path<String>,
    Json(change): Json<skein::box_rules::Change>,
) -> Answer<skein::box_rules::SharedRules> {
    answered(conflict, move || {
        skein::box_rules::change_shared_rules(&id, &change)
    })
    .await
}
