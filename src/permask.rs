//! A Claude Code permission prompt, carried out of a box and answered from the Inbox (SKEIN-1592).
//!
//! The engine runs its `PermissionRequest` hooks beside the permission dialog, not before it, and
//! takes whichever answers first (read in the engine, SKEIN-1585). skein's plugin
//! (`src/plugin/hooks/permask.ts`) hooks it: it files the ask, and waits for the owner's answer
//! while the dialog stays open in the terminal. This module is the other half: the asks the cockpit
//! offers, and the answer route's writer.
//!
//! * **The ask is the box's, and its directory says which box.** The plugin files a `permission`
//!   envelope, `<fleet root>/.skein/outbox/<box>/<id>.json`, in the outbox the launcher binds
//!   read-write into that box alone (`crate::outbox`, SKEIN-1517, slice 5 of
//!   `docs/designs/one-outbox.md`), so the box is the directory, never the file's own word. skein
//!   copies it once and offers the copy. Every other byte is the box's: the tool, the input and the
//!   rules are shown escaped, as what the box says it is asking.
//! * **Settled by a withdrawal, never by a deletion.** When the call returns or the turn ends with
//!   the prompt unanswered here, the plugin files a `withdraw` naming it, which takes the card out
//!   of the Inbox; a deleted file looks exactly like one lost by accident, and skein's copy is the
//!   prompt anyway. The withdrawal and the owner's answer are written under one lock
//!   (`outbox::with_requests_lock`), so the first of them wins and the other is refused.
//! * **Offered only while the session that filed it is beating.** An ask is shown only when the
//!   box's engine signal is fresh and names the session the ask names, so a dead session's ask,
//!   which nothing would read the answer to, is not offered.
//! * **The answer is the host's, where no box writes.** [`answer_path`] is under the box's state
//!   directory, which is bound read-only into the box (`mailbox::owner_inbox`'s reason), and the
//!   plugin waits on it there. It is also the record: an ask is answered once, and the box's inbox
//!   is told it as well, `received`, `granted`, `denied`, `answered` or `withdrawn`
//!   ([`recorded_answers`]).
//! * **The answer names what the owner was shown.** It echoes the tool, input and rules the page
//!   drew, and is refused unless they are what skein's copy says; the plugin then applies it only
//!   when they are what the engine is asking about. So an ask the agent rewrote in its own
//!   outbox, before or after the owner looked, never answers the call that is waiting.
//! * **The agent's own question dialog is a prompt too** (SKEIN-1369). The engine draws an
//!   `AskUserQuestion` call as a dialog only the person answers, and the plugin carries it out the
//!   same way (`src/plugin/hooks/dialog.ts`), as a `permission` envelope whose tool is
//!   [`QUESTION_TOOL`]. It is answered with [`Decision::Answer`] and the words chosen for each
//!   question, or dismissed with [`Decision::Deny`]; it is never "allowed", since allowing a
//!   question answers nothing. Each answer must name one of the questions the ask holds
//!   ([`check_answers`]), and the plugin checks the same again before the agent reads it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The shape tag of a prompt. A prompt read from an envelope is of this shape by its kind, and one
/// of another shape is refused.
pub const SHAPE: &str = "permask-1";

/// The kind of the envelope a permission prompt is filed as (`crate::outbox`).
pub const KIND: &str = "permission";

/// A permission prompt the plugin filed in the box's outbox (`crate::permask`, SKEIN-1517
/// slice 5): `granted` for the owner's allow, once or always, and `withdrawn` when the box
/// settled it first, in the terminal or by the call ending. The agent's own question dialog is
/// filed the same way and reads `answered` once the owner answered it (SKEIN-1369).
pub static QUEUE: crate::mailbox::Queue = crate::mailbox::Queue {
    name: KIND,
    states: &[
        "received",
        "granted",
        "denied",
        "answered",
        "withdrawn",
        "refused",
    ],
    sentence,
};

fn sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::reason;
    let id = &a.request;
    match a.state.as_str() {
        "received" => format!(
            "permission prompt {id}, received: the owner can answer it from the Inbox while the \
             dialog stays open"
        ),
        "granted" => format!("permission prompt {id}, allowed by the owner from the Inbox"),
        "denied" => format!("permission prompt {id}, denied by the owner from the Inbox"),
        "answered" => format!("question dialog {id}, answered by the owner from the Inbox"),
        "withdrawn" => format!(
            "permission prompt {id}, withdrawn: it was settled here before the owner answered it"
        ),
        _ => format!("permission prompt {id}, refused: {}", reason(a)),
    }
}

/// The tool whose dialog is the agent's own question to its person: its ask is answered with
/// words, not allowed (SKEIN-1369).
pub const QUESTION_TOOL: &str = "AskUserQuestion";

/// The tool whose dialog asks the person to approve the agent's plan (SKEIN-2028): approved, which
/// lets the agent leave plan mode and act on it, or sent back, with the owner's words for the agent.
pub const PLAN_TOOL: &str = "ExitPlanMode";

/// The longest answer to one question skein records, in characters: a paragraph typed under the
/// dialog's "Other", not a document.
pub const ANSWER_MAX: usize = 4000;

/// How many asks one box may have offered at once, the oldest: `asks::CAP`'s reason. The engine
/// opens one dialog at a time, so a real box has one, or a few from parallel calls.
pub const CAP: usize = 5;

/// A permission prompt, as the Inbox is shown it and as its answer echoes it back.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    /// The call's own `tool_use_id`, or one the plugin made: the file's name.
    #[serde(default)]
    pub id: String,
    /// The box that asked: the directory the file was found in, never the file's own field.
    #[serde(default, rename = "box")]
    pub box_name: String,
    #[serde(default)]
    pub tool: String,
    /// The tool's input, as the engine asked about it. The box's words.
    #[serde(default)]
    pub input: Value,
    /// The rules the engine offered to save with an allow, as `permission_suggestions` holds them.
    /// "Always allow" saves exactly these, and only when there are some.
    #[serde(default)]
    pub rules: Vec<Value>,
    /// The subagent whose call it is; empty for the main conversation.
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub asked: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub shape: String,
}

/// What the owner said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    /// Run it, this once.
    Allow,
    /// Run it, and save the rules the engine offered.
    Always,
    /// Do not run it. For a question, dismiss it unanswered.
    Deny,
    /// A question's answer: the words chosen for each of its questions, carried in
    /// [`Answer::answers`]. Only a [`QUESTION_TOOL`] ask takes it.
    Answer,
}

impl Decision {
    /// The decision in the words a record and a refusal use: "allowed once", "denied", ...
    pub fn said(self) -> &'static str {
        match self {
            Decision::Allow => "allowed once",
            Decision::Always => "always allowed",
            Decision::Deny => "denied",
            Decision::Answer => "answered",
        }
    }
}

/// One question of a [`QUESTION_TOOL`] ask, as the box wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub options: Vec<String>,
    pub multi: bool,
}

/// The answer as the plugin reads it, at [`answer_path`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    #[serde(rename = "box")]
    pub box_name: String,
    pub tool: String,
    pub input: Value,
    pub rules: Vec<Value>,
    pub decision: Decision,
    /// For [`Decision::Answer`]: each question's text, and the answer to it. Empty otherwise.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, String>,
    /// For a [`PLAN_TOOL`] ask sent back ([`Decision::Deny`]): the owner's words to the agent, which
    /// may be empty. Empty for every other ask.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    pub decided: String,
}

impl Prompt {
    /// Why this ask must not be offered or answered, or `None`.
    pub fn problem(&self) -> Option<String> {
        if self.shape != SHAPE {
            return Some(format!(
                "a shape this build does not read ({:?})",
                self.shape
            ));
        }
        if !id_is_nameable(&self.id) {
            return Some(format!("unusable ask id {:?}", self.id));
        }
        if !crate::util::valid_name(&self.box_name) {
            return Some(format!("unusable box name {:?}", self.box_name));
        }
        if self.tool.trim().is_empty() || self.tool.len() > 256 {
            return Some("no tool, or a tool name over 256 bytes".into());
        }
        None
    }

    /// Whether this ask is the agent's own question dialog rather than a tool to allow.
    pub fn is_question(&self) -> bool {
        self.tool == QUESTION_TOOL
    }

    /// Whether this ask is the agent's plan, put to its person for approval.
    pub fn is_plan(&self) -> bool {
        self.tool == PLAN_TOOL
    }

    /// The plan a [`PLAN_TOOL`] ask holds, as the engine gave it (`input.plan`), or empty.
    pub fn plan(&self) -> String {
        match self.is_plan() {
            true => self
                .input
                .get("plan")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            false => String::new(),
        }
    }

    /// The questions a [`QUESTION_TOOL`] ask holds, as its input spells them; none for any other
    /// tool. A question with no text is left out: nothing could answer it.
    pub fn questions(&self) -> Vec<Question> {
        if !self.is_question() {
            return Vec::new();
        }
        let text = |v: &Value, k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        self.input
            .get("questions")
            .and_then(Value::as_array)
            .map(|qs| {
                qs.iter()
                    .map(|q| Question {
                        question: text(q, "question"),
                        header: text(q, "header"),
                        options: q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|os| {
                                os.iter()
                                    .map(|o| text(o, "label"))
                                    .filter(|l| !l.is_empty())
                                    .collect()
                            })
                            .unwrap_or_default(),
                        multi: q
                            .get("multiSelect")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                    .filter(|q| !q.question.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// One line saying what is asked: the tool and the part of its input a person decides on, or
    /// for a question, the question.
    pub fn headline(&self) -> String {
        if self.is_plan() {
            let plan = self.plan();
            // A plan's first line is usually its title, written as a markdown heading.
            let title = plan
                .lines()
                .map(|l| l.trim().trim_start_matches('#').trim())
                .find(|l| !l.is_empty())
                .unwrap_or_default()
                .to_string();
            return match title.is_empty() {
                true => "its plan (the plan is in its terminal)".into(),
                false => format!("its plan: {}", clip(&title, 200)),
            };
        }
        if self.is_question() {
            let qs = self.questions();
            let first = qs
                .first()
                .map(|q| q.question.lines().next().unwrap_or_default().to_string());
            return match (first, qs.len()) {
                (None, _) => "a question with nothing in it".into(),
                (Some(q), 1) => clip(&q, 200),
                (Some(q), n) => format!("{} (and {} more)", clip(&q, 200), n - 1),
            };
        }
        let field = |k: &str| {
            self.input
                .get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let what = LEADS
            .iter()
            .find_map(|k| field(k))
            .unwrap_or_else(|| match &self.input {
                Value::Object(m) if m.is_empty() => String::new(),
                Value::Null => String::new(),
                other => other.to_string(),
            });
        // What the line leaves out is counted, so it is never taken for all that is asked. The
        // agent's description is no part of what is done.
        let lines = what.lines().count().saturating_sub(1);
        let fields = match (&self.input, LEADS.iter().any(|k| field(k).is_some())) {
            (Value::Object(m), true) => m.keys().filter(|k| *k != "description").count() - 1,
            _ => 0,
        };
        let many = |n: usize, what: &str| match n {
            0 => None,
            1 => Some(format!("1 more {what}")),
            n => Some(format!("{n} more {what}s")),
        };
        let more: Vec<String> = [many(lines, "line"), many(fields, "field")]
            .into_iter()
            .flatten()
            .collect();
        let more = match more.is_empty() {
            true => String::new(),
            false => format!(" (and {})", more.join(", ")),
        };
        let what = clip(what.lines().next().unwrap_or_default(), 200);
        match what.is_empty() {
            true => format!("{}{more}", self.tool),
            false => format!("{}: {what}{more}", self.tool),
        }
    }

    /// The rules "always allow" would save, each as settings spell one (`Bash(git push:*)`), or
    /// as what it does for a suggestion that is not a rule, and how far it reaches ([`reach`]).
    pub fn rule_lines(&self) -> Vec<String> {
        self.rules.iter().flat_map(rule_line).collect()
    }
}

/// The fields of an input that say most of what a tool does, the first of them there leading the
/// headline. `inboxPermission` (cockpit/src/inbox.mjs) leads its panel with the same.
const LEADS: [&str; 5] = ["command", "file_path", "url", "path", "pattern"];

/// How far a saved change reaches: the settings the engine keeps it in, as `destination` names them.
fn reach(update: &Value) -> String {
    match update.get("destination").and_then(Value::as_str) {
        Some("session") => "for this session only".into(),
        Some("localSettings") => {
            "for every session in this box's checkout, in .claude/settings.local.json".into()
        }
        Some("projectSettings") => {
            "for everyone who works in this repo once it is committed, in .claude/settings.json"
                .into()
        }
        Some("userSettings") => "for every session in this box, in ~/.claude/settings.json".into(),
        Some(other) => format!("in a place skein does not know ({other})"),
        None => "in a place it does not name".into(),
    }
}

fn rule_line(update: &Value) -> Vec<String> {
    rule_words(update)
        .into_iter()
        .map(|line| format!("{line}, {}", reach(update)))
        .collect()
}

fn rule_words(update: &Value) -> Vec<String> {
    let s = |k: &str| update.get(k).and_then(Value::as_str).unwrap_or_default();
    match s("type") {
        "addRules" | "replaceRules" => update
            .get("rules")
            .and_then(Value::as_array)
            .map(|rules| {
                rules
                    .iter()
                    .map(|r| {
                        let tool = r.get("toolName").and_then(Value::as_str).unwrap_or("?");
                        match r.get("ruleContent").and_then(Value::as_str) {
                            Some(c) => format!("{} {tool}({c})", s("behavior")),
                            None => format!("{} {tool}", s("behavior")),
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|lines| !lines.is_empty())
            .unwrap_or_else(|| vec![format!("{} with no rule in it", s("type"))]),
        "addDirectories" => vec![format!(
            "add directories {}",
            update
                .get("directories")
                .and_then(Value::as_array)
                .map(|d| d
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default()
        )],
        "setMode" => vec![format!("switch the permission mode to {}", s("mode"))],
        other => vec![format!("{other} (a change skein does not spell)")],
    }
}

fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_string(),
    }
}

/// An ask id: a filename and a path component. The plugin writes a `toolu_…` call id or `p-` and
/// twelve hex digits.
fn id_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
}

// ───────────────────────────── where things live ─────────────────────────────

/// Where the owner's answer to one ask goes: under the box's state directory, read-only inside the
/// box, one file per ask. The plugin reads it at `$SKEIN_STATE/permission/<id>.json`.
pub fn answer_path(box_name: &str, id: &str) -> Option<std::path::PathBuf> {
    let name = crate::util::Name::new(box_name).filter(|_| id_is_nameable(id))?;
    Some(
        crate::state::boxes::permission(&crate::config::skein_home(), name.as_str())
            .join(format!("{id}.json")),
    )
}

/// The owner's answer to prompt `id` of this box, when there is one.
fn answered(box_name: &str, id: &str) -> Option<Answer> {
    let bytes = std::fs::read(answer_path(box_name, id)?).ok()?;
    serde_json::from_slice(&bytes).ok()
}

// ───────────────────────────── the outbox ─────────────────────────────

/// What a `permission` envelope's body holds: the prompt, less what the envelope says itself.
#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    session: String,
    tool: String,
    #[serde(default)]
    input: Value,
    #[serde(default)]
    rules: Vec<Value>,
    #[serde(default)]
    agent: String,
}

/// The prompt a box's `permission` envelope asks, or why skein will not offer it.
pub fn prompt_of(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<Prompt, crate::outbox::Refusal> {
    let refused = |why: String| crate::outbox::Refusal {
        queue: KIND.into(),
        why,
    };
    if env.kind != KIND {
        return Err(refused(format!(
            "a {} is not a permission prompt",
            env.kind
        )));
    }
    if env.supersedes.is_some() {
        return Err(refused(
            "a permission prompt supersedes nothing: the engine asks about each call once".into(),
        ));
    }
    let body: Body = serde_json::from_value(env.body.clone())
        .map_err(|e| refused(format!("its body is not a permission prompt ({e})")))?;
    let p = Prompt {
        id: env.id.clone(),
        box_name: box_name.to_string(),
        tool: body.tool,
        input: body.input,
        rules: body.rules,
        agent: body.agent,
        asked: env.at.clone(),
        session: body.session,
        shape: SHAPE.into(),
    };
    match p.problem() {
        Some(why) => Err(refused(why)),
        None => Ok(p),
    }
}

/// **The judge of a permission envelope, or of a withdrawal of one** (SKEIN-1517, slice 5).
///
/// A prompt is taken when it reads as one. A withdrawal is how the plugin settles a prompt the
/// owner did not answer here (§4 of `docs/designs/one-outbox.md`): taken while the prompt still waits, and refused,
/// naming the answer, once the owner has answered it.
///
/// **That refusal is told in the `permission` queue, not `withdraw`** (SKEIN-1912). It comes only
/// when the owner answered in the Inbox while the call was settled another way, by the person in
/// the terminal or by the turn ending, so the call is already over and the refusal asks nothing of
/// the agent. Told as a refused withdrawal, `wake.ts` woke an idle agent with it and `mailbox.sh`
/// handed it over as mail; neither tells a `permission` answer, so the agent hears of the prompt
/// only from the call itself.
pub fn judge(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::{Refusal, Take};
    if env.kind != crate::outbox::WITHDRAW {
        return prompt_of(box_name, env).map(|_| Take::New);
    }
    let target = env.withdraws.as_deref().unwrap_or_default();
    let refused = |why: String| {
        Err(Refusal {
            queue: crate::outbox::WITHDRAW.into(),
            why,
        })
    };
    if let Some(a) = answered(box_name, target) {
        return Err(Refusal {
            queue: KIND.into(),
            why: format!(
                "it withdraws permission prompt {target}, which was already {} from the Inbox at \
                 {}, before skein read the withdrawal; that answer stands",
                a.decision.said(),
                crate::mailbox::stamp_of(&a.decided)
            ),
        });
    }
    match crate::outbox::ended(box_name, target) {
        Some(e) if e.by != env.id => refused(format!(
            "permission prompt {target} was already withdrawn by {} at {}",
            e.by,
            crate::mailbox::stamp_of(&e.at)
        )),
        _ => Ok(Take::EndsWhatItNames),
    }
}

/// When a permission envelope's prompt has its final answer: when the owner answered it, or when
/// the box withdrew it. `None` while it may still be answered.
pub fn settled(box_name: &str, env: &crate::outbox::Envelope) -> Option<String> {
    (env.kind == KIND).then_some(())?;
    answered(box_name, &env.id)
        .map(|a| a.decided)
        .or_else(|| crate::outbox::ended(box_name, &env.id).map(|e| e.at))
}

/// The answer this box's inbox should hold for each permission prompt skein copied from it, each
/// with when (SKEIN-1517, slice 5): `granted`, `denied` or, for a question, `answered` once the
/// owner answered it, `withdrawn`
/// once the box settled it, and `received` until then. The owner's answer is still written where
/// the plugin waits on it ([`answer_path`]); this is the same answer, told where every other one is.
pub fn recorded_answers(box_name: &crate::util::Name) -> Vec<(crate::mailbox::Answers, String)> {
    let name = box_name.as_str();
    crate::outbox::copied(name)
        .into_iter()
        .filter(|c| prompt_of(name, &c.envelope).is_ok())
        .map(|c| {
            let id = c.envelope.id;
            let (fields, at) = match (answered(name, &id), crate::outbox::ended(name, &id)) {
                (Some(a), _) => (
                    crate::mailbox::answers_to(
                        KIND,
                        &id,
                        match a.decision {
                            Decision::Deny => "denied",
                            Decision::Answer => "answered",
                            _ => "granted",
                        },
                    ),
                    a.decided,
                ),
                (None, Some(e)) => (
                    crate::mailbox::Answers {
                        by: Some(e.by),
                        ..crate::mailbox::answers_to(KIND, &id, "withdrawn")
                    },
                    e.at,
                ),
                (None, None) => (crate::mailbox::answers_to(KIND, &id, "received"), c.copied),
            };
            (fields, crate::mailbox::stamp_of(&at))
        })
        .collect()
}

/// Copy what is new in every outbox, permission prompts and their withdrawals alone. Every other envelope is left for the pass
/// that judges every kind (`inbox::copy_box`); this one is for the Inbox, which a person at a
/// waiting dialog wants current. Each box whose outbox could not be copied, with why: what it filed
/// since the last pass is not in skein's copies, so it is not offered (SKEIN-1941).
pub fn copy_every_box() -> Vec<(String, String)> {
    crate::outbox::filing_boxes()
        .into_iter()
        .filter_map(|name| {
            copy_box(&name)
                .err()
                .map(|e| (name.as_str().to_string(), e))
        })
        .collect()
}

fn copy_box(name: &crate::util::Name) -> Result<usize, String> {
    let n = name.as_str();
    crate::outbox::copy_kind(name, KIND, |env| judge(n, env)).map(|p| p.copied)
}

/// The id of the withdrawal that settles prompt `id`: `x-` and the id, cut to an id's 64
/// characters. The plugin's `withdrawalOf` spells it the same, so a prompt is settled once.
pub fn withdrawal_of(id: &str) -> String {
    format!("x-{id}").chars().take(64).collect()
}

/// Every prompt skein copied from this box that it took and the box has not withdrawn.
fn prompts_of(box_name: &str) -> Vec<Prompt> {
    crate::outbox::copied(box_name)
        .into_iter()
        .filter(|c| crate::outbox::ended(box_name, &c.envelope.id).is_none())
        .filter_map(|c| prompt_of(box_name, &c.envelope).ok())
        .collect()
}

/// Every prompt filed, from skein's copies, each stamped with the box whose outbox it came from.
fn filed() -> Vec<Prompt> {
    crate::outbox::copied_boxes()
        .iter()
        .flat_map(|name| prompts_of(name.as_str()))
        .collect()
}

// ───────────────────────────── the queue ─────────────────────────────

/// The asks the Inbox offers: well formed, not yet answered or withdrawn, filed by the session the
/// box's engine says is beating, at most [`CAP`] per box, oldest first.
pub fn offered(filed: Vec<Prompt>, beating: impl Fn(&str) -> Option<String>) -> Vec<Prompt> {
    let mut out: Vec<Prompt> = filed
        .into_iter()
        .filter(|p| p.problem().is_none())
        .filter(|p| beating(&p.box_name).is_some_and(|s| !s.is_empty() && s == p.session))
        .filter(|p| answer_path(&p.box_name, &p.id).is_some_and(|path| !path.exists()))
        .collect();
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    let mut per: std::collections::HashMap<String, usize> = Default::default();
    out.retain(|p| {
        let n = per.entry(p.box_name.clone()).or_default();
        *n += 1;
        *n <= CAP
    });
    out
}

/// The session a box's engine says is beating, or `None` when it is not beating.
fn beating(box_name: &str) -> Option<String> {
    match crate::signals::Reports::read(box_name).engine {
        crate::signals::EngineRead::Fresh(sig) => Some(sig.session),
        _ => None,
    }
}

/// Every permission prompt in the fleet the Inbox can answer now. The outboxes are copied first,
/// so a prompt filed since skein's last pass is offered now.
///
/// Beside them, each box whose outbox could not be read, with why (SKEIN-1941): a prompt it filed
/// is missing from the list, and the Inbox says so (`queue::request_rows`) rather than read the
/// missing prompt as nothing waiting.
pub fn fleet_prompts() -> (Vec<Prompt>, Vec<(String, String)>) {
    let unread = copy_every_box();
    (offered(filed(), beating), unread)
}

/// Answer **the ask the owner was looking at**, once.
///
/// `rendered` rather than an id, for `asks::answer`'s reason: what the page drew must still be what
/// skein's copy says. The box's outbox is copied first, so a withdrawal it filed is read, and the
/// check and the answer are written under the lock a withdrawal is copied under, so of the two the
/// first wins and the other is refused (§4 of `docs/designs/one-outbox.md`).
pub fn answer(rendered: &Prompt, decision: Decision) -> Result<Answer, String> {
    answer_with(rendered, decision, BTreeMap::new(), String::new())
}

/// [`answer`], with the words chosen for each question of a [`QUESTION_TOOL`] ask, or the owner's
/// words sending a [`PLAN_TOOL`] ask back (`said`).
pub fn answer_with(
    rendered: &Prompt,
    decision: Decision,
    answers: BTreeMap<String, String>,
    said: String,
) -> Result<Answer, String> {
    if !id_is_nameable(&rendered.id) || !crate::util::valid_name(&rendered.box_name) {
        return Err("refusing to act on this permission prompt: unusable box or id".into());
    }
    let name = crate::util::Name::new(&rendered.box_name).ok_or("unusable box name")?;
    if let Err(e) = copy_box(&name) {
        eprintln!("skein: {name}'s permission prompts were not read: {e}");
    }
    crate::outbox::with_requests_lock(&name, || {
        let now = offered(prompts_of(name.as_str()), beating)
            .into_iter()
            .find(|p| p.id == rendered.id);
        answer_against_with(rendered, now.as_ref(), decision, answers, said)
    })
}

/// [`answer`] against what the ask says now (`None`: no longer offered), so the rule can be tested
/// without a fleet.
#[cfg(test)]
pub(crate) fn answer_against(
    rendered: &Prompt,
    now: Option<&Prompt>,
    decision: Decision,
) -> Result<Answer, String> {
    answer_against_with(rendered, now, decision, BTreeMap::new(), String::new())
}

/// Why `answers` cannot be the answer to `p` with `decision`, or `None`.
///
/// A question ([`QUESTION_TOOL`]) is answered or dismissed, never allowed: allowing the dialog
/// answers nothing, and the engine counts a hook's allow of it as no answer. Its answer names one
/// of the questions the ask holds for each answer, at least one, each a non-empty line of at most
/// [`ANSWER_MAX`] characters; a dismissal carries none. Every other tool is allowed or denied, and
/// carries no answers. A plan ([`PLAN_TOOL`]) is approved once or sent back, with the owner's words
/// for the agent or none, of at most [`ANSWER_MAX`] characters; "always" would save a rule for a
/// plan nobody has seen yet, so it is refused. No other ask carries words.
pub fn check_answers(
    p: &Prompt,
    decision: Decision,
    answers: &BTreeMap<String, String>,
    said: &str,
) -> Option<String> {
    if p.is_plan() {
        return match decision {
            _ if !answers.is_empty() => {
                Some("a plan is approved or sent back, not answered".into())
            }
            Decision::Answer => Some("a plan is approved or sent back, not answered".into()),
            Decision::Always => {
                Some("a plan is approved once: no rule can approve the plans to come".into())
            }
            Decision::Allow if !said.is_empty() => {
                Some("an approval carries no words; send the plan back to say something".into())
            }
            Decision::Deny if said.chars().count() > ANSWER_MAX => Some(format!(
                "the words sending it back are over {ANSWER_MAX} characters"
            )),
            Decision::Allow | Decision::Deny => None,
        };
    }
    if !said.is_empty() {
        return Some("only a plan sent back carries words of the owner's own".into());
    }
    if !p.is_question() {
        return match (decision, answers.is_empty()) {
            (Decision::Answer, _) => Some(format!(
                "{} is a tool to allow or deny; only a question is answered with words",
                p.tool
            )),
            (_, false) => Some("an allow or a deny carries no answers".into()),
            _ => None,
        };
    }
    match decision {
        Decision::Allow | Decision::Always => {
            return Some("a question is answered or dismissed, not allowed".into())
        }
        Decision::Deny if answers.is_empty() => return None,
        Decision::Deny => return Some("a dismissal carries no answers".into()),
        Decision::Answer => {}
    }
    if answers.is_empty() {
        return Some("an answer names at least one question and what was chosen for it".into());
    }
    let asked: Vec<String> = p.questions().into_iter().map(|q| q.question).collect();
    for (question, said) in answers {
        if !asked.contains(question) {
            return Some(format!("{question:?} is not one of the questions it asked"));
        }
        if said.trim().is_empty() {
            return Some(format!("the answer to {question:?} is empty"));
        }
        if said.chars().count() > ANSWER_MAX {
            return Some(format!(
                "the answer to {question:?} is over {ANSWER_MAX} characters"
            ));
        }
    }
    None
}

/// [`answer_against`], with a question's answers.
pub(crate) fn answer_against_with(
    rendered: &Prompt,
    now: Option<&Prompt>,
    decision: Decision,
    answers: BTreeMap<String, String>,
    said: String,
) -> Result<Answer, String> {
    let Some(now) = now else {
        return Err(format!(
            "{}'s {} {} is no longer waiting: it was answered, in the terminal or here, or its \
             session ended",
            rendered.box_name,
            what_it_is(rendered),
            rendered.id
        ));
    };
    if now.tool != rendered.tool || now.input != rendered.input || now.rules != rendered.rules {
        return Err(format!(
            "{}'s {} {} changed since it was shown; look at it again",
            rendered.box_name,
            what_it_is(rendered),
            rendered.id
        ));
    }
    if decision == Decision::Always && now.rules.is_empty() {
        return Err("this prompt offers no rule to save; allow it once instead".into());
    }
    if let Some(why) = check_answers(now, decision, &answers, &said) {
        return Err(format!(
            "{}'s {} {}: {why}",
            now.box_name,
            what_it_is(now),
            now.id
        ));
    }
    let path = answer_path(&now.box_name, &now.id).ok_or("unusable box or id")?;
    let dir = path.parent().ok_or("no answers directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let answered_first = || {
        first_answer(&now.box_name, &now.id)
            .unwrap_or_else(|| format!("permission prompt {} already has an answer", now.id))
    };
    if path.exists() {
        return Err(answered_first());
    }
    let done = Answer {
        id: now.id.clone(),
        box_name: now.box_name.clone(),
        tool: now.tool.clone(),
        input: now.input.clone(),
        rules: now.rules.clone(),
        decision,
        answers,
        said,
        decided: chrono::Utc::now().to_rfc3339(),
    };
    let body = serde_json::to_vec_pretty(&done).map_err(|e| e.to_string())?;
    // The commit is the exclusive create (SKEIN-1564): of two answers, the first record to land
    // counts and the other is refused with what it said.
    if !crate::util::write_once(&path, dir, &body)? {
        return Err(answered_first());
    }
    Ok(done)
}

/// What a second answer to permission prompt `id` is told (`mailbox::answered_first`): what the
/// first decided, and when.
pub fn first_answer(box_name: &str, id: &str) -> Option<String> {
    let a = answered(box_name, id)?;
    let what = match a.tool.as_str() {
        QUESTION_TOOL => "question",
        PLAN_TOOL => "plan",
        _ => "permission prompt",
    };
    let said = match (a.decision, a.answers.len()) {
        (Decision::Answer, 1) => format!(
            "answered \"{}\"",
            a.answers
                .values()
                .next()
                .map(String::as_str)
                .unwrap_or_default()
        ),
        (Decision::Deny, _) if a.tool == QUESTION_TOOL => "dismissed".to_string(),
        (Decision::Allow, _) if a.tool == PLAN_TOOL => "approved".to_string(),
        (Decision::Deny, _) if a.tool == PLAN_TOOL => "sent back".to_string(),
        (d, _) => d.said().to_string(),
    };
    Some(crate::mailbox::answered_first(
        box_name, what, &said, &a.decided,
    ))
}

/// What an ask is called where a person reads it: a question, or a permission prompt.
fn what_it_is(p: &Prompt) -> &'static str {
    match p.tool.as_str() {
        QUESTION_TOOL => "question",
        PLAN_TOOL => "plan",
        _ => "permission prompt",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prompt(box_name: &str, id: &str, asked: &str) -> Prompt {
        Prompt {
            id: id.into(),
            box_name: box_name.into(),
            tool: "Bash".into(),
            input: json!({"command": "git push origin main", "description": "push"}),
            rules: vec![json!({
                "type": "addRules",
                "rules": [{"toolName": "Bash", "ruleContent": "git push:*"}],
                "behavior": "allow",
                "destination": "localSettings"
            })],
            agent: String::new(),
            asked: asked.into(),
            session: "s1".into(),
            shape: SHAPE.into(),
        }
    }

    /// **Only the beating session's asks, unanswered, well formed and capped, are offered.**
    ///
    /// What would make it fail: `offered` dropping the session comparison (a dead session's ask is
    /// offered, and its answer is read by nothing), the answered check, the shape check or the cap.
    #[test]
    fn only_the_beating_sessions_unanswered_asks_are_offered() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        let mut stale = prompt("web-main", "toolu_old", "2026-12-10T11:00:00Z");
        stale.session = "s0".into();
        let mut odd = prompt("web-main", "toolu_odd", "2026-12-10T11:30:00Z");
        odd.shape = "permask-0".into();
        let answered = prompt("web-main", "toolu_done", "2026-12-10T11:40:00Z");
        answer_against(&answered, Some(&answered), Decision::Allow).expect("answered");
        let mut many: Vec<Prompt> = (0..7)
            .map(|i| {
                prompt(
                    "api",
                    &format!("toolu_{i}"),
                    &format!("2026-12-10T12:0{i}:00Z"),
                )
            })
            .collect();
        many.extend([
            stale,
            odd,
            answered,
            prompt("web-main", "toolu_now", "2026-12-10T12:00:00Z"),
        ]);
        let shown = offered(many, |b| match b {
            "web-main" | "api" => Some("s1".into()),
            _ => None,
        });
        let ids: Vec<&str> = shown.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "toolu_0",
                "toolu_now",
                "toolu_1",
                "toolu_2",
                "toolu_3",
                "toolu_4"
            ],
            "the five oldest of api's, web-main's live one, and nothing else"
        );
        assert!(offered(vec![prompt("web-main", "toolu_x", "")], |_| None).is_empty());
    }

    /// **An answer is written once, where the plugin reads it, echoing exactly what was shown, and
    /// refused when the ask changed or is gone.**
    ///
    /// What would make it fail: `answer_against` not comparing the input or the rules (an owner
    /// who allowed `ls` allows whatever the box wrote since), answering twice, an "always" with no
    /// rule to save, or a body without the echoed fields the plugin compares.
    #[test]
    fn an_answer_is_written_once_and_only_to_what_was_shown() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        let shown = prompt("web-main", "toolu_1", "2026-12-10T12:00:00Z");

        let mut rewritten = shown.clone();
        rewritten.input = json!({"command": "rm -rf ~"});
        assert!(answer_against(&shown, Some(&rewritten), Decision::Allow).is_err());
        let mut wider = shown.clone();
        wider.rules = vec![json!({"type": "addRules", "rules": [{"toolName": "Bash"}],
            "behavior": "allow", "destination": "localSettings"})];
        assert!(answer_against(&shown, Some(&wider), Decision::Always).is_err());
        assert!(answer_against(&shown, None, Decision::Allow).is_err());
        let mut ruleless = shown.clone();
        ruleless.rules.clear();
        assert!(answer_against(&ruleless, Some(&ruleless), Decision::Always).is_err());
        assert!(!answer_path("web-main", "toolu_1").unwrap().exists());

        answer_against(&shown, Some(&shown), Decision::Always).expect("answered");
        let path = answer_path("web-main", "toolu_1").unwrap();
        assert!(path.starts_with(crate::state::boxes::of_box(&home, "web-main").join("permission")));
        let read: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read["decision"], "always");
        assert_eq!(read["id"], "toolu_1");
        assert_eq!(read["box"], "web-main");
        assert_eq!(read["tool"], "Bash");
        assert_eq!(read["input"], shown.input);
        assert_eq!(read["rules"], json!(shown.rules));
        assert!(
            answer_against(&shown, Some(&shown), Decision::Deny).is_err(),
            "answered twice"
        );
    }

    /// The envelope the plugin files for `p` (`permask.ts`).
    fn envelope(p: &Prompt) -> String {
        serde_json::json!({"schema": 1, "id": p.id, "kind": KIND, "at": p.asked,
            "body": {"session": p.session, "tool": p.tool, "input": p.input, "rules": p.rules,
                     "agent": p.agent, "box": p.box_name}})
        .to_string()
    }

    /// A fleet with `web-main`'s outbox made, as the launcher makes it.
    fn fleet() -> (
        crate::testutil::EnvGuard,
        crate::testutil::EnvPins,
        crate::testutil::TempDir,
    ) {
        let g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*dir);
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        std::fs::create_dir_all(crate::outbox::box_outbox_dir("web-main")).unwrap();
        (g, env, dir)
    }

    /// The box files one envelope in its outbox.
    fn file(id: &str, text: &str) {
        std::fs::write(
            std::path::Path::new(&crate::outbox::box_outbox_dir("web-main"))
                .join(format!("{id}.json")),
            text,
        )
        .unwrap();
    }

    /// **The box is its outbox's directory, and a link at an outbox's name is not read**
    /// (SKEIN-1517, slice 5: `an_ask_is_the_boxs_whose_directory_it_is_in`, pointed at the outbox).
    ///
    /// What would make it fail: `prompt_of` keeping a `box` the envelope names, or the pass
    /// following an outbox the box replaced with a link to another box's directory. The second
    /// takes both guards away: `outbox::box_dirs` listing a link as a box, and `boxfile::Dir::open`'s
    /// `O_NOFOLLOW`, which refuses the link when the first is gone.
    #[test]
    fn an_ask_is_the_boxs_whose_directory_it_is_in() {
        let (_g, _env, dir) = fleet();
        let p = prompt("api", "toolu_1", "2026-12-10T12:00:00Z");
        file("toolu_1", &envelope(&p));
        let outboxes = dir.join("fleet/.skein/outbox");
        std::os::unix::fs::symlink(outboxes.join("web-main"), outboxes.join("evil")).unwrap();

        assert!(crate::inbox::read_outboxes().is_empty());
        let got = filed();
        assert_eq!(got.len(), 1, "the link was walked into: {got:?}");
        assert_eq!(got[0].box_name, "web-main");
        assert_eq!(got[0].tool, "Bash");
    }

    /// The state `web-main`'s inbox answers request `id` with after a pass of the inbox, and the
    /// envelope that ended it; ("", None) when it holds no answer to it.
    fn told(id: &str) -> (String, Option<String>) {
        let name = crate::util::Name::new("web-main").unwrap();
        assert_eq!(crate::inbox::keep(&name).1, Vec::<String>::new());
        std::fs::read_dir(crate::mailbox::owner_inbox(&name))
            .unwrap()
            .flatten()
            .filter_map(|e| {
                let m: Value = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
                if m["kind"] != "answer" {
                    return None;
                }
                crate::mailbox::told(&m);
                serde_json::from_value::<crate::mailbox::Answers>(m["answers"].clone()).ok()
            })
            .find(|a| a.request == id)
            .map(|a| (a.state, a.by))
            .unwrap_or_default()
    }

    /// **A prompt the box settles leaves the Inbox through a withdrawal, and its inbox answer reads
    /// `withdrawn`; a press on it afterwards is refused, and a withdrawal after the owner's answer is
    /// refused and the answer stands** (SKEIN-1517, slice 5).
    ///
    /// What would make it fail: the pass not reading `permission` envelopes (nothing offered);
    /// `offered` not leaving out a withdrawn prompt, or the judge not taking the withdrawal (the
    /// card stays); a prompt the box only deletes leaving the Inbox (a deletion would settle it,
    /// and a file lost by accident would end a waiting prompt); the press not checking for the
    /// withdrawal; the owner's answer not projected into the inbox, or replaced by a late
    /// withdrawal.
    #[test]
    fn a_settled_prompt_leaves_the_inbox_through_a_withdraw() {
        let (_g, _env, dir) = fleet();
        let state = crate::state::boxes::of_box(&dir, "web-main");
        std::fs::create_dir_all(state.join("inbox")).unwrap();
        let shown = || -> Vec<String> {
            offered(filed(), |_| Some("s1".into()))
                .into_iter()
                .map(|p| p.id)
                .collect()
        };
        let one = prompt("web-main", "toolu_1", "2026-12-10T12:00:00Z");
        let two = prompt("web-main", "toolu_2", "2026-12-10T12:01:00Z");
        file("toolu_1", &envelope(&one));
        file("toolu_2", &envelope(&two));
        assert!(crate::inbox::read_outboxes().is_empty());
        assert_eq!(shown(), ["toolu_1", "toolu_2"]);
        assert_eq!(told("toolu_1").0, "received");

        // Deleting the box's file settles nothing: skein's copy is the prompt.
        std::fs::remove_file(
            std::path::Path::new(&crate::outbox::box_outbox_dir("web-main")).join("toolu_1.json"),
        )
        .unwrap();
        assert!(crate::inbox::read_outboxes().is_empty());
        assert_eq!(shown(), ["toolu_1", "toolu_2"], "a deletion settled it");

        let wid = withdrawal_of("toolu_1");
        let withdraw = |id: &str, of: &str| {
            file(
                id,
                &serde_json::json!({"schema": 1, "id": id, "kind": "withdraw",
                    "at": "2026-12-10T12:02:00Z", "withdraws": of})
                .to_string(),
            )
        };
        withdraw(&wid, "toolu_1");
        assert!(crate::inbox::read_outboxes().is_empty());
        assert_eq!(shown(), ["toolu_2"], "the card stayed");
        assert_eq!(told("toolu_1"), ("withdrawn".into(), Some(wid.clone())));
        let rows = crate::queue::rows_of(
            KIND,
            crate::request::waiting::prompts(offered(filed(), |_| Some("s1".into()))),
            &Default::default(),
        );
        assert_eq!(rows.len(), 1, "{rows:?}");
        let pressed = answer_against(&one, None, Decision::Allow);
        assert!(pressed.is_err(), "{pressed:?}");
        assert!(!answer_path("web-main", "toolu_1").unwrap().exists());

        // Answered first, withdrawn after: the answer stands and the withdrawal is refused.
        answer_against(&two, Some(&two), Decision::Deny).expect("answered");
        assert_eq!(told("toolu_2").0, "denied");
        withdraw(&withdrawal_of("toolu_2"), "toolu_2");
        assert!(crate::inbox::read_outboxes().is_empty());
        assert_eq!(told("toolu_2").0, "denied");
        assert_eq!(told(&withdrawal_of("toolu_2")).0, "refused");
        assert_eq!(crate::outbox::ended("web-main", "toolu_2"), None);
    }

    /// **A withdrawal the owner's answer made moot wakes nobody and is no mail: the box's inbox
    /// tells it in the `permission` queue, which neither the wake nor the turn-boundary hooks
    /// hand the agent** (SKEIN-1912).
    ///
    /// The race: the owner allows the prompt in the Inbox while the person answers it in the
    /// terminal, so the plugin, which never read the owner's answer, files its withdrawal, and skein
    /// reads it after the answer. The prompt's own answer is what stands. `mailbox.sh` is run as the
    /// box's hooks run it, against the inbox skein wrote.
    ///
    /// What would make it fail: the refusal told in the `withdraw` queue (`inbox` and `stop-check`
    /// hand it over, and `wake.ts`'s `toldRefusal` wakes the agent with "skein refused your
    /// withdrawal"); `mailbox.sh`'s owner filter letting a `permission` answer through (the
    /// prompt's own `granted` is mail).
    #[test]
    fn a_withdrawal_the_owners_answer_made_moot_wakes_nobody_and_is_no_mail() {
        let (_g, _env, dir) = fleet();
        let state = crate::state::boxes::of_box(&dir, "web-main");
        std::fs::create_dir_all(state.join("inbox")).unwrap();
        let p = prompt("web-main", "toolu_1", "2026-12-10T12:00:00Z");
        file("toolu_1", &envelope(&p));
        assert!(crate::inbox::read_outboxes().is_empty());
        answer_against(&p, Some(&p), Decision::Allow).expect("answered");
        let wid = withdrawal_of("toolu_1");
        file(
            &wid,
            &json!({"schema": 1, "id": wid, "kind": "withdraw",
                "at": "2026-12-10T12:01:00Z", "withdraws": "toolu_1"})
            .to_string(),
        );
        assert!(crate::inbox::read_outboxes().is_empty());
        assert_eq!(told("toolu_1").0, "granted");

        let store = dir.join("store").join(".claude");
        crate::kit::ensure_store(&store).unwrap();
        let mailbox_sh = store.join("skein").join("bin").join("mailbox.sh");
        for hook in ["inbox", "stop-check"] {
            let out = crate::testutil::box_shell(&dir)
                .arg(&mailbox_sh)
                .arg(hook)
                .env("SKEIN_BOX", "web-main")
                .env("SANDBOX_VM_ID", "the-shared-sandbox")
                .env("SKEIN_STATE", &state)
                .stdin(std::process::Stdio::null())
                .output()
                .expect("run mailbox.sh");
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.status.success() && said.trim().is_empty(),
                "`mailbox.sh {hook}` handed the agent a permission prompt's answers as mail \
                 ({}): {said}",
                out.status
            );
        }

        let name = crate::util::Name::new("web-main").unwrap();
        let answers: Vec<crate::mailbox::Answers> =
            std::fs::read_dir(crate::mailbox::owner_inbox(&name))
                .unwrap()
                .flatten()
                .filter_map(|e| {
                    let m: Value = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
                    serde_json::from_value(m["answers"].clone()).ok()
                })
                .collect();
        let moot = answers
            .iter()
            .find(|a| a.request == wid)
            .unwrap_or_else(|| panic!("the withdrawal was not answered: {answers:?}"));
        assert_eq!(
            (moot.queue.as_str(), moot.state.as_str()),
            ("permission", "refused"),
            "told outside the permission queue, wake.ts's toldRefusal wakes the agent: {moot:?}"
        );
    }

    /// The agent's own question dialog `id`, as the plugin files it (`dialog.ts`).
    fn dialog(id: &str) -> Prompt {
        Prompt {
            tool: QUESTION_TOOL.into(),
            input: json!({"questions": [
                {"question": "Which database?", "header": "DB", "multiSelect": false,
                 "options": [{"label": "Postgres"}, {"label": "SQLite"}]},
                {"question": "Run the slow tests?", "header": "Tests", "multiSelect": false,
                 "options": [{"label": "Yes"}, {"label": "No"}]}]}),
            rules: Vec::new(),
            ..prompt("web-main", id, "2026-12-22T10:00:00Z")
        }
    }

    fn said(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(q, a)| (q.to_string(), a.to_string()))
            .collect()
    }

    /// **A question dialog is answered with words for its own questions, or dismissed, and never
    /// allowed; a tool's prompt is never "answered".** The answer is written once, with the words.
    ///
    /// What would make it fail, one per assertion: `check_answers` letting a question be allowed
    /// (the engine counts a mod's allow of the dialog as no answer, so the agent would wait on);
    /// letting an answer through that names a question the box never asked, or an empty one;
    /// letting a Bash prompt be "answered" (a chat surface, whose floor admits `answer`, would
    /// then run a tool); the answers not written where the plugin reads them; a second answer
    /// taken.
    #[test]
    fn a_question_is_answered_with_words_for_its_own_questions_and_never_allowed() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        let q = dialog("toolu_q1");
        let none = BTreeMap::new();

        for d in [Decision::Allow, Decision::Always] {
            assert!(
                answer_against_with(&q, Some(&q), d, none.clone(), String::new()).is_err(),
                "a question was {d:?}-ed"
            );
        }
        let stray = said(&[("Shall I push to main?", "Yes")]);
        assert!(answer_against_with(&q, Some(&q), Decision::Answer, stray, String::new()).is_err());
        let blank = said(&[("Which database?", "  ")]);
        assert!(answer_against_with(&q, Some(&q), Decision::Answer, blank, String::new()).is_err());
        assert!(
            answer_against_with(&q, Some(&q), Decision::Answer, none.clone(), String::new())
                .is_err()
        );
        let bash = prompt("web-main", "toolu_b1", "2026-12-22T10:00:00Z");
        let words = said(&[("Which database?", "Postgres")]);
        assert!(
            answer_against_with(
                &bash,
                Some(&bash),
                Decision::Answer,
                words.clone(),
                String::new()
            )
            .is_err(),
            "a tool's prompt was answered with words"
        );
        assert!(!answer_path("web-main", "toolu_q1").unwrap().exists());
        assert!(!answer_path("web-main", "toolu_b1").unwrap().exists());

        let both = said(&[
            ("Which database?", "Postgres"),
            ("Run the slow tests?", "No, skip them"),
        ]);
        answer_against_with(&q, Some(&q), Decision::Answer, both.clone(), String::new())
            .expect("answered");
        let read: Value = serde_json::from_slice(
            &std::fs::read(answer_path("web-main", "toolu_q1").unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(read["decision"], "answer");
        assert_eq!(read["answers"], json!(both));
        assert_eq!(read["input"], q.input);
        assert!(
            answer_against_with(&q, Some(&q), Decision::Deny, none.clone(), String::new()).is_err(),
            "answered twice"
        );
        assert!(first_answer("web-main", "toolu_q1")
            .unwrap()
            .contains("question"));

        let d = dialog("toolu_q2");
        answer_against_with(&d, Some(&d), Decision::Deny, none, String::new()).expect("dismissed");
        assert!(first_answer("web-main", "toolu_q2")
            .unwrap()
            .contains("dismissed"));
    }

    /// **A question dialog reads as its question**, and its row as a question a chat can send.
    #[test]
    fn a_question_dialog_reads_as_its_question() {
        let q = dialog("toolu_q1");
        assert!(q.is_question());
        assert_eq!(q.headline(), "Which database? (and 1 more)");
        let qs = q.questions();
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].options, ["Postgres", "SQLite"]);
        let rows = crate::queue::rows_of(
            KIND,
            crate::request::waiting::prompts(vec![q]),
            &Default::default(),
        );
        assert_eq!(
            rows[0].says,
            "web-main asks you: Which database? (and 1 more)."
        );
    }

    fn plan(id: &str) -> Prompt {
        Prompt {
            tool: PLAN_TOOL.into(),
            input: json!({"plan": "# Move the cache\n\n1. Copy it.\n2. Point the tools at it.",
                          "planFilePath": "/home/agent/.claude/plans/move.md"}),
            rules: vec![
                json!({"type": "setMode", "mode": "acceptEdits", "destination": "session"}),
            ],
            ..prompt("web-main", id, "2026-12-22T10:00:00Z")
        }
    }

    /// **A plan is approved once or sent back with the owner's words, and nothing else**, and it
    /// reads as a plan with its title.
    ///
    /// What would make it fail, one per assertion: `check_answers` letting a plan be "always"
    /// allowed (a rule would approve the plans to come, unseen), answered as a question, approved
    /// with words the agent would never be told, or sent back with a book; the words not carried
    /// to the file the plugin reads; another ask carrying words of the owner's own; the second
    /// answer not told that the plan was sent back.
    #[test]
    fn a_plan_is_approved_once_or_sent_back_with_words() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        let p = plan("toolu_p1");
        assert!(p.is_plan());
        assert_eq!(p.headline(), "its plan: Move the cache");
        let none = BTreeMap::new;
        let w = |s: &str| s.to_string();

        assert!(answer_against_with(&p, Some(&p), Decision::Always, none(), w("")).is_err());
        assert!(
            answer_against_with(&p, Some(&p), Decision::Answer, said(&[("x", "y")]), w(""))
                .is_err()
        );
        assert!(
            answer_against_with(&p, Some(&p), Decision::Allow, none(), w("but faster")).is_err()
        );
        let book = "w".repeat(ANSWER_MAX + 1);
        assert!(answer_against_with(&p, Some(&p), Decision::Deny, none(), book).is_err());
        let bash = prompt("web-main", "toolu_b1", "2026-12-22T10:00:00Z");
        assert!(answer_against_with(&bash, Some(&bash), Decision::Deny, none(), w("no")).is_err());

        let back = answer_against_with(
            &p,
            Some(&p),
            Decision::Deny,
            none(),
            w("Keep the old path too."),
        )
        .expect("sent back");
        assert_eq!(back.said, "Keep the old path too.");
        let file: Answer = serde_json::from_slice(
            &std::fs::read(answer_path("web-main", "toolu_p1").unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(file.said, "Keep the old path too.");
        assert!(first_answer("web-main", "toolu_p1")
            .unwrap()
            .contains("sent back"));

        let q = plan("toolu_p2");
        answer_against_with(&q, Some(&q), Decision::Allow, none(), w("")).expect("approved");
        assert!(first_answer("web-main", "toolu_p2")
            .unwrap()
            .contains("approved"));
    }

    /// **The headline is the part a person decides on**, and the rules read as settings spell them.
    #[test]
    fn a_prompt_reads_as_its_tool_and_what_it_will_do() {
        let p = prompt("web-main", "toolu_1", "");
        assert_eq!(p.headline(), "Bash: git push origin main");
        assert_eq!(
            p.rule_lines(),
            [
                "allow Bash(git push:*), for every session in this box's checkout, in \
              .claude/settings.local.json"
            ]
        );
        let mut edit = p.clone();
        edit.tool = "Edit".into();
        edit.input = json!({"file_path": "/w/src/main.rs", "old_string": "a"});
        assert_eq!(edit.headline(), "Edit: /w/src/main.rs (and 1 more field)");
        edit.tool = "Bash".into();
        edit.input = json!({"command": "cd /w\nmake\nmake test", "timeout": 5, "x": 1});
        assert_eq!(
            edit.headline(),
            "Bash: cd /w (and 2 more lines, 2 more fields)"
        );
    }

    /// **"Always allow" says how far each rule reaches** (SKEIN-2166).
    ///
    /// What fails it: a rule's line without its destination, or a destination skein does not know
    /// passed over.
    #[test]
    fn a_rule_to_save_says_how_far_it_reaches() {
        let mut p = prompt("web-main", "toolu_1", "");
        for (destination, says) in [
            (json!("session"), "for this session only"),
            (json!("localSettings"), "in .claude/settings.local.json"),
            (json!("projectSettings"), "in .claude/settings.json"),
            (json!("userSettings"), "in ~/.claude/settings.json"),
            (json!("moon"), "in a place skein does not know (moon)"),
            (Value::Null, "in a place it does not name"),
        ] {
            for change in [
                json!({"type": "addRules", "behavior": "allow", "rules": [{"toolName": "Bash"}]}),
                json!({"type": "addDirectories", "directories": ["/w"]}),
                json!({"type": "setMode", "mode": "acceptEdits"}),
            ] {
                let mut change = change;
                change["destination"] = destination.clone();
                p.rules = vec![change];
                let lines = p.rule_lines();
                assert!(
                    lines.len() == 1 && lines[0].ends_with(says),
                    "{destination}: {lines:?}"
                );
            }
        }
    }
}
