//! The one report the cockpit and `skein doctor` render, and the look at the boxes that most of its
//! checks come from. Which checks there are is [`LOOKS`]'s.

use super::*;

/// **Whether a check's fault turns the cockpit's health banner red**, said on the check's own record
/// ([`Answer::banner`]): an exclusion is argued where the check is, not achieved by its absence from a
/// list somewhere else (SKEIN-1003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnBanner {
    /// A fault here sets `ok = false`, so the banner appears and the page names it, under the label
    /// the report serves in `labels`.
    Counted,
    /// A fault here is *reported* — the diagnostics pane, the work queue, and the banner's own
    /// list once it is up for some other reason — but never raises the banner on its own, for the
    /// reason given.
    ///
    /// A check that goes red for somebody else's reason teaches people to read past the banner,
    /// and the next red is read past too (SKEIN-913) — so this is a real half, not a waiting room.
    NotCounted(&'static str),
}

/// Why `warden` is [`OnBanner::NotCounted`].
pub(super) const WARDEN_IS_OPTIONAL: &str =
    "the warden is optional (docs/decisions/warden-audits-and-observes.md): \
     without one, skein shows the person the command a warden would have run, so its absence is \
     not a fault the fleet has — and a banner that is red for a state somebody chose teaches them \
     to read past the next one (SKEIN-913)";

/// Each check as the report carries it, in [`LOOKS`]' order: on the wire, one key each.
#[derive(Debug, Clone, Default)]
pub struct Checks(pub Vec<(&'static Answer, HealthCheck)>);

impl Serialize for Checks {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_map(self.0.iter().map(|(a, check)| (a.key, check)))
    }
}

impl std::ops::Index<&str> for HealthReport {
    type Output = HealthCheck;
    /// The check named `key`, which must be one there is.
    fn index(&self, key: &str) -> &HealthCheck {
        let found = self.checks.0.iter().find(|(a, _)| a.key == key);
        &found.unwrap_or_else(|| panic!("no check named {key}")).1
    }
}

impl HealthReport {
    /// Every check in the report, by the label a person reads: what the Inbox and `skein doctor`
    /// walk, whether or not it reaches the banner.
    pub fn checks(&self) -> impl Iterator<Item = (&'static str, &HealthCheck)> {
        self.checks.0.iter().map(|(a, check)| (a.label, check))
    }

    /// **The first check that is both a fault and counted**, by its name on the wire: what turns the
    /// banner red, beside a stale session. `Unknown` is not a fault, so a question skein could not
    /// put turns nothing red.
    pub fn first_counted_fault(&self) -> Option<&'static str> {
        self.checks
            .0
            .iter()
            .find(|(a, check)| a.banner == OnBanner::Counted && check.is_fault())
            .map(|(a, _)| a.key)
    }

    /// The report over `checks` and what the look at the boxes found beside them.
    pub(super) fn of(checks: Checks, boxes: Option<BoxesSaid>) -> HealthReport {
        let all = || checks.0.iter().map(|(a, _)| *a);
        let mut report = HealthReport {
            ok: false,
            counted: all()
                .filter(|a| a.banner == OnBanner::Counted)
                .map(|a| a.key)
                .collect(),
            labels: all().collect(),
            build: BUILD_REVISION,
            checks,
            boxes,
            unowned: crate::fleet::unowned_report(),
            runtimes: supported_runtimes(),
            git_credential: crate::gitgate::box_credential().label(),
        };
        // Stale sessions are not a check: the banner prints how many there are.
        let stale = report.boxes.iter().any(|b| !b.stale_boxes.is_empty());
        report.ok = report.first_counted_fault().is_none() && !stale;
        report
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
    /// **Which checks may raise the banner**, by their names on the wire, in the order of `labels`:
    /// `ok` says whether the banner is up, and this which checks can be the reason (SKEIN-1013).
    pub counted: Vec<&'static str>,
    /// Every check's key and the one label a person reads for it.
    pub labels: Vec<&'static Answer>,
    /// Which build is answering: [`BUILD_REVISION`]. On the report because /api/health is the one
    /// surface every deployment serves — the cockpit, curl, and a box all reach it — so it is where
    /// "is the fix deployed" gets answered without grepping HTML for marker strings.
    pub build: &'static str,
    #[serde(flatten)]
    pub checks: Checks,
    /// Absent until the boxes have been looked at once: no login is said to be missing before then.
    #[serde(flatten)]
    pub boxes: Option<BoxesSaid>,
    /// Running containers no box owns and deleted boxes' processes that still run, as the Fleet
    /// page and `skein doctor` say them ([`crate::fleet::unowned_said`]); empty when there are none.
    ///
    /// Not a `HealthCheck`, for two reasons. It carries commands, while a check that is not a fault
    /// must offer no fix. And nothing it finds is a fault: skein did not start these containers and
    /// does not remove them. What has ended since the server last looked is left out. `None` until the server's own pass has run once, because the report is
    /// polled and must not ask docker itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unowned: Option<Vec<crate::fleet::Said>>,
    pub runtimes: Vec<RuntimeInfo>,
    /// How boxes get GitHub credentials, named — or empty when nobody has chosen.
    ///
    /// Empty is a real state: all three paths are opt-in, so a fresh fleet has no way to push until
    /// someone picks one, and the first-run checklist asks on the strength of this field.
    pub git_credential: String,
}

/// What the look at the boxes finds beside its checks: the fleet's logins, and the boxes named.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BoxesSaid {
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
    pub stale_logins: Vec<crate::fleet::StaleLogin>,
    pub dark_boxes: Vec<String>,
    pub stale_boxes: Vec<String>,
    /// Running boxes a restart would change, whose reasons the `cover` check says.
    ///
    /// Named rather than counted because the fix is per box and costs the agent's unfinished work:
    /// "3 boxes" is not something anybody can act on at the moment they read it.
    pub uncovered_boxes: Vec<String>,
    /// Running boxes with no memory ceiling on them at all.
    ///
    /// Named rather than counted, because the two reasons need different people: skein's own plan
    /// producing nothing for a box is a restart, and a sandbox that will not delegate cgroups is a
    /// different fleet.
    pub uncapped_boxes: Vec<String>,
}

/// The memory check when something was killed for it: the fleet's count in the last hour,
/// and which boxes it happened in (SKEIN-1504). Either can be there without the other, because
/// the two are read on different ticks.
fn memory_fault(divided: &str, killed: u64, restarts: u64, boxes: &str) -> HealthCheck {
    let count = match killed {
        0 => String::new(),
        n => format!(
            " The kernel has killed {n} process(es) for memory in the last hour{}.",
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

/// The board [`board_moved`] was last given, until a look at the boxes takes it.
static MOVED: std::sync::Mutex<Option<Board>> = std::sync::Mutex::new(None);

/// How old a board may be and still be what a look at the boxes goes by.
const MOVED_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// Have the boxes looked at now, by `board`: the caller has just read it and a row of it changed.
/// While boxes work that is every turn of the page's stream, so the look does not read the fleet
/// again for itself, which costs more than the board did (SKEIN-2125).
pub fn board_moved(board: Board) {
    *MOVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(board);
    crate::reconcile::happened(crate::reconcile::Happened::Board);
}

/// The board for one look: the one that woke it, with what the boxes have written since, or else
/// one read now. Not one whose reading began before something was last done here, a box stopped or a
/// setting saved, which it may not show.
fn board_to_look_at() -> Board {
    let acted = crate::reconcile::registry().acted();
    let moved = MOVED.lock().unwrap_or_else(|e| e.into_inner()).take();
    moved
        .filter(|b| b.began.elapsed() < MOVED_FOR && acted.is_none_or(|at| at < b.began))
        .map_or_else(crate::board::read, Board::caught_up)
}

/// The look at the boxes and what they share: their stores and reports, the board's rows, the
/// fleet's memory and its logins. One look for six checks, because they are read from the same rows.
///
/// It is over in a few milliseconds, so where no setting was ever saved, `/api/health` and `skein
/// doctor` can show a fault written just after a row changed up to 1.6 s later than a look that read
/// the fleet again, slowly, for itself would; the Inbox shows none later, and that is accepted
/// (SKEIN-2146).
pub(super) fn look_at_the_boxes() -> Found {
    // Named in GiB rather than MiB: these are numbers a person compares against how much memory the
    // Mac has, and 15975 does not read as "about sixteen gigabytes" at a glance.
    let gib = |mib: u64| format!("{:.1}G", mib as f64 / 1024.0);
    // Every box shares one sandbox, so there is always a division to report.
    // How the memory is divided, and whether the division is actually being *hit*. A plan is a
    // claim about what should happen; the kernel's counters are what did. The fleet had been
    // throttling ninety thousand times an hour and the only place that showed was a file nobody read.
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
    // What reads per repo below has none to look at while the list cannot be read, and the probes
    // line says that.
    let (repos, repos_unread) = match load_repos() {
        Ok(repos) => (repos, None),
        Err(why) => (Vec::new(), Some(why)),
    };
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
        if let Some(why) = store_fault(store) {
            probe_errors.push(format!("{}: {why}", repo.id));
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
    // Only now, so that the rows are as late a reading as this look can go by.
    let board = board_to_look_at();
    // Each box's boot report, out of its own reports (SKEIN-1954): it was the store's
    // `skein/boot/<box>.json`, where any box of the repo could write lines about a sibling here.
    if let Ok(entries) = fs::read_dir(crate::reports::reports_dir()) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().and_then(crate::util::Name::new) else {
                continue;
            };
            let box_name = name.as_str();
            // A folder with no row, of a box that is not placed, is read here.
            let read;
            let said = match board.said.get(box_name) {
                Some(said) => said,
                None => {
                    read = crate::signals::Reports::read(box_name);
                    &read
                }
            };
            let boot = said.boot.as_ref();
            let jq_available = boot.and_then(|value| value.get("jq")?.as_bool());
            if jq_available == Some(false) {
                mailbox_errors.push(format!("{box_name} is missing required jq"));
            }
            let tmux_available = boot.and_then(|value| value.get("tmux")?.as_bool());
            if tmux_available == Some(false) {
                probe_errors.push(format!("{box_name} is missing required tmux"));
            }
            if boot
                .and_then(|value| value.get("shared_home")?.as_str())
                .is_some_and(|state| state != "linked")
            {
                probe_errors.push(format!("{box_name} shared home is unavailable"));
            }
            if boot
                .and_then(|value| value.get("agent_guide")?.as_str())
                .is_some_and(|state| state != "installed")
            {
                probe_errors.push(format!("{box_name} durable agent guidance is unavailable"));
            }
            // What Claude Code will ask before it starts (SKEIN-1628), unless the box's mod has
            // reported since the record was written, which it does only past both prompts. The
            // trust half from the record; the login half from the box's home as it is now
            // (`box_login`, SKEIN-1516), read only for a box not yet past them.
            if let Some(boot) = boot {
                if !got_past(&said.engine, boot) {
                    let trust = trust_prompt_of(boot, said.launch.as_ref());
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
    let mut probes = match &repos_unread {
        Some(why) => repos_unread_line(why),
        None => probes_line(repos.len(), &probe_errors),
    };
    let mailbox = mailbox_line(&mailbox_errors);
    let BoxFaults {
        dark_boxes,
        stale_boxes,
        uncovered,
        uncapped_boxes,
    } = box_faults(board.views, &mut probes, &mut memory);
    if crate::fleet::docker_rootless() {
        let tree = crate::fleet::boxes_tree();
        let there = boxes_in_tree(&tree);
        boxes_tree_said(&tree, true, &there, &mut memory);
    }
    // Deliberately NOT reported here: a box on hook-only turn state (its mod not loaded, the row's
    // `engine_health`) is not unhealthy — it degrades to exactly its pre-mod behaviour. Nagging in
    // the environment banner would be crying wolf; the caveat belongs on the row it applies to.
    let logins = crate::fleet::signed_in_runtimes_of(&runtime_logins);
    Found {
        checks: vec![
            probes,
            mailbox,
            memory,
            cover_health(&uncovered),
            trust_health(&trust_asking),
            // The shared login: whether a restart can hand a box a working one.
            login_health(&login_asking, logins.iter().any(|r| r == "claude")),
        ],
        boxes: Some(BoxesSaid {
            logins,
            expired_logins: crate::fleet::expired_of(&runtime_logins),
            stale_logins: crate::fleet::stale_of(&runtime_logins, now_ms),
            dark_boxes,
            stale_boxes,
            uncovered_boxes: uncovered.into_iter().map(|b| b.name).collect(),
            uncapped_boxes,
        }),
        again: None,
    }
}

/// The `git` check: git is how skein mirrors a repo and reads a box's branch and diff.
pub(super) fn git_health() -> HealthCheck {
    match program_on_path("git") {
        true => HealthCheck::satisfied("available"),
        false => missing_tool("git"),
    }
}

/// The `gh` check: whether GitHub can be read, from the nearest wall outwards. curl, which carries
/// every call; the fleet's GitHub broker, once it has started one (SKEIN-2002), since every box then
/// goes through it; whether GitHub is reachable at all, which a deny-by-default egress policy
/// refuses rather than answers (SKEIN-548, SKEIN-926); and a credential GitHub refuses, from the
/// `token_expiry` look's reading, with no request of its own (SKEIN-1277).
pub(super) fn github_health() -> HealthCheck {
    if !crate::github::have_curl() {
        return no_curl();
    }
    let home = crate::config::skein_home();
    // The running boxes whose broker switch is on while the broker is not running (SKEIN-2024): the
    // same broker as one not answering, seen from its boxes, so it is said over that.
    let mut without: Vec<String> = crate::fleet::fleet_liveness()
        .into_iter()
        .filter(|(name, up)| *up && crate::fleet::broker_switch_without_broker(name))
        .map(|(name, _)| name)
        .collect();
    without.sort();
    let without = broker_not_running_line(&without);
    if let Some(down) = gh_broker_line(&home) {
        return without.unwrap_or(down);
    }
    let fleet = crate::place::fleet_sandbox();
    // None while the list cannot be read: the refusal then names no repo, and the probes line says
    // the list cannot be read.
    let slugs: Vec<String> = load_repos()
        .unwrap_or_default()
        .iter()
        .filter_map(crate::gitgate::repo_slug)
        .collect();
    let readings = credential_readings();
    let line = credential_refusal_line(github_reach_health(&fleet), &readings, &slugs, &fleet);
    match line.is_fault() {
        true => line,
        false => without.unwrap_or(line),
    }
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
/// What is wrong with the store at `store`, or `None` when it is a directory. One that is not there
/// and one that cannot be looked at are different faults with different ways out.
fn store_fault(store: &Path) -> Option<String> {
    match fs::metadata(store) {
        Ok(meta) if meta.is_dir() => None,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Some(format!(
            "its store at {} cannot be read: {e}",
            store.display()
        )),
        _ => Some(format!(
            "its store does not exist at {} — nothing is installed there because there is no there",
            store.display()
        )),
    }
}

/// The probes line while the repo list cannot be read, `why`: whether anything is installed for a
/// repo is not known, and this is where the list is said to be the fault.
fn repos_unread_line(why: &str) -> HealthCheck {
    HealthCheck::unsatisfied(
        format!("{why}. Nothing about your repos has changed: skein leaves the file as it is"),
        "make that file readable by the user skein runs as, or if its contents are damaged, repair \
         them or put back a copy. skein reads it again by itself, with no restart. Do not delete \
         it: it is the only record of your repos and their settings",
        "no box starts and no GitHub token is renewed until it reads. Boxes that are running go on, \
         with the tokens they have",
    )
}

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

/// The boxes [`look_at_the_boxes`] names, in the board's own rows.
pub(super) struct BoxFaults {
    dark_boxes: Vec<String>,
    stale_boxes: Vec<String>,
    uncovered: Vec<RestartToApply>,
    uncapped_boxes: Vec<String>,
}

/// Has a box in `state` had no time to report yet: its start is under way, or its agent started
/// within the last minute ([`crate::signals::MOD_GRACE_SECS`])?
fn still_starting(state: &str) -> bool {
    ["starting", crate::signals::AGENT_STARTING].contains(&state)
}

/// What the board's rows say is wrong with the boxes themselves, put on the two checks it belongs to
/// — `probes` for a box whose signals do not arrive, `memory` for one outside the ceiling — each
/// with the step that clears it. Apart from [`look_at_the_boxes`] so a test can hand it rows, since the
/// board's tokens for these are drawn nowhere and these lines are where a person reads them.
pub(super) fn box_faults(
    mut views: Vec<crate::board::BoxView>,
    probes: &mut HealthCheck,
    memory: &mut HealthCheck,
) -> BoxFaults {
    // By name, not in the board's order, which moves whenever a box changes state: the same faults
    // of the same boxes read as other ones then, and the box a step names was another each time.
    views.sort_by(|a, b| a.name.cmp(&b.name));
    let dark_boxes = views
        .iter()
        .filter(|view| view.hook_health == "never" && !still_starting(&view.state))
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
            "{} running with no memory limit of {} own: {}",
            match uncapped_boxes.len() {
                1 => "One box is".to_string(),
                n => format!("{n} boxes are"),
            },
            match uncapped_boxes.len() {
                1 => "its",
                _ => "their",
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
                    "remove the misfiled signal — of {}/turn.json, session.json and task.json, \
                     delete the one whose `box` field names a different box — then restart {first} \
                     with Restart on its page, since starting its session is what exports \
                     SKEIN_BOX to its probes",
                    crate::reports::box_reports_dir(first).display()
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

    /// **What is wrong with the boxes reads the same whatever order the board has them in**
    /// (SKEIN-2146). The board's order is "who needs you first", so it moves as they work.
    ///
    /// What would make it fail: a check that lists boxes, or picks the one its step names, in the
    /// order of the rows it was given.
    #[test]
    fn the_same_faults_read_the_same_whatever_the_boards_order() {
        // The step for a misfiled signal names the folder it is in, under the fleet's root.
        let _g = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", "/fleet");
        let said = |names: [&str; 2]| {
            let row = |name: &str, hook_health: &str| crate::board::BoxView {
                name: name.into(),
                hook_health: hook_health.into(),
                cover: "older".into(),
                stale: vec!["launcher".into()],
                ceiling: "uncapped no-limit-computed".into(),
                ..Default::default()
            };
            let mut said = String::new();
            for health in ["never", "stale", "misfiled"] {
                let mut probes = HealthCheck::satisfied("");
                let mut memory = HealthCheck::satisfied("");
                let views = names.map(|name| row(name, health)).to_vec();
                let faults = box_faults(views, &mut probes, &mut memory);
                let cover = cover_health(&faults.uncovered);
                said += &format!("{probes:?} {memory:?} {cover:?} {:?}", faults.dark_boxes);
            }
            said
        };
        let first = said(["api-main", "web-main"]);
        assert!(first.contains("web-main") && first.contains("api-main"));
        assert_eq!(first, said(["web-main", "api-main"]));
    }

    /// **A look at the boxes goes by the board that woke it, once, and never by one begun before
    /// something was done here** (SKEIN-2125). The board handed over has a row no file says, so
    /// what the look answers tells which of the two it went by.
    ///
    /// What would make it fail: the look reading the fleet for itself when it was given a board;
    /// a board used for a second look; one used that a box's stop, a start or a saved setting came
    /// after; or a row used of a box that has reported since, or any row where a box was placed
    /// since, which would keep the old answer until the next look.
    #[test]
    fn a_look_goes_by_the_board_that_woke_it_unless_something_was_done_since() {
        let _g = crate::testutil::env_lock();
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::READINGS]);
        let home = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let moved = || {
            let mut board = crate::board::read();
            assert!(board.views.is_empty());
            board.views.push(crate::board::BoxView {
                name: "web-main".into(),
                hook_health: "never".into(),
                ..Default::default()
            });
            board
        };
        let dark = || look_at_the_boxes().boxes.unwrap().dark_boxes;

        board_moved(moved());
        assert_eq!(dark(), ["web-main"], "it read the fleet for itself");
        assert!(dark().is_empty(), "one board was used for two looks");

        let before = moved();
        crate::reconcile::happened(crate::reconcile::Happened::Boxes);
        board_moved(before);
        assert!(dark().is_empty(), "it went by a board from before the act");
        board_moved(moved());
        assert_eq!(dark(), ["web-main"], "no board is used after an act");

        // Longer than a file's stamp may be behind the clock.
        let pause = || std::thread::sleep(std::time::Duration::from_millis(60));
        let reports = crate::reports::box_reports_dir("web-main");
        fs::create_dir_all(&reports).unwrap();
        fs::write(reports.join("turn.json"), "{}").unwrap();
        pause();
        board_moved(moved());
        assert_eq!(
            dark(),
            ["web-main"],
            "a report from before it was read again"
        );
        let before = moved();
        pause();
        fs::write(reports.join("turn.json"), "{ }").unwrap();
        board_moved(before);
        assert!(dark().is_empty(), "it went by a row its box reported after");

        // Past the box's own report, so that only the placement is news.
        pause();
        let before = moved();
        pause();
        fs::create_dir_all(crate::state::places::dir(&home)).unwrap();
        board_moved(before);
        assert!(dark().is_empty(), "it went by rows from before a placement");
    }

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
        let complaints = report["probes"].detail.matches(';').count() + 1;
        assert_eq!(
            complaints, 1,
            "one missing store produced {complaints} complaints: {}",
            report["probes"].detail
        );
        assert!(
            report["probes"].detail.contains("its store does not exist"),
            "the one complaint must name the cause rather than a symptom: {}",
            report["probes"].detail
        );
        assert!(
            !report["mailbox"].is_fault(),
            "the mailbox check repeated the same cause: {}",
            report["mailbox"].detail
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
        // The step for a misfiled signal names the folder it is in, under the fleet's root.
        let _g = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", "/fleet");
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

        // A box that is still starting has had no time to report, and is no fault for it.
        for state in ["starting", crate::signals::AGENT_STARTING] {
            let (probes, _) = said(vec![crate::board::BoxView {
                state: state.into(),
                ..row("new", "never", "")
            }]);
            assert!(!probes.is_fault(), "{state}: {}", probes.problem);
        }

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
            probes.problem,
            "hook signals filed under the wrong box's name, so they are refused: lost"
        );
        let judged = crate::reports::report("lost", crate::reports::TURN);
        assert!(
            probes.fix.contains(&judged.display().to_string()),
            "the fix names no file that is judged: {}",
            probes.fix
        );

        let (_, memory) = said(vec![row("early", "", "uncapped no-limit-computed")]);
        assert_eq!(
            (memory.problem.as_str(), memory.fix.as_str()),
            (
                "One box is running with no memory limit of its own: early",
                "stop early with Stop, in Settings on its page, then open its Agent tab, which \
                 starts it again — it started before this fleet had a memory plan, and a start \
                 puts it under the current one"
            )
        );
        let (_, memory) = said(vec![row("shut", "", "uncapped limit-not-written")]);
        assert_eq!(
            (memory.problem.as_str(), memory.fix.as_str()),
            (
                "One box is running with no memory limit of its own: shut",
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
                "2 boxes are running with no memory limit of their own: a, b",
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
            report["disk"].level,
            Level::Unknown,
            "the disk check answered from a real filesystem, so this test's verdict is again a \
             reading of how full the machine running it happens to be: {}",
            report["disk"].detail
        );

        let faults: Vec<&str> = report
            .checks()
            .filter(|(_, check)| check.is_fault())
            .map(|(name, _)| name)
            .collect();
        assert!(
            faults
                .iter()
                .all(|name| ["git", "github reach", "host warden"].contains(name)),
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
            counted_checks(),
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

    /// The keys of the checks that may raise the banner, in the page's order.
    fn counted_checks() -> Vec<&'static str> {
        let counted = |a: &&Answer| a.banner == OnBanner::Counted;
        let keys = all_checks().into_iter().filter(counted).map(|a| a.key);
        keys.collect()
    }

    /// A report whose every check holds but those `faults` names, so that nothing else moves.
    fn report_with(faults: &[&str]) -> HealthReport {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let check = |a: &'static Answer| match faults.contains(&a.key) {
            true => (a, HealthCheck::unsatisfied("wrong", "clear it", "it stays")),
            false => (a, HealthCheck::satisfied("nothing wrong with this one")),
        };
        HealthReport::of(Checks(all_checks().into_iter().map(check).collect()), None)
    }

    /// **Every check has a key, a label and a place of its own, and goes out with its label under
    /// its key** (SKEIN-1186, SKEIN-1000), in the page's order: the first counted fault the page
    /// finds is then [`HealthReport::first_counted_fault`]'s.
    ///
    /// What would make it fail: two checks of one key, label or place; `labels` in another order
    /// than the checks', or a check sent under a name that is not its key.
    #[test]
    fn every_check_goes_out_once_under_its_key_with_its_label() {
        let all = all_checks();
        for one_each in [
            all.iter().map(|a| a.key.to_string()).collect::<Vec<_>>(),
            all.iter().map(|a| a.label.to_string()).collect(),
            all.iter().map(|a| a.place.to_string()).collect(),
        ] {
            let unique: std::collections::BTreeSet<_> = one_each.iter().collect();
            assert_eq!(unique.len(), one_each.len(), "{one_each:?}");
            assert!(one_each.iter().all(|said| !said.trim().is_empty()));
        }
        let wire = serde_json::to_value(report_with(&[])).unwrap();
        let labels = wire["labels"].as_array().unwrap();
        assert_eq!(labels.len(), all.len());
        for (sent, a) in labels.iter().zip(&all) {
            assert_eq!(
                (&sent["key"], &sent["label"]),
                (&a.key.into(), &a.label.into())
            );
            assert_eq!(wire[a.key]["level"], "satisfied", "{}", a.key);
        }
    }

    /// **What turns the banner red is a fault of a check that is `OnBanner::Counted` and nothing
    /// else** (SKEIN-1003, SKEIN-1184), and `counted` tells the page which those are (SKEIN-1013).
    /// Two are not: the warden, by the owner's decision
    /// (`docs/decisions/warden-audits-and-observes.md`), and a security update that waits for a
    /// restart, which is the person's to time (SKEIN-2187).
    ///
    /// What would make it fail: `gh` made `NotCounted`, `warden` made `Counted`, or
    /// [`HealthReport::of`] leaving a counted check out of `counted`.
    #[test]
    fn only_a_counted_check_turns_the_banner_red() {
        for a in all_checks() {
            let report = report_with(&[a.key]);
            let counts = !["warden", "security_updates"].contains(&a.key);
            assert_eq!(
                (report.first_counted_fault(), report.ok),
                (counts.then_some(a.key), !counts),
                "a fault of {}",
                a.key
            );
            assert_eq!(report.counted.contains(&a.key), counts, "{}", a.key);
        }
        assert!(report_with(&[]).ok);
        let _g = crate::testutil::env_lock();
        let _warden = crate::testutil::no_warden();
        let none = warden_health(crate::warden_client::sighting());
        assert!(!none.is_fault(), "no warden is a fault: {none:?}");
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

        let updates = |restart, failed| {
            super::updates::security_updates_said(restart, failed, &crate::place::OWN_VM, "")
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
                "gh",
                github_reach_line(GithubReach::Unreached, "skein-fleet"),
            ),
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
            ("security_updates", updates(Some("containerd"), None)),
            ("security_updates", updates(Some(""), Some("2026-12-01"))),
            (
                "security_updates",
                updates(Some("containerd"), Some("2026-12-01\nno network")),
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
