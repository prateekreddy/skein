//! **The health checks**: one list, [`LOOKS`], and the last result of each.
//!
//! A [`Look`] reads one thing about the fleet on its own clock and answers one or more checks from
//! it. A new check is one record here. The server runs each as a reconciler ([`watches`]), so one
//! that hangs holds up no other; the report, `/api/health` and the Inbox read the results that are
//! kept and run nothing. A process that runs no loops, `skein doctor` with no server or a test,
//! looks for itself each time it is asked.
//!
//! **A result is as good as its age.** A look that has not finished yet, one that fell over, and
//! one whose last result is older than [`Look::old`] each read as that, never as well.

use super::updates::UPDATES_CAN_WAIT;
use super::*;
use crate::fleet::Said;
use crate::reconcile::Happened;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[cfg(test)]
pub(crate) mod made_up;

/// One thing skein looks at.
pub struct Look {
    /// Its name on the registry, unique there.
    pub name: &'static str,
    /// What it keeps known, as the Fleet page lists it.
    pub keeps: &'static str,
    /// The wait between one look and the next, unless the look asks for another ([`Found::again`]).
    pub every: Duration,
    /// The age past which a result is no longer said as what is so now.
    pub old: Duration,
    /// What makes it look again at once: whatever may have cleared or caused a fault of it.
    pub on: &'static [Happened],
    /// The checks it answers, in the order [`Found::checks`] has them.
    pub answers: &'static [Answer],
    pub look: fn() -> Found,
}

/// One check: what the report calls it, and where it is said.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Answer {
    /// Its place on the page. The first counted fault is the banner's headline.
    #[serde(skip)]
    pub place: u8,
    /// The name the report carries it under.
    pub key: &'static str,
    /// What a person reads, on every surface (SKEIN-1186).
    pub label: &'static str,
    #[serde(skip)]
    pub banner: OnBanner,
}

const fn counted(place: u8, key: &'static str, label: &'static str) -> Answer {
    Answer {
        place,
        key,
        label,
        banner: OnBanner::Counted,
    }
}

/// What one look found.
pub struct Found {
    /// A result for each of [`Look::answers`], in their order.
    pub checks: Vec<HealthCheck>,
    /// What it found beside them, from the look at the boxes.
    pub boxes: Option<BoxesSaid>,
    /// When to look again, where what was found makes that sooner than [`Look::every`].
    pub again: Option<Duration>,
}

impl From<HealthCheck> for Found {
    fn from(check: HealthCheck) -> Found {
        Found {
            checks: vec![check],
            boxes: None,
            again: None,
        }
    }
}

/// `check`, looked at again after `again` while it does not hold: for a fault that is cleared where
/// skein cannot see it, on the host.
fn sooner(check: HealthCheck, again: Duration) -> Found {
    let again = (check.level != Level::Satisfied).then_some(again);
    Found {
        again,
        ..check.into()
    }
}

const fn minutes(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

/// The name of the look at the credentials, which the one at GitHub follows.
const TOKENS: &str = "tokens-check";
/// The name of the look at the disk, which `announce::watch_fleet_disk` follows.
pub const DISK: &str = "disk-check";

/// Every look there is. A process that runs them in turn goes from the last to the first, so that
/// the credentials are read before the GitHub line, which says when one is refused.
pub static LOOKS: &[Look] = &[
    Look {
        name: "git-check",
        keeps: "whether git is installed",
        every: minutes(1),
        old: minutes(5),
        on: &[],
        answers: &[counted(0, "git", "git")],
        look: || git_health().into(),
    },
    Look {
        name: "github-check",
        keeps: "whether GitHub can be reached",
        every: minutes(2),
        old: minutes(10),
        on: &[
            Happened::Boxes,
            Happened::Settings,
            Happened::Repos,
            Happened::Pass(TOKENS),
        ],
        answers: &[counted(1, "gh", "github reach")],
        look: || sooner(github_health(), Duration::from_secs(30)),
    },
    Look {
        name: "boxes-check",
        keeps: "what is wrong with a box, its store or its login",
        every: minutes(1),
        old: minutes(5),
        on: &[
            Happened::Boxes,
            Happened::Board,
            Happened::Logins,
            Happened::Settings,
            Happened::Repos,
        ],
        answers: &[
            counted(2, "probes", "box probes"),
            counted(3, "mailbox", "mailbox"),
            counted(4, "memory", "fleet memory"),
            counted(10, "cover", "box isolation"),
            counted(12, "agent_trust", "folder trust"),
            counted(13, "agent_login", "agent login"),
        ],
        look: look_at_the_boxes,
    },
    Look {
        name: DISK,
        keeps: "how full the fleet's disks are",
        every: minutes(1),
        old: minutes(10),
        on: &[Happened::Disk, Happened::Settings],
        answers: &[counted(5, "disk", "fleet disk")],
        look: || disk_health().into(),
    },
    Look {
        name: "scope-check",
        keeps: "which GitHub credential each box gets",
        every: minutes(1),
        old: minutes(5),
        on: &[Happened::Credentials, Happened::Identities, Happened::Repos],
        answers: &[counted(6, "gitgate", "github scope")],
        look: || git_scope_health().into(),
    },
    // An expiry date moves once a day, and each look is a request to GitHub for every credential.
    Look {
        name: TOKENS,
        keeps: "when each GitHub credential stops working",
        every: minutes(60),
        old: minutes(180),
        on: &[Happened::Credentials],
        answers: &[counted(7, "token_expiry", "token life")],
        look: look_at_the_tokens,
    },
    // What the sandbox's proxy does changes with the sandbox, not with skein: it changed under one
    // fleet within six days (docs/threat-model.md), so a day would be too long.
    Look {
        name: "proxy-check",
        keeps: "whether the sandbox's proxy adds a GitHub credential",
        every: minutes(60),
        old: minutes(180),
        on: &[],
        answers: &[counted(8, "proxy_injection", "proxy credential")],
        look: || {
            sooner(
                proxy_injection_health(&crate::place::fleet_sandbox()),
                minutes(5),
            )
        },
    },
    Look {
        name: "warden-check",
        keeps: "whether a warden answers on the host",
        every: Duration::from_secs(15),
        old: minutes(2),
        on: &[],
        answers: &[Answer {
            place: 9,
            key: "warden",
            label: "host warden",
            banner: OnBanner::NotCounted(WARDEN_IS_OPTIONAL),
        }],
        look: || warden_report().into(),
    },
    Look {
        name: "security-updates-check",
        keeps: "whether Debian's security updates are in, and in use",
        every: minutes(5),
        old: minutes(15),
        on: &[],
        answers: &[Answer {
            place: 14,
            key: "security_updates",
            label: "security updates",
            banner: OnBanner::NotCounted(UPDATES_CAN_WAIT),
        }],
        look: || security_updates_health().into(),
    },
    Look {
        name: "repairs-check",
        keeps: "whether skein's own repairs worked",
        every: Duration::from_secs(15),
        old: minutes(2),
        on: &[Happened::Boxes],
        answers: &[counted(11, "repairs", "self-repair")],
        look: || repairs_health().into(),
    },
    #[cfg(test)]
    made_up::LOOK,
];

/// Every check there is, in the order the page has them.
pub fn all_checks() -> Vec<&'static Answer> {
    let mut all: Vec<_> = LOOKS.iter().flat_map(|look| look.answers).collect();
    all.sort_by_key(|a| a.place);
    all
}

/// The last result of one look.
struct Last {
    /// When the look began.
    at: DateTime<Utc>,
    /// What it found, or why it fell over.
    found: Result<Found, String>,
    /// What the last look that finished found beside its checks.
    boxes: Option<BoxesSaid>,
}

/// The last result of every look that has ended.
#[derive(Default)]
pub(super) struct Kept(Mutex<HashMap<&'static str, Last>>);

/// The server's, once it runs the looks ([`watches`]); none in a process that runs no loops.
static KEPT: OnceLock<Kept> = OnceLock::new();

/// How many times a look has found other faults, or other logins, than the one before it.
static MOVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times what the Inbox lists of the health checks has changed (`queue::take_moved`).
pub fn moves() -> u64 {
    MOVES.load(std::sync::atomic::Ordering::SeqCst)
}

/// Told as [`MOVES`] counts, once what the look found can be read.
static MOVED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Wait until [`moves`] counts one more. One that nobody was waiting for is told to the next to
/// ask, so there is one waiter: the event stream's producer.
pub async fn moved() {
    MOVED.notified().await
}

impl Kept {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, Last>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Look, and keep what was found; an `Err` is a look that fell over.
    pub(super) fn run(&self, look: &Look) -> Result<(), String> {
        let at = Utc::now();
        let found = std::panic::catch_unwind(|| {
            let found = (look.look)();
            assert_eq!(found.checks.len(), look.answers.len(), "{}", look.name);
            found
        })
        .map_err(|panic| crate::util::panic_said(&*panic));
        let ended = found.as_ref().map(|_| ()).map_err(String::clone);
        let mut kept = self.lock();
        let was = kept.remove(look.name);
        let boxes = match &found {
            Ok(found) => found.boxes.clone(),
            Err(_) => was.as_ref().and_then(|w| w.boxes.clone()),
        };
        let now = Last { at, found, boxes };
        let other = was.as_ref().map(Last::in_the_inbox) != Some(now.in_the_inbox());
        kept.insert(look.name, now);
        if other {
            MOVES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            MOVED.notify_one();
        }
        ended
    }

    /// The report over what is kept, as of `now`.
    pub(super) fn report(&self, now: DateTime<Utc>) -> HealthReport {
        let kept = self.lock();
        let mut checks = Vec::new();
        for look in LOOKS {
            let said = reads(look, kept.get(look.name), now);
            checks.extend(look.answers.iter().zip(said));
        }
        checks.sort_by_key(|(a, _)| a.place);
        let boxes = kept.values().find_map(|last| last.boxes.clone());
        drop(kept);
        HealthReport::of(Checks(checks), boxes)
    }
}

impl Last {
    /// What the Inbox says of it: its faults, and the logins it found.
    fn in_the_inbox(&self) -> (Vec<String>, Option<BoxesSaid>) {
        let checks = self.found.iter().flat_map(|f| &f.checks);
        let faults = checks.filter(|c| c.is_fault());
        let faults = faults.map(|c| format!("{c:?}")).collect();
        (faults, self.boxes.clone())
    }
}

/// What each check of `look` reads as at `now`, from its last result.
fn reads(look: &Look, last: Option<&Last>, now: DateTime<Utc>) -> Vec<HealthCheck> {
    let unread = |why: String| vec![HealthCheck::unknown(why); look.answers.len()];
    let Some(last) = last else {
        return unread(
            "not checked yet: skein's server has started this check and it has not finished. This \
             clears itself when it does"
                .into(),
        );
    };
    let mut checks = match &last.found {
        Ok(found) => found.checks.clone(),
        Err(why) => unread(format!(
            "the check itself failed: {why}. What it stopped on is in the server's log, {log}; \
             skein checks again by itself, and the first check that gets through replaces this, \
             with nothing to restart",
            log = crate::fleet::server_log_path()
        )),
    };
    let age = now - last.at;
    let old = age.to_std().is_ok_and(|age| age > look.old);
    let ago = crate::util::ago(age.num_seconds());
    for check in &mut checks {
        check.read_at = Some(last.at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        match (old, check.is_fault()) {
            (false, _) => {}
            // Still the last thing known, and still what to clear.
            (true, true) => {
                let since = format!("; that was {ago}, and skein has not been able to check since");
                check.detail.push_str(&since);
                if !check.problem.is_empty() {
                    check.problem.push_str(&since);
                }
            }
            (true, false) => {
                *check = HealthCheck {
                    read_at: check.read_at.take(),
                    ..HealthCheck::unknown(format!(
                        "skein last finished checking this {ago}, and has not been able to since. \
                         It said then: {}",
                        check.detail
                    ))
                }
            }
        }
    }
    checks
}

/// Every check as it was last read, by the process that runs the looks; any other looks now.
pub fn health_report() -> HealthReport {
    if let Some(kept) = KEPT.get() {
        return kept.report(Utc::now());
    }
    let kept = Kept::default();
    for look in LOOKS.iter().rev() {
        let _ = kept.run(look);
    }
    kept.report(Utc::now())
}

/// Every check under its label, and what no box owns ([`HealthReport::unowned`]).
type ForDoctor = (Vec<(String, HealthCheck)>, Option<Vec<Said>>);

/// What `skein doctor` prints of the report: what the server last found, or, where none is serving,
/// what looking now finds.
pub fn doctors_checks() -> ForDoctor {
    let served = crate::fleet::ask_if_serving("doctor", "/api/health", Duration::from_secs(10));
    match served.as_ref().and_then(checks_served) {
        Some(found) => found,
        None => {
            let report = health_report();
            let checks = report.checks();
            let checks = checks.map(|(l, c)| (l.to_string(), c.clone())).collect();
            (checks, crate::fleet::look_for_unowned())
        }
    }
}

/// The checks of a report as `/api/health` serves it, or `None` for anything else.
fn checks_served(report: &serde_json::Value) -> Option<ForDoctor> {
    let one = |l: &serde_json::Value| {
        let check = report.get(l["key"].as_str()?)?;
        let check = serde_json::from_value(check.clone()).ok()?;
        Some((l["label"].as_str()?.to_string(), check))
    };
    let checks: Option<_> = report["labels"].as_array()?.iter().map(one).collect();
    // Left out until the server's first pass, so what is there and does not read is a report from
    // another build, and not "nothing found".
    let unowned = match report.get("unowned") {
        Some(said) => Some(serde_json::from_value(said.clone()).ok()?),
        None => None,
    };
    Some((checks?, unowned))
}

/// How full the disk was when it was last looked at: what `announce::watch_fleet_disk` announces.
pub fn disk_as_last_read() -> HealthCheck {
    match KEPT.get() {
        Some(kept) => kept.report(Utc::now())["disk"].clone(),
        None => disk_health(),
    }
}

/// One look as a reconciler: its pass looks and keeps the result.
pub struct Watch(&'static Look, &'static Kept);

impl crate::reconcile::Reconciler for Watch {
    fn name(&self) -> &'static str {
        self.0.name
    }
    fn keeps(&self) -> &'static str {
        self.0.keeps
    }
    fn every(&self) -> Duration {
        let kept = self.1.lock();
        let found = kept.get(self.0.name).and_then(|l| l.found.as_ref().ok());
        found.and_then(|f| f.again).unwrap_or(self.0.every)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn on(&self) -> &'static [Happened] {
        self.0.on
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        self.1.run(self.0).map(|()| Vec::new())
    }
}

/// Every look, for the server to start on its registry. From here on the report is what they last
/// found.
pub fn watches() -> impl Iterator<Item = Watch> {
    let kept = KEPT.get_or_init(Kept::default);
    LOOKS.iter().map(move |look| Watch(look, kept))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reconcile::Registry;

    fn look() -> Look {
        made_up::LOOK
    }

    /// Have the made-up check find `finds` in this thread until the guard goes.
    fn found(finds: impl Fn() -> Found + 'static) -> impl Drop {
        struct Back(Option<Box<dyn Fn() -> Found>>);
        impl Drop for Back {
            fn drop(&mut self) {
                made_up::FINDS.set(self.0.take().unwrap());
            }
        }
        Back(Some(made_up::FINDS.replace(Box::new(finds))))
    }

    fn flooded() -> Found {
        HealthCheck::unsatisfied(
            "the tide is in",
            "wait six hours",
            "nobody crosses the sands until then",
        )
        .into()
    }

    /// **A check is one record** (SKEIN-2119): the made-up one, which nothing but [`LOOKS`] names,
    /// is in the report `/api/health` serves, in the Inbox and in what `skein doctor` prints, as a
    /// person reads it.
    ///
    /// What would make it fail: any of the three naming its checks itself.
    #[test]
    fn a_check_is_added_in_one_place_and_said_in_all_three() {
        let _g = crate::testutil::env_lock();
        let _warden = crate::testutil::no_warden();
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::READINGS]);
        let home = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup")
            .set(crate::util::TEST_DISK, "1000000 500000 480000");
        let _in = found(flooded);

        let served = serde_json::to_value(health_report()).unwrap();
        assert_eq!(served["tide"]["detail"], "the tide is in");
        assert_eq!(served["ok"], false);

        let rows = crate::queue::who_needs_you_from(&[]);
        let row = rows.iter().find(|r| r.name == "tide").expect("no row");
        assert_eq!(
            (row.headline.as_str(), row.fix.as_str()),
            ("the tide is in", "wait six hours")
        );

        let by_itself = doctors_checks();
        let from_the_server = checks_served(&served).expect("a report doctor cannot read");
        for said in [by_itself, from_the_server] {
            let (label, check) = said.0.last().unwrap();
            let printed = check.printed(label);
            assert!(
                printed.contains("tide          the tide is in") && printed.contains("→ wait six"),
                "{printed}"
            );
        }
    }

    /// **A look that has not ended, fell over, or last ended too long ago reads as that, never as
    /// well** (SKEIN-2119); a fault stays a fault however old, with its age.
    ///
    /// What would make it fail: any of them read as satisfied, an old fault dropped, or a result
    /// inside [`Look::old`] called old.
    #[test]
    fn a_result_is_as_good_as_its_age() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let kept = Kept::default();
        let look = look();
        let at = |minutes: i64| {
            let now = Utc::now() + chrono::Duration::minutes(minutes);
            kept.report(now)["tide"].clone()
        };
        assert_eq!(at(0).level, Level::Unknown);
        assert!(at(0).detail.starts_with("not checked yet"), "{:?}", at(0));

        kept.run(&look).unwrap();
        assert_eq!(at(4).level, Level::Satisfied);
        assert!(at(4).read_at.is_some());
        assert_eq!(at(6).level, Level::Unknown);
        assert!(
            at(6).detail.contains("last finished checking this 6m ago")
                && at(6).detail.ends_with("It said then: the tide is out"),
            "{:?}",
            at(6)
        );

        let _in = found(flooded);
        kept.run(&look).unwrap();
        assert_eq!(at(4).detail, "the tide is in");
        assert!(at(6).is_fault());
        assert!(at(6).detail.contains("the tide is in; that was 6m ago"));

        let _broken = found(|| panic!("no moon"));
        assert_eq!(kept.run(&look), Err("no moon".into()));
        assert_eq!(at(0).level, Level::Unknown);
        assert!(
            at(0).detail.contains("the check itself failed: no moon"),
            "{:?}",
            at(0)
        );
    }

    /// **The Inbox is told when the faults changed, and only then** ([`moves`]).
    ///
    /// What would make it fail: a fault come or gone not counted, or a second look that found the
    /// same one counted.
    #[test]
    fn faults_that_come_or_go_move_the_inbox() {
        let kept = Kept::default();
        let faults = || {
            let _ = kept.run(&look());
            kept.lock()["tide-check"].in_the_inbox()
        };
        let well = faults();
        let _in = found(flooded);
        let wrong = faults();
        assert_ne!(well, wrong);
        assert_eq!(wrong, faults());
        let before = moves();
        drop(_in);
        faults();
        assert!(moves() > before);
    }

    /// **A look that hangs holds up no other, and one asked again runs at once, not after its
    /// period** (SKEIN-2119).
    ///
    /// What would make it fail: the looks run in one loop; [`crate::reconcile::start`] sleeping its
    /// whole period whatever happens; or [`Registry::caught_up`] waiting on for one that hangs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_look_that_hangs_holds_up_no_other_and_an_act_has_its_look_run_at_once() {
        use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
        static LOOKED: AtomicU64 = AtomicU64::new(0);
        static LET_GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        const WELL: &[Answer] = &[counted(201, "well", "well")];
        const HUNG: &[Answer] = &[counted(202, "hung", "hung")];
        static BOTH: [Look; 2] = [
            Look {
                name: "hung",
                answers: HUNG,
                look: || {
                    while !LET_GO.load(SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    HealthCheck::satisfied("at last").into()
                },
                ..made_up::LOOK
            },
            Look {
                name: "well",
                on: &[Happened::Credentials],
                answers: WELL,
                look: || HealthCheck::satisfied(LOOKED.fetch_add(1, SeqCst).to_string()).into(),
                ..made_up::LOOK
            },
        ];
        // However this ends, or the runtime waits for the one that hangs.
        struct LetGo;
        impl Drop for LetGo {
            fn drop(&mut self) {
                LET_GO.store(true, SeqCst);
            }
        }
        let _let_go = LetGo;
        let registry: &'static Registry = Box::leak(Box::default());
        let kept: &'static Kept = Box::leak(Box::default());
        for look in &BOTH {
            crate::reconcile::start(registry, Watch(look, kept)).unwrap();
        }
        let within = Duration::from_secs(20);
        registry.caught_up(|name| name == "well", within).await;
        assert_eq!(LOOKED.load(SeqCst), 1);
        assert!(!kept.lock().contains_key("hung"));

        registry.happened(Happened::Boxes);
        registry.caught_up(|name| name == "well", within).await;
        assert_eq!(LOOKED.load(SeqCst), 1, "it ran for something it is not on");
        registry.happened(Happened::Credentials);
        registry.caught_up(|name| name == "well", within).await;
        assert_eq!(LOOKED.load(SeqCst), 2, "it waited out its period");

        let asked = std::time::Instant::now();
        registry
            .caught_up(|_| true, Duration::from_millis(50))
            .await;
        assert!(asked.elapsed() < Duration::from_secs(10));
    }
}
