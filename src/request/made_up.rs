//! A kind of request no box makes, to show that its record is all a kind needs to go from a box's
//! outbox to the Inbox and back to the box as an answer (SKEIN-2102). A test build alone has it.

use super::*;
use crate::outbox::{copied, copy_kind};
use serde_json::json;

const HOLIDAY: &str = "holiday";

static HOLIDAY_QUEUE: Queue = Queue {
    name: HOLIDAY,
    states: &["received", "approved", "denied", "refused"],
    sentence: |a| {
        let day = a.question.as_deref().unwrap_or("a day");
        format!("your holiday on {day} is {}", a.state)
    },
};

pub(super) static KIND: Kind = Kind {
    queue: &HOLIDAY_QUEUE,
    judge: |_, env| match day(env) {
        Some(_) => Ok(Take::New),
        None => Err(Refusal {
            queue: HOLIDAY.into(),
            why: "it names no day".into(),
        }),
    },
    settled: |name, env| decided(name, &env.id).map(|d| d.1),
    recorded: |name| {
        let answer = |c: crate::outbox::Copied| {
            let (state, at) = decided(name.as_str(), &c.envelope.id)
                .unwrap_or_else(|| ("received".into(), c.copied.clone()));
            let mut a = crate::mailbox::answers_to(HOLIDAY, &c.envelope.id, &state);
            a.question = day(&c.envelope);
            (a, crate::mailbox::stamp_of(&at))
        };
        filed(name.as_str()).into_iter().map(answer).collect()
    },
    records,
    owner: Some(Owner {
        source: HOLIDAY,
        list_name: "holidays",
        list: |_| Listed::whole(Ok(waiting()), |w| w),
        from_chat: denied,
        approving: "a holiday stops the work",
        answer: |name, id, body| {
            let state = match body.get("approve").and_then(|v| v.as_bool()) {
                Some(true) => "approved",
                Some(false) => "denied",
                None => return Err(Unanswered::Refused("yes or no".into())),
            };
            if decided(name, id).is_some() {
                return Err(Unanswered::Refused("already answered".into()));
            }
            std::fs::create_dir_all(records(name)).unwrap();
            let at = chrono::Utc::now().to_rfc3339();
            std::fs::write(records(name).join(id), format!("{state} {at}")).unwrap();
            Ok(Answered {
                said: json!({ "state": state }),
                then: None,
            })
        },
        first_answer: |name, id| {
            let (state, at) = decided(name, id)?;
            Some(crate::mailbox::answered_first(name, HOLIDAY, &state, &at))
        },
    }),
};

fn records(name: &str) -> PathBuf {
    state::home::decisions_of(&crate::config::skein_home(), "holidays", name)
}

/// What the owner decided of request `id`, and when.
fn decided(name: &str, id: &str) -> Option<(String, String)> {
    let kept = std::fs::read_to_string(records(name).join(id)).ok()?;
    let (state, at) = kept.split_once(' ')?;
    Some((state.into(), at.into()))
}

fn day(env: &Envelope) -> Option<String> {
    Some(env.body.get("day")?.as_str()?.to_string())
}

fn filed(name: &str) -> Vec<crate::outbox::Copied> {
    let mut all = copied(name);
    all.retain(|c| c.envelope.kind == HOLIDAY);
    all
}

fn waiting() -> Vec<Waiting> {
    let mut out = Vec::new();
    for name in crate::outbox::copied_boxes() {
        for c in filed(name.as_str()) {
            if decided(name.as_str(), &c.envelope.id).is_none() {
                out.push(Waiting {
                    box_name: name.to_string(),
                    headline: day(&c.envelope).unwrap_or_default(),
                    says: format!("{name} asks for a holiday."),
                    since: c.envelope.at.clone(),
                    asked: c.envelope.at,
                    id: c.envelope.id,
                    ..Default::default()
                });
            }
        }
    }
    out
}

/// **A new kind needs its record and nothing else** (SKEIN-2102): a request of a kind no other line
/// of skein names is copied from a box's outbox, told `received`, listed in the Inbox with a ref,
/// held to its floor, answered by that ref once, and its answer is in the box's inbox in the kind's
/// own words. What the box's file says of its own state decides nothing, and a file its judge
/// refuses is told so and never listed.
///
/// What would make it fail: any of the outbox, the inbox pass, the mailbox, the queue, the refs or
/// the floor keeping a list of the kinds beside `KINDS`, which this one would not be in.
#[test]
fn a_kind_goes_from_the_outbox_to_the_inbox_and_back_by_its_record_alone() {
    let _lock = crate::testutil::env_lock();
    let (home, fleet) = (crate::testutil::tempdir(), crate::testutil::tempdir());
    let mut env = crate::testutil::env_pins();
    env.set("SKEIN_HOME", &*home);
    env.set("SKEIN_FLEET_ROOT", &*fleet);
    let name = Name::new("web-main").unwrap();
    std::fs::create_dir_all(state::boxes::of_box(&home, name.as_str())).unwrap();
    let outbox = PathBuf::from(crate::outbox::box_outbox_dir(name.as_str()));
    std::fs::create_dir_all(&outbox).unwrap();
    let file = |id: &str, body: serde_json::Value| {
        let env = json!({"schema": 1, "id": id, "kind": HOLIDAY, "at": "2026-12-20T09:00:00Z",
            "body": body});
        std::fs::write(outbox.join(format!("{id}.json")), env.to_string()).unwrap();
    };
    // Every answer in the box's inbox to request `id`, as its state and its sentence.
    let told = |id: &str| -> Vec<(String, String)> {
        let dir = crate::mailbox::owner_inbox(&name);
        let mut said: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|f| {
                let text = std::fs::read_to_string(f.ok()?.path()).ok()?;
                let m: serde_json::Value = serde_json::from_str(&text).ok()?;
                let of = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
                (m["answers"]["request"] == id)
                    .then(|| (of(&m["answers"]["state"]), of(&m["body"])))
            })
            .collect();
        said.sort();
        said
    };
    let inbox = || {
        let mut rows = crate::queue::request_rows(crate::queue::read_lists(), &Default::default());
        assert!(crate::queue::give_refs(&mut rows).is_none());
        rows
    };

    file("h-1", json!({"day": "Friday", "state": "approved"}));
    file("h-2", json!({}));
    assert_eq!(crate::inbox::read_outboxes(), Vec::<String>::new());
    let received = (
        "received".into(),
        "your holiday on Friday is received".into(),
    );
    assert_eq!(told("h-1"), [received]);
    assert_eq!(told("h-2").len(), 1);
    assert_eq!(told("h-2")[0].0, "refused");

    let rows = inbox();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(row["source"], HOLIDAY);
    assert_eq!(row["headline"], "Friday");
    assert_eq!(crate::queue::waits_on_owner("web-main"), Ok(true));

    let entry = crate::reply::find(&rows[0].r#ref).unwrap().expect("a ref");
    let kind = owner(&entry.kind).expect("the kind its ref names");
    let body = |approve: bool| json!({ "approve": approve }).as_object().cloned().unwrap();
    assert_eq!(floor(Some(kind), &body(true)), Surface::Cockpit);
    assert_eq!(floor(Some(kind), &body(false)), Surface::Chat);
    assert!(above_chat(Some(kind), "a7k3m").contains("a holiday stops the work"));

    assert!((kind.first_answer)(&entry.box_name, &entry.id).is_none());
    let answer = |yes| (kind.answer)(&entry.box_name, &entry.id, body(yes)).map(|a| a.said);
    assert_eq!(answer(true), Ok(json!({"state": "approved"})));
    assert!(matches!(answer(false), Err(Unanswered::Refused(_))));
    let first = (kind.first_answer)(&entry.box_name, &entry.id).expect("its first answer");
    assert!(first.contains("approved"), "{first}");

    assert_eq!(crate::inbox::keep(&name).1, Vec::<String>::new());
    let approved = (
        "approved".into(),
        "your holiday on Friday is approved".into(),
    );
    assert!(told("h-1").contains(&approved), "{:?}", told("h-1"));
    assert!(inbox().is_empty(), "an answered request is still listed");
    assert_eq!(crate::queue::waits_on_owner("web-main"), Ok(false));
    // The pass for this kind alone finds nothing the pass for all of them left.
    assert_eq!(
        copy_kind(&name, HOLIDAY, |e| (KIND.judge)("web-main", e)).map(|p| p.copied),
        Ok(0)
    );
}
