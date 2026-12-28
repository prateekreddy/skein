//! **The steps of a start**: one record each in [`STEPS`], which every way of starting a box walks
//! ([`Start::run`]). A step is added by adding its record: its place in the list is its place in the
//! start and its number on the board, and each way runs it that the record does not leave out.
//!
//! A step stops the start by failing. What a start survives, the step says and goes on.

use super::*;

/// The ways a box is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Asked for: `skein start`, the cockpit's create, a moved repo's boxes.
    Asked,
    /// Asked for, and stopped first.
    Restart,
    /// A terminal found the box's session gone and its checkout there.
    Reopened,
    /// Another machine's job needs its box.
    Visiting,
}

impl Kind {
    /// Whether this is a whole start somebody asked for ([`Start::shown`]).
    fn asked(self) -> bool {
        matches!(self, Kind::Asked | Kind::Restart)
    }
}

/// What there is of a box whose start stopped in a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Left {
    Nothing,
    /// Perhaps a checkout.
    Checkout,
    /// The box, running.
    Box,
}

/// One step of a start: what the board shows while it runs, and what a failed start names as the
/// place it stopped (SKEIN-1595).
///
/// Coarse on purpose: a person watching a create needs to know which of a handful of phases it is
/// in and, when it stops, which one stopped and what to do; the transcript has every line.
pub struct StartStep {
    /// Its name on the wire and in the start record.
    pub key: &'static str,
    /// What the start is doing during it, for a person watching.
    pub doing: &'static str,
    /// What to do when a start stopped in it. The reason beside it says what went wrong; this says
    /// where that leaves the box, which the reason alone does not.
    pub what_to_do: &'static str,
    pub(crate) left: Left,
    /// Whether a restart runs it before it stops the box. Everything that can refuse a start without
    /// the box being down is in one of these, or in [`Start::admit`] before them.
    pub(crate) before_stop: bool,
    /// The kinds of start that leave it out, and why each does.
    pub(crate) not_for: &'static [(Kind, &'static str)],
    pub(crate) run: fn(&mut Start) -> Result<(), String>,
}

static STEPS: &[StartStep] = &[
    // The first minute of every start and its commonest failure.
    StartStep {
        key: "fleet",
        doing: "Bringing the fleet sandbox into line and checking it can see the repo's store",
        what_to_do: "Nothing was made or changed for this box. The reason says whether the fleet \
                     sandbox would not come up or cannot see the store; fix that, then start it again.",
        left: Left::Nothing,
        before_stop: true,
        not_for: &[(
            Kind::Reopened,
            "it can take minutes and a person is waiting at a terminal: only the launcher is \
             refreshed, as it launches",
        )],
        run: fleet,
    },
    StartStep {
        key: "mirror",
        doing: "Refreshing the repo's mirror",
        what_to_do: "Nothing was made or changed for this box: the fleet sandbox did not answer. \
                     Start it again; if it repeats, the sandbox itself is not answering, which nothing on \
                     this box changes.",
        left: Left::Nothing,
        before_stop: true,
        not_for: &[
            (Kind::Reopened, "it clones nothing"),
            (Kind::Visiting, "it has no repo here"),
        ],
        run: mirror,
    },
    StartStep {
        key: "clone",
        doing: "Cloning the repo into the box",
        what_to_do: "The clone did not finish. Check that the branch exists and the repo can be \
                     reached, then start it again.",
        left: Left::Checkout,
        before_stop: false,
        not_for: &[
            (
                Kind::Reopened,
                "it has its checkout; without one, opening it is a whole start",
            ),
            (
                Kind::Visiting,
                "its files come from the machine that sends the job",
            ),
        ],
        run: clone,
    },
    StartStep {
        key: "credentials",
        doing: "Giving the box its credentials",
        what_to_do: "The box's checkout is there. Start it again: the checkout is kept.",
        left: Left::Checkout,
        before_stop: false,
        not_for: &[(Kind::Visiting, "it is given nothing of the owner's")],
        run: credentials,
    },
    StartStep {
        key: "launch",
        doing: "Starting the box's session and its isolation",
        what_to_do: "The box's checkout is there, and its session did not come up. Start it \
                     again: the checkout is kept.",
        left: Left::Checkout,
        before_stop: false,
        not_for: &[],
        run: launch,
    },
    StartStep {
        key: "provision",
        doing: "Installing the kit and hooks",
        what_to_do: "The box's session came up without its kit or hooks. Start it again to \
                     provision it again; the checkout is kept.",
        left: Left::Box,
        before_stop: false,
        not_for: &[(
            Kind::Visiting,
            "the kit installs an agent's hooks and links a repo's store, and it has neither",
        )],
        run: provision,
    },
    StartStep {
        key: "ready",
        doing: "Setting the box's git identity and finding its conversation",
        what_to_do: "The box's checkout is there. Start it again: the checkout is kept.",
        left: Left::Box,
        before_stop: false,
        not_for: &[
            (
                Kind::Reopened,
                "both are in its home, which it kept, at the path they were set for",
            ),
            (Kind::Visiting, "it commits nothing and has no agent"),
        ],
        run: ready,
    },
];

pub(super) fn steps() -> &'static [StartStep] {
    #[cfg(test)]
    if let Some(steps) = in_place::STEPS.with(|s| s.get()) {
        return steps;
    }
    STEPS
}

/// The step named `key` ([`StartStep::key`]).
pub fn start_step(key: &str) -> Option<&'static StartStep> {
    steps().iter().find(|s| s.key == key)
}

impl StartStep {
    /// Whether a start that stopped in this step had brought its box up.
    pub fn box_is_up(&self) -> bool {
        self.left == Left::Box
    }

    /// Whether a start that stopped in this step may have left a checkout.
    pub fn checkout_is_left(&self) -> bool {
        self.left != Left::Nothing
    }

    /// This step as a row carries it. `failed` adds what to do.
    pub fn view(&self, failed: bool) -> StartView {
        StartView {
            step: self.key.to_string(),
            doing: self.doing.to_string(),
            number: steps().iter().position(|s| s.key == self.key).unwrap_or(0) + 1,
            of: steps().len(),
            now: None,
            what_to_do: failed.then(|| self.what_to_do.to_string()),
        }
    }
}

impl std::fmt::Debug for StartStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key)
    }
}

/// A start of a box: what it was asked, and what its steps have found and done so far.
pub(crate) struct Start<'a> {
    pub(crate) kind: Kind,
    pub(in crate::fleet) name: &'a Name,
    pub(in crate::fleet) repo: Option<&'a Repo>,
    pub(in crate::fleet) branch: &'a str,
    pub(in crate::fleet) agent_command: &'a str,
    pub(in crate::fleet) purpose: crate::place::Purpose,
    /// Where it says what a person watching it reads, without the `skein: ` in front.
    pub(in crate::fleet) tell: &'a mut dyn FnMut(&str),
    pub(in crate::fleet) sandbox: String,
    pub(in crate::fleet) fetch: fn(&Repo) -> Result<(), String>,
    /// A restart's box as it was recorded before its stop, and the stop.
    pub(in crate::fleet) before: Option<PlaceRecord>,
    pub(in crate::fleet) stop: Option<&'a dyn Fn() -> Result<(), String>>,
    /// How the stop went, once it has run.
    pub(in crate::fleet) stopped: Option<Result<(), String>>,
    /// The session from before the stop is the one running.
    pub(in crate::fleet) not_restarted: bool,
    /// `(checkout, session)`: what there is of the box, once looked at.
    pub(in crate::fleet) found: Option<(bool, bool)>,
    /// The box has been stopped, looked at and given its disk project: what follows is done to it.
    pub(in crate::fleet) settled: bool,
    pub(in crate::fleet) starting: Starting,
    /// What was asked of the box when this start began: a stop asked since ends it.
    pub(in crate::fleet) since: Since,
    /// Whether the board shows this start and keeps its failure: one that was asked for, and one a
    /// terminal makes of a box whose last start failed, whose reason it answers (SKEIN-2134).
    pub(in crate::fleet) shown: bool,
    pub(in crate::fleet) refresh: Option<MirrorRefresh>,
    /// Whether the box was given tokens for a route behind the broker.
    pub(in crate::fleet) broker: Option<bool>,
    /// The pid of the box's namespace and when it started.
    pub(in crate::fleet) anchor: (u32, u64),
    pub(in crate::fleet) notes: Vec<String>,
}

impl<'a> Start<'a> {
    pub(crate) fn of(
        kind: Kind,
        name: &'a Name,
        repo: Option<&'a Repo>,
        tell: &'a mut dyn FnMut(&str),
    ) -> Start<'a> {
        Start {
            kind,
            name,
            repo,
            branch: "",
            agent_command: "exec bash -l",
            purpose: Default::default(),
            tell,
            sandbox: fleet_sandbox(),
            fetch: crate::repos::fetch_mirror,
            before: None,
            stop: None,
            stopped: None,
            not_restarted: false,
            found: None,
            settled: false,
            starting: Starting::unrecorded(),
            since: Since::now(name),
            shown: kind.asked(),
            refresh: None,
            broker: None,
            anchor: (0, 0),
            notes: Vec::new(),
        }
    }

    /// Run the start, and answer what the person must be told that it did not print
    /// ([`start_box`]).
    pub(crate) fn run(mut self) -> Result<Vec<String>, String> {
        // First, so a fenced fleet writes nothing to a volume that is not its own.
        crate::fence::ensure_may_start(&skein_home()).map_err(|why| self.told(why))?;
        self.shown |= self.kind == Kind::Reopened && start_failure_now(self.name).is_some();
        if self.shown {
            self.starting = Starting::begin(self.name);
            self.starting.quiet = !self.kind.asked();
        }
        let act = match self.kind {
            Kind::Reopened => crate::operation::BoxLifecycle::Relaunch,
            _ => crate::operation::BoxLifecycle::Start,
        };
        let mut out = performing(act, || self.admit().and_then(|()| self.walk()));
        let stopped = out.is_err() && self.since.stopped();
        if stopped {
            out = self.end_what_it_left().and(out);
        }
        match &out {
            Ok(()) => forget_start_failure(self.name),
            Err(why) if stopped && *why == stopped_meanwhile(self.name) => {
                remember_first_start_stopped(self.name);
                return out.map(|()| Vec::new());
            }
            Err(why) if self.failure_is_kept() => {
                remember_start_failure(self.name, why);
                // After the reason, which clears any older step: a failure refused before the
                // first step has none, rather than the last start's.
                if let Some(step) = self.starting.step.get() {
                    remember_failed_step(self.name, step);
                }
            }
            Err(_) => {}
        }
        match out {
            Ok(()) => Ok(for_the_person(self.name)
                .into_iter()
                .chain(self.notes)
                .collect()),
            Err(why) => Err(self.told(why)),
        }
    }

    /// What a start that a stop ended still has to end: the session of a box it had not recorded yet,
    /// which nothing else would find ([`end_unrecorded_session`]). A recorded box's is the stop's own
    /// to end. Fails with [`stopped_meanwhile`] when nothing is left, whatever the start had failed
    /// with, since a command that is ended says only that.
    fn end_what_it_left(&self) -> Result<(), String> {
        if self.settled && crate::place::place_recorded_at(self.name).is_none() {
            end_unrecorded_session(&self.fleet(), self.name)?;
        }
        Err(stopped_meanwhile(self.name))
    }

    /// Whether the board is to say this start failed.
    fn failure_is_kept(&self) -> bool {
        match (self.kind, &self.stopped) {
            (Kind::Asked, _) => true,
            // Not a failed start while the box runs as it did: once its session ends by itself the
            // row would read as failed for this (SKEIN-2062). Whoever asked is told.
            (Kind::Restart, None) => fleet_liveness().get(self.name.as_str()) != Some(&true),
            (Kind::Restart, Some(_)) => !self.not_restarted,
            // Of a box that was only stopped, no more than one left running without something
            // (SKEIN-1922): before that the terminal says it, and the box is as down as it was.
            (Kind::Reopened, _) if self.shown => true,
            (Kind::Reopened, _) => self.starting.step.get().is_some_and(StartStep::box_is_up),
            // Its box is in no list here. The machine that sent the job is told, and keeps it with
            // the job (`remotejob::FarJob::why`).
            (Kind::Visiting, _) => false,
        }
    }

    /// `why` this start failed, with what a restart did to the box before it.
    fn told(&self, why: String) -> String {
        let name = self.name;
        match (self.kind, &self.stopped) {
            _ if self.not_restarted => why,
            (Kind::Restart, None) => {
                format!("{name} was not restarted, and nothing in it was stopped: {why}")
            }
            (Kind::Restart, Some(Ok(()))) => {
                format!("{name} was stopped, and starting it again failed: {why}")
            }
            (Kind::Restart, Some(Err(stop))) => {
                format!("{name} did not stop cleanly ({stop}), and starting it again failed: {why}")
            }
            _ => why,
        }
    }

    /// What refuses a start on what skein knows of the box already, so a refusal costs nothing and
    /// leaves nothing half-made; and, for one that goes on, the box's repo and counts.
    fn admit(&mut self) -> Result<(), String> {
        refuse_a_repurpose(self.name, self.purpose)?;
        if self.kind == Kind::Visiting {
            return Ok(()); // of no repo here, and covered as what it is
        }
        refuse_if_uncovered(self.name)?;
        let Some(repo) = self.repo else { return Ok(()) };
        // Read as the registry has it now (SKEIN-1657).
        crate::repos::refuse_if_archived(&repo.id, self.name)?;
        if !self.kind.asked() {
            return Ok(());
        }
        // The repo this box is started from, frozen the first time it is started (rebuild 0.3). A box
        // the create route admitted already has it; one made with `skein start` alone, or made before
        // the record existed, gets the answer it is starting under — the prefix rule's — so a repo
        // with a longer matching id registered later cannot take it over.
        //
        // Only when the prefix rule's answer IS the repo being started, because the record is what
        // `repos::repo_for_box` reads first (SKEIN-1649) and so decides the box's cover. A box whose
        // name matches no repo was just let through `refuse_if_uncovered` as UNCOVERED, by somebody's
        // `--uncovered`; recording the repo it was handed here would turn it into a covered box of
        // that repo behind the check that was asked, and make the refusal and the box disagree.
        //
        // A name with no record and no box is a box `skein start` is making, so it begins with
        // nothing an earlier box of the name was given, as an admitted one does.
        if names::recorded_repo(self.name)?.is_none() {
            if names::name_taken(self.name) == Ok(false) {
                disk::begin_new_box(self.name)?;
            }
            if repo_for_box(self.name)?.is_some_and(|by_name| by_name.id == repo.id) {
                names::record_repo(self.name, &repo.id)?;
            }
        }
        Ok(())
    }

    /// Refuse to go on once the box's repo is archived, which a move to another machine does too.
    ///
    /// Asked before the launch and again once the box is up (SKEIN-2164), since minutes can pass
    /// between [`Self::admit`] and the one, and an archive stops only what it finds running: it writes
    /// the flag and then looks, and this start is up and then looks, so one of the two sees the other.
    fn unless_archived(&self) -> Result<(), String> {
        match self.repo {
            Some(repo) => crate::repos::refuse_if_archived(&repo.id, self.name),
            None => Ok(()),
        }
    }

    fn walk(&mut self) -> Result<(), String> {
        for step in steps() {
            if step.not_for.iter().any(|(kind, _)| *kind == self.kind) {
                continue;
            }
            if self.since.stopped() {
                return Err(stopped_meanwhile(self.name));
            }
            if !step.before_stop && !self.settled {
                if self.found.is_none() {
                    self.stop_and_look()?;
                }
                self.adopt_disk();
                self.settled = true;
            }
            self.starting.reached(self.name, step);
            (step.run)(self)?;
        }
        Ok(())
    }

    /// Stop the box, if this is a restart, and see what there is of it. A failed stop is not the
    /// start's failure: a box whose session is already gone must still be startable.
    ///
    /// A launch that died partway leaves a checkout, and sometimes a live session, behind. The start
    /// carries on from there rather than demand the box be destroyed: cloning is the only step that
    /// is not idempotent, and it is also the only one whose work a repeat would throw away.
    fn stop_and_look(&mut self) -> Result<(), String> {
        let name = self.name;
        if let Some(stop) = self.stop {
            let done = stop();
            if let Err(why) = &done {
                (self.tell)(&format!(
                    "{name} did not stop cleanly ({why}); starting it anyway"
                ));
            }
            self.stopped = Some(done);
        }
        let (tree, mut session) = box_progress(&self.fleet(), name)?;
        if session && crate::place::place_recorded_at(name).is_none() {
            (self.tell)(&format!(
                "{name} has a session an earlier start left before it was recorded, so nothing can \
                 enter it; it is being ended and {name} started again"
            ));
            end_unrecorded_session(&self.fleet(), name)?;
            session = false;
        }
        self.found = Some((tree, session));
        Ok(())
    }

    /// Put the box in its own disk project (SKEIN-1521), whichever way it is started: a new box
    /// before anything is written in it, so its clone is charged to it as it lands, and one made
    /// before its volume kept projects, or moved to another, while nothing in it writes. A box whose
    /// session is kept is left for the next start that finds it stopped. No answer stops the start.
    fn adopt_disk(&mut self) {
        if self.found.is_some_and(|(_, session)| session) {
            return;
        }
        if let Some(why) = adopt_disk(self.name) {
            (self.tell)(&why);
        }
    }

    /// Say `line`, which begins `skein: `, where the person watching this start reads it.
    fn say(&mut self, line: &str) {
        (self.tell)(line.strip_prefix("skein: ").unwrap_or(line));
    }

    /// Give the box the tokens it may hold, in the kind its route takes. One opened again keeps
    /// those it has, since somebody is waiting for it and GitHub can take seconds to give new ones:
    /// who opened it has them refreshed once it is up ([`Opened::Again`]).
    fn place_tokens(&mut self) {
        let problems = match self.kind {
            Kind::Reopened => crate::gitgate::fit_tokens_to_route(self.name),
            _ => tokens_placed(self.name),
        };
        for problem in problems {
            self.say(&no_write_token_yet(self.name, &problem));
        }
    }

    fn fleet(&self) -> Place {
        sandbox_itself(&self.sandbox)
    }

    /// Wait for the refresh begun with the start, if it has not been waited for.
    fn mirrored(&mut self) -> Result<(), String> {
        match self.refresh.take() {
            Some(refresh) => refresh.wait(self.name, &self.starting, &self.since),
            None => Ok(()),
        }
    }

    /// The branch a checkout of `repo` starts from, read off its mirror only once that is refreshed
    /// (SKEIN-407): asked while the refresh is still writing it, a configured base made since the
    /// last start reads as absent, and the box is cloned onto the remote's default without a word.
    pub(crate) fn base(&mut self, repo: &Repo) -> Result<String, String> {
        self.mirrored()?;
        Ok(base_branch(repo))
    }

    /// What a restart that finds the session from before its stop still running fails with.
    fn still_running(&mut self) -> String {
        self.not_restarted = true;
        let why = match &self.stopped {
            Some(Err(why)) => why,
            _ => "the stop reported no error, and the session it was to end is still there",
        };
        format!(
            "{} could not be stopped, so it is still running as it was: {why}",
            self.name
        )
    }

    /// Whether the session at this anchor is the one that was there before a restart's stop. A
    /// record from before anchors were stamped has only its pid to go by.
    fn is_from_before(&self, ns_pid: u32, generation: &str, ns_start: u64) -> bool {
        self.before.as_ref().is_some_and(|was| {
            let stamped = !was.generation.is_empty() && was.ns_start != 0;
            was.ns_pid == ns_pid
                && (!stamped || (was.generation == generation && was.ns_start == ns_start))
        })
    }

    /// **The record of the box this start has just launched**: the one place it is written from.
    fn placement(
        &self,
        spec: &BoxSpec,
        said: &str,
        (ns_pid, generation, ns_start): (u32, String, u64),
    ) -> Result<PlaceRecord, String> {
        let name = self.name;
        let before = shared_record(name);
        Ok(PlaceRecord {
            sandbox: self.sandbox.clone(),
            ns_pid,
            home: match (&before, self.kind) {
                (Some(before), Kind::Reopened) => before.home.clone(),
                _ => sandbox_home(&self.fleet())?,
            },
            tree: format!("{}/tree", box_root(name)),
            sock: box_sock(name),
            generation,
            ns_start,
            launcher: launcher_from_launch(said),
            ceiling: ceiling_said(name),
            scoped: Some(true),
            exposure: Some(spec.exposure().spelled().to_string()),
            signals: signals_said(name),
            versions: Some(spec.versions.clone()),
            born: Some(spec.born(name)),
            // The kit the box last finished provisioning with, if any, until this start's has run
            // ([`record_provisioned_kit`], SKEIN-1923).
            kit: before.and_then(|r| r.kit),
            // The caller's, because this is where the answer is decided: [`refuse_a_repurpose`]
            // stops it being decided differently for a name that has a record.
            purpose: self.purpose,
            // Kept only for a box started before `born` was.
            telemetry: None,
            walls: None,
        })
    }
}

fn fleet(s: &mut Start) -> Result<(), String> {
    let Some(repo) = s.repo else {
        return ensure_fleet(&s.sandbox);
    };
    let name = s.name;
    // The mirror's refresh starts NOW and is waited for at the mirror step (SKEIN-407): it is a
    // host-side `git fetch` that runs for as long as it goes on moving, and bringing the fleet into
    // line is sandbox crossings of its own minute or more, and the two share nothing.
    s.refresh = Some(MirrorRefresh::begin(repo, s.fetch));
    // This refreshes the launcher and the docker config before anything starts a box under them. On
    // a sandbox that is asleep or busy it is where the first minute goes.
    eprintln!("skein: bringing {} into line with this build…", s.sandbox);
    fleet_in_line(s)?;
    // The store is a HOST path used verbatim inside the sandbox, so this is the one precondition
    // worth paying a round-trip for: unreachable, every later step still "succeeds" and the box
    // comes up with no hooks and no probe — the failure this whole path is least able to see.
    let probe = format!("test -d {} && echo ok", sh_quote(&repo.store));
    let seen = s.fleet().exec(&probe, Duration::from_secs(20));
    match seen.is_ok_and(|out| out.trim() == "ok") {
        true => Ok(()),
        false => Err(store_not_seen(name, repo)),
    }
}

/// [`ensure_fleet_steps`], which is every box's and not this start's alone: a start that is stopped
/// leaves it to finish.
fn fleet_in_line(s: &Start) -> Result<(), String> {
    let (says, said) = std::sync::mpsc::channel::<String>();
    let sandbox = s.sandbox.clone();
    let work = move || {
        ensure_fleet_steps(&sandbox, &|words| {
            let _ = says.send(words.to_string());
        })
    };
    let doing = || {
        for words in said.try_iter() {
            s.starting.doing_now(s.name, &words);
        }
    };
    let running = Shared::begin("fleet-in-line", work)
        .map_err(|e| format!("skein could not start a thread to bring the fleet into line: {e}"))?;
    match running.unless_stopped(&s.since, doing) {
        None => Err(stopped_meanwhile(s.name)),
        Some(Ok(done)) => done,
        Some(Err(panic)) => std::panic::resume_unwind(panic),
    }
}

/// Wait for the mirror's refresh, unless nothing of this start turns on it: a box that has its
/// checkout clones nothing, and a restart of it is not held for as long as GitHub takes to answer or
/// to be given up. The refresh goes on by itself, and [`Start::base`] still waits for it should the
/// checkout be gone by the clone. A repo that lives only on this machine is always waited for: the
/// guard over its master copy runs there and may refuse the start.
fn mirror(s: &mut Start) -> Result<(), String> {
    let checkout = std::path::Path::new(&box_root(s.name)).join("tree/.git");
    if checkout.exists() && !s.repo.is_some_and(|repo| repo.machine_only) {
        return Ok(());
    }
    s.mirrored()
}

/// The refusal of a box whose repo's store the fleet's machine cannot see.
///
/// It states the diagnosis, which is its own, and delegates the remedy to
/// [`fleet_lifecycle_refusal`], the sentence the cockpit's rebuild and the CLI's resize print
/// (SKEIN-707): the create line there is rendered from this installation's mounts, and this repo's
/// store is in them the moment it is registered.
fn store_not_seen(name: &Name, repo: &Repo) -> String {
    let cannot_see = format!(
        "the fleet {} cannot see {}, so box {name} would come up with no store.",
        crate::place::Way::here().machine,
        repo.store
    );
    // Where a directory can be shown to the machine as it is, that is the fix, and nothing is made
    // again.
    if let Some(show) = crate::place::Way::here().show_dir {
        return format!("{cannot_see}\n{}.", show(&repo.store));
    }
    format!(
        "{cannot_see}\n\
         Host paths are mounted when the sandbox is created, and this repo was registered after \
         that — a repo whose store is under the workspace lands on a path that is already \
         mounted, one pointed somewhere else does not.\n\
         The create line below is rendered from this installation's mounts and so includes \
         {store}, which is what makes remaking the sandbox the fix rather than a coincidence.\
         \n\n{how}",
        store = repo.store,
        how = fleet_lifecycle_refusal("rebuild", true),
    )
}

fn clone(s: &mut Start) -> Result<(), String> {
    let (Some(repo), name) = (s.repo, s.name) else {
        return Ok(());
    };
    let has_tree = s.found.is_some_and(|(tree, _)| tree);
    let source = clone_source(repo);
    // Every repo needs this now, not only an adopted one: the clone comes from the mirror, so
    // `git clone` sets `origin` to a path on the volume, and a box that pushed there would push
    // into skein's own mirror instead of the repo it came from.
    let upstream = crate::repos::repo_origin_url(repo).unwrap_or_default();
    if has_tree {
        eprintln!("skein: {name} already has a checkout; keeping it");
        // Every box cloned before origin was re-pointed still pushes at the host, and they are not
        // going to be re-cloned to fix it. Guarded on origin still *being* what it cloned from, so a
        // box whose remote someone set deliberately keeps it.
        if !upstream.is_empty() {
            for did in repair_origin(name, &source, &upstream) {
                eprintln!("skein: {did}");
            }
        }
        if let Some(why) = crate::gitgate::follow_checkout(name) {
            eprintln!("skein: {why}");
        }
        return Ok(());
    }
    let base = s.base(repo)?;
    let script = clone_script(name, &source, &base, s.branch, &upstream);
    let script = confined_clone(name, &source, &script);
    let fleet = s.fleet();
    s.since
        .ending(|| fleet.exec(&script, Duration::from_secs(600)))
        .map(drop)
}

/// What the box is given before its session, which reads it as it starts. Failures are said and not
/// fatal: a box that cannot push its own repo yet, or is missing a rule, is still worth starting.
fn credentials(s: &mut Start) -> Result<(), String> {
    let name = s.name;
    // The route the launcher is about to be given, first, so the tokens placed for it are the kind
    // that work on it (SKEIN-2024): placeholders only for a box about to run behind the broker. A
    // box whose session is kept keeps the route its launcher left.
    if s.found.is_some_and(|(_, session)| !session) {
        let home = skein_home();
        let spec = super::super::spec::gh_broker(name);
        if let Err(why) = crate::ghbroker::expect_route(&home, name.as_str(), &spec) {
            eprintln!("skein: {name}: could not record its GitHub route ({why})");
        }
        s.broker = Some(crate::ghbroker::routed(&home, name.as_str()));
    }
    // git and `gh` in the box read the placed file on every call (SKEIN-1332), so a token placed
    // after the launch would leave the box's first turn — the one most likely to push — with only
    // the read credential until it lands.
    s.place_tokens();
    // The keeper reads `$SKEIN_STATE/rules.jsonl` when its first session starts, and a box made
    // after a repo-wide rule, or one for every box, was set has none of them there until something
    // copies them in (SKEIN-1645). A read of its rules catches it up again — but only a read
    // somebody makes, the box's Rules tab, so the sentence names it.
    if let Err(why) = crate::box_rules::catch_up(name) {
        s.say(&rules_not_caught_up(name, &why));
    }
    Ok(())
}

/// Have the box's session running and recorded: the one found, or a new one.
fn launch(s: &mut Start) -> Result<(), String> {
    let name = s.name;
    let kept = if s.found.is_some_and(|(_, session)| session) {
        (s.tell)(&format!("{name} already has a live session; keeping it"));
        // A restart whose stop failed, over a session the box's record does not address: the one
        // it could not end.
        Some(
            adopt_anchor(&s.sandbox, name).map_err(|why| match s.stopped {
                Some(Err(_)) if s.before.is_some() => s.still_running(),
                _ => why,
            })?,
        )
    } else {
        s.unless_archived()?;
        // From the launch to the record, settled however it ends (SKEIN-1893): the sweep is wrong
        // the moment the launcher runs, and the provisioning after it takes minutes.
        performing(crate::operation::BoxLifecycle::Relaunch, || new_session(s))?
    };
    // A session kept is the box its record names (`adopt_anchor` refuses any other), and that record
    // says which launcher and spec it was started with, which this start does not know (SKEIN-2061).
    if let Some((ns_pid, generation, ns_start)) = kept {
        if s.is_from_before(ns_pid, &generation, ns_start) {
            return Err(s.still_running());
        }
        s.anchor = (ns_pid, ns_start);
    }
    Ok(())
}

/// Launch the box and record it. Answers another start's anchor when that start brought the box up
/// since this one looked.
fn new_session(s: &mut Start) -> Result<Option<(u32, String, u64)>, String> {
    let name = s.name;
    if s.kind == Kind::Reopened {
        // The launcher first: a sandbox keeps whichever copy was installed when it was last brought
        // into line, and one that cannot parse what this skein passes it exits before tmux, on every
        // attach. [`heal_fleet`] does this at server start; here it also covers a sandbox that was
        // asleep then.
        if let Err(e) = install_launcher(&s.sandbox) {
            (s.tell)(&launcher_not_refreshed(&s.sandbox, name, &e));
        }
    }
    if s.kind.asked() {
        // Two minutes' budget, and the launcher covers the mounts, makes the cgroup and starts tmux
        // before it reports, so there is nothing to see until it is done.
        eprintln!("skein: starting {name}'s session and its isolation…");
    }
    let fleet = s.fleet();
    let spec = BoxSpec::for_box(name, s.tell)?;
    let script = spec.render(name, "skein-shell", s.agent_command);
    let launched = s
        .since
        .ending(|| fleet.exec(&script, step_limit(Duration::from_secs(120))));
    let said = match launched {
        Ok(said) => said,
        // Another start brought the box up since this one looked. If it is the box this start would
        // have made, that is what was asked for (SKEIN-2059), and the rest goes on as it does over a
        // session that was already there.
        Err(why) if why.contains(boxstart::ALREADY_RUNNING) => {
            // On whatever launcher: asked first, since the one below takes only a current box.
            let before = s.before.as_ref();
            if before.is_some_and(|b| matches!(session_reach(&fleet, name, b), Ok(Reach::Current)))
            {
                return Err(s.still_running());
            }
            let Some(record) = up_as_a_start_leaves_it(&fleet, name) else {
                return Err(why);
            };
            (s.tell)(&format!(
                "{name} was started by another start meanwhile; keeping it"
            ));
            return Ok(Some((record.ns_pid, record.generation, record.ns_start)));
        }
        Err(why) => return Err(why),
    };
    // Before the anchor is even read: what the start has to say is about the box someone is starting
    // right now, and what follows takes minutes.
    spec.tell_notice(name, s.tell);
    // The launcher's answer, against what the tokens were placed for: one that could not give the
    // box the broker's key or CA routes it direct, and its placeholders are placed again as tokens
    // now rather than at the next refresh.
    if let Some(expected) = s.broker {
        if !crate::ghbroker::settle_route(&skein_home(), name.as_str(), expected) {
            s.place_tokens();
        }
    }
    let ns_pid = anchor_from_launch(&said)?;
    let (generation, ns_start) = stamp_anchor(&s.sandbox, name, ns_pid)?;
    record_place(
        name,
        &s.placement(&spec, &said, (ns_pid, generation, ns_start))?,
    )?;
    s.anchor = (ns_pid, ns_start);
    if let Err(archived) = s.unless_archived() {
        end_session(&fleet, name, &shared_record(name).unwrap_or_default())
            .map_err(|why| format!("{archived} Its session came up meanwhile, and {why}"))?;
        return Err(archived);
    }
    if s.kind == Kind::Reopened {
        // That the session was gone, and not why: a cycled sandbox is the common cause, and a killed
        // server or an OOM'd box reach here identically.
        (s.tell)(&format!(
            "{name} had no live session, so it was restarted (its work is untouched)"
        ));
    }
    Ok(None)
}

fn provision(s: &mut Start) -> Result<(), String> {
    let name = s.name;
    // A box with no registered repository has no store to provision from — it can only be here
    // because someone allowed it uncovered — so it keeps what its last provisioning wrote.
    let Some(repo) = s.repo else {
        (s.tell)(&format!(
            "{name} belongs to no registered repository, so its kit was not run for this start; it \
             keeps the settings and hooks its last provisioning gave it"
        ));
        return Ok(());
    };
    // The launch spec is how the provisioning script learns the box's runtime, and its branch when it
    // was started on one; an empty branch is a box made on the base, which the kit leaves where the
    // clone put it. A spec already there is kept, and a box only opened again was asked for no branch.
    if s.kind.asked() && launch_spec(name).is_none() {
        write_launch_spec_for_agent(name, s.branch, &agent_for_box(name))?;
    }
    let (starting, tell) = (&s.starting, &mut *s.tell);
    s.since.ending(|| {
        provision_box(name, &repo.store, tell, &|words| {
            starting.doing_now(name, words)
        })
    })?;
    record_provisioned_kit(name, s.anchor.0, s.anchor.1, s.tell);
    Ok(())
}

/// The box's committer and its conversation, at every whole start: a private HOME begins with no
/// committer, and a conversation left under another sandbox's slug would start the agent on an empty
/// transcript. Both are idempotent.
fn ready(s: &mut Start) -> Result<(), String> {
    let name = s.name;
    let boxed = place_of(name).ok_or_else(|| {
        format!("box {name} was not placed, so this start stopped: it needs starting again")
    })?;
    let (who, email) = box_identity(name);
    let unread = crate::gitgate::box_identity_unread(name);
    s.notes
        .extend(match unread && (who.is_empty() || email.is_empty()) {
            true => Some(format!(
                "note: skein cannot read your GitHub identities, so {name} commits as whoever its \
                 last start set, and as nobody if this is its first. Restart it once they can be read"
            )),
            false => no_committer_note(name, &who, &email),
        });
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
    Ok(())
}

/// Steps a test puts in place of [`STEPS`], for the starts its own thread makes.
#[cfg(test)]
pub(crate) mod in_place {
    use super::*;

    thread_local! {
        pub(super) static STEPS: std::cell::Cell<Option<&'static [StartStep]>> =
            const { std::cell::Cell::new(None) };
    }

    fn copied() -> impl Iterator<Item = StartStep> {
        super::STEPS.iter().map(|s| StartStep { ..*s })
    }

    /// The list with `step` added at its end, while `run` runs.
    pub(crate) fn with_one_more<T>(step: StartStep, run: impl FnOnce() -> T) -> T {
        with(copied().chain([step]).collect(), run)
    }

    /// The list with `step` added before the others, while `run` runs.
    pub(crate) fn with_one_first<T>(step: StartStep, run: impl FnOnce() -> T) -> T {
        with([step].into_iter().chain(copied()).collect(), run)
    }

    fn with<T>(steps: Vec<StartStep>, run: impl FnOnce() -> T) -> T {
        STEPS.with(|s| s.set(Some(Box::leak(steps.into_boxed_slice()))));
        let out = run();
        STEPS.with(|s| s.set(None));
        out
    }
}
