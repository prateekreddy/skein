//! A Claude Code permission prompt, carried out of a box and answered from the Inbox (SKEIN-1592).
//!
//! The engine runs its `PermissionRequest` hooks beside the permission dialog, not before it, and
//! takes whichever answers first (read in the engine, SKEIN-1585). skein's plugin
//! (`src/plugin/hooks/permask.ts`) hooks it: it files the ask, and waits for the owner's answer
//! while the dialog stays open in the terminal. This module is the other half: the asks the cockpit
//! offers, and the answer route's writer.
//!
//! * **The ask is the box's, and its directory says which box.** The plugin writes
//!   `<fleet root>/.skein/asks/requests/<box>/permission/<id>.json`, inside the asks queue's
//!   drop-box that the launcher binds read-write into that box alone (`crate::asks`), so the box is
//!   the directory, never the file's own word. Every other byte is the box's: the tool, the input
//!   and the rules are shown escaped, as what the box says it is asking.
//! * **Offered only while the session that filed it is beating.** An ask is shown only when the
//!   box's engine signal is fresh and names the session the ask names, so a dead session's ask,
//!   which nothing would read the answer to, is not offered.
//! * **The answer is the host's, where no box writes.** [`answer_path`] is under the box's state
//!   directory, which is bound read-only into the box (`mailbox::owner_inbox`'s reason). It is also
//!   the record: an ask is answered once.
//! * **The answer names what the owner was shown.** It echoes the tool, input and rules the page
//!   drew, and is refused unless they are what the ask says now; the plugin then applies it only
//!   when they are what the engine is asking about. So an ask the agent rewrote in its own
//!   drop-box, before or after the owner looked, never answers the call that is waiting.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The shape tag the plugin writes (`SHAPE` in `permask.ts`). Another shape is not offered.
pub const SHAPE: &str = "permask-1";

/// The subdirectory of a box's asks drop-box the plugin files permission prompts in.
pub const SUBDIR: &str = "permission";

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

fn requests_root() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}/requests", crate::asks::asks_dir()))
}

/// Every ask filed, each stamped with the box whose drop-box it is in, read by `boxfile`'s rules.
fn filed() -> Vec<Prompt> {
    crate::boxfile::drop_box_in(&requests_root(), SUBDIR, crate::boxfile::DROP_BOX_CAP)
        .into_iter()
        .filter_map(|d| {
            let mut p: Prompt = serde_json::from_str(&d.text).ok()?;
            p.box_name = d.box_name;
            Some(p)
        })
        .collect()
}

// ───────────────────────────── the queue ─────────────────────────────

/// The asks the Inbox offers: well formed, not yet answered, filed by the session the box's engine
/// says is beating, at most [`CAP`] per box, oldest first.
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

/// Every permission prompt in the fleet the Inbox can answer now.
pub fn fleet_prompts() -> Vec<Prompt> {
    offered(filed(), beating)
}

/// Answer **the ask the owner was looking at**, once.
///
/// `rendered` rather than an id, for `asks::answer`'s reason: the file is the box's and can change
/// between the render and the press. It is read again now and must still say what the page drew.
pub fn answer(rendered: &Prompt, decision: Decision) -> Result<Answer, String> {
    if !id_is_nameable(&rendered.id) || !crate::util::valid_name(&rendered.box_name) {
        return Err("refusing to act on this permission prompt: unusable box or id".into());
    }
    let now = fleet_prompts()
        .into_iter()
        .find(|p| p.box_name == rendered.box_name && p.id == rendered.id);
    answer_against(rendered, now.as_ref(), decision)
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
    if path.exists() {
        return Err(format!(
            "permission prompt {} is already answered — it is answered once",
            now.id
        ));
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
    crate::util::write_atomic(&path, dir, &body)?;
    Ok(done)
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

    /// **The box is its directory, and an ask in another shape, or a link, is not read.**
    ///
    /// What would make it fail: `filed` keeping the file's own `box`, or `drop_box_in` following a
    /// `permission` the box replaced with a link to another box's directory.
    #[test]
    fn an_ask_is_the_boxs_whose_directory_it_is_in() {
        let _g = crate::testutil::env_lock();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let root = requests_root();
        let mine = root.join("web-main").join(SUBDIR);
        std::fs::create_dir_all(&mine).unwrap();
        let mut p = prompt("api", "toolu_1", "2026-12-10T12:00:00Z");
        p.box_name = "api".into();
        std::fs::write(mine.join("toolu_1.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        std::fs::create_dir_all(root.join("evil")).unwrap();
        std::os::unix::fs::symlink(&mine, root.join("evil").join(SUBDIR)).unwrap();

        let got = filed();
        assert_eq!(got.len(), 1, "the link was walked into: {got:?}");
        assert_eq!(got[0].box_name, "web-main");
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
