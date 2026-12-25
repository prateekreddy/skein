//! The one report the cockpit and `skein doctor` render: every check it carries, which of them
//! may raise the banner, and `health_report`, which builds it.

use super::*;

/// **Whether a check's fault turns the cockpit's health banner red** — the third element of every
/// entry in [`HealthReport::checks_with_banner`], and a type rather than a second list because an
/// exclusion has to be *argued where it is made* (SKEIN-1003).
///
/// It replaces a hand-written array of eleven `&field` references in `health_report` that had
/// nothing tying it to the struct. Three of the fourteen checks were missing from it, and nothing
/// anywhere said whether that was a decision or an omission — which is the defect, not the
/// membership: `gh` was an omission, and cost a fleet that could not reach GitHub *at all* its
/// banner entirely, while `memory`'s absence was deliberate and argued in a comment above the
/// array rather than at the check it was about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnBanner {
    /// A fault here sets `ok = false`, so the banner appears and the page names it — under its
    /// label from [`CHECK_LABELS`], which the report serves as `labels` and the page walks, so a
    /// counted check cannot be one the page has no name for
    /// (`every_check_has_one_label_and_every_surface_reads_it`).
    Counted,
    /// A fault here is *reported* — the diagnostics pane, the work queue, and the banner's own
    /// list once it is up for some other reason — but never raises the banner on its own. The
    /// string is why, in one line, and it is the whole point of this variant: an exclusion states
    /// itself here instead of being achieved by absence from a list somewhere else.
    ///
    /// A check that goes red for somebody else's reason teaches people to read past the banner,
    /// and the next red is read past too (SKEIN-913) — so this is a real half, not a waiting room.
    NotCounted(&'static str),
}

/// Why `warden` is [`OnBanner::NotCounted`]: the warden is optional
/// (`docs/decisions/warden-audits-and-observes.md`), and a fleet without one is a supported state rather
/// than a broken one — every privileged host act it would perform is shown to the person as the
/// line to run instead.
const WARDEN_IS_OPTIONAL: &str =
    "the warden is optional (docs/decisions/warden-audits-and-observes.md): \
     without one, skein shows the person the command a warden would have run, so its absence is \
     not a fault the fleet has — and a banner that is red for a state somebody chose teaches them \
     to read past the next one (SKEIN-913)";

/// A check's wire name and its one label; `named`, as secret-check reads `new`'s literals as paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CheckLabel {
    /// The field serde writes the check under, which is what the page indexes the report by.
    pub key: &'static str,
    /// What the banner, the diagnostics pane, `skein doctor`, the work queue and `/v2` call it.
    pub label: &'static str,
}

impl CheckLabel {
    const fn named(key: &'static str, label: &'static str) -> CheckLabel {
        CheckLabel { key, label }
    }
}

/// **The one name each check has, wherever it is shown** (SKEIN-1186).
///
/// The banner sends a reader to the diagnostics pane, so a check with a name per surface arrives
/// under two names one click apart. The report serves this table as `labels`, the page renders
/// from it, and the CLI asks [`label`] — so a label is changed here or nowhere.
///
/// In [`HealthReport::checks_with_banner`]'s order, which is the order the page lists them in;
/// `every_check_has_one_label_and_every_surface_reads_it` holds the two level.
pub const CHECK_LABELS: [CheckLabel; HealthReport::CHECK_COUNT] = [
    CheckLabel::named("git", "git"),
    // Keyed `gh`, but about "curl is installed" and "GitHub can be connected to at all"
    // (SKEIN-548, SKEIN-926) — so it is named for the second.
    CheckLabel::named("gh", "github reach"),
    CheckLabel::named("probes", "box probes"),
    CheckLabel::named("mailbox", "mailbox"),
    CheckLabel::named("memory", "fleet memory"),
    CheckLabel::named("disk", "fleet disk"),
    // The same credential asked three questions — what it can reach, whether it will still reach
    // it next month (SKEIN-928), and whether it is the one GitHub is actually answering
    // (SKEIN-548) — so the three sit together. "token life" and not "expiry": this report also
    // carries `expired_logins`, so an unqualified "expiry" names two deadlines with two owners.
    CheckLabel::named("gitgate", "github scope"),
    CheckLabel::named("token_expiry", "token life"),
    CheckLabel::named("proxy_injection", "proxy credential"),
    CheckLabel::named("warden", "host warden"),
    // "isolation" is a word somebody can act on where "cover" is jargon.
    CheckLabel::named("cover", "box isolation"),
    // What skein repairs by itself and could not (SKEIN-1591): the fleet's launcher and ceilings
    // at start, and the Docker daemon when it dies.
    CheckLabel::named("repairs", "self-repair"),
    // Claude Code's two setup prompts (SKEIN-1628), read off the files it decides them from rather
    // than off the screen.
    CheckLabel::named("agent_trust", "folder trust"),
    CheckLabel::named("agent_login", "agent login"),
];

/// The label for the check serde writes as `key`, from [`CHECK_LABELS`] — for a surface that
/// prints one check at a time rather than the whole report, which is `skein doctor`.
///
/// Empty for a key that is not a check, and a test runs `skein doctor` and finds each of its
/// checks under its label (`doctor_names_its_health_checks_by_the_reports_labels` in
/// `tests/migrate_fence.rs`), because a label that printed nothing is the quiet version of the
/// drift this exists to stop.
pub fn label(key: &str) -> &'static str {
    CHECK_LABELS
        .iter()
        .find(|c| c.key == key)
        .map(|c| c.label)
        .unwrap_or("")
}

impl HealthReport {
    /// How many checks [`HealthReport::checks`] returns — the length of its array, named rather
    /// than written into the signature so that [`CHECK_LABELS`] can be sized by it.
    pub const CHECK_COUNT: usize = 14;

    /// Every check in the report, by its name on the wire, each with whether it turns the banner
    /// red ([`OnBanner`]). One list, so a check added to the struct and forgotten here shows up as
    /// a compile error rather than as a check nothing ever looks at.
    ///
    /// **That sentence was false for as long as this pattern ended in `..`** (SKEIN-1000). A `..`
    /// makes the destructuring accept whatever it has not been told about, so two checks were added
    /// to the struct and never listed here — `token_expiry` (SKEIN-928) and `proxy_injection`
    /// (SKEIN-548) — and nothing failed. `health_report`'s `ok` counts both, so a fleet inside its
    /// token's renewal window put a red row above the cockpit; and [`crate::queue::who_needs_you`]
    /// builds its rows from THIS list, so the one surface whose job is "what needs a person" could
    /// not produce a row for either. A red banner and a work queue that does not say why is the
    /// exact shape the sentence above promises cannot happen.
    ///
    /// So every field is named, including the ones that are not checks: discarding them by name
    /// costs one line each and is what makes the next addition — of any type — stop the build until
    /// somebody decides which half it belongs in.
    ///
    /// **And the last element is the same argument one step on** (SKEIN-1003). `ok` is derived
    /// from this array ([`HealthReport::first_counted_fault`]) rather than kept as a list of its
    /// own, which a new check could be silently left out of; so a check cannot reach the report without
    /// somebody having written down whether it belongs on the banner and, if not, why not.
    ///
    /// **The first column is the check's name on the wire** (SKEIN-1013): the field serde writes
    /// it under, which is what the page indexes the report by.
    /// `every_check_the_report_sends_is_named_in_the_list` holds it equal to the key serde sends.
    /// What a person reads is not here: it is [`CHECK_LABELS`], one table for every surface
    /// (SKEIN-1186).
    pub fn checks_with_banner(
        &self,
    ) -> [(&'static str, &HealthCheck, OnBanner); Self::CHECK_COUNT] {
        use OnBanner::{Counted, NotCounted};
        let HealthReport {
            git,
            gh,
            probes,
            mailbox,
            memory,
            disk,
            gitgate,
            token_expiry,
            proxy_injection,
            warden,
            cover,
            repairs,
            agent_trust,
            agent_login,
            // Not checks, and named one by one rather than swept up by a wildcard, which is the
            // whole point: a field added to the struct fails to compile until somebody has decided
            // which of these two halves it belongs in.
            ok: _,
            build: _,
            labels: _,
            logins: _,
            expired_logins: _,
            stale_logins: _,
            dark_boxes: _,
            stale_boxes: _,
            uncovered_boxes: _,
            uncapped_boxes: _,
            unowned: _,
            runtimes: _,
            git_credential: _,
            counted: _,
        } = self;
        [
            ("git", git, Counted),
            // **Counted** (SKEIN-1003): this is "curl is installed" and `github_reach_health` —
            // whether GitHub can be connected to AT ALL, which a deny-by-default egress policy
            // refuses rather than answers (SKEIN-548, SKEIN-926). Both arms produce `unsatisfied`
            // with a fix, and uncounted, a fleet with no route to GitHub would show no banner and
            // nothing would send anybody to the diagnostics pane that shows it.
            ("gh", gh, Counted),
            ("probes", probes, Counted),
            ("mailbox", mailbox, Counted),
            // **Counted** (SKEIN-1003). Being at the ceiling is the fleet working as configured,
            // and that *throttling* arm returns `satisfied`, so it never raises the banner. The
            // two arms that return `unsatisfied` are faults: the kernel having killed something
            // for memory ("whatever it was did not finish"), and no memory ceiling anywhere, where
            // one build can reach the VM's memory and the kernel picks a victim by badness rather
            // than by blame.
            ("memory", memory, Counted),
            // A filesystem past its threshold is not a ceiling being used, it is a wall being
            // approached, and the only warning anyone gets before a build dies somewhere in the
            // middle — in whichever box happened to ask for the next block, usually not the one
            // that took the space. It can only be a fault past the threshold: an unknown disk (no
            // sandbox, no answer) is never one.
            ("disk", disk, Counted),
            ("gitgate", gitgate, Counted),
            ("token_expiry", token_expiry, Counted),
            ("proxy_injection", proxy_injection, Counted),
            // **Not counted** (SKEIN-1184, warden-audits-and-observes): with no warden, skein shows
            // the person the line, so nothing is unavailable, and the only fix a banner could
            // offer a first run that followed the README is compiling Rust on the host.
            ("warden", warden, NotCounted(WARDEN_IS_OPTIONAL)),
            ("cover", cover, Counted),
            // **Counted**: a repair skein makes by itself and could not is a fleet that is not as
            // skein believes it is — boxes starting with an old launcher, or no container running
            // anywhere — and otherwise the only place it says so is stderr (SKEIN-1591).
            // `unknown` (a process that runs no repair) is not a fault and `is_fault` declines it.
            ("repairs", repairs, Counted),
            // **Counted**: a box at either prompt does nothing at all until a person answers it,
            // and the prompt is skein's own setup not landing — the launcher trusts the tree and
            // hands over the login — so it is a fault of the fleet, not a state of the agent
            // (SKEIN-1628). Only boxes in the fleet whose mod has not reported since are named.
            ("agent_trust", agent_trust, Counted),
            ("agent_login", agent_login, Counted),
        ]
    }

    /// Every check in the report, by the label a person reads — the list
    /// [`crate::queue::who_needs_you`] iterates, which is every check whether or not it reaches
    /// the banner.
    ///
    /// Derived from [`HealthReport::checks_with_banner`] rather than written out again: two lists
    /// of the same checks is how this file came to have three of them and no two the
    /// same set (SKEIN-1003).
    pub fn checks(&self) -> [(&'static str, &HealthCheck); Self::CHECK_COUNT] {
        self.checks_with_banner()
            .map(|(key, check, _)| (label(key), check))
    }

    /// **The first check that is both a fault and counted — the whole of what turns the banner
    /// red**, by its name on the wire, and `None` when there is none.
    ///
    /// Returns the key rather than a bool so that a caller, a test or a person reading a failure
    /// message learns *which* check decided it. `ok` is this plus "no stale sessions"; nothing
    /// else contributes to it.
    ///
    /// `is_fault` is what "fault" means here, and it declines `Unknown` — telling somebody their
    /// fleet is broken because skein could not reach it for two seconds is the false alarm the
    /// third state exists to stop. The cockpit reports the unknowns beside the faults either way,
    /// in the mark it already has for "look at this but nothing is wrong".
    pub fn first_counted_fault(&self) -> Option<&'static str> {
        self.checks_with_banner()
            .into_iter()
            .find(|(_, check, banner)| *banner == OnBanner::Counted && check.is_fault())
            .map(|(key, _, _)| key)
    }

    /// **The checks whose fault raises the banner, by the names the page reads them under**
    /// (SKEIN-1013) — what goes out as `counted`.
    ///
    /// The page's banner has one sentence a person can read and copy, and it has to be the reason
    /// the banner is up. The page cannot know which checks those are: that is decided here, by
    /// [`OnBanner`], and a page that kept its own list of them would be a second place deciding it
    /// — which is SKEIN-1003's failure exactly, a check reaching one list and not the other. So
    /// the report says. Every check is still in the report either way; this only says which of
    /// them may speak for the banner.
    ///
    /// In [`HealthReport::checks_with_banner`]'s order, which is the order of the `labels` the page
    /// walks, so the first counted fault the page finds is the one
    /// [`HealthReport::first_counted_fault`] finds.
    pub fn counted_on_the_wire(&self) -> Vec<&'static str> {
        self.checks_with_banner()
            .into_iter()
            .filter(|(_, _, banner)| *banner == OnBanner::Counted)
            .map(|(key, _, _)| key)
            .collect()
    }
}

/// Throttles a minute above which the fleet is worth mentioning as busy.
///
/// A handful is ordinary — a build briefly overshooting and the kernel reclaiming, which is what
/// `memory.high` is for. Sixty a minute is one a second, sustained, which is the shape that gets
/// remembered as "it felt slow" and never reported.
const THROTTLE_NOTICEABLE: f64 = 60.0;

#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub ok: bool,
    /// **Which checks may raise the banner**, by their names on the wire:
    /// [`HealthReport::counted_on_the_wire`], written beside `ok` because it is the other half of
    /// the same verdict. `ok` says whether the banner is up; this says which checks can be the
    /// reason, so the page's headline is always one of them (SKEIN-1013).
    pub counted: Vec<&'static str>,
    /// **Every check's key and the one label a person reads for it** — [`CHECK_LABELS`], served
    /// so that the page renders the banner and the diagnostics pane from the same names `skein
    /// doctor` and the work queue print, instead of keeping its own (SKEIN-1186). In the order the
    /// page lists the checks.
    pub labels: &'static [CheckLabel],
    /// Which build is answering: [`BUILD_REVISION`]. On the report because /api/health is the one
    /// surface every deployment serves — the cockpit, curl, and a box all reach it — so it is where
    /// "is the fix deployed" gets answered without grepping HTML for marker strings.
    pub build: &'static str,
    pub git: HealthCheck,
    pub gh: HealthCheck,
    pub probes: HealthCheck,
    pub mailbox: HealthCheck,
    /// How the fleet sandbox's memory is divided between the boxes, its inner Docker daemon, and
    /// the reserve that keeps the sandbox itself answering. Worth a line of its own because when
    /// this is wrong the symptom is not a message — it is a sandbox that stops responding.
    pub memory: HealthCheck,
    /// How full the fleet's two filesystems are — the boxes' and Docker's image store.
    ///
    /// Beside memory rather than inside it because they fail differently: memory is divided by a
    /// plan and enforced by cgroups, while one filesystem serves every box with nothing enforcing
    /// anything. This is the resource the fleet actually runs out of, and it was the one nothing
    /// mentioned until asked (SKEIN-133).
    pub disk: HealthCheck,
    /// Whether a box's GitHub credential is actually scoped, and why not when it isn't.
    ///
    /// Never `ok: false` for nothing being set up yet — that is "not yet", not "broken". It reports
    /// `false` only when something was configured and cannot issue a token: an App ID that
    /// GitHub rejects, a key for a different App, an App installed on none of the repos in use.
    /// Said here because `refresh_tokens`'s exact errors otherwise reach only a detached process's
    /// stderr, and the first place anyone would learn of one is a 403 inside a box minutes later.
    pub gitgate: HealthCheck,
    /// **How long the GitHub credentials skein holds have left** (SKEIN-928).
    ///
    /// Beside `gitgate` rather than inside it because the two answer different questions and fail
    /// on different days: `gitgate` says whether a box's access is *scoped*, and this says whether
    /// it will still work next month. A fleet can be perfectly scoped and three days from losing
    /// GitHub entirely.
    ///
    /// `unsatisfied` inside [`RENEW_WINDOW_DAYS`], because only the owner can renew one of these
    /// and an expiry has no symptom until it has no symptoms left. `unknown` when GitHub could not
    /// be asked — never `satisfied`, since a dead credential and a credential with no expiry are
    /// the same silence on the wire.
    pub token_expiry: HealthCheck,
    /// **Whether the sandbox proxy is answering GitHub as the account** (SKEIN-548).
    ///
    /// skein cannot stop this — it is the substrate's, set on the host with `sbx secret set` — so
    /// the whole of skein's answer is to notice and say so. It is a banner rather than a refusal to
    /// start, because a false positive here would lock the owner out of their own fleet; and it is
    /// a banner rather than a `skein doctor` line, because a boundary nobody is looking at is a
    /// boundary nobody knows has gone.
    ///
    /// **Why it is a check rather than a sentence in a document.** It has flipped under this fleet
    /// twice in a fortnight in opposite directions, silently: injecting on 2026-09-06, injecting on
    /// 2026-09-15, and not injecting on 2026-09-21 (`docs/threat-model.md`). A document records the
    /// day it was written; only a check records today.
    ///
    /// Never `ok: false` for having no proxy — that is most deployments, and it is a correct state.
    pub proxy_injection: HealthCheck,
    /// Whether the host warden is answering, and what it says it can do.
    ///
    /// A fault when it is not: fleet create and destroy go only through it and there is no
    /// fallback, so without it two lifecycle operations are simply unavailable. Said here so that
    /// is learned at a glance rather than at the moment somebody presses Launch.
    pub warden: HealthCheck,

    /// Whether every running box is as its next start would make it, isolation included.
    ///
    /// Nothing in the sandbox answers it, since what is installed there is always current. The
    /// answer travels with each box, in its placement record (`fleet::why_cover_is_stale`).
    pub cover: HealthCheck,
    /// **Whether the repairs skein makes by itself worked** (SKEIN-1591): the fleet sandbox's
    /// launcher and ceilings brought up to date at start, and the Docker daemon restarted when it
    /// dies. A failure is one sentence of what was tried and what happened ([`repairs_from`]),
    /// rather than a line on the server's stderr only.
    pub repairs: HealthCheck,
    /// **The boxes whose Claude Code will ask "Do you trust the files in this folder?"**
    /// before it starts (SKEIN-1628): [`trust_health`], from each box's boot record.
    pub agent_trust: HealthCheck,
    /// **The boxes whose Claude Code will open on its sign-in screen** (SKEIN-1628):
    /// [`login_health`], from each box's boot record and the fleet's shared login.
    pub agent_login: HealthCheck,
    /// Which agent runtimes have a login every new box will inherit **and can still use**. Empty
    /// means `skein login` has not been run — the single most common way a first run goes quiet,
    /// since each box then comes up sitting at a sign-in prompt doing nothing. A credential whose
    /// refresh token has died is deliberately not in this list: on a fleet-wide logout every surface
    /// would say "signed in", and the symptom would read as "each box needs a login" instead of
    /// "the fleet's credential is dead".
    pub logins: Vec<String>,
    /// Runtimes holding a credential whose refresh token has already died, and when it died.
    /// Beside `logins` rather than folded into it because the two states need different sentences:
    /// absent is "run `skein login`", expired is "one login heals every box — they all hold the
    /// same dead token". The dead token still seeds and heals boxes (reported here, never removed:
    /// a box with nothing is worse off than a box with a token a heal can replace).
    pub expired_logins: Vec<crate::fleet::ExpiredLogin>,
    /// Runtimes whose credential's refresh token has not died but whose last successful refresh is
    /// long past ([`crate::fleet::STALE_AFTER_MS`]), and when it last worked: a box may have
    /// refreshed since and superseded it. Neither in `logins` nor in `expired_logins`, because
    /// skein cannot tell which it is, and says so.
    #[serde(default)]
    pub stale_logins: Vec<crate::fleet::StaleLogin>,
    pub dark_boxes: Vec<String>,
    pub stale_boxes: Vec<String>,
    /// Running boxes a restart would change, whose reasons [`Self::cover`] says.
    ///
    /// Named rather than counted because the fix is per box and costs the agent's unfinished work:
    /// "3 boxes" is not something anybody can act on at the moment they read it.
    #[serde(default)]
    pub uncovered_boxes: Vec<String>,
    /// Running boxes with no memory ceiling on them at all.
    ///
    /// Named rather than counted, because the two reasons need different people: skein's own plan
    /// producing nothing for a box is a restart, and a sandbox that will not delegate cgroups is a
    /// different fleet.
    #[serde(default)]
    pub uncapped_boxes: Vec<String>,
    /// Running containers and cgroups that no box owns, as the Settings → Diagnostics row draws
    /// them ([`crate::fleet::unowned_row`]).
    ///
    /// Not a `HealthCheck`, for two reasons. The row is marked `!` and carries commands, while a
    /// check that is not a fault must offer no fix. And nothing it finds is a fault: skein did not
    /// start these containers and does not remove them. `None` until the server's own pass has run
    /// once, because the report is polled and must not ask docker itself; the page draws no row
    /// until then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unowned: Option<crate::fleet::UnownedRow>,
    pub runtimes: Vec<RuntimeInfo>,
    /// How boxes get GitHub credentials, named — or empty when nobody has chosen.
    ///
    /// Empty is a real state: all three paths are opt-in, so a fresh fleet has no way to push until
    /// someone picks one, and the first-run checklist asks on the strength of this field.
    pub git_credential: String,
}

/// Read-only environment diagnosis for detached server deployments. Unlike startup `eprintln!`,
/// this remains inspectable from the cockpit and makes a missing box-side jq dependency explicit.
/// The memory check when something was killed for it: the fleet's count since skein last looked,
/// and which boxes it happened in (SKEIN-1504). Either can be there without the other, because
/// the two are read on different ticks.
fn memory_fault(divided: &str, killed: u64, restarts: u64, boxes: &str) -> HealthCheck {
    let count = match killed {
        0 => String::new(),
        n => format!(
            " The kernel has killed {n} process(es) for memory since skein last looked{}.",
            match restarts {
                0 => String::new(),
                n => format!(", and the Docker daemon has been restarted {n} time(s)"),
            }
        ),
    };
    let named = match boxes.is_empty() {
        true => String::new(),
        false => format!(" {boxes}."),
    };
    HealthCheck::unsatisfied(
        format!("{divided}.{count}{named}"),
        "give the fleet more memory (Settings → Fleet), or stop a box you are not using with \
         Stop, in Settings on its page — the rail shows which boxes are running",
        "the kernel goes on killing processes whenever the boxes together reach the ceiling — \
         usually the biggest build or test run, part way through, in whichever box it is — until \
         the boxes use less or the fleet has more",
    )
}

/// The memory check when the fleet's total is unset: no ceiling anywhere. In an sbx sandbox its fix
/// REBUILDS it — sbx has no resize, so changing the size means a new sandbox — so it is marked
/// destructive there, and nothing may drive it on its own. Settings → Fleet holds the size and shows the
/// host lines that rebuild at it; nothing in the cockpit copies a box's work out first, so the
/// person is told to (SKEIN-1939: it said `skein save` and `skein resize`, which no shell the
/// person has can run).
pub(super) fn no_memory_ceiling() -> HealthCheck {
    let in_place = crate::place::Way::here().resize.is_some();
    let check = HealthCheck::unsatisfied(
        "no memory ceiling anywhere: not per box, not on the boxes together, not on Docker. \
         One build can reach the VM's memory, and with no swap the kernel picks a victim by \
         badness rather than by blame",
        match in_place {
            true => {
                "set a size in Settings → Fleet → Memory, such as 26g, then run on the host the \
                 line Settings → Fleet shows, which gives the fleet that size and keeps every \
                 box's work"
            }
            false => {
                "set a size in Settings → Fleet → Memory, such as 26g, then run on the host the \
                 lines Settings → Fleet shows, which rebuild the sandbox at it — skein changes \
                 nothing itself. The rebuild takes every box's checkout with the old sandbox, so \
                 push or copy out first any work that matters"
            }
        },
        "nothing stops one box's build from taking all of the VM's memory, and when it does \
         the kernel kills whatever it scores worst — another box's agent, or the Docker daemon \
         every box shares. That stays possible until the fleet has a size skein can read",
    );
    match in_place {
        true => check,
        false => check.destroys(),
    }
}

pub fn health_report() -> HealthReport {
    // Named in GiB rather than MiB: these are numbers a person compares against how much memory the
    // Mac has, and 15975 does not read as "about sixteen gigabytes" at a glance.
    let gib = |mib: u64| format!("{:.1}G", mib as f64 / 1024.0);
    // Every box shares one sandbox, so there is always a division to report.
    // How the memory is divided, and whether the division is actually being *hit*. A plan is a claim about what should happen; the kernel's counters are
    // what did. The fleet had been throttling ninety thousand times an hour and the only place that
    // showed was a file nobody read.
    let squeeze = crate::fleet::pressure();
    let lost_to_oom =
        crate::resource_signal::oom_sentence(&crate::resource_signal::boxes_lost_to_oom(
            &crate::state::boxes::root(&crate::config::skein_home()),
            chrono::Utc::now(),
        ));
    let mut memory = match crate::fleet::memory_plan() {
        Some(plan) => {
            let divided = format!(
                "{} across all boxes and the containers they start, {} for the sandbox's own \
                 daemons, {} kept back for the VM's services and the kernel",
                gib(plan.boxes),
                gib(plan.plumbing),
                gib(plan.reserve)
            );
            match squeeze {
                // Something was killed for memory. **A fault, not a note**: whatever it was did not
                // finish, and the fix is a real one rather than advice to watch it.
                p if p.killed > 0 || !lost_to_oom.is_empty() => {
                    memory_fault(&divided, p.killed, p.docker_restarts, &lost_to_oom)
                }
                // Sustained throttling is not a kill and is not nothing: it is every box getting
                // slower together, which is exactly what gets remembered as "skein felt slow" and
                // never reported. Said, and not raised to a fault, because the fleet is working.
                p if p.rated && p.throttled_per_min > THROTTLE_NOTICEABLE => {
                    HealthCheck::satisfied(format!(
                        "{divided}. It is at that ceiling now — {:.0} throttles a minute{}",
                        p.throttled_per_min,
                        match p.containers_throttled_per_min > THROTTLE_NOTICEABLE {
                            true => ", mostly from containers a box started",
                            false => "",
                        }
                    ))
                }
                _ => HealthCheck::satisfied(divided),
            }
        }
        // A fleet whose total is unset has no ceiling anywhere: not per box, not on the boxes
        // together, not on Docker. One build can then reach the VM's memory, and with no swap the
        // kernel's global OOM killer picks a victim by badness rather than by blame.
        None => no_memory_ceiling(),
    };
    let tool = |name: &str, required: bool| match (program_on_path(name), required) {
        (true, _) => HealthCheck::satisfied("available"),
        (false, true) => missing_tool(name),
        // Optional means optional: absent is a correct state, so it is not a fault and there is
        // nothing to fix.
        (false, false) => HealthCheck::satisfied("not found (optional)"),
    };
    let git = tool("git", true);
    // What actually reads GitHub: the queue talks to the API with a token skein already has, rather
    // than through `gh`, which would make a third-party CLI and its keyring a requirement of a
    // default-on feature. curl carries that, and gitgate needs it to mint App tokens.
    //
    // And — since the scoped path reaches GitHub DIRECT (SKEIN-548) — whether GitHub is reachable at
    // all. A deny-by-default egress policy (SKEIN-926) that blocks GitHub does not answer a request;
    // it refuses the connection, and `crate::github::call` then fails as a transport error rather
    // than falling back to the proxy. So this line reports the block and the one command that clears
    // it, and clears ITSELF the next time the probe connects — a 401/403 is an answer, so only a
    // failure to connect at all counts as blocked.
    //
    // And, once the fleet has started its GitHub broker (SKEIN-2002), whether it answers: every box
    // then reaches GitHub through it, so one that does not is the same wall from the inside, and
    // the nearer one: it is said first.
    let broker_down = gh_broker_line(&crate::config::skein_home());
    let broker_was_down = broker_down.is_some();
    let gh = match (crate::github::have_curl(), broker_down) {
        (false, _) => no_curl(),
        (true, Some(down)) => down,
        // Reachable is not the same as working: a credential GitHub refuses overrules the
        // reachability line, naming the repositories left with nothing that works (SKEIN-1277).
        // From the expiry line's hourly reading — no request of its own.
        (true, None) => {
            let fleet = crate::place::fleet_sandbox();
            let slugs: Vec<String> = load_repos()
                .iter()
                .filter_map(crate::gitgate::repo_slug)
                .collect();
            credential_refusal_line(
                github_reach_health(&fleet),
                &credential_readings().unwrap_or_default(),
                &slugs,
                &fleet,
            )
        }
    };

    let repos = load_repos();
    let mut probe_errors = Vec::new();
    let mut mailbox_errors = Vec::new();
    let mut trust_asking: Vec<(String, TrustPrompt)> = Vec::new();
    let mut login_asking: Vec<(String, LoginPrompt)> = Vec::new();
    // The fleet's logins, read once: every box's copy is read to find the freshest, and each
    // surface below is a view of the same reading.
    let runtime_logins = crate::fleet::runtime_logins();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let claude = runtime_logins
        .iter()
        .find(|l| l.runtime == "claude")
        .map(|l| l.state)
        .unwrap_or(crate::fleet::LoginState::Absent);
    for repo in &repos {
        let store = Path::new(&repo.store);
        // ONE cause, one line. A store that was never made is not eight missing probes and a
        // missing mailbox — it is a repo that never finished being added, and listing its
        // consequences separately buries the one fact that would fix all of them. Nine complaints
        // across two checks was the measured shape.
        if !store.is_dir() {
            probe_errors.push(format!(
                "{}: its store does not exist at {} — nothing is installed there because there is \
                 no there",
                repo.id,
                store.display()
            ));
            continue;
        }
        for relative in [
            "skein/bin/box-status.sh",
            "skein/bin/mailbox.sh",
            "skein/bin/shared-home.sh",
            "skein/bin/agent-guide.sh",
        ] {
            if !store.join(relative).is_file() {
                probe_errors.push(format!("{} missing {relative}", repo.id));
            }
        }
        if !store.join("mailbox").is_dir() {
            mailbox_errors.push(format!("{} mailbox directory missing", repo.id));
        }
        if !crate::kit::shared_home_dir(store).is_dir() {
            probe_errors.push(format!("{} shared-home directory missing", repo.id));
        }
    }
    // Each box's boot report, out of its own reports (SKEIN-1954): it was the store's
    // `skein/boot/<box>.json`, where any box of the repo could write lines about a sibling here.
    if let Ok(entries) = fs::read_dir(crate::reports::reports_dir()) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().and_then(crate::util::Name::new) else {
                continue;
            };
            let box_name = name.as_str();
            let path = crate::reports::report(box_name, crate::reports::BOOT);
            let boot = crate::boxfile::read_text(&path, crate::boxfile::SIGNAL_CAP)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
            let jq_available = boot.as_ref().and_then(|value| value.get("jq")?.as_bool());
            if jq_available == Some(false) {
                mailbox_errors.push(format!("{box_name} is missing required jq"));
            }
            let tmux_available = boot.as_ref().and_then(|value| value.get("tmux")?.as_bool());
            if tmux_available == Some(false) {
                probe_errors.push(format!("{box_name} is missing required tmux"));
            }
            if boot
                .as_ref()
                .and_then(|value| value.get("shared_home")?.as_str())
                .is_some_and(|state| state != "linked")
            {
                probe_errors.push(format!("{box_name} shared home is unavailable"));
            }
            if boot
                .as_ref()
                .and_then(|value| value.get("agent_guide")?.as_str())
                .is_some_and(|state| state != "installed")
            {
                probe_errors.push(format!("{box_name} durable agent guidance is unavailable"));
            }
            // What Claude Code will ask before it starts (SKEIN-1628), unless the box's mod has
            // reported since the record was written, which it does only past both prompts. The
            // trust half from the record; the login half from the box's home as it is now
            // (`box_login`, SKEIN-1516), read only for a box not yet past them.
            if let Some(boot) = boot.as_ref() {
                if !got_past(&crate::signals::engine_signal(box_name), boot) {
                    let launch = crate::signals::agent_launch(box_name);
                    let trust = trust_prompt_of(boot, launch.as_ref());
                    let login = crate::util::Name::new(box_name).and_then(|name| {
                        let home = Path::new(&crate::fleet::box_root(&name)).join("home");
                        box_login(&home, now_ms, claude)
                    });
                    if let Some(trust) = trust {
                        trust_asking.push((box_name.to_string(), trust));
                    }
                    if let Some(login) = login {
                        login_asking.push((box_name.to_string(), login));
                    }
                }
            }
        }
    }
    let mut probes = probes_line(repos.len(), &probe_errors);
    let mailbox = mailbox_line(&mailbox_errors);
    let views = load_views();
    // The running boxes whose broker switch is on while the broker is not running (SKEIN-2024),
    // for the GitHub line: off the rows, which already asked.
    let broker_absent: Vec<String> = views
        .iter()
        .filter(|view| view.gh_broker == "not-running")
        .map(|view| view.name.clone())
        .collect();
    let BoxFaults {
        dark_boxes,
        stale_boxes,
        uncovered,
        uncapped_boxes,
    } = box_faults(views, &mut probes, &mut memory);
    if crate::fleet::docker_rootless() {
        let tree = crate::fleet::boxes_tree();
        let there = boxes_in_tree(&tree);
        boxes_tree_said(&tree, true, &there, &mut memory);
    }
    // Said over the broker's "not answering", which is the same broker seen from its port, and
    // under every other fault on the GitHub line (no curl, GitHub out of reach), which says more.
    let gh = match gh.is_fault() && !broker_was_down {
        true => gh,
        false => broker_not_running_line(&broker_absent).unwrap_or(gh),
    };
    // Deliberately NOT reported here: a box on hook-only turn state (its mod not loaded, the row's
    // `engine_health`) is not unhealthy — it degrades to exactly its pre-mod behaviour. Nagging in
    // the environment banner would be crying wolf; the caveat belongs on the row it applies to.
    let cover = cover_health(&uncovered);
    let uncovered_boxes = uncovered.into_iter().map(|b| b.name).collect();
    // Behind the same 30s gate the resources overlay reads, so a doctor run and an open cockpit
    // cost one measurement between them.
    let disk = disk_health();
    let gitgate = git_scope_health();
    // Asked through the gate rather than directly, so as many open tabs as you like cost one probe
    // per ten seconds between them, and a warden that has gone slow is asked progressively less
    // often instead of being handed a fresh connection every fifteen.
    let warden = warden_health(crate::warden_client::sighting());
    // `token_expiry` is `Counted` on the banner for the reason `cover` is: a credential inside its
    // renewal window has no symptom whatsoever until the day it stops working, and on that day the
    // symptom is every box at once. An `unknown` here — GitHub unreachable, no credential answered
    // — is not a fault and `is_fault` already says so.
    let token_expiry = token_expiry_health();
    // `proxy_injection` is `Counted` for the reason `token_expiry` is, one step further on: an
    // injected account credential has no symptom at all from inside a box — every request simply
    // works — so the first sign of it is somebody else's repository in a diff. skein cannot close
    // it, which is exactly why it has to be the thing that says it is open (SKEIN-548). An
    // `unknown` here is a rate limit or an unreachable proxy and `is_fault` already declines it.
    let proxy_injection = proxy_injection_health(&crate::place::fleet_sandbox());
    // The shared-login half of `agent_login`: whether a restart can hand a box a working login.
    let logins = crate::fleet::signed_in_runtimes_of(&runtime_logins);

    // **`ok` is derived from the one list, not written out beside it** (SKEIN-1003): a second list
    // is one a check can be added to the report without, never reaching the verdict, with nothing
    // saying whether that was a decision.
    //
    // The report is built first and its verdict written onto it, because the verdict is a
    // function of the report. `ok: false` here is not a default that could survive — the next
    // statement overwrites it unconditionally.
    let mut report = HealthReport {
        ok: false,
        // Overwritten beside `ok`, for the same reason: it is read off the report once it exists.
        counted: Vec::new(),
        build: BUILD_REVISION,
        labels: &CHECK_LABELS,
        git,
        gh,
        probes,
        mailbox,
        memory,
        disk,
        gitgate,
        token_expiry,
        proxy_injection,
        warden,
        cover,
        repairs: repairs_health(),
        agent_trust: trust_health(&trust_asking),
        agent_login: login_health(&login_asking, logins.iter().any(|r| r == "claude")),
        logins,
        expired_logins: crate::fleet::expired_of(&runtime_logins),
        stale_logins: crate::fleet::stale_of(&runtime_logins, now_ms),
        dark_boxes,
        stale_boxes,
        uncovered_boxes,
        uncapped_boxes,
        unowned: crate::fleet::unowned_report(),
        runtimes: supported_runtimes(),
        git_credential: crate::gitgate::box_credential().label(),
    };
    // Stale sessions are the second half and are not a check: there is no `HealthCheck` for them,
    // only a list of box names, and the banner prints the count rather than a sentence.
    report.ok = report.first_counted_fault().is_none() && report.stale_boxes.is_empty();
    report.counted = report.counted_on_the_wire();
    report
}

/// **The GitHub line when boxes set to go through the broker are not, because it is not running**
/// (SKEIN-2024), or `None` when no box is. Each such box uses its own token, which works, so this
/// is the switch not doing what the person set it to do, not a box cut off; and a restart of the
/// box does not change it, so it is not said as "restart to apply". It clears itself once the
/// broker runs, when each box reads as needing a whole start to go behind it.
pub(super) fn broker_not_running_line(boxes: &[String]) -> Option<HealthCheck> {
    let said = match boxes {
        [] => return None,
        [one] => crate::ghbroker::not_running_sentence(one),
        many => format!(
            "skein's GitHub broker is not running, so {} are using their own tokens",
            many.join(", ")
        ),
    };
    Some(HealthCheck::unsatisfied(
        said,
        "skein-server starts the broker as it starts, so its log (server.log in skein's home) \
         says why it did not; restarting the fleet's server starts it, and each box named here then \
         needs a whole restart to go through it",
        "each box named holds its GitHub token itself rather than a placeholder, which is what the \
         \"GitHub through the broker\" setting was turned on to stop; its git and gh keep working",
    ))
}

/// The tools line for a program skein needs and cannot find on PATH.
fn missing_tool(name: &str) -> HealthCheck {
    HealthCheck::unsatisfied(
        format!("`{name}` is not on PATH, and skein needs it"),
        install_cure(name),
        format!(
            "everything skein does here with {name} fails — for git, reading a box's branch and \
             diff on this side — until {name} is installed where the server's PATH finds it"
        ),
    )
}

/// The GitHub line when curl, which skein reads GitHub with, is not installed.
fn no_curl() -> HealthCheck {
    HealthCheck::unsatisfied(
        "curl is not installed, and skein reads GitHub with it — pull requests, diffs, merges, \
         and minting App tokens",
        "install curl",
        "skein cannot read pull requests or CI, and cannot mint a GitHub App token, so a box that \
         pushes with an App cannot push — until curl is installed",
    )
}

/// The probes line over `repos` managed repos, with what is missing from their stores and boxes.
fn probes_line(repos: usize, errors: &[String]) -> HealthCheck {
    match errors.is_empty() {
        true => HealthCheck::satisfied(format!("installed for {repos} managed repos")),
        false => HealthCheck::unsatisfied(
            errors.join("; "),
            format!(
                "restart skein's server, which recreates every repo's store and reinstalls the \
                 probes into it; a box that is missing tmux or jq then needs a whole start: {}",
                crate::place::stop_and_reopen("<box>")
            ),
            "the boxes these name report nothing to the cockpit: their questions, permission \
             prompts and finished turns never reach the Inbox, and each looks idle whatever it is \
             doing, until the server is restarted",
        ),
    }
}

/// The mailbox line, with what is missing for mail to reach the boxes it names.
fn mailbox_line(errors: &[String]) -> HealthCheck {
    match errors.is_empty() {
        true => {
            HealthCheck::satisfied("shared stores and required jq available in reporting boxes")
        }
        false => HealthCheck::unsatisfied(
            errors.join("; "),
            format!(
                "a missing mailbox directory is created by restarting skein's server; a box \
                 missing jq needs a whole start, which reprovisions it: {}",
                crate::place::stop_and_reopen("<box>")
            ),
            "mail to and from these boxes is not delivered: a box that sends is refused, and one \
             waiting for a reply waits for good, until the directory exists or jq is installed",
        ),
    }
}

/// Where the boxes' cgroups are, on the memory line, on a fleet whose Docker is rootless
/// (SKEIN-2020): one ceiling with their containers on agent's `skein.slice`, and the running boxes
/// found there; or kept in root's `skein` with a ceiling each, which is a fault, with why. Nothing
/// on any other fleet (sbx), whose boxes and containers are under `skein` as they always were.
pub(super) fn boxes_tree_said(
    tree: &crate::fleet::BoxesTree,
    rootless: bool,
    there: &[(String, bool)],
    memory: &mut HealthCheck,
) {
    if !rootless {
        return;
    }
    match tree {
        crate::fleet::BoxesTree::UserManager => {
            let names = |containers: bool| -> Vec<&str> {
                there
                    .iter()
                    .filter(|(_, with)| *with || !containers)
                    .map(|(name, _)| name.as_str())
                    .collect()
            };
            let (boxes, beside) = (names(false), names(true));
            memory.detail.push_str(&format!(
                ". Boxes and their containers share one ceiling, on agent's {}",
                crate::fleet::FLEET_SLICE
            ));
            if !boxes.is_empty() {
                memory
                    .detail
                    .push_str(&format!(", where these run: {}", boxes.join(", ")));
            }
            if !beside.is_empty() {
                memory.detail.push_str(&format!(
                    "; with containers beside them: {}",
                    beside.join(", ")
                ));
            }
        }
        crate::fleet::BoxesTree::Kept(why) => memory.fails_also(
            ". ",
            &format!(
                "Boxes and their containers have a ceiling each rather than one between them: {why}"
            ),
            "run skein-server under agent's user manager, as the fleet image's skein-cockpit \
             service does, then restart the boxes so they start under it",
            "the boxes and their containers together can use more memory than the fleet's plan \
             gives them, by up to the containers' share, until skein-server runs under agent's \
             user manager",
        ),
        crate::fleet::BoxesTree::Root => {}
    }
}

/// The boxes whose cgroups are under agent's `skein-boxes.service`, read off the cgroup tree, each
/// with whether a container of it runs in its own slice of `skein-containers.slice` — which is
/// what one ceiling is, seen from the tree rather than from the launcher's word (SKEIN-2020).
/// Empty unless the boxes are there.
fn boxes_in_tree(tree: &crate::fleet::BoxesTree) -> Vec<(String, bool)> {
    if *tree != crate::fleet::BoxesTree::UserManager {
        return Vec::new();
    }
    let root = crate::util::cgroup_root();
    let dir = format!("{root}/{}", crate::fleet::boxes_cgroup_rel_for(tree));
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut there: Vec<(String, bool)> = entries
        .flatten()
        .filter(|e| e.path().join("cgroup.procs").exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .map(|name| {
            let slice = crate::fleet::box_container_cgroup_for(true, &name);
            let with = std::fs::read_dir(&slice).is_ok_and(|mut d| {
                d.any(|e| e.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("docker-")))
            });
            (name, with)
        })
        .collect();
    there.sort();
    there
}

/// The boxes [`health_report`] names, in the board's own rows.
pub(super) struct BoxFaults {
    dark_boxes: Vec<String>,
    stale_boxes: Vec<String>,
    uncovered: Vec<RestartToApply>,
    uncapped_boxes: Vec<String>,
}

/// What the board's rows say is wrong with the boxes themselves, put on the two checks it belongs to
/// — `probes` for a box whose signals do not arrive, `memory` for one outside the ceiling — each
/// with the step that clears it. Apart from [`health_report`] so a test can hand it rows, since the
/// board's tokens for these are drawn nowhere and these lines are where a person reads them.
pub(super) fn box_faults(
    views: Vec<crate::board::BoxView>,
    probes: &mut HealthCheck,
    memory: &mut HealthCheck,
) -> BoxFaults {
    let dark_boxes = views
        .iter()
        .filter(|view| view.hook_health == "never")
        .map(|view| view.name.clone())
        .collect::<Vec<_>>();
    let stale_boxes = views
        .iter()
        .filter(|view| view.hook_health == "stale")
        .map(|view| view.name.clone())
        .collect::<Vec<_>>();
    // Boxes holding a hook signal that says it is a different box's. See
    // [`crate::signals::hook_health`]: the file is in the store, well-formed and fresh, and it is
    // refused — so the box reports nothing while looking exactly like one that has nothing to say.
    //
    // Here rather than only on the row, and NOT folded into `dark_boxes`, because the two answers
    // send a person somewhere different: `dark_boxes` carries a whole-box restart, and
    // restarting a box does not remove a file that is already on disk under the wrong name. This
    // one is a store to clean. Folding them would have given every misfiled box the recipe that
    // cannot fix it, which is worse than the silence it replaces.
    let misfiled_boxes = views
        .iter()
        .filter(|view| view.hook_health == "misfiled")
        .map(|view| view.name.clone())
        .collect::<Vec<_>>();
    // Boxes still running as an older start made them. See [`crate::board::BoxView::cover`]:
    // everything skein does about isolation it does at box start, so a cover that lands in a new
    // release reaches new boxes and no running one.
    let uncovered = RestartToApply::of(&views);
    // Running boxes nothing bounds. See [`crate::board::BoxView::ceiling`]: the launcher records
    // this in the box's own root, inside the sandbox, so until it started reporting it there was no
    // surface on which an uncapped box looked different from a capped one.
    let uncapped: Vec<(String, String)> = views
        .into_iter()
        .filter(|view| !view.ceiling.is_empty() && !crate::fleet::is_capped(&view.ceiling))
        .map(|view| (view.name, view.ceiling))
        .collect();
    let uncapped_boxes: Vec<String> = uncapped.iter().map(|(name, _)| name.clone()).collect();
    if !uncapped_boxes.is_empty() {
        // **A fault, and it belongs on the memory line rather than beside it.** The plan above can
        // be perfectly good and still not reach a box that never joined a cgroup — which is the box
        // that can take the sandbox down, since the ceiling is what "keeps one box's runaway build
        // from killing every other box" (`box-session.sh`). Reading "3.0 GiB across all boxes" with
        // no mention that one of them is outside that number is the reassuring half of the truth.
        let clause = format!(
            "{} running outside that ceiling entirely: {}",
            match uncapped_boxes.len() {
                1 => "One box is".to_string(),
                n => format!("{n} boxes are"),
            },
            uncapped_boxes.join(", ")
        );
        // The two causes need different people. `no-limit-computed` is skein's own plan producing
        // nothing for this box; the other two are the sandbox refusing to delegate cgroups, which no
        // setting here fixes.
        // `no-limit-computed` means the box IS in a cgroup and skein wrote no ceiling onto it —
        // a restart puts it under the current plan. The other two mean it is in no cgroup at all,
        // which is the sandbox's answer and no setting here changes it.
        let skeins_own = uncapped
            .iter()
            .find(|(_, state)| state.contains("no-limit-computed"));
        // The box is in a cgroup here too, and the write of its ceiling did not take.
        let unwritten = uncapped
            .iter()
            .find(|(_, state)| state.contains("limit-not-written"));
        let (fix, if_declined) = match (skeins_own, unwritten) {
            (None, Some((name, _))) => (
                format!(
                    "{} — its ceiling could not be written when it started, and a start tries \
                     again",
                    crate::place::stop_and_reopen(name)
                ),
                format!(
                    "{name} can use all the memory the boxes share: one runaway build in it gets \
                     processes in every other box killed. That lasts until a start writes it one"
                ),
            ),
            (Some((name, _)), _) => (
                format!(
                    "{} — it started before this fleet had a memory plan, and a start puts it \
                     under the current one",
                    crate::place::stop_and_reopen(name)
                ),
                format!(
                    "{name} can use all the memory the boxes share: one runaway build in it gets \
                     processes in every other box killed. That lasts until it is restarted"
                ),
            ),
            (None, None) => (
                "this sandbox does not delegate cgroups, so skein cannot bound a box in it — \
                 the ceilings on the fleet as a whole still hold, but one box's build can reach \
                 all of them"
                    .to_string(),
                "any box can use all the memory the boxes share, so one runaway build gets \
                 processes in every other box killed — for as long as this sandbox is the fleet"
                    .to_string(),
            ),
        };
        memory.fails_also(". ", &clause, fix, if_declined);
    }
    if !dark_boxes.is_empty() {
        // The check may already have carried a fix for a missing probe file; this reason has its
        // own, and a fault must never be left with an empty one.
        let first = dark_boxes.first().map(String::as_str).unwrap_or("<box>");
        probes.fails_also(
            "; ",
            &format!("no signals from running boxes: {}", dark_boxes.join(", ")),
            format!(
                "{} — a box whose probes have never reported was started before they were \
                 installed",
                crate::place::stop_and_reopen(first)
            ),
            format!(
                "{first} reports nothing to the cockpit: its questions, permission prompts and \
                 finished turns never reach the Inbox, and it looks idle whatever it is doing, \
                 until it is restarted"
            ),
        );
    }
    if !misfiled_boxes.is_empty() {
        // Only when nothing else has already claimed the fix line: a dark box's restart is the
        // more urgent of the two, and a check may carry exactly one recipe.
        let first = misfiled_boxes
            .first()
            .map(String::as_str)
            .unwrap_or("<box>");
        let (fix, if_declined) = match dark_boxes.is_empty() {
            false => (probes.fix.clone(), probes.if_declined.clone()),
            true => (
                format!(
                    "remove the misfiled signal — `ls ~/.skein/repos/*/store/data/{{status,\
                     sessions,tasks}}/{first}.json` and delete the one whose `box` field names a \
                     different box — then restart {first} with Restart on its page, since \
                     starting its session is what exports SKEIN_BOX to its probes"
                ),
                format!(
                    "every signal {first} sends goes on being refused: it looks idle in the \
                     cockpit and its questions never reach the Inbox, until the file is removed \
                     and the box restarted"
                ),
            ),
        };
        probes.fails_also(
            "; ",
            &format!(
                "hook signals filed under the wrong box's name, so they are refused: {}",
                misfiled_boxes.join(", ")
            ),
            fix,
            if_declined,
        );
    }
    BoxFaults {
        dark_boxes,
        stale_boxes,
        uncovered,
        uncapped_boxes,
    }
}

/// The cure for a required program the server cannot find: install it where the server looks,
/// with the directories it looks in named.
///
/// It said "or start the server from a shell whose PATH has it", and in the fleet that is no cure:
/// door.sh's `skein_door_start` starts the server on a fixed PATH (SKEIN-840), so no shell's PATH
/// reaches it. Named rather than described, because the reader's own shell will disagree with it.
fn install_cure(name: &str) -> String {
    let path = std::env::var("PATH").unwrap_or_else(|_| "unset".into());
    format!("install {name} in a directory on the server's PATH: {path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Boxes set to go through the broker while it is not running are named on the GitHub line,
    /// by name and as using their own tokens** (SKEIN-2024), and no box makes no line. Fails if the
    /// line stops naming the box, or names it when there is none.
    #[test]
    fn boxes_on_their_own_tokens_for_want_of_a_broker_are_named() {
        assert!(broker_not_running_line(&[]).is_none());
        let one = broker_not_running_line(&["web-main".into()]).unwrap();
        assert!(one.is_fault());
        let said = serde_json::to_string(&one).unwrap();
        assert!(
            said.contains(
                "skein's GitHub broker is not running, so web-main is using its own token"
            ),
            "{said}"
        );
        let many = broker_not_running_line(&["web-main".into(), "web-two".into()]).unwrap();
        assert!(serde_json::to_string(&many)
            .unwrap()
            .contains("so web-main, web-two are using their own tokens"));
    }

    /// **The memory fault names the box** (SKEIN-1504), with or without the fleet's count, since
    /// the two are read on different ticks. What makes it fail: `memory_fault` dropping `boxes`.
    #[test]
    fn the_memory_fault_names_the_box_that_lost_a_process() {
        let named =
            "web-main lost 2 processes to the kernel's out-of-memory killer in the last hour";
        for killed in [0, 2] {
            let check = memory_fault("divided", killed, 0, named);
            assert_eq!(check.level, Level::Unsatisfied);
            assert!(check.detail.contains(named), "{}", check.detail);
            assert_eq!(check.detail.contains("has killed 2"), killed == 2);
        }
    }

    /// One cause, one line — measured, because the alternative is nine.
    ///
    /// A repo whose store does not exist produced eight "missing" complaints from the probe check
    /// and one from the mailbox check: nine symptoms of a repo that never finished being added, and
    /// no way for a reader to see that they were one thing. Every one of them clears when the store
    /// is made, and none of them is separately actionable.
    #[test]
    fn a_repo_with_no_store_is_one_fault_and_not_nine() {
        let _g = crate::testutil::env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        // A stand-in for the crossing. `health_report` reads the machine's facts through a
        // fleet-scope command, and `Place::spawning` refuses a test process that installed no
        // stand-in rather than running one for real (SKEIN-530). It is also what makes the
        // disk verdict below the same on every machine — see the note there.
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::READINGS]);
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // A fleet root with nothing at it, for the reason spelled out in
        // `a_missing_tool_is_one_fault_and_not_five`: unpinned, `health_report` measures the live
        // fleet at `/boxes` and walks the boxes it finds there. This test counts complaints about
        // one repo's missing store, and it should count the same number on every machine.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("no-fleet-here"));
        // And the cgroup root where nothing is: the report reads the fleet's resources, whose
        // script names it, and `util::cgroup_root` refuses an unpinned test (SKEIN-1840).
        let mut cgroups = crate::testutil::env_pins();
        cgroups.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        // A repo registered against a store nobody made — `skein add` interrupted, or a volume
        // mounted somewhere else since.
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "orphan".into(),
            source: "https://github.com/a/b".into(),
            store: home.join("gone/.claude").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        }])
        .unwrap();

        let report = health_report();
        let complaints = report.probes.detail.matches(';').count() + 1;
        assert_eq!(
            complaints, 1,
            "one missing store produced {complaints} complaints: {}",
            report.probes.detail
        );
        assert!(
            report.probes.detail.contains("its store does not exist"),
            "the one complaint must name the cause rather than a symptom: {}",
            report.probes.detail
        );
        assert!(
            !report.mailbox.is_fault(),
            "the mailbox check repeated the same cause: {}",
            report.mailbox.detail
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// SKEIN-752: the board's `hook_health` and `ceiling` tokens are drawn nowhere, so these lines
    /// are where a person reads them, and each must say what clears it. Fails if a dark box, a
    /// misfiled one, or an uncapped one of either cause stops putting its sentence and its step on
    /// the check it belongs to, or if a box with nothing wrong puts anything there.
    #[test]
    fn a_dark_misfiled_or_uncapped_box_is_said_on_its_check_with_the_step_that_clears_it() {
        let row = |name: &str, hook: &str, ceiling: &str| crate::board::BoxView {
            name: name.into(),
            hook_health: hook.into(),
            ceiling: ceiling.into(),
            ..Default::default()
        };
        let said = |views: Vec<crate::board::BoxView>| {
            let mut probes = HealthCheck::satisfied("installed for 1 managed repos");
            let mut memory = HealthCheck::satisfied("3.0 GiB across all boxes");
            box_faults(views, &mut probes, &mut memory);
            (probes, memory)
        };

        let (probes, memory) = said(vec![row("quiet", "", "capped 2G")]);
        assert!(
            !probes.is_fault() && !memory.is_fault(),
            "a box with nothing wrong was reported"
        );

        let (probes, _) = said(vec![row("dark", "never", "")]);
        assert_eq!(
            (probes.problem.as_str(), probes.fix.as_str()),
            (
                "no signals from running boxes: dark",
                "stop dark with Stop, in Settings on its page, then open its Agent tab, which \
                 starts it again — a box whose probes have never reported was started before they \
                 were installed"
            )
        );

        let (probes, _) = said(vec![row("lost", "misfiled", "")]);
        assert_eq!(
            (probes.problem.as_str(), probes.fix.as_str()),
            (
                "hook signals filed under the wrong box's name, so they are refused: lost",
                "remove the misfiled signal — `ls ~/.skein/repos/*/store/data/{status,sessions,\
                 tasks}/lost.json` and delete the one whose `box` field names a different box — \
                 then restart lost with Restart on its page, since starting its session is what \
                 exports SKEIN_BOX to its probes"
            )
        );

        let (_, memory) = said(vec![row("early", "", "uncapped no-limit-computed")]);
        assert_eq!(
            (memory.problem.as_str(), memory.fix.as_str()),
            (
                "One box is running outside that ceiling entirely: early",
                "stop early with Stop, in Settings on its page, then open its Agent tab, which \
                 starts it again — it started before this fleet had a memory plan, and a start \
                 puts it under the current one"
            )
        );
        let (_, memory) = said(vec![row("shut", "", "uncapped limit-not-written")]);
        assert_eq!(
            (memory.problem.as_str(), memory.fix.as_str()),
            (
                "One box is running outside that ceiling entirely: shut",
                "stop shut with Stop, in Settings on its page, then open its Agent tab, which \
                 starts it again — its ceiling could not be written when it started, and a start \
                 tries again"
            )
        );
        // The box a start would cap is the one named, not the first of the list (SKEIN-2083).
        let (_, memory) = said(vec![
            row("a", "", "uncapped could-not-join-cgroup"),
            row("early", "", "uncapped no-limit-computed"),
        ]);
        assert!(
            memory.fix.starts_with("stop early with Stop"),
            "{}",
            memory.fix
        );
        assert!(
            memory.if_declined.starts_with("early can use"),
            "{}",
            memory.if_declined
        );
        let (_, memory) = said(vec![
            row("a", "", "uncapped no-cgroup-delegation"),
            row("b", "", "uncapped could-not-join-cgroup"),
        ]);
        assert_eq!(
            (memory.problem.as_str(), memory.fix.as_str()),
            (
                "2 boxes are running outside that ceiling entirely: a, b",
                "this sandbox does not delegate cgroups, so skein cannot bound a box in it — the \
                 ceilings on the fleet as a whole still hold, but one box's build can reach all of \
                 them"
            )
        );
    }

    /// A missing tool is one fault, and does not make its dependents look broken too.
    ///
    /// The property the tri-state bought, pinned so it cannot be lost. `git` is how skein reaches
    /// every repository, so the intuition is that losing it should light up the whole report — and
    /// the intuition is wrong, which is exactly why this is worth asserting: the other checks are
    /// answered from the host, and the ones that would need the fleet report `unknown` rather than
    /// inventing a fault. Five red cards for one cause is the failure this rules out.
    ///
    /// `warden` is in the allowed list beside the two tools, and it is not one: it is a service on
    /// a port. Same category all the same — an absent dependency skein needs, reported once, with
    /// one command that clears it — and the property being pinned is unchanged, that its absence
    /// must not make anything downstream of it look broken too.
    ///
    /// It reads the machine's own PATH rather than blanking it, and that is not laziness. `PATH` is
    /// process-global and the suite runs in parallel: set to a directory that does not exist, it
    /// fails a sibling test that shells out while it is held. A test that makes other tests fail is worse than one that is only sharp on some machines — and it is sharp
    /// wherever a tool is genuinely absent.
    ///
    /// `git` carries the "is it sharp at all" half: it is the one listed tool that can be missing.
    ///
    /// The fleet root is pinned too: with `$SKEIN_FLEET_ROOT` unset the report would measure the
    /// disk of the fleet this suite runs on, and the verdict would be a reading of somebody's free
    /// space (SKEIN-690). What the fixture has to be, and why an
    /// ordinary temp directory is not enough, is in the test.
    #[test]
    fn a_missing_tool_is_one_fault_and_not_five() {
        let _g = crate::testutil::env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        // A stand-in for the crossing. `health_report` reads the machine's facts through a
        // fleet-scope command, and `Place::spawning` refuses a test process that installed no
        // stand-in rather than running one for real (SKEIN-530). It is also what makes the
        // disk verdict below the same on every machine — see the note there.
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::READINGS]);
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // **A fleet root that does not exist, and the "does not exist" is the load-bearing half.**
        // Unpinned, `fleet_root()` is `/boxes` — the live fleet on any machine running skein — and
        // `disk_health` measures it with `df`. That is what made this test's verdict track the
        // machine's free space: at 91% used it FAILED 3 of 3 runs and at 74% it passed 3 of 3, same
        // binary, and the message accused `health.rs` of inventing a fault (SKEIN-690).
        //
        // A pin at an ordinary fixture directory does not fix that, and this was measured rather
        // than assumed: pointed at the tempdir above, the check came back "the boxes' disk is 77%
        // full" — the same overlay, because `/tmp` and `/boxes` are one filesystem here. The
        // threshold is 85%, so the test would still fail on a full machine.
        //
        // The check is `Unknown` here — which is the state this test's own message describes as "a
        // machine with no fleet", and the state the tri-state exists to have. It is asserted below
        // rather than left as a happy accident.
        //
        // **By which route** (SKEIN-770): not `disk_verdict`'s `disk_total == 0` arm.
        // The measuring command is stood in for above by one that does nothing, so it succeeds
        // with EMPTY output, `parse_resources` finds no `mem_total` and `fleet_resources` answers
        // `None`, which is `disk_health`'s own arm. The assertion below holds by either route; the
        // pin on `SKEIN_FLEET_ROOT` is load-bearing for every other check in the report.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("no-fleet-here"));
        // And the cgroup root where nothing is: the report reads the fleet's resources, whose
        // script names it, and `util::cgroup_root` refuses an unpinned test (SKEIN-1840).
        let mut cgroups = crate::testutil::env_pins();
        cgroups.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        // **The second time, from a third side** (SKEIN-1632): the disk row also reads the disk
        // skein's volume is on (SKEIN-1286), with `df` on `$SKEIN_HOME` — the temp directory above,
        // on the real disk — so a nearly full machine was a fault here again. Pinned to a disk
        // with room; what the row says about a full volume is `health::volume`'s test.
        let mut disk = crate::testutil::env_pins();
        disk.set(crate::util::TEST_DISK, "1000000 500000 480000");
        let report = health_report();
        drop(disk);
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");

        assert_eq!(
            report.disk.level,
            Level::Unknown,
            "the disk check answered from a real filesystem, so this test's verdict is again a \
             reading of how full the machine running it happens to be: {}",
            report.disk.detail
        );

        let faults: Vec<&str> = report
            .checks()
            .into_iter()
            .filter(|(_, check)| check.is_fault())
            .map(|(name, _)| name)
            .collect();
        assert!(
            faults
                .iter()
                .all(|name| [label("git"), label("gh"), label("warden")].contains(name)),
            "something that is not a tool is reported broken, which on a machine with no fleet \
             means a check invented a fault out of a question it could not put: {faults:?}"
        );
    }

    /// **No fault without a way out.** The parent property, in the only form that can be enforced.
    ///
    /// A recipe written by hand per check is right where somebody thought of it, and absent where
    /// they did not — and the check that nobody thought about is the one somebody is staring at.
    /// This walks the whole report, so a check added later with no fix fails here rather than in
    /// front of a person who is stuck. "The whole report" is not "this machine's report": the
    /// property is about every check having a recipe, and it holds for any home and any fleet, so
    /// the test pins both. Unpinned, it would resolve the owner's live `~/.skein`, stat every box
    /// tree under `/boxes` and open a session socket per running box, all to assert something about
    /// strings (SKEIN-530, SKEIN-646); the guard from SKEIN-626 refuses that.
    #[test]
    fn every_fault_says_what_would_fix_it() {
        let _g = crate::testutil::env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        // A stand-in for the crossing. `health_report` reads the machine's facts through a
        // fleet-scope command, and `Place::spawning` refuses a test process that installed no
        // stand-in rather than running one for real (SKEIN-530). It is also what makes the
        // disk verdict below the same on every machine — see the note there.
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::READINGS]);
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // Both, because this reaches a fleet path as well as a home: `$SKEIN_FLEET_ROOT` unset is
        // `/boxes`, and the disk and liveness checks act on what they find there.
        let fleet = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &fleet);
        // And the cgroup root where nothing is: the report reads the fleet's resources, whose
        // script names it, and `util::cgroup_root` refuses an unpinned test (SKEIN-1840).
        let mut cgroups = crate::testutil::env_pins();
        cgroups.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let report = health_report();
        // The one test that builds the real report, so the one place that can see `health_report`
        // write `counted` at all: a report that left it at its placeholder would send the page an
        // empty list, and every fault would lose its headline to the stale-session line
        // (SKEIN-1013). What the list holds is `the_report_tells_the_page_which_checks_count`'s.
        assert_eq!(
            report.counted,
            report.counted_on_the_wire(),
            "`health_report` sends `counted` as something other than what `OnBanner` says, so the \
             page cannot tell which fault is the reason its banner is up (SKEIN-1013)"
        );
        for (name, check) in report.checks() {
            if check.is_fault() {
                assert!(
                    !check.fix.trim().is_empty(),
                    "`{name}` is a fault with no way out: {}",
                    check.detail
                );
                // SKEIN-1839: and what leaving it costs, which is neither the way out nor the
                // diagnosis said again.
                assert!(
                    check.if_declined.trim().len() > 40
                        && check.if_declined != check.fix
                        && check.if_declined != check.detail,
                    "`{name}` is a fault that does not say what leaving it costs: {:?}",
                    check.if_declined
                );
            } else {
                assert!(
                    check.fix.is_empty(),
                    "`{name}` is not a fault and offers a fix anyway: {}",
                    check.fix
                );
                assert!(
                    check.if_declined.is_empty(),
                    "`{name}` is not a fault and says what leaving it costs anyway: {}",
                    check.if_declined
                );
            }
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **The one list is the whole list**: every check the report sends is named in
    /// [`HealthReport::checks_with_banner`], under the name serde sends it by (SKEIN-1000,
    /// SKEIN-1013).
    ///
    /// The destructuring in that function, with no `..`, makes a check added to the struct a compile
    /// error until it is named on one side or the other. This holds the two ways that goes quiet
    /// again: a `..` put back, or a check bound as `field: _` and left out of the array, either of
    /// which puts a check on the wire that `who_needs_you` and the banner never see, because both
    /// read the list. And the list's first column must be the key the page finds the check under.
    /// Read off the serialised report, which is what the page reads.
    ///
    /// **The concrete changes that make it fail:** `token_expiry: _` in the destructuring with its
    /// array entry deleted; an entry's first column spelled other than its field.
    #[test]
    fn every_check_the_report_sends_is_named_in_the_list() {
        let report = every_check_satisfied();
        let wire = serde_json::to_value(&report).expect("a health report serialises");
        let sent: std::collections::BTreeSet<&str> = wire
            .as_object()
            .expect("a health report is a JSON object")
            .iter()
            .filter(|(_, value)| value.get("level").is_some())
            .map(|(key, _)| key.as_str())
            .collect();
        let listed: std::collections::BTreeSet<&str> = report
            .checks_with_banner()
            .iter()
            .map(|(key, _, _)| *key)
            .collect();
        assert_eq!(
            sent, listed,
            "the checks the report sends and the ones `checks_with_banner` names are not the same \
             set. One sent and not listed is a check nothing looks at; one listed and not sent is a \
             name the page cannot find (SKEIN-1000, SKEIN-1013)"
        );
    }

    /// **Every check has one label, and it goes out with the report** (SKEIN-1186).
    ///
    /// One check under several names one click apart reads as several faults. There is one table,
    /// [`CHECK_LABELS`]: the page reads it from
    /// the report's `labels`, and the CLI through [`label`]. This asserts the table is complete and
    /// in the report's order, and that it goes out on the wire; `tests/ui/healthban.mjs` drives the
    /// banner and the pane from the served labels.
    ///
    /// **The concrete change that makes it fail:** swapping two rows of `CHECK_LABELS` fails `in
    /// the report's order`.
    #[test]
    fn every_check_has_one_label_and_every_surface_reads_it() {
        let report = every_check_satisfied();
        let order: Vec<&str> = report
            .checks_with_banner()
            .iter()
            .map(|(key, _, _)| *key)
            .collect();
        let labelled: Vec<&str> = CHECK_LABELS.iter().map(|c| c.key).collect();
        assert_eq!(
            labelled, order,
            "`CHECK_LABELS` must name every check exactly once, in the report's order — the \
             order is the page's, so the first counted fault it finds is `first_counted_fault`'s"
        );
        let names: std::collections::BTreeSet<&str> =
            CHECK_LABELS.iter().map(|c| c.label).collect();
        assert_eq!(
            names.len(),
            HealthReport::CHECK_COUNT,
            "two checks share a label, so a reader cannot tell which one is failing: {:?}",
            CHECK_LABELS
        );
        assert!(
            CHECK_LABELS.iter().all(|c| !c.label.trim().is_empty()),
            "a check with an empty label prints nothing where its name should be"
        );

        // On the wire, where the page reads it.
        let wire = serde_json::to_value(&report).expect("a health report serialises");
        let served: Vec<(&str, &str)> = wire["labels"]
            .as_array()
            .expect("`labels` goes out as a list")
            .iter()
            .map(|l| {
                (
                    l["key"].as_str().expect("a label has a key"),
                    l["label"].as_str().expect("a label has a label"),
                )
            })
            .collect();
        assert_eq!(
            served,
            CHECK_LABELS
                .iter()
                .map(|c| (c.key, c.label))
                .collect::<Vec<_>>(),
            "the report does not serve the labels the CLI prints"
        );
    }

    /// **A fleet with no warden is not a fault and cannot turn the banner red** (SKEIN-1184).
    ///
    /// The owner's decision (`docs/decisions/warden-audits-and-observes.md`) makes the warden
    /// optional, so the first screen neither waits on it nor goes red over it. This is the banner
    /// half; the checklist
    /// half is `tests/ui/onboarding.mjs`, against the real page.
    ///
    /// **The concrete change that makes it fail:** marking `warden` `Counted` fails `even a warden that answers wrongly does not raise the banner`.
    /// Planted.
    #[test]
    fn a_missing_warden_does_not_turn_the_banner_red() {
        let _g = crate::testutil::env_lock();
        let _warden = crate::testutil::no_warden();
        let mut report = every_check_satisfied();
        // The real line for a warden nobody started, not a fixture of one.
        report.warden = warden_health(crate::warden_client::sighting());
        assert!(
            !report.warden.is_fault(),
            "no warden answering is reported as a fault: {:?}",
            report.warden
        );
        assert_eq!(report.first_counted_fault(), None);
        // And the stronger half, which is the disposition itself: even the one warden state that
        // IS a fault — something answering on its port that is not a warden — is for the
        // diagnostics pane, not for the banner.
        report.warden = HealthCheck::unsatisfied(
            "something else is on that port",
            "check it",
            "host commands are shown rather than done",
        );
        assert_eq!(
            report.first_counted_fault(),
            None,
            "even a warden that answers wrongly does not raise the banner: the warden is optional, \
             and a banner red over a part somebody chose not to run is read past next time"
        );
        assert!(
            !report.counted_on_the_wire().contains(&"warden"),
            "the page is told the warden may headline the banner"
        );
        // Non-vacuity: the same report does go red for a counted check.
        report.disk = HealthCheck::unsatisfied(
            "the disk is full",
            "clear it",
            "builds die part way in every box",
        );
        assert_eq!(report.first_counted_fault(), Some("disk"));
    }

    /// A report built here with every check satisfied, so that one check's level is the only
    /// thing a test moves. `health_report`'s own fixture cannot do this job: it has a fault of its
    /// own (no warden answers a test process, by design), so `ok` is already false there.
    ///
    /// The literal names all 27 fields, which is deliberate and costs nothing to keep: a field
    /// added to `HealthReport` stops this compiling, in the same breath as the destructuring in
    /// `checks_with_banner`.
    fn every_check_satisfied() -> HealthReport {
        let satisfied = || HealthCheck::satisfied("nothing wrong with this one");
        HealthReport {
            // `true` would be a lie the tests then assert around: `ok` is whatever
            // `first_counted_fault` says, and that is what they read.
            ok: false,
            counted: Vec::new(),
            build: BUILD_REVISION,
            labels: &CHECK_LABELS,
            git: satisfied(),
            gh: satisfied(),
            probes: satisfied(),
            mailbox: satisfied(),
            memory: satisfied(),
            disk: satisfied(),
            gitgate: satisfied(),
            token_expiry: satisfied(),
            proxy_injection: satisfied(),
            warden: satisfied(),
            cover: satisfied(),
            repairs: satisfied(),
            agent_trust: satisfied(),
            agent_login: satisfied(),
            logins: Vec::new(),
            expired_logins: Vec::new(),
            stale_logins: Vec::new(),
            dark_boxes: Vec::new(),
            stale_boxes: Vec::new(),
            uncovered_boxes: Vec::new(),
            uncapped_boxes: Vec::new(),
            unowned: None,
            runtimes: Vec::new(),
            git_credential: String::new(),
        }
    }

    /// **What turns the banner red is `OnBanner::Counted` and nothing else** (SKEIN-1003).
    ///
    /// The arithmetic on its own, against [`every_check_satisfied`], so that one check's level is
    /// the only thing moving — an assertion that `ok` *becomes* false could not fail against
    /// `health_report`'s own fixture, which is false already.
    ///
    /// **The concrete changes that make it fail, named before it was written:** marking `gh`
    /// `NotCounted` fails `a counted check decides it`; marking `warden` `Counted` fails `a check the
    /// banner does not count cannot raise it`.
    #[test]
    fn only_a_counted_check_turns_the_banner_red() {
        let mut report = every_check_satisfied();
        // The absence has to have been a presence: a report that was never clean would make every
        // assertion below unfalsifiable.
        assert_eq!(
            report.first_counted_fault(),
            None,
            "the fixture starts with every check satisfied, so nothing can be a fault in it yet"
        );

        report.warden = HealthCheck::unsatisfied(
            "no warden answers",
            "start one",
            "host commands are shown rather than done",
        );
        assert_eq!(
            report.first_counted_fault(),
            None,
            "a check the banner does not count cannot raise it — `warden` is `NotCounted`, and a \
             banner that goes red for a reason its owner knows is fine is a banner people learn \
             to read past (SKEIN-913)"
        );

        report.gh = HealthCheck::unsatisfied(
            "GitHub could not be reached at all",
            "allow egress to github.com",
            "no box can push",
        );
        assert_eq!(
            report.first_counted_fault(),
            Some("gh"),
            "a counted check decides it, and `gh` is the case the item was filed for: it is \
             \"curl is installed\" and \"GitHub can be reached at all\", and while `ok` was a \
             hand-written list that did not name it, a fleet with no route to GitHub showed no \
             banner whatever (SKEIN-1003)"
        );
    }

    /// **The report tells the page which checks may raise its banner, under the names the page
    /// reads them by** (SKEIN-1013).
    ///
    /// The banner's headline is one sentence, and the owner's rule is that it is always the reason
    /// the banner is up — so the page takes it from the first failing check that is `Counted`. It
    /// cannot know which those are unless the report says: `OnBanner` is the one place that
    /// decides, and a page with its own list would be the second (SKEIN-1003). This reads the
    /// report *as serde writes it*, because the property is about the wire and not about a Rust
    /// value: a name in `counted` that is not a key of the serialised report is a check the page
    /// can never find, and its fault could never be the headline.
    ///
    /// **The concrete changes that make it fail, named before it was written:** mapping
    /// `counted_on_the_wire` to the first column (the label) instead of the second fails
    /// `every name counted sends is a check the report carries`, on "token life", "proxy
    /// credential" and "isolation"; leaving `disk` out of `counted_on_the_wire` fails `the checks
    /// the report does not offer are exactly the NotCounted ones`; marking `warden` `Counted`
    /// leaves the last assertion to fail when it is the only `NotCounted` check — `warden` is
    /// `NotCounted` today — which is what that assertion is there for. All three planted.
    #[test]
    fn the_report_tells_the_page_which_checks_count() {
        let mut report = every_check_satisfied();
        report.counted = report.counted_on_the_wire();
        let wire = serde_json::to_value(&report).expect("a health report serialises");
        let wire = wire.as_object().expect("a health report is a JSON object");
        // Every key serde wrote that is shaped like a check.
        let checks: std::collections::BTreeSet<&str> = wire
            .iter()
            .filter(|(_, value)| value.get("level").is_some())
            .map(|(key, _)| key.as_str())
            .collect();
        // The whole report was read before anything is concluded from it: an empty set would make
        // both assertions below true of nothing.
        assert_eq!(
            checks.len(),
            HealthReport::CHECK_COUNT,
            "found {} check-shaped keys on the wire and the report has {} checks: {checks:?}",
            checks.len(),
            HealthReport::CHECK_COUNT
        );
        let counted: std::collections::BTreeSet<&str> = wire["counted"]
            .as_array()
            .expect("`counted` goes out as a list")
            .iter()
            .map(|name| name.as_str().expect("`counted` is a list of names"))
            .collect();
        let strangers: Vec<&&str> = counted.difference(&checks).collect();
        assert!(
            strangers.is_empty(),
            "every name counted sends is a check the report carries, and these are not keys of \
             the report at all: {strangers:?}. The page looks a check up by the name serde gives \
             it, so a fault under any of these could never be the banner's headline (SKEIN-1013)"
        );
        let not_counted: std::collections::BTreeSet<&str> = report
            .checks_with_banner()
            .into_iter()
            .filter(|(_, _, banner)| matches!(banner, OnBanner::NotCounted(_)))
            .map(|(wire, _, _)| wire)
            .collect();
        assert_eq!(
            checks
                .difference(&counted)
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            not_counted,
            "the checks the report does not offer are exactly the NotCounted ones. One missing \
             from `counted` loses the headline to a check that cannot raise the banner; one extra \
             hands the headline to a check whose fault is not why the banner is up"
        );
        assert!(
            !not_counted.is_empty() && !counted.contains("warden"),
            "`warden` is `NotCounted` today, so this fixture has something to leave out — if that \
             changed, the assertion above compares two empty sets and says nothing"
        );
    }

    /// Every fault this module can build, each through the function that builds it in production,
    /// over inputs that make it a fault, with the name it is reported under. Also the one check
    /// that is not a fault and still proposes a step: `signals` for a box whose record does not
    /// say (SKEIN-1915), which is `unknown` with a fix.
    ///
    /// **A new way to build a fault belongs here**, and nothing finds it for you: what is not
    /// listed is not checked by the test below.
    fn every_fault() -> Vec<(&'static str, HealthCheck)> {
        use crate::fleet::versions::{Rolled, Rollouts};
        use crate::gitgate::{CredentialLife, GhToken, Life};
        use crate::health::volume::{with_volume_and_allowances, VolumeDisk};
        let mut rolled = Rollouts::default();
        rolled.current.insert(
            "claude".into(),
            Rolled {
                entry: "claude@2.1.314".into(),
                previous: None,
                at: 0,
            },
        );
        let full_disk = crate::fleet::FleetResources {
            disk_total: 60_000,
            disk_used: 59_000,
            images_total: 50_000,
            images_used: 49_000,
            ..Default::default()
        };
        let disk = |biggest: Vec<(String, u64)>| {
            disk_verdict(
                &full_disk,
                move |_| biggest,
                || Ok(Vec::new()),
                || Ok(Vec::new()),
                || Ok(Vec::new()),
                5,
                chrono::Utc::now,
            )
        };
        let row = |name: &str, hook: &str, ceiling: &str| crate::board::BoxView {
            name: name.into(),
            hook_health: hook.into(),
            ceiling: ceiling.into(),
            ..Default::default()
        };
        let on_the_board = |views: Vec<crate::board::BoxView>| {
            let mut probes = HealthCheck::satisfied("installed for 1 managed repos");
            let mut memory = HealthCheck::satisfied("3.0G across all boxes");
            box_faults(views, &mut probes, &mut memory);
            [probes, memory]
        };
        let wall = |unscoped: &[(&str, &str)], unrecorded: &[&str]| SignalWall {
            unscoped: unscoped
                .iter()
                .map(|(name, why)| (name.to_string(), why.to_string()))
                .collect(),
            unrecorded: unrecorded.iter().map(|n| n.to_string()).collect(),
            workshop: Vec::new(),
        };
        let life = |source, repos: &[&str], life| CredentialLife {
            source,
            label: "a GitHub token".into(),
            id: String::new(),
            repos: repos.iter().map(|r| r.to_string()).collect(),
            life,
        };
        let expires = |days| Life::Expires {
            when: "2026-12-20 00:00:00 UTC".into(),
            days,
        };
        let refused = || Life::Unanswered("GitHub said 401 Bad credentials".into());
        let volume = VolumeDisk {
            path: "/home/agent/.skein".into(),
            total: 100_000,
            used: 99_000,
            avail: 1_000,
        };
        let one = |name: &str| vec![name.to_string()];
        let restart = |stale: &[&str]| {
            [RestartToApply {
                name: "web-main".into(),
                stale: stale.iter().map(|k| k.to_string()).collect(),
            }]
        };

        let mut faults = vec![
            (
                "box agent",
                super::agent::box_agent_verdict(&rolled, &|_| false, &[]),
            ),
            ("memory", no_memory_ceiling()),
            ("memory", memory_fault("3.0G across all boxes", 2, 1, "")),
            (
                "memory",
                memory_fault("3.0G across all boxes", 0, 0, "web-main"),
            ),
            ("git", missing_tool("git")),
            ("gh", no_curl()),
            ("gh", github_reach_line(GithubReach::Blocked, "skein-fleet")),
            (
                "proxy_injection",
                proxy_injection_line(ProxyCredential::Injected { ceiling: 5000 }, "skein-fleet"),
            ),
            (
                "probes",
                probes_line(1, &one("web missing skein/bin/mailbox.sh")),
            ),
            (
                "mailbox",
                mailbox_line(&one("web mailbox directory missing")),
            ),
            ("disk", disk(Vec::new())),
            ("disk", disk(vec![("web-main".into(), 14_000)])),
            (
                "disk",
                with_volume_and_allowances(
                    HealthCheck::satisfied("the boxes' disk is 10% full"),
                    Some(volume),
                    &[("web-main".into(), 9_000, 5_000)],
                ),
            ),
            ("warden", not_a_warden("a 404".into(), "127.0.0.1:7879")),
            ("cover", cover_health(&restart(&["launcher"]))),
            ("cover", cover_health(&restart(&["telemetry"]))),
            (
                "signals",
                signals_health(&wall(&[("web-main", "no-skein")], &[])),
            ),
            (
                "signals",
                signals_health(&wall(&[("web-main", "abi")], &[])),
            ),
            ("signals", signals_health(&wall(&[], &["web-main"]))),
            (
                "starts",
                starts_health(&[("web-main".into(), "Cloning".into())]),
            ),
            (
                "gitgate",
                identity_gone_row(&[("acme".into(), "work".into())]),
            ),
            (
                "gitgate",
                identity_row(&one("Which identity is acme/web's?")),
            ),
            (
                "gitgate",
                nothing_can_issue("no usable credential", &one("x")),
            ),
            (
                "agent_trust",
                trust_health(&[("web-main".into(), TrustPrompt::Untrusted)]),
            ),
            (
                "agent_trust",
                trust_health(&[("web-main".into(), TrustPrompt::IgnoresTrust)]),
            ),
            (
                "agent_login",
                login_health(&[("web-main".into(), LoginPrompt::Absent)], true),
            ),
            (
                "agent_login",
                login_health(&[("web-main".into(), LoginPrompt::Expired)], false),
            ),
            (
                "repairs",
                repairs_from(Some(&Err("no".into())), None, &serde_json::Value::Null),
            ),
            (
                "repairs",
                repairs_from(None, None, &serde_json::json!({"failed": "sudo refused"})),
            ),
        ];
        // A box's row puts its fault on one of the two checks: `probes` for one whose signals do
        // not arrive, `memory` for one outside the ceiling.
        for (row, on) in [
            (row("dark", "never", ""), 0),
            (row("lost", "misfiled", ""), 0),
            (row("early", "", "uncapped no-limit-computed"), 1),
            (row("loose", "", "uncapped no-cgroup"), 1),
        ] {
            let [probes, memory] = on_the_board(vec![row]);
            faults.push(match on {
                0 => ("probes", probes),
                _ => ("memory", memory),
            });
        }
        // Each place a credential is kept, with the deadline inside the window, past, and refused.
        for source in [
            GhToken::Environment,
            GhToken::ReadToken,
            GhToken::WritePat,
            GhToken::GhCli,
        ] {
            for repos in [&[][..], &["acme/web"][..]] {
                for days in [3, -2] {
                    faults.push((
                        "token_expiry",
                        token_expiry_line(&[life(source, repos, expires(days))], "skein-fleet"),
                    ));
                }
                faults.push((
                    "gh",
                    credential_refusal_line(
                        HealthCheck::satisfied("available"),
                        &[life(source, repos, refused())],
                        &["acme/web".into()],
                        "skein-fleet",
                    ),
                ));
            }
        }
        faults
    }

    /// **Every fault skein builds names only commands `skein help` lists, says what leaving it
    /// costs, and calls a write token by its one name** (SKEIN-452, SKEIN-1319, SKEIN-1839).
    ///
    /// Each fault is built by the function that builds it in production ([`every_fault`]) and its
    /// three sentences are read as a person is shown them. A fix that tells somebody to run
    /// a verb skein does not have reads as skein being broken twice over; a cost that says nothing ("the fault stays") leaves no choice to make; and
    /// "per-repo token" is a name the cockpit does not show anywhere, so a person following it
    /// looks for a thing that is not there.
    ///
    /// **What would make it fail:** a fix naming a verb `skein help` does not list; a cost under 40
    /// characters, or one that is the fix or the diagnosis said again; any of the three sentences
    /// saying "per-repo token"; one of the inputs not building a fault.
    #[test]
    fn every_fault_names_only_listed_commands_and_says_what_leaving_it_costs() {
        let _g = crate::testutil::env_lock();
        let _warden = crate::testutil::no_warden();
        // A few of the sentences name a path under skein's home or the fleet's root, and a test
        // process resolves neither until it says where they are (SKEIN-626, SKEIN-690).
        let (home, fleet) = (crate::testutil::tempdir(), crate::testutil::tempdir());
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &fleet);
        let verbs = crate::help::verbs();
        for expected in ["ls", "start", "stop", "restart", "login", "add", "doctor"] {
            assert!(
                verbs.contains(expected),
                "`skein help` was read as listing no `{expected}`, so this proves nothing: {verbs:?}"
            );
        }
        let mut wrong = Vec::new();
        let faults = every_fault();
        for (name, check) in &faults {
            let said = format!("{name}: {:?}", check.detail);
            if !check.is_fault() && check.fix.is_empty() {
                wrong.push(format!(
                    "{said} is not a fault, so nothing about it was checked"
                ));
                continue;
            }
            for cost in check.if_declined.split("; and ") {
                if cost.trim().chars().count() < 40 {
                    wrong.push(format!(
                        "{said} costs {cost:?}, which does not say what stops working, for whom, \
                         or for how long"
                    ));
                }
            }
            if check.if_declined == check.fix || check.if_declined == check.detail {
                wrong.push(format!(
                    "{said}: what leaving it costs is the fault said again"
                ));
            }
            for text in [&check.detail, &check.fix, &check.if_declined] {
                for named in text.split("`skein ").skip(1) {
                    let verb: String = named
                        .chars()
                        .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                        .collect();
                    if !verbs.contains(verb.as_str()) {
                        wrong.push(format!(
                            "{said} tells somebody to run `skein {verb}`, which `skein help` does \
                             not list"
                        ));
                    }
                }
                if text.contains("per-repo token") {
                    wrong.push(format!(
                        "{said} says \"per-repo token\": say \"write token\", and where it goes \
                         (ticked for its repo under Settings → GitHub identities)"
                    ));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {} faults:\n  {}",
            wrong.len(),
            faults.len(),
            wrong.join("\n  ")
        );
    }
    /// SKEIN-2020: the boxes' tree is said on the memory line only where Docker is rootless: as
    /// one ceiling where it is, and as a fault with its reason where the boxes were kept in root's
    /// `skein`. An sbx fleet's line is untouched whatever the tree. Fails if the fallback is said on
    /// a rootful fleet, or not said as a fault on a rootless one.
    #[test]
    fn the_boxes_tree_is_said_on_the_memory_line_only_beside_a_rootless_docker() {
        let kept = crate::fleet::BoxesTree::Kept("the mount has no nsdelegate".into());
        let mut sbx = HealthCheck::satisfied("plan");
        boxes_tree_said(&kept, false, &[], &mut sbx);
        boxes_tree_said(
            &crate::fleet::BoxesTree::UserManager,
            false,
            &[("web-main".into(), true)],
            &mut sbx,
        );
        assert_eq!(sbx.detail, "plan");
        assert!(!sbx.is_fault());
        let mut image = HealthCheck::satisfied("plan");
        boxes_tree_said(&kept, true, &[], &mut image);
        assert!(image.is_fault(), "{image:?}");
        assert!(image.detail.contains("no nsdelegate"), "{}", image.detail);
        assert!(!image.fix.is_empty() && !image.if_declined.is_empty());
        let mut one = HealthCheck::satisfied("plan");
        let there = [("web-a".to_string(), true), ("web-b".to_string(), false)];
        boxes_tree_said(
            &crate::fleet::BoxesTree::UserManager,
            true,
            &there,
            &mut one,
        );
        assert!(!one.is_fault());
        assert_eq!(
            one.detail,
            "plan. Boxes and their containers share one ceiling, on agent's skein.slice, where \
             these run: web-a, web-b; with containers beside them: web-a"
        );
    }
}
