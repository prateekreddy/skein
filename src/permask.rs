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
//!   is told it as well, `received`, `granted`, `denied` or `withdrawn` ([`recorded_answers`]).
//! * **The answer names what the owner was shown.** It echoes the tool, input and rules the page
//!   drew, and is refused unless they are what skein's copy says; the plugin then applies it only
//!   when they are what the engine is asking about. So an ask the agent rewrote in its own
//!   outbox, before or after the owner looked, never answers the call that is waiting.
//!
//! A box started before slice 5 still files into its old drop-box, `asks/requests/<box>/permission/`,
//! and settles by deleting there. [`carry_old_prompts`] files each of those into its outbox as the
//! plugin now would, and files the withdrawal when the old file goes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The shape tag the plugin wrote into its old drop-box (`SHAPE` in `permask.ts`). Another shape is
/// not carried. A prompt read from an envelope is of this shape by its kind.
pub const SHAPE: &str = "permask-1";

/// The subdirectory of the old asks drop-box a box started before slice 5 files its prompts in, and
/// of a box's state directory skein writes the answers to.
pub const SUBDIR: &str = "permission";

/// The kind of the envelope a permission prompt is filed as (`crate::outbox`).
pub const KIND: &str = "permission";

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
    /// Do not run it.
    Deny,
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

    /// One line saying what is asked: the tool and the part of its input a person decides on.
    pub fn headline(&self) -> String {
        let field = |k: &str| {
            self.input
                .get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let what = field("command")
            .or_else(|| field("file_path"))
            .or_else(|| field("url"))
            .or_else(|| field("path"))
            .or_else(|| field("pattern"))
            .unwrap_or_else(|| match &self.input {
                Value::Object(m) if m.is_empty() => String::new(),
                Value::Null => String::new(),
                other => other.to_string(),
            });
        let what: String = what.lines().next().unwrap_or_default().to_string();
        let what = clip(&what, 200);
        match what.is_empty() {
            true => self.tool.clone(),
            false => format!("{}: {what}", self.tool),
        }
    }

    /// The rules "always allow" would save, each as settings spell one (`Bash(git push:*)`), or
    /// as what it does for a suggestion that is not a rule.
    pub fn rule_lines(&self) -> Vec<String> {
        self.rules.iter().flat_map(rule_line).collect()
    }
}

fn rule_line(update: &Value) -> Vec<String> {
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
                    .collect()
            })
            .unwrap_or_default(),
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
        std::path::PathBuf::from(crate::fleet::box_state(&name))
            .join(SUBDIR)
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

/// Whether this module judges `env`: a permission prompt, or a withdrawal of one skein holds.
pub fn reads(box_name: &str, env: &crate::outbox::Envelope) -> bool {
    match env.kind.as_str() {
        KIND => true,
        "withdraw" => env
            .withdraws
            .as_deref()
            .and_then(|t| crate::outbox::kind_of(box_name, t))
            .is_some_and(|k| k == KIND),
        _ => false,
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
    if env.kind != "withdraw" {
        return prompt_of(box_name, env).map(|_| Take::New);
    }
    let target = env.withdraws.as_deref().unwrap_or_default();
    let refused = |why: String| {
        Err(Refusal {
            queue: "withdraw".into(),
            why,
        })
    };
    if let Some(a) = answered(box_name, target) {
        return Err(Refusal {
            queue: KIND.into(),
            why: format!(
                "it withdraws permission prompt {target}, which was already {} from the Inbox at \
                 {}, before skein read the withdrawal; that answer stands",
                match a.decision {
                    Decision::Allow => "allowed",
                    Decision::Always => "always allowed",
                    Decision::Deny => "denied",
                },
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
/// with when (SKEIN-1517, slice 5): `granted` or `denied` once the owner answered it, `withdrawn`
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

/// Copy what is new in every outbox, permission prompts and their withdrawals alone, first carrying
/// what a box started before slice 5 filed the old way. Every other envelope is left for the pass
/// that judges every kind (`inbox::copy_box`); this one is for the Inbox, which a person at a
/// waiting dialog wants current. Each box whose outbox could not be copied, with why: what it filed
/// since the last pass is not in skein's copies, so it is not offered (SKEIN-1941).
pub fn copy_every_box() -> Vec<(String, String)> {
    crate::asks::asking_boxes()
        .into_iter()
        .filter_map(|name| {
            copy_box(&name)
                .err()
                .map(|e| (name.as_str().to_string(), e))
        })
        .collect()
}

fn copy_box(name: &crate::util::Name) -> Result<usize, String> {
    carry_old_prompts(name);
    let n = name.as_str();
    crate::outbox::copy_box(name, |env| match reads(n, env) {
        true => judge(n, env),
        false => Ok(crate::outbox::Take::NotMine),
    })
    .map(|p| p.copied)
}

/// The id of the withdrawal that settles prompt `id`: `x-` and the id, cut to an id's 64
/// characters. The plugin's `withdrawalOf` spells it the same, so a prompt is settled once.
pub fn withdrawal_of(id: &str) -> String {
    format!("x-{id}").chars().take(64).collect()
}

/// **The one-time move of a running box's permission prompts from its old drop-box into its
/// outbox** (SKEIN-1517, slice 5).
///
/// A box started before slice 5 runs the plugin it started with, which files each prompt as
/// `asks/requests/<box>/permission/<id>.json`, waits while that file is there, and settles the
/// prompt by deleting it. Each such prompt is filed into the box's outbox as the envelope the
/// plugin now writes, marked `carried`, and the old file is left where it is, because the old
/// plugin reads its going as the prompt settled. When a carried prompt's old file is gone and the
/// owner has not answered it, its withdrawal is filed, as the plugin now does itself.
pub fn carry_old_prompts(box_name: &crate::util::Name) {
    let old =
        std::path::PathBuf::from(crate::asks::box_requests_dir(box_name.as_str())).join(SUBDIR);
    if !std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let (read, _) = crate::boxfile::drop_box_dir(&old, crate::boxfile::DROP_BOX_CAP);
    let mut there = std::collections::HashSet::new();
    for (file, text) in read {
        let Ok(p) = serde_json::from_str::<Prompt>(&text) else {
            continue;
        };
        if p.shape != SHAPE || file != format!("{}.json", p.id) || !id_is_nameable(&p.id) {
            continue;
        }
        there.insert(p.id.clone());
        let envelope = serde_json::json!({
            "schema": crate::outbox::SCHEMA, "id": p.id, "kind": KIND, "at": p.asked,
            "body": {"session": p.session, "tool": p.tool, "input": p.input, "rules": p.rules,
                     "agent": p.agent, "carried": true},
        });
        let filed = serde_json::to_vec(&envelope)
            .map_err(|e| e.to_string())
            .and_then(|bytes| crate::outbox::file_for(box_name, &p.id, &bytes));
        if let Err(e) = filed {
            eprintln!(
                "skein: permission prompt {} of {box_name} was not carried: {e}",
                p.id
            );
        }
    }
    let name = box_name.as_str();
    for c in crate::outbox::copied(name) {
        let env = c.envelope;
        let carried = env.body.get("carried") == Some(&Value::Bool(true));
        if env.kind != KIND
            || !carried
            || there.contains(&env.id)
            || answered(name, &env.id).is_some()
            || crate::outbox::ended(name, &env.id).is_some()
        {
            continue;
        }
        let wid = withdrawal_of(&env.id);
        let withdrawal = serde_json::json!({
            "schema": crate::outbox::SCHEMA, "id": wid, "kind": "withdraw",
            "at": chrono::Utc::now().to_rfc3339(), "withdraws": env.id,
        });
        let filed = serde_json::to_vec(&withdrawal)
            .map_err(|e| e.to_string())
            .and_then(|bytes| crate::outbox::file_for(box_name, &wid, &bytes));
        if let Err(e) = filed {
            eprintln!(
                "skein: permission prompt {} of {box_name} was not settled: {e}",
                env.id
            );
        }
    }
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
    match crate::signals::engine_signal(box_name) {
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
        answer_against(rendered, now.as_ref(), decision)
    })
}

/// [`answer`] against what the ask says now (`None`: no longer offered), so the rule can be tested
/// without a fleet.
pub(crate) fn answer_against(
    rendered: &Prompt,
    now: Option<&Prompt>,
    decision: Decision,
) -> Result<Answer, String> {
    let Some(now) = now else {
        return Err(format!(
            "{}'s permission prompt {} is no longer waiting: it was answered, in the terminal or \
             here, or its session ended",
            rendered.box_name, rendered.id
        ));
    };
    if now.tool != rendered.tool || now.input != rendered.input || now.rules != rendered.rules {
        return Err(format!(
            "{}'s permission prompt {} changed since it was shown; look at it again",
            rendered.box_name, rendered.id
        ));
    }
    if decision == Decision::Always && now.rules.is_empty() {
        return Err("this prompt offers no rule to save; allow it once instead".into());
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
    let said = match a.decision {
        Decision::Allow => "allowed once",
        Decision::Always => "always allowed",
        Decision::Deny => "denied",
    };
    Some(crate::mailbox::answered_first(
        box_name,
        "permission prompt",
        said,
        &a.decided,
    ))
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
        assert!(path.starts_with(home.join("boxes/web-main/permission")));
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
        let state = dir.join("boxes/web-main");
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
        let rows = crate::queue::permission_decisions(
            offered(filed(), |_| Some("s1".into())),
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
    /// What would make it fail: the refusal told in the `withdraw` queue, as slice 5 first told it
    /// (`inbox` and `stop-check` hand it over, and `wake.ts`'s `toldRefusal` wakes the agent with
    /// "skein refused your withdrawal"); `mailbox.sh`'s owner filter letting a `permission` answer
    /// through (the prompt's own `granted` is mail).
    #[test]
    fn a_withdrawal_the_owners_answer_made_moot_wakes_nobody_and_is_no_mail() {
        let (_g, _env, dir) = fleet();
        let state = dir.join("boxes/web-main");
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

    /// **A running box started before slice 5 keeps working: a prompt in its old drop-box reaches
    /// the Inbox, the old file is left for the old plugin to wait on, and the old file's going
    /// settles the prompt through a withdrawal** (SKEIN-1517, slice 5).
    ///
    /// What would make it fail: the carry not reading the old drop-box (nothing offered), removing
    /// the old file (the old plugin reads that as settled and stops waiting), or not filing the
    /// withdrawal once the old file goes (the card stays); a withdrawal filed for a prompt the
    /// owner answered (its going is the old plugin reading the answer).
    #[test]
    fn a_prompt_in_the_old_drop_box_is_carried_and_settled_when_it_goes() {
        let (_g, _env, _dir) = fleet();
        let old = std::path::PathBuf::from(crate::asks::box_requests_dir("web-main")).join(SUBDIR);
        std::fs::create_dir_all(&old).unwrap();
        for p in [
            prompt("web-main", "toolu_1", "2026-12-10T12:00:00Z"),
            prompt("web-main", "toolu_2", "2026-12-10T12:01:00Z"),
        ] {
            std::fs::write(
                old.join(format!("{}.json", p.id)),
                serde_json::to_vec(&p).unwrap(),
            )
            .unwrap();
        }
        assert!(crate::inbox::read_outboxes().is_empty());
        let shown = || -> Vec<String> {
            offered(filed(), |_| Some("s1".into()))
                .into_iter()
                .map(|p| p.id)
                .collect()
        };
        assert_eq!(shown(), ["toolu_1", "toolu_2"]);
        assert!(old.join("toolu_1.json").exists(), "the old file was moved");

        let two = prompt("web-main", "toolu_2", "2026-12-10T12:01:00Z");
        answer_against(&two, Some(&two), Decision::Allow).expect("answered");
        std::fs::remove_file(old.join("toolu_1.json")).unwrap();
        std::fs::remove_file(old.join("toolu_2.json")).unwrap();
        assert!(crate::inbox::read_outboxes().is_empty());
        assert_eq!(shown(), Vec::<String>::new());
        assert_eq!(
            crate::outbox::ended("web-main", "toolu_1").map(|e| e.by),
            Some(withdrawal_of("toolu_1"))
        );
        assert!(
            !std::path::Path::new(&crate::outbox::box_outbox_dir("web-main"))
                .join(format!("{}.json", withdrawal_of("toolu_2")))
                .exists(),
            "an answered prompt was withdrawn"
        );
    }

    /// **The headline is the part a person decides on**, and the rules read as settings spell them.
    #[test]
    fn a_prompt_reads_as_its_tool_and_what_it_will_do() {
        let p = prompt("web-main", "toolu_1", "");
        assert_eq!(p.headline(), "Bash: git push origin main");
        assert_eq!(p.rule_lines(), ["allow Bash(git push:*)"]);
        let mut edit = p.clone();
        edit.tool = "Edit".into();
        edit.input = json!({"file_path": "/w/src/main.rs", "old_string": "a"});
        assert_eq!(edit.headline(), "Edit: /w/src/main.rs");
    }
}
