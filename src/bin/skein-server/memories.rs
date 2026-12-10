//! A repo's memory files (SKEIN-1648): listed, opened with their history, edited and deleted by
//! the owner. The files and the history are `skein::memories`; this names the repo and turns a
//! refusal into its status.

use super::*;
use skein::memories::{Memory, Refused};

/// The memory of the repo in the URL, or 404. The repo is looked up by its id and the directory
/// taken from its own record, so no request can name a directory.
fn memory_of(id: &str) -> Result<Memory, Response> {
    skein::repos::load_repos()
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| Memory::of(&r.id, &r.store))
        .ok_or_else(|| (StatusCode::NOT_FOUND, "no such repo").into_response())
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
        Ok(m) => answered(move || m.list()).await,
        Err(no) => no,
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
        Ok(m) => answered(move || m.read(&name, &at)).await,
        Err(no) => no,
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
        Ok(m) => answered(move || m.write(&c.name, &c.text, &c.base)).await,
        Err(no) => no,
    }
}

/// The owner's delete: `{name, base}`, answered with the listing after it.
pub(super) async fn api_delete_memory(
    Path(id): Path<String>,
    Json(c): Json<MemoryChange>,
) -> Response {
    match memory_of(&id) {
        Ok(m) => answered(move || m.delete(&c.name, &c.base)).await,
        Err(no) => no,
    }
}
