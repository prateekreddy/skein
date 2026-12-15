//! **What a box asks of skein that no person answers**: to be restarted onto a rollout once its turn
//! ends, and to have its disk measured again at skein's next look (SKEIN-1517, slice 7 of
//! `docs/designs/one-outbox.md`).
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
//! **One restart ask at a time**: a new one replaces the one still waiting, named or not
//! ([`crate::outbox::Take::Supersedes`]), and a waiting one is taken back with a `withdraw`
//! envelope, which is what `restart: cancel` files. A measure ask cannot be taken back, since it
//! costs the box nothing; the tool files none while one waits. Nor can one replace another: skein
//! refuses a measure ask's `supersedes`, since its next walk answers every one waiting (SKEIN-1927).
//!
//! **What skein did is kept on the host**, in the box's declared state, one record per request
//! ([`done`]), and the box is told in its read-only inbox: `received`, then `granted` once skein did
//! it, or `withdrawn`, `superseded` or `refused` ([`recorded_answers`]).
//!
//! A box started before slice 7 runs the tool it started with, which asks with one file of each in
//! its package drop-box, `restart-when-idle` (`versions::restart_request_path`) and `measure-disk`
//! ([`super::measure_request_path`]), whose presence is the whole ask. [`carry_old_asks`] files each
//! into the box's outbox as the tool now would.

use crate::outbox::{Copied, Envelope, Refusal, Take};
use crate::util::Name;
use serde::{Deserialize, Serialize};

/// One of the two kinds: what its body says, and how a box ends one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    /// The envelope's `kind`, and the queue its answers are told in.
    pub name: &'static str,
    /// The one field its body holds, and the one value it may have.
    field: &'static str,
    value: &'static str,
    /// A new request replaces the one still waiting, whether or not it names it.
    one_at_a_time: bool,
    /// A waiting request may be withdrawn.
    withdrawable: bool,
}

/// A box's ask to be restarted onto a rollout once its turn ends.
pub const RESTART: Kind = Kind {
    name: "restart",
    field: "when",
    value: "idle",
    one_at_a_time: true,
    withdrawable: true,
};

/// A box's ask to have its disk measured again at skein's next look.
pub const MEASURE: Kind = Kind {
    name: "measure",
    field: "what",
    value: "disk",
    one_at_a_time: false,
    withdrawable: false,
};

const KINDS: [Kind; 2] = [RESTART, MEASURE];

/// The state of a request skein carried out.
const GRANTED: &str = "granted";

fn kind_named(name: &str) -> Option<Kind> {
    KINDS.into_iter().find(|k| k.name == name)
}

/// What skein did with one request, kept in the box's declared state as `<kind>.<id>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Done {
    id: String,
    state: String,
    at: String,
}

fn done(name: &Name, kind: Kind, id: &str) -> Option<Done> {
    if !crate::outbox::id_is_nameable(id) {
        return None;
    }
    serde_json::from_str(&super::declared_read(name, &format!("{}.{id}", kind.name))?).ok()
}

/// Why skein will not take `env`'s body as a request of `kind`, or `None` when it will.
fn problem(kind: Kind, env: &Envelope) -> Option<String> {
    let fine = env.body.as_object().is_some_and(|o| {
        o.len() == 1 && o.get(kind.field).and_then(|v| v.as_str()) == Some(kind.value)
    });
    (!fine).then(|| {
        format!(
            "a {} request's body is {{\"{}\": \"{}\"}} and nothing else",
            kind.name, kind.field, kind.value
        )
    })
}

/// Every request of `kind` skein copied from this box and took.
fn copied(name: &Name, kind: Kind) -> Vec<Copied> {
    crate::outbox::copied(name.as_str())
        .into_iter()
        .filter(|c| c.envelope.kind == kind.name && problem(kind, &c.envelope).is_none())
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

/// Whether this module judges `env`: a restart or measure ask, or a withdrawal of one skein holds.
pub fn reads(box_name: &str, env: &Envelope) -> bool {
    match env.kind.as_str() {
        "withdraw" => env
            .withdraws
            .as_deref()
            .and_then(|t| crate::outbox::kind_of(box_name, t))
            .is_some_and(|k| kind_named(&k).is_some()),
        k => kind_named(k).is_some(),
    }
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
    if env.kind == "withdraw" {
        let target = env.withdraws.as_deref().unwrap_or_default();
        let refused = |why: String| {
            Err(Refusal {
                queue: "withdraw".into(),
                why,
            })
        };
        let Some(kind) = crate::outbox::kind_of(box_name, target).and_then(|k| kind_named(&k))
        else {
            return refused(format!("skein has no request {target} from you"));
        };
        if !kind.withdrawable {
            return refused(format!(
                "{} request {target} cannot be taken back; skein measures at its next look \
                 whatever happens, and it costs this box nothing",
                kind.name
            ));
        }
        if let Some(d) = done(&name, kind, target) {
            return refused(format!(
                "{} request {target} was already carried out at {}, before skein read your \
                 withdrawal",
                kind.name,
                crate::mailbox::stamp_of(&d.at)
            ));
        }
        return match crate::outbox::ended(box_name, target) {
            Some(e) if e.by == env.id => Ok(Take::EndsWhatItNames),
            Some(e) if e.state == "superseded" => refused(format!(
                "{} request {target} was already replaced by {}; withdraw that one instead",
                kind.name, e.by
            )),
            Some(e) => refused(format!(
                "{} request {target} was already withdrawn by {} at {}",
                kind.name,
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
            queue: kind.name.into(),
            why,
        });
    }
    if let (Some(old), false) = (&env.supersedes, kind.one_at_a_time) {
        return Err(Refusal {
            queue: kind.name.into(),
            why: format!(
                "it supersedes {old}, but a {0} request replaces nothing: skein's next look \
                 answers every {0} request waiting then, so the one already waiting is enough",
                kind.name
            ),
        });
    }
    if let Some(old) = &env.supersedes {
        if crate::outbox::kind_of(box_name, old).as_deref() != Some(kind.name) {
            return Err(Refusal {
                queue: kind.name.into(),
                why: format!(
                    "it supersedes {old}, which is not a {} request skein has from you",
                    kind.name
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

/// When a restart or measure envelope's request has its final answer: when skein carried it out,
/// or when the box withdrew or replaced it. `None` while it waits.
pub fn settled(box_name: &str, env: &Envelope) -> Option<String> {
    let kind = kind_named(&env.kind)?;
    let name = Name::new(box_name)?;
    done(&name, kind, &env.id)
        .map(|d| d.at)
        .or_else(|| crate::outbox::ended(box_name, &env.id).map(|e| e.at))
}

/// The answer this box's inbox should hold for each restart and measure request skein copied from
/// it, each with when: `granted` once skein carried it out, `withdrawn` or `superseded` once the
/// box ended it, `received` until then. `crate::inbox` keeps the inbox equal to this.
pub fn recorded_answers(name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    let mut out = Vec::new();
    for kind in KINDS {
        for c in copied(name, kind) {
            let id = c.envelope.id;
            let (fields, at) = match (
                done(name, kind, &id),
                crate::outbox::ended(name.as_str(), &id),
            ) {
                (Some(d), _) => (crate::mailbox::answers_to(kind.name, &id, &d.state), d.at),
                (None, Some(e)) => (
                    crate::mailbox::Answers {
                        by: Some(e.by),
                        ..crate::mailbox::answers_to(kind.name, &id, &e.state)
                    },
                    e.at,
                ),
                (None, None) => (
                    crate::mailbox::answers_to(kind.name, &id, "received"),
                    c.copied,
                ),
            };
            out.push((fields, crate::mailbox::stamp_of(&at)));
        }
    }
    out
}

/// **skein carried out requests `ids` of `kind` from this box**: each that still waits is recorded
/// `granted` and the box is told, under the box's copy lock, so a withdrawal skein takes meanwhile
/// and this record are never both written. Returns the ids recorded.
pub fn grant(name: &Name, kind: Kind, ids: &[String]) -> Result<Vec<String>, String> {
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
                    state: GRANTED.into(),
                    at: at.clone(),
                };
                let body = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
                super::declared_write(name, &format!("{}.{id}", kind.name), &body)?;
                if let Err(e) =
                    crate::mailbox::send_answer(name.as_str(), kind.name, id, GRANTED, None, &at)
                {
                    eprintln!(
                        "skein: the answer to {} request {id} did not reach {name}'s inbox: {e}",
                        kind.name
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

/// **The box was restarted**: every restart ask it has waiting is answered `granted`, and the file
/// a box started before slice 7 asked with is removed, so it is not carried again.
pub fn restarted(name: &Name) {
    let ids: Vec<String> = waiting(name, RESTART)
        .into_iter()
        .map(|c| c.envelope.id)
        .collect();
    if let Err(e) = grant(name, RESTART, &ids) {
        eprintln!("skein: {name}'s restart ask was not answered: {e}");
    }
    let _ = std::fs::remove_file(super::versions::restart_request_path(name.as_str()));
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

/// When the file at `path` was last written, in whole seconds, if it is a plain file. A link the
/// box planted there is not an ask.
fn asked_at(path: &std::path::Path) -> Option<u64> {
    let meta = std::fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.is_file())?;
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Whether skein holds request `id` from this box, taken or refused.
fn held(name: &Name, id: &str) -> bool {
    let copies = crate::outbox::copies_dir(name.as_str());
    copies.join(format!("{id}.json")).exists() || copies.join(format!("{id}.refused")).exists()
}

/// File `envelope` as request `id` of this box, unless skein already holds that id.
fn file_once(name: &Name, id: &str, envelope: serde_json::Value) -> Result<(), String> {
    if held(name, id) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&envelope).map_err(|e| e.to_string())?;
    crate::outbox::file_for(name, id, &bytes).map(|_| ())
}

/// The prefix of the id a carried restart ask goes by, and of a carried measure ask's.
const CARRIED_RESTART: &str = "r-old-";
const CARRIED_MEASURE: &str = "m-old-";

/// **The one-time move of a running box's restart and measure asks from its package drop-box into
/// its outbox** (SKEIN-1517, slice 7).
///
/// A box started before slice 7 runs the tool it started with, which asks with a file whose
/// presence is the whole ask. Each is filed into the box's outbox as the envelope the tool now
/// writes, under an id made from when the file was written, so a file written again is a new ask
/// and one left alone is filed once:
///
/// * `measure-disk` is filed and removed, as skein removed it once it measured.
/// * `restart-when-idle` is filed and left, because the old tool's `restart: cancel` takes the ask
///   back by removing it. So once it is gone, a carried ask still waiting is withdrawn, as the tool
///   now withdraws one. skein removes it when it restarts the box ([`restarted`]).
pub fn carry_old_asks(name: &Name) {
    let at = |secs: u64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0)
            .map(|t| t.to_rfc3339())
            .unwrap_or_default()
    };
    let measure = super::measure_request_path(name.as_str());
    if let Some(secs) = asked_at(&measure) {
        let id = format!("{CARRIED_MEASURE}{secs}");
        let envelope = serde_json::json!({
            "schema": crate::outbox::SCHEMA, "id": id, "kind": MEASURE.name, "at": at(secs),
            "body": {MEASURE.field: MEASURE.value},
        });
        match file_once(name, &id, envelope) {
            Ok(()) => {
                let _ = std::fs::remove_file(&measure);
            }
            Err(e) => eprintln!("skein: {name}'s measure ask stays in its old queue: {e}"),
        }
    }
    let restart = super::versions::restart_request_path(name.as_str());
    match asked_at(&restart) {
        Some(secs) => {
            let id = format!("{CARRIED_RESTART}{secs}");
            let envelope = serde_json::json!({
                "schema": crate::outbox::SCHEMA, "id": id, "kind": RESTART.name, "at": at(secs),
                "body": {RESTART.field: RESTART.value},
            });
            if let Err(e) = file_once(name, &id, envelope) {
                eprintln!("skein: {name}'s restart ask stays in its old queue: {e}");
            }
        }
        None => {
            for c in waiting(name, RESTART) {
                let id = c.envelope.id;
                if !id.starts_with(CARRIED_RESTART) {
                    continue;
                }
                let wid = format!("x-{id}");
                let envelope = serde_json::json!({
                    "schema": crate::outbox::SCHEMA, "id": wid, "kind": "withdraw",
                    "at": chrono::Utc::now().to_rfc3339(), "withdraws": id,
                });
                if let Err(e) = file_once(name, &wid, envelope) {
                    eprintln!("skein: {name}'s restart ask {id} was not withdrawn: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// skein's outbox pass for this module's kinds alone, as `inbox::copy_box` runs it: the carry
    /// first, then the copy with this judge.
    fn pass(name: &Name) {
        carry_old_asks(name);
        crate::outbox::copy_box(name, |env| match reads(name.as_str(), env) {
            true => judge(name.as_str(), env),
            false => Ok(Take::NotMine),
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

    /// **A running box's old restart file is carried into its outbox, and removing it, which is
    /// how the old tool cancels, withdraws the carried ask**; an old measure file is carried once
    /// and removed (SKEIN-1517, slice 7).
    ///
    /// What would make it fail: `carry_old_asks` not called or not filing (no ask waits); the
    /// restart file removed on carry (the old tool's cancel would then find nothing to remove,
    /// and a box that cancelled is restarted); no withdrawal filed when the file goes (the ask
    /// still waits); the measure file left behind (filed again, a new ask every pass).
    #[test]
    fn an_old_restart_file_is_carried_and_removing_it_withdraws_the_ask() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let name = Name::new("web-main").unwrap();
        let old = super::super::versions::restart_request_path("web-main");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "2026-12-15T10:00:00Z\n").unwrap();
        let measure = super::super::measure_request_path("web-main");
        std::fs::write(&measure, "2026-12-15T10:00:00Z\n").unwrap();

        pass(&name);
        let carried: Vec<String> = waiting(&name, RESTART)
            .into_iter()
            .map(|c| c.envelope.id)
            .collect();
        assert_eq!(carried.len(), 1, "{carried:?}");
        assert!(carried[0].starts_with(CARRIED_RESTART), "{carried:?}");
        assert!(
            old.exists(),
            "the old file was removed, so the old tool cannot cancel"
        );
        assert_eq!(
            measure_asks(&name).len(),
            1,
            "the measure ask was not carried"
        );
        assert!(
            !measure.exists(),
            "the old measure file was left to be carried again"
        );
        pass(&name);
        assert!(restart_asked(&name));
        assert_eq!(
            measure_asks(&name).len(),
            1,
            "the measure ask was carried twice"
        );

        std::fs::remove_file(&old).unwrap();
        pass(&name);
        assert!(
            !restart_asked(&name),
            "the old tool's cancel did not withdraw the ask"
        );
        let ended = crate::outbox::ended("web-main", &carried[0]).expect("ended");
        assert_eq!(
            (ended.state.as_str(), ended.by.as_str()),
            ("withdrawn", format!("x-{}", carried[0]).as_str())
        );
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
        let answers: Vec<(String, String, String)> = recorded_answers(&name)
            .into_iter()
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
