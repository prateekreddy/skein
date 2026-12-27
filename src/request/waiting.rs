//! What waits for the owner, from each kind's own list, as the Inbox draws it (`crate::queue`).

use crate::reply;
use serde::Serialize;

/// One request nobody has answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waiting {
    pub box_name: String,
    /// The other boxes that asked the same, on one card (`substrate::merged_cards`).
    pub also: Vec<String>,
    /// The request's own id, which the box chose.
    pub id: String,
    /// One line saying what it is, for its row.
    pub headline: String,
    /// The same as a sentence that stands on its own, naming the box.
    pub says: String,
    /// When the box asked, as it wrote it.
    pub asked: String,
    /// When its wait is counted from: `asked`, or when the request it replaced was asked.
    pub since: String,
    /// Where a surface sends someone who clicks it.
    pub url: String,
    /// The box's own reason, in its own words.
    pub why: String,
    pub disk: Option<DiskRef>,
    pub permission: Option<PermissionRef>,
    pub rule: Option<RuleRef>,
}

/// One kind's list as read. What could not be read is missing from the Inbox, which says so rather
/// than read as nothing waiting (SKEIN-1567).
#[derive(Debug, Clone)]
pub struct Listed {
    /// What waits, or why none of the list could be read.
    pub waiting: Result<Vec<Waiting>, String>,
    /// Each box whose part of the list could not be read, with why (SKEIN-1941).
    pub missing: Vec<(String, String)>,
}

impl Listed {
    /// A list read whole or not at all.
    pub(crate) fn whole<T>(
        read: Result<Vec<T>, String>,
        waiting: impl FnOnce(Vec<T>) -> Vec<Waiting>,
    ) -> Listed {
        Listed {
            waiting: read.map(waiting),
            missing: Vec::new(),
        }
    }

    /// A list read box by box.
    pub(crate) fn by_box<T>(
        (read, missing): (Vec<T>, Vec<(String, String)>),
        waiting: impl FnOnce(Vec<T>) -> Vec<Waiting>,
    ) -> Listed {
        Listed {
            waiting: Ok(waiting(read)),
            missing,
        }
    }
}

// **What counts as waiting is the host's word, never the box's.** Each list below arrives as its own
// kind's reader returns it (`asks::list`, `substrate::list`, `gitgate::list` and the rest), which has
// put the host's record over the box's envelope and called a request with no record waiting, whatever
// its envelope says. So these read `state` as decided, and filter on it, and do nothing else with it.

pub(crate) fn questions(asks: Vec<crate::asks::Ask>) -> Vec<Waiting> {
    asks.into_iter()
        .filter(|a| a.state == "waiting")
        .map(|a| Waiting {
            says: reply::says_question(&a.box_name, &a.question),
            headline: a.question,
            // A question that replaced another keeps that card's place (SKEIN-1517).
            since: match a.since.is_empty() {
                true => a.asked.clone(),
                false => a.since,
            },
            url: "/#askq".into(),
            id: a.id,
            asked: a.asked,
            box_name: a.box_name,
            ..Default::default()
        })
        .collect()
}

/// A browser fetch (`kind == "playwright"`) is left out, because it waits on skein rather than on
/// the owner: the package panel's badge leaves it out for the same reason.
pub(crate) fn packages(asked: Vec<crate::substrate::Request>) -> Vec<Waiting> {
    asked
        .into_iter()
        .filter(|r| r.is_pending() && r.kind != "playwright")
        .map(|r| Waiting {
            says: reply::says_package(&r.box_name, &r.kind, &r.packages, &r.also),
            // One card for every box that asked the same (`substrate::merged_cards`).
            headline: match r.also.is_empty() {
                true => format!("{}: {}", r.kind, r.packages.join(" ")),
                false => format!(
                    "{}: {} (also asked by {})",
                    r.kind,
                    r.packages.join(" "),
                    r.also.join(", ")
                ),
            },
            also: r.also,
            since: r.asked.clone(),
            url: "/#subq".into(),
            why: r.why,
            id: r.id,
            asked: r.asked,
            box_name: r.box_name,
            ..Default::default()
        })
        .collect()
}

pub(crate) fn writes(asked: Vec<crate::gitgate::Request>) -> Vec<Waiting> {
    asked
        .into_iter()
        .filter(|r| r.is_pending())
        .map(|r| Waiting {
            says: reply::says_write(&r.box_name, &r.repo, r.reads_only),
            headline: r.repo,
            since: r.asked.clone(),
            url: "/#gitq".into(),
            why: r.reason,
            id: r.id,
            asked: r.asked,
            box_name: r.box_name,
            ..Default::default()
        })
        .collect()
}

/// A disk ask with the two figures its row prints (`diskask::with_figures`).
pub(crate) type DiskAsk = (crate::diskask::Ask, Option<u64>, Option<u64>);

/// The disk asks the owner can be asked now: waiting, and above the allowance the box has
/// ([`crate::diskask::open_above`]). The headline is the whole sentence the owner decides on.
pub(crate) fn disks(asks: Vec<DiskAsk>) -> Vec<Waiting> {
    asks.into_iter()
        .filter(|(a, now, _)| crate::diskask::open_above(a, *now))
        .map(|(a, now, using)| Waiting {
            says: reply::says_disk(&a.box_name, a.mb, now.unwrap_or_default()),
            headline: crate::diskask::headline(&a, now.unwrap_or_default(), using),
            since: a.asked.clone(),
            // The board, where its card carries the buttons: there is no panel to open.
            url: "/".into(),
            why: a.why,
            disk: Some(DiskRef {
                id: a.id.clone(),
                mb: a.mb,
            }),
            id: a.id,
            asked: a.asked,
            box_name: a.box_name,
            ..Default::default()
        })
        .collect()
}

/// The permission prompts the Inbox can answer now (`permask::fleet_prompts`, which already dropped
/// a dead session's, an answered one and one over the cap): the box's turn is stopped on each until
/// somebody answers, here or in its terminal.
pub(crate) fn prompts(prompts: Vec<crate::permask::Prompt>) -> Vec<Waiting> {
    prompts
        .into_iter()
        .map(|p| Waiting {
            says: match (p.is_question(), p.is_plan()) {
                (true, _) => reply::says_question(&p.box_name, &p.headline()),
                (_, true) => reply::says_plan(&p.box_name, &p.headline()),
                _ => reply::says_permission(&p.box_name, &p.headline()),
            },
            headline: p.headline(),
            since: p.asked.clone(),
            url: format!("/#box={}", p.box_name),
            permission: Some(PermissionRef {
                rule_lines: p.rule_lines(),
                tool: p.tool,
                input: p.input,
                rules: p.rules,
                agent: p.agent,
            }),
            id: p.id,
            asked: p.asked,
            box_name: p.box_name,
            ..Default::default()
        })
        .collect()
}

/// The asks to change a standing rule that the owner has not answered (`box_rules::fleet_rule_asks`).
/// The box works on meanwhile, as it does on a question.
pub(crate) fn rules(asks: Vec<crate::box_rules::RuleAsk>) -> Vec<Waiting> {
    asks.into_iter()
        .filter(|a| a.proposal.state == "waiting")
        .map(|a| {
            let p = a.proposal;
            Waiting {
                says: reply::says_rule(&a.box_name, &p.change, &p.scope, &p.text, &a.before),
                headline: rule_headline(&p.change, &p.scope, &p.text, &a.before, p.ids.len()),
                since: p.at.clone(),
                url: format!("/#box={}", a.box_name),
                why: p.reason,
                rule: Some(RuleRef {
                    change: p.change,
                    ids: p.ids,
                    before: a.before,
                    text: p.text,
                    scope: p.scope,
                }),
                id: p.id,
                asked: p.at,
                box_name: a.box_name,
                ..Default::default()
            }
        })
        .collect()
}

/// A rule ask's one line: what it would do, with the rule's text, which is the box's words.
fn rule_headline(change: &str, scope: &str, text: &str, before: &[String], of: usize) -> String {
    let was = before.first().map(String::as_str).unwrap_or("");
    match change {
        "add" if scope == "repo" => format!("Add a rule for every box of its repo: {text}"),
        "add" if scope == "person" => format!("Add a rule for every box in every repo: {text}"),
        "widen" if scope == "person" => format!("Keep a rule in every box of every repo: {was}"),
        "widen" => format!("Keep a rule in every box of its repo: {was}"),
        "add" => format!("Add a standing rule: {text}"),
        "edit" => format!("Change a standing rule to: {text}"),
        "retract" if !was.is_empty() => format!("Retract a standing rule: {was}"),
        "retract" => "Retract a standing rule".to_string(),
        "merge" => format!("Merge {of} standing rules into: {text}"),
        other => format!("Change its standing rules ({other})"),
    }
}

/// The ask a rule row was drawn from (`box_rules::RuleAsk`). Its Accept and Decline send back
/// only the row's ref (`POST /api/queue/:ref`), which names the ask's id: an ask is one record in
/// the box's log that nothing rewrites, so the id is the whole of what the owner saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleRef {
    /// `add`, `edit`, `retract` or `merge`.
    pub change: String,
    /// The rules it is about, none for an add.
    pub ids: Vec<String>,
    /// The text each of those has now.
    pub before: Vec<String>,
    /// The text it asks for; empty for a retract.
    pub text: String,
    /// For an add: `box` or `repo`.
    pub scope: String,
}

/// The permission prompt a row was drawn from (`permask::Prompt`), for the row's three buttons.
///
/// `tool`, `input` and `rules` are echoed back **unchanged** in the answer
/// (`POST /api/queue/:ref`): the answer is refused unless they are what the box's ask
/// says now, and the plugin applies it only when they are what the engine is asking about.
/// `rule_lines` is how the rules read, for "Always allow" to say what it saves; empty means the
/// engine offered no rule, and the row offers no "always".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PermissionRef {
    pub tool: String,
    pub input: serde_json::Value,
    pub rules: Vec<serde_json::Value>,
    pub rule_lines: Vec<String>,
    /// The subagent whose call it is; empty for the main conversation.
    pub agent: String,
}

/// The ask a disk row was drawn from: its size is echoed back by its buttons (`diskask::decide`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiskRef {
    pub id: String,
    pub mb: u64,
}
