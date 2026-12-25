//! What a handler answers: its JSON, or a refusal in the one form every reader knows (SKEIN-2111).
//!
//! A refusal is `{"error": <why, for a person>, "code"?: <which, for the page>, …}` with a status
//! that is true of it. The page reads it in one place (`refusalOf`, `cockpit/src/answer.mjs`) and
//! the command line in one (`skein::fleet::client`).

use super::*;
use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;

pub(super) type Answer<T> = Result<Json<T>, Refused>;

/// What `pairing.rs` calls the refusal [`blocking`] gives.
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
    /// Why, for an answer that is not JSON: a terminal's.
    pub(super) fn why(&self) -> &str {
        self.body["error"].as_str().unwrap_or_default()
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

/// What a handler answers, run to its end for a test: the status and the body.
#[cfg(test)]
pub(super) fn answer_of<R: IntoResponse>(
    handler: impl std::future::Future<Output = R>,
) -> (StatusCode, String) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime for this test's body")
        .block_on(async {
            let answer = handler.await.into_response();
            let status = answer.status();
            let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
            let body = String::from_utf8_lossy(&body.unwrap()).into_owned();
            (status, body)
        })
}

/// A name a test knows is a box's, as a handler takes it.
#[cfg(test)]
pub(super) fn boxed(name: &str) -> BoxName {
    BoxName(skein::util::Name::new(name).expect("a box name"))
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

    /// **Every route of one box refuses a name that is no box, and nothing is touched**
    /// (SKEIN-1841, SKEIN-1844): `../x` would otherwise reach the paths, sockets and scripts behind
    /// it. The routes are read from the router's own text, so one added later is asked too. What
    /// would make it fail: a route that takes the name as the text it was sent.
    #[test]
    fn a_climbing_box_name_is_refused_at_every_route_and_nothing_is_touched() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("1841");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        let paths: Vec<String> = include_str!("main.rs")
            .split("\"/api/boxes/:name")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap_or_default())
            .map(|rest| format!("/api/boxes/..%2Fx{rest}"))
            .collect();
        assert!(paths.len() > 20, "{paths:?}");
        let refusal = skein::util::box_name_refusal("../x");
        for path in paths {
            let mut taken = 0;
            for method in ["GET", "POST", "PUT", "DELETE"] {
                let request = Request::builder()
                    .method(method)
                    .uri(&path)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap();
                let mut app = super::super::routes();
                let (status, said) = answer_of(async { app.call(request).await.unwrap() });
                if status == StatusCode::METHOD_NOT_ALLOWED {
                    continue;
                }
                taken += 1;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {said}");
                let form = serde_json::json!({ "error": refusal }).to_string();
                assert_eq!(said, form, "{method} {path}");
            }
            assert!(taken > 0, "{path} takes no method asked");
        }
        let left: Vec<_> = std::fs::read_dir(&home).unwrap().flatten().collect();
        assert!(left.is_empty(), "a refused name left {left:?}");
        let _ = std::fs::remove_dir_all(&home);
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

    /// **A route outside `/api/boxes` with a box's name in its path refuses what is no name**, in
    /// the words every other one does (SKEIN-2120). What would make it fail: one of the three
    /// taking the name as it comes, and answering of a job or a grant nobody has.
    #[tokio::test]
    async fn a_name_that_is_none_is_refused_outside_the_boxes_routes_too() {
        for (method, path) in [
            ("DELETE", "/api/fleet/git-grants/-x/acme%2Fweb"),
            ("POST", "/api/fleet/jobs/-x/j1/stop"),
            ("POST", "/api/fleet/jobs/-x/j1/front"),
        ] {
            let asked = Request::builder().method(method).uri(path);
            let asked = asked.body(Body::empty()).unwrap();
            let answer = routes().call(asked).await.unwrap();
            assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{path}");
            let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
            let said = String::from_utf8_lossy(&body.unwrap()).into_owned();
            assert!(said.contains("invalid box name"), "{path}: {said}");
        }
    }
}
