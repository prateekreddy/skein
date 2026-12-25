//! **What a box asks of skein that no person answers**: to be restarted onto a rollout once its turn
//! ends, to have its disk measured again at skein's next look (SKEIN-1517, slice 7 of
//! `docs/designs/one-outbox.md`), and to be given more time before a restart it has notice of
//! (SKEIN-1428).
//!
//! `skein_resources` files each as an envelope in the box's own outbox: `restart` with
//! `{"when": "idle"}`, and `measure` with `{"what": "disk"}`, which `skein_clean` files too after it
//! removes something. The launcher binds that directory, alone, writable into the box, so **the
//! directory is who asked**. skein reads each envelope once and copies it, and what it acts on is
//! the copy ([`waiting`]):
//!
//! * a restart ask is honoured by the restart rule (`versions::restart_onto_rollouts`), which
//!   restarts a box that is behind on a version only when it is truly idle, and at its first idle
//!   reading rather than after the grace when it asked. The ask moves nothing else.
//! * a measure ask makes the resource signal's tick walk the fleet's disk at once
//!   (`resource_signal::write_every_box`), and is answered by the first walk that began after skein
//!   copied it.
//!
//! * a more-time ask, `{"minutes": 7, "why": "…"}`, filed by `skein-more-time`, is taken once per
//!   notice and moves when the box is restarted (`fleet::restarts`). Nobody approves it.
//!
//! **One restart ask at a time**: a new one replaces the one still waiting, named or not
//! ([`crate::outbox::Take::Supersedes`]), and a waiting one is taken back with a `withdraw`
//! envelope, which is what `restart: cancel` files. A measure ask cannot be taken back, since it
//! costs the box nothing; the tool files none while one waits. Nor can one replace another: skein
//! refuses a measure ask's `supersedes`, since its next walk answers every one waiting (SKEIN-1927).
//!
//! **What skein did is kept on the host**, in the box's declared state, one record per request
//! ([`done`]), and the box is told in its read-only inbox: `received`, then `granted` once skein did
//! it, or `withdrawn`, `superseded` or `refused` ([`recorded_answers`]).

use crate::mailbox::Queue;
use crate::outbox::{Copied, Envelope, Refusal, Take};
use crate::util::Name;
use serde::{Deserialize, Serialize};

/// One of the kinds: what its body says, and how a box ends one.
#[derive(Clone, Copy)]
pub struct Kind {
    /// The queue its answers are told in, whose name is the envelope's `kind`.
    pub queue: &'static Queue,
    /// The one field its body holds, and the one value it may have. A more-time ask's body is read
    /// by [`more_time`] instead.
    field: &'static str,
    value: &'static str,
    /// A new request replaces the one still waiting, whether or not it names it.
    one_at_a_time: bool,
    /// A waiting request may be withdrawn.
    withdrawable: bool,
}

/// A box's ask to be restarted onto a rollout once its turn ends.
pub const RESTART: Kind = Kind {
    queue: &RESTART_QUEUE,
    field: "when",
    value: "idle",
    one_at_a_time: true,
    withdrawable: true,
};

/// A box's ask to have its disk measured again at skein's next look.
pub const MEASURE: Kind = Kind {
    queue: &MEASURE_QUEUE,
    field: "what",
    value: "disk",
    one_at_a_time: false,
    withdrawable: false,
};

/// A box's ask for more time before the restart it has notice of (`state::notice`).
pub const MORE_TIME: Kind = Kind {
    queue: &MORE_TIME_QUEUE,
    field: "",
    value: "",
    one_at_a_time: false,
    withdrawable: false,
};

/// A box's ask to be restarted onto a rollout once its turn ends (`fleet::self_asks`,
/// SKEIN-1517 slice 7): `granted` once skein restarted it, one waiting at a time.
static RESTART_QUEUE: Queue = Queue {
    name: "restart",
    states: &["received", "granted", "withdrawn", "superseded", "refused"],
    sentence: restart_sentence,
};

fn restart_sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::reason;
    let id = &a.request;
    match a.state.as_str() {
        "received" => format!(
            "restart request {id}, received: skein restarts this box onto the rolled-out \
             versions once its turn ends and nothing runs in it"
        ),
        "granted" => format!(
            "restart request {id}, granted: skein restarted this box onto the rolled-out \
             versions while it was idle"
        ),
        "withdrawn" => {
            format!(
                "restart request {id}, withdrawn: you took it back before skein restarted this box"
            )
        }
        "superseded" => format!(
            "restart request {id}, superseded by {}: skein restarts this box for that one instead",
            a.by.as_deref().unwrap_or("a newer request")
        ),
        _ => format!("restart request {id}, refused: {}", reason(a)),
    }
}

/// A box's ask to have its disk measured at skein's next look (`fleet::self_asks`): `granted`
/// once a walk that began after it is in the box's signal file. It cannot be taken back.
static MEASURE_QUEUE: Queue = Queue {
    name: "measure",
    states: &["received", "granted", "refused"],
    sentence: measure_sentence,
};

fn measure_sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::reason;
    let id = &a.request;
    match a.state.as_str() {
        "received" => format!(
            "measure request {id}, received: skein measures this box's disk at its next look"
        ),
        "granted" => format!(
            "measure request {id}, granted: this box's disk was measured again, and \
             disk.measured_at in skein_resources says when"
        ),
        _ => format!("measure request {id}, refused: {}", reason(a)),
    }
}

/// A box's ask for more time before a restart it has notice of (`fleet::self_asks`, SKEIN-1428):
/// `granted` once the restart is moved. It cannot be taken back.
static MORE_TIME_QUEUE: Queue = Queue {
    name: "more-time",
    states: &["received", "granted", "refused"],
    sentence: more_time_sentence,
};

fn more_time_sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::reason;
    let id = &a.request;
    match a.state.as_str() {
        "received" => format!("request {id} for more time before the restart, received"),
        "granted" => {
            format!("request {id} for more time before the restart, granted: it is moved")
        }
        _ => format!(
            "request {id} for more time before the restart, refused: {}",
            reason(a)
        ),
    }
}

const KINDS: [Kind; 3] = [RESTART, MEASURE, MORE_TIME];

/// The most of a box's reason for more time that is taken: one line for the person waiting.
const MORE_WHY_MAX: usize = 300;

/// The minutes and the reason in a more-time ask's body, or `None` when it is not one.
pub fn more_time(env: &Envelope) -> Option<(u64, String)> {
    let body = env.body.as_object().filter(|o| o.len() == 2)?;
    let why = body.get("why")?.as_str()?;
    let plain = !why.chars().any(char::is_control) && why.chars().count() <= MORE_WHY_MAX;
    plain.then_some((body.get("minutes")?.as_u64()?, why.trim().to_string()))
}

/// The state of a request skein carried out.
const GRANTED: &str = "granted";

fn kind_named(name: &str) -> Option<Kind> {
    KINDS.into_iter().find(|k| k.queue.name == name)
}

/// What skein did with one request, kept in the box's declared state as `<kind>.<id>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Done {
    id: String,
    state: String,
    at: String,
    /// Why it was refused after it was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

fn done(name: &Name, kind: Kind, id: &str) -> Option<Done> {
    if !crate::outbox::id_is_nameable(id) {
        return None;
    }
    serde_json::from_str(&super::declared_read(
        name,
        &format!("{}.{id}", kind.queue.name),
    )?)
    .ok()
}

/// Why skein will not take `env`'s body as a request of `kind`, or `None` when it will.
fn problem(kind: Kind, env: &Envelope) -> Option<String> {
    if kind.queue.name == MORE_TIME_QUEUE.name {
        return more_time(env).is_none().then(|| {
            format!(
                "a more-time request's body is {{\"minutes\": <number>, \"why\": \"<one line of at \
                 most {MORE_WHY_MAX} characters>\"}} and nothing else"
            )
        });
    }
    let fine = env.body.as_object().is_some_and(|o| {
        o.len() == 1 && o.get(kind.field).and_then(|v| v.as_str()) == Some(kind.value)
    });
    (!fine).then(|| {
        format!(
            "a {} request's body is {{\"{}\": \"{}\"}} and nothing else",
            kind.queue.name, kind.field, kind.value
        )
    })
}

/// Every request of `kind` skein copied from this box and took.
fn copied(name: &Name, kind: Kind) -> Vec<Copied> {
    crate::outbox::copied(name.as_str())
        .into_iter()
        .filter(|c| c.envelope.kind == kind.queue.name && problem(kind, &c.envelope).is_none())
        .collect()
}

/// **This box's requests of `kind` that skein has not carried out**, from skein's copies, oldest
/// first: taken, not done, and not withdrawn or replaced. Never the box's file.
pub fn waiting(name: &Name, kind: Kind) -> Vec<Copied> {
    let mut out: Vec<Copied> = copied(name, kind)
        .into_iter()
        .filter(|c| done(name, kind, &c.envelope.id).is_none())
        .filter(|c| crate::outbox::ended(name.as_str(), &c.envelope.id).is_none())
        .collect();
    out.sort_by(|a, b| {
        a.copied
            .cmp(&b.copied)
            .then(a.envelope.id.cmp(&b.envelope.id))
    });
    out
}

/// **The judge of a restart or measure envelope, or of a withdrawal of one**, under the box's copy
/// lock (`inbox::copy_box` dispatches here).
///
/// A request is taken when its body is its kind's. A restart ask replaces the one still waiting,
/// whatever its `supersedes` names, and one whose `supersedes` names no restart request skein holds
/// from this box is refused. A measure ask with any `supersedes` is refused (SKEIN-1927): only one
/// waits at a time, the measure queue has no `superseded` answer to tell the one it named, and that
/// one would be left `received` for ever. A
/// withdrawal of a restart ask is taken while it waits, and refused, naming what became of it,
/// once skein restarted the box or the ask was ended; a withdrawal of a measure ask is refused.
pub fn judge(box_name: &str, env: &Envelope) -> Result<Take, Refusal> {
    let name = Name::new(box_name).ok_or_else(|| Refusal {
        queue: env.kind.clone(),
        why: format!("unusable box name {box_name:?}"),
    })?;
    if env.kind == crate::outbox::WITHDRAW {
        let target = env.withdraws.as_deref().unwrap_or_default();
        let refused = |why: String| {
            Err(Refusal {
                queue: crate::outbox::WITHDRAW.into(),
                why,
            })
        };
        let Some(kind) = crate::outbox::kind_of(box_name, target).and_then(|k| kind_named(&k))
        else {
            return refused(format!("skein has no request {target} from you"));
        };
        if !kind.withdrawable {
            return refused(format!(
                "{} request {target} cannot be taken back; {}",
                kind.queue.name,
                match kind.queue.name == MORE_TIME_QUEUE.name {
                    true => "skein gives or refuses it when it reads it",
                    false =>
                        "skein measures at its next look whatever happens, and it costs this box \
                         nothing",
                }
            ));
        }
        if let Some(d) = done(&name, kind, target) {
            return refused(format!(
                "{} request {target} was already carried out at {}, before skein read your \
                 withdrawal",
                kind.queue.name,
                crate::mailbox::stamp_of(&d.at)
            ));
        }
        return match crate::outbox::ended(box_name, target) {
            Some(e) if e.by == env.id => Ok(Take::EndsWhatItNames),
            Some(e) if e.state == "superseded" => refused(format!(
                "{} request {target} was already replaced by {}; withdraw that one instead",
                kind.queue.name, e.by
            )),
            Some(e) => refused(format!(
                "{} request {target} was already withdrawn by {} at {}",
                kind.queue.name,
                e.by,
                crate::mailbox::stamp_of(&e.at)
            )),
            None => Ok(Take::EndsWhatItNames),
        };
    }
    let kind = kind_named(&env.kind)
        .ok_or_else(|| Refusal::envelope(format!("{} is not read here", env.kind)))?;
    if let Some(why) = problem(kind, env) {
        return Err(Refusal {
            queue: kind.queue.name.into(),
            why,
        });
    }
    if kind.queue.name == MORE_TIME_QUEUE.name {
        return judge_more_time(&name, env).map_err(|why| Refusal {
            queue: kind.queue.name.into(),
            why,
        });
    }
    if let (Some(old), false) = (&env.supersedes, kind.one_at_a_time) {
        return Err(Refusal {
            queue: kind.queue.name.into(),
            why: format!(
                "it supersedes {old}, but a {0} request replaces nothing: skein's next look \
                 answers every {0} request waiting then, so the one already waiting is enough",
                kind.queue.name
            ),
        });
    }
    if let Some(old) = &env.supersedes {
        if crate::outbox::kind_of(box_name, old).as_deref() != Some(kind.queue.name) {
            return Err(Refusal {
                queue: kind.queue.name.into(),
                why: format!(
                    "it supersedes {old}, which is not a {} request skein has from you",
                    kind.queue.name
                ),
            });
        }
    }
    let open: Vec<String> = waiting(&name, kind)
        .into_iter()
        .map(|c| c.envelope.id)
        .filter(|id| id != &env.id)
        .collect();
    let named = env
        .supersedes
        .as_deref()
        .filter(|s| open.iter().any(|id| id == s));
    Ok(match (named, open.last()) {
        (Some(_), _) => Take::EndsWhatItNames,
        (None, Some(last)) if kind.one_at_a_time => Take::Supersedes(last.clone()),
        _ => Take::New,
    })
}

/// Whether a more-time ask is taken: the box has notice, has not asked already, and asks for one to
/// ten minutes. Its refusal is what the agent reads, so it says which.
fn judge_more_time(name: &Name, env: &Envelope) -> Result<Take, String> {
    if env.supersedes.is_some()
        || waiting(name, MORE_TIME)
            .iter()
            .any(|c| c.envelope.id != env.id)
    {
        return Err("you already asked once".into());
    }
    let (minutes, why) = more_time(env).unwrap_or_default();
    let run = crate::state::notice::read(&crate::config::skein_home())?;
    match crate::state::notice::more_problem(run.as_ref(), name.as_str(), minutes, &why) {
        Some(problem) => Err(problem),
        None => Ok(Take::New),
    }
}

/// When a restart or measure envelope's request has its final answer: when skein carried it out,
/// or when the box withdrew or replaced it. `None` while it waits.
pub fn settled(box_name: &str, env: &Envelope) -> Option<String> {
    let kind = kind_named(&env.kind)?;
    let name = Name::new(box_name)?;
    done(&name, kind, &env.id)
        .map(|d| d.at)
        .or_else(|| crate::outbox::ended(box_name, &env.id).map(|e| e.at))
}

/// The answer this box's inbox should hold for each request of `kind` skein copied from it, each with when: `granted` once skein carried it out, `withdrawn` or `superseded` once the
/// box ended it, `received` until then. `crate::inbox` keeps the inbox equal to this.
pub fn recorded_answers(name: &Name, kind: Kind) -> Vec<(crate::mailbox::Answers, String)> {
    let mut out = Vec::new();
    for c in copied(name, kind) {
        let id = c.envelope.id;
        let (fields, at) = match (
            done(name, kind, &id),
            crate::outbox::ended(name.as_str(), &id),
        ) {
            (Some(d), _) => (
                crate::mailbox::Answers {
                    why: d.why,
                    ..crate::mailbox::answers_to(kind.queue.name, &id, &d.state)
                },
                d.at,
            ),
            (None, Some(e)) => (
                crate::mailbox::Answers {
                    by: Some(e.by),
                    ..crate::mailbox::answers_to(kind.queue.name, &id, &e.state)
                },
                e.at,
            ),
            (None, None) => (
                crate::mailbox::answers_to(kind.queue.name, &id, "received"),
                c.copied,
            ),
        };
        out.push((fields, crate::mailbox::stamp_of(&at)));
    }
    out
}

/// **skein carried out requests `ids` of `kind` from this box**: each that still waits is recorded
/// `granted` and the box is told, under the box's copy lock, so a withdrawal skein takes meanwhile
/// and this record are never both written. Returns the ids recorded.
pub fn grant(name: &Name, kind: Kind, ids: &[String]) -> Result<Vec<String>, String> {
    close(name, kind, ids, GRANTED, None)
}

/// [`grant`], for a more-time ask skein took and then could not give, since the restart began or
/// was called off first: `refused`, with `why`.
pub fn refuse(name: &Name, kind: Kind, ids: &[String], why: &str) -> Result<Vec<String>, String> {
    close(name, kind, ids, "refused", Some(why))
}

fn close(
    name: &Name,
    kind: Kind,
    ids: &[String],
    state: &str,
    why: Option<&str>,
) -> Result<Vec<String>, String> {
    crate::outbox::with_requests_lock(name, || {
        let open: Vec<String> = waiting(name, kind)
            .into_iter()
            .map(|c| c.envelope.id)
            .filter(|id| ids.contains(id))
            .collect();
        let at = chrono::Utc::now().to_rfc3339();
        crate::mailbox::with_inbox_lock(name.as_str(), || {
            for id in &open {
                let record = Done {
                    id: id.clone(),
                    state: state.into(),
                    at: at.clone(),
                    why: why.map(str::to_string),
                };
                let body = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
                super::declared_write(name, &format!("{}.{id}", kind.queue.name), &body)?;
                if let Err(e) =
                    crate::mailbox::send_answer(name.as_str(), kind.queue, id, state, why, &at)
                {
                    eprintln!(
                        "skein: the answer to {} request {id} did not reach {name}'s inbox: {e}",
                        kind.queue.name
                    );
                }
            }
            Ok(())
        })?;
        Ok(open)
    })
}

/// Whether box `name` asked to be restarted onto a rollout once its turn ends, by skein's copies.
pub fn restart_asked(name: &Name) -> bool {
    !waiting(name, RESTART).is_empty()
}

/// **The box was restarted**: every restart ask it has waiting is answered `granted`.
pub fn restarted(name: &Name) {
    let ids: Vec<String> = waiting(name, RESTART)
        .into_iter()
        .map(|c| c.envelope.id)
        .collect();
    if let Err(e) = grant(name, RESTART, &ids) {
        eprintln!("skein: {name}'s restart ask was not answered: {e}");
    }
}

/// This box's measure asks that wait, each with when skein copied it: a walk that began at or after
/// that time answers it.
pub fn measure_asks(name: &Name) -> Vec<(String, chrono::DateTime<chrono::Utc>)> {
    waiting(name, MEASURE)
        .into_iter()
        .filter_map(|c| {
            let at = chrono::DateTime::parse_from_rfc3339(&c.copied).ok()?;
            Some((c.envelope.id, at.with_timezone(&chrono::Utc)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// skein's outbox pass for this module's kinds alone, as `inbox::copy_box` runs it: the copy
    /// with this judge.
    fn pass(name: &Name) {
        crate::outbox::copy_box(name, |env| {
            match crate::outbox::about(name.as_str(), env)
                .as_deref()
                .and_then(kind_named)
                .is_some()
            {
                true => judge(name.as_str(), env),
                false => Ok(Take::NotMine),
            }
        })
        .unwrap();
    }

    fn file(name: &Name, id: &str, kind: &str, body: serde_json::Value) {
        let envelope = serde_json::json!({"schema": 1, "id": id, "kind": kind,
            "at": "2026-12-15T10:00:00Z", "body": body});
        crate::outbox::file_for(name, id, envelope.to_string().as_bytes()).unwrap();
    }

    fn refusal(name: &Name, id: &str) -> Option<String> {
        crate::outbox::refused(name.as_str())
            .into_iter()
            .find(|(i, _, _)| i == id)
            .map(|(_, r, _)| r.why)
    }

    /// **One restart ask waits at a time, a withdrawal ends it, a body that is not its kind's is
    /// refused, and a measure ask cannot be withdrawn but is answered by skein's walk.**
    ///
    /// What would make it fail: the judge taking a second restart ask beside the first rather than
    /// in its place; refusing or ignoring a withdrawal of a waiting restart ask; taking a body
    /// other than `{"when": "idle"}`; taking a withdrawal of a measure ask; `grant` not recording
    /// the measure ask, or recording one already ended.
    #[test]
    fn one_restart_ask_waits_and_a_measure_ask_cannot_be_withdrawn() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let name = Name::new("web-main").unwrap();
        let idle = serde_json::json!({"when": "idle"});
        file(&name, "r-1", "restart", idle.clone());
        pass(&name);
        file(&name, "r-2", "restart", idle.clone());
        file(&name, "r-3", "restart", serde_json::json!({"when": "now"}));
        pass(&name);
        let open: Vec<String> = waiting(&name, RESTART)
            .into_iter()
            .map(|c| c.envelope.id)
            .collect();
        assert_eq!(
            open,
            ["r-2"],
            "a new restart ask did not replace the waiting one"
        );
        assert_eq!(
            crate::outbox::ended("web-main", "r-1").map(|e| (e.state, e.by)),
            Some(("superseded".to_string(), "r-2".to_string()))
        );
        assert!(
            refusal(&name, "r-3").is_some(),
            "a body not its kind's was taken"
        );

        let withdraw = |id: &str, of: &str| {
            let envelope = serde_json::json!({"schema": 1, "id": id, "kind": "withdraw",
                "at": "2026-12-15T10:00:00Z", "withdraws": of});
            crate::outbox::file_for(&name, id, envelope.to_string().as_bytes()).unwrap();
        };
        withdraw("x-1", "r-2");
        file(&name, "m-1", "measure", serde_json::json!({"what": "disk"}));
        pass(&name);
        withdraw("x-2", "m-1");
        pass(&name);
        assert!(
            !restart_asked(&name),
            "the withdrawal did not end the restart ask"
        );
        assert!(
            refusal(&name, "x-2").is_some(),
            "a measure ask was withdrawn"
        );
        let asks = measure_asks(&name);
        assert_eq!(asks.len(), 1, "{asks:?}");

        let granted = grant(&name, MEASURE, &["m-1".to_string(), "r-2".to_string()]).unwrap();
        assert_eq!(granted, ["m-1"], "an ask of another kind was granted");
        assert!(
            measure_asks(&name).is_empty(),
            "the walk did not answer the measure ask"
        );
        let answers: Vec<(String, String, String)> = KINDS
            .into_iter()
            .flat_map(|kind| recorded_answers(&name, kind))
            .map(|(a, _)| (a.queue, a.request, a.state))
            .collect();
        for want in [
            ("restart", "r-1", "superseded"),
            ("restart", "r-2", "withdrawn"),
            ("measure", "m-1", "granted"),
        ] {
            let want = (want.0.to_string(), want.1.to_string(), want.2.to_string());
            assert!(answers.contains(&want), "{want:?} not in {answers:?}");
        }
    }

    /// **A measure ask that names one to supersede is refused, and the one it named still waits
    /// for skein's walk** (SKEIN-1927).
    ///
    /// The judge took it as ending what it named, but the measure queue has no `superseded`
    /// answer, so `write_answer` refused that one and the named ask stayed `received` while
    /// nothing would ever answer it. What would make it fail: the judge taking a measure ask's
    /// `supersedes` (no refusal, and the named ask ended or answered `superseded`).
    #[test]
    fn a_measure_ask_that_supersedes_another_is_refused_and_the_other_still_waits() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let name = Name::new("web-main").unwrap();
        file(&name, "m-1", "measure", serde_json::json!({"what": "disk"}));
        pass(&name);
        let envelope = serde_json::json!({"schema": 1, "id": "m-2", "kind": "measure",
            "at": "2026-12-15T10:00:00Z", "body": {"what": "disk"}, "supersedes": "m-1"});
        crate::outbox::file_for(&name, "m-2", envelope.to_string().as_bytes()).unwrap();
        pass(&name);

        let why = refusal(&name, "m-2").expect("a measure ask's supersedes was taken");
        assert!(why.contains("replaces nothing"), "{why}");
        assert_eq!(
            crate::outbox::ended("web-main", "m-1").map(|e| e.state),
            None
        );
        let asks: Vec<String> = measure_asks(&name).into_iter().map(|(id, _)| id).collect();
        assert_eq!(asks, ["m-1"], "the named ask no longer waits for the walk");
    }
}
