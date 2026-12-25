//! What a handler answers: its JSON, or a refusal in the one form every reader knows (SKEIN-2111).
//!
//! A refusal is `{"error": <why, for a person>, "code"?: <which, for the page>, …}` with a status
//! that is true of it. The page reads it in one place (`refusalOf`, `cockpit/src/answer.mjs`) and
//! the command line in one (`skein::fleet::client`).

use super::*;
use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;

pub(super) type Answer<T> = Result<Json<T>, Refused>;

/// What the handlers that are still to be moved call the refusal [`blocking`] gives.
pub(super) type Died = Refused;

/// Why nothing was done.
#[derive(Debug)]
pub(super) struct Refused {
    status: StatusCode,
    body: serde_json::Map<String, serde_json::Value>,
}

impl Refused {
    pub(super) fn new(status: StatusCode, error: impl Into<String>) -> Self {
        let mut body = serde_json::Map::new();
        body.insert("error".into(), error.into().into());
        Refused { status, body }
    }
    /// Which refusal it is, where the page does or says something of its own about it.
    pub(super) fn code(self, code: &str) -> Self {
        self.with("code", code)
    }
    /// One more fact the page shows beside the reason.
    pub(super) fn with(mut self, key: &str, fact: impl Into<serde_json::Value>) -> Self {
        self.body.insert(key.into(), fact.into());
        self
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}

/// The request is not one this route can carry out.
pub(super) fn bad(why: impl Into<String>) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, why)
}
/// What it names is not here.
pub(super) fn missing(why: impl Into<String>) -> Refused {
    Refused::new(StatusCode::NOT_FOUND, why)
}
/// Not as things stand now.
pub(super) fn conflict(why: impl Into<String>) -> Refused {
    Refused::new(StatusCode::CONFLICT, why)
}
/// skein tried, and it did not work.
pub(super) fn failed(why: impl Into<String>) -> Refused {
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, why)
}

/// Run `work` off the threads that carry every terminal, and hand back what it answered.
///
/// Work that died (it panicked, or the server was stopping) is a 500, which the page reads as no
/// answer and keeps what it last drew. **Never an empty list in its place**, which the page draws as
/// nothing there: an Inbox with nothing in it (SKEIN-2080). What it panicked on names skein's own
/// files, so it is in the log and not in the answer.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Refused> {
    tokio::task::spawn_blocking(work).await.map_err(|e| {
        eprintln!("skein: a request's work ended without an answer: {e}");
        failed(
            "skein could not answer this: its work stopped part-way. skein's server log says why.",
        )
    })
}

/// What `work` answers, run by [`blocking`], or what it refuses, as the refusal `refuse` makes of it.
pub(super) async fn answered<T: Send + 'static, E: Send + 'static>(
    refuse: impl FnOnce(E) -> Refused,
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Answer<T> {
    blocking(work).await?.map(Json).map_err(refuse)
}

/// The box a route's path names (`:name`), refused before the handler runs when it is no box name.
pub(super) struct BoxName(pub(super) skein::util::Name);

#[axum::async_trait]
impl<S: Send + Sync> FromRequestParts<S> for BoxName {
    type Rejection = Refused;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Refused> {
        let Path(params) = Path::<HashMap<String, String>>::from_request_parts(parts, state)
            .await
            .map_err(|e| Refused::new(e.status(), e.body_text()))?;
        let named = params.get("name").map_or("", String::as_str);
        skein::util::Name::checked(named).map(BoxName).map_err(bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::Service;

    /// What `GET path` is answered by a router of two routes: the box's name back, and work that
    /// panics.
    async fn asked(path: &str) -> (StatusCode, serde_json::Value) {
        let mut app = Router::new()
            .route(
                "/box/:name/:other",
                get(|BoxName(name): BoxName| async move { name.to_string() }),
            )
            .route(
                "/panics",
                get(|| async {
                    blocking(|| -> u8 { panic!("secret {}", 7) })
                        .await
                        .map(Json)
                }),
            );
        let request = Request::get(path).body(Body::empty()).unwrap();
        let answer = app.call(request).await.unwrap();
        let status = answer.status();
        let body = axum::body::to_bytes(answer.into_body(), 1 << 20)
            .await
            .unwrap();
        let said = String::from_utf8_lossy(&body).into_owned();
        let value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::String(said));
        (status, value)
    }

    /// The extractor refuses exactly the names `Name::new` does, which is what each handler used to
    /// ask by hand, and in the same words. What would make it fail: a name let through, or a check
    /// of the extractor's own.
    #[tokio::test]
    async fn a_name_that_is_no_box_is_refused_before_the_handler() {
        let long = "a".repeat(129);
        for (sent, name) in [
            ("web-main", "web-main"),
            ("a.b_c-1", "a.b_c-1"),
            ("-web", "-web"),
            (".web", ".web"),
            ("a..b", "a..b"),
            ("%2e%2e%2fetc", "../etc"),
            ("a%2Fb", "a/b"),
            ("a%20b", "a b"),
            ("w%C3%A9b", "w\u{e9}b"),
            ("a%00", "a\0"),
            ("a%0A", "a\n"),
            (long.as_str(), long.as_str()),
        ] {
            let (status, said) = asked(&format!("/box/{sent}/x")).await;
            match skein::util::Name::new(name) {
                Some(_) => assert_eq!((status, said), (StatusCode::OK, name.into()), "{name:?}"),
                None => assert_eq!(
                    (status, said),
                    (
                        StatusCode::BAD_REQUEST,
                        serde_json::json!({ "error": skein::util::box_name_refusal(name) })
                    ),
                    "{name:?}"
                ),
            }
        }
    }

    /// Work that panics is a 500 that says so, without what it panicked on. What would make it
    /// fail: the join error's own text sent on, or the panic left to drop the connection.
    #[tokio::test]
    async fn work_that_panics_is_said_and_not_quoted() {
        let (status, said) = asked("/panics").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let why = said["error"].as_str().unwrap_or_default();
        assert!(why.contains("server log says why"), "{said}");
        assert!(!said.to_string().contains("secret"), "{said}");
    }
}
