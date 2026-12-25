//! Starting a box: the session and provisioning scripts, the start itself, the failure it
//! leaves behind, ensuring its session, and whether it is ready.

use super::*;

/// Drop what the *previous* session said about this box, as a new one starts.
///
/// Turn state is a claim about a session — "working", "waiting", "ended" — and it is written into
/// the repo's store, which lives on the host and outlives the box entirely. So a migrated box came
/// up reading `ended`: stopping the old sandbox killed its agent, the SessionEnd hook faithfully
/// recorded that, and the new box inherited a dead session's last word and looked terminated while
/// sitting there perfectly alive. The same would greet every box after a resize.
///
/// Only the claim about the current turn goes. The narrative signal, the telemetry and the hook log
/// are history — they describe what happened, not what is happening, and a box that has just moved
/// is exactly when its history is worth keeping. The in-flight sub-agent counter goes too: it counts
/// processes that died with the old session, and a stale one would make the first Notification of
/// the new session read as "still busy" instead of "needs you". The mod's signal goes for the same
/// reason as the status: it is the old session's last word, and the new one writes its own.
///
/// Absent files are the normal case (a box being created for the first time), so this is silent.
pub(super) fn forget_turn_state(name: &str) {
    use crate::reports::{report, ENGINE, LAUNCH, PRECOMPACT, SUBAGENTS, TURN};
    for file in [
        TURN, ENGINE,
        // What the last session's shell said of its agent process (SKEIN-1678): an old exit would
        // read `ended` on the new box until its own agent session is made.
        LAUNCH, SUBAGENTS, PRECOMPACT,
    ] {
        let _ = std::fs::remove_file(report(name, file));
    }
}

/// The shell that starts a box: its namespace, its tmux server, and the agent inside it.
///
/// What building it has to say about the box's mount cover goes to this process's stderr; see
/// [`session_script_telling`] for a caller whose stderr is nobody's screen.
pub fn session_script(name: &Name, session: &str, agent_command: &str) -> String {
    session_script_telling(name, session, agent_command, &mut say_on_stderr)
}

/// [`session_script`], handing what [`mount_manifest`] has to say to `tell` (SKEIN-1837): the
/// relaunch the cockpit's terminal makes runs inside `skein-server`.
pub fn session_script_telling(
    name: &Name,
    session: &str,
    agent_command: &str,
    tell: &mut dyn FnMut(&str),
) -> String {
    BoxSpec::for_box(name, tell).render(name, session, agent_command)
}

/// The fleet's mount set, one host path per line, for the launcher to cover.
///
/// Newline-separated because these are arbitrary host paths and every other separator can occur in
/// one. A path that contains a newline is *dropped* with a warning rather than passed: dropped, it
/// stays covered and a box loses access to it loudly; passed, it would split into two lines and the
/// launcher would bind back a directory nobody named.
///
/// **Empty when skein cannot name the box's repo**, which leaves the box uncovered rather than
/// covered-with-nothing-back. `repo_for_box` reads the repo recorded at creation, else the longest
/// id prefix, so a box made in a repo or named after it resolves and a box someone named themselves
/// outside one may not — and a box whose entitlements
/// skein cannot compute is exactly the box that must not have them computed as "none": it would
/// come up with no store, and provisioning gates startup. Said out loud, because a cover that
/// silently did not apply is the failure this whole mechanism exists to prevent.
///
/// **And said in the BOX as well, not only here** (SKEIN-836). This sentence was once an
/// `eprintln!` to the server's own stderr, which SKEIN-799 established nobody reads, so for a long
/// time the only difference between a box that is uncovered on purpose — the workshop box, which
/// announces itself at every start — and one that is uncovered because its name matched nothing
/// was that the deliberate one said so. `box-session.sh` now announces the accidental one beside
/// it, off the empty manifest this returns, and this one goes to `tell` (SKEIN-1837): the stderr of
/// `skein start` or `skein attach`, or the cockpit terminal that relaunched the box.
///
/// **What "uncovered" is not**, because this line claimed for a long time that such a box "starts
/// with the sandbox's whole view, as boxes did before covers", and it does not. An empty manifest
/// only silences the two loops written over the manifest — the SKEIN-219 ancestor cover and the
/// per-mount cover. Everything the launcher spells from paths skein chose still applies: the tmpfs
/// over the fleet root with this box's own checkout bound back, the read-only state parent, the
/// `private/` cover, the `/run` covers. So the other BOXES are still gone, and what stays reachable
/// is the host mounts — every other repo's store and work tree, and, on a fleet whose state sits on
/// a mounted volume, the volume holding `credentials/`, `api-token` and `github-pats/`. That is
/// narrower than "everything" and much worse than "nothing", and a message that overstates it is
/// one a reader learns to discount. `tests/isolation_bwrap/` asserts both halves against real
/// bwrap rather than leaving this paragraph to be believed.
pub(super) fn mount_manifest(name: &str, tell: &mut dyn FnMut(&str)) -> String {
    if repo_for_box(name).is_none() {
        tell(&uncovered_box(name));
        return String::new();
    }
    let mut out = String::new();
    for mount in fleet_serve_mounts_telling(tell) {
        if mount.contains('\n') {
            tell(&unmountable_path(&mount));
            continue;
        }
        out.push_str(&mount);
        out.push('\n');
    }
    out
}

/// What a box's mount cover amounts to — the one fact `box-session.sh` announces at start.
///
/// **Three states, because two of them are uncovered and only one was chosen.** That was the whole
/// of SKEIN-836: the workshop box is exempt from the cover by a switch somebody threw and says so
/// at every start, while a box skein cannot match to a repository is exempt by accident and said
/// nothing at all. From inside the box, and from every surface skein had, they were the same box.
///
/// Derived rather than reported, and the difference is worth naming. The launcher's own banner is
/// the *running* box's answer, decided from the manifest it was actually handed; this is what the
/// next start would decide, from the same two inputs ([`box_is_privileged`] and [`mount_manifest`]),
/// which is what a settings pane is for. They differ only for a box whose repository was registered
/// or removed since it came up — and for that box the honest answer is the one that changes, since
/// what it says is what a restart would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exposure {
    /// Skein can name this box's mounts, so the cover in `box-session.sh` applies.
    Covered,
    /// The workshop box: uncovered deliberately, by [`box_is_privileged`].
    Workshop,
    /// Uncovered with nobody having chosen it — no manifest, so the two cover loops written over
    /// the manifest iterate nothing and the host's mounts stay exactly where the sandbox put them.
    Uncovered,
}

impl Exposure {
    /// The word skein's API serves and the cockpit renders.
    ///
    /// Lowercase and stable: it is a value in a JSON body that a page switches on, not a sentence.
    pub fn spelled(self) -> &'static str {
        match self {
            Exposure::Covered => "covered",
            Exposure::Workshop => "workshop",
            Exposure::Uncovered => "uncovered",
        }
    }
}

/// Which of the three a box is in.
///
/// Privileged first, and that ordering is the launcher's own (`box-session.sh`, the announcement
/// block): a privileged box never even computes the uncovered flag, because "uncovered" here means
/// *nobody chose this* and the workshop switch is a choice. A privileged box that also matches no
/// repository is still the workshop box.
///
/// **The second arm asks [`mount_manifest`]'s own first question rather than calling it**, and the
/// two have to keep agreeing or this lies: a panel that says *covered* over a launcher about to be
/// handed an empty manifest is worse than one that says nothing. Calling it would be the obvious
/// way to guarantee that and is the wrong one here — `mount_manifest` narrates, deliberately, and
/// this is read every time somebody opens a settings panel. So the agreement is asserted instead,
/// in both directions, by `what_a_panel_is_told_about_a_cover_is_what_the_launcher_will_do`.
pub fn box_exposure(name: &Name) -> Exposure {
    if box_is_privileged(name) {
        return Exposure::Workshop;
    }
    match repo_for_box(name).is_none() {
        true => Exposure::Uncovered,
        false => Exposure::Covered,
    }
}

/// Refuse to start a box that would come up with no mount cover, unless somebody has said to.
///
/// **The reach is why.** An uncovered box keeps every host mount the sandbox gave it: every other
/// repository's store and work tree, and, on a fleet whose state lives on a mounted volume, the
/// volume holding `credentials/`, `api-token` and `github-pats/` (SKEIN-219). That is the workshop
/// box's reach handed to a box nobody decided anything about, and the only thing standing between
/// the two was which of them announced itself.
///
/// **Here rather than in the CLI**, and the difference is the whole point of putting it here.
/// `skein start` already turns away a box with no registered repo, and that refusal is the *name*
/// check — it never sees the box that is uncovered for the other reasons, and it is not on the path
/// [`ensure_box_session`] takes. The condition belongs where the manifest
/// is computed, so every way of bringing a box up meets the same wall.
///
/// **What it says, and why in that order** — the two standing UX rules, applied. *Inform and offer*:
/// the cost is stated plainly, the safe step is the offer, and the unsafe one is left whole and
/// copyable rather than hidden behind a hint. *Never strand*: adopting the repository is usually the
/// real fix, so it is named first and skein simply carries on the moment the name resolves — no
/// flag to un-set, because [`uncovered_is_allowed`] is only ever read for a box that is still
/// uncovered.
pub fn refuse_if_uncovered(name: &Name) -> Result<(), String> {
    if box_exposure(name) != Exposure::Uncovered || uncovered_is_allowed(name) {
        return Ok(());
    }
    Err(format!(
        "box {name} would come up UNCOVERED, so skein has not started it.\n\
         \n\
         Nothing can tell it which mounts are its own: skein names a box's mounts from the \
         repository its name matches, and {name} matches none. Started like that it reads and \
         writes every other repository's store and work tree in this fleet, and whatever this \
         fleet's own state sits on — on a volume fleet, the directory holding credentials/, \
         api-token and github-pats/. Its own checkout and the other boxes' stay separate either \
         way.\n\
         \n\
         Usually the repository is the fix rather than the exception:\n\
         \x20 the cockpit's rail lists the repos skein knows, and a box whose name starts with \
         one of their ids is covered with no further ceremony.\n\
         \x20 Add a repo, in the cockpit, registers the repository this box is for.\n\
         \n\
         To start it uncovered anyway, having read that, turn on \"Start uncovered\" under Mount \
         cover in {name}'s settings in the cockpit (or, where it was started by a command, add \
         --uncovered to that command).\n\
         skein remembers that for {name}, so its restarts, attaches and heals do not ask again."
    ))
}

/// How long provisioning gets, and it is **derived from what the script itself allows**.
///
/// `skein-startup.sh` bounds every network step of its own, and those bounds add up: it waits up to
/// 240s for the agent image's background `apt update` to finish rather than racing it, then allows
/// 120s to install, 120s to update, and 120s to install again. Six hundred seconds, worst case.
///
/// The caller used to give it three hundred. So a box that started while apt was busy spent four
/// minutes waiting by design, was killed at five, and the start failed — reported as "the restart
/// never really completes", on a fleet whose agent was current and whose script was working
/// perfectly. A deadline shorter than the callee's own budget turns its answer into silence.
///
/// The codebase already had the rule and applied it one layer down: the agent client asked for
/// `timeout + 5s` because "a socket deadline that fired first would turn its answer into silence".
/// This is the same rule, at the layer above, and `tools/provision-budget-check.py` keeps the two in
/// step by reading the script.
pub(crate) const PROVISION_BUDGET: Duration = Duration::from_secs(900);

/// How much longer the agent launch waits than provisioning is allowed to take.
///
/// The direction is the whole point. This wait opens BEFORE provisioning is invoked — `start_box`
/// starts the session, reads the anchor, records the placement, and only then provisions — so a wait
/// equal to the provisioning budget closes while provisioning is still legitimately running. It was
/// 600s against a script that allows itself 840, which is a start killed by its own watcher on a
/// fleet where everything works.
///
/// Lives here rather than in `runtime` because what it waits FOR lives here: `/tmp/skein-startup.ready`
/// is written by the last line of `KIT_STARTUP_SH`, and its bound is derived from the budget above.
/// The alternative was `runtime` reaching into `fleet` for that budget — an edge from a low-level
/// module to a high-level one, for a constant that was never `runtime`'s to own.
pub(crate) const SETUP_WAIT_MARGIN: std::time::Duration = std::time::Duration::from_secs(120);

/// How long the first `sbx exec` waits for the kit's handshake before calling the box broken.
pub(crate) fn setup_wait_secs() -> u64 {
    (crate::fleet::PROVISION_BUDGET + SETUP_WAIT_MARGIN).as_secs()
}

/// `sbx create` returns before its durable startup hooks finish. The first `sbx exec` keeps the box
/// alive and waits for the kit's provider-neutral handshake; later attaches skip this entirely and
/// go straight to tmux. A bounded wait makes a broken kit visible instead of hanging the terminal.
///
/// **Bounded, not short.** The bound is derived from provisioning's, because the failure it is here
/// to catch — a kit that broke — announces itself: the script's EXIT trap writes
/// `/tmp/skein-startup.failed` and the loop below exits on it in under a second. The full wait
/// elapses only when provisioning is still running, and cutting THAT short reports a working box as
/// a broken one.
pub(crate) fn initial_setup_wait() -> String {
    setup_wait_script("/tmp", setup_wait_secs())
}

/// The wait itself, over marker names that carry the current start's id.
///
/// A box's /tmp is `$root/tmp` on disk and a restart keeps it, so the markers of every previous
/// start are still sitting there when this wait opens — and it opens BEFORE provisioning is
/// invoked (see [`SETUP_WAIT_MARGIN`]), which is exactly the window a stale marker fills. Bare
/// names read the previous start's `ready` as this one's — a box whose provisioning timed out came
/// up "working" — and would read a leftover `failed`, which is tested FIRST, as a refusal of a
/// start it knows nothing about. So the launcher writes a fresh id into `skein-start-id` on every
/// launch, the kit suffixes the markers with it, and this reads the same id at run time: a stale
/// marker is inert, not deleted — deleting `failed` would erase the one record of a start that
/// genuinely broke. No id file falls back to the bare names.
///
/// `markers` is `/tmp` in production; a parameter so the two-consecutive-starts case is testable
/// against a directory that is not this machine's /tmp.
fn setup_wait_script(markers: &str, wait_secs: u64) -> String {
    format!(
        "echo 'skein: waiting for box setup…'; \
         sid=$(cat \"{m}/skein-start-id\" 2>/dev/null | tr -cd 'A-Za-z0-9._-'); \
         ready=\"{m}/skein-startup.ready${{sid:+.$sid}}\"; \
         failed=\"{m}/skein-startup.failed${{sid:+.$sid}}\"; \
         n=0; while [ \"$n\" -lt {wait_secs} ]; do \
         if [ -e \"$failed\" ]; then echo 'skein: box setup failed; inspect /var/log/sbx-kit-startup.log'; tail -40 /var/log/sbx-kit-startup.log 2>/dev/null || true; exit 1; fi; \
         [ ! -e \"$ready\" ] || break; n=$((n + 1)); sleep 1; done; \
         if [ ! -e \"$ready\" ]; then echo 'skein: box setup timed out; inspect /var/log/sbx-kit-startup.log'; exit 1; fi; ",
        m = markers,
    )
}

/// The shell that provisions a box: the store link, the branch, the hooks, the guide, the tracker.
///
/// This runs the kit's startup script (`kit/skein-startup.sh`). Provisioning is a dozen steps and
/// most of them fail *quietly*: a box whose store never got linked looks perfectly healthy and
/// simply never reports.
///
/// Six env vars carry what the script cannot work out for itself in a shared sandbox, because
/// every signal it could read there belongs to the sandbox rather than to the box:
///   * `SKEIN_PROVISION` — that this is skein's provisioning, the only thing that runs the kit;
///   * `SKEIN_BOX`       — the identity, or every box writes one boot report;
///   * `SKEIN_STORE`     — the repo's store, a directory inside the mounted workspace rather than
///     a mount of its own;
///   * `WORKSPACE_DIR`   — the box's checkout, which is not this process's cwd;
///   * `SKEIN_BRANCH` and `SKEIN_BOX_AGENT` — the branch and the runtime of the box's launch spec
///     (`repos::launch_spec`), which skein keeps where no box can write it (SKEIN-1954). The kit
///     read them from the store's `skein/launch/<box>.json`, which every box of the repo can.
///
/// **Must run inside the box's namespace**, not the sandbox: it writes `~/.claude` and
/// `~/shared`, and outside the namespace those are the sandbox's, shared by every box.
pub fn provision_script(name: &Name, store: &str) -> String {
    format!(
        "SKEIN_PROVISION=1 SKEIN_BOX={name_q} SKEIN_STORE={store_q} WORKSPACE_DIR={tree_q} \
         SKEIN_BRANCH={branch_q} SKEIN_BOX_AGENT={agent_q} bash {script_q}",
        name_q = sh_quote(name),
        branch_q = sh_quote(&crate::repos::launch_spec_branch(name).unwrap_or_default()),
        agent_q = sh_quote(&crate::repos::launch_spec_agent(name).unwrap_or_default()),
        store_q = sh_quote(store),
        tree_q = sh_quote(&format!("{}/tree", box_root(name))),
        script_q = sh_quote(&box_provision_path()),
    )
}

/// Run [`provision_script`] inside a box for the start its launcher has just made.
///
/// **Every launch, whichever path made it** (SKEIN-1220). The launcher writes a fresh
/// `skein-start-id` each time it runs, and the kit is what answers that id: its ready marker, and
/// every setting and link it writes, belong to the start it ran for. There are two paths that run
/// the launcher — [`start_box`] and [`ensure_box_session`] — and only the first used to provision,
/// so a box brought back by an attach after its sandbox cycled came up on a new id with no kit run
/// for it. Measured on a live fleet: not one box had a ready marker for the start it was on, and a
/// box whose `.claude` is a directory had no status line, because only the kit writes
/// `.claude/settings.local.json`. One function now, so the two paths cannot drift apart again.
///
/// Re-running it is safe by the kit's own construction, checked line by line rather than taken on
/// trust: the branch checkout is guarded by a marker in the clone's git directory and happens
/// once; the apt pass fires only for a missing `jq` or `tmux`; the store entries are linked only
/// where nothing is there yet; the settings merge adds a default only where
/// neither file sets one and rewrites the file only when the result differs; the exclude lines are
/// added only when absent.
///
/// Through the placement, so it lands in the box's private HOME rather than the sandbox's. What it
/// says on the way goes to `tell`, which is stderr for `skein start` and the cockpit's terminal for
/// a relaunch made there (SKEIN-1837).
///
/// Each step the kit names as it goes (its `skein_step` lines, SKEIN-409) goes to `step`: a start
/// puts it on its record, so the board names it for the whole of the minutes this takes.
fn provision_box(
    name: &Name,
    store: &str,
    tell: &mut dyn FnMut(&str),
    step: &dyn Fn(&str),
) -> Result<(), String> {
    let boxed = place_of(name).ok_or_else(|| {
        format!("box {name} was not placed, so this start stopped: it needs starting again")
    })?;
    // **Said before it starts, because this step can take minutes.** It installs the kit, the hooks
    // and any approved packages, over one `exec` with a fifteen-minute budget, and it used to say
    // nothing at all until that ended — a start working normally printed two lines and went
    // completely quiet, which read as a hang. Reported as "somebody ran restart and it never
    // completed"; it had completed, or was about to. So the kit now names each of its steps as it
    // starts it, and `exec_steps` hands those on while it runs (SKEIN-409).
    tell(&format!(
        "provisioning {name} (kit, hooks, approved packages) — up to {} minutes",
        PROVISION_BUDGET.as_secs() / 60
    ));
    boxed
        .exec_steps(&provision_script(name, store), PROVISION_BUDGET, step)
        .map(|_| ())
        .map_err(|why| {
            format!(
                "{why}\n       {name} IS running — its session and namespace came up — but it has \
                 no hooks or kit, so the board cannot see its turns. Restart, on its page, tries \
                 again{}",
                what_to_look_at(&why)
            )
        })
}

/// **The kit goes on the place record once it has run** (SKEIN-1923). Written with the placement,
/// before the provision, it named this build's kit for a box whose provisioning then failed, so its
/// cover never read `kit`, and a box left on an older kit looked current. Until this, the record
/// keeps the kit the box last finished provisioning with.
///
/// Only on success, and that is what keeps [`answered_since`] right: this rewrite moves the place
/// record's time, which is what a start record is judged against, and a failure written after the
/// placement must stay newer than it. A failed provision writes its reason and never reaches here,
/// so it stays believed; a successful one answers every failure before it, as a finished start
/// should. The record's time stays the signal rather than a stamp of its own: only a start or a
/// relaunch that brought the box up writes it, and this is the same start finishing, so a second
/// clock would say the same thing and could only disagree with it.
///
/// Read, changed and written again, and only while the record still names the namespace this start
/// placed: a relaunch since owns the record, and its own provision says which kit it ran. A record
/// that cannot be written leaves the older kit, which reads as `kit` on the cover, a restart that
/// is not needed rather than one that is missed; it is said, not made the start's failure.
fn record_provisioned_kit(name: &Name, ns_pid: u32, ns_start: u64, tell: &mut dyn FnMut(&str)) {
    let Some(record) = shared_record(name) else {
        return;
    };
    if record.ns_pid != ns_pid || record.ns_start != ns_start {
        return;
    }
    let kit = Some(kit_revision());
    if record.kit == kit {
        return;
    }
    if let Err(e) = record_place(name, &PlaceRecord { kit, ..record }) {
        tell(&format!(
            "{name} was provisioned, but which kit did it could not be written to its record ({e}), \
             so it may be shown as running an older kit until it is restarted"
        ));
    }
}

/// Bring one box up inside the fleet sandbox, from nothing to a running, provisioned agent.
///
/// The ordering is forced by what each step produces rather than chosen: the anchor pid does not
/// exist until the session runs, the placement is meaningless without the anchor, and provisioning
/// must go *through* the placement or it writes the sandbox's `~/.claude` instead of the box's.
///
///   ensure the sandbox → clone the tree → start the session → read the anchor → record the
///   placement → provision inside it
///
/// Idempotent at the sandbox level and deliberately **not** at the box level: `clone_script` refuses
/// a tree that already exists and `box-session.sh` refuses a second server, because both are how a
/// re-run would otherwise hand a box someone else's uncommitted work or strand its namespace.
///
/// **Answers what the person must be told that the start does not print**: today an uncapped box's
/// warning, the one line of a start that nothing else would ever say (SKEIN-1937). Every other
/// line goes to stderr as the start goes, which through the server is its log; this one is handed
/// back so the caller puts it in front of whoever asked, a route's answer included.
///
/// **For a caller holding [`hold_start`]**, which this does not take: `sandbox::bring_box_up`, for
/// every start a person asks for, and [`start_without_checkout`].
pub fn start_box(
    name: &Name,
    repo: &Repo,
    branch: &str,
    agent_command: &str,
    purpose: crate::place::Purpose,
) -> Result<Vec<String>, String> {
    start_box_after(name, repo, branch, agent_command, purpose, None)
}

/// The session a restart's stop was to end, for the start that follows it.
pub(crate) struct Before {
    /// The box's record from before the stop.
    pub record: PlaceRecord,
    /// Why the stop failed, when it did.
    pub stop_failed: Option<String>,
}

impl Before {
    /// Whether the session at this anchor is the one that was there before the stop. A record from
    /// before anchors were stamped has only its pid to go by.
    fn is(&self, ns_pid: u32, generation: &str, ns_start: u64) -> bool {
        let was = &self.record;
        let stamped = !was.generation.is_empty() && was.ns_start != 0;
        was.ns_pid == ns_pid
            && (!stamped || (was.generation == generation && was.ns_start == ns_start))
    }

    /// What a restart that finds that session still running fails with.
    pub(crate) fn still_running(&self, name: &str) -> String {
        format!(
            "{name} could not be stopped, so it is still running as it was: {}",
            self.stop_failed.as_deref().unwrap_or(
                "the stop reported no error, and the session it was to end is still there"
            )
        )
    }
}

/// [`start_box`] for a restart, `before` being what its stop was to end. A start keeps a session
/// it finds running, which for a restart is success only when that is another session: the one from
/// before the stop is a box that was not restarted, and this fails saying so (SKEIN-2059), with
/// the box's record left as it was.
pub(crate) fn start_box_after(
    name: &Name,
    repo: &Repo,
    branch: &str,
    agent_command: &str,
    purpose: crate::place::Purpose,
    before: Option<&Before>,
) -> Result<Vec<String>, String> {
    // First, so a fenced fleet writes nothing to a volume that is not its own.
    let home = skein_home();
    crate::fence::ensure_may_start(&home)?;
    // Before the box runs here, and it may have run on another fleet since it last did.
    if let Err(why) = crate::reports::take_counts(&home, &repo.id, name) {
        eprintln!("skein: some of {name}'s turns may be counted twice: {why}");
    }
    // Whatever happened, the sweep's picture is now older than the act. On success there is a box
    // that was not there; on failure there may be a half-started one — and the caller is a person
    // who just pressed a button and is looking at the row.
    // On the board from this moment, as starting: a box being created has no placement until late
    // in the start, and until this it had no row at all for the minutes the clone takes (SKEIN-1580).
    let starting = Starting::begin(name);
    // What it settles is `BoxLifecycle::Start`'s declaration, the box's liveness and its disk: a
    // tree that was not there is there now.
    let out = performing(crate::operation::BoxLifecycle::Start, || {
        start_box_inner(
            name,
            repo,
            branch,
            agent_command,
            purpose,
            &starting,
            crate::repos::fetch_mirror,
            before,
        )
    });
    // Kept, because the person who needs it is not looking at this terminal. Creating a box from the
    // cockpit runs `skein start` in a PTY; when it fails, that terminal closes, the browser
    // reconnects, and the fresh one has none of the output. What it said instead was "its last start
    // failed, and the error came from that run rather than from this terminal" — an admission that
    // the answer existed and had been thrown away.
    match &out {
        Ok(_) => forget_start_failure(name),
        // Not a failed start: the box runs as it did, and once its session ends by itself the row
        // would read as failed for this (SKEIN-2062). Whoever asked for the restart is told.
        Err(why) if before.is_some_and(|b| b.still_running(name) == *why) => {}
        Err(why) => {
            remember_start_failure(name, why);
            // After the reason, which clears any older step: a failure refused before the first
            // step (a bad name, a repurpose, an uncovered box) has no step, and says so by having
            // none rather than by inheriting the last start's.
            if let Some(step) = starting.step.get() {
                remember_failed_step(name, step);
            }
        }
    }
    out
}

/// **The steps a start goes through**, in order: what the board shows while a box is being
/// started, and what a failed start names as the place it stopped (SKEIN-1595).
///
/// Coarse on purpose. [`start_box_inner`] does about sixteen things, and a person watching a create
/// needs to know which of a handful of phases it is in and, when it stops, which one stopped and
/// what to do; the transcript still has every line. `Fleet` is one more than the plan's list
/// (mirror, clone, credentials, launch, provision, ready): bringing the sandbox into line and
/// checking it can see the store are the first minute of every start and the commonest failure,
/// and filing them under `Mirror` would name a step that had not begun.
///
/// A start refused before `Fleet` — an invalid name, a repurpose, an uncovered box — has no step:
/// its reason is the whole answer and already says what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StartStep {
    Fleet,
    Mirror,
    Clone,
    Credentials,
    Launch,
    Provision,
    Ready,
}

impl StartStep {
    /// Every step, in the order a start takes them.
    pub const ALL: [StartStep; 7] = [
        StartStep::Fleet,
        StartStep::Mirror,
        StartStep::Clone,
        StartStep::Credentials,
        StartStep::Launch,
        StartStep::Provision,
        StartStep::Ready,
    ];

    /// The step's name on the wire and in the start record.
    pub fn key(self) -> &'static str {
        match self {
            StartStep::Fleet => "fleet",
            StartStep::Mirror => "mirror",
            StartStep::Clone => "clone",
            StartStep::Credentials => "credentials",
            StartStep::Launch => "launch",
            StartStep::Provision => "provision",
            StartStep::Ready => "ready",
        }
    }

    fn parse(key: &str) -> Option<StartStep> {
        StartStep::ALL.into_iter().find(|s| s.key() == key)
    }

    /// What the start is doing during this step, for a person watching it.
    pub fn doing(self) -> &'static str {
        match self {
            StartStep::Fleet => {
                "Bringing the fleet sandbox into line and checking it can see the repo's store"
            }
            StartStep::Mirror => "Refreshing the repo's mirror",
            StartStep::Clone => "Cloning the repo into the box",
            StartStep::Credentials => "Giving the box its credentials",
            StartStep::Launch => "Starting the box's session and its isolation",
            StartStep::Provision => "Installing the kit, hooks and approved packages",
            StartStep::Ready => "Setting the box's git identity and finding its conversation",
        }
    }

    /// What to do when a start stopped in this step. The reason beside it says what went wrong;
    /// this says where that leaves the box, which the reason alone does not.
    pub fn what_to_do(self) -> &'static str {
        match self {
            StartStep::Fleet => {
                "Nothing was made for this box. The reason says whether the fleet sandbox would not \
                 come up or cannot see the store; fix that, then start it again."
            }
            StartStep::Mirror => {
                "Nothing was made for this box: the fleet sandbox did not answer. Start it again; \
                 if it repeats, the sandbox itself is not answering, which nothing on this box \
                 changes."
            }
            StartStep::Clone => {
                "The clone did not finish. Check that the branch exists and the repo can be reached, \
                 then start it again."
            }
            StartStep::Credentials | StartStep::Ready => {
                "The box's checkout is there. Start it again: the checkout is kept."
            }
            StartStep::Launch => {
                "The box's checkout is there, and its session did not come up. Start it again: the \
                 checkout is kept."
            }
            StartStep::Provision => {
                "The box's session came up without its kit or hooks. Start it again to provision it \
                 again; the checkout is kept."
            }
        }
    }

    /// This step as a row carries it. `failed` adds what to do.
    pub fn view(self, failed: bool) -> StartView {
        StartView {
            step: self.key().to_string(),
            doing: self.doing().to_string(),
            number: StartStep::ALL.iter().position(|s| *s == self).unwrap_or(0) + 1,
            of: StartStep::ALL.len(),
            now: None,
            what_to_do: failed.then(|| self.what_to_do().to_string()),
        }
    }
}

/// **Where a start is, or where it stopped**, as the board row carries it ([`StartStep::view`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StartView {
    /// [`StartStep::key`]: `fleet` | `mirror` | `clone` | `credentials` | `launch` | `provision` |
    /// `ready`.
    pub step: String,
    /// What the start does in this step, in words.
    pub doing: String,
    /// This step's place in the order, from 1, and how many there are.
    pub number: usize,
    pub of: usize,
    /// Within the step, what it is doing this moment, in the script's own few words (SKEIN-409):
    /// provisioning and bringing the fleet into line each take minutes, and a step named once and
    /// then silent for all of them reads as a hang. Only while a start runs; `None` before the step
    /// has said anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    /// On a failed start only: where the failure leaves the box and what to do next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what_to_do: Option<String>,
}

/// **A start under way**, kept as `starts/<box>.starting` beside the failure record for as long as
/// [`start_box`] runs, so the board has a row for a box it would otherwise not know exists yet.
///
/// It names the process doing the start, because the record must not outlive it: a start that is
/// killed (the server restarted, the terminal running `skein start` closed) runs no cleanup, and a
/// box that read "starting" for ever would be the same lie as one that read "working" for ever.
/// [`start_in_progress`] believes it only while that same process lives
/// (`state::starts::Starting::runs`), not one given its pid later.
///
/// It also says which [`StartStep`] the start is on, rewritten as each one begins, so the board can
/// show it and a start killed mid-way still says where it was.
struct Starting {
    path: Option<std::path::PathBuf>,
    /// The step under way; read back by [`start_box`] when the start fails.
    step: std::cell::Cell<Option<StartStep>>,
    /// What the step is doing this moment ([`StartView::now`]), cleared as each step begins.
    now: std::cell::RefCell<Option<String>>,
}

impl Starting {
    fn begin(name: &str) -> Starting {
        let mut starting = Starting {
            path: None,
            step: std::cell::Cell::new(None),
            now: std::cell::RefCell::new(None),
        };
        // One already under way keeps the record: taken over, it would be removed when this second
        // start is refused, and the box would read as failed while the first goes on.
        if start_in_progress(name) {
            return starting;
        }
        if let Some(path) = starting_path(name) {
            if starting.write(&path) {
                starting.path = Some(path);
            }
        }
        starting
    }

    fn write(&self, path: &std::path::Path) -> bool {
        let Some(dir) = path.parent() else {
            return false;
        };
        let body = crate::state::starts::Starting {
            step: self.step.get().map(|step| step.key().to_string()),
            now: self.now.borrow().clone(),
            ..crate::state::starts::Starting::here()
        }
        .render();
        std::fs::create_dir_all(dir).is_ok()
            && crate::util::write_atomic(path, dir, body.as_bytes()).is_ok()
    }

    /// The start has reached `step`: on the record for the board, and said on the start's own
    /// output, which is the act's transcript when the cockpit started it.
    fn reached(&self, name: &str, step: StartStep) {
        self.step.set(Some(step));
        *self.now.borrow_mut() = None;
        let view = step.view(false);
        eprintln!(
            "skein: {name}: step {} of {} ({}): {}",
            view.number, view.of, view.step, view.doing
        );
        if let Some(path) = &self.path {
            let _ = self.write(path);
        }
    }
}

impl Starting {
    /// Within the step under way, the start is now doing `words` (SKEIN-409): on the record, so the
    /// board's row names it, and on the start's own output, which is the create act's transcript.
    fn doing_now(&self, name: &str, words: &str) {
        *self.now.borrow_mut() = Some(words.to_string());
        eprintln!("skein: {name}:   {words}");
        if let Some(path) = &self.path {
            let _ = self.write(path);
        }
    }
}

impl Drop for Starting {
    // Drop rather than a line after the call, so a start that panics does not leave its box
    // reading "starting" until the pid is reused.
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn starting_path(name: &str) -> Option<std::path::PathBuf> {
    valid_name(name).then(|| crate::state::starts::starting(&skein_home(), name))
}

/// Whether a start of this box is running now: its record is there, and the process that wrote it
/// is alive.
pub fn start_in_progress(name: &str) -> bool {
    starting_path(name)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| crate::state::starts::Starting::parse(&text))
        .is_some_and(|record| record.runs())
}

/// Why a start whose record outlived it failed: it was stopped from outside (the server restarted,
/// the terminal running `skein start` closed) before it could say anything.
const START_INTERRUPTED: &str = "Its last start stopped before it finished, and left no reason: \
     the process running it is gone. Start it again.";

/// Why this box's last start did not finish, from either record: the reason it kept
/// ([`last_start_failure`]), or, for a start record whose process is gone without one, that it was
/// stopped. `None` while a start is running, and for a box whose last start worked.
pub fn start_failure_now(name: &str) -> Option<String> {
    if start_in_progress(name) {
        return None;
    }
    last_start_failure(name).or_else(|| {
        starting_path(name)
            .is_some_and(|p| p.exists() && !answered_since(name, &p))
            .then(|| START_INTERRUPTED.to_string())
    })
}

/// When the start [`start_failure_now`] speaks of failed: when its reason was kept, or, for one
/// that left none, when it last reached a step.
pub fn start_failed_at(name: &str) -> Option<chrono::DateTime<Utc>> {
    let record = match last_start_failure(name) {
        Some(_) => start_failure_path(name)?,
        None => starting_path(name)?,
    };
    Some(std::fs::metadata(record).ok()?.modified().ok()?.into())
}

/// **Whether a start record at `path` is older than the box's last success** (SKEIN-1916): its
/// placement was written after it, and only a start or a relaunch that brought the box up writes
/// one ([`crate::place::place_recorded_at`]).
///
/// The second line, not the first. Every path that brings a box up forgets the failure itself
/// ([`forget_start_failure`]); this is for the one that is added later and does not. Without it a
/// box relaunched after a failed start, then stopped on purpose, read **failed** with a reason from
/// a start that the relaunch had long since answered (seen on the live fleet, 2026-12-15).
///
/// A record as new as the placement or newer is still believed: a start that placed the box and then
/// failed at provisioning writes its reason after the placement, and that failure is real.
fn answered_since(name: &str, path: &std::path::Path) -> bool {
    let Some(placed) = crate::place::place_recorded_at(name) else {
        return false;
    };
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at < placed)
}

/// Every box with a start record — one running, or one that failed — whether or not it was ever
/// placed: the names the board adds to the placements, so a box being created, and a create that
/// failed, each have a row.
pub fn boxes_with_start_records() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(crate::state::starts::dir(&skein_home())) else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let name = match crate::state::starts::of_file(&file)? {
                (
                    name,
                    crate::state::starts::Kind::Failure | crate::state::starts::Kind::Starting,
                ) => name,
                (_, crate::state::starts::Kind::Step) => return None,
            };
            valid_name(name).then(|| name.to_string())
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The step a start record says it is on, whether or not its process still lives.
fn recorded_step(name: &str) -> Option<StartStep> {
    let text = std::fs::read_to_string(starting_path(name)?).ok()?;
    let record = crate::state::starts::Starting::parse(&text)?;
    StartStep::parse(record.step.as_deref()?)
}

/// Where a start running now is. `None` when no start is running, and while one is still in the
/// refusals before its first step.
pub fn start_step_now(name: &str) -> Option<StartView> {
    start_in_progress(name)
        .then(|| recorded_step(name))
        .flatten()
        .map(|s| StartView {
            now: recorded_now(name),
            ..s.view(false)
        })
}

/// What a start record says its step is doing this moment ([`StartView::now`]).
fn recorded_now(name: &str) -> Option<String> {
    let text = std::fs::read_to_string(starting_path(name)?).ok()?;
    crate::state::starts::Starting::parse(&text)?.now
}

/// Where this box's last start stopped, and what to do, beside [`start_failure_now`]'s reason and
/// from the same record: the step kept with the reason when there is one, else the step the dead
/// start record was on. `None` while a start is running, for a box whose last start worked, and for
/// a start refused before its first step.
pub fn failed_start_step(name: &str) -> Option<StartView> {
    last_failed_step(name).map(|s| s.view(true))
}

/// The step [`failed_start_step`] reports, as the step itself.
pub fn last_failed_step(name: &str) -> Option<StartStep> {
    if start_in_progress(name) {
        return None;
    }
    if start_failure_path(name).is_some_and(|p| p.exists()) {
        // Answered by a later start or relaunch, so no step either.
        last_start_failure(name)?;
        std::fs::read_to_string(failed_step_path(name)?)
            .ok()
            .and_then(|s| StartStep::parse(s.trim()))
    } else if starting_path(name).is_some_and(|p| answered_since(name, &p)) {
        None
    } else {
        recorded_step(name)
    }
}

/// Where the step a failed start stopped at is kept, beside its reason. Its own file rather than a
/// change to `<box>.err`, which older skeins wrote as plain text and a terminal still prints whole.
fn failed_step_path(name: &str) -> Option<std::path::PathBuf> {
    valid_name(name).then(|| crate::state::starts::step(&skein_home(), name))
}

fn remember_failed_step(name: &str, step: StartStep) {
    let Some(path) = failed_step_path(name) else {
        return;
    };
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = crate::util::write_atomic(&path, dir, step.key().as_bytes());
    }
}

/// Refuse to remove a box never placed while a start of it is running: that is a box on its way.
pub(crate) fn refuse_while_first_starting(name: &str) -> Result<(), String> {
    match start_in_progress(name) {
        true => Err(format!(
            "a start of {name} is running now, so there is no failed start to remove. Wait for it to \
             finish or fail."
        )),
        false => Ok(()),
    }
}

/// **Forget a start that failed, for a box that was never placed** (SKEIN-1627): its reason, its
/// step, and a start record whose process is gone. What removing a failed create's row means.
///
/// `Ok(true)` when there was a record to forget, `Ok(false)` when there was none. Refused while a
/// start of the name is running: that row is a box on its way, not a failure.
///
/// Whether the name is placed is the caller's question ([`crate::sandbox::destroy_box`] asks it
/// first), and a placed box is destroyed by its own teardown, which removes the checkout this
/// leaves alone. Of the fleet this touches one thing: a session that start left running with no
/// record of it ([`end_unrecorded_session`], SKEIN-2073), which nothing would reach once the row is
/// gone. One that cannot be ended keeps the row.
pub fn forget_failed_start(name: &str) -> Result<bool, String> {
    if !valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    refuse_while_first_starting(name)?;
    let left = boxes_with_start_records().iter().any(|n| n == name)
        && crate::place::place_recorded_at(name).is_none();
    if let Some(name) = Name::new(name).filter(|_| left) {
        // Asked here, by a connect alone, so a name with nothing running crosses into nothing.
        if std::os::unix::net::UnixStream::connect(box_sock(&name)).is_ok() {
            end_unrecorded_session(&sandbox_itself(&fleet_sandbox()), &name)?;
        }
    }
    let mut had = false;
    // The start record only as it was read when judged dead: a start that began since has written
    // a new one, and removing that would hide a box on its way.
    if let Some(path) = starting_path(name) {
        if let Ok(seen) = std::fs::read_to_string(&path) {
            had = true;
            if std::fs::read_to_string(&path).ok().as_deref() == Some(seen.as_str())
                && !start_in_progress(name)
            {
                std::fs::remove_file(&path).map_err(|e| {
                    format!(
                        "could not remove {name}'s start record {}: {e}",
                        path.display()
                    )
                })?;
            }
        }
    }
    for path in [start_failure_path(name), failed_step_path(name)]
        .into_iter()
        .flatten()
    {
        match std::fs::remove_file(&path) {
            Ok(()) => had = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "could not remove {name}'s failed start record {}: {e}",
                    path.display()
                ))
            }
        }
    }
    Ok(had)
}

/// Where the last failed start's reason is kept, per box.
///
/// Under `$SKEIN_HOME` rather than in the fleet, because a start that failed may never have reached
/// the sandbox — the commonest failure of all is not being able to see it.
fn start_failure_path(name: &str) -> Option<std::path::PathBuf> {
    valid_name(name).then(|| crate::state::starts::failure(&skein_home(), name))
}

/// Keep why a start failed, for the terminal that will ask later. Public because the CLI fails
/// *before* [`start_box`] too — no repo registered for the name, no branch to start on — and those
/// vanish with the create terminal exactly as the others did.
pub fn remember_start_failure(name: &str, why: &str) {
    let Some(path) = start_failure_path(name) else {
        return;
    };
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = crate::util::write_atomic(&path, dir, why.trim().as_bytes());
    }
    // An earlier start's step would otherwise be read as this failure's: the CLI's own refusals
    // come through here with no step at all, and [`start_box`] writes its step after this.
    if let Some(step) = failed_step_path(name) {
        let _ = std::fs::remove_file(step);
    }
}

/// Drop the record once the box starts. A stale reason on a working box is worse than none: it
/// would explain a failure that is over.
///
/// **Every path that brings a box up calls this when it succeeds** (SKEIN-1916): [`start_box`],
/// which `sandbox::restart_box`, `start_arrived_repo` and the update pane's restart all go
/// through, the relaunch in [`ensure_box_session_telling`], and `start_visiting_box`. The relaunch
/// did not, and a box it brought up kept the morning's failure until it was stopped, when the row
/// read **failed** again. [`answered_since`] is what catches the next path that forgets.
///
/// A failure after the box came up outlives that, and [`super::say_stopped`] forgets it: it is
/// about the session the stop ended.
pub(super) fn forget_start_failure(name: &str) {
    for path in [start_failure_path(name), failed_step_path(name)]
        .into_iter()
        .flatten()
    {
        let _ = std::fs::remove_file(path);
    }
}

/// How much of a recorded start failure [`last_start_failure`] hands back.
///
/// **A runaway guard, not a display budget** — see that function for why the difference decides
/// the number. Set where nothing skein composes can reach it: the longest of those is
/// `start_box_inner`'s store-visibility refusal, past 600 characters before a single variable is
/// substituted into it, plus `sandbox::launch_never_ran`'s arm that carries the server's entire
/// `$PATH`. That leaves better than 3,000 characters of `$PATH` before this is felt at all.
const START_FAILURE_CAP: usize = 4000;

/// Why this box's last start failed, if one did and the box still is not there.
///
/// **The cap here is a runaway guard, and the old one was being used as a display budget**
/// (SKEIN-675). Something has to bound this: it reads a file off disk, and `absent_box_reason`
/// puts whatever comes back into a reconnecting terminal, so a `starts/<box>.err` left by an older
/// skein — or one some command's output ended up in — must not be poured into it whole.
///
/// What it must never do is fall INSIDE a sentence skein wrote, and at 400 that is exactly what it
/// did. Every one of these sentences puts the cure at the END: `spawn_failure` closes with "what
/// matters is the PATH the server was started with", and the store-visibility refusal closes with
/// "Do NOT `sbx rm` … it destroys every box in the sandbox". Cutting there keeps the complaint and
/// removes the only half a person can act on, and the sentence that overflowed first is the one
/// whose length IS the reader's `$PATH` — so the readers it failed were exactly the readers it was
/// written for.
///
/// Still cutting the head-first way, and that is the other half of the decision. `keep_tail` exists
/// for sources whose news is at the end, and swapping to it would be right if the overflow were a
/// skein sentence. At this size it is not: what reaches 4,000 characters is a blob, and a blob's
/// front is skein's own framing of it.
///
/// And `None` for a reason older than the box's last success ([`answered_since`]): that start has
/// been answered, by a start or a relaunch that came after it (SKEIN-1916).
pub fn last_start_failure(name: &str) -> Option<String> {
    let path = start_failure_path(name)?;
    if answered_since(name, &path) {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| crate::util::clip(text, START_FAILURE_CAP))
}

/// **Where to look when provisioning failed** — and the point is that it depends on how it failed.
///
/// This used to be one sentence for every failure: *"if it keeps timing out, something in the
/// sandbox's apt is stuck"*. That is good advice for a timeout and actively misleading for
/// anything else. On 2026-09-03 a box start was reported as `exited -15` — the script was KILLED,
/// which is neither a timeout nor a fault in the script — and this line sent the reader to apt,
/// where nothing was wrong. Two hypotheses and an hour went into a queue that was empty.
///
/// So the advice is chosen by what actually happened, and a failure it cannot classify gets none:
/// no advice is better than advice about a mechanism that had no part in it.
///
/// It once ended "`skein doctor` reports the substrate queue": a sentence on a box's row, naming a
/// command there is no `skein` to run on the host or in a box (SKEIN-1939).
fn what_to_look_at(why: &str) -> &'static str {
    if why.contains("was killed by") {
        return ". Nothing in the script failed — it was stopped from outside, so the fault is not \
                necessarily in this fleet; run it again and see whether it repeats before looking \
                for a cause";
    }
    if why.contains("did not finish in time") || why.contains("timed out") {
        return "; if it keeps timing out, something in the sandbox's apt is stuck";
    }
    ""
}

/// **A box may be restarted, and it may not be repurposed.**
///
/// Everything in [`start_box_inner`] ADOPTS what it finds: a checkout already there is kept, a live
/// session is kept, and the placement record is rewritten. That is exactly right for a restart —
/// which is what `skein start` on an existing box means, and how a box survives a sandbox rebuild.
/// It is exactly wrong across a change of purpose, and the direction that matters is not the
/// obvious one: skein is about to start boxes of its own, and a review box that took the name of a
/// box somebody is working in would re-provision it, re-record it, and report success.
///
/// **The guard is the RECORD, not the name.** A convention like `<repo>-pr-<n>` is a good name and
/// a bad guard: a branch called `pr-123` slugs to exactly that, so the collision it is meant to
/// prevent is still reachable, and a guard that is usually right is the kind this file has had to
/// remove before. What cannot be a coincidence is the purpose already written down for this name.
///
/// Its own function rather than a block inside the caller so that both halves can be asserted
/// without a fleet: the half that refuses, and — the one that keeps this honest — the half that
/// must NOT refuse, since a guard that turned every restart into a collision would be worse than
/// the fault it prevents.
pub(super) fn refuse_a_repurpose(name: &str, purpose: crate::place::Purpose) -> Result<(), String> {
    let Some(held) = crate::place::shared_record(name) else {
        return Ok(());
    };
    if held.purpose == purpose {
        return Ok(());
    }
    Err(format!(
        "{name} is already a {} box, and this would start it as a {} one. Nothing has been \
         changed. Boxes are told apart by their placement record rather than by their names, so \
         this is a real collision and not a naming accident: destroy {name} first if it is \
         finished with, or start the new one under another name.",
        held.purpose.spelled(),
        purpose.spelled(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn start_box_inner(
    name: &Name,
    repo: &Repo,
    branch: &str,
    agent_command: &str,
    purpose: crate::place::Purpose,
    starting: &Starting,
    fetch: fn(&Repo) -> Result<(), String>,
    before: Option<&Before>,
) -> Result<Vec<String>, String> {
    refuse_a_repurpose(name, purpose)?;
    // Before the sandbox, the clone and the launcher: an uncovered box is refused on what skein
    // already knows about its NAME, so the refusal costs nothing and leaves nothing half-made.
    refuse_if_uncovered(name)?;
    // And on the repo it is started from, read as the registry has it now (SKEIN-1657).
    crate::repos::refuse_if_archived(&repo.id, name)?;
    // The repo this box is started from, frozen the first time it is started (rebuild 0.3). A box
    // the create route admitted already has it; one made with `skein start` alone, or made before
    // the record existed, gets the answer it is starting under — the prefix rule's — so a repo with
    // a longer matching id registered later cannot take it over.
    //
    // Only when the prefix rule's answer IS the repo being started, because the record is what
    // `repos::repo_for_box` reads first (SKEIN-1649) and so decides the box's cover. A box whose
    // name matches no repo was just let through `refuse_if_uncovered` as UNCOVERED, by somebody's
    // `--uncovered`; recording the repo it was handed here would turn it into a covered box of
    // that repo behind the check that was asked, and make the refusal and the box disagree.
    //
    // A name with no record and no box is a box `skein start` is making, so it begins with nothing
    // an earlier box of the name was given, as an admitted one does.
    if super::names::recorded_repo(name).is_none() && super::names::name_taken(name) == Ok(false) {
        super::disk::begin_new_box(name)?;
    }
    if super::names::recorded_repo(name).is_none()
        && repo_for_box(name).is_some_and(|by_name| by_name.id == repo.id)
    {
        super::names::record_repo(name, &repo.id)?;
    }
    starting.reached(name, StartStep::Fleet);
    let sandbox = fleet_sandbox();
    // The mirror's refresh starts NOW and is waited for at the mirror step (SKEIN-407): it is a
    // host-side `git fetch` that runs for as long as it goes on moving, and bringing the fleet into line is sandbox
    // crossings of its own minute or more, and the two share nothing. See [`MirrorRefresh`].
    let refresh = MirrorRefresh::begin(repo, fetch);
    // The fleet first: this refreshes the launcher, the in-sandbox agent and the docker config
    // before anything starts a box under them. On a sandbox that is asleep or busy it is where the
    // first minute goes, and it used to go there in silence.
    eprintln!("skein: bringing {sandbox} into line with this build…");
    ensure_fleet_steps(&sandbox, &|words| starting.doing_now(name, words))?;
    // There were two calls here that copied a repo's gitignored files — `.env`, a `CLAUDE.md` some
    // repos take their direction from — out of the user's checkout and into the store. They went
    // with local-path repos: a repo is a remote now, no checkout is reachable from inside the fleet,
    // and the pair had already been reduced to printing a warning that the files had not arrived.
    // The box's own half, which put those files in its checkout, is gone too (SKEIN-1619): such a
    // file goes in the repo's `~/shared` and the agent copies it into its checkout.

    // The store is a HOST path used verbatim inside the sandbox, so this is the one precondition
    // worth paying a round-trip for: unreachable, every later step still "succeeds" and the box
    // comes up with no hooks and no probe — the failure this whole path is least able to see.
    let fleet = sandbox_itself(&sandbox);
    let probe = format!("test -d {} && echo ok", sh_quote(&repo.store));
    if fleet
        .exec(&probe, Duration::from_secs(20))
        .ok()
        .as_deref()
        .map(str::trim)
        != Some("ok")
    {
        // **The way out is [`fleet_lifecycle_refusal`]'s, not a third one written here**
        // (SKEIN-707). This used to say "`skein resize <memory>` … It carries every existing box
        // across", and both halves had stopped being true: `skein resize` refuses through that
        // function before it reaches any work (SKEIN-679), and the phases that carried boxes back
        // are deleted. A person met the same wall as the cockpit's rebuild and the CLI's resize,
        // from a third direction, and was handed the one instruction of the three that could not be
        // followed — ending in a reassurance, above a line steering them off the act that works.
        //
        // So this states the diagnosis, which is its own, and delegates the remedy to the sentence
        // the other two surfaces already print. What makes that the remedy rather than a generic
        // rebuild is [`fleet_mounts`]: the create line is rendered from *this* installation's
        // mounts, and this repo's store is in them the moment it is registered.
        //
        // The "Do NOT `sbx rm`" line is gone with it, and had to be: the refusal now hands over
        // that exact command as step one, with what it costs in boxes and the save to take first.
        // Two sentences about the same command, one forbidding and one instructing, is worse than
        // either alone.
        let cannot_see = format!(
            "the fleet {} cannot see {}, so box {name} would come up with no store.",
            crate::place::Way::here().machine,
            repo.store
        );
        // Where a directory can be shown to the machine as it is, that is the fix, and nothing is
        // made again.
        if let Some(show) = crate::place::Way::here().show_dir {
            return Err(format!("{cannot_see}\n{}.", show(&repo.store)));
        }
        let how = fleet_lifecycle_refusal("rebuild", true);
        return Err(format!(
            "{cannot_see}\n\
             Host paths are mounted when the sandbox is created, and this repo was registered after \
             that — a repo whose store is under the workspace lands on a path that is already \
             mounted, one pointed somewhere else does not.\n\
             The create line below is rendered from this installation's mounts and so includes \
             {store}, which is what makes remaking the sandbox the fix rather than a coincidence.\
             \n\n{how}",
            store = repo.store,
        ));
    }

    // A launch that dies partway leaves a checkout, and sometimes a live session, behind. Carry on
    // from there rather than demand the box be destroyed: cloning is the only step here that is not
    // idempotent, and it is also the only one whose work a repeat would throw away.
    starting.reached(name, StartStep::Mirror);
    let (has_tree, mut has_session) = box_progress(&fleet, name)?;
    if has_session && crate::place::place_recorded_at(name).is_none() {
        eprintln!(
            "skein: {name} has a session an earlier start left before it was recorded, so nothing \
             can enter it; it is being ended and {name} started again"
        );
        end_unrecorded_session(&fleet, name)?;
        has_session = false;
    }
    // The refresh begun before the fleet step, finished here, and only then the base read off the
    // mirror it refreshed — both inside [`base_after_refresh`], so nothing between them can read a
    // mirror still being written.
    let base = base_after_refresh(refresh, name, repo, starting, !has_tree)?;
    let source = clone_source(repo);
    // Every repo needs this now, not only an adopted one: the clone comes from the mirror, so
    // `git clone` sets `origin` to a path on the volume, and a box that pushed there would push
    // into skein's own mirror instead of the repo it came from.
    let upstream = crate::repos::repo_origin_url(repo).unwrap_or_default();
    starting.reached(name, StartStep::Clone);
    // `base` is there exactly when the box has no checkout yet, so this is the old `has_tree` test.
    if let Some(base) = base {
        // The box's disk project before anything is written in it, so the clone is charged to the
        // box as it lands (SKEIN-1521).
        if let Some(why) = adopt_disk(name) {
            eprintln!("skein: {why}");
        }
        fleet.exec(
            &confined_clone(
                name,
                &source,
                &clone_script(name, &source, &base, branch, &upstream),
            ),
            Duration::from_secs(600),
        )?;
    } else {
        eprintln!("skein: {name} already has a checkout; keeping it");
        // Every box cloned before origin was re-pointed still pushes at the host, and they are not
        // going to be re-cloned to fix it. Guarded on origin still *being* what it cloned from, so a box
        // whose remote someone set deliberately keeps it.
        if !upstream.is_empty() {
            for did in repair_origin(name, &source, &upstream) {
                eprintln!("skein: {did}");
            }
        }
    }
    // Before the session, not after: git and `gh` in the box read the placed file on every call
    // (SKEIN-1332), so a token placed afterwards would leave the box's first turn — the one most
    // likely to push — with only the read credential until it lands. Failures are reported and
    // not fatal: a box that cannot push its own repo yet is recoverable, a box that will not start
    // is not.
    starting.reached(name, StartStep::Credentials);
    // The route the launcher is about to be given, first, so the tokens placed for it are the kind
    // that work on it (SKEIN-2024): placeholders only for a box about to run behind the broker. A
    // box whose session is kept keeps the route its launcher left.
    let home = crate::config::skein_home();
    let expected_broker = match has_session {
        true => None,
        false => {
            let spec = super::spec::gh_broker(name);
            if let Err(why) = crate::ghbroker::expect_route(&home, name.as_str(), &spec) {
                eprintln!("skein: {name}: could not record its GitHub route ({why})");
            }
            Some(crate::ghbroker::routed(&home, name.as_str()))
        }
    };
    for problem in tokens_placed(name) {
        eprintln!("{}", no_write_token_yet(name, &problem));
    }

    // Before the session, for the reason the token is: the keeper reads `$SKEIN_STATE/rules.jsonl`
    // when its first session starts, and a box made after a repo-wide rule, or one for every box,
    // was set has none of them there until something copies them in (SKEIN-1645). Not fatal: a box
    // missing a rule is still worth starting, and a read of its rules catches it up again — but only a read
    // somebody makes, the box's Rules tab, so the sentence names it.
    if let Err(why) = crate::box_rules::catch_up(name) {
        eprintln!("{}", rules_not_caught_up(name, &why));
    }

    starting.reached(name, StartStep::Launch);
    let mut launched: Option<String> = None;
    let mut born: Option<BornAs> = None;
    let mut started_by_another: Option<PlaceRecord> = None;
    if has_session {
        eprintln!("skein: {name} already has a live session; keeping it");
    } else {
        forget_turn_state(name);
        // Two minutes' budget, and the same silence problem as the provisioning below: the launcher
        // covers the mounts, makes the cgroup and starts tmux before it reports, so there is nothing
        // to see until it is done.
        eprintln!("skein: starting {name}'s session and its isolation…");
        let spec = BoxSpec::for_box(name, &mut say_on_stderr);
        match fleet.exec(
            &spec.render(name, "skein-shell", agent_command),
            Duration::from_secs(120),
        ) {
            Ok(out) => {
                // Before the anchor is even read: what the start has to say is about the box someone
                // is starting right now, and the next step is a clone-and-provision that takes
                // minutes.
                spec.tell_notice(name, &mut say_on_stderr);
                born = Some(spec.born(name));
                launched = Some(out);
                // The launcher's answer, against what the tokens were placed for: one that could not
                // give the box the broker's key or CA routes it direct, and its placeholders are
                // placed again as tokens now rather than at the next refresh.
                if let Some(expected) = expected_broker {
                    if !crate::ghbroker::settle_route(&home, name.as_str(), expected) {
                        for problem in tokens_placed(name) {
                            eprintln!("{}", no_write_token_yet(name, &problem));
                        }
                    }
                }
            }
            // Another start brought the box up since this one looked. If it is the box this start
            // would have made, that is what was asked for (SKEIN-2059), and the rest goes on as it
            // does over a session that was already there.
            Err(why) if why.contains(super::boxstart::ALREADY_RUNNING) => {
                // On whatever launcher: asked first, since the one below takes only a current box.
                if let Some(before) = before {
                    if matches!(
                        session_reach(&fleet, name, &before.record),
                        Ok(Reach::Current)
                    ) {
                        return Err(before.still_running(name));
                    }
                }
                started_by_another = up_as_a_start_leaves_it(&fleet, name);
                if started_by_another.is_none() {
                    return Err(why);
                }
                eprintln!("skein: {name} was started by another start meanwhile; keeping it");
            }
            Err(why) => return Err(why),
        }
    }

    // Two different questions, and reading the anchor unconditionally answered the wrong one on the
    // adoption branch: there, no launcher ran, so "the launcher reports it" reached nothing and the
    // only file left to read was the box's own — which the box writes.
    let (ns_pid, generation, ns_start) = match (&launched, &started_by_another) {
        (Some(out), _) => {
            let pid = anchor_from_launch(out)?;
            let (generation, start) = stamp_anchor(&sandbox, name, pid)?;
            (pid, generation, start)
        }
        (None, Some(record)) => (record.ns_pid, record.generation.clone(), record.ns_start),
        // A restart whose stop failed, over a session the box's record does not address: the one
        // it could not end.
        (None, None) => adopt_anchor(&sandbox, name).map_err(|why| match before {
            Some(before) if before.stop_failed.is_some() => before.still_running(name),
            _ => why,
        })?,
    };
    if let Some(before) = before.filter(|_| launched.is_none()) {
        if before.is(ns_pid, &generation, ns_start) {
            return Err(before.still_running(name));
        }
    }
    // Empty on the adoption branch, and correctly so: nothing launched, so nothing reported which
    // cover this namespace has, and the copy of `box-session.sh` on disk answers a different
    // question. The record of the start that made the box has that answer, and stands (below).
    let launcher = launched
        .as_deref()
        .map(launcher_from_launch)
        .unwrap_or_default();
    // The launcher's result, read where it left it; empty on the adoption branch for the same
    // reason, since the file there is a previous launch's answer.
    let ceiling = launched
        .as_ref()
        .map(|_| ceiling_said(name))
        .unwrap_or_default();
    // The kit the box last finished provisioning with, until the provision below finishes
    // (SKEIN-1923): a restart keeps its last record's, a first start has none.
    let kit_before = crate::place::shared_record(name).and_then(|r| r.kit);
    // Only for a session this start launched. One it kept, found running or brought up by another
    // start meanwhile, is the box its record names (`adopt_anchor` refuses any other), and that
    // record says which launcher and spec the box was started with, which this start would write as
    // unknown (SKEIN-2061).
    if launched.is_some() {
        record_place(
            name,
            &PlaceRecord {
                sandbox: sandbox.clone(),
                ns_pid,
                home: sandbox_home(&fleet)?,
                tree: format!("{}/tree", box_root(name)),
                sock: box_sock(name),
                generation,
                ns_start,
                launcher,
                ceiling,
                scoped: born.as_ref().map(|_| true),
                exposure: born
                    .as_ref()
                    .map(|b| b.spec.exposure().spelled().to_string()),
                signals: launched.as_ref().and_then(|_| signals_said(name)),
                versions: born.as_ref().map(|b| b.spec.versions.clone()),
                born,
                // Not the kit the provision below runs (SKEIN-1327): that is written only once it has
                // run ([`record_provisioned_kit`], SKEIN-1923).
                kit: kit_before,
                // Threaded from the caller rather than defaulted, because this is the one place in
                // the tree where the answer is *decided* rather than copied: everything else that
                // builds a record is a fixture. The guard at the top of this function is what stops it
                // being decided a second, different way for a name that already has one.
                purpose,
                telemetry: None,
                walls: None,
            },
        )?;
    }

    // The launch spec is how the provisioning script learns the box's runtime, and its branch when
    // it was started on one; an empty branch is a box made on the base, which the kit leaves where
    // the clone put it. The legacy path writes it while building the `sbx create` line; this path had no
    // equivalent. A spec already there is kept.
    starting.reached(name, StartStep::Provision);
    if launch_spec(name).is_none() {
        write_launch_spec_for_agent(name, branch, &agent_for_box(name))?;
    }

    provision_box(name, &repo.store, &mut say_on_stderr, &|words| {
        starting.doing_now(name, words)
    })?;
    record_provisioned_kit(name, ns_pid, ns_start, &mut say_on_stderr);
    starting.reached(name, StartStep::Ready);
    // The rest of this start still needs the placement, for the identity script below.
    let boxed = place_of(name).ok_or_else(|| {
        format!("box {name} was not placed, so this start stopped: it needs starting again")
    })?;

    // Every start, not just a migration's. `migrate_box` used to be the only caller, and its call
    // sits *after* `start_box` — so a migration that failed here left the conversation under the old
    // sandbox's slug with nothing that would ever move it, and the retry (`skein start`, because the
    // placement already exists and `migrate` now refuses the box) started the agent on an empty
    // transcript. Measured on lattice-feat-design-codex-claude: the work restored, the conversation
    // did not. It is idempotent — a box that already has a conversation at its own slug keeps it —
    // so the honest place for it is wherever a box comes up, not on one path through that.

    // Same reasoning, same moment: a private HOME starts with no committer, and the box finds out
    // when it tries to commit rather than when it was built.
    let (who, email) = box_identity(name);
    let unread = crate::gitgate::box_identity_unread(name);
    let no_committer = match unread && (who.is_empty() || email.is_empty()) {
        true => Some(format!(
            "note: skein cannot read your GitHub identities, so {name} commits as whoever its last \
             start set, and as nobody if this is its first. Restart it once they can be read"
        )),
        false => no_committer_note(name, &who, &email),
    };
    let script = identity_script(&who, &email);
    if !script.is_empty() {
        if let Err(e) = boxed.exec(&script, Duration::from_secs(30)) {
            eprintln!("{}", identity_not_set(name, &e));
        }
    }

    match realign_transcript(name) {
        Ok(0) => {}
        Ok(n) => eprintln!("skein: pointed {n} transcript file(s) at {name}'s working directory"),
        Err(e) => eprintln!("{}", conversation_not_found(name, &e)),
    }

    // A box that started without a ceiling started *successfully*, so nothing else would ever say
    // so — and it is the one condition under which one box's runaway build can kill the others.
    // Handed back rather than printed (SKEIN-1937): through the server, a start's stderr is the
    // server's log, which the person who restarted the box never reads.
    Ok(for_the_person(name)
        .into_iter()
        .chain(no_committer)
        .collect())
}

/// Place a box's tokens as it starts, answering what the start says about them: a repository nobody
/// has chosen an identity for is said once, however many of its boxes start.
fn tokens_placed(name: &Name) -> Vec<String> {
    crate::gitgate::unchosen_said_once(name, crate::gitgate::refresh_tokens(name))
}

/// The note for a box whose repository is set to no identity and whose fleet has no committer to
/// stand in (SKEIN-2031): the box is up, and only its commits want a name. Said once for each box
/// while this process runs, and again only if it had a committer in between. `None` for every other
/// box.
fn no_committer_note(name: &Name, who: &str, email: &str) -> Option<String> {
    static SAID: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let lacks = who.trim().is_empty() || email.trim().is_empty();
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !lacks || !crate::gitgate::box_identity_declined(name) {
        said.remove(name.as_str());
        return None;
    }
    said.insert(name.to_string()).then(|| {
        format!(
            "note: {name} has nobody to commit as: its repo is set to No identity and the fleet \
             has no git committer. Give it one under Commit as, in Settings on its page, or set \
             user.name and user.email in the fleet's global git config"
        )
    })
}

/// What a start that brought `name` up hands its caller to put in front of the person
/// ([`start_box`]'s answer): the uncapped warning, when the launcher left the box with no ceiling.
fn for_the_person(name: &Name) -> Vec<String> {
    uncapped_reason(name)
        .map(|why| uncapped_warning(name, &why))
        .into_iter()
        .collect()
}

/// A box whose name matches no registered repository, so it starts with no mount cover
/// (SKEIN-752). The way here is a repository removed while a box of it still exists; the cover
/// comes back when the repo is registered again and the box restarted, and stopping it closes the
/// exposure meanwhile while keeping its checkout.
fn uncovered_box(name: &str) -> String {
    format!(
        "{name} matches no repository skein knows, so it cannot be told which mounts are \
         its own — it comes up with no mount cover over the host's, so every other repo's store \
         and work tree, and whatever this fleet's state sits on, are readable from it. Its own \
         checkout and the other boxes' are still separate. Register its repository again, with \
         Add a repo in the cockpit, under the id the box's name starts with, and then Restart on \
         its page restarts the whole box and covers it; Stop, in Settings on its page, meanwhile \
         keeps its checkout."
    )
}

/// A host mount whose path holds a newline, which the manifest cannot carry (SKEIN-752). There is
/// no setting that passes it: the step is a path without one.
fn unmountable_path(mount: &str) -> String {
    format!(
        "{mount:?} has a newline in it, so boxes cannot be told about it — it stays covered, \
         and a box of that repo will not see it. Move it to a path without a newline, register \
         it there, and restart that repo's boxes, which are given their mounts as they start; \
         skein cannot pass this one to a box."
    )
}

/// A start whose mirror fetch failed and went on from what the mirror had (SKEIN-752). The box's
/// `origin` is the repo itself, not the mirror ([`clone_script`] and the origin repair point it
/// there), so a pull inside the box is the catch-up, and the next start fetches the mirror again.
/// **The mirror's refresh, run beside the fleet step rather than after it** (SKEIN-407).
///
/// What the remote has *now*, not what it had when this mirror was last touched. Best-effort: a
/// box created while the network is down is still worth creating, from a mirror that is a day
/// old, and the alternative is a fleet that cannot start a box because GitHub is unreachable. A
/// repo that lives only on this machine is refreshed from its master copy, which is all the
/// upstream it has: one that is gone stops the start, with the reason, since a box made without it
/// would have an `origin` that is not there. And guarded again, before the launcher binds its
/// `config` read-only into the box (`repos::guard_master_copy`, SKEIN-1674) — on this thread and
/// before the fetch, the order it always had, with its refusal handed back at the mirror step.
///
/// [`start_box_inner`] used to run this after `ensure_fleet_steps`, so a start paid for both in
/// sequence though they share nothing: the fetch is a host-side `git` into the volume, the fleet
/// step is crossings into the sandbox. Begun before the fleet step, a start now costs the longer
/// of the two.
///
/// The thread writes nothing to the start record. The fleet step's `now` is still only what
/// `ensure_fleet_steps` says, and the mirror step names the wait when there is one.
///
/// A start that fails before the mirror step drops this unjoined, and the fetch finishes on its
/// own: it is the same `git fetch` a later start would run, into the same mirror, and making a
/// failed start wait for it to say why it failed would cost the person for nothing.
enum MirrorRefresh {
    Running(std::thread::JoinHandle<Result<(), Unrefreshed>>),
    /// No thread could be made. That is not a reason to refuse a start: the refresh then runs at
    /// the mirror step, as it did before it was a thread.
    /// Boxed, since a `Repo` is many times the size of a thread handle.
    Deferred(Box<Repo>, fn(&Repo) -> Result<(), String>),
}

/// Why a refresh did not happen: one that stops the start, and one that is said and survived.
enum Unrefreshed {
    Refused(String),
    Stale(String),
}

impl MirrorRefresh {
    /// Start refreshing `repo`'s mirror with `fetch` on a thread of its own. `fetch` is
    /// `repos::fetch_mirror` in production, a parameter so a test can make it slow.
    fn begin(repo: &Repo, fetch: fn(&Repo) -> Result<(), String>) -> MirrorRefresh {
        let owned = repo.clone();
        match std::thread::Builder::new()
            .name("mirror-refresh".into())
            .spawn(move || refresh_mirror(&owned, fetch))
        {
            Ok(handle) => MirrorRefresh::Running(handle),
            Err(_) => MirrorRefresh::Deferred(Box::new(repo.clone()), fetch),
        }
    }

    /// Wait for the refresh to end. `Err` only for a refusal that stops the start; a fetch that
    /// failed is said, and the start goes on from what the mirror last fetched.
    fn wait(self, name: &str, starting: &Starting) -> Result<(), String> {
        let outcome = match self {
            MirrorRefresh::Running(handle) => {
                if !handle.is_finished() {
                    starting.doing_now(name, "waiting for the mirror refresh begun with the start");
                }
                handle
                    .join()
                    .unwrap_or_else(|_| Err(Unrefreshed::Stale("the refresh panicked".into())))
            }
            MirrorRefresh::Deferred(repo, fetch) => refresh_mirror(&repo, fetch),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(Unrefreshed::Refused(why)) => Err(why),
            Err(Unrefreshed::Stale(why)) => {
                eprintln!("{}", mirror_not_refreshed(name, &why));
                Ok(())
            }
        }
    }
}

/// The work [`MirrorRefresh`] runs: the master copy's guard, then the fetch, in that order.
fn refresh_mirror(repo: &Repo, fetch: fn(&Repo) -> Result<(), String>) -> Result<(), Unrefreshed> {
    if repo.machine_only {
        crate::repos::master_copy(repo)
            .and_then(|at| crate::repos::guard_master_copy(&at))
            .map_err(Unrefreshed::Refused)?;
    }
    fetch(repo).map_err(Unrefreshed::Stale)
}

/// **Wait for the mirror's refresh, and only then read the base branch off it** (SKEIN-407).
///
/// One function so the order is not two lines a later edit can swap: [`base_branch`] asks the
/// mirror for the remote's default and for the configured base, and asked while the refresh is
/// still writing it, it answers from before the fetch — a configured base made since the last
/// start reads as absent, and the box is cloned onto the remote's default instead, silently. The
/// clone after it reads the same mirror, which this has also waited for.
///
/// `None` when `cloning` is false: a box keeping its checkout clones nothing and has no use for a
/// base, and asking would only repeat what the clone source says about a missing mirror.
fn base_after_refresh(
    refresh: MirrorRefresh,
    name: &str,
    repo: &Repo,
    starting: &Starting,
    cloning: bool,
) -> Result<Option<String>, String> {
    refresh.wait(name, starting)?;
    Ok(cloning.then(|| base_branch(repo)))
}

fn mirror_not_refreshed(name: &str, why: &str) -> String {
    format!(
        "skein: {name} is cloning from a mirror that could not be refreshed: {why}. It starts from \
         what the mirror last fetched; its `origin` is the repository itself wherever there is one, \
         so `git pull` in the box catches it up once that answers."
    )
}

/// A box started without its write token (SKEIN-752). The server's twenty-minute tick places
/// tokens in every box (`refresh_every_box`), so this clears by itself once `problem` is put
/// right; `problem` carries its own step where there is one.
fn no_write_token_yet(name: &str, problem: &str) -> String {
    format!(
        "skein: {name} has no write token yet — {problem}. skein tries again every 20 minutes, so \
         once that is put right the box is given one without a restart."
    )
}

/// A box whose git identity could not be set (SKEIN-752). Every start sets it, so a restart is the
/// retry; the box's own `git config` is the way round it from inside.
fn identity_not_set(name: &str, e: &str) -> String {
    format!(
        "skein: could not set {name}'s git identity ({e}); its first commit will ask who you are. \
         `skein restart {name}` sets it again, or `git config user.name` and `git config \
         user.email` in the box set it by hand."
    )
}

/// A box whose earlier conversation could not be pointed at its working directory (SKEIN-752).
/// [`realign_transcript`] runs at every start and keeps a conversation already in place, so a
/// restart is the retry once what it names is put right.
fn conversation_not_found(name: &str, e: &str) -> String {
    format!(
        "skein: {name} came up, but its conversation could not be located ({e}), so its agent may \
         start without it. `skein restart {name}` looks again once what is in brackets is put \
         right."
    )
}

/// What a box started without a ceiling is told (SKEIN-752), by the launcher's reason for it. The
/// two kinds are `docs/architecture.md`'s: *no-limit-computed* is skein's own memory plan giving
/// the box nothing, which a restart puts right; the other two are the sandbox declining to give
/// the box a cgroup, which no setting of skein's changes — so that one says so, rather than offer
/// a step that would not work (SKEIN-759), and names where it stays visible.
fn uncapped_warning(name: &str, why: &str) -> String {
    let next = if why.contains("no-limit-computed") {
        format!(
            "skein's memory plan gave it none: `skein restart {name}` puts it under the current \
             one"
        )
    } else if why.contains("no-cgroup-root") {
        // The launcher was not told where the cgroup tree is (SKEIN-1842), which is skein's call
        // site and not the sandbox, so a start that names it is the fix.
        format!(
            "skein started it without naming the cgroup tree: `skein restart {name}` starts it \
             with one"
        )
    } else if why.contains("limit-not-written") {
        format!(
            "Its cgroup is there and the ceiling could not be written on it: `skein restart \
             {name}` tries again"
        )
    } else {
        "This sandbox will not give a box a cgroup of its own, and no setting of skein's \
                  changes that. The ceilings on the fleet as a whole still hold, and `skein \
                  doctor` names this box until a start writes it a ceiling"
            .to_string()
    };
    format!(
        "skein: {name} is running WITHOUT a memory ceiling ({why}); a runaway build in it can \
         take down every other box in the fleet. {next}."
    )
}

/// What a relaunch says when it could not refresh the launcher first (SKEIN-752). A start of the
/// box ([`start_box`], which `skein restart` is) refreshes the whole fleet before it launches
/// anything and stops, saying why, when it cannot — so it is both the retry and the diagnosis.
/// Put the box's directory in its own disk project where its volume keeps projects
/// (`quota::adopt_box`), making the directory first if the box has none yet. `Some` with a sentence
/// when the volume keeps projects and this box could not be put in one: it is then measured by
/// walking it, as on a volume without them, and nothing else changes. A directory that cannot be
/// made is not this function's to report: the clone that follows fails on it, and says so.
fn adopt_disk(name: &Name) -> Option<String> {
    let root = std::path::PathBuf::from(box_root(name));
    std::fs::create_dir_all(&root).ok()?;
    match super::quota::adopt_box(&root) {
        super::quota::Adopted::Walked(why) => Some(why),
        super::quota::Adopted::Quota { .. } | super::quota::Adopted::Unsupported => None,
    }
}

fn launcher_not_refreshed(sandbox: &str, name: &str, e: &str) -> String {
    format!(
        "could not refresh the launcher in {sandbox} ({e}); {name} starts with whichever \
         copy is already there, so its page offers to restart the whole box: that restart \
         refreshes the launcher first, and stops saying why if it still cannot."
    )
}

/// What a start says when it could not copy its repo's standing rules into the box (SKEIN-1823,
/// under SKEIN-752). The copy is [`crate::box_rules::catch_up`], and two things make it again: a
/// read of the box's rules, which the cockpit makes when its Rules tab is opened, and the next
/// start. Nothing makes it on a tick, so the sentence names both.
fn rules_not_caught_up(name: &str, why: &str) -> String {
    format!(
        "skein: {name} starts without the standing rules you set for its repo or for every box \
         ({why}). Opening its Rules tab in the cockpit copies them in, and so does `skein restart \
         {name}`; until then its agent works without them."
    )
}

/// Why this box cannot be attached to at all, when that is knowable. `None` ⇒ go ahead and try.
///
/// A box with no placement used to be assumed legacy — one that owns a sandbox named after itself,
/// whose lifecycle sbx manages. That is one of two possibilities. The other is a box whose start
/// **failed**, which has no placement for the same reason it has no checkout: it was never created.
///
/// Treating the second as the first is what produced the loop: the terminal addressed it as its own
/// sandbox, sbx answered `no sandbox named …`, the browser reconnected, and the real error from
/// `skein start` — printed once, at the top — scrolled away behind an endless repeat of a message
/// about a sandbox that was never meant to exist. Worse, sbx's advice there is `sbx create AGENT
/// WORKSPACE`, which builds exactly the per-box VM the fleet exists to replace.
pub fn absent_box_reason(name: &str) -> Option<String> {
    if shared_record(name).is_some() {
        return None;
    }
    // Only speak when sbx has answered at least once. `None` is "cannot tell", and refusing a
    // terminal on that would be worse than letting sbx speak for itself.
    //
    // Note what this does *not* guarantee: [`crate::util::Gate`] serves the last good snapshot while sbx is
    // failing, so this can be reading a stale list. Safe in the direction that matters — a box created
    // since the snapshot has a placement record, which is checked first.
    // **In-fleet there is no second register to consult, and `None` was the wrong answer.**
    // The `sbx ls` listing returned `None` in here by design, `?` turned that into "cannot tell",
    // and the caller reads that as "go ahead and try" — so a box whose start FAILED got no refusal at all
    // and its terminal reconnected for ever behind the real error. That is the exact case this
    // function was written for.
    //
    // A placement record is the whole of what skein knows in-fleet, and it was checked above. The
    // foreign-sandbox arm below cannot be decided here (it is a question about the host's machine),
    // so it is not guessed at — the answer is the one that is true either way, with the start
    // failure attached.
    // **A placement record is the whole of what skein knows, and it was checked above.**
    //
    // There used to be a second register and a third answer. `sbx ls` could report a sandbox skein
    // did not place — somebody's own `sbx` box, or one made by a skein old enough to give every box
    // its own VM — and the refusal for those named them as foreign and said how to reach one
    // anyway (`sbx exec -it <name> bash -l`). That question is about the HOST's machine, which
    // nothing in here can see (SKEIN-576), so the arm is gone rather than guessed at, and a foreign
    // sandbox now reads as absent. It is a sentence a person could see, and they no longer see it:
    // a sandbox they made themselves reads as "does not exist", and reaching it is
    // `sbx exec -it <name> bash -l` on the host, typed rather than offered.
    //
    // **No `sbx create` warning any more** (SKEIN-1919). It answered sbx's own advice, which a person
    // saw when this terminal ran `sbx exec` on a name sbx did not know. Nothing reaches sbx on this
    // path now: this refusal comes first, and in the fleet there is no hop to the host's `sbx` at
    // all (SKEIN-576). A warning about a suggestion nobody was shown was a fourth line to read past.
    Some(format!(
        "box {name} does not exist: skein has no placement for it.\r\n\
         {}\r\n\
         Starting it again is what would place it.\r\n",
        absent_start_line(name)
    ))
}

/// What [`absent_box_reason`] says about the last start of a box with no placement.
///
/// **Never a failure from a start that placed the box** (SKEIN-1919). A start that stopped at
/// [`StartStep::Provision`] or later had written the box's placement first, and that failure's
/// reason says so: "{name} IS running — its session and namespace came up". With no placement now,
/// the box was removed after that start, and quoting its reason under "does not exist" told a person
/// both that the box is absent and that it is running, in one block. The step is the evidence, not
/// the words: it is what the start recorded about how far it got.
fn absent_start_line(name: &str) -> String {
    match last_start_failure(name) {
        Some(_) if last_failed_step(name).is_some_and(|step| step >= StartStep::Provision) => {
            format!(
                "Its last start brought it up and failed after, and {name} has been removed since: \
                 that start's failure no longer describes it."
            )
        }
        Some(why) => format!("Its last start failed: {why}"),
        None => "There is no record of a start having been attempted.".to_string(),
    }
}

/// Make sure a placed box has a live session, restarting it from its own tree if not.
///
/// The box is its **tree**; the session is disposable. A fleet box's tmux server does not survive
/// the sandbox stopping — measured: `skein start` brought a box up at 14:12 with a live server, and
/// after the sandbox cycled the checkout, the private HOME and the cgroup ceiling were all intact
/// while the server was gone. Without this, every such box is unreachable until someone re-runs
/// `skein start`, and what they see first is `nsenter: cannot open /proc/<pid>/ns/user` — an error
/// about a namespace, for a box that simply needs starting again.
///
/// A no-op for a box with a live session, and for a box that isn't placed (its sandbox is its box,
/// and sbx starts that itself). A placed box with neither a session nor a checkout is started, which
/// clones the checkout again, and says so first ([`start_without_checkout`]). It does provision: the
/// launch is a new start, and [`provision_box`] says why a start without its kit is a box without
/// its settings.
///
/// Everything it says to a person on the way — the start's notice (`BoxSpec::notice`), and its own
/// sentences about the relaunch — goes to this process's stderr, which is right for `skein
/// attach`: its stderr is the screen of whoever typed it. The cockpit's terminal is not that, and
/// calls [`ensure_box_session_telling`] instead.
pub fn ensure_box_session(name: &Name) -> Result<(), String> {
    ensure_box_session_telling(name, &mut say_on_stderr)
}

/// How the commands a person types say a sentence meant for them: on their own stderr, after
/// `skein: `. The sink [`ensure_box_session`], [`session_script`] and `start_box` hand to the
/// functions that take a `tell`.
pub(super) fn say_on_stderr(said: &str) {
    eprintln!("skein: {said}");
}

/// [`ensure_box_session`], handing everything it says to a person to `tell` rather than printing
/// it: the launcher's notices (SKEIN-862), and the relaunch's own sentences — that the box had no
/// live session, that an orphaned one was ended, that its launcher could not be refreshed, its
/// mount cover, its provisioning (SKEIN-1837). Each is one line without the `skein: ` prefix,
/// which the sink adds.
///
/// The cockpit's terminal handler runs the relaunch inside `skein-server`, whose stderr nobody
/// reads, so a box that came back UNCOVERED or as the developer box said so to no one when its
/// terminal was opened. The banners are the launcher's (`box-session.sh`, SKEIN-846); this is only
/// where they are delivered, and the handler writes them into the terminal's own socket.
///
/// A sink rather than a returned list, because a relaunch can fail after the launcher has spoken
/// (stamping the anchor, recording the placement, provisioning): the notices are told as they are
/// read, so an `Err` does not swallow them.
pub fn ensure_box_session_telling(name: &Name, tell: &mut dyn FnMut(&str)) -> Result<(), String> {
    // From the read of the box's record to the end (SKEIN-2008). The cockpit opens a box's Agent and
    // Shell terminals as two sockets, and each runs this; side by side, the second read the record
    // before the first had re-recorded the box it had just launched, and ended that box as an
    // orphan. A second caller waits, and then finds the box up and addressed by the record the
    // first wrote. So does one that finds the whole box being restarted (SKEIN-2059): it had read
    // the restart's stop as a box to start.
    let _one = hold_start_unless_deleted(name, tell)?;
    let may_start = || crate::fence::ensure_may_start(&skein_home());
    let Some(record) = shared_record(name) else {
        return Ok(()); // not skein's to start — see `absent_box_reason`
    };
    let fleet = sandbox_itself(&record.sandbox);
    // "Alive" is the socket's answer, not the record's. For a record from an earlier boot the
    // sweep deliberately falls back to asking the socket (see `place::local_liveness`) — and a
    // session tmux answers for is exactly what a half-failed restart leaves behind: launched, then the
    // stamp never rewritten. Believing it here is how a box stays unreachable *forever*: every
    // attach finds it "alive", skips the relaunch, and then refuses at the crossing on the stale
    // stamp — seen live on lattice-feat-design-codex-claude, 2026-08-24. So a live session only
    // counts once the record still addresses it.
    let mut progress = None;
    let alive = fleet_liveness()
        .get(name.as_str())
        .copied()
        .unwrap_or(false)
        || {
            let p = box_progress(&fleet, name)?;
            progress = Some(p);
            p.1 // raced with someone else's restart, or the sweep was stale
        };
    if alive {
        // **Asked of the record as it is now, not as it was read above** (SKEIN-2008). Another
        // caller can relaunch this box between that read and this one: two terminals opened
        // together, or a terminal and `skein attach`. Its launch makes the session answer before
        // it records the new anchor, so the record read above names the old, dead anchor of a box
        // that is now up, and judging by it called that box an orphan and ended it seconds after
        // it started. The record as it now stands names the anchor it was started with.
        let record = shared_record(name).unwrap_or_else(|| record.clone());
        match session_reach(&fleet, name, &record)? {
            Reach::Current => return Ok(()),
            // Cannot prove whose the session is, and a working box placed before stamps existed
            // reads exactly like this — so never end it on a guess. The crossing's own refusal
            // names the fix ([`crate::place::stop_and_reopen`]) without killing anything.
            Reach::Unprovable => return Ok(()),
            Reach::Orphan(why) => {
                // Before it is ended: on a fenced fleet nothing would be started in its place.
                may_start()?;
                // tmux answers for it, but no crossing can enter it, so it is not the box — it is
                // what a half-failed restart left running. End it and start over; the tree, the
                // private HOME and the ceiling survive either way.
                tell(&format!(
                    "{name} has a session nothing can enter — {why} — so it is being ended and \
                     {name} started again"
                ));
                // Settled however the stop ends: a stop that timed out may still have ended the
                // server, and a bare invalidate after the `?` was skipped on exactly that path.
                performing(crate::operation::BoxLifecycle::Stop, || {
                    end_session(&fleet, name, &record)
                })?;
                say_stopped(name, crate::reports::StopReason::Orphan);
                progress = None; // the stop just changed both of its answers
            }
        }
    }
    let (has_tree, has_session) = match progress {
        Some(p) => p,
        None => box_progress(&fleet, name)?,
    };
    if has_session {
        return Ok(()); // raced with someone else's restart between the checks above
    }
    // From here on this starts the box, so what refuses `start_box` on a fenced fleet refuses this
    // (SKEIN-2073): work done after a move's backup was written is not in it. A box that is up was
    // answered above, and opens whatever the fence says.
    may_start()?;
    if !has_tree {
        return start_without_checkout(name, &record, tell);
    }
    // The launcher first, and this is not belt-and-braces. A sandbox keeps whichever copy of
    // `box-session.sh` was installed when it was last provisioned, so a fleet that predates the
    // running skein starts its boxes with an older launcher — and the failure is total rather than
    // partial, because a launcher that cannot parse what this skein passes it exits before tmux and
    // leaves the anchor pid naming a process from the last boot. What anyone sees then is
    // `nsenter: cannot open /proc/<pid>/ns/user` on every reconnect, forever, since nothing on this
    // path ever replaced the copy that could not start. [`heal_fleet`] does this at server start
    // too; here it also covers a sandbox that was asleep then and is being woken now.
    // The same wall `start_box` puts up, on the path that does not go through it. This is where a
    // box whose repository was removed since it started comes back — an attach, a heal, a sandbox
    // that cycled — and re-launching it here would rebuild the uncovered namespace without anybody
    // having asked for one.
    refuse_if_uncovered(name)?;
    // And an archived repo's box stays stopped however it is reached (SKEIN-1657).
    if let Some(repo) = repo_for_box(name) {
        crate::repos::refuse_if_archived(&repo.id, name)?;
    }
    if let Err(e) = install_launcher(&record.sandbox) {
        tell(&launcher_not_refreshed(&record.sandbox, name, &e));
    }
    // Before the session, while nothing in the box writes: a box made before its volume kept
    // projects, or moved to a new volume, is put in its own project here (SKEIN-1521).
    if let Some(why) = adopt_disk(name) {
        tell(&why);
    }
    // As `start_box` does before its launch: the session these describe is gone.
    forget_turn_state(name);
    // From the launch to the record, settled however it ends (SKEIN-1893). The sweep becomes wrong
    // in the other direction the moment the launcher runs: a stale "dead" answer would send the
    // very next caller through this again, and a step after the launch that fails — the anchor
    // unread, the stamp refused, the record unwritten — leaves a new server the sweep has not
    // seen. A bare invalidate after the record was skipped on every one of those `?`s.
    let (ns_pid, ns_start) = performing(
        crate::operation::BoxLifecycle::Relaunch,
        || -> Result<(u32, u64), String> {
            let spec = BoxSpec::for_box(name, tell);
            let out = fleet.exec(
                &spec.render(name, "skein-shell", "exec bash -l"),
                Duration::from_secs(120),
            )?;
            spec.tell_notice(name, tell);
            // The anchor is a new process, so the old record addresses nothing. Re-record before
            // anyone tries to enter the namespace — that is the whole point of doing this here.
            let ns_pid = anchor_from_launch(&out)?;
            let (generation, ns_start) = stamp_anchor(&record.sandbox, name, ns_pid)?;
            record_place(
                name,
                &PlaceRecord {
                    ns_pid,
                    generation,
                    ns_start,
                    // A new namespace, made by the launcher `install_launcher` just refreshed above —
                    // so the record's old cover is as dead as its old pid, and carrying it over would
                    // leave a just-restarted box still asking to be restarted.
                    launcher: launcher_from_launch(&out),
                    ceiling: ceiling_said(name),
                    scoped: Some(true),
                    exposure: Some(spec.exposure().spelled().to_string()),
                    signals: signals_said(name),
                    versions: Some(spec.versions.clone()),
                    born: Some(spec.born(name)),
                    // Kept only for a box started before `born` was.
                    telemetry: None,
                    walls: None,
                    // The kit it last finished provisioning with, until the provision below
                    // finishes (SKEIN-1923); a box with no repository is not provisioned, so it
                    // keeps that one (SKEIN-1327).
                    ..record.clone()
                },
            )
            .map(|()| (ns_pid, ns_start))
        },
    )?;
    // What was observed is that the tmux server was gone, not *why*. A cycled sandbox is the common
    // cause and the one this exists for, but it is not the only one — a killed server or an OOM'd
    // box reach here identically — and asserting it sends anyone debugging to look for a restart
    // that never happened. The tree, the private HOME and the ceiling are all intact either way.
    // Up, and recorded: any failed start before this is answered (SKEIN-1916). Here rather than
    // after the provision below, which can fail with the box running, and whose failure is not a
    // start's: the old reason is false either way.
    forget_start_failure(name);
    tell(&format!(
        "{name} had no live session, so it was restarted (its work is untouched)"
    ));
    // The launcher above wrote a new start id, and nothing but the kit answers one (SKEIN-1220).
    // A box with no registered repository has no store to provision from — it can only be here
    // because someone allowed it uncovered — so it keeps what its last provisioning wrote, and says
    // so rather than reading as provisioned.
    match repo_for_box(name) {
        // Its steps are not passed on: a relaunch has no start record to put them on, and `tell`
        // is a terminal a person is typing into.
        //
        // **A failure here is kept, as `start_box` keeps one** (SKEIN-1922). Said only to the
        // terminal that set it off, it left a box running with no kit and nothing on its row to say
        // so. Written after the placement above, so `answered_since` believes it; the board reads
        // it on a running box because its step is `Provision`.
        Some(repo) => {
            if let Err(why) = provision_box(name, &repo.store, tell, &|_| {}) {
                remember_start_failure(name, &why);
                remember_failed_step(name, StartStep::Provision);
                return Err(why);
            }
            record_provisioned_kit(name, ns_pid, ns_start, tell);
        }
        None => tell(&format!(
            "{name} belongs to no registered repository, so its kit was not run for this start; \
             it keeps the settings and hooks its last provisioning gave it"
        )),
    }
    Ok(())
}

/// **The one hold on starting a box**, until the answer is dropped (SKEIN-2059): taken by a restart
/// of the whole box for its stop and its start (`sandbox::restart_box`), by a start
/// (`sandbox::bring_box_up`, SKEIN-2063), by a terminal that finds its box down
/// ([`ensure_box_session_telling`]), by a job another machine sent ([`start_visiting_box`]), and by
/// a delete, until the box is forgotten (`sandbox::destroy_box`, SKEIN-2065). Whoever comes second
/// waits, then looks at the box as the first left it. A lock per box, so different boxes do not wait
/// on each other.
///
/// **The lock file outlives its box**: removed, a start waiting on it and a start of a new box of
/// the name would each hold a different file. An empty file nobody holds stops nothing.
///
/// **Across processes**: a lock on a file (`state::locks::box_start`), so `skein attach` in a
/// terminal waits for the cockpit server's restart, and is let go if the process holding it dies.
///
/// **Not reentrant, so it is taken only at those entrances and never by [`start_box`]**, which each
/// of them runs while it holds it.
///
/// A wait of more than a moment is said to `tell`, because the terminal is otherwise blank for the
/// minutes a start can take. A lock that cannot be taken at all is said, and the start goes on
/// without it: a full disk must not be what keeps a person out of a running box.
pub(crate) fn hold_start(
    name: &Name,
    tell: &mut dyn FnMut(&str),
) -> Option<crate::state::locks::Held> {
    let lock = crate::state::locks::box_start(&skein_home(), name);
    let held = match crate::state::locks::take_within(&lock, Duration::from_secs(1)) {
        Ok(None) => {
            tell(&format!(
                "{name} is already being started, restarted or deleted, so this waits for that to \
                 finish"
            ));
            crate::state::locks::take(&lock)
        }
        Ok(Some(held)) => Ok(held),
        Err(why) => Err(why),
    };
    held.inspect_err(|why| {
        tell(&format!(
            "could not check whether {name} is already being started or deleted ({why}), so going on"
        ));
    })
    .ok()
}

/// [`hold_start`] for a start of a box: refused with [`deleted_meanwhile`] when the box was there
/// before the wait and is not after it (SKEIN-2065). A name with no box before the wait is a box to
/// be made, which is the caller's to do.
pub(crate) fn hold_start_unless_deleted(
    name: &Name,
    tell: &mut dyn FnMut(&str),
) -> Result<Option<crate::state::locks::Held>, String> {
    let there = shared_record(name).is_some();
    let held = hold_start(name, tell);
    match there && shared_record(name).is_none() {
        true => Err(deleted_meanwhile(name)),
        false => Ok(held),
    }
}

/// How long a delete waits for whoever has its box: longer than a terminal's look at a box that is
/// up, and far short of a start, which can take its clone and [`PROVISION_BUDGET`].
const DELETE_WAITS: Duration = Duration::from_secs(10);

/// [`hold_start`] for a delete, which is refused after [`DELETE_WAITS`] rather than left waiting
/// for as long as a start takes, with nothing on the page to say why.
///
/// The words say to wait, and not to stop the box: a stop ends what runs in the box, which is
/// nothing until the start launches it, so before that the start goes on and brings the box up. The
/// wait does end, since each of a start's steps has a time limit.
///
/// Every start but a terminal's of a stopped box and a visiting box's has a start record while it
/// runs, and a delete has none; without one the words are true of any of them.
pub(crate) fn hold_to_delete(name: &Name) -> Result<Option<crate::state::locks::Held>, String> {
    let lock = crate::state::locks::box_start(&skein_home(), name);
    match crate::state::locks::take_within(&lock, DELETE_WAITS) {
        Ok(Some(held)) => Ok(Some(held)),
        Ok(None) if start_in_progress(name) => Err(format!(
            "{name} is being started or restarted now, so it was not deleted. Wait for that to \
             finish, then delete it"
        )),
        Ok(None) => Err(format!(
            "{name} is already being started, restarted or deleted, so this did not delete it. Wait \
             for that to finish, then delete it if it is still there"
        )),
        Err(why) => {
            eprintln!(
                "skein: could not check whether {name} is already being started or deleted \
                 ({why}), so going on"
            );
            Ok(None)
        }
    }
}

/// Whether anything of a box `name` is here: its placement, its directory, or the record of a start
/// of it, which is all a box whose first start failed has. The board has a row for each. `true` when
/// skein cannot tell.
pub(crate) fn box_is_here(name: &str) -> bool {
    shared_record(name).is_some()
        || boxes_with_start_records().iter().any(|n| n == name)
        || super::names::name_taken(name) != Ok(false)
}

/// What a start that waited while its box was deleted fails with. It is not a failed start: kept as
/// one, it would put the deleted box back on the board.
pub fn deleted_meanwhile(name: &str) -> String {
    format!("{name} was deleted, so it was not started")
}

/// How long [`up_as_a_start_leaves_it`] waits for whoever started the box to record it: the session
/// answers before its anchor is stamped and written down, which is two commands in the sandbox.
const RECORDED_WITHIN: Duration = Duration::from_secs(10);

/// **The record of a box another start brought up while this one was getting ready**, when the box
/// is what this start would have made: running, addressed by that record, and on the current
/// launcher, with nothing but the kit left for a restart to change (SKEIN-2059). `None` for any
/// other, whose start failed as it says.
fn up_as_a_start_leaves_it(fleet: &Place, name: &Name) -> Option<PlaceRecord> {
    let until = std::time::Instant::now() + RECORDED_WITHIN;
    loop {
        if let Some(record) = shared_record(name) {
            if matches!(session_reach(fleet, name, &record), Ok(Reach::Current)) {
                // The kit is this start's own next step, so an older one on the record is not one.
                let current = why_cover_is_stale(name, &record)
                    .iter()
                    .all(|why| *why == "kit");
                return current.then_some(record);
            }
        }
        if std::time::Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// **A placed box with no checkout and no session is a stopped box, and opening it starts it**
/// (SKEIN-2006). There is nothing of it to relaunch, since the launcher starts a session in a
/// checkout, so this is a whole start, which clones the checkout again on the branch the box was
/// last recorded on, as `skein start` would. It said "a start of it builds one" and refused, and
/// then the attach tried anyway: three sentences that disagreed, and a pane that retried a refusal.
///
/// **It is safe for a record written before skein checked anchors**, which is the record a fleet
/// moved to a new sandbox keeps: no `generation`, no `ns_start`, and no `/boxes/<name>` at all.
/// What the crossing's guard refuses such a record for is entering its `ns_pid`, which may now be
/// any process, another box's included. Nothing here enters it: whether
/// the box has a checkout and a session is asked of the sandbox, and [`start_box`] records the new,
/// stamped anchor before anything crosses into the box. A record whose session still answers never
/// reaches here; [`ensure_box_session_telling`] leaves that one for the guard to refuse.
fn start_without_checkout(
    name: &Name,
    record: &PlaceRecord,
    tell: &mut dyn FnMut(&str),
) -> Result<(), String> {
    refuse_if_uncovered(name)?;
    let repo = repo_for_box(name).ok_or_else(|| {
        format!(
            "box {name} has no checkout in {} and belongs to no registered repository, so there \
             is nothing to start it from. Add a repo registers its repository; opening this tab \
             afterwards starts it",
            record.sandbox
        )
    })?;
    // `repos::branch_of` is `sandbox::start_target`'s answer for a box of a repo: the branch its
    // registry last saw, else its launch spec's, else the repo's base, which is the empty string.
    let branch = crate::repos::branch_of(name).unwrap_or_default();
    let on = match branch.is_empty() {
        true => "its base branch".to_string(),
        false => format!("branch {branch}"),
    };
    tell(&format!(
        "{name} has no checkout in {}, so it is being started from {} on {on}, which clones it \
         again. That can take minutes; its row shows each step",
        record.sandbox, repo.id
    ));
    for warning in start_box(name, &repo, &branch, "exec bash -l", record.purpose)? {
        tell(&warning);
    }
    Ok(())
}

/// The sandbox user's `$HOME`, which is the HOME every command in a box must run with.
///
/// Not a private directory and not empty: `box-session.sh` binds the box's own `home` *over* this
/// path, so entering the namespace with it is what gives the box its private view. Recording an
/// empty string here instead made `Place::wrap` export `HOME=`, and every provisioning step then
/// resolved `$HOME/x` to `/x` — which is how a box tried to symlink `/shared` at the filesystem root
/// and reported "shared home unavailable" and a bare "mkdir: Permission denied".
///
/// Asked of the sandbox rather than assumed to be `/home/agent`: the image chooses the user.
pub(super) fn sandbox_home(fleet: &Place) -> Result<String, String> {
    let home = fleet
        .exec("printf %s \"$HOME\"", Duration::from_secs(20))?
        .trim()
        .to_string();
    if home.is_empty() || !home.starts_with('/') {
        return Err(no_usable_home(&home));
    }
    Ok(home)
}

/// The refusal of a sandbox whose user has no `$HOME` (SKEIN-752). Its HOME is the image's, not
/// skein's, so there is no repair to offer from here and the sentence says so (SKEIN-759: a wrong
/// recovery is worse than none); what it can give is the one-line check, whose answer is the
/// condition [`sandbox_home`] reads.
fn no_usable_home(home: &str) -> String {
    format!(
        "the fleet sandbox reported no usable HOME ({home:?}); every box command would run with \
         HOME unset and write to the filesystem root, so skein stopped here.\n  skein cannot set \
         it: HOME comes from the sandbox's image. `printf %s \"$HOME\"` in the fleet sandbox shows \
         what it answers; once that is an absolute path, do again what this refused."
    )
}

/// How far a previous launch of this box got: does it have a checkout, and is its session alive?
///
/// One round-trip rather than two, and asked of the sandbox rather than inferred from a placement
/// record — after a failed launch the record is exactly what may be missing.
///
/// **It no longer takes a session name**, because [`session_socket_probe`] cannot ask for one and
/// no caller was spending the answer: all three passed `skein-shell`, which is the only session a
/// launcher ever starts on that socket, and what they do with a `false` is run the launcher — which
/// refuses rather than starting a second one. What the name bought was `tmux has-session`, and that
/// is a tmux client on a socket the box can replace (ISO-6).
///
/// `Err` when the socket could not be asked (SKEIN-2095): every caller starts the box on a session
/// that is not alive, and one that may be is not that.
pub(super) fn box_progress(fleet: &Place, name: &Name) -> Result<(bool, bool), String> {
    let out = fleet.exec(&box_progress_script(name), Duration::from_secs(30))?;
    let out = out.trim();
    if out.ends_with('?') {
        return Err(format!(
            "skein could not tell whether {name} is already running, because its session's socket \
             {} could not be asked, so it started nothing. Try again",
            box_sock(name)
        ));
    }
    Ok((out.starts_with('1'), out.ends_with('1')))
}

/// The two questions as one script, so what crosses into the sandbox can be read without one.
fn box_progress_script(name: &Name) -> String {
    format!(
        "tree=0; sess=0; \
         [ -e {tree_q}/.git ] && tree=1; \
         {alive}; case $? in 0) sess=1 ;; {nothing}) ;; *) sess='?' ;; esac; \
         echo \"$tree$sess\"",
        nothing = super::stop::NOTHING_ANSWERS,
        tree_q = sh_quote(&format!("{}/tree", box_root(name))),
        alive = session_socket_probe(&box_sock(name)),
    )
}

/// The kinds of project a box's repo is (`repos::KINDS`): the owner's choice for the repo when
/// there is one ([`crate::repos::Repo::kinds`]), else what the box's own checkout holds, read as it
/// starts the way its Rust toolchain pin is (`versions::wanted_versions`). `None` when neither
/// answers, a box of no registered repo whose checkout cannot be listed.
///
/// The box's checkout and not the repo's mirror: a branch is what the box builds, and a branch that
/// adds a `package.json` is a node project in that box before it is one on the default branch.
pub fn box_kinds(name: &Name) -> Option<Vec<String>> {
    if let Some(chosen) = crate::repos::repo_for_box(name).and_then(|r| r.kinds) {
        return Some(chosen);
    }
    crate::repos::kinds_in_dir(&std::path::Path::new(&box_root(name)).join("tree"))
}

/// The kinds whose download caches the launcher points into the repo's tools area, when there is
/// one: [`box_kinds`], or every kind in `repos::KINDS` when they cannot be told, which is how
/// `boxstart::repo_kinds` reads an unset `SKEIN_BOX_KINDS`. What a clean listing calls moved follows this
/// (`tidy::facts`, SKEIN-1897), so it cannot call a cache moved that the box still uses.
pub fn cache_kinds(name: &Name) -> Vec<String> {
    box_kinds(name).unwrap_or_else(|| {
        crate::repos::KINDS
            .iter()
            .map(|(k, _)| k.to_string())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **A box set to no identity, on a fleet with no committer, is told of once, as a note**
    /// (SKEIN-2031). What would make this fail: it said at every start; said of a box whose fleet
    /// has a committer; or said of one nobody has chosen an identity for, which the Inbox asks
    /// about.
    #[test]
    fn a_box_with_no_identity_and_no_committer_is_noted_once() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            ..Default::default()
        }])
        .unwrap();
        let name = Name::new("web-noted").unwrap();
        assert_eq!(no_committer_note(&name, "", ""), None, "not chosen yet");
        crate::gitgate::set_repo_identity("web", "").unwrap();
        assert_eq!(no_committer_note(&name, "A", "a@example.invalid"), None);
        let said = no_committer_note(&name, "", "").expect("nothing was said");
        assert!(said.starts_with("note: web-noted has nobody"), "{said}");
        assert_eq!(no_committer_note(&name, "", ""), None, "said twice");
    }

    /// **A start hands an uncapped box's warning back to its caller, and nothing for a capped one**
    /// (SKEIN-1937): the launcher's `limits.state`, read from the box's host state directory
    /// (SKEIN-1518, slice 5), is what decides.
    ///
    /// What would make this fail: the warning printed to the start's stderr again rather than
    /// handed back, which through the server is its log and reaches nobody; a capped box given
    /// one; or the file read from anywhere but `box_state`, the one directory a covered box cannot
    /// write, which leaves this one unread and the uncapped box silent.
    #[test]
    fn a_start_hands_an_uncapped_boxs_warning_back_and_nothing_for_a_capped_one() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let name = crate::util::Name::new("web-main").unwrap();
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str());
        std::fs::create_dir_all(&state).unwrap();
        let said = state.join("limits.state");
        std::fs::write(&said, "uncapped no-limit-computed\n").unwrap();
        assert_eq!(
            for_the_person(&name),
            vec![uncapped_warning("web-main", "no-limit-computed")]
        );
        std::fs::write(&said, "capped max=4G\n").unwrap();
        assert_eq!(for_the_person(&name), Vec::<String>::new());
    }

    /// **What the record keeps of a box's ceiling is what the launcher left in its host state, or
    /// nothing** (SKEIN-1518, slice 5): the `SKEIN_LIMITS` line and its parser are gone, and the
    /// file is the one answer.
    ///
    /// What would make this fail: [`ceiling_said`] reading the box's root, which the box writes
    /// (the planted `capped` there is then what it says), or a missing file read as anything but
    /// empty, which a board would show as a known ceiling.
    #[test]
    fn the_ceiling_a_start_records_is_the_one_the_launcher_left_in_host_state() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let name = crate::util::Name::new("web-main").unwrap();
        let root = std::path::PathBuf::from(box_root(&name));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("limits.state"), "capped max=64G\n").unwrap();
        assert_eq!(
            ceiling_said(&name),
            "",
            "a box with nothing in its host state was read as having said something"
        );
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str());
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("limits.state"),
            "uncapped could-not-join-cgroup\n",
        )
        .unwrap();
        assert_eq!(ceiling_said(&name), "uncapped could-not-join-cgroup");
    }

    /// **What a start says when it goes on without something says what to do next, or that
    /// there is nothing skein can do, in full** (SKEIN-752). A box with no ceiling because skein's
    /// plan gave it none is told to restart; one the sandbox gave no cgroup is told no setting
    /// changes that, and where it stays visible — not a restart, which would not help
    /// (SKEIN-759). A relaunch that kept an old launcher names the restart that refreshes it, and a
    /// sandbox with no HOME says skein cannot set one and how to see what it answers.
    ///
    /// What would make it fail: any of the four going back to the bare cause, or the two uncapped
    /// kinds being given one another's step.
    #[test]
    fn a_start_that_goes_on_without_something_says_what_to_do_next() {
        assert_eq!(
            uncapped_warning("web-main", "no-limit-computed"),
            "skein: web-main is running WITHOUT a memory ceiling (no-limit-computed); a runaway \
             build in it can take down every other box in the fleet. skein's memory plan gave it \
             none: `skein restart web-main` puts it under the current one."
        );
        assert_eq!(
            uncapped_warning("web-main", "limit-not-written"),
            "skein: web-main is running WITHOUT a memory ceiling (limit-not-written); a runaway \
             build in it can take down every other box in the fleet. Its cgroup is there and the \
             ceiling could not be written on it: `skein restart web-main` tries again."
        );
        for why in ["no-cgroup-delegation", "could-not-join-cgroup"] {
            assert_eq!(
                uncapped_warning("web-main", why),
                format!(
                    "skein: web-main is running WITHOUT a memory ceiling ({why}); a runaway build \
                     in it can take down every other box in the fleet. This sandbox will not give \
                     a box a cgroup of its own, and no setting of skein's changes that. The \
                     ceilings on the fleet as a whole still hold, and `skein doctor` names this \
                     box until a start writes it a ceiling."
                )
            );
        }
        assert_eq!(
            launcher_not_refreshed("skein-fleet", "web-main", "timed out"),
            "could not refresh the launcher in skein-fleet (timed out); web-main starts \
             with whichever copy is already there, so its page offers to restart the whole box: \
             that restart refreshes the launcher first, and stops saying why if it still cannot."
        );
        assert_eq!(
            no_usable_home(""),
            "the fleet sandbox reported no usable HOME (\"\"); every box command would run with \
             HOME unset and write to the filesystem root, so skein stopped here.\n  skein cannot \
             set it: HOME comes from the sandbox's image. `printf %s \"$HOME\"` in the fleet \
             sandbox shows what it answers; once that is an absolute path, do again what this \
             refused."
        );
    }

    /// **A start that could not copy the repo's rules names the two things that copy them**
    /// (SKEIN-1823): the box's Rules tab, whose read is `box_rules::catch_up`, and a restart.
    ///
    /// What would make it fail: the sentence going back to the bare cause, or losing either step.
    #[test]
    fn a_start_without_the_repos_rules_says_what_copies_them_in() {
        assert_eq!(
            rules_not_caught_up("web-main", "mkdir /x: denied"),
            "skein: web-main starts without the standing rules you set for its repo or for every \
             box (mkdir /x: denied). Opening its Rules tab in the cockpit copies them in, and so \
             does `skein restart web-main`; until then its agent works without them."
        );
    }

    /// Every way of failing to match means the box is GONE, and says which way.
    ///
    /// **A restart is not a collision, and a repurpose is** — the guard, asserted in BOTH
    /// directions because only one of them is the interesting half.
    ///
    /// `start_box_inner` adopts whatever it finds, which is how a restart keeps its checkout and
    /// how a box survives a sandbox rebuild. So a guard here is one step away from breaking every
    /// restart in the fleet, and a test that only checked the refusal would not notice: it would
    /// pass just as happily if `refuse_a_repurpose` refused everything.
    ///
    /// Sabotage for the first: drop the `held.purpose == purpose` early return, and the restart
    /// below is refused. For the second: drop the comparison the other way, and the repurpose is
    /// waved through.
    #[test]
    fn a_box_is_restarted_but_never_repurposed() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);

        // Nothing placed under this name yet: neither purpose is a collision, because there is no
        // record to disagree with. A guard that refused here would refuse every first start.
        assert!(refuse_a_repurpose("acme-feat-x", crate::place::Purpose::Manual).is_ok());
        assert!(refuse_a_repurpose("acme-feat-x", crate::place::Purpose::Visiting).is_ok());

        crate::place::record_place(
            "acme-feat-x",
            &PlaceRecord {
                purpose: crate::place::Purpose::Manual,
                ..Default::default()
            },
        )
        .expect("the fixture record is written");

        // The restart. Same box, same purpose — and this must stay allowed however clever the
        // guard gets.
        assert!(
            refuse_a_repurpose("acme-feat-x", crate::place::Purpose::Manual).is_ok(),
            "a restart at the same purpose was refused as a collision, which would break every \
             `skein start` on an existing box"
        );

        // The collision. Somebody's box, started as skein's own.
        let said = refuse_a_repurpose("acme-feat-x", crate::place::Purpose::Visiting)
            .expect_err("starting a manual box as a visiting box is a collision");
        assert!(
            said.contains("already a manual box") && said.contains("as a visiting one"),
            "the refusal has to name both purposes or it cannot be acted on: {said}"
        );
        assert!(
            said.contains("Nothing has been changed"),
            "a refusal that does not say the box is untouched reads as a half-done start: {said}"
        );

        crate::place::forget_place("acme-feat-x");
        std::env::remove_var("SKEIN_HOME");
    }

    /// A box that was never created must say so, not be addressed as its own sandbox.
    ///
    /// **Two states now, and they used to be three.** **Placed** (a fleet box, attach normally) and
    /// **absent** (no placement — its start failed). The third was **legacy**: no placement, but a
    /// sandbox of its own that `sbx ls` knew about. Absent was being treated as legacy, so the
    /// terminal ran `sbx exec <name>`, sbx said it had never heard of the sandbox, the browser
    /// reconnected, and the real error scrolled away behind the repeat.
    ///
    /// The legacy arm asked the HOST's machine what sandboxes are on it, and nothing in here can
    /// (SKEIN-576) — so it went, and a foreign sandbox now reads as absent. What that costs a
    /// person is said where `absent_box_reason` builds the refusal.
    ///
    /// **What would make this fail**: returning `None` for a name with no placement. That is the
    /// original defect — the caller reads `None` as "go ahead and try" — and `expect` below names
    /// it.
    #[test]
    fn a_box_that_was_never_created_says_so_instead_of_looping() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);
        std::fs::write(
            crate::state::home::config(&home),
            serde_json::json!({ "fleet_sandbox": "skein-fleet" }).to_string(),
        )
        .unwrap();

        // Absent: no placement record, which is the whole of what skein has to go on.
        let why = absent_box_reason("PROJ-S6").expect("an absent box to be named as absent");
        assert!(why.contains("does not exist"), "{why}");
        assert!(
            why.contains("Starting it again is what would place it."),
            "no way forward: {why}"
        );

        // Placed: a fleet box attaches through its placement.
        record_place(
            "placed-box",
            &crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 42,
                home: "/home/agent".into(),
                tree: "/boxes/placed-box/tree".into(),
                sock: "/boxes/placed-box/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(absent_box_reason("placed-box").is_none());

        std::env::remove_var("SKEIN_HOME");
    }

    /// The reason a box was never created outlives the terminal that was told it.
    ///
    /// Creating a box from the cockpit runs `skein start` in a PTY. When it fails, that terminal
    /// closes with the error in it, the browser reconnects, and the fresh terminal knows only that
    /// there is no box — so it said "its last start failed, and the error came from that run rather
    /// than from this terminal", which is an admission that the answer existed and was discarded.
    /// Reported as: the box will not create, and the message is about a box that does not exist.
    #[test]
    fn the_reason_a_box_never_started_survives_the_terminal_that_was_told_it() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);

        let bare = absent_box_reason("web-main").expect("an unplaced box has a reason");
        assert!(
            bare.contains("no record of a start"),
            "a box nobody tried to start must not claim a failure: {bare}"
        );

        remember_start_failure(
            "web-main",
            "cannot tell whether the fleet sandbox exists: `sbx` is not on this process's PATH",
        );
        let told = absent_box_reason("web-main").expect("still unplaced");
        assert!(
            told.contains("not on this process's PATH"),
            "the reason was recorded and then not said: {told}"
        );

        // Cleared when a start works, because a stale reason explains a failure that is over — and
        // it would be read the next time any box of that name is missing for an unrelated reason.
        forget_start_failure("web-main");
        assert_eq!(last_start_failure("web-main"), None);

        std::env::remove_var("SKEIN_HOME");
    }

    /// **A start record lasts exactly as long as the start**, and is not believed past its process.
    ///
    /// What would make it fail: a record not removed when the start ends (the board reads
    /// `starting` for a box that is up or failed), one believed after the process that wrote it is
    /// gone, by its pid alone or without the boot, or a second start writing over the first's.
    #[test]
    fn a_start_is_in_progress_while_it_runs_and_not_after() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path);

        assert!(!start_in_progress("web-main"));
        let started = Starting::begin("web-main");
        assert!(
            start_in_progress("web-main"),
            "a start under way is not seen"
        );
        assert_eq!(boxes_with_start_records(), vec!["web-main".to_string()]);
        drop(started);
        assert!(
            !start_in_progress("web-main"),
            "the record outlived the start"
        );
        assert!(boxes_with_start_records().is_empty());

        // Left by a start that was killed, and its pid given to another process since: later in this
        // boot, or after a reboot. This process stands for the one that has the pid now.
        use crate::state::starts::Starting as Record;
        let path = starting_path("web-main").unwrap();
        let here = Record::here();
        for other in [
            Record {
                start: here.start.map(|s| s - 1),
                ..here.clone()
            },
            Record {
                boot: Some("an-earlier-boot".into()),
                ..here.clone()
            },
        ] {
            std::fs::write(&path, other.render()).unwrap();
            assert!(
                !start_in_progress("web-main"),
                "another process with the start's pid was taken for the start: {other:?}"
            );
            assert_eq!(
                start_failure_now("web-main").as_deref(),
                Some(START_INTERRUPTED)
            );
        }

        // A second start of a box whose start is running leaves that one's record as it is.
        let first = Starting::begin("web-main");
        first.reached("web-main", StartStep::Clone);
        let second = Starting::begin("web-main");
        second.reached("web-main", StartStep::Fleet);
        drop(second);
        remember_start_failure("web-main", "the checkout is already there");
        assert_eq!(
            start_step_now("web-main").map(|s| s.step).as_deref(),
            Some("clone"),
            "a second start that failed took the running one's record"
        );
    }

    /// **A start says which step it is on, and a failure keeps the step it stopped at**
    /// (SKEIN-1595), from records that agree with the reason beside them.
    ///
    /// What would make this fail: a step not written to the record as it begins; a
    /// refusal with no step inheriting an earlier start's; a killed start that does not say where it
    /// was; removing a running start's record (SKEIN-1627).
    #[test]
    fn a_start_names_its_step_and_a_failure_keeps_the_step_it_stopped_at() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));

        let started = Starting::begin("web-main");
        assert_eq!(
            start_step_now("web-main"),
            None,
            "a step before the first one"
        );
        started.reached("web-main", StartStep::Clone);
        let now = start_step_now("web-main").expect("the step under way is not on the record");
        assert_eq!((now.step.as_str(), now.number, now.of), ("clone", 3, 7));
        assert_eq!(now.what_to_do, None, "a running start is told what to do");
        assert!(
            forget_failed_start("web-main").is_err(),
            "a running start's record was removed as if it had failed"
        );
        assert!(starting_path("web-main").unwrap().exists());

        // What `start_box` does when the start fails here.
        let step = started.step.get().unwrap();
        drop(started);
        remember_start_failure("web-main", "clone: fatal: Remote branch feat/x not found");
        remember_failed_step("web-main", step);
        let failed = failed_start_step("web-main").expect("the failed step was not kept");
        assert_eq!(failed.step, "clone");
        assert!(
            failed
                .what_to_do
                .as_deref()
                .is_some_and(|w| w.contains("branch exists")),
            "{failed:?}"
        );

        // A refusal before any step, as the CLI records one: the old step must not explain it.
        remember_start_failure("web-main", "no registered repo for box web-main");
        assert_eq!(
            failed_start_step("web-main"),
            None,
            "an earlier start's step outlived it"
        );

        // A start killed mid-way, which left only its record: the step it was on.
        forget_start_failure("web-main");
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        std::fs::write(
            starting_path("web-main").unwrap(),
            serde_json::json!({ "pid": pid, "step": "launch" }).to_string(),
        )
        .unwrap();
        assert_eq!(
            failed_start_step("web-main").map(|v| v.step),
            Some("launch".to_string()),
            "a killed start does not say where it was"
        );
        assert_eq!(forget_failed_start("web-main"), Ok(true));
        assert!(boxes_with_start_records().is_empty());
        assert_eq!(forget_failed_start("web-main"), Ok(false));
    }

    /// A recorded reason comes back with its LAST clause, which is the half a person acts on.
    ///
    /// Asserted on the final clause rather than on a length, because a length is what went wrong:
    /// the cap was 400, `sandbox::launch_never_ran`'s not-found arm is 207 characters plus the
    /// server's whole `$PATH`, and what a reconnecting terminal got back ended mid-word with the
    /// cure missing. A number under some bound would have been just as true at 400.
    ///
    /// **The real sentence, not a stand-in.** It is asked of `launch_never_ran` so that a rewording
    /// of it is carried here rather than compared against a copy — and the length that makes this
    /// test worth anything comes from `$PATH`, which is asserted rather than assumed, because on a
    /// short `$PATH` this whole test would pass at a cap of 400 and prove nothing.
    ///
    /// `$PATH` is EXTENDED rather than replaced, and the pins put it back however this test ends.
    /// A replaced `$PATH` that leaked would take every test that spawns a command with it; appended
    /// directories that do not exist cannot, even if the restore were somehow skipped.
    #[test]
    fn a_recorded_start_failure_keeps_the_clause_that_says_what_to_do() {
        let _g = env_lock();
        let home = tempdir();
        let path = std::env::var("PATH").unwrap_or_default();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set(
                "PATH",
                format!("{path}{}", ":/opt/skein-no-such-dir".repeat(24)),
            );

        let why = crate::sandbox::launch_never_ran("web-main", 127)
            .expect("127 is a launch whose `skein` never ran");
        assert!(
            why.chars().count() > 400,
            "the sentence under test is shorter than the cap it overflowed, so nothing below \
             this line could fail — the `$PATH` arm was not the one taken: {why}"
        );

        remember_start_failure("web-main", &why);
        let kept = last_start_failure("web-main").expect("the reconnect has something to read");

        assert!(
            kept.ends_with("what matters is the PATH the server was started with."),
            "the cure is the last clause, and it is what the reader lost: {kept}"
        );
        assert!(
            !kept.contains('…'),
            "`clip` marks a cut with an ellipsis, so this reason was cut: {kept}"
        );
        assert_eq!(kept, why, "what was recorded is not what comes back");
    }

    /// A stand-in for `repos::fetch_mirror` that is still writing the mirror when anything that
    /// does not wait for it reads: the real fetch, late.
    fn a_late_fetch(repo: &Repo) -> Result<(), String> {
        std::thread::sleep(std::time::Duration::from_millis(600));
        crate::repos::fetch_mirror(repo)
    }

    /// **The base branch is read off the mirror only after its refresh lands** (SKEIN-407).
    ///
    /// The refresh runs on a thread beside the fleet step now, so the one thing that must not
    /// happen is a read of the mirror before it is joined. A repo configured to start boxes on
    /// `develop`, a branch its remote has but its mirror has not fetched yet: read early, the
    /// mirror has never heard of it and [`base_branch`] falls back to the remote's default,
    /// `master` — the box is cloned onto the wrong branch and nothing says so.
    ///
    /// The stale answer is asserted first, since a test whose mirror already had `develop` would
    /// pass whatever the order.
    ///
    /// **What would make this fail**: [`base_after_refresh`] reading the base before it waits for
    /// the refresh. Watched, by swapping its two lines: *"the base was read off a mirror its
    /// refresh was still writing"*.
    #[test]
    fn a_base_branch_is_read_from_the_mirror_only_after_its_refresh_lands() {
        use std::fs;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path);

        let origin = (home.as_ref() as &std::path::Path).join("origin");
        fs::create_dir_all(&origin).unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .current_dir(&origin)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@e")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@e")
                .output()
                .unwrap();
            assert!(ok.status.success(), "git {args:?}: {ok:?}");
        };
        git(&["init", "-b", "master"]);
        fs::write(origin.join("f"), "x").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-m", "one"]);
        let repo = Repo {
            id: "bridge".into(),
            source: origin.to_string_lossy().into_owned(),
            base_branch: "develop".into(),
            ..Default::default()
        };
        // The mirror is made now, before the branch exists, so only a fetch can bring it.
        clone_source(&repo);
        git(&["branch", "develop"]);
        assert_eq!(
            base_branch(&repo),
            "master",
            "the mirror already knew `develop`, so nothing below could tell an early read"
        );

        let starting = Starting::begin("web-main");
        let refresh = MirrorRefresh::begin(&repo, a_late_fetch);
        let base = base_after_refresh(refresh, "web-main", &repo, &starting, true);
        assert_eq!(
            base,
            Ok(Some("develop".to_string())),
            "the base was read off a mirror its refresh was still writing"
        );
    }

    /// A fleet that already rolled out Claude Code, so a start driven here goes past
    /// [`super::super::versions::ensure_claude`] with one read, as every start after a fleet's
    /// first does, and never tries to fetch it (SKEIN-1382).
    fn a_rolled_out_claude() {
        crate::testutil::plant_claude_rollout();
        assert!(super::super::versions::rolled_out_claude().is_some());
    }

    /// **The mirror refresh and the fleet step overlap, so a start costs the longer of the two
    /// rather than their sum** (SKEIN-407), driven through [`start_box_inner`] against a crossing
    /// that does nothing.
    ///
    /// The fetch stood in for here does not finish until the fleet step has crossed into the
    /// sandbox, or a minute passes. So it sees that crossing only if the refresh was begun before
    /// the fleet step, on a thread of its own, and is not waited for until after it.
    ///
    /// **What would make this fail**: [`MirrorRefresh::begin`] running the fetch where it is called
    /// instead of on a thread; `start_box_inner` beginning the refresh after `ensure_fleet_steps`,
    /// or waiting for it before.
    #[test]
    fn the_mirror_refresh_and_the_fleet_step_overlap() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        static FLEET_STEPS: AtomicUsize = AtomicUsize::new(0);
        static OVERLAPPED: AtomicBool = AtomicBool::new(false);
        fn a_fetch_that_waits_for_the_fleet_step(_: &Repo) -> Result<(), String> {
            let before = FLEET_STEPS.load(Ordering::SeqCst);
            let until = std::time::Instant::now() + Duration::from_secs(60);
            while std::time::Instant::now() < until {
                if FLEET_STEPS.load(Ordering::SeqCst) > before {
                    OVERLAPPED.store(true, Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
        let _g = env_lock();
        let _warden = no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::config::save_config(&crate::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        let repo = Repo {
            id: "thing".into(),
            source: dir.join("no-such-remote").to_string_lossy().into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        };
        crate::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
        a_rolled_out_claude();
        // The substrate's script is the fleet step's: counted as it crosses.
        let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
            if argv.iter().any(|a| a.contains("SKEIN_APPROVED_APT=")) {
                FLEET_STEPS.fetch_add(1, Ordering::SeqCst);
            }
            crate::place::seam::nothing(
                argv,
                &[
                    crate::testutil::crossings::FLEET,
                    crate::testutil::crossings::INSTALL,
                    crate::testutil::crossings::START,
                ],
            )
        }));
        OVERLAPPED.store(false, Ordering::SeqCst);
        let name = crate::util::Name::new("thing-x").unwrap();
        let _ = start_box_inner(
            &name,
            &repo,
            "feat/x",
            "exec bash -l",
            crate::place::Purpose::Manual,
            &Starting::begin(&name),
            a_fetch_that_waits_for_the_fleet_step,
            None,
        );
        assert!(
            FLEET_STEPS.load(Ordering::SeqCst) > 0,
            "the fleet step never crossed, so this proves nothing about the refresh beside it"
        );
        assert!(
            OVERLAPPED.load(Ordering::SeqCst),
            "the mirror refresh did not run while the fleet step crossed, so a start pays for both \
             in sequence"
        );
    }

    /// **No stop, destroy or probe runs a tmux client on a socket a box can replace** (ISO-6).
    ///
    /// tmux honours `MSG_SHELL` and `MSG_EXEC` from the server unconditionally, so a client is a
    /// place a hostile server runs a command — and every socket skein used to name lives under a
    /// box's own root, which is bound read-write into that box. Three sites here spent that: the
    /// `kill-server` in [`stop_script`], and the two `has-session` probes. All are now the
    /// cgroup write and [`session_socket_probe`], which sends nothing and so can be answered with
    /// nothing.
    ///
    /// **Asserted on the scripts and not by scanning the source**, which was the first
    /// draft and was wrong twice over: it flagged `start_server` and `stop_serving`, whose socket
    /// is the fleet's own `server.tmux` and not any box's, and it flagged two error *messages*
    /// that tell a person which tmux command to run by hand. What the finding is about is which
    /// socket a client is pointed at, and that is a property of the script, not of the line.
    ///
    /// `Place::tmux` is a different thing again and stays: it builds the tmux a caller runs INSIDE
    /// the box's namespace, where execution landing in the box is what was asked for.
    #[test]
    fn nothing_here_attaches_to_a_boxs_own_tmux_socket() {
        // A fixture fleet root: `util::fleet_root` refuses an unpinned test rather than answering
        // `/boxes`, which on any machine running skein is the live fleet (SKEIN-690). The two box
        // paths below are derived from it rather than spelled `/boxes/web-main`, so the fixture
        // stays one place; which socket a client is pointed at is the subject, not where it is.
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        // The stop names docker too, and docker is not what this asserts (SKEIN-1408).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        // And the box's cgroup, which is not what this asserts either (SKEIN-1840).
        pins.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let record = crate::place::PlaceRecord {
            sandbox: "skein-fleet".into(),
            ns_pid: 4242,
            sock: box_sock(&crate::util::Name::new("web-main").unwrap()),
            generation: "boot-a".into(),
            ns_start: 900,
            ..Default::default()
        };
        for (what, script) in [
            ("the stop", stop_script("web-main", &record)),
            (
                "the destroy",
                crate::sandbox::destroy_script(
                    &crate::util::Name::new("web-main").unwrap(),
                    &record,
                ),
            ),
            (
                "the launch probe",
                box_progress_script(&crate::util::Name::new("web-main").unwrap()),
            ),
        ] {
            assert!(
                !script.contains("tmux"),
                "{what} runs a tmux client on a socket under the box's own read-write root, so a \
                 box that puts a rogue server there runs a command at fleet scope on the next \
                 stop or probe (tmux honours MSG_SHELL/MSG_EXEC from the server):\n{script}"
            );
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **A start does not take a session it could not ask about for none** (SKEIN-2095): started
    /// beside it, a second session would share its checkout and home.
    ///
    /// What would make it fail: any failed connect read as "nothing answers", which answers
    /// `(false, false)` for the third.
    #[test]
    fn a_session_that_could_not_be_asked_is_not_a_box_to_start() {
        use std::os::unix::fs::PermissionsExt as _;
        // SAFETY: takes nothing and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            crate::testutil::skip("root may connect to any socket");
            return;
        }
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        let root = dir.join("fleet");
        pins.set("SKEIN_HOME", dir.join("skein"))
            .set("SKEIN_FLEET_ROOT", &root);
        // The script itself, run here.
        let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
            let script = argv.iter().find(|a| a.contains("tree=0; sess=0"))?;
            Some(vec!["bash".into(), "-c".into(), script.clone()])
        }));
        let fleet = sandbox_itself("skein-fleet");
        let name = Name::new("web-main").unwrap();
        let sock = root.join("web-main/session.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        assert_eq!(box_progress(&fleet, &name), Ok((false, false)));
        let _listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert_eq!(box_progress(&fleet, &name), Ok((false, true)));
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();
        let why = box_progress(&fleet, &name).unwrap_err();
        assert!(
            why.starts_with("skein could not tell whether web-main is already running"),
            "{why}"
        );
    }

    /// **The advice matches the failure, or there is none.**
    ///
    /// One sentence used to be printed for every provisioning failure — *"if it keeps timing out,
    /// something in the sandbox's apt is stuck"* — and it is only true of a timeout. See
    /// [`what_to_look_at`] for what it cost.
    ///
    /// **What would make this fail:** going back to one sentence for everything, which passes the
    /// timeout row and fails both others; or dropping the killed case, which is the one that was
    /// wrong in the field.
    #[test]
    fn the_advice_after_a_failed_provisioning_matches_what_happened() {
        let killed =
            what_to_look_at("fleet agent: command was killed by SIGTERM — it did not fail");
        assert!(
            !killed.contains("apt"),
            "a killed script is still blamed on apt: {killed}"
        );
        assert!(
            killed.contains("stopped from outside"),
            "the one thing a signal tells the reader is not said: {killed}"
        );

        let slow = what_to_look_at("the command did not finish in time (900s)");
        assert!(
            slow.contains("apt"),
            "a real timeout lost the advice that was right for it: {slow}"
        );

        // Neither, and that is a third answer rather than a default to one of the two.
        assert_eq!(
            what_to_look_at("bwrap: setting up uid map: Permission denied"),
            "",
            "a failure this cannot classify was given advice about a mechanism with no part in it"
        );
    }

    // A box's turn state describes a SESSION, and the store it is written to outlives the box. So a
    // migrated box came up reading `ended` — the old sandbox's agent died on the way out, its
    // SessionEnd hook recorded that faithfully, and the new box inherited it and looked terminated
    // while sitting there alive. What the box did stays; what it is doing right now does not.
    #[test]
    fn a_new_session_does_not_inherit_the_previous_ones_turn_state() {
        use crate::reports::{box_reports_dir, report, ENGINE, LAUNCH, SESSION, SUBAGENTS, TURN};
        use std::fs;
        let _g = env_lock();
        let tmp = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", tmp.join("home"));
        pins.set("SKEIN_FLEET_ROOT", tmp.join("fleet"));
        for name in ["bridge-main", "other-box"] {
            fs::create_dir_all(box_reports_dir(name)).unwrap();
        }
        let write =
            |name: &str, file: &str, body: &str| fs::write(report(name, file), body).unwrap();
        write(
            "bridge-main",
            TURN,
            r#"{"status":"ended","detail":"session ended: other"}"#,
        );
        write("bridge-main", SUBAGENTS, "2");
        write("bridge-main", ENGINE, r#"{"from":"mod","state":"ended"}"#);
        write(
            "bridge-main",
            LAUNCH,
            r#"{"box":"bridge-main","from":"launch","agent":"claude","event":"exited","code":1}"#,
        );
        write("bridge-main", SESSION, r#"{"lastMessage":"shipped it"}"#);
        // Another box's state must be untouched.
        write("other-box", TURN, r#"{"status":"working"}"#);

        forget_turn_state("bridge-main");

        assert!(
            !report("bridge-main", TURN).exists(),
            "a dead session's last word must not greet the new one"
        );
        assert!(
            !report("bridge-main", SUBAGENTS).exists(),
            "the counter counts processes that died with the old session"
        );
        assert!(
            !report("bridge-main", ENGINE).exists(),
            "the old session's engine said its last word, and the new one writes its own"
        );
        assert!(
            !report("bridge-main", LAUNCH).exists(),
            "the last session's agent exited, and the new box would read `ended` from that"
        );
        for kept in [report("bridge-main", SESSION), report("other-box", TURN)] {
            assert!(kept.exists(), "{} is history, not a claim", kept.display());
        }

        // A box being created for the first time has none of this, and that is not an error.
        forget_turn_state("brand-new");
    }

    // Every argument is quoted: a branch like `feat/auth` or a name with a space must reach the
    // launcher whole, and the launcher does its own refusing from there.
    #[test]
    fn starting_a_box_hands_the_launcher_quoted_arguments() {
        // Takes the env lock and pins its own SKEIN_HOME: `session_script` reads the box's cgroup
        // limits out of the config, so without this it can be handed another test's home mid-run
        // and fail on an assertion about a string it never built. Latent for a long time; it only
        // started firing once there were more env-setting tests to race with.
        let _g = env_lock();
        let home = tempdir();
        let fixture = tempdir();
        let root = fixture.to_str().unwrap();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        // The root is pinned at a fixture, and the launcher's argv is asserted with that root
        // spelled in. It used to be pinned at `/boxes` so the assertions could quote the shipped
        // paths literally, with a comment promising nothing here opens a path — the shape a test
        // may no longer take, because `util::fleet_root` refuses it (SKEIN-676). What the
        // assertions are about is how the root reaches the argv, and any root shows that.
        env.set("SKEIN_FLEET_ROOT", root);
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude --continue",
        );
        assert!(
            script.contains(&format!("'{root}/.skein/box-session.sh' 'web-main'")),
            "{script}"
        );
        // The shared ceilings lead, in the environment: an already-installed launcher that knows
        // nothing about them ignores a variable, where it would have read an argument as part of
        // the agent's command line.
        assert!(
            script
                .find("SKEIN_FLEET_LIMITS=")
                .is_some_and(|at| at < script.find("box-session.sh").unwrap_or(0)),
            "the ceilings must not be positional: {script}"
        );
        assert!(script.contains(&format!(
            "'{root}/web-main' '{root}/web-main/anchor.pid' 'skein-agent'"
        )));
        // The host-side state dir the box binds its conversation from — a HOST path, not a /boxes
        // one, because the point of it is to outlive the sandbox that /boxes lives in.
        assert!(
            script.contains(&format!(
                "'{}'",
                crate::state::boxes::of_box(&crate::config::skein_home(), "web-main").display()
            )),
            "the box must be told where its durable state lives: {script}"
        );
        assert!(
            !crate::state::boxes::of_box(&crate::config::skein_home(), "web-main")
                .display()
                .to_string()
                .starts_with(&format!("{root}/")),
            "box state on VM-local disk would defeat the entire point"
        );
        assert!(
            script.ends_with("bash -lc 'claude --continue'"),
            "the agent command stays one argument: {script}"
        );
    }

    /// What a settings panel is told about a box's cover is what its launcher will actually do.
    ///
    /// [`box_exposure`] and [`mount_manifest`] decide the same thing in two places — the panel's
    /// word and the launcher's manifest — and the failure that matters is them disagreeing, because
    /// only one of the two is enforced. Asserted over a real `repos.json` rather than argued from
    /// the two function bodies, and in **both** directions: a matched box has to come out covered
    /// AND hold a manifest, an unmatched one uncovered AND empty. Only one direction would pass
    /// against a `box_exposure` that answered `Uncovered` for everything.
    ///
    /// **What would make this fail**: changing either side's condition without the other —
    /// `repo_for_box(name).is_none()` here, `mount_manifest`'s opening `if` there.
    #[test]
    fn what_a_panel_is_told_about_a_cover_is_what_the_launcher_will_do() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store");
        std::fs::create_dir_all(&store).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.invalid/web.git".into(),
            store: store.to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        }])
        .unwrap();

        assert_eq!(
            box_exposure(&crate::util::Name::new("web-main").unwrap()),
            Exposure::Covered,
            "a box whose name matches a registered repo reads as uncovered, so the cockpit would \
             warn about every ordinary box and the warning would stop meaning anything"
        );
        assert!(
            !mount_manifest("web-main", &mut |_| {}).is_empty(),
            "the panel and the launcher disagree: `covered`, over an empty manifest"
        );

        assert_eq!(
            box_exposure(&crate::util::Name::new("adrift-main").unwrap()),
            Exposure::Uncovered,
            "a box matching no repository reads as covered — which is the state SKEIN-836 found, \
             where nothing anywhere distinguished it from a covered box"
        );
        assert!(
            mount_manifest("adrift-main", &mut |_| {}).is_empty(),
            "the panel and the launcher disagree: `uncovered`, over a manifest with mounts in it"
        );

        // And the switch wins over both, because that state was chosen. Written through
        // `set_box_privileged`, so this also proves the two read the same declared file.
        set_box_privileged(&crate::util::Name::new("adrift-main").unwrap(), true).unwrap();
        assert_eq!(
            box_exposure(&crate::util::Name::new("adrift-main").unwrap()),
            Exposure::Workshop,
            "the workshop box is reported as an accident, which is the one distinction the two \
             banners exist to keep"
        );
        assert_eq!(
            box_exposure(&crate::util::Name::new("adrift-main").unwrap()).spelled(),
            "workshop"
        );
    }

    /// The start's own id, as the start of process `pid` writes it.
    fn start_writes_its_id(tmp: &std::path::Path, pid: u32) -> String {
        let held = crate::fleet::boxstart::Held::open_path(tmp).unwrap();
        crate::fleet::boxstart::write_start_id(&held, pid).expect("the start wrote no id");
        std::fs::read_to_string(tmp.join("skein-start-id"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// The kit's marker preamble — the same lines the real provisioning computes its handshake
    /// paths with — run to the point of touching whichever marker the scenario needs.
    fn kit_marks(dir: &std::path::Path, then: &str) {
        let lines: Vec<&str> = KIT_STARTUP_SH.lines().collect();
        let from = lines
            .iter()
            .position(|l| l.starts_with("markers=\"$(printenv"))
            .expect("the kit's marker preamble moved");
        let to = lines[from..]
            .iter()
            .position(|l| l.starts_with("rm -f \"$markers\""))
            .map(|i| from + i)
            .expect("the kit's marker cleanup moved");
        let block = lines[from..=to].join("\n");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!("set -uo pipefail; {block}\n{then}"))
            .env("SKEIN_STARTUP_MARKERS", dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "the kit's marker preamble failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The agent launch's wait, run for real against `dir` standing in for the box's /tmp.
    fn setup_wait(dir: &std::path::Path, secs: u64) -> (i32, String) {
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(setup_wait_script(&dir.to_string_lossy(), secs))
            .output()
            .unwrap();
        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), said)
    }

    /// The startup handshake guards a restart, not only a box's first start.
    ///
    /// A box's /tmp is `$root/tmp` on disk and a restart keeps it, so both markers of the previous
    /// start are still there when the next start's setup wait opens — and that wait opens BEFORE
    /// provisioning runs.
    /// Observed live as the bare-name failure this drives: a box whose provisioning timed out came
    /// up "working", its wait satisfied by the ready marker of the start before.
    ///
    /// Two consecutive starts, three parties, all running their real lines: the start mints the
    /// id, the kit writes the markers, the wait reads them.
    #[test]
    fn a_restarted_boxs_agent_launch_waits_for_its_own_starts_provisioning() {
        let dir = tempdir();

        // Start 1 runs to completion — and, separately, leaves a failure marker behind, which is
        // what a start whose provisioning was killed leaves via the kit's EXIT trap.
        let first = start_writes_its_id(&dir, 1);
        kit_marks(&dir, "touch \"$startup_ready\" \"$startup_failed\"");
        assert!(
            dir.join(format!("skein-startup.ready.{first}")).exists(),
            "the kit did not suffix its markers with the start id"
        );

        // Start 2: the launcher has run, provisioning has not. This is the window the wait opens
        // in, with both of start 1's markers still on disk.
        let second = start_writes_its_id(&dir, 2);
        assert_ne!(first, second, "two starts minted the same id");
        let (code, said) = setup_wait(&dir, 2);
        assert!(
            !said.contains("setup failed"),
            "start 1's failure marker refused a start it knows nothing about: {said}"
        );
        assert_eq!(
            (code, said.contains("timed out")),
            (1, true),
            "start 1's ready marker satisfied start 2's wait before its provisioning ran: {said}"
        );

        // Start 2's provisioning completes, and the same wait now passes.
        kit_marks(&dir, "touch \"$startup_ready\"");
        let (code, said) = setup_wait(&dir, 5);
        assert_eq!(
            code, 0,
            "this start's own ready marker was not honoured: {said}"
        );

        // A failure of THIS start still refuses — the id must not make failed markers decorative.
        kit_marks(&dir, "touch \"$startup_failed\"");
        let (code, said) = setup_wait(&dir, 5);
        assert_eq!(
            (code, said.contains("setup failed")),
            (1, true),
            "this start's own failure marker was ignored: {said}"
        );

        // And with no id at all, the bare names still carry the handshake, in both directions.
        let bare = tempdir();
        std::fs::write(bare.join("skein-startup.ready"), "").unwrap();
        let (code, _) = setup_wait(&bare, 2);
        assert_eq!(code, 0, "the bare ready marker stopped meaning ready");
        std::fs::write(bare.join("skein-startup.failed"), "").unwrap();
        let (code, said) = setup_wait(&bare, 2);
        assert_eq!(
            (code, said.contains("setup failed")),
            (1, true),
            "the bare failure marker stopped refusing: {said}"
        );
    }

    /// **A tracker install does not stop the box coming up, and does not slow it down either.**
    ///
    /// The tracker wiring is the last block of provisioning, and a box with no tracker is not a
    /// broken box. So it runs after the ready marker, where a kill at the provisioning deadline
    /// cannot leave `startup_failed` on a box that is provisioned, and detached, so a hanging
    /// install costs a box creation nothing. The budget is left as the script has it and the clock
    /// is the assertion: the stand-in hangs for 45s against a 240s bound, so a block that waits for
    /// it takes 45s and a detached one takes none of them. Why the block sits where it does is in
    /// the commits that put it there (`git log -S sync_budget`).
    ///
    /// **What would make this fail:** dropping the `&` (or the redirections and `setsid` that make
    /// it real — the fleet agent reads to EOF, so a child still holding the pipe blocks the create)
    /// takes the elapsed time to 45s; moving the block above the last `touch "$startup_ready"`
    /// takes it out of what runs, and no log is written.
    ///
    /// Linux because `timeout(1)` is GNU coreutils — and a box is Linux, which is why the script may
    /// depend on it at all.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tracker_install_that_hangs_does_not_hold_up_the_box() {
        // The script from its last ready marker (the end of provisioning; the direct-mode early
        // exit writes an earlier one) to its end, run as it stands rather than restated: a tracker
        // block moved above that marker is not in what runs, and the log assertion below fails.
        let tail: String = {
            let lines: Vec<&str> = KIT_STARTUP_SH.lines().collect();
            let at = lines
                .iter()
                .rposition(|l| l.trim() == r#"touch "$startup_ready""#)
                .expect("the kit writes no ready marker");
            lines[at..].join("\n")
        };

        let home = crate::testutil::tempdir();
        let dir = home.as_ref() as &std::path::Path;
        // Where the kit finds its helpers: skein's read-only copies, not the store (SKEIN-1149).
        let bin = dir.join("probe");
        std::fs::create_dir_all(&bin).expect("probe dir");
        // Hangs for up to 45s, the way a git clone waiting on a credential prompt hangs, and ends
        // as soon as this test's directory is gone: the test ends it on every exit path, a panic
        // included, because the directory goes when `home` is dropped.
        std::fs::write(
            bin.join("sync-install.sh"),
            format!(
                "#!/usr/bin/env bash\nfor _ in $(seq 225); do [ -d {d} ] || exit 0; sleep 0.2; done\n",
                d = sh_quote(&bin.display().to_string())
            ),
        )
        .expect("the stand-in script");

        // The budget is NOT shortened. That edit is what hid the cost for as long as it did.
        let script = format!(
            "skein_probe={p}\nmarkers={d}\nstartup_ready=\"$markers/skein-startup.ready\"\n{tail}\n",
            p = sh_quote(&bin.display().to_string()),
            d = sh_quote(&dir.display().to_string())
        );

        let began = std::time::Instant::now();
        let out = crate::testutil::box_shell(dir)
            .arg("-c")
            .arg(&script)
            .output()
            .expect("bash");
        let took = began.elapsed();

        assert!(
            out.status.success(),
            "the tracker block failed the startup it is not allowed to gate: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            took < std::time::Duration::from_secs(15),
            "the tracker block took {took:?} waiting for a stand-in that hangs for 45s, so every \
             box creation pays for it — which is what nine boxes at 240s apiece looked like"
        );
        assert!(
            dir.join("skein-startup.ready").exists(),
            "the end of provisioning did not mark the box ready"
        );
        assert!(
            dir.join("skein-sync.log").exists(),
            "no log, so the wiring did not start after the ready marker: it was skipped, or it runs \
             before the marker, where anything that kills it leaves a provisioned box looking like a \
             failed one"
        );
    }

    /// The repairs that asked `sbx ls` about the host stop skipping themselves inside (SKEIN-469).
    ///
    /// The `sbx ls` listing answered `None` in-fleet on purpose — it is a question about the HOST's
    /// machine, which nothing in here can reach — and it is gone now (SKEIN-1513). Five callers read that `None` as "I could
    /// not see the fleet" and declined to act, which is the right reflex for a wedged daemon and
    /// exactly wrong for a deployment where the answer is knowable without asking: **this process is
    /// running inside the sandbox it is asking about.**
    ///
    /// What it cost, before this: `heal_fleet` skipped the launcher, the in-sandbox agent and the
    /// docker config on every server start; the agent's own repair tick retired its watcher; and
    /// doctor printed its own live sandbox as "cannot tell if it exists".
    ///
    /// The half that keeps this honest is the SECOND assertion. "It exists because I am in it" is
    /// only true of the one sandbox this process stands in; for any other name there is no way to
    /// see from in here, so the answer is `false` — "not known to exist", which no caller reads as
    /// "absent" (SKEIN-787 narrowed it from an `Option` that never held `Some(false)`).
    #[test]
    fn a_repair_that_cannot_ask_sbx_asks_where_it_is_running_instead() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);

        let mine = fleet_sandbox();
        assert!(
            fleet_exists(&mine),
            "in-fleet skein could not tell whether the sandbox it is running inside exists"
        );
        assert!(
            !fleet_exists("some-other-sandbox"),
            "in-fleet skein claimed to know about a sandbox it has no way to see"
        );

        // A box with no placement record: the failed-start case this refusal exists for. It used to
        // return `None` here, which the caller reads as "go ahead and try" — and the terminal then
        // reconnected for ever behind the real error.
        absent_box_reason("never-placed")
            .expect("in-fleet, a box with no placement got no refusal at all");

        // The host arm used to sit here: with `sbx` unable to answer, `None` had to survive, or a
        // wedged daemon would read as "absent" and skein would try to create a sandbox that already
        // existed. There is no host and no `sbx ls` to wedge (SKEIN-576) — and the `None` that arm
        // protected is now the answer for every name but this fleet's, which the second assertion
        // above holds shut.

        std::env::remove_var("SKEIN_HOME");
    }

    /// A box's agent is handed the scratch path as a VALUE, from the one constant that defines it.
    ///
    /// Joined to the sandbox's HOME by the box's spec (`BoxSpec::identity_env`): the box's private
    /// home is bound over the sandbox's at the same path, so that names it. What this pins is that
    /// the path is not spelled out a second time in the shell script — the
    /// end-to-end proof that the environment really carries it is
    /// `tests/fleet_launch/lifecycle.rs::a_box_lives_and_dies_inside_the_fleet_sandbox`, under real
    /// bwrap.
    #[test]
    fn a_box_is_handed_the_scratch_path_rather_than_left_to_derive_one() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        let mut env = env_pins();
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup")
            .set("HOME", "/home/agent");
        // A fixture fleet root: `util::fleet_root` refuses an unpinned test rather than answering
        // `/boxes`, which on any machine running skein is the live fleet (SKEIN-690). Nothing
        // asserted below carries the root, so a fixture is the whole of what this needs.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains(&format!(
                "CLAUDE_CODE_TMPDIR={}",
                sh_quote(&format!("/home/agent/{MODEL_SCRATCH}"))
            )),
            "a box start does not carry the scratch path, so its agent derives one from the \
             sandbox's shared /tmp: {script}"
        );
        // And the sandbox's own NAME, for the same reason and over the same channel: a box cannot
        // work it out (no `sbx` on its PATH, no sandbox config mounted in), so the blocked-egress
        // hint in the git shim can only print a pasteable `sbx policy allow network --sandbox <name>`
        // if the name travels. Pinned as the literal default rather than as
        // `sh_quote(place::fleet_sandbox())`, which would compare the script with the function that
        // built it and pass however wrong both were.
        assert!(
            script.contains("SKEIN_FLEET_NAME='skein-fleet'"),
            "a box start does not carry the sandbox's name, so the git shim cannot finish the \
             `sbx policy allow network --sandbox …` command it tells a person to run: {script}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A box's launcher is told the kinds its checkout makes, and the owner's choice for the repo
    /// replaces them** (SKEIN-1373).
    ///
    /// What would make it fail: `box_kinds` reading the repo's choice after detection, or not at
    /// all (the second script still says `rust`); detection reading somewhere other than the box's
    /// own checkout (the first says nothing); an empty choice read as "never chosen" (the third
    /// says `rust`, when the owner said no kind at all).
    #[test]
    fn a_box_start_carries_its_kinds_and_the_owners_choice_replaces_detection() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            ..Default::default()
        }])
        .unwrap();
        let tree = std::path::Path::new(&box_root(&crate::util::Name::new("web-main").unwrap()))
            .join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("Cargo.toml"), "").unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains("SKEIN_BOX_KINDS='rust' "),
            "a box whose checkout has a Cargo.toml is not told it is a rust repo: {script}"
        );
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        crate::repos::set_repo_kinds("web", Some(&words(&["node", "python"]))).unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains("SKEIN_BOX_KINDS='node python' "),
            "the owner's choice of kinds does not replace what the checkout says: {script}"
        );
        crate::repos::set_repo_kinds("web", Some(&[])).unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains("SKEIN_BOX_KINDS='' "),
            "a repo the owner said has no kind is told the checkout's instead: {script}"
        );
        std::fs::remove_dir_all(&tree).unwrap();
        crate::repos::set_repo_kinds("web", None).unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            !script.contains("SKEIN_BOX_KINDS="),
            "a box whose kinds cannot be told is given some anyway: {script}"
        );
    }

    /// **A box's launcher is told the fleet's telemetry-plugin setting, and it is off unless it was
    /// switched on** (SKEIN-1225; fleet-wide since SKEIN-1607).
    ///
    /// The launcher is where the switch takes effect, and this variable is the only way it hears
    /// of it. What would make this fail: `session_script` passing a constant, or reading the
    /// switch the wrong way round — the first assertion catches `1` for a repo that never said so,
    /// the second a switch that never reaches the launcher. The end-to-end half, a real box's user
    /// settings after a real start and relaunch, is
    /// `tests/fleet_launch/start.rs::start_box_leaves_a_box_that_is_actually_usable`.
    #[test]
    fn a_box_start_carries_the_fleets_telemetry_plugin_setting_and_it_is_off_unless_switched_on() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            ..Default::default()
        }])
        .unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains("SKEIN_BOX_TELEMETRY='0'"),
            "a box of a fleet that never allowed the telemetry plugin is not told to keep it off: \
             {script}"
        );
        crate::config::update_config(|c| {
            c.anthropic_telemetry = true;
            Ok(())
        })
        .unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains("SKEIN_BOX_TELEMETRY='1'"),
            "a fleet that allowed the telemetry plugin does not tell its box's launcher so: {script}"
        );
    }

    /// **The third surface of the same wall points at the same way through** (SKEIN-707).
    ///
    /// A box whose repo's store the sandbox cannot see is refused by [`start_box_inner`], and the
    /// way out it gives is [`fleet_lifecycle_refusal`]'s, the one the cockpit's rebuild and the
    /// CLI's resize print, and no other. Driven through [`start_box`] against a crossing that does
    /// nothing and answers the store's probe with no: the refusal must end with that message, and
    /// the diagnosis in front of it name no command of its own.
    ///
    /// **What would make this fail**: the refusal writing its own way out, a `skein resize` or a
    /// "do not `sbx rm`" beside the message, or not delegating to [`fleet_lifecycle_refusal`].
    #[test]
    fn the_store_mount_refusal_points_at_the_host_rather_than_at_a_resize_that_refuses() {
        let _g = env_lock();
        let _warden = no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::config::save_config(&crate::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        let repo = Repo {
            id: "thing".into(),
            source: dir.join("no-such-remote").to_string_lossy().into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        };
        crate::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
        a_rolled_out_claude();
        let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
            match argv.iter().any(|a| a.contains("test -d ")) {
                true => Some(vec!["echo".into(), "no".into()]),
                false => crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::FLEET,
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                    ],
                ),
            }
        }));
        let refused = start_box(
            &crate::util::Name::new("thing-x").unwrap(),
            &repo,
            "feat/x",
            "exec bash -l",
            crate::place::Purpose::Manual,
        )
        .expect_err("a box whose store the sandbox cannot see was started");
        let how = fleet_lifecycle_refusal("rebuild", true);
        let said = refused
            .strip_suffix(&how)
            .unwrap_or_else(|| panic!("the refusal does not end with the way out the other two surfaces print:\n{refused}"));
        assert!(
            said.contains("cannot see") && !said.contains('`'),
            "the diagnosis in front of the way out names a command of its own:\n{said}"
        );

        // Where the machine can be shown a directory as it is, nothing is made again (SKEIN-2079).
        for (way, fix) in [
            ("incus", "incus config device add "),
            ("vm", "The VM sees only ~/.skein of the host"),
        ] {
            let marks = tempdir();
            crate::testutil::mark_way(&marks, way);
            env.set("SKEIN_LXC_PROBE_ROOT", &marks);
            let refused = start_box(
                &crate::util::Name::new("thing-x").unwrap(),
                &repo,
                "feat/x",
                "exec bash -l",
                crate::place::Purpose::Manual,
            )
            .expect_err("a box whose store the machine cannot see was started");
            assert!(refused.contains(fix), "{way}: {refused}");
            assert!(refused.contains(&repo.store), "{way}: {refused}");
            for wrong in ["sbx", "destroy", "resize"] {
                assert!(!refused.contains(wrong), "{way} is told {wrong}: {refused}");
            }
        }
    }

    /// Watch the record the board reads a starting box's row from ([`start_step_now`], which
    /// `board.rs` puts in the row's `start`), from another thread, until it names `step` and,
    /// within it, `now` — or `within` passes. The last row seen comes back on a miss.
    fn watch_the_row(
        name: &'static str,
        step: &'static str,
        now: &'static str,
        within: Duration,
    ) -> std::thread::JoinHandle<Result<StartView, Option<StartView>>> {
        std::thread::spawn(move || {
            let until = std::time::Instant::now() + within;
            let mut last = None;
            while std::time::Instant::now() < until {
                if let Some(row) = start_step_now(name) {
                    if row.step == step && row.now.as_deref() == Some(now) {
                        return Ok(row);
                    }
                    last = Some(row);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(last)
        })
    }

    /// **Provisioning names the step it is stalled in, for as long as it stalls** (SKEIN-409).
    ///
    /// Provisioning is one command with a fifteen-minute budget, and it used to say nothing until
    /// it ended, so a start that was working read as a hang. Here the kit is stood in for by a
    /// script that names a step the way `skein-startup.sh`'s `skein_step` does, prints some
    /// ordinary stderr after it, and stalls; while it stalls, the board's row must say the start is
    /// at `provision` and, within it, name that step — not only "starting", and not the chatter.
    ///
    /// What would make this fail: [`Place::exec_steps`] reading stderr only once the script has
    /// ended (`util::run_bounded` not handing lines on from its wait loop), [`provision_box`] not
    /// passing its steps on, or [`Starting::doing_now`] not writing them to the record. Sabotaged
    /// by removing the in-loop hand-on in `run_bounded`: the row stayed at `provision` with no
    /// step named until the stall was over, and this failed.
    #[test]
    fn a_stalled_provisioning_step_is_named_on_the_row_while_it_stalls() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let name = crate::util::Name::new("web-main").unwrap();
        record_place(
            &name,
            &crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 42,
                home: "/home/agent".into(),
                tree: "/boxes/web-main/tree".into(),
                sock: "/boxes/web-main/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
            argv.iter().any(|a| a.contains("SKEIN_PROVISION=1")).then(|| {
                vec![
                    "sh".to_string(),
                    "-c".into(),
                    "printf 'skein-step: linking the shared folder\\nReading package lists...\\n' >&2; \
                     sleep 6; echo done"
                        .into(),
                ]
            })
        }));

        let starting = Starting::begin(&name);
        starting.reached(&name, StartStep::Provision);
        let row = watch_the_row(
            "web-main",
            "provision",
            "linking the shared folder",
            Duration::from_secs(5),
        );
        provision_box(&name, "/no/store", &mut |_| {}, &|words| {
            starting.doing_now(&name, words)
        })
        .expect("the stand-in kit exits 0");
        let seen = row.join().unwrap();
        assert!(
            seen.is_ok(),
            "while provisioning stalled in a step it had named, the row did not name it: {seen:?}"
        );
        assert_eq!(
            starting.now.borrow().as_deref(),
            Some("linking the shared folder"),
            "the script's other stderr was taken for a step"
        );
    }

    /// **Bringing the fleet into line names the step it is stalled in** (SKEIN-409), driven through
    /// [`start_box`] for real: the substrate script is stood in for by one that names an install
    /// and stalls in it, and the start's other crossings do nothing.
    ///
    /// What would make this fail: [`ensure_fleet_steps`] or [`ensure_substrate`] not passing the
    /// script's steps on, `start_box_inner` calling plain [`ensure_fleet`], or the streaming in
    /// [`Place::exec_steps`] going (the same sabotage as the provisioning test above fails this).
    #[test]
    fn a_stalled_fleet_step_is_named_on_the_row_while_it_stalls() {
        let _g = env_lock();
        let _warden = no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::config::save_config(&crate::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        let repo = Repo {
            id: "thing".into(),
            source: dir.join("no-such-remote").to_string_lossy().into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        };
        crate::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
        let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
            let script = if argv.iter().any(|a| a.contains("SKEIN_APPROVED_APT=")) {
                "printf 'npm warn deprecated\\nskein-step: installing npm packages\\n' >&2; sleep 6"
            } else {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::FLEET,
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                    ],
                );
            };
            Some(vec!["sh".into(), "-c".into(), script.into()])
        }));
        let row = watch_the_row(
            "thing-x",
            "fleet",
            "installing npm packages",
            Duration::from_secs(5),
        );
        let _ = start_box(
            &crate::util::Name::new("thing-x").unwrap(),
            &repo,
            "feat/x",
            "exec bash -l",
            crate::place::Purpose::Manual,
        );
        let seen = row.join().unwrap();
        assert!(
            seen.is_ok(),
            "while the fleet step stalled in an install it had named, the row did not name it: \
             {seen:?}"
        );
    }

    /// **A box made after a repo-wide rule has that rule in its owner's record when it starts**
    /// (SKEIN-1645), before anything on the host reads its rules. The keeper reads
    /// `$SKEIN_STATE/rules.jsonl` as its first session starts, and before this the copy was made
    /// only by the cockpit's read of the box's rules, so a new box worked its first session without
    /// its repo's rules. Driven through [`start_box`] for real, against a crossing that answers a
    /// start's commands and does nothing: the start fails at the launch, which is after the point
    /// the record has to be written by.
    ///
    /// What would make this fail: dropping the `catch_up` call from [`start_box_inner`], or moving
    /// it after the launch.
    #[test]
    fn a_box_made_after_a_repo_wide_rule_starts_with_it_in_its_owner_record() {
        let _g = env_lock();
        let _warden = no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::config::save_config(&crate::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        let repo = Repo {
            id: "thing".into(),
            // Not there, so the mirror refresh fails at once rather than reaching a network.
            source: dir.join("no-such-remote").to_string_lossy().into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        };
        crate::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
        // Past the fleet step, which fetches Claude Code on a fleet with none (SKEIN-1382).
        crate::testutil::plant_claude_rollout();
        // The rule is set from another box of the repo, the way the cockpit sets one.
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            "thing-a",
        ))
        .unwrap();
        crate::box_rules::change_box_rules(
            &crate::util::Name::new("thing-a").unwrap(),
            &crate::box_rules::Change {
                action: "add".into(),
                text: "every thing box".into(),
                scope: "repo".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let record = crate::box_rules::owner_record(&crate::util::Name::new("thing-x").unwrap());
        assert!(
            !record.exists(),
            "the new box had a record before it started"
        );

        // At the launch — the script carrying the session's name — the crossing notes what the
        // record held then, which is the moment the keeper would first read it.
        let at_launch = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
        let noted = at_launch.clone();
        let read = record.clone();
        let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            if argv.iter().any(|a| a.contains("skein-shell")) {
                *noted.lock().unwrap() = Some(std::fs::read_to_string(&read).unwrap_or_default());
            }
            if argv.iter().any(|a| a.contains("test -d ")) {
                return Some(vec!["echo".into(), "ok".into()]);
            }
            crate::place::seam::nothing(
                argv,
                &[
                    crate::testutil::crossings::FLEET,
                    crate::testutil::crossings::INSTALL,
                    crate::testutil::crossings::START,
                ],
            )
        }));
        start_box(
            &crate::util::Name::new("thing-x").unwrap(),
            &repo,
            "feat/x",
            "exec bash -l",
            crate::place::Purpose::Manual,
        )
        .expect_err("the launcher said nothing, so the start cannot have worked");
        assert_eq!(
            last_failed_step("thing-x"),
            Some(StartStep::Launch),
            "the start did not get as far as the launch, so this proves nothing about it"
        );
        let held = at_launch.lock().unwrap().clone();
        assert!(
            held.is_some(),
            "no launch crossed, so the record was not shown to be there before one"
        );
        assert!(
            held.unwrap().contains("every thing box"),
            "the session was launched before the repo-wide rule was in the box's owner record"
        );
    }

    /// **A box that starts without its cover says how to cover it** (SKEIN-752): register the
    /// repository again and restart, or, for a path with a newline, move it and restart the
    /// repo's boxes (SKEIN-1827: the restart was not said, and a box is given its mounts only as it
    /// starts, `mount_manifest`).
    ///
    /// **What would make this fail:** either line going back to stating the exposure and stopping.
    #[test]
    fn a_box_started_without_its_cover_says_how_to_cover_it() {
        assert!(uncovered_box("web-main").contains(
            "and then Restart on its page restarts the whole box and covers it; Stop, in Settings \
             on its page, meanwhile keeps its checkout"
        ));
        assert!(
            unmountable_path("/a\nb").contains("register it there, and restart that repo's boxes")
        );
    }

    /// **A start that went on from an old mirror or with no token says what catches it up**
    /// (SKEIN-752).
    ///
    /// **What would make this fail:** the mirror line losing the pull, or the token line losing
    /// the tick that places it.
    #[test]
    fn a_start_from_an_old_mirror_or_with_no_token_says_what_catches_it_up() {
        assert!(mirror_not_refreshed("web-main", "e")
            .contains("so `git pull` in the box catches it up once that answers"));
        assert!(no_write_token_yet("web-main", "e").contains(
            "skein tries again every 20 minutes, so once that is put right the box is given one"
        ));
    }

    /// **A box that came up with no identity or no conversation says what sets it again**
    /// (SKEIN-752): every start does both.
    ///
    /// **What would make this fail:** either line going back to ending on the cost.
    #[test]
    fn a_box_with_no_identity_or_conversation_says_what_sets_it_again() {
        assert!(
            identity_not_set("web-main", "e").contains("`skein restart web-main` sets it again")
        );
        assert!(conversation_not_found("web-main", "e").contains(
            "`skein restart web-main` looks again once what is in brackets is put right"
        ));
    }

    /// **The absent-box refusal never says both "does not exist" and "IS running"** (SKEIN-1919).
    /// Seen on the live fleet, in one block of a terminal: a box destroyed before destroys cleared
    /// start records kept the reason its provisioning failed with, which says the box came up, and
    /// the refusal quoted it under "skein has no placement for it".
    ///
    /// What would make it fail: quoting every recorded reason whatever step it stopped at (the
    /// first half); judging by anything but the step, so a failure before the placement loses its
    /// reason (the second half).
    #[test]
    fn an_absent_box_is_never_also_said_to_be_running() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        // What `start_box` keeps when provisioning fails: the reason, then the step.
        let why = "fleet agent: command exited -15\n       gone-box IS running — its session and \
                   namespace came up — but it has no hooks or kit";
        remember_start_failure("gone-box", why);
        remember_failed_step("gone-box", StartStep::Provision);
        let said = absent_box_reason("gone-box").expect("an absent box is refused");
        assert!(
            said.contains("does not exist") && !said.contains("IS running"),
            "the refusal says the box is absent and running at once:\n{said}"
        );
        assert!(said.contains("has been removed since"), "{said}");

        // A create that failed before it placed the box keeps its reason: that is the answer.
        remember_start_failure("new-box", "clone: fatal: Remote branch feat/x not found");
        remember_failed_step("new-box", StartStep::Clone);
        let said = absent_box_reason("new-box").expect("an absent box is refused");
        assert!(
            said.contains("Its last start failed: clone: fatal: Remote branch feat/x not found"),
            "{said}"
        );
        drop(pins);
    }

    /// **Opening a box placed before skein checked anchors, with no checkout and nothing running,
    /// starts it** (SKEIN-2006): the record a fleet moved to a new sandbox keeps, no `generation`,
    /// no `ns_start` and no directory under the fleet root, for a box of a registered repo.
    ///
    /// The start is made to stop at its first step that crosses with something to refuse, the
    /// store the sandbox cannot see, so what is asserted is that it was a start: its refusal comes
    /// back, its step is kept for the board, and the person was told before it began. Every
    /// crossing is recorded, and none of them is into the box, whose recorded pid names nothing.
    ///
    /// **What would make this fail:** the box refused as "a start of it builds one" again (no start
    /// failure, no step kept, no notice), or anything crossing into the box through the address the
    /// guard refuses.
    #[test]
    fn opening_a_preanchor_box_with_no_checkout_starts_it() {
        let _g = env_lock();
        let _warden = no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::config::save_config(&crate::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        *crate::repos::REPOS_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        crate::repos::save_repos(&[Repo {
            id: "moved".into(),
            source: dir.join("no-such-remote").to_string_lossy().into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        }])
        .unwrap();
        a_rolled_out_claude();
        let name = crate::util::Name::new("moved-box").unwrap();
        std::fs::create_dir_all(crate::state::places::dir(&dir)).unwrap();
        std::fs::write(
            crate::state::places::record(&dir, &name),
            format!(
                r#"{{"sandbox":"skein-fleet","ns_pid":2984806,"home":"/home/agent","tree":"{t}/tree","sock":"{t}/session.sock"}}"#,
                t = fleet.join(name.as_str()).display()
            ),
        )
        .unwrap();
        assert!(
            !fleet.join(name.as_str()).exists(),
            "the box has a directory, so this is not the record a moved fleet keeps"
        );

        let crossed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = crossed.clone();
        let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let all = argv.join(" ");
            seen.lock().unwrap().push(all.clone());
            let answer = if all.contains("tree=0; sess=0") {
                "echo 00" // no checkout and no session
            } else if all.contains("test -d ") {
                "echo no" // the store the start checks for, which stops it there
            } else {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::FLEET,
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                    ],
                );
            };
            Some(vec![
                "sh".into(),
                "-c".into(),
                format!("cat >/dev/null; {answer}"),
            ])
        }));
        let mut told = Vec::new();
        let why = ensure_box_session_telling(&name, &mut |s| told.push(s.to_string()))
            .expect_err("the start was stopped at the store, so it cannot have worked");

        assert!(
            why.contains("cannot see") && !why.contains("a start of it builds one"),
            "opening the box did not start it: {why}"
        );
        assert_eq!(
            last_failed_step(&name),
            Some(StartStep::Fleet),
            "the start's step was not kept for the board: {why}"
        );
        assert!(
            told.first()
                .is_some_and(|t| t.contains("is being started from moved")),
            "the person was not told the box is being started before it began: {told:?}"
        );
        let crossed = crossed.lock().unwrap();
        assert!(
            !crossed.is_empty()
                && crossed.iter().all(|c| !c.contains("2984806")
                    && !c.contains("placed before skein checked anchors")),
            "something crossed into the box through the address skein cannot prove: {crossed:?}"
        );
        drop(env);
        *crate::repos::REPOS_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }
}
