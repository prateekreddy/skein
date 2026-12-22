//! **One reply path: every kind of owner decision is answered by its short ref** (SKEIN-1563, step
//! 2a of the 2026-11 target).
//!
//! Each row of the queue a person can answer — a question, a package, write access, a disk
//! allowance, a permission prompt, a rule ask — carries a ref of [`LEN`] characters, and
//! `POST /api/queue/:ref` is the one route that answers any of them. The route looks the ref up
//! here, which says what kind of decision it names, for which box and which request, and hands the
//! body to that kind's own judge (`asks::answer`, `substrate::fleet_decide`,
//! `gitgate::fleet_decide`, `diskask::decide`, `permask::answer`, `box_rules::change_box_rules`).
//!
//! # Why a ref, and not the request's own id
//!
//! An id is the box's choice: two boxes can file the same one, and a question's is `q-` and eight
//! hex digits. A ref is skein's, unique across the whole fleet, and short enough to type into a
//! phone: a chat surface answers "a7k3m: Staging" where it could never ask for a box and an id.
//!
//! # Never reused, across restarts too
//!
//! The refs are drawn from a counter kept in [`refs_path`], under skein's home, and the counter
//! only goes up. Nothing is held in memory between calls: every assignment reads the file, under
//! its lock, so a restarted server starts where the last one stopped. A late answer to a ref whose
//! request has gone can then only be refused, never land on something else.
//!
//! Which number a ref spells is scrambled ([`spell`]), so two refs given one after the other differ
//! in more than their last character, and one mistyped character is unlikely to name another row
//! that is waiting.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// What a ref is spelled from: digits and lower-case letters, without the five that read as one
/// another (`0`/`o`, `1`/`l`/`i`). 31 characters.
pub const ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyz";

/// How long a ref is: 31⁵, about 28.6 million refs, before the next one is a character longer.
pub const LEN: u32 = 5;

/// Coprime to 31, so multiplying by it reorders every block of refs without folding two numbers
/// onto one.
const STEP: u64 = 11_408_587;
const OFFSET: u64 = 7_340_033;

/// How long a ref whose row has left the queue is kept, for an answer that arrives late to be told
/// what it named. Its number is never given again whether it is kept or not.
const KEPT_DAYS: i64 = 30;

/// The `n`th ref ever given. A bijection on each block of 31ᴸ numbers, so no two `n` spell the same
/// ref; past the first block, refs grow a character rather than repeat.
pub fn spell(n: u64) -> String {
    let base = ALPHABET.len() as u64;
    let (mut len, mut first) = (LEN, 0u64);
    while n - first >= base.pow(len) {
        first += base.pow(len);
        len += 1;
    }
    let space = base.pow(len);
    let mut v = ((n - first) % space)
        .wrapping_mul(STEP % space)
        .wrapping_add(OFFSET)
        % space;
    let mut out = vec![ALPHABET[0]; len as usize];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(v % base) as usize];
        v /= base;
    }
    String::from_utf8(out).expect("the alphabet is ASCII")
}

/// A ref as a person may type it: trimmed and lower-cased. `None` when it holds anything that is
/// not in [`ALPHABET`], so a mistyped `0` is refused rather than looked up.
pub fn typed(r: &str) -> Option<String> {
    let r = r.trim().to_ascii_lowercase();
    (r.len() >= LEN as usize && r.bytes().all(|b| ALPHABET.contains(&b))).then_some(r)
}

/// What one ref names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The row's source as the queue spells it: `question`, `package`, `git-write`, `disk`,
    /// `permission` or `rule`.
    pub kind: String,
    #[serde(rename = "box")]
    pub box_name: String,
    /// The request's own id, which the kind's judge is handed.
    pub id: String,
    /// When the ref was given.
    pub since: String,
    /// When an answer sent by this ref was recorded. Empty while it waits.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered: String,
}

/// The file: the next number to spell, and every ref still kept.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Refs {
    next: u64,
    #[serde(default)]
    refs: BTreeMap<String, Entry>,
}

/// Beside skein's other state on the host. Nothing in a box can read or write it.
pub fn refs_path() -> PathBuf {
    crate::state::home::queue_refs(&crate::config::skein_home())
}

/// What one row is, for finding its ref: its kind as the queue spells its source (`question`,
/// `package`, `git-write`, `disk`, `permission` or `rule`), its box, and its request's id.
pub type Key = (String, String, String);

fn same(e: &Entry, key: &Key) -> bool {
    e.kind == key.0 && e.box_name == key.1 && e.id == key.2
}

/// The ref of each of `keys`, in order: the one it already has, or the next never given; or, when
/// no ref can be kept, why, naming the file.
///
/// The file is read first without writing, and written only when a row has none yet, so a queue
/// read on every stream event writes nothing while nothing new arrives. A file skein cannot read is
/// never written over (`state::locks::update_json`): the counter in it is what keeps refs from being given
/// twice. Its rows are then left without a ref, and the queue draws a row saying why
/// (`queue::give_refs`, SKEIN-1947).
pub fn give_refs(keys: &[Key]) -> Result<Vec<String>, String> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let path = refs_path();
    let known = crate::util::read_json_or_why::<Refs>(&path)?.unwrap_or_default();
    let found = |refs: &Refs, key: &Key| {
        refs.refs
            .iter()
            .find(|(_, e)| same(e, key))
            .map(|(r, _)| r.clone())
    };
    let all_known = keys.iter().all(|k| found(&known, k).is_some());
    let given = if all_known {
        known
    } else {
        let now = chrono::Utc::now();
        let wrote = crate::state::locks::update_json(&path, |refs: &mut Refs| {
            // A ref whose row has gone, and that was given long ago, is let go first. Its number
            // is not: what keeps a ref from being given twice is the counter, never this list.
            refs.refs.retain(|_, e| {
                keys.iter().any(|k| same(e, k))
                    || chrono::DateTime::parse_from_rfc3339(&e.since).is_ok_and(|at| {
                        (now - at.with_timezone(&chrono::Utc)).num_days() < KEPT_DAYS
                    })
            });
            for key in keys {
                if found(refs, key).is_some() {
                    continue;
                }
                let mut r = spell(refs.next);
                refs.next += 1;
                // A ref planted in the file by hand is never handed out a second time.
                while refs.refs.contains_key(&r) {
                    r = spell(refs.next);
                    refs.next += 1;
                }
                refs.refs.insert(
                    r,
                    Entry {
                        kind: key.0.clone(),
                        box_name: key.1.clone(),
                        id: key.2.clone(),
                        since: now.to_rfc3339(),
                        answered: String::new(),
                    },
                );
            }
            Ok(refs.refs.clone())
        });
        Refs {
            next: 0,
            refs: wrote?,
        }
    };
    Ok(keys
        .iter()
        .map(|k| found(&given, k).unwrap_or_default())
        .collect())
}

/// What `r` names, or `None` when no ref of that spelling is kept.
pub fn find(r: &str) -> Result<Option<Entry>, String> {
    let Some(r) = typed(r) else {
        return Ok(None);
    };
    Ok(crate::util::read_json_or_why::<Refs>(&refs_path())?
        .and_then(|mut refs| refs.refs.remove(&r)))
}

/// Note that an answer sent by `r` was recorded by its kind's judge. A note that cannot be written
/// is logged and changes nothing about the answer, which is already the box's.
pub fn mark_answered(r: &str) {
    let Some(r) = typed(r) else { return };
    let done = crate::state::locks::update_json(&refs_path(), |refs: &mut Refs| {
        if let Some(e) = refs.refs.get_mut(&r) {
            e.answered = chrono::Utc::now().to_rfc3339();
        }
        Ok(())
    });
    if let Err(why) = done {
        eprintln!("skein: ref {r} was answered, and that was not noted: {why}");
    }
}

/// The lowest surface allowed to send `body` as an answer to a row of `kind` (SKEIN-1565, TARGET
/// 2c; the owner's floors, product-review C).
///
/// Chat may answer a question and deny anything; every approval (a package, write access, disk, a
/// permission prompt, a rule) is the cockpit's. A deny is read as the kind's own judge reads it, so
/// a body that would be taken as anything but a no is held to the cockpit: `approve` must be
/// `false` (for disk, which defaults it to `false`, absent too), a permission's `decision` must be
/// `deny`, a rule ask's `action` must be `decline`. A kind not named here is the cockpit's.
///
/// The agent's own question dialog is a `permission` row (`permask::QUESTION_TOOL`), and its
/// `answer` is a question's answer, so chat may send it (SKEIN-1369). `permask::check_answers`
/// refuses an `answer` to any prompt that is not a question, so this floor never lets chat allow a
/// tool.
///
/// What the floor is checked against comes from the credential the call used
/// (`apiauth::surface`), never from this body.
pub fn floor(
    kind: &str,
    body: &serde_json::Map<String, serde_json::Value>,
) -> crate::apiauth::Surface {
    use crate::apiauth::Surface;
    let field = |k: &str| body.get(k);
    let no = serde_json::Value::Bool(false);
    let denies = match kind {
        "question" => true,
        "package" | "git-write" => field("approve") == Some(&no),
        "disk" => field("approve").is_none_or(|a| *a == no),
        "permission" => matches!(
            field("decision").and_then(|d| d.as_str()),
            Some("deny" | "answer")
        ),
        "rule" => field("action").and_then(|a| a.as_str()) == Some("decline"),
        _ => false,
    };
    match denies {
        true => Surface::Chat,
        false => Surface::Cockpit,
    }
}

/// What chat is told when it approves a row of `kind`, ref `r`: what the approval would do, and
/// where it can be given instead.
pub fn above_chat(kind: &str, r: &str) -> String {
    let what = match kind {
        "package" => "a package installs as root for every box",
        "git-write" => "write access lets a box push to a repository",
        "disk" => "a box's disk allowance comes out of the space every box shares",
        "permission" => "allowing a tool lets the box run it with nothing more asked",
        "rule" => "a standing rule changes what a box does from now on",
        _ => "this kind of decision is the cockpit's",
    };
    format!(
        "Approving {r} from chat is refused: {what}, so it needs the cockpit. \
         Approve it in the cockpit's Inbox, or deny it from here."
    )
}

/// A clause closed as a sentence: a full stop added when it ends in none.
fn closed(text: String) -> String {
    match text.trim_end().ends_with(['.', '?', '!']) {
        true => text.trim_end().to_string(),
        false => format!("{}.", text.trim_end()),
    }
}

/// A question row's `says`: who asks, and the question, in the box's words.
pub fn says_question(box_name: &str, question: &str) -> String {
    closed(format!("{box_name} asks you: {question}"))
}

/// A package row's `says`: who asks, and what would be installed for every box.
pub fn says_package(box_name: &str, kind: &str, packages: &[String], also: &[String]) -> String {
    let who = match also.is_empty() {
        true => format!("{box_name} asks"),
        false => format!(
            "{} ask",
            crate::util::and_list(
                &std::iter::once(box_name.to_string())
                    .chain(also.iter().cloned())
                    .collect::<Vec<_>>()
            )
        ),
    };
    let noun = match packages.len() {
        1 => "package",
        _ => "packages",
    };
    closed(format!(
        "{who} to install the {kind} {noun} {} for every box",
        packages.join(" ")
    ))
}

/// A write-access row's `says`.
pub fn says_write(box_name: &str, repo: &str) -> String {
    closed(format!("{box_name} asks to push to {repo}"))
}

/// A disk row's `says`: the allowance asked for, and the one it has now.
pub fn says_disk(box_name: &str, mb: u64, now_mb: u64) -> String {
    closed(format!(
        "{box_name} asks for its disk allowance to be raised to {} (now {})",
        crate::diskask::gb(mb),
        crate::diskask::gb(now_mb)
    ))
}

/// A permission row's `says`: the tool, and what it would run or touch (`permask::Prompt::headline`).
pub fn says_permission(box_name: &str, headline: &str) -> String {
    closed(format!("{box_name} asks to use {headline}"))
}

/// A plan's `says` (SKEIN-2028): who asks, and the plan's title. Only the cockpit approves one; a
/// chat may send it back, which is a deny.
pub fn says_plan(box_name: &str, headline: &str) -> String {
    closed(format!("{box_name} asks you to approve {headline}"))
}

/// A rule ask's `says`: what it would change, with the rule's text, which is the box's words.
pub fn says_rule(
    box_name: &str,
    change: &str,
    scope: &str,
    text: &str,
    before: &[String],
) -> String {
    let was = before.first().map(String::as_str).unwrap_or("");
    closed(match change {
        "add" if scope == "repo" => {
            format!("{box_name} asks to add a rule for every box of its repo: {text}")
        }
        "add" if scope == "person" => {
            format!("{box_name} asks to add a rule for every box in every repo: {text}")
        }
        "add" => format!("{box_name} asks to add a standing rule: {text}"),
        "widen" if scope == "person" => {
            format!("{box_name} asks that every box in every repo keep a rule: {was}")
        }
        "widen" => format!("{box_name} asks that every box of its repo keep a rule: {was}"),
        "edit" => format!("{box_name} asks to change a standing rule to: {text}"),
        "retract" if !was.is_empty() => {
            format!("{box_name} asks to retract a standing rule: {was}")
        }
        "retract" => format!("{box_name} asks to retract a standing rule"),
        "merge" => format!(
            "{box_name} asks to merge {} standing rules into: {text}",
            before.len()
        ),
        other => format!("{box_name} asks to change its standing rules ({other})"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **No two numbers spell one ref**, across the whole first block and into the second, and
    /// every ref is [`LEN`] characters of [`ALPHABET`] until the first block runs out.
    ///
    /// What would make it fail: a `STEP` that shares a factor with 31, folding two numbers onto
    /// one; the block boundary computed wrong, so the second block starts over the first.
    #[test]
    fn no_two_numbers_spell_one_ref() {
        let space = 31u64.pow(LEN);
        let mut seen = std::collections::HashSet::new();
        // The first ten thousand, the last ten thousand of the first block, and the first of the
        // second: where a wrong boundary or a folding step would show.
        for n in (0..10_000).chain(space - 10_000..space + 10_000) {
            let r = spell(n);
            assert!(typed(&r).as_deref() == Some(r.as_str()), "{n} spells {r}");
            assert_eq!(r.len(), if n < space { 5 } else { 6 }, "{n} spells {r}");
            assert!(seen.insert(r.clone()), "{n} spells {r}, given before");
        }
        // A step sharing a factor with 31 folds numbers a power of 31 apart onto one ref, which
        // the ranges above never compare: so compare exactly those.
        let mut strided = std::collections::HashSet::new();
        for n in 0..300u64 {
            for i in 1..LEN {
                for j in 0..31u64 {
                    let m = n + j * 31u64.pow(i);
                    if m < space {
                        strided.insert((m, spell(m)));
                    }
                }
            }
        }
        let numbers: std::collections::HashSet<u64> = strided.iter().map(|(m, _)| *m).collect();
        let spelled: std::collections::HashSet<&String> = strided.iter().map(|(_, r)| r).collect();
        assert_eq!(
            spelled.len(),
            numbers.len(),
            "two numbers a power of 31 apart spell one ref"
        );
        // Neighbours differ in more than their last character.
        assert_ne!(spell(0)[..4], spell(1)[..4]);
    }

    /// **Each kind's `says` names the box and what it asks, as one sentence** that stands without
    /// its card. What would make it fail: a kind's sentence losing the box or the box's words, or
    /// not closed as a sentence, or a question's own mark doubled.
    #[test]
    fn each_kind_says_who_asks_and_what_in_one_sentence() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            says_question("web-main", "Staging or the stub?"),
            "web-main asks you: Staging or the stub?"
        );
        assert_eq!(
            says_package("web-main", "apt", &s(&["libnss3"]), &s(&["web-two"])),
            "web-main and web-two ask to install the apt package libnss3 for every box."
        );
        assert_eq!(
            says_write("web-main", "acme/docs"),
            "web-main asks to push to acme/docs."
        );
        assert_eq!(
            says_disk("web-main", 20480, 10240),
            "web-main asks for its disk allowance to be raised to 20 GB (now 10 GB)."
        );
        assert_eq!(
            says_permission("web-main", "Bash: git push origin main"),
            "web-main asks to use Bash: git push origin main."
        );
        assert_eq!(
            says_rule("web-main", "retract", "box", "", &s(&["never push"])),
            "web-main asks to retract a standing rule: never push."
        );
    }

    /// **Chat answers a question and denies anything; every approval is the cockpit's**
    /// (SKEIN-1565). A body is a deny only as its kind's judge would read it.
    ///
    /// What would make it fail: a kind's approval let down to chat; a deny read from a field its
    /// judge does not read, so `"approve":"false"` or an absent decision passes as one.
    #[test]
    fn chat_answers_and_denies_and_the_cockpit_approves() {
        use crate::apiauth::Surface::{Chat, Cockpit};
        let body = |v: serde_json::Value| v.as_object().cloned().unwrap();
        for (kind, b, want) in [
            ("question", serde_json::json!({"answer": "Staging"}), Chat),
            ("question", serde_json::json!({"dismiss": true}), Chat),
            ("package", serde_json::json!({"approve": false}), Chat),
            ("package", serde_json::json!({"approve": true}), Cockpit),
            ("package", serde_json::json!({"approve": "false"}), Cockpit),
            ("package", serde_json::json!({}), Cockpit),
            (
                "git-write",
                serde_json::json!({"approve": false, "hours": 0}),
                Chat,
            ),
            (
                "git-write",
                serde_json::json!({"approve": true, "pair": true}),
                Cockpit,
            ),
            ("disk", serde_json::json!({"mb": 20480}), Chat),
            (
                "disk",
                serde_json::json!({"mb": 20480, "approve": true}),
                Cockpit,
            ),
            ("permission", serde_json::json!({"decision": "deny"}), Chat),
            (
                "permission",
                serde_json::json!({"decision": "allow"}),
                Cockpit,
            ),
            (
                "permission",
                serde_json::json!({"decision": "always"}),
                Cockpit,
            ),
            ("permission", serde_json::json!({}), Cockpit),
            ("rule", serde_json::json!({"action": "decline"}), Chat),
            ("rule", serde_json::json!({"action": "accept"}), Cockpit),
            (
                "something-new",
                serde_json::json!({"approve": false}),
                Cockpit,
            ),
        ] {
            assert_eq!(floor(kind, &body(b.clone())), want, "{kind} {b}");
        }
    }

    /// A ref is typed as it reads: case and spaces do not matter; a character not in the alphabet
    /// is never looked up.
    #[test]
    fn a_ref_is_read_as_typed_and_a_lookalike_is_refused() {
        assert_eq!(typed("  A7K3M ").as_deref(), Some("a7k3m"));
        assert_eq!(typed("a0k3m"), None);
        assert_eq!(typed("a7k3"), None);
    }
}
