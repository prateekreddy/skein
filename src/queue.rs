//! One queue, many sources: everything that stopped and is waiting on you (docs/decisions/surfaces-are-designed-from-five-jobs.md).
//!
//! # Why one list
//!
//! A box awaiting your answer, a failing check and a box's request are the same thing to the person
//! looking at them — work that stopped and is waiting on them. Merging separate lists in a template
//! would leave **orderings that disagree**: whichever list you looked at first would decide what
//! seemed most urgent. So the merge is here, server-side, and there is one comparator.
//!
//! # The rule: rank by what a row is waiting for, never by which subsystem produced it
//!
//! [`Need`] is the ladder every source is mapped onto, with the argument for each mapping written
//! at the arm rather than implied by a number.
//!
//! # Not on the board's tick
//!
//! `signal.rs` declares what a board tick spends and `tests/board_cost.rs` measures it. This is a
//! surface function, asked when a surface renders, so asking it never adds a fork to the tick.
//! That is why it lives beside `load_views` rather than inside it.

use crate::board::BoxView;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What a row is waiting for, which is the only thing its position depends on.
///
/// Ordered: lower needs you sooner. The numbers are the box tiers `board::load_views` already sorts
/// by, so a board and a queue cannot disagree about a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Need {
    /// It is asking you something, or it broke. Nothing happens until you answer.
    You = 0,
    /// It finished, or it is waiting for you to look. Nothing is burning; something is owed.
    YourAttention = 1,
    /// The machine is working. Nothing is owed.
    Machine = 3,
    /// Over, and nobody is waiting.
    Quiet = 4,
    /// Not talking, or set aside.
    Gone = 5,
}

/// What produced a row. Carried for rendering and for filtering — **never** for ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Box,
    /// A failing health check.
    ///
    /// In the **same** queue rather than a panel of its own, because a fleet whose substrate will
    /// not install is not a quiet fleet — it is a fleet that needs you, and putting that somewhere
    /// else is how a first run looks like nothing happening. docs/decisions/surfaces-are-designed-from-five-jobs.md makes the same point about the
    /// first-run surface: the blocked state is the board, not a different page.
    Setup,
    /// A box's question for you, asked with `skein_ask_person` (`crate::asks`).
    ///
    /// Its own arm rather than a box row, because it is not the box's turn state: the box goes on
    /// working while it waits, and the question is a file on its own, answered on its own.
    Question,
    /// A box asking for a package to be installed for the fleet (`crate::substrate`).
    Package,
    /// A box asking to write to a repository that is not its own (`crate::gitgate`).
    GitWrite,
    /// A box asking for a bigger disk allowance (`crate::diskask`), approved or denied on the row
    /// itself: there is no panel for it, and the box-settings field is the same setting.
    Disk,
    /// A Claude Code permission prompt open in a box's terminal, carried out by skein's plugin
    /// (`crate::permask`), answered on the row itself: allow once, allow always, or deny. The
    /// terminal can still answer it, and whichever answers first is the answer.
    Permission,
    /// A box asking to change a standing rule it may not change itself, or to add one for every
    /// box of its repo (`crate::box_rules`), accepted or declined on the row itself (SKEIN-1646).
    Rule,
    /// CI on a repository's default branch: red at a commit, or unreadable (`crate::ci`,
    /// SKEIN-1554). Nothing to answer; a later commit whose checks pass clears it.
    Ci,
    /// A request queue skein could not read (SKEIN-1567): the questions, package, write-access or
    /// disk requests, or one box's permission prompts or rule asks (SKEIN-1941), or one box's
    /// requests whose copies skein cannot read, or the refs answers are sent by (SKEIN-1947). Its
    /// own row because an unread queue is not an empty one: anything waiting in it is missing from
    /// the list, or cannot be answered, and the board must not read as calm while it is.
    Unread,
    /// The fleet's login for a runtime, found dead (`fleet::expired_logins`, state `expired`) or
    /// stale (`fleet::stale_logins`, state `stale`): every box is handed that login when it starts,
    /// so until it is renewed a box that starts or restarts may have none that works.
    /// Not a check, so it was no row, and [`standing`] said calm over the Inbox's "Sign in" item
    /// (SKEIN-1961). The page draws its "Sign in" item from this row (`loginItems`), the same read
    /// the headline counts, so the two agree while a login dies and comes back (SKEIN-1964).
    Login,
    /// Which GitHub identity acts for a repository nobody has chosen one for
    /// (`gitgate::identity_questions`, SKEIN-2031): the owner picks one or says none does, on the
    /// row itself. A question and not a [`Source::Setup`] fault, because the repository's boxes run
    /// without one.
    Identity,
}

/// One thing waiting on you.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub source: Source,
    pub need: Need,
    /// The repo this belongs to. Empty for a box that belongs to none.
    ///
    /// Grouping by it is not decoration: at two repos it is, at eight it *is* the board.
    pub repo: String,
    /// The box's name, or the failing check's.
    pub name: String,
    /// One line saying what it is.
    pub headline: String,
    /// The state word a surface renders — a box's, or the request's.
    pub state: String,
    /// How long it has been in this state, in seconds, when that is knowable.
    ///
    /// The tie-break inside a rank, oldest first: the thing that has been waiting longest is the
    /// thing most likely to have been forgotten. `None` sorts last, because "we do not know how long"
    /// is not evidence of urgency.
    pub waiting_secs: Option<i64>,
    /// Where a surface sends someone who clicks it.
    pub url: String,
    /// What would clear it, when the row is something a person fixes rather than answers.
    ///
    /// Carried on the row rather than looked up, for the reason `health::unsatisfied` takes it as an
    /// argument: a fault with no way out cannot be written without noticing, and a fault whose way
    /// out is on another screen may as well not have one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fix: String,
    /// What leaving it costs, beside `fix` (SKEIN-1839): a failed check's
    /// [`crate::health::HealthCheck::if_declined`], carried for the reason `fix` is. Empty on every
    /// row that is not a failed check.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub if_declined: String,
    /// Which dialog is holding a box, from `BoxView::blocked_kind`: `question` is the agent's own
    /// question on its screen, which only its terminal can answer. Empty on every other row.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blocked: String,
    /// A box's last message while it waits on you ([`crate::board::BoxView::last_said`],
    /// SKEIN-2028), or once its turn is over (SKEIN-2085). Empty on every other row.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_said: String,
    /// Which finish a box whose turn is over is at ([`crate::board::BoxView::finish`]): what the
    /// Inbox sends back when it answers or dismisses the box. Empty on every other row.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub finish: String,
    /// Whether that finish was answered or dismissed already (`crate::seen`), so the Inbox does not
    /// list the box as waiting for its owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aside: bool,
    /// The box's own reason for a request, in its own words. Shown escaped, as plain text, and
    /// never as the cockpit's: nothing checked it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The id of the request a row was drawn from (a question, a package, write access, a disk
    /// ask): what the Inbox matches the request's record by. Its answer is sent by `ref`, which
    /// names this id. Empty on every other row.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// When the box asked, as it wrote it: where the Inbox reads "Leading up to this" back from
    /// (`transcript::read_transcript_before`). Empty on every row not drawn from a request.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asked: String,
    /// What a disk ask's Approve and Deny send back: the ask the row was drawn from. Absent on
    /// every other row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskRef>,
    /// What a permission prompt's answer sends back, and what its row shows beyond the headline.
    /// Absent on every other row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<PermissionRef>,
    /// What a box's ask to change a standing rule would change, for its item to show before and
    /// after. Absent on every other row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<RuleRef>,
    /// The short ref every answer to this row is sent back by, `POST /api/queue/:ref`
    /// (`crate::reply`): never given to another row, across restarts too. Empty on a row nobody
    /// answers (a box, a failed check, CI), and on one whose ref could not be kept.
    #[serde(rename = "ref", skip_serializing_if = "String::is_empty")]
    pub r#ref: String,
    /// The row as one sentence that stands on its own, naming the box and what it asks: what a
    /// surface with no card to draw (a chat) says. Empty on every row nobody answers.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub says: String,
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

/// What the board is, as one value.
///
/// **Three states most tools botch** (docs/decisions/surfaces-are-designed-from-five-jobs.md), and they are three because they need different words,
/// not because a count happens to be zero. A dashboard that looks the same whether or not anything
/// is wrong has failed at its only job — so "nothing needs you" is a state to render, not an empty
/// list to fall through to.
///
/// **It is the page's headline, and the page has no other** (SKEIN-1961). The Inbox's sub-heading
/// and the tab title read this value off `/api/queue` and the stream's `queue` event, and count
/// nothing themselves: a page that counted the rows said "N need you" over every box in the fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "standing", rename_all = "kebab-case")]
pub enum Standing {
    /// Something is not set up, and until it is, the fleet cannot do the thing you came for. First,
    /// because everything below it is downstream of this being wrong. `rows` is every item the
    /// Inbox lists, the `faults` among them, so the tab can count the same items in either state.
    SetupIncomplete { faults: usize, rows: usize },
    /// Work has stopped and is waiting on you.
    NeedsYou { rows: usize },
    /// Nothing is waiting. **Said, not implied.**
    Calm,
}

/// The board's standing, from the queue it would render.
///
/// Derived from the rows rather than computed beside them, so the headline and the list cannot
/// disagree — which is the failure a separate "all clear" banner invites.
///
/// **It counts what the Inbox lists** ([`is_an_item`]), held to the page's own `inboxItems` by
/// `cockpit::tests::the_headline_counts_what_the_inbox_lists`. Counting every row it was handed
/// said a fleet needed you over a list that showed nothing.
pub fn standing(rows: &[Row]) -> Standing {
    let faults = rows.iter().filter(|r| r.source == Source::Setup).count();
    let items = rows.iter().filter(|r| is_an_item(r, rows)).count();
    match (faults, items) {
        (0, 0) => Standing::Calm,
        (0, rows) => Standing::NeedsYou { rows },
        (faults, rows) => Standing::SetupIncomplete { faults, rows },
    }
}

/// Whether `row` is one of the Inbox's items: whether it waits on you, said once.
///
/// - A box only when it [`Need::You`]. A box that ended its turn ([`Need::YourAttention`]) or is
///   working is listed too, in a group of its own under these with a count of its own
///   (SKEIN-2085, `inboxBoxes` in cockpit/src/inbox.mjs): nothing has stopped on it, so it is not
///   in this count or the tab title's.
/// - A box blocked on a permission prompt is not counted beside the prompt's own row: it is the
///   same ask, which the prompt's row answers. Only its terminal does when the plugin's copy is
///   missing, and then the box row is the item. The same for a box blocked on its own question
///   dialog beside that dialog's row (SKEIN-1369).
/// - Every other source is a request, a fault or an unread queue, each of which is [`Need::You`].
fn is_an_item(row: &Row, rows: &[Row]) -> bool {
    match row.source {
        Source::Box => {
            let question = |p: &Row| {
                p.permission
                    .as_ref()
                    .is_some_and(|q| q.tool == crate::permask::QUESTION_TOOL)
            };
            let answers_it = |p: &Row| {
                p.source == Source::Permission
                    && p.name == row.name
                    && match row.blocked.as_str() {
                        "permission" => !question(p),
                        "question" => question(p),
                        _ => false,
                    }
            };
            row.need == Need::You && !rows.iter().any(answers_it)
        }
        _ => row.need == Need::You,
    }
}

/// A box's rank, which is the tier the board already computed.
///
/// Read from `BoxView::tier` rather than re-derived, because two ladders for one box is exactly the
/// disagreement this module exists to prevent — and the board's is the one people have been reading.
fn need_of_box(view: &BoxView) -> Need {
    match view.tier {
        0 => Need::You,
        1 => Need::YourAttention,
        3 => Need::Machine,
        4 => Need::Quiet,
        _ => Need::Gone,
    }
}

/// Everything waiting on you, most urgent first.
///
/// The comparator is `(need, how long it has waited, name)` and nothing else. Source is not in it,
/// which is the point: two rows that need you equally sort by how long they have been ignored, not
/// by which half of skein produced them.
pub fn who_needs_you() -> Vec<Row> {
    who_needs_you_from(&crate::board::load_views())
}

/// [`who_needs_you`] over a board already read: the event stream's producer has just computed one
/// for the board rows it sends, and reading the fleet twice a tick to build the Inbox beside them
/// would double the most expensive thing skein does.
pub fn who_needs_you_from(views: &[BoxView]) -> Vec<Row> {
    // Setup first, and in the same list. A failing check is not a footnote beside the work — it is
    // the reason there is no work, and it carries the line that clears it.
    let report = crate::health::health_report();
    let mut rows: Vec<Row> = report
        .checks()
        .into_iter()
        .filter(|(_, check)| check.is_fault())
        .map(|(name, check)| Row {
            source: Source::Setup,
            r#ref: String::new(),
            says: String::new(),
            need: Need::You,
            repo: String::new(),
            name: name.to_string(),
            // The failing part alone where the diagnosis also says what holds (SKEIN-1298): the
            // Inbox leads with what is wrong, as the banner does.
            headline: match check.problem.is_empty() {
                true => check.detail.clone(),
                false => check.problem.clone(),
            },
            state: "unsatisfied".into(),
            // A check has not been "waiting" — it is simply wrong, and inventing an age for it would
            // put it in the tie-break against boxes on a number that means nothing.
            waiting_secs: None,
            url: "/#health".into(),
            fix: check.fix.clone(),
            if_declined: check.if_declined.clone(),
            blocked: String::new(),
            last_said: String::new(),
            finish: String::new(),
            aside: false,
            disk: None,
            permission: None,
            rule: None,
            why: String::new(),
            id: String::new(),
            asked: String::new(),
        })
        .collect();
    rows.extend(
        report
            .expired_logins
            .iter()
            .map(|dead| login_row(&dead.runtime, &dead.expired_at)),
    );
    rows.extend(
        report
            .stale_logins
            .iter()
            .map(|stale| stale_login_row(&stale.runtime, &stale.says, &stale.worked_until)),
    );

    let repo_of: HashMap<String, String> = views
        .iter()
        .map(|v| (v.name.clone(), v.repo.clone()))
        .collect();
    let aside = crate::seen::aside(
        &views
            .iter()
            .map(|v| crate::seen::Finish {
                name: &v.name,
                finish: &v.finish,
                working: matches!(v.state.as_str(), "working" | "compacting"),
            })
            .collect::<Vec<_>>(),
    );
    rows.extend(views.iter().map(|v| Row {
        aside: aside.contains(&v.name),
        ..box_row(v)
    }));
    // The decision inbox: every request a box made of you, in the same list and ranked by the same
    // comparator. Each queue is read by the `list` its own panel's reader wraps, so the inbox and
    // the panel cannot disagree about what is waiting; but here a read that fails is kept as the
    // error it is, because the panels' readers turn it into an empty list (SKEIN-1567).
    let lists = lock_decision_lists().get(Instant::now(), DECISIONS_FRESH, || {
        let sandbox = crate::place::fleet_sandbox();
        (
            crate::asks::list(&sandbox),
            crate::substrate::list(&sandbox).map(crate::substrate::merged_cards),
            crate::gitgate::list(&sandbox),
            crate::diskask::list(&sandbox).map(crate::diskask::with_figures),
            crate::permask::fleet_prompts(),
            crate::box_rules::fleet_rule_asks(),
            crate::outbox::fleet_unreadable(crate::request::is_a_kind),
        )
    });
    rows.extend(request_rows(lists, &repo_of));
    // A red default branch: read from what the server's GitHub tick kept, so asking costs one small
    // file and no network. CI skein cannot read is no row (`crate::ci`'s module doc says why).
    rows.extend(ci_rows(crate::ci::alerts()));
    rows.extend(identity_rows(crate::gitgate::identity_questions()));
    rows.extend(refused_tracker_rows(crate::tracking::refused_revocations()));
    // Every row the owner answers gets the ref its answer is sent back by (`crate::reply`), and
    // when none can be given, a row says why rather than the answers going quietly (SKEIN-1947).
    let refs_unread = give_refs(&mut rows);
    rows.extend(refs_unread);

    rows.sort_by(by_need);
    rows
}

/// The order of the Inbox: by need, then longest-waiting first and unknown last ("we do not know how
/// long" is not evidence of urgency, and putting it first would make every row with a missing
/// timestamp shout), then by name.
fn by_need(a: &Row, b: &Row) -> std::cmp::Ordering {
    a.need
        .cmp(&b.need)
        .then(waited(b).cmp(&waited(a)))
        .then(a.name.cmp(&b.name))
}

/// The kinds the owner answers through `POST /api/queue/:ref`, each by its row's ref.
pub fn answerable(source: Source) -> bool {
    matches!(
        source,
        Source::Question
            | Source::Package
            | Source::GitWrite
            | Source::Disk
            | Source::Permission
            | Source::Rule
    )
}

/// Give every answerable row its ref (`crate::reply::give_refs`), keyed by its source as the wire
/// spells it, its box and its request's id.
///
/// **Refs that cannot be kept are a row saying so** (SKEIN-1947). The refs live in one file
/// (`reply::refs_path`); when it cannot be read or written, every answerable row is left without
/// a ref, and the Inbox offers no answer for a row with none. Only logged, that read as a list of
/// requests nobody could answer, with no word why. The row names the file and the error, and is
/// [`Need::You`] as an unread queue is: every request listed is waiting on an answer it cannot get.
pub(crate) fn give_refs(rows: &mut [Row]) -> Option<Row> {
    let at: Vec<usize> = (0..rows.len())
        .filter(|&i| {
            answerable(rows[i].source) && !rows[i].id.is_empty() && !rows[i].name.is_empty()
        })
        .collect();
    let keys: Vec<crate::reply::Key> = at
        .iter()
        .map(|&i| {
            let kind = serde_json::to_value(rows[i].source)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            (kind, rows[i].name.clone(), rows[i].id.clone())
        })
        .collect();
    let refs = match crate::reply::give_refs(&keys) {
        Ok(refs) => refs,
        Err(why) => {
            let mut row = unread_rows(vec![Unread {
                queue: "the refs answers are sent by",
                from: None,
                error: why,
            }])
            .pop()?;
            row.if_declined = "Every request is still listed, but none of them can be answered \
                               here until that file can be read. The Inbox reads it again every \
                               few seconds, and this row goes once a read succeeds."
                .into();
            return Some(row);
        }
    };
    for (i, r) in at.into_iter().zip(refs) {
        rows[i].r#ref = r;
    }
    None
}

/// How long the three request queues read for the decision inbox stay good.
///
/// Each read is an exec into the sandbox, and `/api/queue` is asked by `/v2` on every stream event
/// as well as by the board's own poll — so without this, a busy stream multiplied three execs by
/// every event. Five seconds is shorter than any panel's poll, so a request is never later on the
/// inbox than it is on its own panel; and a decision recorded through the cockpit clears it at once
/// ([`forget_decisions`]), so an answered card does not linger for the window.
pub const DECISIONS_FRESH: Duration = Duration::from_secs(5);

/// One queue as read: its requests, or why it could not be read.
type Read<T> = Result<Vec<T>, String>;

pub(crate) type DecisionLists = (
    Read<crate::asks::Ask>,
    Read<crate::substrate::Request>,
    Read<crate::gitgate::Request>,
    Read<DiskAsk>,
    PerBox<crate::permask::Prompt>,
    PerBox<crate::box_rules::RuleAsk>,
    // Each box's requests skein copied and cannot read, and why no box's copies, or no box's
    // outbox, could be listed (`outbox::fleet_unreadable`, SKEIN-1947, SKEIN-1949, SKEIN-1952).
    crate::outbox::FleetUnread,
);

/// A queue read box by box: what was read, and each box that could not be, with why (SKEIN-1941).
type PerBox<T> = (Vec<T>, Vec<(String, String)>);

/// One queue skein could not read, for [`unread_rows`]: which queue, the box it is that box's
/// part of (`None` for the whole fleet's), and why.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unread {
    pub queue: &'static str,
    pub from: Option<String>,
    pub error: String,
}

/// Every request's row, and a row for each queue that could not be read.
///
/// **An unreadable queue is not an empty one** (SKEIN-1567). Read as empty, a fleet sandbox that
/// stopped answering showed "Nothing needs you right now" while questions waited in it. So a failed
/// read becomes a [`Source::Unread`] row ([`unread_rows`]), and the queues that did read are shown
/// beside it as usual.
pub(crate) fn request_rows(lists: DecisionLists, repo_of: &HashMap<String, String>) -> Vec<Row> {
    let (asks, packages, writes, disks, prompts, rule_asks, copies) = lists;
    let mut unread = Vec::new();
    let asks = readable("questions", asks, &mut unread);
    let packages = readable("package requests", packages, &mut unread);
    let writes = readable("write-access requests", writes, &mut unread);
    let disks = readable("disk requests", disks, &mut unread);
    let prompts = per_box("permission prompts", prompts, &mut unread);
    let rule_asks = per_box("requests to change rules", rule_asks, &mut unread);
    // A request whose copy cannot be read is missing from whichever of the queues above is its
    // kind's, so it is named by its box and file, not by a queue (SKEIN-1947).
    // When no box's copies can be listed, every box's requests are missing, and the row names
    // the directory (SKEIN-1949). When the fleet's outbox cannot be listed, no box's new request
    // is copied, so none reaches any queue, and the row names that directory (SKEIN-1952).
    let crate::outbox::FleetUnread {
        outbox,
        copies,
        boxes,
    } = copies;
    unread.extend(outbox.map(|error| Unread {
        queue: "every box's new requests",
        from: None,
        error,
    }));
    unread.extend(copies.map(|error| Unread {
        queue: "every box's requests",
        from: None,
        error,
    }));
    per_box::<()>("requests", (Vec::new(), boxes), &mut unread);
    let mut rows = decisions(asks, packages, writes, repo_of);
    rows.extend(disk_decisions(disks, repo_of));
    rows.extend(permission_decisions(prompts, repo_of));
    rows.extend(rule_decisions(rule_asks, repo_of));
    rows.extend(unread_rows(unread));
    rows
}

/// A queue's requests, or none with its error kept in `unread` under `label`.
fn readable<T>(label: &'static str, read: Read<T>, unread: &mut Vec<Unread>) -> Vec<T> {
    read.unwrap_or_else(|error| {
        unread.push(Unread {
            queue: label,
            from: None,
            error,
        });
        Vec::new()
    })
}

/// A queue read box by box: what was read, with each box that could not be kept in `unread` under
/// `label` and that box's name. One box's failure names that box, not the fleet.
fn per_box<T>(label: &'static str, read: PerBox<T>, unread: &mut Vec<Unread>) -> Vec<T> {
    let (got, failed) = read;
    unread.extend(failed.into_iter().map(|(name, error)| Unread {
        queue: label,
        from: Some(name),
        error,
    }));
    got
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// One [`Source::Unread`] row per distinct error, naming every queue it kept from being read: a
/// fleet sandbox that is down fails all four reads the same way, and that is one thing to say, not
/// four. A box's own part of a queue is named with the box ("permission prompts from web-two"),
/// and boxes that failed one queue the same way are named together. [`Need::You`], for the reason a
/// failed check is: what it hides may be waiting on you.
pub(crate) fn unread_rows(unread: Vec<Unread>) -> Vec<Row> {
    // Each error, and under it each queue in the order first seen with the boxes it failed for.
    type Queues = Vec<(&'static str, Vec<String>)>;
    let mut by_error: Vec<(String, Queues)> = Vec::new();
    for u in unread {
        // The first line is the reason; a read's error can go on with a command's whole output.
        let e = u
            .error
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("it did not say why");
        let queues = match by_error.iter_mut().position(|(seen, _)| seen == e) {
            Some(i) => &mut by_error[i].1,
            None => {
                by_error.push((e.to_string(), Vec::new()));
                &mut by_error.last_mut().expect("just pushed").1
            }
        };
        let boxes = match queues.iter().position(|(q, _)| *q == u.queue) {
            Some(i) => &mut queues[i].1,
            None => {
                queues.push((u.queue, Vec::new()));
                &mut queues.last_mut().expect("just pushed").1
            }
        };
        boxes.extend(u.from);
    }
    by_error
        .into_iter()
        .map(|(e, queues)| {
            // Queues that failed for the same boxes are said once with them: "permission prompts
            // and requests to change rules from web-two".
            let mut same: Vec<(Vec<String>, Vec<String>)> = Vec::new();
            for (queue, boxes) in queues {
                match same.iter_mut().find(|(_, b)| *b == boxes) {
                    Some((qs, _)) => qs.push(queue.to_string()),
                    None => same.push((vec![queue.to_string()], boxes)),
                }
            }
            let parts: Vec<String> = same
                .into_iter()
                .map(|(queues, boxes)| match boxes.is_empty() {
                    true => and_list(&queues),
                    false => format!("{} from {}", and_list(&queues), and_list(&boxes)),
                })
                .collect();
            Row {
                source: Source::Unread,
                r#ref: String::new(),
                says: String::new(),
                need: Need::You,
                repo: String::new(),
                name: parts.join("; "),
                headline: format!("Could not read {}: {e}", and_list(&parts)),
                state: "unreadable".into(),
                waiting_secs: None,
                url: String::new(),
                fix: String::new(),
                if_declined: "Anything waiting there is missing from this list until it can be \
                              read. The Inbox reads it again every few seconds, and this row goes \
                              once a read succeeds."
                    .into(),
                blocked: String::new(),
                last_said: String::new(),
                finish: String::new(),
                aside: false,
                why: String::new(),
                id: String::new(),
                asked: String::new(),
                disk: None,
                permission: None,
                rule: None,
            }
        })
        .collect()
}

/// A disk ask with the two figures its row prints (`diskask::with_figures`).
pub(crate) type DiskAsk = (crate::diskask::Ask, Option<u64>, Option<u64>);

/// One row per disk ask the owner can be asked now: waiting, and above the allowance the box has
/// ([`crate::diskask::open_above`]). [`Need::You`], for the other requests' reason, and its row
/// is the whole sentence the owner decides on.
pub(crate) fn disk_decisions(asks: Vec<DiskAsk>, repo_of: &HashMap<String, String>) -> Vec<Row> {
    asks.into_iter()
        .filter(|(a, now, _)| crate::diskask::open_above(a, *now))
        .map(|(a, now, using)| Row {
            source: Source::Disk,
            r#ref: String::new(),
            says: crate::reply::says_disk(&a.box_name, a.mb, now.unwrap_or_default()),
            need: Need::You,
            repo: repo_of.get(&a.box_name).cloned().unwrap_or_default(),
            headline: crate::diskask::headline(&a, now.unwrap_or_default(), using),
            state: "waiting".into(),
            waiting_secs: seconds_since(&a.asked),
            // The board, where its card carries the buttons: there is no panel to open.
            url: "/".into(),
            fix: String::new(),
            if_declined: String::new(),
            blocked: String::new(),
            last_said: String::new(),
            finish: String::new(),
            aside: false,
            why: a.why,
            id: a.id.clone(),
            asked: a.asked,
            disk: Some(DiskRef { id: a.id, mb: a.mb }),
            permission: None,
            rule: None,
            name: a.box_name,
        })
        .collect()
}

/// One row per permission prompt the Inbox can answer now (`permask::fleet_prompts`, which already
/// dropped a dead session's, an answered one and one over the cap). [`Need::You`]: the box's turn
/// is stopped on it until somebody answers, here or in its terminal.
pub(crate) fn permission_decisions(
    prompts: Vec<crate::permask::Prompt>,
    repo_of: &HashMap<String, String>,
) -> Vec<Row> {
    prompts
        .into_iter()
        .map(|p| Row {
            source: Source::Permission,
            r#ref: String::new(),
            says: match (p.is_question(), p.is_plan()) {
                (true, _) => crate::reply::says_question(&p.box_name, &p.headline()),
                (_, true) => crate::reply::says_plan(&p.box_name, &p.headline()),
                _ => crate::reply::says_permission(&p.box_name, &p.headline()),
            },
            need: Need::You,
            repo: repo_of.get(&p.box_name).cloned().unwrap_or_default(),
            headline: p.headline(),
            state: "waiting".into(),
            waiting_secs: seconds_since(&p.asked),
            url: format!("/#box={}", p.box_name),
            fix: String::new(),
            if_declined: String::new(),
            blocked: String::new(),
            last_said: String::new(),
            finish: String::new(),
            aside: false,
            why: String::new(),
            disk: None,
            permission: Some(PermissionRef {
                rule_lines: p.rule_lines(),
                tool: p.tool,
                input: p.input,
                rules: p.rules,
                agent: p.agent,
            }),
            rule: None,
            id: p.id,
            asked: p.asked,
            name: p.box_name,
        })
        .collect()
}

/// One row per box's ask to change a standing rule that the owner has not answered
/// (`box_rules::fleet_rule_asks`, the asks every box filed, read off the host; an answered one is
/// not a row). [`Need::You`]: nothing changes until the owner answers, though the box works on
/// meanwhile, as it does on a question.
pub(crate) fn rule_decisions(
    asks: Vec<crate::box_rules::RuleAsk>,
    repo_of: &HashMap<String, String>,
) -> Vec<Row> {
    asks.into_iter()
        .filter(|a| a.proposal.state == "waiting")
        .map(|a| {
            let repo = repo_of.get(&a.box_name).cloned().unwrap_or_default();
            let p = a.proposal;
            Row {
                source: Source::Rule,
                r#ref: String::new(),
                says: crate::reply::says_rule(&a.box_name, &p.change, &p.scope, &p.text, &a.before),
                need: Need::You,
                headline: rule_headline(&p.change, &p.scope, &p.text, &a.before, p.ids.len()),
                repo,
                state: "waiting".into(),
                waiting_secs: seconds_since(&p.at),
                url: format!("/#box={}", a.box_name),
                fix: String::new(),
                if_declined: String::new(),
                blocked: String::new(),
                last_said: String::new(),
                finish: String::new(),
                aside: false,
                why: p.reason,
                disk: None,
                permission: None,
                rule: Some(RuleRef {
                    change: p.change,
                    ids: p.ids,
                    before: a.before,
                    text: p.text,
                    scope: p.scope,
                }),
                id: p.id,
                asked: p.at,
                name: a.box_name,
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

/// One value, read at most once per window.
///
/// The lock is held across the read, deliberately: two surfaces asking at once then share one read
/// instead of racing to make two.
struct Fresh<T> {
    held: Option<(Instant, T)>,
}

impl<T: Clone> Fresh<T> {
    const fn new() -> Self {
        Fresh { held: None }
    }

    fn get(&mut self, now: Instant, ttl: Duration, read: impl FnOnce() -> T) -> T {
        if let Some((at, value)) = &self.held {
            if now.saturating_duration_since(*at) < ttl {
                return value.clone();
            }
        }
        let value = read();
        self.held = Some((now, value.clone()));
        value
    }

    fn forget(&mut self) {
        self.held = None;
    }
}

/// [`crate::outbox::copies`] as the request lists were last read.
static LISTED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static DECISION_LISTS: Mutex<Fresh<DecisionLists>> = Mutex::new(Fresh::new());

/// A panic in one read must not wedge the inbox for the life of the server: the value is replaced
/// whole or not at all, so a poisoned lock holds nothing half-written.
///
/// Lists read before a box's latest request was copied are dropped here, whoever copied it.
fn lock_decision_lists() -> std::sync::MutexGuard<'static, Fresh<DecisionLists>> {
    let mut held = DECISION_LISTS.lock().unwrap_or_else(|e| e.into_inner());
    // Counted before the read that follows: what that read itself copies has the next one read
    // again, which costs a read, where a count taken after could pass over a request it missed.
    let copies = crate::outbox::copies();
    if LISTED_AT.swap(copies, std::sync::atomic::Ordering::SeqCst) != copies {
        held.forget();
    }
    held
}

/// Drop the cached request queues, so the next `/api/queue` reads them again. Called by each route
/// that records a decision on one of them, and by each when it refuses one: a refusal is most often
/// "already answered", which says the cache is stale (SKEIN-1769).
///
/// And it marks the Inbox moved ([`take_moved`]), so the event stream's producer sends the page the
/// new list at its next turn: whatever made these lists stale changed the Inbox too (SKEIN-1523).
pub fn forget_decisions() {
    lock_decision_lists().forget();
    MOVED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Set by [`forget_decisions`], taken by the event stream's producer (`stream::queue_due`).
static MOVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether something the Inbox lists has moved since this was last asked; asking clears it. A box's
/// request copied since is one such thing, whichever reader's pass copied it (SKEIN-2051): the
/// outbox loop's, or a list's own (`asks::list` copies before it lists), which leaves that loop
/// nothing new to notice.
pub fn take_moved() -> bool {
    static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let copies = crate::outbox::copies();
    let copied = SEEN.swap(copies, std::sync::atomic::Ordering::SeqCst) != copies;
    MOVED.swap(false, std::sync::atomic::Ordering::SeqCst) || copied
}

/// CI's rows (`crate::ci`, SKEIN-1554): a red default branch, and nothing else. It is
/// [`Need::You`]: a red `master` is fixed before anything else (the owner, 2026-11-24). CI skein
/// cannot read is never an alert, so never a row (SKEIN-1920); its repository's page says it.
pub(crate) fn ci_rows(alerts: Vec<crate::ci::Alert>) -> Vec<Row> {
    alerts
        .into_iter()
        .map(|a| Row {
            source: Source::Ci,
            r#ref: String::new(),
            says: String::new(),
            need: Need::You,
            repo: a.repo,
            name: a.slug,
            headline: a.headline,
            state: "red".into(),
            waiting_secs: a.secs,
            url: a.url,
            fix: a.fix,
            if_declined: String::new(),
            blocked: String::new(),
            last_said: String::new(),
            finish: String::new(),
            aside: false,
            why: String::new(),
            id: String::new(),
            asked: String::new(),
            disk: None,
            permission: None,
            rule: None,
        })
        .collect()
}

/// A row for each repository waiting for its identity ([`Source::Identity`]), named and identified by
/// the repository. Its answer goes to the repository's settings (`POST /api/repos/:id/settings`), so
/// it has no ref.
pub(crate) fn identity_rows(asked: Vec<crate::gitgate::IdentityQuestion>) -> Vec<Row> {
    asked
        .into_iter()
        .map(|q| Row {
            source: Source::Identity,
            r#ref: String::new(),
            says: String::new(),
            need: Need::You,
            repo: String::new(),
            headline: crate::health::question_sentence(&q.says),
            state: "unchosen".into(),
            waiting_secs: None,
            url: format!("/#repo={}", q.repo),
            fix: "Pick the identity its boxes act as, or No identity if they need no GitHub \
                  access. Either can be changed later"
                .into(),
            if_declined: "Until you choose, its boxes get no GitHub token: they cannot push, use \
                          gh or reach a private repository. They start, run and commit as usual"
                .into(),
            blocked: String::new(),
            last_said: String::new(),
            finish: String::new(),
            aside: false,
            why: String::new(),
            id: q.repo.clone(),
            name: q.repo,
            asked: String::new(),
            disk: None,
            permission: None,
            rule: None,
        })
        .collect()
}

/// A row for each work-tracking connection whose Plane token its tracker refuses while old tokens
/// wait to be revoked there (`tracking::refused_revocations`, SKEIN-1351). A [`Source::Setup`] fault:
/// skein goes on by itself once a new token is saved, and the row goes then.
pub(crate) fn refused_tracker_rows(refused: Vec<crate::tracking::RefusedRevocations>) -> Vec<Row> {
    refused
        .into_iter()
        .map(|r| {
            let boxes = and_list(&r.boxes);
            let (tokens, agents) = match r.boxes.len() {
                1 => ("token", "agent"),
                _ => ("tokens", "agents"),
            };
            Row {
                source: Source::Setup,
                r#ref: String::new(),
                says: String::new(),
                need: Need::You,
                repo: String::new(),
                name: format!("work tracking {}", r.connection),
                headline: format!(
                    "{} refuses its connection's Plane token, so skein cannot revoke the old \
                     work-tracking {tokens} it gave {boxes}",
                    r.label
                ),
                state: "unsatisfied".into(),
                waiting_secs: None,
                url: "/#health".into(),
                fix: format!(
                    "Save a new Plane token for {} in Settings → Work tracking. skein then revokes \
                     the old {tokens} by itself. If you no longer use that tracker, revoke the \
                     {agents} {boxes} there by hand and remove the connection",
                    r.label
                ),
                if_declined: format!("The old {tokens} can still claim work at that tracker"),
                blocked: String::new(),
                last_said: String::new(),
                finish: String::new(),
                aside: false,
                why: String::new(),
                id: String::new(),
                asked: String::new(),
                disk: None,
                permission: None,
                rule: None,
            }
        })
        .collect()
}

/// A dead fleet login as a row ([`Source::Login`]), named by its runtime, with when it died in
/// `asked`.
pub(crate) fn login_row(runtime: &str, expired_at: &str) -> Row {
    Row {
        source: Source::Login,
        r#ref: String::new(),
        says: String::new(),
        need: Need::You,
        repo: String::new(),
        name: runtime.to_string(),
        headline: format!("The fleet's {runtime} login expired."),
        state: "expired".into(),
        // Like a check, it has not been "waiting": it is wrong, and its death date is in `asked`.
        waiting_secs: None,
        url: "/#health".into(),
        fix: "skein login".into(),
        if_declined: String::new(),
        blocked: String::new(),
        last_said: String::new(),
        finish: String::new(),
        aside: false,
        disk: None,
        permission: None,
        rule: None,
        why: String::new(),
        id: String::new(),
        asked: expired_at.to_string(),
    }
}

/// The fleet's login for a runtime that skein cannot vouch for (`fleet::StaleLogin`): its refresh
/// token has not died, but it last worked until `worked_until`, long enough ago that a box may have
/// refreshed since and replaced it. A [`Source::Login`] row like a dead one, with the state `stale`
/// and `says` as its headline, because the person's way out is the same sign-in and the sentence is
/// not.
pub(crate) fn stale_login_row(runtime: &str, says: &str, worked_until: &str) -> Row {
    Row {
        headline: says.to_string(),
        state: "stale".into(),
        ..login_row(runtime, worked_until)
    }
}

/// A box's row, carrying which dialog holds it.
///
/// `blocked` travels so a surface can tell a box asking a question on its own screen from one that
/// merely stopped: the first is a decision, and only its terminal can take the answer.
///
/// **A box row is never sent outside the cockpit** (SKEIN-1569): it gets no `ref` (a box is not
/// [`answerable`]) and no `says`, which are what a surface with no card to draw sends. A box that
/// ended its turn is the commonest row there is, 83 a day across the fleet with about 6% followed by
/// a prompt, so the cockpit lists it under what needs its owner and nothing carries it to a phone.
pub(crate) fn box_row(view: &BoxView) -> Row {
    Row {
        source: Source::Box,
        r#ref: String::new(),
        says: String::new(),
        need: need_of_box(view),
        repo: view.repo.clone(),
        name: view.name.clone(),
        headline: view.headline.clone().unwrap_or_default(),
        state: view.state.clone(),
        // From what it waits on; a box that gives no time for that, from its last report.
        waiting_secs: seconds_since(&view.waiting_since).or(view.age_secs),
        url: format!("/#box={}", view.name),
        fix: String::new(),
        if_declined: String::new(),
        blocked: view.blocked_kind.clone(),
        last_said: view.last_said.clone(),
        finish: view.finish.clone(),
        aside: false,
        disk: None,
        permission: None,
        rule: None,
        why: String::new(),
        id: String::new(),
        asked: String::new(),
    }
}

/// Every request a box has made of you that nobody has answered, one row each.
///
/// **What counts as waiting is the host's word, never the box's.** Each list arrives as its own
/// queue's reader returns it — `asks::list`, `substrate::list`, `gitgate::list` — and each of those
/// has already put the host's record over the box's file and called a request with no record
/// waiting or pending, whatever its file says. So this reads `state` as decided, and filters on
/// it, and does nothing else with it.
///
/// All three are [`Need::You`]: nothing happens on any of them until a person answers. A browser
/// fetch (`kind == "playwright"`) is left out, because it waits on skein rather than on you — the
/// package panel's badge leaves it out for the same reason.
///
/// `waiting_secs` is from `asked`, which the box wrote. It decides order only inside this rank, so
/// a box that back-dates its ask can put it first among the things waiting on you, and no higher.
pub(crate) fn decisions(
    asks: Vec<crate::asks::Ask>,
    packages: Vec<crate::substrate::Request>,
    writes: Vec<crate::gitgate::Request>,
    repo_of: &HashMap<String, String>,
) -> Vec<Row> {
    let repo = |name: &str| repo_of.get(name).cloned().unwrap_or_default();
    let mut rows = Vec::new();
    rows.extend(
        asks.into_iter()
            .filter(|a| a.state == "waiting")
            .map(|a| Row {
                source: Source::Question,
                r#ref: String::new(),
                says: crate::reply::says_question(&a.box_name, &a.question),
                need: Need::You,
                repo: repo(&a.box_name),
                headline: a.question,
                state: "waiting".into(),
                // A question that replaced another keeps that card's place (SKEIN-1517).
                waiting_secs: seconds_since(if a.since.is_empty() {
                    &a.asked
                } else {
                    &a.since
                }),
                url: "/#askq".into(),
                fix: String::new(),
                if_declined: String::new(),
                blocked: String::new(),
                last_said: String::new(),
                finish: String::new(),
                aside: false,
                disk: None,
                permission: None,
                rule: None,
                why: String::new(),
                id: a.id,
                asked: a.asked,
                name: a.box_name,
            }),
    );
    rows.extend(
        packages
            .into_iter()
            .filter(|r| r.is_pending() && r.kind != "playwright")
            .map(|r| Row {
                source: Source::Package,
                r#ref: String::new(),
                says: crate::reply::says_package(&r.box_name, &r.kind, &r.packages, &r.also),
                need: Need::You,
                repo: repo(&r.box_name),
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
                state: "waiting".into(),
                waiting_secs: seconds_since(&r.asked),
                url: "/#subq".into(),
                fix: String::new(),
                if_declined: String::new(),
                blocked: String::new(),
                last_said: String::new(),
                finish: String::new(),
                aside: false,
                disk: None,
                permission: None,
                rule: None,
                why: r.why,
                id: r.id,
                asked: r.asked,
                name: r.box_name,
            }),
    );
    rows.extend(writes.into_iter().filter(|r| r.is_pending()).map(|r| Row {
        source: Source::GitWrite,
        r#ref: String::new(),
        says: crate::reply::says_write(&r.box_name, &r.repo),
        need: Need::You,
        repo: repo(&r.box_name),
        headline: r.repo,
        state: "waiting".into(),
        waiting_secs: seconds_since(&r.asked),
        url: "/#gitq".into(),
        fix: String::new(),
        if_declined: String::new(),
        blocked: String::new(),
        last_said: String::new(),
        finish: String::new(),
        aside: false,
        disk: None,
        permission: None,
        rule: None,
        why: r.reason,
        id: r.id,
        asked: r.asked,
        name: r.box_name,
    }));
    rows
}

/// How long a row has waited, for comparison only. `None` becomes the smallest, so it sorts last
/// under the descending comparison above.
fn waited(row: &Row) -> i64 {
    row.waiting_secs.unwrap_or(i64::MIN)
}

fn seconds_since(rfc3339: &str) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(rfc3339).ok()?;
    Some((chrono::Utc::now() - at.with_timezone(&chrono::Utc)).num_seconds())
}

/// Does anything box `name` asked of the owner still wait for an answer? The rollout's "truly
/// idle" (`fleet::idle::truly`) is handed this by skein-server, so `fleet` does not read the queue. Read through the same
/// filters the Inbox ranks with ([`decisions`], [`disk_decisions`], [`permission_decisions`],
/// [`rule_decisions`]), so "waiting on you" cannot mean one thing in the Inbox and another here. A queue that cannot be
/// read is an error, not an empty list: an unreadable queue must not read as nothing waiting (the
/// Inbox draws it as a [`Source::Unread`] row for the same reason).
pub fn waits_on_owner(name: &str) -> Result<bool, String> {
    let sandbox = crate::place::fleet_sandbox();
    let no_repos = std::collections::HashMap::new();
    let mut rows = decisions(
        crate::asks::list(&sandbox)?,
        crate::substrate::list(&sandbox)?,
        crate::gitgate::list(&sandbox)?,
        &no_repos,
    );
    rows.extend(disk_decisions(
        crate::diskask::with_figures(crate::diskask::list(&sandbox)?),
        &no_repos,
    ));
    let unread = |what: &str, unread: Vec<(String, String)>| {
        let mut of_box = unread.into_iter().filter(|(b, _)| b == name);
        match of_box.next() {
            Some((_, e)) => Err(format!("{name}'s {what} could not be read: {e}")),
            None => Ok(()),
        }
    };
    let (prompts, missing) = crate::permask::fleet_prompts();
    unread("permission prompts", missing)?;
    rows.extend(permission_decisions(prompts, &no_repos));
    let (rule_asks, missing) = crate::box_rules::fleet_rule_asks();
    unread("requests to change rules", missing)?;
    rows.extend(rule_decisions(rule_asks, &no_repos));
    Ok(rows.iter().any(|r| r.name == name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(name: &str, tier: u8, secs: Option<i64>) -> Row {
        Row {
            source: Source::Box,
            r#ref: String::new(),
            says: String::new(),
            need: need_of_box(&BoxView {
                tier,
                ..Default::default()
            }),
            repo: "r".into(),
            name: name.into(),
            headline: String::new(),
            state: String::new(),
            waiting_secs: secs,
            url: String::new(),
            fix: String::new(),
            if_declined: String::new(),
            blocked: String::new(),
            last_said: String::new(),
            finish: String::new(),
            aside: false,
            disk: None,
            permission: None,
            rule: None,
            why: String::new(),
            id: String::new(),
            asked: String::new(),
        }
    }

    /// **A tracker that refuses its Plane token is one row, naming every box whose token waits on
    /// it and what lets skein go on** (SKEIN-1351). What would make it fail: a row per box, or one
    /// that is not counted as waiting on you.
    #[test]
    fn a_refused_plane_token_is_one_row_with_its_way_out() {
        let rows = refused_tracker_rows(vec![crate::tracking::RefusedRevocations {
            connection: "old".into(),
            label: "Old tracker".into(),
            boxes: vec!["web-a".into(), "web-b".into()],
        }]);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].headline.contains("web-a and web-b"), "{rows:?}");
        assert!(
            rows[0]
                .fix
                .starts_with("Save a new Plane token for Old tracker in Settings"),
            "{rows:?}"
        );
        assert_eq!(
            standing(&rows),
            Standing::SetupIncomplete { faults: 1, rows: 1 }
        );
    }

    fn ordered(mut rows: Vec<Row>) -> Vec<String> {
        rows.sort_by(by_need);
        rows.into_iter().map(|r| r.name).collect()
    }

    /// **What needs you is first, then what waited longest, then by name**, and an unknown age does
    /// not shout: it is the absence of evidence, not evidence of urgency.
    ///
    /// What would make it fail: [`by_need`] with any of its three parts turned round or left out.
    #[test]
    fn a_row_with_no_known_age_sorts_last_within_its_rank() {
        let rows = ordered(vec![
            boxed("working-long", 2, Some(9000)),
            boxed("unknown", 0, None),
            boxed("recent-b", 0, Some(5)),
            boxed("recent-a", 0, Some(5)),
            boxed("older", 0, Some(500)),
        ]);
        assert_eq!(
            rows,
            ["older", "recent-a", "recent-b", "unknown", "working-long"]
        );
    }

    /// **"Nothing needs you" is a state, not an empty list.**
    ///
    /// A dashboard that looks the same whether or not anything is wrong has failed at its only job,
    /// and the way that happens is the calm case being the absence of the busy one. So it is a value
    /// a surface has to render on purpose.
    #[test]
    fn a_quiet_fleet_says_so_rather_than_showing_nothing() {
        assert_eq!(standing(&[]), Standing::Calm);
        // A fleet full of working boxes is calm: the machine is busy and nothing is owed.
        assert_eq!(
            standing(&[boxed("working", 3, Some(1)), boxed("quiet", 4, Some(1))]),
            Standing::Calm
        );
        assert_eq!(
            standing(&[boxed("asking", 0, Some(1)), boxed("working", 3, Some(1))]),
            Standing::NeedsYou { rows: 1 }
        );
    }

    /// **A turn-end alone is not "needs you"** (SKEIN-1943). The owner's answer Q4a: a box that
    /// ended its turn is one quiet row and never reaches the phone, so a fleet of them is calm; an
    /// ask beside them still raises the standing, and is the only row counted.
    ///
    /// What would make it fail: `standing` counting `Need::YourAttention` again.
    #[test]
    fn a_fleet_of_turn_ends_is_calm_and_an_ask_still_needs_you() {
        let turn_ends = [boxed("ended-a", 1, Some(5)), boxed("ended-b", 1, Some(9))];
        assert_eq!(
            standing(&turn_ends),
            Standing::Calm,
            "a box that ended its turn raised the standing to needs-you"
        );
        let mut asked = turn_ends.to_vec();
        asked.push(boxed("asking", 0, Some(1)));
        assert_eq!(standing(&asked), Standing::NeedsYou { rows: 1 });
    }

    /// **A box stopped on its own question dialog is the dialog's row once that row is there, and
    /// a tool's prompt row does not stand in for it** (SKEIN-1369).
    ///
    /// What would make it fail: `is_an_item` leaving the box row in beside the dialog's row (the
    /// Inbox counts one ask twice), or letting any prompt row of the box hide it, so a box asking a
    /// question while an old tool prompt row lingers would vanish from the Inbox with nothing that
    /// answers its question.
    #[test]
    fn a_box_on_its_question_dialog_is_the_dialogs_row() {
        let mut asking = boxed("asking", 0, Some(1));
        asking.blocked = "question".into();
        let prompt_for = |tool: &str| {
            let mut p = boxed("asking", 0, Some(1));
            p.source = Source::Permission;
            p.permission = Some(PermissionRef {
                tool: tool.into(),
                input: serde_json::Value::Null,
                rules: Vec::new(),
                rule_lines: Vec::new(),
                agent: String::new(),
            });
            p
        };
        let tool_prompt = vec![asking.clone(), prompt_for("Bash")];
        assert_eq!(
            standing(&tool_prompt),
            Standing::NeedsYou { rows: 2 },
            "a tool's prompt row hid the box's question"
        );
        let dialog = vec![asking, prompt_for(crate::permask::QUESTION_TOOL)];
        assert_eq!(
            standing(&dialog),
            Standing::NeedsYou { rows: 1 },
            "a box's question counted beside the dialog row that answers it"
        );
    }

    /// **The standing counts what the Inbox lists, not every row** (SKEIN-1961).
    ///
    /// Every box in the fleet is a row; the Inbox lists a box only while it needs you. A box that
    /// ended its turn, finished, is working, is over or is gone is on the rail, and counting it put
    /// "1 needs you" over an Inbox that listed nothing. A box blocked on a permission prompt is the
    /// prompt's row, which the Inbox lists once.
    ///
    /// What would make this fail: [`standing`] counting `Need::YourAttention` again, counting every
    /// row, or counting a box's permission wait beside its prompt.
    #[test]
    fn the_standing_counts_only_what_the_inbox_lists() {
        let quiet: Vec<Row> = [1, 2, 3, 4, 5]
            .into_iter()
            .map(|tier| boxed(&format!("t{tier}"), tier, Some(1)))
            .collect();
        assert_eq!(
            standing(&quiet),
            Standing::Calm,
            "a fleet of boxes owing nothing read as needing you"
        );
        let mut asking = boxed("asking", 0, Some(1));
        asking.blocked = "permission".into();
        let mut prompt = boxed("asking", 0, Some(1));
        prompt.source = Source::Permission;
        let mut rows = quiet.clone();
        rows.push(asking.clone());
        assert_eq!(standing(&rows), Standing::NeedsYou { rows: 1 });
        rows.push(prompt);
        assert_eq!(
            standing(&rows),
            Standing::NeedsYou { rows: 1 },
            "a box's permission wait counted beside the prompt that answers it"
        );
    }

    /// Setup outranks everything, because everything below it is downstream of it being wrong.
    ///
    /// And it is in the **same** queue: a fleet whose substrate will not install is not a quiet
    /// fleet, and putting that on another page is how a first run looks like nothing happening.
    #[test]
    fn a_failing_check_is_the_headline_and_carries_its_fix() {
        let mut broken = boxed("asking", 0, Some(1));
        broken.source = Source::Setup;
        broken.fix = "skein login claude".into();
        assert_eq!(
            standing(&[broken.clone(), boxed("asking", 0, Some(1))]),
            Standing::SetupIncomplete { faults: 1, rows: 2 },
            "a fleet that is not set up reported as merely busy"
        );
        assert!(
            !broken.fix.is_empty(),
            "a fault whose way out is on another screen may as well not have one"
        );
    }

    /// **Each word a turn state's writers say ranks a box in the Inbox as it did before `done` went**
    /// (SKEIN-1523): through the board's own status (`state::box_status::derive`) and its tier, on
    /// a running box. The words are the ones `box_status` holds to their writers.
    ///
    /// What would make it fail: a tier moved or dropped from [`need_of_box`] with tier 2 (`working`
    /// or `ended` ranked as something else), or a written word whose status took another tier.
    #[test]
    fn the_words_the_plugin_and_the_engine_write_rank_a_box_as_they_did() {
        use crate::state::box_status::{derive, Live, Observed, NOT_REPORTING};
        for (turn, need) in [
            ("error", Need::You),
            ("blocked", Need::You),
            ("waiting", Need::YourAttention),
            ("working", Need::Machine),
            ("compacting", Need::Machine),
            ("ended", Need::Quiet),
            (NOT_REPORTING, Need::Quiet),
        ] {
            let shown = derive(&Observed {
                turn: turn.into(),
                live: Live::Running,
                last_seen_secs: None,
                starting: false,
                start_failure: None,
                failed_after_up: false,
            });
            assert_eq!(
                need_of_box(&BoxView {
                    tier: shown.tier,
                    ..Default::default()
                }),
                need,
                "{turn}"
            );
        }
    }

    /// A box's rank is the board's tier, not a second ladder.
    ///
    /// Two ladders for one box is the disagreement this whole module exists to prevent, and the
    /// board's is the one people have been reading.
    #[test]
    fn a_boxs_rank_is_the_one_the_board_already_sorts_by() {
        for (tier, need) in [
            (0, Need::You),
            (1, Need::YourAttention),
            (3, Need::Machine),
            (4, Need::Quiet),
            (5, Need::Gone),
            (9, Need::Gone),
        ] {
            assert_eq!(
                need_of_box(&BoxView {
                    tier,
                    ..Default::default()
                }),
                need,
                "tier {tier}"
            );
        }
    }

    /// One question as the list script prints it: the box stamped from its directory, and every
    /// other field the box's own.
    fn listed(id: &str, extra: serde_json::Value) -> String {
        let mut ask = serde_json::json!({
            "id": id,
            "box": "web-main",
            "question": "keep the table?",
            "options": ["Keep it", "Drop it"],
            "asked": "2026-10-30T10:00:00Z",
        });
        if let serde_json::Value::Object(more) = extra {
            ask.as_object_mut().unwrap().extend(more);
        }
        serde_json::json!([ask]).to_string()
    }

    fn inbox(asks: Vec<crate::asks::Ask>) -> Vec<Row> {
        let repo_of = HashMap::from([("web-main".to_string(), "web".to_string())]);
        decisions(asks, Vec::new(), Vec::new(), &repo_of)
    }

    /// **A question waiting on you is one row, and it needs you.**
    ///
    /// What would make it fail: the question mapped to any rank but [`Need::You`] — it would sort
    /// under boxes that merely finished — or not carried into the inbox at all.
    #[test]
    fn a_waiting_question_is_one_row_that_needs_you() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);

        let rows = inbox(crate::asks::shown(crate::asks::parse_asks(&listed(
            "q-00000001",
            serde_json::Value::Null,
        ))));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            (rows[0].source, rows[0].need, rows[0].name.as_str()),
            (Source::Question, Need::You, "web-main"),
            "{rows:?}"
        );
        assert_eq!(rows[0].repo, "web", "grouped under no repo: {rows:?}");
        assert_eq!(rows[0].headline, "keep the table?");
    }

    /// **An answered question leaves the inbox.**
    ///
    /// What would make it fail: `decisions` keeping a question whatever the host says of it, which
    /// would leave a card asking for an answer the box already has.
    #[test]
    fn an_answered_question_leaves_the_inbox() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        // An answer is also mailed to the box that asked (`mailbox::send_question_answer`), which
        // resolves the fleet root.
        env.set("SKEIN_FLEET_ROOT", &fleet);

        let asked = crate::asks::shown(crate::asks::parse_asks(&listed(
            "q-00000002",
            serde_json::Value::Null,
        )));
        crate::asks::answer(&asked[0], &crate::asks::Reply::Answer("Keep it".into()))
            .expect("answered");
        let after = crate::asks::shown(crate::asks::parse_asks(&listed(
            "q-00000002",
            serde_json::Value::Null,
        )));
        assert_eq!(after[0].state, "answered", "the host's record was not read");
        assert!(
            inbox(after).is_empty(),
            "an answered question is still in the inbox"
        );
    }

    /// **A box that writes `answered` into its own ask is still asking.**
    ///
    /// The file is the box's, every byte. What would make it fail: the inbox believing the file's
    /// `state` for a question the host never answered — a box could then hide its own question, or
    /// a stale copy could, and the person would never see it.
    #[test]
    fn a_box_that_says_its_own_question_is_answered_still_shows() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);

        let forged = listed(
            "q-00000003",
            serde_json::json!({
                "state": "answered",
                "answer": "Drop it",
                "decided": "2026-10-30T10:01:00Z",
            }),
        );
        let rows = inbox(crate::asks::shown(crate::asks::parse_asks(&forged)));
        assert_eq!(
            rows.len(),
            1,
            "a box's own file took its question out of the inbox: {rows:?}"
        );
    }

    /// **Each kind of request reaches the inbox, and only while it waits on you.**
    ///
    /// What would make it fail: one of the two request queues not read into `decisions`; a decided
    /// request kept; a browser fetch, which waits on skein, shown as waiting on you; or the box's
    /// reason dropped, which is the one thing on the request only the box can say.
    #[test]
    fn every_kind_of_request_reaches_the_inbox_while_it_waits() {
        let package = |id: &str, kind: &str, state: &str| crate::substrate::Request {
            id: id.into(),
            box_name: "web-main".into(),
            kind: kind.into(),
            packages: vec!["libnss3".into()],
            why: "the browser tests need it".into(),
            asked: "2026-10-30T09:00:00Z".into(),
            state: state.into(),
            ..Default::default()
        };
        let write = |id: &str, state: &str| crate::gitgate::Request {
            id: id.into(),
            box_name: "web-main".into(),
            repo: "acme/docs".into(),
            reason: "the docs live there".into(),
            asked: "2026-10-30T08:00:00Z".into(),
            state: state.into(),
            ..Default::default()
        };
        let rows = decisions(
            Vec::new(),
            vec![
                package("p-1", "apt", "pending"),
                package("p-2", "apt", "denied"),
                package("p-3", "playwright", "pending"),
            ],
            vec![write("w-1", "pending"), write("w-2", "granted")],
            &HashMap::new(),
        );
        let got: Vec<(Source, &str, &str)> = rows
            .iter()
            .map(|r| (r.source, r.headline.as_str(), r.why.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Source::Package, "apt: libnss3", "the browser tests need it"),
                (Source::GitWrite, "acme/docs", "the docs live there"),
            ]
        );
        assert!(rows.iter().all(|r| r.need == Need::You), "{rows:?}");
    }

    /// **A request's row carries the request's id and when it was asked** — what the Inbox sends
    /// its answer back by, and where it reads "Leading up to this" from (SKEIN-1589).
    ///
    /// What would make it fail: any of the three request arms leaving `id` or `asked` empty, or
    /// taking one from the wrong field.
    #[test]
    fn a_request_row_carries_its_id_and_when_it_was_asked() {
        let rows = decisions(
            vec![crate::asks::Ask {
                id: "q-1".into(),
                box_name: "web-main".into(),
                question: "Staging or the stub?".into(),
                asked: "2026-10-30T07:00:00Z".into(),
                state: "waiting".into(),
                ..Default::default()
            }],
            vec![crate::substrate::Request {
                id: "p-1".into(),
                box_name: "web-main".into(),
                kind: "apt".into(),
                packages: vec!["libnss3".into()],
                asked: "2026-10-30T09:00:00Z".into(),
                state: "pending".into(),
                ..Default::default()
            }],
            vec![crate::gitgate::Request {
                id: "w-1".into(),
                box_name: "web-main".into(),
                repo: "acme/docs".into(),
                asked: "2026-10-30T08:00:00Z".into(),
                state: "pending".into(),
                ..Default::default()
            }],
            &HashMap::new(),
        );
        let got: Vec<(Source, &str, &str)> = rows
            .iter()
            .map(|r| (r.source, r.id.as_str(), r.asked.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Source::Question, "q-1", "2026-10-30T07:00:00Z"),
                (Source::Package, "p-1", "2026-10-30T09:00:00Z"),
                (Source::GitWrite, "w-1", "2026-10-30T08:00:00Z"),
            ]
        );
    }

    /// **A waiting disk ask above the box's allowance is one row, in the owner's words, carrying
    /// the ask its buttons send back; a decided one, a smaller one, and one from a box allowed the
    /// whole disk are not rows.**
    ///
    /// What would make it fail: `disk_decisions` not filtering through `diskask::open_above`, the
    /// headline not `diskask::headline`'s, or the row without its `disk` reference.
    #[test]
    fn a_disk_ask_is_one_row_with_its_figures_and_its_reference() {
        let ask = |b: &str, id: &str, mb: u64, state: &str| crate::diskask::Ask {
            id: id.into(),
            box_name: b.into(),
            size: format!("{mb}m"),
            mb,
            why: "the index is 14G".into(),
            asked: "2026-10-31T10:00:00Z".into(),
            state: state.into(),
            ..Default::default()
        };
        let rows = disk_decisions(
            vec![
                (
                    ask("web-main", "d-1", 20 * 1024, "waiting"),
                    Some(10 * 1024),
                    Some(12_902),
                ),
                (
                    ask("web-two", "d-2", 20 * 1024, "approved"),
                    Some(10 * 1024),
                    None,
                ),
                (
                    ask("web-three", "d-3", 8 * 1024, "waiting"),
                    Some(10 * 1024),
                    None,
                ),
                (ask("web-four", "d-4", 20 * 1024, "waiting"), None, None),
            ],
            &HashMap::new(),
        );
        assert_eq!(rows.len(), 1, "{rows:?}");
        let r = &rows[0];
        assert_eq!(
            (r.source, r.need, r.name.as_str()),
            (Source::Disk, Need::You, "web-main")
        );
        assert_eq!(r.headline, "asks for 20 GB disk (now 10 GB, using 12.6 GB)");
        assert_eq!(r.why, "the index is 14G");
        assert_eq!(
            r.disk,
            Some(DiskRef {
                id: "d-1".into(),
                mb: 20 * 1024
            })
        );
    }

    /// **A box asking on its own screen says so on its row**, so a surface can send the person to
    /// its terminal rather than offer a click it cannot honour.
    ///
    /// What would make it fail: `box_row` dropping `blocked_kind`, which leaves the agent's own
    /// question indistinguishable from a box that finished.
    #[test]
    fn a_box_asking_on_its_own_screen_carries_the_dialog_kind() {
        let row = box_row(&BoxView {
            name: "web-main".into(),
            tier: 0,
            blocked_kind: "question".into(),
            ..Default::default()
        });
        assert_eq!((row.need, row.blocked.as_str()), (Need::You, "question"));
    }

    /// **A box's row has waited since what it waits on came** (SKEIN-2070), and since the box last
    /// reported only where nothing says when that was. A question a minute old in a turn begun 40
    /// minutes ago was put above one that had waited half an hour.
    ///
    /// What would make it fail: `BoxView::age_secs` taken where `BoxView::waiting_since` is said.
    #[test]
    fn a_boxs_wait_is_counted_from_what_it_waits_on() {
        let waited = |since: String| {
            box_row(&BoxView {
                age_secs: Some(2400),
                waiting_since: since,
                ..Default::default()
            })
            .waiting_secs
        };
        let asked = chrono::Utc::now() - chrono::Duration::seconds(60);
        let secs = waited(asked.to_rfc3339());
        assert!(secs.is_some_and(|s| (60..120).contains(&s)), "{secs:?}");
        assert_eq!(waited(String::new()), Some(2400));
    }

    /// **A box that ended its turn, however often, has nothing a chat could send** (SKEIN-1569):
    /// one row for the box, with no ref and no `says`, even after refs are given out.
    ///
    /// What would make it fail: `Source::Box` made [`answerable`], or `box_row` given a `says` or a
    /// request id, any of which would hand every turn-end to a surface outside the cockpit.
    #[test]
    fn a_turn_end_is_never_given_anything_to_send() {
        let ended = |name: &str| {
            box_row(&BoxView {
                name: name.into(),
                state: "waiting".into(),
                tier: 1,
                ..Default::default()
            })
        };
        assert!(!answerable(Source::Box), "a box row is answerable by ref");
        let mut rows = vec![ended("box-a"), ended("box-b")];
        give_refs(&mut rows);
        for row in &rows {
            assert_eq!(
                (row.need, row.r#ref.as_str(), row.says.as_str()),
                (Need::YourAttention, "", ""),
                "a turn-end row for {} carries something to send",
                row.name
            );
        }
    }

    /// **A browser fetch is not a decision, and an apt request beside it is.**
    ///
    /// A `playwright` request waits on skein, which fetches it without the owner (SKEIN-1341).
    /// What would make it fail: the `kind != "playwright"` filter in `decisions` dropped or
    /// misspelled, which would put a card in front of the owner that nothing they press can answer.
    #[test]
    fn a_browser_fetch_is_not_put_in_front_of_the_owner() {
        let package = |id: &str, kind: &str, packages: &str| crate::substrate::Request {
            id: id.into(),
            box_name: "web-main".into(),
            kind: kind.into(),
            packages: vec![packages.into()],
            asked: "2026-10-30T09:00:00Z".into(),
            state: "pending".into(),
            ..Default::default()
        };
        let rows = decisions(
            Vec::new(),
            vec![
                package("p-1", "playwright", "chromium@1.56.1"),
                package("p-2", "apt", "jq"),
            ],
            Vec::new(),
            &HashMap::new(),
        );
        let heads: Vec<&str> = rows.iter().map(|r| r.headline.as_str()).collect();
        assert_eq!(heads, ["apt: jq"], "{rows:?}");
    }

    /// **A queue that cannot be read is a row saying so, never an empty list** (SKEIN-1567).
    ///
    /// Read as empty, a fleet sandbox that stopped answering made the Inbox say "Nothing needs you
    /// right now" over questions it could not see. The four reads failing the same way are one row
    /// naming all four; a queue that read empty is no row at all.
    ///
    /// What would make it fail: a failed read turned into an empty list again (no row, and the
    /// board calm), the row spelled other than `unread` on the wire the Inbox reads, or one error
    /// split into a row per queue.
    #[test]
    fn a_queue_that_cannot_be_read_says_so_rather_than_nothing_waiting() {
        fn down<T>() -> Read<T> {
            Err("the fleet sandbox is not running\nexit status 1".into())
        }
        let none = HashMap::new();

        let rows = request_rows(
            (
                down(),
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                (vec![], vec![]),
                (vec![], vec![]),
                crate::outbox::FleetUnread::default(),
            ),
            &none,
        );
        assert_eq!(rows.len(), 1, "one unreadable queue is one row: {rows:?}");
        assert_eq!(rows[0].source, Source::Unread);
        assert_eq!(rows[0].need, Need::You);
        assert_eq!(
            rows[0].headline,
            "Could not read questions: the fleet sandbox is not running"
        );
        assert!(
            !rows[0].if_declined.is_empty(),
            "it does not say what it hides"
        );
        assert_ne!(
            standing(&rows),
            Standing::Calm,
            "an unread queue read as calm"
        );
        let wire = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(
            wire["source"], "unread",
            "the Inbox reads the source by this word"
        );

        let rows = request_rows(
            (
                down(),
                down(),
                down(),
                down(),
                (vec![], vec![]),
                (vec![], vec![]),
                crate::outbox::FleetUnread::default(),
            ),
            &none,
        );
        assert_eq!(rows.len(), 1, "one cause is one row: {rows:?}");
        assert_eq!(
            rows[0].headline,
            "Could not read questions, package requests, write-access requests and disk \
             requests: the fleet sandbox is not running"
        );

        let rows = request_rows(
            (
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                (vec![], vec![]),
                (vec![], vec![]),
                crate::outbox::FleetUnread::default(),
            ),
            &none,
        );
        assert!(
            rows.is_empty(),
            "a queue that read empty drew a row: {rows:?}"
        );
        assert_eq!(standing(&rows), Standing::Calm);
    }

    /// **A box whose permission prompts or rule asks cannot be read is a row naming that box,
    /// never nothing waiting** (SKEIN-1941).
    ///
    /// Each read is made to fail for real in a fleet of its own: `web-two`'s outbox cannot be
    /// copied, because where skein keeps its copies is a file, which fails the permission prompts'
    /// read and the rule asks' read the same way; `web-three`'s owner record is a directory, which
    /// fails only its rule asks. `web-one` reads cleanly and is named nowhere.
    ///
    /// What would make it fail: either read dropping its box's error inside (no row, and the board
    /// calm), the row naming the fleet rather than the box, one cause split into a row per queue,
    /// or a box that read cleanly named.
    #[test]
    fn a_box_whose_prompts_or_rule_asks_cannot_be_read_is_a_row_naming_it() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let file = |b: &str, id: &str| {
            let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir(b));
            std::fs::create_dir_all(&dir).unwrap();
            let body = serde_json::json!({
                "schema": 1, "id": id, "kind": "rule", "at": "2026-12-10T12:00:00Z",
                "body": {"change": "add", "text": "lint first", "scope": "box",
                         "reason": "it keeps failing CI"},
            });
            std::fs::write(dir.join(format!("{id}.json")), body.to_string()).unwrap();
        };
        for b in ["web-one", "web-two", "web-three"] {
            let name = crate::util::Name::new(b).unwrap();
            std::fs::create_dir_all(crate::state::boxes::of_box(
                &crate::config::skein_home(),
                name.as_str(),
            ))
            .unwrap();
            file(b, "p-1");
        }
        // web-two: its copies cannot be made.
        std::fs::create_dir_all(crate::state::home::outbox_copies(&home)).unwrap();
        std::fs::write(crate::outbox::copies_dir("web-two"), "not a directory").unwrap();
        // web-three: the owner's record of it cannot be read.
        let web_three = crate::util::Name::new("web-three").unwrap();
        std::fs::create_dir_all(crate::box_rules::owner_record(&web_three)).unwrap();

        let prompts = crate::permask::fleet_prompts();
        let rule_asks = crate::box_rules::fleet_rule_asks();
        let rows = request_rows(
            (
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                prompts,
                rule_asks,
                crate::outbox::FleetUnread::default(),
            ),
            &HashMap::new(),
        );

        let unread: Vec<&Row> = rows.iter().filter(|r| r.source == Source::Unread).collect();
        assert_eq!(unread.len(), 2, "one row per cause: {rows:?}");
        assert!(
            unread[0].headline.starts_with(
                "Could not read permission prompts and requests to change rules from web-two: "
            ),
            "{:?}",
            unread[0].headline
        );
        assert!(
            unread[1]
                .headline
                .starts_with("Could not read requests to change rules from web-three: "),
            "{:?}",
            unread[1].headline
        );
        assert!(
            unread.iter().all(|r| r.need == Need::You
                && !r.headline.contains("web-one")
                && !r.if_declined.is_empty()),
            "{unread:?}"
        );
        // web-one's ask, read cleanly, is listed as waiting.
        let waiting: Vec<&str> = rows
            .iter()
            .filter(|r| r.source == Source::Rule)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(waiting, ["web-one"], "{rows:?}");
        assert_ne!(standing(&rows), Standing::Calm);
    }

    /// **A box waits on its owner while anything it asked for is unanswered, whatever it asked**,
    /// and only that box: the rollout restarts a box this says `false` of. One whose asks cannot be
    /// read is an error, never a box with nothing waiting.
    ///
    /// Each box files its one ask in its own outbox, as its tools do.
    ///
    /// What would make it fail: any one of the reads left out of [`waits_on_owner`] (that kind's box
    /// is said to wait on nobody), the box's name not compared (`quiet` waits), an answered ask
    /// still counted, or a read's failure passed over.
    #[test]
    fn a_box_with_any_ask_unanswered_waits_on_its_owner() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let asks = [
            (
                "asks-question",
                "q-0000aaa1",
                "question",
                serde_json::json!({"question": "keep it?", "options": ["Keep it"]}),
            ),
            (
                "asks-package",
                "p-0000aaa1",
                "package",
                serde_json::json!({"manager": "apt", "packages": ["jq"], "why": "tests"}),
            ),
            (
                "asks-write",
                "w-0000aaa1",
                "write",
                serde_json::json!({"repo": "acme/docs", "reason": "publish"}),
            ),
            (
                "asks-disk",
                "d-0000aaa1",
                "disk",
                serde_json::json!({"size": "20g", "why": "the index"}),
            ),
            (
                "asks-permission",
                "toolu_1",
                "permission",
                serde_json::json!({"session": "s1", "tool": "Bash", "input": {"command": "ls"},
                    "rules": [], "agent": "", "box": "asks-permission"}),
            ),
            (
                "asks-rule",
                "p-0000aaa2",
                "rule",
                serde_json::json!({"change": "add", "text": "lint first", "scope": "box",
                    "reason": "it keeps failing CI"}),
            ),
        ];
        let boxes = asks.iter().map(|(b, ..)| *b).chain(["quiet"]);
        for b in boxes.clone() {
            std::fs::create_dir_all(crate::outbox::box_outbox_dir(b)).unwrap();
            std::fs::create_dir_all(crate::state::boxes::of_box(&home, b)).unwrap();
        }
        crate::fleet::set_box_disk_limit(
            &crate::util::Name::new("asks-disk").unwrap(),
            Some("10g"),
        )
        .unwrap();
        // The session that files a permission prompt is the one its engine says is beating.
        let engine = crate::reports::report("asks-permission", crate::reports::ENGINE);
        std::fs::create_dir_all(engine.parent().unwrap()).unwrap();
        std::fs::write(
            engine,
            serde_json::json!({"box": "asks-permission", "from": "mod", "shape": "attention-1",
                "session": "s1", "state": "permission", "at": now, "seen": now})
            .to_string(),
        )
        .unwrap();
        let waiting = || -> Vec<&str> {
            boxes
                .clone()
                .filter(|b| waits_on_owner(b).unwrap_or_else(|e| panic!("{b}: {e}")))
                .collect()
        };
        assert_eq!(waiting(), Vec::<&str>::new(), "nothing is asked yet");
        for (b, id, kind, body) in &asks {
            let envelope =
                serde_json::json!({"schema": 1, "id": id, "kind": kind, "at": now, "body": body});
            std::fs::write(
                std::path::Path::new(&crate::outbox::box_outbox_dir(b)).join(format!("{id}.json")),
                envelope.to_string(),
            )
            .unwrap();
        }
        assert_eq!(waiting(), asks.each_ref().map(|(b, ..)| *b));

        let package = crate::substrate::list("skein-fleet").unwrap().remove(0);
        crate::substrate::decide(&package, false, false).expect("denied");
        assert!(!waiting().contains(&"asks-package"), "it was answered");

        // Its copies cannot be made any more: where skein keeps them is a file.
        let copies = crate::outbox::copies_dir("asks-rule");
        std::fs::remove_dir_all(&copies).unwrap();
        std::fs::write(&copies, "not a directory").unwrap();
        waits_on_owner("asks-rule").expect_err("asks that could not be read were said to be none");
        assert_eq!(waits_on_owner("quiet"), Ok(false), "another box's trouble");
    }

    /// Make `path` a file nobody but root can read, and check that it is one: a test run as root
    /// would read it anyway, and must fail here rather than pass for the wrong reason.
    fn make_unreadable(path: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(
            std::fs::read(path).is_err(),
            "{} is still readable: is this test running as root?",
            path.display()
        );
    }

    /// **A request whose copy skein cannot read is a row naming its box and the file, never
    /// nothing waiting** (SKEIN-1947).
    ///
    /// `web-two`'s copy of its request is made unreadable for real; `web-one`'s reads. Every kind
    /// reads its requests through `outbox::copied`, which leaves the unreadable one out, so without
    /// this row the request is neither offered nor answered and nothing says so.
    ///
    /// What would make it fail: `outbox::unreadable` dropping a read error as `copied` does (no
    /// row, and the board calm), the row not naming the box or the file, or a box that read
    /// cleanly named.
    #[test]
    fn a_request_whose_copy_cannot_be_read_is_a_row_naming_its_box_and_file() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let copy = |b: &str| {
            let dir = crate::outbox::copies_dir(b);
            std::fs::create_dir_all(&dir).unwrap();
            let body = serde_json::json!({
                "schema": 1, "id": "p-1", "kind": "rule", "at": "2026-12-10T12:00:00Z",
                "body": {"change": "add", "text": "lint first", "scope": "box",
                         "reason": "it keeps failing CI"},
            });
            let path = dir.join("p-1.json");
            std::fs::write(&path, body.to_string()).unwrap();
            path
        };
        copy("web-one");
        let lost = copy("web-two");
        make_unreadable(&lost);

        assert_eq!(crate::outbox::copied("web-one").len(), 1);
        assert!(crate::outbox::copied("web-two").is_empty());
        let rows = request_rows(
            (
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                (vec![], vec![]),
                (vec![], vec![]),
                crate::outbox::fleet_unreadable(crate::request::is_a_kind),
            ),
            &HashMap::new(),
        );

        assert_eq!(rows.len(), 1, "one unreadable copy is one row: {rows:?}");
        let row = &rows[0];
        assert_eq!(row.source, Source::Unread);
        assert_eq!(row.need, Need::You);
        let head = format!("Could not read requests from web-two: {}: ", lost.display());
        assert!(
            row.headline.starts_with(&head) && row.headline.contains("Permission denied"),
            "{:?}",
            row.headline
        );
        assert!(!row.headline.contains("web-one"), "{:?}", row.headline);
        assert!(!row.if_declined.is_empty());
        assert_ne!(standing(&rows), Standing::Calm);
    }

    /// **When the directory of every box's copies cannot be read, a row names it, never nothing
    /// waiting** (SKEIN-1949).
    ///
    /// `$SKEIN_HOME/outbox` is made unreadable for real, with a box's request copied under it.
    /// Every kind lists its boxes from that directory, so each box's requests are missing from the
    /// Inbox at once; read as no boxes, as it was, nothing said so.
    ///
    /// What would make it fail: `outbox::fleet_unreadable` listing the directory as `box_dirs`
    /// does (no row, and the board calm), or the row not naming the directory or the error.
    #[test]
    fn copies_that_cannot_be_listed_are_a_row_naming_the_directory() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let dir = crate::outbox::copies_dir("web-one");
        std::fs::create_dir_all(&dir).unwrap();
        let body = serde_json::json!({
            "schema": 1, "id": "p-1", "kind": "rule", "at": "2026-12-10T12:00:00Z",
            "body": {"change": "add", "text": "lint first", "scope": "box",
                     "reason": "it keeps failing CI"},
        });
        std::fs::write(dir.join("p-1.json"), body.to_string()).unwrap();
        let root = crate::state::home::outbox_copies(&home);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let listed = std::fs::read_dir(&root).map(|_| ());
        let unread = crate::outbox::fleet_unreadable(crate::request::is_a_kind);
        // Readable again before any assertion, so the temporary directory can be removed.
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            listed.is_err(),
            "{} is still readable: is this test running as root?",
            root.display()
        );

        let rows = request_rows(
            (
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                (vec![], vec![]),
                (vec![], vec![]),
                unread,
            ),
            &HashMap::new(),
        );

        assert_eq!(
            rows.len(),
            1,
            "an unreadable directory is one row: {rows:?}"
        );
        let row = &rows[0];
        assert_eq!((row.source, row.need), (Source::Unread, Need::You));
        let head = format!("Could not read every box's requests: {}: ", root.display());
        assert!(
            row.headline.starts_with(&head) && row.headline.contains("Permission denied"),
            "{:?}",
            row.headline
        );
        assert_ne!(standing(&rows), Standing::Calm);
    }

    /// **When the fleet's outbox cannot be listed, a row names it, never nothing waiting**
    /// (SKEIN-1952).
    ///
    /// `<fleet root>/.skein/outbox` is made unreadable for real, with a box's request filed under
    /// it. Every kind finds the boxes to copy from by listing that directory (`filing_boxes`), so
    /// no box's new request is copied and none reaches the Inbox; read as no boxes, as it was,
    /// nothing said so.
    ///
    /// What would make it fail: `outbox::fleet_unreadable` not listing the fleet's outbox, or
    /// listing it as `box_dirs` does (no row, and the board calm), or the row not naming the
    /// directory or the error.
    #[test]
    fn a_fleet_outbox_that_cannot_be_listed_is_a_row_naming_the_directory() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let filed = std::path::PathBuf::from(crate::outbox::box_outbox_dir("web-one"));
        std::fs::create_dir_all(&filed).unwrap();
        let body = serde_json::json!({
            "schema": 1, "id": "p-1", "kind": "rule", "at": "2026-12-10T12:00:00Z",
            "body": {"change": "add", "text": "lint first", "scope": "box",
                     "reason": "it keeps failing CI"},
        });
        std::fs::write(filed.join("p-1.json"), body.to_string()).unwrap();
        let root = std::path::PathBuf::from(crate::outbox::outbox_dir());
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let listed = std::fs::read_dir(&root).map(|_| ());
        let boxes = crate::outbox::filing_boxes();
        let unread = crate::outbox::fleet_unreadable(crate::request::is_a_kind);
        // Readable again before any assertion, so the temporary directory can be removed.
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            listed.is_err(),
            "{} is still readable: is this test running as root?",
            root.display()
        );
        assert!(boxes.is_empty(), "the outbox was listed: {boxes:?}");

        let rows = request_rows(
            (
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                Ok(vec![]),
                (vec![], vec![]),
                (vec![], vec![]),
                unread,
            ),
            &HashMap::new(),
        );

        assert_eq!(rows.len(), 1, "an unlistable outbox is one row: {rows:?}");
        let row = &rows[0];
        assert_eq!((row.source, row.need), (Source::Unread, Need::You));
        let head = format!(
            "Could not read every box's new requests: {}: ",
            root.display()
        );
        assert!(
            row.headline.starts_with(&head) && row.headline.contains("Permission denied"),
            "{:?}",
            row.headline
        );
        assert_ne!(standing(&rows), Standing::Calm);
    }

    /// **When the refs answers are sent by cannot be read, a row says so, naming the file**
    /// (SKEIN-1947).
    ///
    /// `queue-refs.json` is made unreadable for real. Every answerable row is then left without a
    /// ref, and the Inbox offers no answer for a row without one; before, the reason went only to
    /// the log. Once the file reads again the row goes and the request gets its ref.
    ///
    /// What would make it fail: `reply::give_refs` swallowing the error again (no row), the row
    /// not naming the file or the error, or it not being the owner's.
    #[test]
    fn refs_that_cannot_be_read_are_a_row_naming_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        let refs = crate::reply::refs_path();
        std::fs::write(&refs, r#"{"next": 0, "refs": {}}"#).unwrap();
        make_unreadable(&refs);
        let request = || {
            let mut row = unread_rows(vec![Unread {
                queue: "stand-in",
                from: None,
                error: "stand-in".into(),
            }])
            .remove(0);
            row.source = Source::Question;
            row.name = "web-one".into();
            row.id = "q-1".into();
            row
        };

        let mut rows = vec![request()];
        let said = give_refs(&mut rows).expect("unreadable refs said nothing");
        assert_eq!(rows[0].r#ref, "", "a ref was given from a file never read");
        assert_eq!((said.source, said.need), (Source::Unread, Need::You));
        let head = format!(
            "Could not read the refs answers are sent by: reading {}: ",
            refs.display()
        );
        assert!(
            said.headline.starts_with(&head) && said.headline.contains("Permission denied"),
            "{:?}",
            said.headline
        );
        assert!(
            said.if_declined
                .starts_with("Every request is still listed"),
            "{:?}",
            said.if_declined
        );

        std::fs::set_permissions(&refs, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut rows = vec![request()];
        assert_eq!(give_refs(&mut rows), None);
        assert!(!rows[0].r#ref.is_empty(), "{rows:?}");
    }

    /// **Two asks inside the window read the queues once; one after it, or after a decision, reads
    /// again.**
    ///
    /// What would make it fail: the cache not consulted (every `/api/queue` execs three times), a
    /// window that never ends (a new request never shows), or `forget` not clearing it (an answered
    /// card lingers after the press).
    #[test]
    fn the_request_queues_are_read_once_per_window() {
        let reads = std::cell::Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            reads.get()
        };
        let mut fresh = Fresh::new();
        let t0 = Instant::now();
        let ttl = DECISIONS_FRESH;
        assert_eq!(fresh.get(t0, ttl, read), 1);
        assert_eq!(
            fresh.get(t0 + ttl / 2, ttl, read),
            1,
            "read twice inside the window"
        );
        assert_eq!(reads.get(), 1);
        assert_eq!(
            fresh.get(t0 + ttl, ttl, read),
            2,
            "not read again once the window ended"
        );
        fresh.forget();
        assert_eq!(
            fresh.get(t0 + ttl, ttl, read),
            3,
            "a forgotten value was served"
        );
    }

    /// **A permission prompt is one row that needs you, carrying everything its answer echoes.**
    ///
    /// What would make it fail: the row drawn as another source, a need other than `You`, or its
    /// `permission` missing the tool, input or rules the answer route compares, or the rule lines
    /// "Always allow" names.
    #[test]
    fn a_permission_prompt_is_one_row_with_what_its_answer_echoes() {
        let p = crate::permask::Prompt {
            id: "toolu_1".into(),
            box_name: "web-main".into(),
            tool: "Bash".into(),
            input: serde_json::json!({"command": "git push"}),
            rules: vec![serde_json::json!({"type": "addRules", "behavior": "allow",
                "rules": [{"toolName": "Bash", "ruleContent": "git push:*"}],
                "destination": "localSettings"})],
            asked: "2026-12-10T12:00:00Z".into(),
            ..Default::default()
        };
        let repo_of = HashMap::from([("web-main".to_string(), "skein".to_string())]);
        let rows = permission_decisions(vec![p.clone()], &repo_of);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r.source, r.need), (Source::Permission, Need::You));
        assert_eq!(
            (r.name.as_str(), r.id.as_str(), r.repo.as_str()),
            ("web-main", "toolu_1", "skein")
        );
        assert_eq!(r.headline, "Bash: git push");
        assert_eq!(
            r.permission,
            Some(PermissionRef {
                tool: p.tool,
                input: p.input,
                rules: p.rules,
                rule_lines: vec!["allow Bash(git push:*)".into()],
                agent: String::new(),
            })
        );
        let json = serde_json::to_value(r).unwrap();
        assert_eq!(json["source"], "permission");
        assert_eq!(json["permission"]["input"]["command"], "git push");
    }

    /// **A box's ask to change a rule is one row that needs you, carrying the rule before and
    /// after**, its reason as `why` and its id as what the answer sends back (SKEIN-1646).
    ///
    /// What would make it fail: the row drawn as another source or a need other than `You`, the
    /// id, reason or box in the wrong field, `rule` missing the text before or after, or the
    /// headline saying another change than the one asked; or an answered ask drawn as a row.
    #[test]
    fn a_rule_ask_is_one_row_with_the_rule_before_and_after() {
        let ask = |change: &str, ids: &[&str], text: &str, scope: &str, before: &[&str]| {
            crate::box_rules::RuleAsk {
                box_name: "web-main".into(),
                decided: String::new(),
                proposal: crate::box_rules::Proposal {
                    id: "p-1".into(),
                    change: change.into(),
                    ids: ids.iter().map(|s| s.to_string()).collect(),
                    text: text.into(),
                    scope: scope.into(),
                    reason: "the old wording sends agents to the wrong branch".into(),
                    at: "2026-12-10T12:00:00Z".into(),
                    state: "waiting".into(),
                },
                before: before.iter().map(|s| s.to_string()).collect(),
            }
        };
        let repo_of = HashMap::from([("web-main".to_string(), "skein".to_string())]);
        let rows = rule_decisions(
            vec![ask(
                "edit",
                &["o-1"],
                "branch from master",
                "box",
                &["branch from main"],
            )],
            &repo_of,
        );
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r.source, r.need), (Source::Rule, Need::You));
        assert_eq!(
            (
                r.name.as_str(),
                r.id.as_str(),
                r.repo.as_str(),
                r.why.as_str()
            ),
            (
                "web-main",
                "p-1",
                "skein",
                "the old wording sends agents to the wrong branch"
            )
        );
        assert_eq!(r.asked, "2026-12-10T12:00:00Z");
        assert_eq!(r.headline, "Change a standing rule to: branch from master");
        assert_eq!(
            r.rule,
            Some(RuleRef {
                change: "edit".into(),
                ids: vec!["o-1".into()],
                before: vec!["branch from main".into()],
                text: "branch from master".into(),
                scope: "box".into(),
            })
        );
        let json = serde_json::to_value(r).unwrap();
        assert_eq!(json["source"], "rule");
        assert_eq!(json["rule"]["before"][0], "branch from main");

        let headline = |a| rule_decisions(vec![a], &repo_of).remove(0).headline;
        assert_eq!(
            headline(ask("retract", &["o-1"], "", "box", &["never push"])),
            "Retract a standing rule: never push"
        );
        assert_eq!(
            headline(ask("add", &[], "run clippy", "repo", &[])),
            "Add a rule for every box of its repo: run clippy"
        );
        assert_eq!(
            headline(ask(
                "merge",
                &["o-1", "o-2"],
                "one rule",
                "box",
                &["a", "b"]
            )),
            "Merge 2 standing rules into: one rule"
        );

        // Answered, it is no row: it waits on nobody (SKEIN-1664).
        let mut done = ask("edit", &["o-1"], "x", "box", &["y"]);
        done.proposal.state = "accepted".into();
        done.decided = "2026-12-10T12:05:00Z".into();
        assert!(rule_decisions(vec![done], &repo_of).is_empty());
    }

    /// **A red default branch needs you**, as a `ci` row the page reads by its source and state
    /// (SKEIN-1554).
    ///
    /// What fails it: [`ci_rows`] ranking a red branch below [`Need::You`], or spelling the source or
    /// state otherwise than `cockpit/src/inbox.mjs` reads it (`ci`, `red`).
    #[test]
    fn a_red_branch_needs_you() {
        let alert = crate::ci::Alert {
            slug: "acme/web".into(),
            repo: "web".into(),
            headline: "clippy failed on master at a1b2c3d".into(),
            fix: String::new(),
            url: String::new(),
            secs: Some(60),
        };
        let rows = ci_rows(vec![alert]);
        let wire: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| serde_json::to_value(r).unwrap())
            .collect();
        assert_eq!(
            wire.iter()
                .map(|r| (
                    r["source"].as_str(),
                    r["need"].as_str(),
                    r["state"].as_str()
                ))
                .collect::<Vec<_>>(),
            [(Some("ci"), Some("you"), Some("red"))]
        );
        assert_eq!(wire[0]["name"], "acme/web");
        assert_eq!(wire[0]["repo"], "web");
    }
}
