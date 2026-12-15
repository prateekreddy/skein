//! A box's questions for the person who owns the fleet, and the person's answers (box-plugin §2.3
//! and §4, SKEIN-1061).
//!
//! An agent asks with the `skein_ask_person` tool (`src/plugin/bin/skein-mcp`), which writes one
//! `question` envelope into the box's own outbox, `<fleet root>/.skein/outbox/<box>/<id>.json`
//! (SKEIN-1517). The launcher makes that directory outside the box's mount namespace and binds it,
//! alone, read-write into that box, so **the directory is the identity** and every field in the
//! envelope is the box's own word. skein copies the envelope once (`crate::outbox`), and this
//! module reads only that copy. A box started before the outbox existed still writes the old
//! drop-box, `asks/requests/<box>/`, and `crate::outbox` moves what it finds there into the outbox.
//!
//! The owner answers from the cockpit's questions panel. The answer is kept on the **host**, at
//! [`decision_path`], where no box can write, and delivered into the box's read-only inbox as one
//! line (`mailbox::send_question_answer`). Nothing a box writes into its own ask is read as an
//! answer: a `state` or an `answer` in the file is thrown away by [`list`], the rule
//! `gitgate::decide`'s `decided_over` keeps for write requests.
//!
//! **Capped, because the queue is a way to reach a person.** The tool refuses a box's sixth waiting
//! question; a box that writes files itself instead of using the tool gets no further, because
//! skein refuses a sixth when it copies it, and [`list`] shows at most [`CAP`] waiting questions
//! per box, oldest first. A question — its text
//! and its options together — is at most [`MAX_BYTES`], and one over that is not shown at all: the
//! tool never writes one, so only a box going round it can.

use serde::{Deserialize, Serialize};

/// How many questions one box may have waiting at once. The owner's number (box-plugin.md,
/// answer 2).
pub const CAP: usize = 5;

/// The most a question may be, text and options together, in bytes. The owner's number
/// (feature-wording.md, SKEIN-1060).
pub const MAX_BYTES: usize = 2048;

/// One box's question, as the cockpit is shown it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    #[serde(default)]
    pub id: String,
    /// The box that asked: the directory the file was found in, never the file's own field.
    #[serde(default, rename = "box")]
    pub box_name: String,
    /// The box's own words. Rendered escaped, as plain text.
    #[serde(default)]
    pub question: String,
    /// The answers the box offers, each a button whose label is escaped. Offered or not, the owner
    /// may type a one-line reply instead (SKEIN-1466).
    #[serde(default)]
    pub options: Vec<String>,
    /// The option the box would pick, which the cockpit puts first and marks (SKEIN-1375). The
    /// box's word: shown only when it is one of `options`, and never an answer.
    #[serde(default)]
    pub recommended: String,
    /// The tracker item the question is about, such as `SKEIN-12`, on which the answer is posted
    /// as a comment ([`tracker_item`]). The box's word.
    #[serde(default)]
    pub item: String,
    #[serde(default)]
    pub asked: String,
    /// `waiting`, `answered` or `dismissed`. **As [`list`] returns it, this is the host's**, from
    /// [`decision_path`]; whatever the box's file says here is thrown away.
    #[serde(default)]
    pub state: String,
    /// The owner's answer, when `state` is `answered`. The host's, for `state`'s reason.
    #[serde(default)]
    pub answer: String,
    #[serde(default)]
    pub decided: String,
    /// The answer reached the box after the turn or the session that asked had ended
    /// (`transcript::answered_late`), and its line said so. The host's, for `state`'s reason.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
    /// The agent session that asked, from the envelope (`outbox::Envelope::session`): the box's
    /// word, which only this box's own answer turns on. Empty for one that named none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// For `withdrawn` and `superseded`: the box's envelope that ended it, its withdrawal or the
    /// question that replaced it (SKEIN-1517). The host's, from `outbox::ended`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// The question this one replaced while that one was still waiting, so this one took its card
    /// (§4 of `docs/designs/one-outbox.md`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub supersedes: String,
    /// For one that replaced another: when skein copied it, which is when the card changed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub changed: String,
    /// For one that replaced another: the version it replaced, as the owner was shown it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Before>,
    /// When the card was first asked: `asked` of the first question in a run of replacements. The
    /// Inbox orders by it, so a changed card keeps its place (the owner's answer 3).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub since: String,
    /// For one that names a question already decided or ended: what became of that one, so its
    /// card says it asks again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<Again>,
}

/// The version of a question that a newer one replaced.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Before {
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
}

/// The earlier question one asks again: its id, what became of it, and when.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Again {
    pub id: String,
    pub state: String,
    pub at: String,
}

impl Ask {
    /// Why this question must not be shown or answered, or `None`.
    pub fn problem(&self) -> Option<String> {
        if !id_is_nameable(&self.id) {
            return Some(format!("unusable question id {:?}", self.id));
        }
        if !crate::util::valid_name(&self.box_name) {
            return Some(format!("unusable box name {:?}", self.box_name));
        }
        if self.question.trim().is_empty() {
            return Some("an empty question".into());
        }
        if self.size() > MAX_BYTES {
            return Some(format!("{} bytes, over {MAX_BYTES}", self.size()));
        }
        if self
            .options
            .iter()
            .any(|o| o.trim().is_empty() || o.contains('\n') || o.contains('\r'))
        {
            return Some("an option that is empty or more than one line".into());
        }
        None
    }

    /// The question's size as the cap counts it: its text and every option.
    pub fn size(&self) -> usize {
        self.question.len() + self.options.iter().map(String::len).sum::<usize>()
    }
}

/// A tracker item's readable id — a project's key, a dash and a number, such as `SKEIN-12` — or
/// `None` for anything else. The shape `skein_ask_person` refuses others with
/// (`src/plugin/bin/skein-mcp`); checked again here because a box can write its file by hand.
pub fn tracker_item(item: &str) -> Option<&str> {
    let (key, number) = item.split_once('-')?;
    let key_ok = (1..=12).contains(&key.len())
        && key.starts_with(|c: char| c.is_ascii_uppercase())
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let number_ok = (1..=9).contains(&number.len()) && number.chars().all(|c| c.is_ascii_digit());
    (key_ok && number_ok).then_some(item)
}

/// The comment an answer leaves on its tracker item: who asked, the question, and the owner's
/// answer, each escaped, because the question and a label are the box's words and the tracker
/// renders HTML.
pub fn item_comment(done: &Ask) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let took = if !done.recommended.is_empty() && done.answer == done.recommended {
        " (the box's recommendation)"
    } else {
        ""
    };
    format!(
        "<p>{} asked the owner (question {}):</p><blockquote>{}</blockquote><p>The owner answered: \
         <strong>{}</strong>{took}</p>",
        esc(&done.box_name),
        esc(&done.id),
        esc(&done.question),
        esc(&done.answer),
    )
}

/// What the owner did with a question.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// Answered, with one of the offered labels or a typed line.
    Answer(String),
    /// Dismissed without an answer. Frees the box's slot, as an answer does.
    Dismiss,
}

/// A question id: a filename and a path component, so the same whitelist of shapes as the other
/// two queues' ids (`gitgate::id_is_nameable`). The tool writes `q-` and eight hex digits.
fn id_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

// ───────────────────────────── where things live ─────────────────────────────

/// The queue, **inside the sandbox**, beside `substrate` and `gitgate`: a box must be able to write
/// its own ask, so it cannot be on the host.
pub fn asks_dir() -> String {
    format!("{}/.skein/asks", crate::fleet::fleet_root())
}

fn requests_dir() -> String {
    format!("{}/requests", asks_dir())
}

/// One box's drop-box, spelled once so what removes it with the box is what reads it
/// (`fleet::disk`'s `box_side_state`).
pub(crate) fn box_requests_dir(box_name: &str) -> String {
    format!("{}/{box_name}", requests_dir())
}

/// Where the owner's answer to one question is kept: on the **host**, one file per question, under
/// the box that asked — `gitgate::decision_path`'s place and reasons. Under the box because an id is
/// not an identity: a box can read every other box's queue and file an id it saw there.
pub fn decision_path(box_name: &str, id: &str) -> Option<std::path::PathBuf> {
    (crate::util::valid_name(box_name) && id_is_nameable(id)).then(|| {
        crate::config::skein_home()
            .join("asks")
            .join(box_name)
            .join(format!("{id}.json"))
    })
}

/// The answer this box's inbox should hold for each of its questions skein has answered or
/// dismissed, from the records [`answer`] keeps, each with when it was decided (SKEIN-1517).
/// `crate::inbox` keeps the inbox equal to these, so a lost answer comes back.
pub fn recorded_answers(box_name: &crate::util::Name) -> Vec<(crate::mailbox::Answers, String)> {
    crate::mailbox::records::<Ask>("asks", box_name)
        .into_iter()
        .filter(|r| id_is_nameable(&r.id))
        .filter_map(|r| {
            let fields = match r.state.as_str() {
                "answered" if !r.answer.is_empty() => crate::mailbox::Answers {
                    said: Some(r.answer.clone()),
                    late: r.late,
                    ..crate::mailbox::answers_to("question", &r.id, "answered")
                },
                "dismissed" => crate::mailbox::answers_to("question", &r.id, "dismissed"),
                _ => return None,
            };
            let fields = crate::mailbox::Answers {
                question: Some(crate::mailbox::one_line_cut(&r.question)),
                ..fields
            };
            Some((fields, crate::mailbox::stamp_of(&r.decided)))
        })
        .chain(received_answers(box_name))
        .collect()
}

/// For each question skein copied from this box's outbox that the owner has not answered or
/// dismissed (SKEIN-1517): `withdrawn` or `superseded` when the box's own envelope ended it, with
/// the envelope that did, and `received` otherwise, so the box can tell "skein has it" from "skein
/// never saw it".
fn received_answers(
    box_name: &crate::util::Name,
) -> impl Iterator<Item = (crate::mailbox::Answers, String)> {
    let name = box_name.as_str().to_string();
    crate::outbox::copied(&name)
        .into_iter()
        .filter_map(move |c| {
            let ask = question_of(&name, &c.envelope).ok()?;
            if decided(&name, &ask.id) {
                return None;
            }
            let (fields, at) = match crate::outbox::ended(&name, &ask.id) {
                Some(end) => (
                    crate::mailbox::Answers {
                        by: Some(end.by),
                        ..crate::mailbox::answers_to("question", &ask.id, &end.state)
                    },
                    end.at,
                ),
                None => (
                    crate::mailbox::answers_to("question", &ask.id, "received"),
                    c.copied,
                ),
            };
            Some((
                crate::mailbox::Answers {
                    question: Some(crate::mailbox::one_line_cut(&ask.question)),
                    ..fields
                },
                crate::mailbox::stamp_of(&at),
            ))
        })
}

// ───────────────────────────── the outbox ─────────────────────────────

/// The question a box's outbox envelope asks, or why skein will not show it (SKEIN-1517). Only
/// questions come through the outbox so far: an envelope of any other kind is refused here, and
/// each kind's slice takes it over.
pub fn question_of(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<Ask, crate::outbox::Refusal> {
    use crate::outbox::Refusal;
    if env.kind != "question" {
        return Err(Refusal::envelope(format!(
            "skein does not read a {} from the outbox yet; ask for it with its own tool",
            env.kind
        )));
    }
    let refused = |why: String| Refusal {
        queue: "question".into(),
        why,
    };
    #[derive(Deserialize)]
    struct Body {
        question: String,
        #[serde(default)]
        options: Vec<String>,
        #[serde(default)]
        recommended: String,
        #[serde(default)]
        item: String,
    }
    let body: Body = serde_json::from_value(env.body.clone())
        .map_err(|e| refused(format!("its body is not a question ({e})")))?;
    let ask = Ask {
        id: env.id.clone(),
        box_name: box_name.to_string(),
        question: body.question,
        options: body.options,
        recommended: body.recommended,
        item: body.item,
        asked: env.at.clone(),
        session: env.session.clone().unwrap_or_default(),
        ..Default::default()
    };
    if let Some(why) = ask.problem() {
        return Err(refused(why));
    }
    if !ask.recommended.is_empty() && !ask.options.contains(&ask.recommended) {
        return Err(refused(
            "its recommended answer is not one of its options".into(),
        ));
    }
    if !ask.item.is_empty() && tracker_item(&ask.item).is_none() {
        return Err(refused(
            "its item is not a tracker item's id, such as SKEIN-12".into(),
        ));
    }
    Ok(ask)
}

/// Whether the owner has answered or dismissed question `id` of this box.
fn decided(box_name: &str, id: &str) -> bool {
    decision_path(box_name, id).is_some_and(|p| p.exists())
}

/// The questions skein holds a copy of for one box, whatever the owner did with them, each that
/// names an earlier one carrying what became of it: the card it took over ([`Ask::supersedes`],
/// [`Ask::before`], [`Ask::changed`], [`Ask::since`]), or what it asks again ([`Ask::again`]).
fn copied_questions(box_name: &str) -> Vec<Ask> {
    let mut asks: Vec<(Ask, Option<String>, String)> = crate::outbox::copied(box_name)
        .iter()
        .filter_map(|c| {
            let ask = question_of(box_name, &c.envelope).ok()?;
            Some((ask, c.envelope.supersedes.clone(), c.copied.clone()))
        })
        .collect();
    let at: std::collections::HashMap<String, usize> = asks
        .iter()
        .enumerate()
        .map(|(i, (a, _, _))| (a.id.clone(), i))
        .collect();
    // The first question of a run of replacements, each of which took the last one's card.
    let took = |old: &str, new: &str| {
        crate::outbox::ended(box_name, old).is_some_and(|e| e.state == "superseded" && e.by == new)
    };
    let since = |asks: &[(Ask, Option<String>, String)], mut i: usize| {
        for _ in 0..asks.len() {
            match asks[i]
                .1
                .as_deref()
                .and_then(|old| at.get(old).map(|j| (old, *j)))
            {
                Some((old, j)) if took(old, &asks[i].0.id) => i = j,
                _ => break,
            }
        }
        asks[i].0.asked.clone()
    };
    let sinces: Vec<String> = (0..asks.len()).map(|i| since(&asks, i)).collect();
    for i in 0..asks.len() {
        let Some(old) = asks[i].1.clone() else {
            continue;
        };
        let Some(&j) = at.get(&old) else {
            continue;
        };
        let (before, id) = (asks[j].0.clone(), asks[i].0.id.clone());
        let a = &mut asks[i];
        if took(&old, &id) {
            a.0.supersedes = old;
            a.0.changed = a.2.clone();
            a.0.since = sinces[i].clone();
            a.0.before = Some(Before {
                question: before.question,
                options: before.options,
            });
        } else if let Some((state, when)) = decision(box_name, &old)
            .map(|d| (d.state, d.decided))
            .or_else(|| crate::outbox::ended(box_name, &old).map(|e| (e.state, e.at)))
        {
            a.0.again = Some(Again {
                id: old,
                state,
                at: when,
            });
        }
    }
    asks.into_iter().map(|(a, _, _)| a).collect()
}

/// Where one of a box's requests stands, as the judge of a supersede or a withdrawal reads it.
enum Standing {
    /// skein holds no question of this box's by that id.
    Unknown,
    /// skein refused it when it copied it.
    Refused,
    Waiting,
    /// The owner answered or dismissed it: the state, and when.
    Decided(String, String),
    Ended(crate::outbox::Ended),
}

fn standing(box_name: &str, id: &str) -> Standing {
    if crate::outbox::refused(box_name)
        .iter()
        .any(|(r, _, _)| r == id)
    {
        return Standing::Refused;
    }
    if question(box_name, id).is_none() {
        return Standing::Unknown;
    }
    if let Some(d) = decision(box_name, id) {
        return Standing::Decided(d.state, d.decided);
    }
    match crate::outbox::ended(box_name, id) {
        Some(e) => Standing::Ended(e),
        None => Standing::Waiting,
    }
}

/// How the end of a request was, said to the box: `answered at 2026-12-15T10:02:11Z`.
fn how_it_ended(state: &str, at: &str) -> String {
    format!("{state} at {}", crate::mailbox::stamp_of(at))
}

/// One question as skein copied it, when skein received it.
pub fn question(box_name: &str, id: &str) -> Option<Ask> {
    if !crate::util::valid_name(box_name) || !id_is_nameable(id) {
        return None;
    }
    copied_questions(box_name).into_iter().find(|a| a.id == id)
}

/// **Copy what is new in one box's outbox, questions alone**: first moving any question it filed
/// the old way, then judging each question envelope, and each withdrawal of a question: refused
/// with its reason when it is not one, or when the box already has [`CAP`] waiting. Every other
/// envelope is left for the pass that judges every kind (`inbox::copy_box`), which runs on the
/// outbox tick; this one is for a reader that wants a question filed since that tick now. Returns
/// how many envelopes were new.
pub fn copy_box(box_name: &crate::util::Name) -> Result<usize, String> {
    carry_old_questions(box_name);
    let name = box_name.as_str();
    let mut judge = Judge::default();
    let pass = crate::outbox::copy_box(box_name, |env| match reads(name, env) {
        true => judge.judge(name, env),
        false => Ok(crate::outbox::Take::NotMine),
    })?;
    for id in pass.rewritten {
        tell_rewrite(box_name, &id);
    }
    // Seven days after its final answer, the box's own file goes (§5 of the design); skein's copy
    // stays as the record.
    if let Err(e) =
        crate::outbox::delete_settled(box_name, chrono::Utc::now(), |env| settled(name, env))
    {
        eprintln!("skein: {name}'s settled envelopes were not deleted: {e}");
    }
    Ok(pass.copied)
}

/// Whether this module judges `env`: a question, or a withdrawal of a question skein holds.
pub fn reads(name: &str, env: &crate::outbox::Envelope) -> bool {
    match env.kind.as_str() {
        "question" => true,
        "withdraw" => env
            .withdraws
            .as_deref()
            .and_then(|t| crate::outbox::kind_of(name, t))
            .is_some_and(|k| k == "question"),
        _ => false,
    }
}

/// The judge of one box's question envelopes over one pass, which counts the questions that wait
/// (the cap) once, inside the copy lock, and keeps the count as the pass takes more and ends some.
#[derive(Default)]
pub struct Judge {
    waiting: Option<usize>,
}

impl Judge {
    /// Judge one envelope of box `name`'s: a question, or a withdrawal of anything that is not
    /// another kind's, which is refused when it names nothing skein holds.
    pub fn judge(
        &mut self,
        name: &str,
        env: &crate::outbox::Envelope,
    ) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
        let n = self.waiting.get_or_insert_with(|| {
            copied_questions(name)
                .iter()
                .filter(|a| !decided(name, &a.id) && crate::outbox::ended(name, &a.id).is_none())
                .count()
        });
        judge(name, env, n)
    }
}

/// When the request an envelope of this box's asked has its final answer, or `None` while one may
/// still come: a question when the owner answered or dismissed it, or when the box withdrew or
/// replaced it; a withdrawal skein took, of a request of any kind, when it took it. A question
/// merely `received` is not settled. An envelope skein refused is settled by `crate::outbox`
/// itself.
pub fn settled(name: &str, env: &crate::outbox::Envelope) -> Option<String> {
    match env.kind.as_str() {
        "question" => decision(name, &env.id)
            .map(|d| d.decided)
            .or_else(|| crate::outbox::ended(name, &env.id).map(|e| e.at)),
        "withdraw" => env
            .withdraws
            .as_deref()
            .and_then(|t| crate::outbox::ended(name, t))
            .filter(|e| e.by == env.id)
            .map(|e| e.at),
        _ => None,
    }
}

/// **The judge of one envelope from a box's outbox**, under its copy lock: a question, or a
/// withdrawal of one. `waiting` is how many of the box's questions wait, kept as this pass takes
/// more and ends some.
fn judge(
    name: &str,
    env: &crate::outbox::Envelope,
    waiting: &mut usize,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::{Refusal, Take};
    if env.kind == "withdraw" {
        // Counted off only when it ends one still counted: not on a second look at its own end.
        let counted = env
            .withdraws
            .as_deref()
            .is_some_and(|t| crate::outbox::ended(name, t).is_none());
        let take = judge_withdrawal(name, env)?;
        if counted {
            *waiting = waiting.saturating_sub(1);
        }
        return Ok(take);
    }
    let ask = question_of(name, env)?;
    if decided(name, &ask.id) {
        return Ok(Take::New);
    }
    let refused = |why: String| Refusal {
        queue: "question".into(),
        why,
    };
    if let Some(old) = &env.supersedes {
        match standing(name, old) {
            Standing::Unknown | Standing::Refused => {
                return Err(refused(format!(
                    "it supersedes {old}, which is not a question skein has from you"
                )))
            }
            // A supersede holds the old one's slot, so it never adds to the limit (§4, flooding).
            Standing::Waiting => return Ok(Take::EndsWhatItNames),
            Standing::Ended(e) if e.state == "superseded" && e.by == ask.id => {
                return Ok(Take::EndsWhatItNames)
            }
            // Already decided or ended: this is a new question that asks again.
            Standing::Decided(..) | Standing::Ended(_) => {}
        }
    }
    if *waiting >= CAP {
        return Err(refused(format!(
            "you already have {CAP} questions waiting; ask again once one is answered or dismissed"
        )));
    }
    *waiting += 1;
    Ok(Take::New)
}

/// A withdrawal of one of the box's questions: taken while the question still waits, and refused
/// with what became of it otherwise (§4 of the design).
fn judge_withdrawal(
    name: &str,
    env: &crate::outbox::Envelope,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::{Refusal, Take};
    let target = env.withdraws.as_deref().unwrap_or_default();
    let refused = |why: String| {
        Err(Refusal {
            queue: "withdraw".into(),
            why,
        })
    };
    match standing(name, target) {
        Standing::Waiting => Ok(Take::EndsWhatItNames),
        Standing::Ended(e) if e.by == env.id => Ok(Take::EndsWhatItNames),
        Standing::Unknown => refused(format!("skein has no request {target} from you")),
        Standing::Refused => refused(format!(
            "request {target} was refused, so it never reached the owner"
        )),
        Standing::Decided(state, at) => refused(format!(
            "question {target} was already {}, before skein read your withdrawal",
            how_it_ended(&state, &at)
        )),
        Standing::Ended(e) if e.state == "superseded" => refused(format!(
            "question {target} was already replaced by {}; withdraw that one instead",
            e.by
        )),
        Standing::Ended(e) => refused(format!(
            "question {target} was already {}",
            how_it_ended(&e.state, &e.at)
        )),
    }
}

/// **Tell a box, once, that its rewrite of request `id` changes nothing** (SKEIN-1907).
///
/// skein reads an envelope once, and the copy is the request (§2.2 of the design), so a box that
/// writes the file again has changed nothing and must be told so, or it believes the owner sees its
/// new words. It is told by a note in its inbox, kind [`REWRITTEN_KIND`], and not by an answer:
/// the inbox holds one answer per request, so a refusal of the rewrite under the same id would
/// replace the request's own answer, and the box would lose `received` or the owner's words.
/// Marked told only once the note is written, so a note that could not be written is tried again
/// on the next pass.
pub fn tell_rewrite(box_name: &crate::util::Name, id: &str) {
    let said = crate::mailbox::send_message(box_name.as_str(), REWRITTEN_KIND, &rewrite_note(id))
        .and_then(|()| crate::outbox::told_rewrite(box_name, id));
    if let Err(e) = said {
        eprintln!("skein: {box_name} was not told its rewrite of {id} changes nothing: {e}");
    }
}

/// The kind of the note that tells a box its rewrite of a request changes nothing.
pub const REWRITTEN_KIND: &str = "rewritten";

/// The note's words.
pub fn rewrite_note(id: &str) -> String {
    format!(
        "request {id}: you wrote its file again after skein had read it, and skein reads a request \
         once, so the rewrite changes nothing. To change a question, ask again with \
         skein_ask_person and supersedes {id}; to take it back, use skein_withdraw {id}."
    )
}

/// [`copy_box`] for every box with an outbox, or a question still in its old drop-box. Each with how
/// many envelopes were new, or why it could not be read.
pub fn copy_every_box() -> Vec<(crate::util::Name, Result<usize, String>)> {
    asking_boxes()
        .into_iter()
        .map(|name| {
            let copied = copy_box(&name);
            (name, copied)
        })
        .collect()
}

/// Every box with an outbox, or with an old drop-box a running box may still file into.
pub fn asking_boxes() -> Vec<crate::util::Name> {
    let mut boxes = crate::outbox::outbox_boxes();
    boxes.extend(crate::outbox::box_dirs(std::path::Path::new(
        &requests_dir(),
    )));
    boxes.sort();
    boxes.dedup();
    boxes
}

/// **The one-time move of a box's questions from its old drop-box into its outbox** (SKEIN-1517).
///
/// A box that was running when the outbox arrived has the mounts it started with, so it can still
/// write only `asks/requests/<box>/`, and its tool writes there when its outbox is not writable.
/// Each question found there is written into the box's outbox as the envelope the tool would now
/// write, and the old file is removed, so the copy reads it like any other. Answered ones move too:
/// the owner's answer is kept on the host by id and still answers it. The `permission/` and `rule/`
/// directories beside them are carried by their own kinds (`permask::carry_old_prompts`,
/// `box_rules::carry_old_asks`).
pub fn carry_old_questions(box_name: &crate::util::Name) {
    let old = std::path::PathBuf::from(box_requests_dir(box_name.as_str()));
    let (read, _) = crate::boxfile::drop_box_dir(&old, crate::boxfile::DROP_BOX_CAP);
    for (file, text) in read {
        let stem = file.strip_suffix(".json").unwrap_or(&file).to_string();
        if let Some((id, bytes)) = envelope_of_old(&stem, &text) {
            if let Err(e) = crate::outbox::file_for(box_name, &id, &bytes) {
                eprintln!("skein: question {id} of {box_name} stays in its old queue: {e}");
                continue;
            }
        }
        let _ = std::fs::remove_file(old.join(&file));
    }
}

/// The envelope a question in the old drop-box's shape is, with the id it goes by: its own `id`
/// field, which is the id the old reader and the owner's answer used, or the file's name.
fn envelope_of_old(stem: &str, text: &str) -> Option<(String, Vec<u8>)> {
    let old: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text).ok()?;
    let id = old
        .get("id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| id_is_nameable(id))
        .unwrap_or(stem)
        .to_string();
    if !id_is_nameable(&id) {
        return None;
    }
    let mut body = serde_json::Map::new();
    for k in ["question", "options", "recommended", "item"] {
        if let Some(v) = old.get(k) {
            body.insert(k.into(), v.clone());
        }
    }
    let envelope = serde_json::json!({
        "schema": crate::outbox::SCHEMA,
        "id": id,
        "kind": "question",
        "at": old.get("asked").and_then(serde_json::Value::as_str).unwrap_or(""),
        "body": body,
    });
    Some((id, serde_json::to_vec(&envelope).ok()?))
}

// ───────────────────────────── the queue ─────────────────────────────

/// Parse a JSON array of asks. A value that is not an ask is dropped, not fatal.
pub fn parse_asks(json: &str) -> Vec<Ask> {
    asks_from(serde_json::from_str::<Vec<serde_json::Value>>(json).unwrap_or_default())
}

/// [`parse_asks`], over values already parsed.
fn asks_from(values: Vec<serde_json::Value>) -> Vec<Ask> {
    let mut out: Vec<Ask> = values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Ask>(v).ok())
        .filter(|a| !a.id.is_empty())
        .collect();
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    out
}

/// The questions the boxes have filed, each from skein's own copy of its envelope and stamped with
/// the box whose outbox it came from (`crate::outbox`, SKEIN-1517). Never the box's file: the copy
/// is what the cockpit draws, so a box that rewrites its file after skein read it changes nothing.
pub(crate) fn queued() -> Vec<Ask> {
    let mut out: Vec<Ask> = crate::outbox::copied_boxes()
        .iter()
        .flat_map(|name| copied_questions(name.as_str()))
        .collect();
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    out
}

/// Every question the cockpit shows, oldest first: the host's answers over the boxes' asks, and at
/// most [`CAP`] waiting per box. The outboxes are copied first, so a question filed since skein's
/// last pass is shown now rather than at the next one.
pub fn list(sandbox: &str) -> Result<Vec<Ask>, String> {
    crate::place::standing_in(sandbox)?;
    for (name, copied) in copy_every_box() {
        if let Err(e) = copied {
            eprintln!("skein: {name}'s outbox was not read: {e}");
        }
    }
    Ok(shown(queued()))
}

/// The asks as the cockpit is shown them: the host's answers over the boxes' asks, capped. Split
/// from [`list`] so the decision inbox (`queue::decisions`) can be tested against the same rule
/// without a sandbox.
pub(crate) fn shown(asked: Vec<Ask>) -> Vec<Ask> {
    capped(decided_over(asked))
}

/// The host's answer wins over the box's copy of it, question by question.
///
/// Separate and pure because it is the rule. What the host recorded replaces the three fields an
/// answer owns — the state, the answer and when — and an ask with no record is `waiting`, whatever
/// its file says: every byte of that file is the box's.
fn decided_over(asked: Vec<Ask>) -> Vec<Ask> {
    asked
        .into_iter()
        .filter(|a| a.problem().is_none())
        .map(|mut a| match decision(&a.box_name, &a.id) {
            Some(host) => {
                a.state = host.state;
                a.answer = host.answer;
                a.decided = host.decided;
                a.late = host.late;
                a
            }
            None => {
                let end = crate::outbox::ended(&a.box_name, &a.id);
                a.state = end.as_ref().map_or("waiting", |e| e.state.as_str()).into();
                a.answer = String::new();
                a.decided = end.as_ref().map(|e| e.at.clone()).unwrap_or_default();
                a.by = end.map(|e| e.by).unwrap_or_default();
                a.late = false;
                a
            }
        })
        .collect()
}

/// At most [`CAP`] waiting questions per box, the oldest. The tool refuses a sixth; this is what
/// holds for a box that writes the files itself. Answered and dismissed ones are not counted.
fn capped(asks: Vec<Ask>) -> Vec<Ask> {
    let mut waiting: std::collections::HashMap<String, usize> = Default::default();
    asks.into_iter()
        .filter(|a| {
            if a.state != "waiting" {
                return true;
            }
            let n = waiting.entry(a.box_name.clone()).or_default();
            *n += 1;
            *n <= CAP
        })
        .collect()
}

/// The recorded answer, keeping "nobody has answered" (`Ok(None)`) apart from "skein cannot read
/// the record" (`Err`) — the distinction [`answer`]'s guard turns on (SKEIN-418).
fn decision_or_why(box_name: &str, id: &str) -> Result<Option<Ask>, String> {
    let path = decision_path(box_name, id).ok_or_else(|| format!("unusable question id {id:?}"))?;
    crate::util::read_json_or_why::<Ask>(&path)
}

/// For the reader: an unreadable record reads as none, which shows the question again with its
/// buttons; pressing one is [`answer`], which refuses.
fn decision(box_name: &str, id: &str) -> Option<Ask> {
    decision_or_why(box_name, id).ok().flatten()
}

/// Answer or dismiss **the question the owner was looking at**, once.
///
/// `rendered` rather than an id, for `gitgate::decide`'s reason: the file is the box's and can
/// change between the render and the press. The box, the id and the offered labels come from what
/// the page drew. An answer is one of the offered labels or a line the owner typed, whether or not
/// the question offered any: the options are the box's suggestions, and the owner's own words are
/// always an answer (SKEIN-1466).
///
/// The record is written first and the inbox line second, so a lost line leaves the box reading
/// its question as waiting — the direction that is not a lie.
///
/// The line quotes the question the page drew, and says when it comes late (SKEIN-1634,
/// SKEIN-1566): when the turn or the session that asked has ended since
/// ([`crate::transcript::answered_late`]). When it asked, and from which session, are read from
/// skein's copy of the box's envelope: the box's word, and only ever the box's own lateness turns
/// on it. Only the words change: a late answer is delivered and recorded as any other, and one
/// whose lateness cannot be read is told as on time. A dismissal asks nothing of the box, so it is
/// never late.
pub fn answer(rendered: &Ask, reply: &Reply) -> Result<Ask, String> {
    if let Some(why) = rendered.problem() {
        return Err(format!("refusing to act on this question: {why}"));
    }
    let label = match reply {
        Reply::Answer(label) => {
            let label = label.trim();
            if label.is_empty() || label.contains('\n') || label.contains('\r') {
                return Err("an answer is one line of text".into());
            }
            if label.len() > MAX_BYTES {
                return Err(format!("an answer is at most {MAX_BYTES} bytes"));
            }
            Some(label.to_string())
        }
        Reply::Dismiss => None,
    };
    let path = decision_path(&rendered.box_name, &rendered.id).ok_or("unusable question id")?;
    let name = crate::util::Name::new(&rendered.box_name).ok_or("unusable box name")?;
    // The question as skein copied it, which is where when it was asked is read from, and any
    // withdrawal or replacement the box has filed since.
    if let Err(e) = copy_box(&name) {
        eprintln!("skein: {name}'s outbox was not read: {e}");
    }
    // Whether it still stands, and the record of what was decided, under the lock a withdrawal or
    // a replacement is copied under (§4 of the design): of the two, whichever is written first
    // wins, and the other reads it.
    crate::outbox::with_requests_lock(&name, || decide_locked(rendered, &label, &path))
}

/// For tests: run inside [`answer`]'s lock, after it has read that the question still stands and
/// before it writes the answer, where a withdrawal copied at the same moment would fall.
///
/// Cloned out of its own mutex before it runs, so two threads can be inside it at once.
#[cfg(test)]
pub(crate) static WHILE_DECIDING: std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>> =
    std::sync::Mutex::new(None);

/// Why a press on this question is refused because the box ended it: the sentence for a caller
/// that is not the cockpit, which says it in the owner's own time from [`stale`].
fn stale_why(box_name: &str, id: &str, end: &crate::outbox::Ended) -> String {
    match end.state.as_str() {
        "withdrawn" => format!(
            "{box_name} withdrew question {id} at {}. Nothing was sent.",
            crate::mailbox::stamp_of(&end.at)
        ),
        _ => format!(
            "{box_name} replaced question {id} with {} at {}. Nothing was sent.",
            end.by,
            crate::mailbox::stamp_of(&end.at)
        ),
    }
}

/// How the box ended question `id` without a decision, if it did: what a refused press was
/// refused for, which the route gives the cockpit as fields to say in the owner's own time.
pub fn stale(box_name: &str, id: &str) -> Option<crate::outbox::Ended> {
    crate::outbox::ended(box_name, id)
}

/// [`answer`], under the box's requests lock.
fn decide_locked(
    rendered: &Ask,
    label: &Option<String>,
    path: &std::path::Path,
) -> Result<Ask, String> {
    match decision_or_why(&rendered.box_name, &rendered.id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(answered_first(rendered)),
        Err(why) => {
            return Err(format!(
                "refusing to answer {} — skein cannot read the answer it may already have given \
                 ({why})",
                rendered.id
            ))
        }
    }
    if let Some(end) = crate::outbox::ended(&rendered.box_name, &rendered.id) {
        return Err(stale_why(&rendered.box_name, &rendered.id, &end));
    }
    #[cfg(test)]
    if let Some(hook) = WHILE_DECIDING.lock().unwrap().clone() {
        hook();
    }
    let mut done = rendered.clone();
    done.state = if label.is_some() {
        "answered"
    } else {
        "dismissed"
    }
    .into();
    done.answer = label.clone().unwrap_or_default();
    done.decided = chrono::Utc::now().to_rfc3339();
    let filed = question(&rendered.box_name, &rendered.id);
    done.asked = filed.as_ref().map(|a| a.asked.clone()).unwrap_or_default();
    done.session = filed.map(|a| a.session).unwrap_or_default();
    done.late = label.is_some()
        && crate::transcript::answered_late(&rendered.box_name, &done.asked, &done.session);
    let dir = path.parent().ok_or("no answers directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_vec_pretty(&done).map_err(|e| e.to_string())?;
    // The record and its answer under the box's inbox lock (`mailbox::with_inbox_lock`).
    crate::mailbox::with_inbox_lock(&rendered.box_name, || {
        // **The commit is the exclusive create** (SKEIN-1564): of two answers, the one whose record
        // lands first counts, and the other is told what it said. The read above refuses most
        // second answers early; this is what makes it impossible for both to count.
        if !crate::util::write_once(path, dir, &body)? {
            return Err(answered_first(rendered));
        }
        if let Err(e) = crate::mailbox::send_question_answer(
            &rendered.box_name,
            &rendered.id,
            &rendered.question,
            label.as_deref(),
            done.late,
            &done.decided,
        ) {
            eprintln!(
                "skein: the answer to question {} did not reach {}'s inbox: {e}",
                rendered.id, rendered.box_name
            );
        }
        Ok(())
    })?;
    Ok(done)
}

/// The refusal of an answer that came second: what the first said, and when.
fn answered_first(rendered: &Ask) -> String {
    first_answer(&rendered.box_name, &rendered.id)
        .unwrap_or_else(|| format!("question {} already has an answer", rendered.id))
}

/// What a second answer to question `id` is told (`mailbox::answered_first`): the owner's words
/// the first gave, quoted, or `dismissed`, and when.
pub fn first_answer(box_name: &str, id: &str) -> Option<String> {
    let d = decision(box_name, id)?;
    let said = match d.state.as_str() {
        "answered" => format!("\"{}\"", d.answer),
        other => other.to_string(),
    };
    Some(crate::mailbox::answered_first(
        box_name, "question", &said, &d.decided,
    ))
}

/// Every question in the fleet, for the cockpit. An unreachable sandbox reads as none, as the
/// other two queues do.
pub fn fleet_asks() -> Vec<Ask> {
    list(&crate::place::fleet_sandbox()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(box_name: &str, id: &str, asked: &str) -> Ask {
        Ask {
            id: id.into(),
            box_name: box_name.into(),
            question: "keep the table?".into(),
            options: vec!["Drop it".into(), "Keep it".into()],
            asked: asked.into(),
            ..Default::default()
        }
    }

    /// **A kind no judge reads is refused with a reason, never taken as a question** (SKEIN-1517).
    ///
    /// `inbox::copy_box` hands this judge every envelope no other kind reads. Since slice 8 every
    /// kind in `outbox::KINDS` has its own judge, so no envelope a box writes reaches here as
    /// anything but a question or a withdrawal; a kind added to `KINDS` before its judge would, and
    /// this is the line that keeps it from being asked of the owner. The envelope is made by hand,
    /// since `outbox::read_envelope` refuses a kind outside `KINDS` before any judge sees it.
    ///
    /// What would make it fail: `question_of` reading the body of an envelope whatever its kind.
    #[test]
    fn a_kind_no_judge_reads_is_refused_and_never_asked() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let poem = crate::outbox::Envelope {
            id: "q-0c000001".into(),
            kind: "poem".into(),
            at: "2026-12-15T10:00:00Z".into(),
            body: serde_json::json!({"question": "keep the table?"}),
            supersedes: None,
            withdraws: None,
            session: None,
        };
        assert_eq!(
            Judge::default().judge("web-main", &poem),
            Err(crate::outbox::Refusal::envelope(
                "skein does not read a poem from the outbox yet; ask for it with its own tool"
            ))
        );
    }

    /// **Only a tracker id's shape names an item** (SKEIN-1375): a box writes the field, and the
    /// server posts on what it names.
    ///
    /// What would make it fail: `tracker_item` accepting a lower-case key, a missing number, a
    /// trailing newline or text after the number (anything that is not an id the tracker reads).
    #[test]
    fn only_a_tracker_id_names_an_item() {
        for good in ["SKEIN-12", "A-1", "SYNC2-123456789"] {
            assert_eq!(tracker_item(good), Some(good), "{good}");
        }
        for bad in [
            "",
            "skein-12",
            "SKEIN-",
            "-12",
            "SKEIN-12\n",
            "SKEIN-12 and more",
            "SKEIN-12-3",
            "1SKEIN-12",
            "ABCDEFGHIJKLM-1",
            "SKEIN-1234567890",
        ] {
            assert_eq!(tracker_item(bad), None, "{bad:?}");
        }
    }

    /// **The comment on the item escapes the box's words and says when the owner took the box's
    /// recommendation.**
    ///
    /// What would make it fail: the question or the answer put in unescaped (a `<script>` survives),
    /// or the recommendation said for an answer that was not it.
    #[test]
    fn the_comment_on_an_item_escapes_the_boxs_words() {
        let mut done = ask("web-main", "q-00000001", "2026-09-24T10:00:00Z");
        done.question = "drop <script>x</script> & go?".into();
        done.recommended = "Keep it".into();
        done.answer = "Keep it".into();
        let html = item_comment(&done);
        assert!(!html.contains("<script>"), "{html}");
        assert!(
            html.contains("drop &lt;script&gt;x&lt;/script&gt; &amp; go?"),
            "{html}"
        );
        assert!(
            html.contains("<strong>Keep it</strong> (the box's recommendation)"),
            "{html}"
        );
        done.answer = "Drop it".into();
        assert!(
            !item_comment(&done).contains("recommendation"),
            "{}",
            item_comment(&done)
        );
    }

    /// **A box's own `state` and `answer` are never the answer**, and the host's record is.
    ///
    /// What would make it fail: `decided_over` keeping the file's `state` or `answer` for a
    /// question with no record (the `None` arm), or reading the record from anywhere but
    /// [`decision_path`].
    #[test]
    fn only_the_hosts_record_answers_a_question() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));

        let mut forged = ask("web-main", "q-00000001", "2026-09-24T10:00:00Z");
        forged.state = "answered".into();
        forged.answer = "Drop it".into();
        let real = ask("web-main", "q-00000002", "2026-09-24T10:01:00Z");
        answer(&real, &Reply::Answer("Keep it".into())).expect("answered");

        let shown = decided_over(vec![forged, real]);
        assert_eq!(
            (shown[0].state.as_str(), shown[0].answer.as_str()),
            ("waiting", ""),
            "a box's own file answered its question: {shown:?}"
        );
        assert_eq!(
            (shown[1].state.as_str(), shown[1].answer.as_str()),
            ("answered", "Keep it"),
            "{shown:?}"
        );
    }

    /// **At most [`CAP`] waiting per box are shown**, the oldest, and answered ones do not count.
    ///
    /// What would make it fail: `capped` not applied in `list`, counting across boxes, or counting
    /// answered questions against the cap.
    #[test]
    fn a_box_that_goes_round_the_tool_still_gets_five_waiting() {
        let mut asks: Vec<Ask> = (0..8)
            .map(|i| {
                let mut a = ask(
                    "web-main",
                    &format!("q-{i}"),
                    &format!("2026-09-24T10:0{i}:00Z"),
                );
                a.state = if i == 0 { "answered" } else { "waiting" }.into();
                a
            })
            .collect();
        let mut other = ask("other-main", "q-x", "2026-09-24T10:09:00Z");
        other.state = "waiting".into();
        asks.push(other);
        let ids: Vec<String> = capped(asks).into_iter().map(|a| a.id).collect();
        assert_eq!(
            ids,
            ["q-0", "q-1", "q-2", "q-3", "q-4", "q-5", "q-x"],
            "not the answered one, the five oldest waiting, and the other box's"
        );
    }

    /// **An answer is recorded once, delivered to the asking box quoting its question, and a
    /// dismissal is an answer too.**
    ///
    /// What would make it fail: `answer` not calling `send_question_answer`, or with another body
    /// (the question not quoted); a second answer allowed.
    #[test]
    fn an_answer_reaches_the_box_once_in_the_approved_words() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();

        let a = ask("web-main", "q-7f3a0000", "2026-09-24T10:00:00Z");
        answer(&a, &Reply::Answer("Keep it".into())).expect("answered");
        assert!(answer(&a, &Reply::Dismiss).is_err(), "answered twice");

        let b = ask("web-main", "q-81c20000", "2026-09-24T10:00:00Z");
        answer(&b, &Reply::Dismiss).expect("dismissed");

        let mut bodies: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
            .unwrap()
            .flatten()
            .map(|e| {
                let m: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
                assert_eq!(m["kind"], "answer");
                crate::mailbox::told(&m)
            })
            .collect();
        bodies.sort();
        assert_eq!(
            bodies,
            [
                "question q-7f3a0000 \"keep the table?\", answered \"Keep it\"",
                "question q-81c20000 \"keep the table?\" was dismissed without an answer"
            ]
        );
    }

    /// **Two answers sent at once: exactly one counts, and the other is told what the first said**
    /// (SKEIN-1564).
    ///
    /// Two threads answer one question together. Each is held where a press has read that nobody
    /// has answered and has not yet written ([`WHILE_DECIDING`]), until the other is there too or
    /// a moment has passed: so if both can be past the read at once, both are.
    ///
    /// What would make it fail: the commit put back as a read followed by a rename that replaces
    /// (`util::write_atomic`) with nothing else ordering the two: both read "nobody", both write,
    /// both are told they were recorded, and the box is sent two answers. Or the second refused
    /// with anything but the first's words.
    #[test]
    fn two_answers_sent_at_once_one_counts_and_the_other_is_told_the_first() {
        use std::sync::{Arc, Condvar, Mutex};
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();

        let there = Arc::new((Mutex::new(0usize), Condvar::new()));
        let held = there.clone();
        *WHILE_DECIDING.lock().unwrap() = Some(std::sync::Arc::new(move || {
            let (n, arrived) = &*held;
            let mut n = n.lock().unwrap();
            *n += 1;
            arrived.notify_all();
            let _ = arrived
                .wait_timeout_while(n, std::time::Duration::from_secs(1), |n| *n < 2)
                .unwrap();
        }));
        let a = ask("web-main", "q-3ace0000", "2026-12-15T10:00:00Z");
        let sent: Vec<_> = ["Drop it", "Keep it"]
            .into_iter()
            .map(|label| {
                let a = a.clone();
                std::thread::spawn(move || (label, answer(&a, &Reply::Answer(label.into()))))
            })
            .collect();
        let said: Vec<_> = sent.into_iter().map(|t| t.join().unwrap()).collect();
        *WHILE_DECIDING.lock().unwrap() = None;

        let counted: Vec<&str> = said
            .iter()
            .filter(|(_, r)| r.is_ok())
            .map(|(l, _)| *l)
            .collect();
        assert_eq!(counted.len(), 1, "both answers counted: {said:?}");
        let first = counted[0];
        let refused = said
            .iter()
            .find_map(|(_, r)| r.as_ref().err())
            .expect("one was refused");
        assert!(
            refused.starts_with("web-main's question was already answered, at ")
                && refused.ends_with(&format!(
                    ": \"{first}\". Yours came second, so it changed nothing."
                )),
            "{refused}"
        );
        assert_eq!(
            decision("web-main", "q-3ace0000").map(|d| d.answer),
            Some(first.to_string())
        );
        let sent_to_box = std::fs::read_dir(home.join("boxes/web-main/inbox"))
            .unwrap()
            .count();
        assert_eq!(sent_to_box, 1, "the box was sent {sent_to_box} answers");
    }

    /// **The owner's own words answer a question that offered options**, and an answer is still
    /// one line of at most [`MAX_BYTES`] (SKEIN-1466).
    ///
    /// What would make it fail: `answer` refusing a label the question did not offer again, which
    /// it did until SKEIN-1466; or the one-line, empty or [`MAX_BYTES`] checks dropped, so that a
    /// refused reply below is recorded and the second answer is refused as already given.
    #[test]
    fn the_owners_own_words_answer_a_question_that_offered_options() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();

        let a = ask("web-main", "q-5e110000", "2026-09-24T10:00:00Z");
        for refused in [
            String::new(),
            "   ".into(),
            "Keep it\nfor now".into(),
            "Keep it\rfor now".into(),
            "x".repeat(MAX_BYTES + 1),
        ] {
            assert!(
                answer(&a, &Reply::Answer(refused.clone())).is_err(),
                "an answer of {} bytes, {:?}…, was taken",
                refused.len(),
                refused.chars().take(12).collect::<String>()
            );
        }
        let done = answer(&a, &Reply::Answer("  Archive it instead ".into())).expect("answered");
        assert_eq!(
            (done.state.as_str(), done.answer.as_str()),
            ("answered", "Archive it instead")
        );

        let bodies: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
            .unwrap()
            .flatten()
            .map(|e| {
                let m: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
                crate::mailbox::told(&m)
            })
            .collect();
        assert_eq!(
            bodies,
            ["question q-5e110000 \"keep the table?\", answered \"Archive it instead\""]
        );
    }

    /// **An answer to a box that has started another turn since it asked says so, and is still
    /// delivered and recorded as an answer**; one to a box still in the turn that asked does not,
    /// and a dismissal never does (SKEIN-1634).
    ///
    /// What would make it fail: `answer` not reading when the box asked from its file (no time,
    /// so never late), not asking `transcript::moved_on_since`, or marking a dismissal; `late` not
    /// recorded on the host's answer or not kept by `decided_over`; a late answer withheld.
    #[test]
    fn an_answer_to_a_box_that_has_moved_on_is_marked_late_and_still_delivered() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        crate::place::record_place(
            "web-main",
            &crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                tree: "/boxes/web-main/tree".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let inbox = home.join("boxes/web-main/inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        let slug = home.join("boxes/web-main/claude-projects/-boxes-web-main-tree");
        std::fs::create_dir_all(&slug).unwrap();
        let line = |ts: &str, prompt: &str| {
            serde_json::json!({"type": "user", "timestamp": ts, "promptId": prompt,
                "message": {"content": "go on"}})
            .to_string()
        };
        // Asked in turn p-1 at 10:00; turn p-2 began at 10:05.
        std::fs::write(
            slug.join("s.jsonl"),
            [
                line("2026-09-24T09:59:00Z", "p-1"),
                line("2026-09-24T10:05:00Z", "p-2"),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        let drop = std::path::PathBuf::from(box_requests_dir("web-main"));
        std::fs::create_dir_all(&drop).unwrap();
        let filed = |id: &str, asked: &str| {
            let a = ask("web-main", id, asked);
            std::fs::write(
                drop.join(format!("{id}.json")),
                serde_json::to_string(&a).unwrap(),
            )
            .unwrap();
            Ask {
                asked: String::new(),
                ..a
            }
        };
        let before = filed("q-00000001", "2026-09-24T10:00:00Z");
        let after = filed("q-00000002", "2026-09-24T10:06:00Z");
        let dismissed = filed("q-00000003", "2026-09-24T10:00:00Z");

        let late = answer(&before, &Reply::Answer("Keep it".into())).expect("answered");
        let on_time = answer(&after, &Reply::Answer("Drop it".into())).expect("answered");
        let gone = answer(&dismissed, &Reply::Dismiss).expect("dismissed");
        assert_eq!((late.late, on_time.late, gone.late), (true, false, false));
        assert_eq!(
            late.asked, "2026-09-24T10:00:00Z",
            "the asked time is the box's file's"
        );

        let mut bodies: Vec<String> = std::fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            .map(|e| {
                let m: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
                crate::mailbox::told(&m)
            })
            .collect();
        bodies.sort();
        assert_eq!(
            bodies,
            [
                "question q-00000001 \"keep the table?\", answered late, after the turn or session that asked it had ended: \"Keep it\"",
                "question q-00000002 \"keep the table?\", answered \"Drop it\"",
                "question q-00000003 \"keep the table?\" was dismissed without an answer",
            ]
        );
        let shown = decided_over(vec![
            ask("web-main", "q-00000001", "2026-09-24T10:00:00Z"),
            ask("web-main", "q-00000002", "2026-09-24T10:06:00Z"),
        ]);
        assert_eq!((shown[0].late, shown[1].late), (true, false), "{shown:?}");
    }
}
