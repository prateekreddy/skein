//! A repo's memory files (SKEIN-1648): listed, opened with their history, edited and deleted by
//! the owner. The files and the history are `skein::memories`; this names the repo and turns a
//! refusal into its status. It also runs the history's own clock ([`Memories`], SKEIN-1672).
//! Beside them, the rules that reach more than one box, which the Memory page keeps
//! (`skein::box_rules::read_shared_rules`, SKEIN-1525).

use super::*;
use skein::memories::{Memory, Refused, Watch, LOOK_EVERY};

/// The memory of the repo in the URL, or `None` for a repo skein does not have. The repo is looked up by its id and the directory
/// taken from its own record, so no request can name a directory.
fn memory_of(id: &str) -> Option<Memory> {
    skein::repos::load_repos()
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| Memory::of(&r.id, &r.store))
}

/// **Every repo's memory history, taken every [`LOOK_EVERY`] with no cockpit open** (SKEIN-1672),
/// as a reconciler on the server's registry (SKEIN-1516) whose first pass runs at start. The repos
/// are read again at each pass, so one added while the server runs is watched from the next. A
/// pass that finds nothing moved runs no git and says nothing; a repo whose history cannot be kept
/// is named once per reason, by the [`Watch`] the passes share.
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
        let memories: Vec<Memory> = skein::repos::load_repos()
            .iter()
            .map(|r| Memory::of(&r.id, &r.store))
            .collect();
        let pass = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pass(&memories);
        Ok(pass
            .failed
            .into_iter()
            .map(|(repo, why)| format!("no history is being kept of {repo}'s memory files: {why}"))
            .collect())
    }
}

fn no_repo(id: &str) -> Response {
    (StatusCode::NOT_FOUND, skein::repos::no_such_repo(id)).into_response()
}

fn refused(r: Refused) -> Response {
    let status = match &r {
        Refused::Bad(_) => StatusCode::BAD_REQUEST,
        Refused::Missing(_) => StatusCode::NOT_FOUND,
        Refused::Changed(_) => StatusCode::CONFLICT,
        Refused::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, r.words().to_string()).into_response()
}

async fn answered<T: serde::Serialize + Send + 'static>(
    work: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(r)) => refused(r),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// The repo's memory files: `memories::Listing`.
pub(super) async fn api_memory(Path(id): Path<String>) -> Response {
    match memory_of(&id) {
        Some(m) => answered(move || m.list()).await,
        None => no_repo(&id),
    }
}

/// One file with its history, `?name=`; with `&at=<commit>`, the text it had at that step:
/// `memories::FileView`.
pub(super) async fn api_memory_file(
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let name = q.get("name").cloned().unwrap_or_default();
    let at = q.get("at").cloned().unwrap_or_default();
    match memory_of(&id) {
        Some(m) => answered(move || m.read(&name, &at)).await,
        None => no_repo(&id),
    }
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
) -> Response {
    match memory_of(&id) {
        Some(m) => answered(move || m.write(&c.name, &c.text, &c.base)).await,
        None => no_repo(&id),
    }
}

/// The owner's delete: `{name, base}`, answered with the listing after it.
pub(super) async fn api_delete_memory(
    Path(id): Path<String>,
    Json(c): Json<MemoryChange>,
) -> Response {
    match memory_of(&id) {
        Some(m) => answered(move || m.delete(&c.name, &c.base)).await,
        None => no_repo(&id),
    }
}

/// The rules that reach past one box, beside the repo's memory files (SKEIN-1525): those for every
/// box in every repo and those for every box of this repo — `box_rules::SharedRules`. Read off the
/// host: no box is entered.
pub(super) async fn api_shared_rules(Path(id): Path<String>) -> Response {
    match tokio::task::spawn_blocking(move || skein::box_rules::read_shared_rules(&id)).await {
        Ok(Ok(rules)) => Json(rules).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// The owner's change to one of them — add, edit, retract, merge or widen (`box_rules::Change`) —
/// answered with the rules after it, or the reason it was refused.
pub(super) async fn api_change_shared_rules(
    Path(id): Path<String>,
    Json(change): Json<skein::box_rules::Change>,
) -> Response {
    let done =
        tokio::task::spawn_blocking(move || skein::box_rules::change_shared_rules(&id, &change))
            .await;
    match done {
        Ok(Ok(rules)) => Json(rules).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
