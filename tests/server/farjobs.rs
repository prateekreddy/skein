//! A heavy job on another machine, whole (SKEIN-2081): two real servers paired through their pages,
//! each with a home and a fleet of its own, and `skein-job` run as an agent of a box runs it. The
//! job runs in a real visiting box on mini-01. Everything m3-max sends goes through a [`Link`] the
//! test can cut, so what a person's network does to a job is done here to a real one.
//!
//! The parts of it (the queue, the follower, the wrapper) have tests of their own beside them; here
//! nothing stands in for any of them.

use super::link::Link;
use super::movestream::body_of;
use super::pair::*;
use super::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// A box's heavy jobs run one at a time, by a lock in its own `/var/tmp`. A box under `/var/tmp`, as
/// a test's is, has the machine's instead, so the boxes of two of these tests would wait for each
/// other.
static ONE_BOXS_JOBS: Mutex<()> = Mutex::new(());

/// m3-max, whose box `web-main` asks, and mini-01, which takes jobs.
struct Machines {
    _alone: MutexGuard<'static, ()>,
    link: Link,
    max: String,
    mini: Option<Kid>,
    max_kid: Option<Kid>,
    max_home: Scratch,
    mini_home: Scratch,
}

/// The visiting boxes are ended with the test however it ends: one left running holds the test
/// process's output open, and a failure would then be a run that never finishes.
impl Drop for Machines {
    fn drop(&mut self) {
        self.mini = None;
        let _env = common::env_lock();
        let mut pins = common::env_pins();
        pins.set("SKEIN_HOME", self.mini_home.path())
            .set("SKEIN_FLEET_ROOT", fleet_root_in(&self.mini_home))
            .set("SKEIN_WARDEN", "127.0.0.1:1")
            .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
            .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
        let _real = skein::place::seam::real_crossings();
        for v in skein::repos::visiting::all(self.mini_home.path()) {
            let _ = skein::sandbox::destroy_box(&skein::util::Name::new(&v.box_name).unwrap());
        }
    }
}

fn mini_server(home: &Scratch) -> (Kid, String) {
    let dot = fleet_root_in(home).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    std::fs::write(dot.join("machine-name"), "mini-01").unwrap();
    let _ = std::fs::remove_file(home.join("private/machine/port"));
    let_in(home);
    // The home of the sandbox its boxes are made in, never this runner's.
    let user = home.join("sandbox-home");
    std::fs::create_dir_all(user.join(".claude")).unwrap();
    let mut cmd = skein_server();
    cmd.env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
        .env("SKEIN_WARDEN", "127.0.0.1:1")
        .env("SKEIN_MACHINE_LOOK", "1")
        // On every address, so the one it tells m3-max is where they paired, the test's link: told
        // its own port, m3-max would go round a cut.
        .env("SKEIN_MACHINE_ADDR", "0.0.0.0:0")
        .env("HOME", &user)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (child, addr) = serving(&mut cmd);
    (Kid(child), addr)
}

/// The two machines, paired, with `web-main`'s checkout holding `greeting.txt` and `sub/`. `None`
/// where this machine cannot host a box.
fn machines(tag: &str) -> Option<Machines> {
    if !common::bwrap_works() || !have("tmux") || !have("python3") || !have("git") {
        skip("this machine cannot make a bwrap namespace, or lacks tmux, python3 or git");
        return None;
    }
    let alone = ONE_BOXS_JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let (mini_home, max_home) = (
        token_home_for_boxes(&format!("far-{tag}-mini")),
        token_home(&format!("far-{tag}-max")),
    );
    std::fs::write(
        mini_home.join("config.json"),
        r#"{"fleet_sandbox":"test-fleet","takes_jobs":true}"#,
    )
    .unwrap();
    {
        let _env = common::env_lock();
        let mut pins = common::env_pins();
        pins.set("SKEIN_HOME", mini_home.path())
            .set("SKEIN_FLEET_ROOT", fleet_root_in(&mini_home));
        common::plant_claude_rollout();
    }
    std::fs::write(
        max_home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.invalid/acme/web.git",
            "store": max_home.join("store/web"), "jobs_may_leave": true}])
        .to_string(),
    )
    .unwrap();
    let tree = fleet_root_in(&max_home).join("web-main/tree");
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    std::fs::write(tree.join("greeting.txt"), "hello from m3-max\n").unwrap();
    std::fs::write(tree.join("sub/here.txt"), "in sub\n").unwrap();
    // The drop-box its launcher makes when a box starts, and where what comes back is read.
    std::fs::create_dir_all(fleet_root_in(&max_home).join(".skein/jobs/requests/web-main"))
        .unwrap();
    std::fs::create_dir_all(max_home.join("boxes/web-main/signals")).unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&tree)
        .status()
        .unwrap();
    assert!(git.success());

    let (mini_kid, mini) = mini_server(&mini_home);
    let (max_kid, max) = machine(&max_home, "m3-max", None);
    let link = Link::to(&machine_port(&mini_home));
    pair_through_the_pages(&mini, &max, &link.port);
    let m = Machines {
        _alone: alone,
        link,
        max,
        mini: Some(mini_kid),
        max_kid: Some(max_kid),
        max_home,
        mini_home,
    };
    until("m3-max never heard that mini-01 takes jobs", || {
        peers_on(&m.max)[0]["heard"]["status"]["takes_jobs"] == true
    });
    Some(m)
}

/// A job as its wrapper runs in `web-main`, and what it has said so far.
struct Job {
    kid: Kid,
    said: Arc<Mutex<String>>,
    readers: Vec<std::thread::JoinHandle<()>>,
}

impl Job {
    fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }

    fn until_says(&mut self, words: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.said().contains(words) {
            let ended = self.kid.0.try_wait().unwrap();
            assert!(
                ended.is_none() && Instant::now() < deadline,
                "it never said {words:?} (ended: {ended:?}): {}",
                self.said()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn running(&mut self) -> bool {
        self.kid.0.try_wait().unwrap().is_none()
    }

    /// Its status and all it said, once it ends within `secs`.
    fn ended(mut self, secs: u64) -> (Option<i32>, String) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while self.running() {
            assert!(
                Instant::now() < deadline,
                "it did not end in {secs} s: {}",
                self.said()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
        (self.kid.0.wait().unwrap().code(), self.said())
    }
}

impl Machines {
    fn web(&self) -> PathBuf {
        fleet_root_in(&self.max_home).join("web-main/tree")
    }

    /// `skein-job run --on mini-01 --id <id> -- sh -c <script>`, from `sub/` of the checkout.
    fn job(&self, id: &str, script: &str) -> Job {
        self.job_in("sub", id, script)
    }

    /// [`Machines::job`], from `folder` of the checkout.
    fn job_in(&self, folder: &str, id: &str, script: &str) -> Job {
        self.job_at(&self.web().join(folder), id, script)
    }

    /// [`Machines::job`], from the folder `at`.
    fn job_at(&self, at: &Path, id: &str, script: &str) -> Job {
        let mut child = Command::new("python3")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugin/bin/skein-job"))
            .args([
                "run", "--on", "mini-01", "--id", id, "--", "sh", "-c", script,
            ])
            .current_dir(at)
            .env("SKEIN_BOX", "web-main")
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&self.max_home))
            .env("SKEIN_HOME", self.max_home.path())
            .env("SKEIN_STATE", self.max_home.join("boxes/web-main"))
            .env("SKEIN_JOB_LOCK", self.max_home.join("heavy.lock"))
            .env_remove("SKEIN_JOB_ID")
            .env_remove("SKEIN_BOX_PRIVILEGED")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let said = Arc::new(Mutex::new(String::new()));
        let pipes: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        let readers = pipes
            .into_iter()
            .map(|mut pipe| {
                let said = said.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 8192];
                    while let Ok(n @ 1..) = pipe.read(&mut buf) {
                        said.lock()
                            .unwrap()
                            .push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                })
            })
            .collect();
        Job {
            kid: Kid(child),
            said,
            readers,
        }
    }

    /// The checkout of the one visiting box mini-01 has for `web-main`.
    fn visiting(&self) -> PathBuf {
        let all = skein::repos::visiting::all(self.mini_home.path());
        assert_eq!(all.len(), 1, "one visiting box for one box");
        fleet_root_in(&self.mini_home)
            .join(&all[0].box_name)
            .join("tree")
    }

    /// Let a job that waits for `go` in its checkout on mini-01 go on.
    fn go(&self) {
        std::fs::write(self.visiting().join("go"), "").unwrap();
    }

    /// The pid a job wrote to `pid` in its checkout there, and that it runs `sleep`.
    fn far_sleeper(&self) -> u32 {
        let at = self.visiting().join("pid");
        until("the job never wrote its pid", || {
            std::fs::read_to_string(&at).is_ok_and(|t| t.ends_with('\n'))
        });
        let pid = std::fs::read_to_string(&at)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        until("the job never slept", || sleeps(pid));
        std::fs::remove_file(&at).unwrap();
        pid
    }
}

/// Whether `pid` is a [`SLEEPER`]: a box shares this machine's pid namespace.
fn sleeps(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| c == b"sleep\x00864\x00")
}

/// Writes its pid where [`Machines::far_sleeper`] reads it, and never ends by itself.
const SLEEPER: &str = "echo $$ > ../pid; echo sleeping; exec sleep 864";

/// How often each numbered line of a job's output came back.
fn numbered(said: &str) -> HashMap<u32, usize> {
    let mut seen = HashMap::new();
    for n in said
        .lines()
        .filter_map(|l| l.strip_prefix("line ")?.parse().ok())
    {
        *seen.entry(n).or_default() += 1;
    }
    seen
}

const LINES: u32 = 20_000;

/// Says where it is and what it was sent, waits to be let go, then writes [`LINES`] lines and ends
/// with 3.
fn talker() -> String {
    format!(
        "echo \"in ${{SKEIN_BOX:-no box}}\"; cat ../greeting.txt here.txt; \
         test -e ../gone.txt && echo 'gone.txt is here'; echo waiting; \
         until test -e ../go; do sleep 0.1; done; rm ../go; \
         i=0; while [ $i -lt {LINES} ]; do i=$((i+1)); echo \"line $i\"; done; exit 3"
    )
}

/// Every line came back once, and the job's own status with them.
fn came_back_whole(status: Option<i32>, said: &str) {
    assert_eq!(status, Some(3), "{}", head_of(said));
    let seen = numbered(said);
    let wrong: Vec<_> = (1..=LINES)
        .filter(|n| seen.get(n) != Some(&1))
        .take(5)
        .collect();
    assert!(
        wrong.is_empty() && seen.len() == LINES as usize,
        "{} lines came back, and these not once: {wrong:?}: {}",
        seen.len(),
        head_of(said)
    );
}

/// What was said without its numbered lines.
fn head_of(said: &str) -> String {
    said.lines()
        .filter(|l| !l.starts_with("line "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// **A job runs on the other machine with this box's files, in the folder it was asked from, and a
/// link cut while it runs loses none of what it said nor its status.** The next job sends what
/// changed and takes away what was deleted.
///
/// What would make each part fail: the job run on m3-max (its box is `web-main`); its folder not
/// carried (`here.txt` is not found); the follower ending on the first call that fails, or starting
/// again from the first byte after it (lines missing, or twice); the deleted file left there.
#[test]
fn a_job_on_the_other_machine_outlives_a_cut_link() {
    let Some(m) = machines("cut") else { return };
    std::fs::write(m.web().join("gone.txt"), "soon deleted\n").unwrap();
    let mut job = m.job("j-first", &talker());
    job.until_says("\nwaiting\n");
    let said = job.said();
    assert!(said.contains("in visiting-"), "not run on mini-01: {said}");
    assert!(said.contains("hello from m3-max\nin sub\n"), "{said}");
    assert!(said.contains("gone.txt is here"), "{said}");

    m.link.cut();
    m.go();
    // The job ends there while nobody here can hear it.
    let exit = fleet_root_in(&m.mini_home)
        .join(".skein/jobs/requests")
        .join(m.visiting().parent().unwrap().file_name().unwrap())
        .join("j-first.exit");
    until("the job never ended on mini-01", || exit.exists());
    std::thread::sleep(Duration::from_secs(3));
    assert!(job.running(), "it ended with the link: {}", job.said());
    assert!(
        numbered(&job.said()).is_empty(),
        "the link was not cut, so this proves nothing"
    );
    m.link.mend();
    let (status, said) = job.ended(60);
    came_back_whole(status, &said);

    std::fs::write(m.web().join("greeting.txt"), "hello again\n").unwrap();
    std::fs::remove_file(m.web().join("gone.txt")).unwrap();
    let mut job = m.job("j-second", &talker());
    job.until_says("\nwaiting\n");
    m.go();
    let (status, said) = job.ended(60);
    came_back_whole(status, &said);
    assert!(said.contains("hello again\nin sub\n"), "{}", head_of(&said));
    assert!(
        said.contains("1 changed, 1 deleted there") && !said.contains("gone.txt is here"),
        "{}",
        head_of(&said)
    );
}

/// **A job asked from a folder that is not on the other machine runs here, and says why**
/// (SKEIN-2142): git lists no file of an empty folder, so it does not cross.
///
/// What would make it fail: the other machine running it at the top of its checkout instead.
#[test]
fn a_job_from_a_folder_the_other_machine_lacks_runs_here_and_says_why() {
    let Some(m) = machines("folder") else { return };
    std::fs::create_dir(m.web().join("made")).unwrap();
    let (status, said) = m.job_in("made", "j-made", "pwd; exit 7").ended(60);
    let here = m.web().join("made").canonicalize().unwrap();
    assert!(
        said.contains(
            "not sent to mini-01: the folder it was started in, made, is not in its checkout"
        ) && said.contains(&format!("{}\n", here.display())),
        "{said}"
    );
    assert_eq!(status, Some(7), "{said}");
}

/// **A job from a git worktree runs that worktree's files in the matching folder of the other
/// machine**, a worktree inside the checkout and one in the box's own `/var/tmp` alike, while the
/// checkout's own job runs there on its own; a worktree that is gone here goes there too. One from a
/// checkout skein sends nothing from runs here, on its own files, and says why.
///
/// What would make it fail: a worktree's job run on the checkout's files (`hello from m3-max`, with
/// the status of code nobody asked about), at the top instead of in its folder, or over the files of
/// the job that runs there.
#[test]
fn a_job_from_a_worktree_runs_that_worktrees_files() {
    let Some(m) = machines("lanes") else { return };
    let git = |args: &[&str]| {
        let run = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(m.web())
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
    };
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    let outside = fleet_root_in(&m.max_home).join("web-main/vartmp/skein-lanes/out");
    let elsewhere = m.max_home.join("elsewhere");
    let inside = m.web().join(".worktrees/in");
    for (branch, at) in [("in", &inside), ("out", &outside), ("else", &elsewhere)] {
        git(&["worktree", "add", "-qb", branch, at.to_str().unwrap()]);
        std::fs::write(at.join("greeting.txt"), format!("hello from {branch}\n")).unwrap();
    }

    let mut main = m.job("j-main", &talker());
    main.until_says("\nwaiting\n");
    let there = m.visiting();
    let read = |at: PathBuf| std::fs::read_to_string(at.join("greeting.txt")).unwrap();
    // The visiting box's own heavy jobs wait for each other, so each of these is let go in turn.
    let mut lanes = vec![
        (
            m.job_in(
                ".worktrees/in/sub",
                "j-in",
                "cat ../greeting.txt here.txt; exit 4",
            ),
            "in",
        ),
        (
            m.job_at(
                &outside.join("sub"),
                "j-out",
                "cat ../greeting.txt here.txt; exit 4",
            ),
            "out",
        ),
    ];
    for (job, _) in &mut lanes {
        job.until_says("sent 2 files");
    }
    assert_eq!(read(there.clone()), "hello from m3-max\n");
    m.go();
    let (status, said) = main.ended(60);
    came_back_whole(status, &said);
    for (job, name) in lanes {
        let (status, said) = job.ended(60);
        assert_eq!(status, Some(4), "{said}");
        assert!(
            said.contains(&format!("hello from {name}\nin sub\n")),
            "{said}"
        );
    }

    let lane_there = there.parent().unwrap().join("vartmp/skein-lanes/out");
    assert_eq!(read(lane_there.clone()), "hello from out\n");
    git(&["worktree", "remove", "--force", outside.to_str().unwrap()]);
    let (status, said) = m.job("j-next", "exit 5").ended(60);
    assert_eq!(status, Some(5), "{said}");
    assert!(
        !lane_there.exists(),
        "a worktree that is gone here is kept there"
    );

    let (status, said) = m
        .job_at(&elsewhere, "j-else", "cat greeting.txt; exit 6")
        .ended(60);
    assert_eq!(status, Some(6), "{said}");
    assert!(
        said.contains("not sent to mini-01: it was started in the checkout at ")
            && said.contains("hello from else\n"),
        "{said}"
    );
}

/// **A wrapper that is killed has its job stopped on the other machine, and a rerun with other files
/// changes nothing under a job that still runs there.**
///
/// What would make it fail: the job running on with nobody to read it, or the rerun's files put in
/// the checkout while it does.
#[test]
fn a_job_whose_wrapper_was_killed_is_stopped_there() {
    let Some(m) = machines("killed") else { return };
    let mut first = m.job("j-first", SLEEPER);
    first.until_says("\nsleeping\n");
    let pid = m.far_sleeper();
    std::fs::write(m.web().join("greeting.txt"), "changed\n").unwrap();
    let (status, said) = m.job("j-second", "exit 9").ended(60);
    assert_eq!(status, Some(9), "{said}");
    assert!(
        said.contains("not sent to mini-01: ")
            && said.contains("still runs this checkout's job j-first"),
        "{said}"
    );
    assert!(sleeps(pid));
    let there = std::fs::read_to_string(m.visiting().join("greeting.txt")).unwrap();
    assert_eq!(there, "hello from m3-max\n");

    // SAFETY: the wrapper this test started and has not reaped.
    unsafe { libc::kill(first.kid.0.id() as i32, libc::SIGKILL) };
    first.ended(10);
    until("it was left running there", || !sleeps(pid));
}

/// **Stopped from the machine that asked, a job is stopped where it runs**: by the owner's Stop on
/// m3-max's page, by Ctrl-C at its wrapper, and by a Stop pressed while the link is down, once the
/// link is back.
///
/// What would make it fail: a Stop that ends only the row or the wrapper here (the process there
/// lives on); one that is forgotten when mini-01 cannot be told at once.
#[test]
fn a_job_stopped_here_is_stopped_on_the_other_machine() {
    let Some(m) = machines("stop") else { return };
    let stop = |id: &str| {
        let (status, raw) = post_json(
            &m.max,
            &format!("/api/fleet/jobs/web-main/{id}/stop"),
            &serde_json::json!({}),
        );
        assert_eq!(status, 200, "{raw}");
    };

    let mut job = m.job("j-page", SLEEPER);
    job.until_says("\nsleeping\n");
    let pid = m.far_sleeper();
    stop("j-page");
    let (status, said) = job.ended(60);
    assert_eq!(status, Some(137), "{said}");
    until("the owner's Stop left it running there", || !sleeps(pid));

    let mut job = m.job("j-ctrl-c", SLEEPER);
    job.until_says("\nsleeping\n");
    let pid = m.far_sleeper();
    // SAFETY: the wrapper this test started and has not reaped.
    unsafe { libc::kill(job.kid.0.id() as i32, libc::SIGINT) };
    let (status, said) = job.ended(60);
    assert_ne!(status, Some(0), "{said}");
    until("Ctrl-C left it running there", || !sleeps(pid));

    let mut job = m.job("j-cut", SLEEPER);
    job.until_says("\nsleeping\n");
    let pid = m.far_sleeper();
    m.link.cut();
    stop("j-cut");
    std::thread::sleep(Duration::from_secs(3));
    assert!(sleeps(pid), "the link was not cut, so this proves nothing");
    m.link.mend();
    let (status, said) = job.ended(60);
    assert_eq!(status, Some(137), "{said}");
    until("a Stop from while the link was down never arrived", || {
        !sleeps(pid)
    });
}

/// **Either machine's skein started again while a job runs, the job goes on and comes back whole.**
/// Its box does not belong to the server, and both ends of the following are on disk.
///
/// What would make it fail: mini-01 forgetting which jobs it took, or ending its boxes with its
/// server; m3-max not following again a job its queue says was sent.
#[test]
fn a_job_outlives_a_restart_of_either_machines_skein() {
    let Some(mut m) = machines("restart") else {
        return;
    };
    let mut job = m.job("j-restart", &talker());
    job.until_says("\nwaiting\n");

    m.mini = None;
    let (kid, _) = mini_server(&m.mini_home);
    m.mini = Some(kid);
    m.link.leads_to(&machine_port(&m.mini_home));

    m.max_kid = None;
    let (kid, max) = machine(&m.max_home, "m3-max", None);
    (m.max_kid, m.max) = (Some(kid), max);

    assert!(job.running(), "{}", job.said());
    m.go();
    let (status, said) = job.ended(60);
    came_back_whole(status, &said);
}

/// **A machine that stays away ends its job here, saying it may still run there, which it does**,
/// and one that comes back takes the box's next job, behind that one.
///
/// What would make it fail: a wrapper that waits for ever; one that says the job failed, or was not
/// run; mini-01 refusing the next job, or never starting it.
#[test]
fn a_job_whose_machine_stays_away_ends_and_says_so() {
    let Some(m) = machines("away") else { return };
    let mut job = m.job("j-away", SLEEPER);
    job.until_says("\nsleeping\n");
    let pid = m.far_sleeper();
    m.link.cut();
    let (status, said) = job.ended(90);
    assert_eq!(status, Some(75), "{said}");
    assert!(
        said.contains("lost touch with mini-01; the job may still be running there"),
        "{said}"
    );
    assert!(sleeps(pid), "it said the job may still run there");
    m.link.mend();
    let mut job = m.job("j-after", &talker());
    job.until_says("on mini-01: waiting for this box's own heavy job to finish");
    // SAFETY: the job this test sent, seen running just now.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    job.until_says("\nwaiting\n");
    m.go();
    let (status, said) = job.ended(60);
    came_back_whole(status, &said);
}

/// **While the other machine does not answer, the job's row on m3-max says so and since when, also
/// once m3-max's skein has started again, and it stops saying so when it answers** (SKEIN-2122).
///
/// What would make it fail: the silence kept only in the memory of the skein that heard it; a row
/// that goes on saying it once the output comes again.
#[test]
fn a_job_whose_machine_is_silent_says_since_when() {
    let Some(mut m) = machines("quiet") else {
        return;
    };
    let mut job = m.job("j-quiet", &talker());
    job.until_says("\nwaiting\n");
    let row = |max: &str| {
        let (_, raw) = http_get(max, "/api/fleet/jobs");
        let view: serde_json::Value = serde_json::from_str(body_of(&raw)).unwrap();
        view["jobs"][0].clone()
    };
    assert!(row(&m.max)["quiet_secs"].is_null(), "{}", row(&m.max));

    m.link.cut();
    until("the row never said that mini-01 is silent", || {
        row(&m.max)["quiet_secs"].is_u64()
    });
    let said = row(&m.max);
    assert_eq!(said["state"], "sent", "{said}");
    assert!(
        said["reason"]
            .as_str()
            .unwrap()
            .starts_with("no answer from mini-01 since "),
        "{said}"
    );
    m.max_kid = None;
    let (kid, max) = machine(&m.max_home, "m3-max", None);
    (m.max_kid, m.max) = (Some(kid), max);
    until("the skein started again has no such job", || {
        row(&m.max)["state"] == "sent"
    });
    // Past the 5 s after which this skein notes a silence of its own.
    std::thread::sleep(Duration::from_secs(8));
    assert_eq!(row(&m.max)["reason"], said["reason"], "since when was lost");

    m.link.mend();
    until("the row still says that mini-01 is silent", || {
        row(&m.max)["reason"] == "running on mini-01"
    });
    m.go();
    let (status, said) = job.ended(60);
    came_back_whole(status, &said);
}
