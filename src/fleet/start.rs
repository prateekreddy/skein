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
fn forget_turn_state(repo: &Repo, name: &str) {
    let status = std::path::Path::new(&repo.store).join("status");
    for file in [
        format!("{name}.json"),
        format!("{name}.mod.json"),
        // What the last session's shell said of its agent process (SKEIN-1678): an old exit would
        // read `ended` on the new box until its own agent session is made.
        format!("{name}.agent.json"),
        format!("{name}.agents"),
    ] {
        let _ = std::fs::remove_file(status.join(file));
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
    format!(
        // The shared ceilings ride in the environment rather than as an eighth positional, because
        // the launcher already installed in a running sandbox does not know about them: a new
        // argument would be read as part of the command, and every box restart would fail until
        // something reinstalled the script. An old launcher ignores an environment variable.
        // `SKEIN_BOX_REPO` rides in the environment for the same reason as the
        // ceilings above, and it is not a stylistic one: a launcher already installed in a running
        // sandbox would read an eighth positional as part of the command, and every box restart
        // would fail until something reinstalled the script. An old launcher ignores an env var.
        "SKEIN_FLEET_LIMITS={fleet_q} SKEIN_FLEET_GUARANTEES={guard_q} \
         SKEIN_CGROUP_ROOT={cgroup_q} SKEIN_BOX_REPO={repo_q} \
         SKEIN_BOX_PRIVILEGED={priv_q} SKEIN_MODEL_SCRATCH={scratch_q} \
         SKEIN_FLEET_MOUNTS={mounts_q} SKEIN_BOX_STORE={store_q} SKEIN_BOX_MASTER={master_q} \
         SKEIN_BOX_TELEMETRY={telemetry_q} \
         SKEIN_FLEET_NAME={fleetname_q} SKEIN_BOX_VERSIONS={versions_q} {kinds_env}\
         SKEIN_BOX_VISITING={visiting_q} SKEIN_BOX_TOOLS={tools_q} \
         {launcher} {name_q} {root_q} {pid_q} {session_q} {state_q} {limits_q} bash -lc {cmd_q}",
        launcher = sh_quote(&box_session_path()),
        // The cgroup tree every write the launcher makes is under (SKEIN-1842). The launcher has no
        // default and skips its cgroup writes without one, so a test's pinned root is the only tree
        // a test launch can reach.
        cgroup_q = sh_quote(&crate::util::cgroup_root()),
        // Where the agent in this box keeps its model scratch, as a path relative to the box's own
        // HOME — the launcher joins the two, because only the shell inside the namespace can name
        // that HOME. [`MODEL_SCRATCH`] is the definition; this is the box's copy of the same rule
        // the model call and the login terminal run on, and the value travels rather than the path
        // being spelled out a second time in the shell script (SKEIN-289).
        //
        // In the environment for the same reason as everything above it: a launcher already
        // installed in a running sandbox would read an eighth positional as part of the agent
        // command. Unset, the launcher exports nothing and the box is exactly where it was.
        scratch_q = sh_quote(MODEL_SCRATCH),
        // The mount set the launcher cannot learn for itself, and the two paths out of it this box
        // is entitled to. The launcher covers every mount and binds these back — an inversion, not
        // a list of things to hide, because a repo's `store` is an arbitrary host path chosen at
        // repo-add time (the old `--store` took one, and such a store still mounts) and no rule written over one root reaches
        // `/home/you/code/thing`.
        //
        // Empty when there is no repo for this box, and that is the safe direction: the box gets a
        // covered view with nothing bound back rather than an uncovered one.
        mounts_q = sh_quote(&mount_manifest(name, tell)),
        store_q = sh_quote(&repo_for_box(name).map(|r| r.store).unwrap_or_default()),
        // The third path a box may be entitled to, and only a box of a repo that lives only on
        // this machine is (SKEIN-1660): its repo's master copy, which is `origin` in its checkout,
        // bound back read-write through the same cover. Empty for every other box. No box is
        // given a mirror, its own repo's included: skein runs git in those.
        master_q = sh_quote(&crate::repos::box_master_copy(name)),
        // Whether Claude Code's built-in `telemetry` plugin may run in this box, which the launcher
        // turns into `enabledPlugins["telemetry@builtin"]` in the box's own user settings
        // (SKEIN-1225). In the environment for the same reason as everything above it. `0` unless
        // the fleet's setting switched it on (`config::telemetry_plugin_allowed`).
        telemetry_q = sh_quote(if crate::config::telemetry_plugin_allowed() {
            "1"
        } else {
            "0"
        }),
        // Off unless the file says otherwise, and an unreadable answer is off. The two directions
        // are not equal: guessing "privileged" hands one box every other box's credentials, and
        // guessing "not" costs the workshop box a restart after someone flips the switch.
        priv_q = sh_quote(if box_is_privileged(name) { "1" } else { "0" }),
        repo_q = sh_quote(&crate::gitgate::box_repo_slug(name)),
        name_q = sh_quote(name),
        root_q = sh_quote(&box_root(name)),
        pid_q = sh_quote(&box_pidfile(name)),
        session_q = sh_quote(session),
        state_q = sh_quote(&box_state(name)),
        limits_q = sh_quote(&box_limits()),
        fleet_q = sh_quote(&fleet_limits()),
        guard_q = sh_quote(&fleet_guarantees()),
        // The sandbox's own name, so a box can finish a sentence about the sandbox it lives in.
        //
        // A box cannot work this out for itself: `sbx` is not on its PATH and no sandbox
        // configuration is mounted into it (architecture §9.6 measured exactly that). The one place
        // the answer exists is out here, so it travels — in the environment, for the same reason as
        // every variable above it: a launcher already installed in a running sandbox would read a
        // new positional as part of the agent's command and every box restart would fail, where an
        // old launcher simply ignores a variable it does not know.
        //
        // What reads it is the git shim's blocked-egress hint (`src/box-session.sh`), which prints
        // `sbx policy allow network --sandbox <name>` for someone to paste unedited — the same
        // string `health::github_reach_line` builds on the host, from this same
        // `place::fleet_sandbox`, so the two surfaces cannot drift into naming different sandboxes.
        // Unset (an older launcher), the shim says it was not told the name rather than emitting an
        // empty `--sandbox `, which would look complete and not be.
        fleetname_q = sh_quote(&crate::place::fleet_sandbox()),
        // The agent CLI and Rust toolchain entries this box is to bind, `key=entry` apart
        // (SKEIN-1372): what each component has rolled out, and the box's repo's own toolchain.
        // Empty when nothing is rolled out, and then the launcher binds what it did before. The
        // launcher reports what it actually bound, and that is what the record keeps.
        versions_q = sh_quote(&super::versions::versions_env(
            &super::versions::wanted_versions(name),
        )),
        kinds_env = kinds_env(name),
        // A visiting box (SKEIN-1742, `repos::visiting`): `1` tells the launcher to give it no
        // login, no credential-proxy keys, no gateways, no peer network and no Docker socket, and
        // its tools area is named outright, since it has no store for the launcher to read the
        // repo's id out of. Both empty for every other box. In the environment for the reason
        // everything above is.
        visiting_q = sh_quote(if crate::repos::visiting::for_box(name).is_some() {
            "1"
        } else {
            ""
        }),
        tools_q = sh_quote(
            &crate::repos::visiting::for_box(name)
                .map(|v| v.repo_id)
                .unwrap_or_default()
        ),
        cmd_q = sh_quote(agent_command),
    )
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
fn mount_manifest(name: &str, tell: &mut dyn FnMut(&str)) -> String {
    if repo_for_box(name).is_none() {
        tell(&uncovered_box(name));
        return String::new();
    }
    let mut out = String::new();
    for mount in fleet_mounts_telling(tell) {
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
         \x20 `skein repos` lists the ids skein knows, and a box whose name starts with one of \
         them is covered with no further ceremony.\n\
         \x20 `skein add <git-url> --id <id>` registers the repository this box is for.\n\
         \n\
         To start it uncovered anyway, having read that, add --uncovered to the command you just \
         ran:\n\
         \x20 skein start {name} --uncovered   \u{2014} or skein attach {name} --uncovered\n\
         or, in the cockpit, turn on \"Start uncovered\" under Mount cover in {name}'s settings.\n\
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
/// This is the same rule, at the layer above, and `the_provisioning_budget_outlasts_the_script`
/// keeps the two in step by reading the script rather than trusting this comment.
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
/// genuinely broke. No id file (a per-VM sandbox, whose /tmp dies with it) falls back to the bare
/// names, which there still mean what they always did.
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
/// This runs the kit's own startup script — the same bytes sbx runs at startup in a `--clone`
/// sandbox — rather than a fleet-shaped reimplementation of it. Provisioning is a dozen steps and
/// most of them fail *quietly*: a box whose store never got linked looks perfectly healthy and
/// simply never reports. Two implementations of that would be two sets of ways to be silently dark.
///
/// Five env vars carry what the script cannot work out for itself in a shared sandbox, because
/// every signal it normally reads there belongs to the sandbox rather than to the box:
///   * `SKEIN_PROVISION` — say so explicitly, since `/run/sandbox/source` does not exist here;
///   * `SKEIN_BOX`       — the identity, or every box reads one launch spec and one boot report;
///   * `SKEIN_STORE`     — the repo's store, a directory inside the mounted workspace rather than
///     a mount of its own, so the script's scan would find nothing;
///   * `WORKSPACE_DIR`   — the box's checkout, which is not this process's cwd;
///   * `SKEIN_STATE`     — the box's host-only state directory, bound read-only into it and into
///     no other box, which is the one place the kit will restore a takeover's snapshot from
///     (SKEIN-1258). The repo's store is writable by every box of the repo, so a snapshot there
///     was whatever a box had made of it by the time the kit ran.
///
/// **Must run inside the box's namespace**, not the sandbox: it writes `~/.claude` and
/// `~/shared`, and outside the namespace those are the sandbox's, shared by every box.
pub fn provision_script(name: &Name, store: &str) -> String {
    format!(
        "SKEIN_PROVISION=1 SKEIN_BOX={name_q} SKEIN_STORE={store_q} WORKSPACE_DIR={tree_q} \
         SKEIN_STATE={state_q} bash {script_q}",
        name_q = sh_quote(name),
        state_q = sh_quote(&box_state(name)),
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
/// trust: the branch checkout and a handoff restore are each guarded by a marker in the clone's git
/// directory and happen once; the apt pass fires only for a missing `jq` or `tmux`; the store
/// entries are linked only where nothing is there yet; the settings merge adds a default only where
/// neither file sets one and rewrites the file only when the result differs; the exclude lines are
/// added only when absent. What a re-run does do is convert a `.claude` that is still the store's
/// own link — once, and exactly as SKEIN-1053 says a box is converted "at its next start".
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
        format!("box {name} was not placed, so this start stopped: run `skein start {name}` again")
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
                 no hooks or kit, so the board cannot see its turns. Run `skein restart {name}` \
                 to try again{}",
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
pub fn start_box(
    name: &Name,
    repo: &Repo,
    branch: &str,
    agent_command: &str,
    purpose: crate::place::Purpose,
) -> Result<Vec<String>, String> {
    // First, so a fenced fleet writes nothing to a volume that is not its own.
    crate::fence::ensure_owner(&skein_home(), false)?;
    // Whatever happened, the sweep's picture is now older than the act. On success there is a box
    // that was not there; on failure there may be a half-started one — and the caller is a person
    // who just pressed a button and is looking at the row.
    // On the board from this moment, as starting: a box being created has no placement until late
    // in the start, and until this it had no row at all for the minutes the clone takes (SKEIN-1580).
    let starting = Starting::begin(name);
    // What it settles is `BoxLifecycle::Start`'s declaration, the box's liveness and its disk: a
    // tree that was not there is there now.
    let out = performing(crate::operation::BoxLifecycle::Start, || {
        start_box_inner(name, repo, branch, agent_command, purpose, &starting)
    });
    // Kept, because the person who needs it is not looking at this terminal. Creating a box from the
    // cockpit runs `skein start` in a PTY; when it fails, that terminal closes, the browser
    // reconnects, and the fresh one has none of the output. What it said instead was "its last start
    // failed, and the error came from that run rather than from this terminal" — an admission that
    // the answer existed and had been thrown away.
    match &out {
        Ok(_) => forget_start_failure(name),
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
                 if it repeats, `skein doctor` on the host says why the sandbox is not answering."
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
/// [`start_in_progress`] believes it only while that process lives, and never past
/// [`STARTING_AT_MOST`] whatever the process table says, since a pid is reused.
///
/// It also says which [`StartStep`] the start is on, rewritten as each one begins, so the board can
/// show it and a start killed mid-way still says where it was.
struct Starting {
    path: Option<std::path::PathBuf>,
    /// When the start began, kept so a rewrite for the next step does not make it younger.
    at: String,
    /// The step under way; read back by [`start_box`] when the start fails.
    step: std::cell::Cell<Option<StartStep>>,
    /// What the step is doing this moment ([`StartView::now`]), cleared as each step begins.
    now: std::cell::RefCell<Option<String>>,
}

impl Starting {
    fn begin(name: &str) -> Starting {
        let mut starting = Starting {
            path: None,
            at: chrono::Utc::now().to_rfc3339(),
            step: std::cell::Cell::new(None),
            now: std::cell::RefCell::new(None),
        };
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
        let mut body = serde_json::json!({
            "pid": std::process::id(),
            "at": self.at,
        });
        if let Some(step) = self.step.get() {
            body["step"] = step.key().into();
        }
        if let Some(now) = self.now.borrow().as_deref() {
            body["now"] = now.into();
        }
        std::fs::create_dir_all(dir).is_ok()
            && crate::util::write_atomic(path, dir, body.to_string().as_bytes()).is_ok()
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

/// How long a start record is believed at most. Longer than any start's own budget adds up to (a
/// ten-minute clone, two for the session, provisioning's own), so it never cuts off a real start.
const STARTING_AT_MOST: i64 = 60 * 60;

fn starting_path(name: &str) -> Option<std::path::PathBuf> {
    valid_name(name).then(|| skein_home().join("starts").join(format!("{name}.starting")))
}

/// Whether a start of this box is running now: its record is there, the process that wrote it is
/// alive, and it is less than [`STARTING_AT_MOST`] old.
pub fn start_in_progress(name: &str) -> bool {
    let Some(text) = starting_path(name).and_then(|p| std::fs::read_to_string(p).ok()) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let young = v
        .get("at")
        .and_then(|a| a.as_str())
        .and_then(|a| chrono::DateTime::parse_from_rfc3339(a).ok())
        .is_some_and(|t| {
            (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds() < STARTING_AT_MOST
        });
    let alive = v
        .get("pid")
        .and_then(|p| p.as_u64())
        .is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists());
    young && alive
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
    let Ok(dir) = std::fs::read_dir(skein_home().join("starts")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let name = file
                .strip_suffix(".err")
                .or_else(|| file.strip_suffix(".starting"))?;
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
    let v = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    StartStep::parse(v.get("step")?.as_str()?)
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
    let v = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    Some(v.get("now")?.as_str()?.to_string())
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
    valid_name(name).then(|| skein_home().join("starts").join(format!("{name}.step")))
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

/// **Forget a start that failed, for a box that was never placed** (SKEIN-1627): its reason, its
/// step, and a start record whose process is gone. What removing a failed create's row means.
///
/// `Ok(true)` when there was a record to forget, `Ok(false)` when there was none. Refused while a
/// start of the name is running: that row is a box on its way, not a failure.
///
/// Touches only `$SKEIN_HOME/starts`, never the fleet: whether the name is placed is the caller's
/// question ([`crate::sandbox::destroy_box`] asks it first), and a placed box is destroyed by its
/// own teardown, which removes the checkout this cannot reach.
pub fn forget_failed_start(name: &str) -> Result<bool, String> {
    if !valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    if start_in_progress(name) {
        return Err(format!(
            "a start of {name} is running now, so there is no failed start to remove. Wait for it to \
             finish or fail."
        ));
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

/// When destroying a box began to clear its start records (SKEIN-760, 2501857e). A record older
/// than this, for a name that is not a box, cannot be told from what a destroy left behind.
const DESTROY_FORGETS_STARTS_SINCE: &str = "2026-12-14T17:59:44Z";

/// **Carry away the start records the fixes came too late for** (SKEIN-1919): skein-server runs
/// this once as it starts, beside `sweep_departed_tokens`. Three kinds, each by a rule the record
/// itself answers:
///
/// * **a name that is no box name at all** (`--help.err`): written by a skein from before
///   `valid_name` refused a leading `-` (b2e19aa8), when `skein start --help` started a box called
///   `--help`. No row can show it and no destroy can reach it, so nothing else ever would.
/// * **a reason older than the box's last success** ([`answered_since`]): a box placed and
///   running, whose failure a relaunch never forgot (SKEIN-1916). Already not believed; this
///   removes the file.
/// * **a name that is not a box, with a record from before [`DESTROY_FORGETS_STARTS_SINCE`]**.
///   Until then a destroy left a box's start records, so a failed start of a box that was later
///   destroyed reads, on the board and in its terminal, as a create that failed. Nothing on disk
///   tells the two apart: what a destroy leaves of a box is also what a failed create leaves of
///   one. The date does: from it on, a destroy forgets the records, so a record that is newer
///   belongs to a create that failed and that nobody has dismissed, and it stays.
///
/// Which names are boxes is `live_box_names`' answer, `forget_departed_box`'s own; when it cannot
/// be read, or reads as no boxes at all, the third kind is left for the next start rather than
/// judged on a register that is missing. A start running now keeps its records whatever they are.
///
/// One line per name, for the server's log.
pub fn sweep_stale_start_records() -> Vec<String> {
    let dir = skein_home().join("starts");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: std::collections::BTreeMap<String, Vec<std::path::PathBuf>> = Default::default();
    for entry in entries.flatten() {
        let Ok(file) = entry.file_name().into_string() else {
            continue;
        };
        let stem = [".err", ".step", ".starting"]
            .iter()
            .find_map(|suffix| file.strip_suffix(suffix));
        if let Some(stem) = stem {
            files
                .entry(stem.to_string())
                .or_default()
                .push(entry.path());
        }
    }
    let cut = chrono::DateTime::parse_from_rfc3339(DESTROY_FORGETS_STARTS_SINCE)
        .map(std::time::SystemTime::from)
        .ok();
    let live = super::disk::live_box_names()
        .ok()
        .filter(|names| !names.is_empty());
    let mut said = Vec::new();
    let mut gone = |name: &str, paths: &[std::path::PathBuf], why: &str| {
        let mut failed = Vec::new();
        for path in paths {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => failed.push(format!("{}: {e}", path.display())),
            }
        }
        said.push(match failed.is_empty() {
            true => format!("removed the start records of {name:?}: {why}"),
            false => format!(
                "the start records of {name:?} could not all be removed ({}); they are tried \
                 again at the next start",
                failed.join("; ")
            ),
        });
    };
    for (name, paths) in &files {
        if !valid_name(name) {
            gone(name, paths, "it is not a box name");
            continue;
        }
        if start_in_progress(name) {
            continue;
        }
        let answered: Vec<_> = paths
            .iter()
            .filter(|p| answered_since(name, p))
            .cloned()
            .collect();
        if !answered.is_empty() {
            // The step goes with the reason it belongs to, whatever its own time.
            let mut answered = answered;
            if answered
                .iter()
                .any(|p| Some(p) == start_failure_path(name).as_ref())
            {
                answered.extend(failed_step_path(name));
            }
            gone(
                name,
                &answered,
                "a later start or relaunch brought the box up",
            );
            continue;
        }
        let Some(live) = &live else { continue };
        let older = |p: &std::path::PathBuf| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .is_ok_and(|at| cut.is_some_and(|cut| at < cut))
        };
        if !live.contains(name) && paths.iter().all(older) {
            gone(
                name,
                paths,
                "it is not a box, and the record is from before a destroy cleared them",
            );
        }
    }
    said
}

/// Where the last failed start's reason is kept, per box.
///
/// Under `$SKEIN_HOME` rather than in the fleet, because a start that failed may never have reached
/// the sandbox — the commonest failure of all is not being able to see it.
fn start_failure_path(name: &str) -> Option<std::path::PathBuf> {
    valid_name(name).then(|| skein_home().join("starts").join(format!("{name}.err")))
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
fn what_to_look_at(why: &str) -> &'static str {
    if why.contains("was killed by") {
        return ". Nothing in the script failed — it was stopped from outside, so the fault is not \
                necessarily in this fleet; run it again and see whether it repeats before looking \
                for a cause";
    }
    if why.contains("did not finish in time") || why.contains("timed out") {
        return "; if it keeps timing out, something in the sandbox's apt is stuck and \
                `skein doctor` reports the substrate queue";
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

fn start_box_inner(
    name: &Name,
    repo: &Repo,
    branch: &str,
    agent_command: &str,
    purpose: crate::place::Purpose,
    starting: &Starting,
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
    if super::names::recorded_repo(name).is_none()
        && repo_for_box(name).is_some_and(|by_name| by_name.id == repo.id)
    {
        super::names::record_repo(name, &repo.id)?;
    }
    starting.reached(name, StartStep::Fleet);
    let sandbox = fleet_sandbox();
    // The mirror's refresh starts NOW and is waited for at the mirror step (SKEIN-407): it is a
    // host-side `git fetch` of up to 300 seconds, and bringing the fleet into line is sandbox
    // crossings of its own minute or more, and the two share nothing. See [`MirrorRefresh`].
    let refresh = MirrorRefresh::begin(repo, crate::repos::fetch_mirror);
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
    let fleet = own_sandbox(&sandbox);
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
        let how = fleet_lifecycle_refusal("rebuild", true);
        return Err(format!(
            "the fleet sandbox cannot see {store}, so box {name} would come up with no store.\n\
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
    let (has_tree, has_session) = box_progress(&fleet, name)?;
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
        fleet.exec(
            &clone_script(name, &source, &base, branch, &upstream),
            Duration::from_secs(600),
        )?;
    } else {
        eprintln!("skein: {name} already has a checkout; keeping it");
        // Every box cloned before origin was re-pointed still pushes at the host, and they are not
        // going to be re-cloned to fix it. Guarded on origin still *being* what it cloned from, so a box
        // whose remote someone set deliberately keeps it.
        if !upstream.is_empty() {
            let _ = fleet.exec(
                &origin_repair_script(name, &source, &upstream),
                Duration::from_secs(60),
            );
        }
    }
    // Before the session, not after: git and `gh` in the box read the placed file on every call
    // (SKEIN-1332), so a token placed afterwards would leave the box's first turn — the one most
    // likely to push — with only the read credential until it lands. Failures are reported and
    // not fatal: a box that cannot push its own repo yet is recoverable, a box that will not start
    // is not.
    starting.reached(name, StartStep::Credentials);
    for problem in crate::gitgate::refresh_tokens(name) {
        eprintln!("{}", no_write_token_yet(name, &problem));
    }

    // Before the session, for the reason the token is: the keeper reads `$SKEIN_STATE/rules.jsonl`
    // when its first session starts, and a box made after a repo-wide rule was set has none of the
    // repo's rules there until something copies them in (SKEIN-1645). Not fatal: a box missing a
    // rule is still worth starting, and a read of its rules catches it up again — but only a read
    // somebody makes, the box's Rules tab, so the sentence names it.
    if let Err(why) = crate::box_rules::catch_up(name) {
        eprintln!("{}", rules_not_caught_up(name, &why));
    }

    starting.reached(name, StartStep::Launch);
    let mut launched: Option<String> = None;
    if has_session {
        eprintln!("skein: {name} already has a live session; keeping it");
    } else {
        forget_turn_state(repo, name);
        // Two minutes' budget, and the same silence problem as the provisioning below: the launcher
        // covers the mounts, makes the cgroup and starts tmux before it reports, so there is nothing
        // to see until it is done.
        eprintln!("skein: starting {name}'s session and its isolation…");
        let out = fleet.exec(
            &session_script(name, "skein-shell", agent_command),
            Duration::from_secs(120),
        )?;
        // Before the anchor is even read: what the launcher has to say is about the box someone is
        // starting right now, and the next step is a clone-and-provision that takes minutes.
        say_what_the_launcher_said(&out);
        launched = Some(out);
    }

    // Two different questions, and reading the anchor unconditionally answered the wrong one on the
    // adoption branch: there, no launcher ran, so "the launcher reports it" reached nothing and the
    // only file left to read was the box's own — which the box writes.
    let (ns_pid, generation, ns_start) = match &launched {
        Some(out) => {
            let pid = anchor_from_launch(out)?;
            let (generation, start) = stamp_anchor(&sandbox, name, pid)?;
            (pid, generation, start)
        }
        None => adopt_anchor(&sandbox, name)?,
    };
    // Empty on the adoption branch, and correctly so: nothing launched, so nothing reported which
    // cover this namespace has, and the copy of `box-session.sh` on disk answers a different
    // question. An adopted box reads as running an older cover until it is restarted, which is the
    // only claim the evidence supports.
    let launcher = launched
        .as_deref()
        .map(launcher_from_launch)
        .unwrap_or_default();
    let ceiling = launched
        .as_deref()
        .map(limits_from_launch)
        .unwrap_or_default();
    // The kit the box last finished provisioning with, until the provision below finishes
    // (SKEIN-1923): a restart keeps its last record's, a first start has none.
    let kit_before = crate::place::shared_record(name).and_then(|r| r.kit);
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
            // `None` on the adoption branch for the reason `launcher` is empty there: nothing
            // launched, so nothing said what this namespace was born with. `None` is the third
            // answer and not a guess at either position (SKEIN-1331).
            scoped: launched.as_deref().and_then(scope_from_launch),
            exposure: launched.as_deref().and_then(exposure_from_launch),
            telemetry: launched.as_deref().and_then(telemetry_from_launch),
            signals: launched.as_deref().and_then(signals_from_launch),
            versions: launched
                .as_deref()
                .and_then(super::versions::versions_from_launch),
            // Not the kit the provision below runs (SKEIN-1327): that is written only once it has
            // run ([`record_provisioned_kit`], SKEIN-1923).
            kit: kit_before,
            // Threaded from the caller rather than defaulted, because this is the one place in
            // the tree where the answer is *decided* rather than copied: everything else that
            // builds a record is a fixture. The guard at the top of this function is what stops it
            // being decided a second, different way for a name that already has one.
            purpose,
        },
    )?;

    // The launch spec is how the provisioning script learns the box's runtime, and its branch when
    // it was started on one; an empty branch is a box made on the base, which the kit leaves where
    // the clone put it. The legacy path writes it while building the `sbx create` line; this path had no
    // equivalent. Never overwrite a restore's spec: that one also carries the handoff snapshot.
    starting.reached(name, StartStep::Provision);
    if launch_spec(repo, name).is_none() {
        write_launch_spec_for_agent(name, branch, repo, &agent_for_box(name))?;
    }

    provision_box(name, &repo.store, &mut say_on_stderr, &|words| {
        starting.doing_now(name, words)
    })?;
    record_provisioned_kit(name, ns_pid, ns_start, &mut say_on_stderr);
    starting.reached(name, StartStep::Ready);
    // The rest of this start still needs the placement, for the identity script below.
    let boxed = place_of(name).ok_or_else(|| {
        format!("box {name} was not placed, so this start stopped: run `skein start {name}` again")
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
    Ok(for_the_person(name))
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
         checkout and the other boxes' are still separate. Register its repository again (`skein \
         add <git-url> --id <repo-id>`, under the id the box's name starts with) and `skein \
         restart {name}` to cover it; `skein stop {name}` meanwhile keeps its checkout."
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
/// failed start wait up to 300 seconds to say why it failed would cost the person for nothing.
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
fn launcher_not_refreshed(sandbox: &str, name: &str, e: &str) -> String {
    format!(
        "could not refresh the launcher in {sandbox} ({e}); {name} starts with whichever \
         copy is already there. `skein restart {name}` refreshes it first, and stops saying why if \
         it still cannot."
    )
}

/// What a start says when it could not copy its repo's standing rules into the box (SKEIN-1823,
/// under SKEIN-752). The copy is [`crate::box_rules::catch_up`], and two things make it again: a
/// read of the box's rules, which the cockpit makes when its Rules tab is opened, and the next
/// start. Nothing makes it on a tick, so the sentence names both.
fn rules_not_caught_up(name: &str, why: &str) -> String {
    format!(
        "skein: {name} starts without its repo's standing rules ({why}). Opening its Rules tab in \
         the cockpit copies them in, and so does `skein restart {name}`; until then its agent \
         works without them."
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
    // `fleet_boxes` returns `None` in here by design, `?` turned that into "cannot tell", and the
    // caller reads that as "go ahead and try" — so a box whose start FAILED got no refusal at all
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
         Run `skein start {name}` on the host to try again.\r\n",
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
/// and sbx starts that itself). Never clones: a missing tree is a different problem and saying so is
/// more useful than silently rebuilding one. It does provision: the launch is a new start, and
/// [`provision_box`] says why a start without its kit is a box without its settings.
///
/// Everything it says to a person on the way — the launcher's `SKEIN_NOTICE` lines, and its own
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
    let Some(record) = shared_record(name) else {
        return Ok(()); // not skein's to start — see `absent_box_reason`
    };
    let fleet = own_sandbox(&record.sandbox);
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
        match session_reach(&fleet, name, &record)? {
            Reach::Current => return Ok(()),
            // Cannot prove whose the session is, and a working box placed before stamps existed
            // reads exactly like this — so never end it on a guess. The crossing's own refusal
            // names the fix (`skein restart`) without killing anything.
            Reach::Unprovable => return Ok(()),
            Reach::Orphan(why) => {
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
                    fleet.exec(&stop_script(name, &record), Duration::from_secs(30))
                })?;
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
    if !has_tree {
        return Err(format!(
            "box {name} has no checkout in {} — `skein start {name}` to build one",
            record.sandbox
        ));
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
    // From the launch to the record, settled however it ends (SKEIN-1893). The sweep becomes wrong
    // in the other direction the moment the launcher runs: a stale "dead" answer would send the
    // very next caller through this again, and a step after the launch that fails — the anchor
    // unread, the stamp refused, the record unwritten — leaves a new server the sweep has not
    // seen. A bare invalidate after the record was skipped on every one of those `?`s.
    let (ns_pid, ns_start) = performing(
        crate::operation::BoxLifecycle::Relaunch,
        || -> Result<(u32, u64), String> {
            let out = fleet.exec(
                &session_script_telling(name, "skein-shell", "exec bash -l", tell),
                Duration::from_secs(120),
            )?;
            for notice in notices_from_launch(&out) {
                tell(&notice);
            }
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
                    ceiling: limits_from_launch(&out),
                    scoped: scope_from_launch(&out),
                    exposure: exposure_from_launch(&out),
                    telemetry: telemetry_from_launch(&out),
                    signals: signals_from_launch(&out),
                    versions: super::versions::versions_from_launch(&out),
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
pub(super) fn box_progress(fleet: &Place, name: &Name) -> Result<(bool, bool), String> {
    let out = fleet.exec(&box_progress_script(name), Duration::from_secs(30))?;
    let out = out.trim();
    Ok((out.starts_with('1'), out.ends_with('1')))
}

/// The two questions as one script, so what crosses into the sandbox can be read without one.
fn box_progress_script(name: &Name) -> String {
    format!(
        "tree=0; sess=0; \
         [ -e {tree_q}/.git ] && tree=1; \
         {alive} && sess=1; \
         echo \"$tree$sess\"",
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

/// `SKEIN_BOX_KINDS` for [`session_script`]: the kinds of project the box's repo is, which decide
/// the caches the launcher points into the repo's tools area (SKEIN-1373). Empty when they cannot
/// be told, and the launcher then points every kind's caches there, as it did before kinds existed.
fn kinds_env(name: &Name) -> String {
    match box_kinds(name) {
        Some(kinds) => format!("SKEIN_BOX_KINDS={} ", sh_quote(&kinds.join(" "))),
        None => String::new(),
    }
}

/// The kinds whose download caches the launcher points into the repo's tools area, when there is
/// one: [`box_kinds`], or every kind in `repos::KINDS` when they cannot be told, which is how the
/// launcher reads an unset `SKEIN_BOX_KINDS`. What a clean listing calls moved follows this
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
    use crate::fleet::testkit::*;
    use crate::testutil::*;

    /// **A start hands an uncapped box's warning back to its caller, and nothing for a capped one**
    /// (SKEIN-1937): the launcher's `limits.state`, read through the crossing, is what decides.
    ///
    /// What would make this fail: the warning printed to the start's stderr again rather than
    /// handed back, which through the server is its log and reaches nobody; or a capped box given
    /// one.
    #[test]
    fn a_start_hands_an_uncapped_boxs_warning_back_and_nothing_for_a_capped_one() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let name = crate::util::Name::new("web-main").unwrap();
        let state = std::sync::Arc::new(std::sync::Mutex::new("uncapped no-limit-computed"));
        let said = state.clone();
        let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            argv.iter().any(|a| a.contains("limits.state")).then(|| {
                let line = *said.lock().unwrap();
                vec!["sh".into(), "-c".into(), format!("echo {line}")]
            })
        }));
        assert_eq!(
            for_the_person(&name),
            vec![uncapped_warning("web-main", "no-limit-computed")]
        );
        *state.lock().unwrap() = "capped 4G";
        assert_eq!(for_the_person(&name), Vec::<String>::new());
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
             with whichever copy is already there. `skein restart web-main` refreshes it first, \
             and stops saying why if it still cannot."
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
            "skein: web-main starts without its repo's standing rules (mkdir /x: denied). Opening \
             its Rules tab in the cockpit copies them in, and so does `skein restart web-main`; \
             until then its agent works without them."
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
            home.join("config.json"),
            serde_json::json!({ "fleet_sandbox": "skein-fleet" }).to_string(),
        )
        .unwrap();

        // Absent: no placement record, which is the whole of what skein has to go on.
        let why = absent_box_reason("PROJ-S6").expect("an absent box to be named as absent");
        assert!(why.contains("does not exist"), "{why}");
        assert!(why.contains("skein start PROJ-S6"), "no way forward: {why}");
        // And it does not claim to have asked something it cannot ask. The refusal used to be able
        // to cite `sbx ls`; a sentence offering evidence skein never gathered is the kind of
        // confident wrong answer this function exists to replace.
        assert!(
            !why.contains("sbx has no sandbox by that name"),
            "the refusal cites an `sbx ls` that was never run: {why}"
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
        // sbx answers, and has no sandbox by that name: the "box does not exist" branch.
        std::env::set_var("SKEIN_LS_CMD", "echo '[]'");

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

        std::env::remove_var("SKEIN_LS_CMD");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A start record lasts exactly as long as the start**, and is not believed past its process.
    ///
    /// What would make it fail: a record not removed when the start ends (the board reads
    /// `starting` for a box that is up or failed), or one believed after the process that wrote it
    /// is gone, or one too old to be a start.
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

        let path = starting_path("web-main").unwrap();
        let old = chrono::Utc::now() - chrono::Duration::seconds(STARTING_AT_MOST + 1);
        std::fs::write(
            &path,
            serde_json::json!({ "pid": std::process::id(), "at": old.to_rfc3339() }).to_string(),
        )
        .unwrap();
        assert!(
            !start_in_progress("web-main"),
            "a record older than any start was believed"
        );
    }

    /// **A start says which step it is on, and a failure keeps the step it stopped at**
    /// (SKEIN-1595), from records that agree with the reason beside them.
    ///
    /// What would make this fail: a step not written to the record as it begins; a rewrite that
    /// restarts the record's clock; a refusal with no step inheriting an earlier start's; a killed
    /// start that does not say where it was; removing a running start's record (SKEIN-1627).
    #[test]
    fn a_start_names_its_step_and_a_failure_keeps_the_step_it_stopped_at() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path);

        let started = Starting::begin("web-main");
        assert_eq!(
            start_step_now("web-main"),
            None,
            "a step before the first one"
        );
        let at = started.at.clone();
        started.reached("web-main", StartStep::Clone);
        let now = start_step_now("web-main").expect("the step under way is not on the record");
        assert_eq!((now.step.as_str(), now.number, now.of), ("clone", 3, 7));
        assert_eq!(now.what_to_do, None, "a running start is told what to do");
        let record: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(starting_path("web-main").unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            record["at"],
            at.as_str(),
            "moving on a step made the start younger"
        );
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
            serde_json::json!({ "pid": pid, "at": chrono::Utc::now().to_rfc3339(), "step": "launch" })
                .to_string(),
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

    /// **The mirror refresh and the fleet step overlap, so a start costs the longer of the two
    /// rather than their sum** (SKEIN-407) — measured, with stand-ins of known length for both.
    ///
    /// The fetch stands in for a 1.5 s `git fetch` and the fleet step for 1.0 s of sandbox
    /// crossings. Run as they were (fetch after the fleet step) the pair takes about 2.5 s; begun
    /// as [`start_box_inner`] now begins them, about 1.5 s. Both are printed, and the bound
    /// asserted is well clear of either.
    ///
    /// Which order [`start_box_inner`] runs them in is asserted on its source, because running it
    /// needs a fleet: the refresh must begin before `ensure_fleet_steps`, and be waited for after.
    ///
    /// **What would make this fail**: [`MirrorRefresh::begin`] running the fetch where it is called
    /// instead of on a thread, or `start_box_inner` beginning it after the fleet step. Watched,
    /// both: the first took the serial pair's time, 2.50 s; the second fired the order assertion.
    #[test]
    fn the_mirror_refresh_and_the_fleet_step_overlap() {
        fn a_slow_fetch(_: &Repo) -> Result<(), String> {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            Ok(())
        }
        let the_fleet_step = || std::thread::sleep(std::time::Duration::from_millis(1000));
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        let repo = Repo {
            id: "bridge".into(),
            ..Default::default()
        };
        let starting = Starting::begin("web-main");

        let before = std::time::Instant::now();
        the_fleet_step();
        assert!(refresh_mirror(&repo, a_slow_fetch).is_ok());
        let serial = before.elapsed();

        let after = std::time::Instant::now();
        let refresh = MirrorRefresh::begin(&repo, a_slow_fetch);
        the_fleet_step();
        refresh.wait("web-main", &starting).unwrap();
        let overlapped = after.elapsed();

        eprintln!(
            "SKEIN-407 timing: fetch 1.5 s + fleet step 1.0 s — in sequence {:.2} s, overlapped \
             {:.2} s",
            serial.as_secs_f64(),
            overlapped.as_secs_f64()
        );
        assert!(
            overlapped < std::time::Duration::from_millis(2100),
            "the refresh did not run beside the fleet step: {overlapped:?} overlapped against \
             {serial:?} in sequence"
        );

        let body = code_of(fn_body(include_str!("start.rs"), "fn start_box_inner("));
        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("start_box_inner no longer has {needle}:\n{body}"))
        };
        assert!(
            at("MirrorRefresh::begin(") < at("ensure_fleet_steps("),
            "start_box_inner begins the mirror refresh after the fleet step, so a start pays for \
             both in sequence again"
        );
        assert!(
            at("ensure_fleet_steps(") < at("base_after_refresh("),
            "start_box_inner waits for the refresh before the fleet step has run"
        );
    }

    /// **Nothing in this module runs a tmux client on a socket a box can replace** (ISO-6).
    ///
    /// tmux honours `MSG_SHELL` and `MSG_EXEC` from the server unconditionally, so a client is a
    /// place a hostile server runs a command — and every socket skein used to name lives under a
    /// box's own root, which is bound read-write into that box. Three sites here spent that: the
    /// `kill-server` in [`stop_script`], and the two `has-session` probes. All are now the
    /// cgroup write and [`session_socket_probe`], which sends nothing and so can be answered with
    /// nothing.
    ///
    /// **Asserted on the three scripts and not by scanning the source**, which was the first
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
        use std::fs;
        let store_tmp = tempdir();
        let store = store_tmp.join("store").join(".claude");
        for dir in ["status", "sessions", "hook-log", "telemetry"] {
            fs::create_dir_all(store.join(dir)).unwrap();
        }
        let repo = Repo {
            id: "bridge".into(),
            source: String::new(),
            store: store.to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };
        let write = |rel: &str, body: &str| fs::write(store.join(rel), body).unwrap();
        write(
            "status/bridge-main.json",
            r#"{"status":"ended","detail":"session ended: other"}"#,
        );
        write("status/bridge-main.agents", "2");
        write(
            "status/bridge-main.agent.json",
            r#"{"box":"bridge-main","from":"launch","agent":"claude","event":"exited","code":1}"#,
        );
        write(
            "sessions/bridge-main.json",
            r#"{"lastMessage":"shipped it"}"#,
        );
        write("hook-log/bridge-main.jsonl", "{\"event\":\"ended\"}\n");
        write("telemetry/bridge-main.jsonl", "{\"total\":1}\n");
        // Another box's state must be untouched: these all live in one shared directory.
        write("status/other-box.json", r#"{"status":"working"}"#);

        forget_turn_state(&repo, "bridge-main");

        assert!(
            !store.join("status/bridge-main.json").exists(),
            "a dead session's last word must not greet the new one"
        );
        assert!(
            !store.join("status/bridge-main.agents").exists(),
            "the counter counts processes that died with the old session"
        );
        assert!(
            !store.join("status/bridge-main.agent.json").exists(),
            "the last session's agent exited, and the new box would read `ended` from that"
        );
        for kept in [
            "sessions/bridge-main.json",
            "hook-log/bridge-main.jsonl",
            "telemetry/bridge-main.jsonl",
            "status/other-box.json",
        ] {
            assert!(store.join(kept).exists(), "{kept} is history, not a claim");
        }

        // A box being created for the first time has none of this, and that is not an error.
        forget_turn_state(&repo, "brand-new");
    }

    // Every argument is quoted: a branch like `feat/auth` or a name with a space must reach the
    // launcher whole, and the launcher does its own refusing from there.
    /// The kit restores a takeover's snapshot only from the box's host-only state directory, and
    /// it learns where that is from this script alone (SKEIN-1258). Fails if provisioning stops
    /// passing `SKEIN_STATE`, or passes anything other than the box's own state directory.
    #[test]
    fn provisioning_tells_the_kit_where_the_boxs_host_only_state_is() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        // A fixture, not `/boxes`, which a test may not pin (SKEIN-676); nothing here asserts the root.
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let script = provision_script(
            &crate::util::Name::new("web-main").unwrap(),
            "/repos/web/store/.claude",
        );
        assert!(
            script.contains(&format!(
                "SKEIN_STATE='{}' ",
                box_state(&crate::util::Name::new("web-main").unwrap())
            )),
            "{script}"
        );
    }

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
            script.starts_with("SKEIN_FLEET_LIMITS="),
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
                box_state(&crate::util::Name::new("web-main").unwrap())
            )),
            "the box must be told where its durable state lives: {script}"
        );
        assert!(
            !box_state(&crate::util::Name::new("web-main").unwrap())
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

    /// Every `timeout <n>` and `-lt <n>` in the provisioning script, summed.
    ///
    /// Bounds are written two ways and both have to be readable here. `timeout 120 sudo apt-get …`
    /// states its number; `timeout "$sync_budget" bash …` names one, because the same number is
    /// handed to the script it bounds and a second literal would be a second place to update. So the
    /// plain `name=<n>` assignments are resolved first, and a bound this cannot read is an ERROR
    /// rather than a zero — a silently unread bound is a bound that is not checked, which is the
    /// whole failure this test exists to end.
    ///
    /// **The shared package install is read the way it runs** (src/package-install.sh, carried here
    /// between marker lines). `_skein_bounded <n> …` is `timeout <n> …` where the image has it, so it
    /// is counted as one. Its own body is `timeout "$@"`, whose bound is whatever each call passes,
    /// so that body is not read again. And a function this script defines and never calls bounds
    /// nothing it does: the kit carries `skein_npm_install` for the byte-for-byte copy and runs no
    /// npm, and counting that would fail a budget on work that never happens. Any other body is
    /// read line by line like the rest.
    fn bounds_in(script: &str) -> Result<u64, String> {
        let mut known: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
        for line in script.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            if let Some((name, value)) = trimmed.split_once('=') {
                let named =
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if named {
                    if let Ok(n) = value.trim().parse::<u64>() {
                        known.insert(name, n);
                    }
                }
            }
        }
        let mut allows = 0u64;
        let mut skipping = false;
        for line in script.lines() {
            if line.trim().starts_with('#') {
                continue;
            }
            if skipping {
                skipping = line != "}";
                continue;
            }
            if let Some(function) = line.strip_suffix("() {") {
                let named = !function.is_empty()
                    && function
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_');
                let called = || {
                    script.lines().any(|other| {
                        !other.trim().starts_with('#')
                            && other != line
                            && other.split_whitespace().any(|word| word == function)
                    })
                };
                if named && (function == "_skein_bounded" || !called()) {
                    skipping = true;
                    continue;
                }
            }
            let mut words = line.split_whitespace().peekable();
            let mut before: Option<&str> = None;
            while let Some(word) = words.next() {
                let previous = before;
                before = Some(word);
                if word != "timeout" && word != "_skein_bounded" {
                    continue;
                }
                // `command -v timeout` asks whether the tool exists and bounds nothing. That is the
                // ONLY exemption, and it is spelled as narrowly as it is on purpose: the first
                // version of this test allowed any word that did not look like command position,
                // and quietly dropped `SKEIN_SYNC_BUDGET=$((sync_budget - 30)) timeout …` because
                // the arithmetic tokenised badly. A guard against unread bounds that skips the ones
                // it cannot parse is the bug wearing the fix's clothes. Everything else reaches the
                // error below.
                if previous == Some("-v") {
                    continue;
                }
                // `timeout -k <n> <bound>`: the kill-after is time the script may ALSO spend —
                // SIGTERM at `<bound>`, SIGKILL `<n>` later — so it is added rather than skipped.
                // Skipping it would be the same bug the exemption above is written against: a
                // guard against unread bounds that quietly drops the ones it cannot parse.
                if words.peek().copied() == Some("-k") {
                    words.next();
                    let Some(after) = words.next() else { continue };
                    match after.trim_matches('"').parse::<u64>() {
                        Ok(n) => allows += n,
                        Err(_) => {
                            return Err(format!(
                                "`timeout -k {after}` — this test cannot read that kill-after, so \
                                 the total below is short by however long it is.\n  {}",
                                line.trim()
                            ))
                        }
                    }
                }
                let Some(raw) = words.peek().copied() else {
                    continue;
                };
                let bare = raw
                    .trim_matches('"')
                    .trim_start_matches('$')
                    .trim_matches(|c| c == '{' || c == '}');
                if let Ok(n) = bare.parse::<u64>() {
                    allows += n;
                } else if let Some(n) = known.get(bare) {
                    allows += n;
                } else {
                    return Err(format!(
                        "`timeout {raw}` — this test cannot read that bound, so it is not counted \
                         and the total below is short by however long it is. Write the number, or \
                         set it as `name=<seconds>` in this script.\n  {}",
                        line.trim()
                    ));
                }
            }
            // `while apt_busy && [ "$waited" -lt 240 ]` — the wait before it tries at all.
            if line.contains("waited") {
                if let Some((_, rest)) = line.split_once("-lt ") {
                    if let Some(n) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<u64>().ok())
                    {
                        allows += n;
                    }
                }
            }
        }
        Ok(allows)
    }

    /// The provisioning deadline outlasts everything the provisioning script allows itself.
    ///
    /// **Read out of the script, not restated here.** A deadline shorter than the callee's own
    /// budget turns its answer into silence, and that is not hypothetical: the caller allowed 300s
    /// while `skein-startup.sh` allows itself 600 — 240 waiting for the agent image's background
    /// `apt` rather than racing it, then 120 to install, 120 to update, 120 to install again. A box
    /// that started while apt was busy waited four minutes BY DESIGN, was killed at five, and the
    /// start failed. It reads as a hung restart on a fleet where everything is working.
    ///
    /// Summing every bound is deliberately conservative — some are alternatives on one path — and
    /// conservative is the right direction: being generous costs a start that takes longer to fail,
    /// being tight costs this bug.
    #[test]
    fn the_provisioning_budget_outlasts_the_script() {
        let allows = bounds_in(KIT_STARTUP_SH).unwrap_or_else(|why| panic!("{why}"));
        assert!(
            allows > 0,
            "no bounded waits found in the provisioning script, so this test checks nothing — the \
             shapes it reads (`timeout <n>` and `-lt <n>`) must have changed"
        );
        assert!(
            PROVISION_BUDGET.as_secs() > allows,
            "provisioning is given {}s and the script allows itself {allows}s. The shorter deadline \
             wins, so the script is killed part-way through work it was told it had time for, and \
             the start fails on a fleet where nothing is wrong.",
            PROVISION_BUDGET.as_secs()
        );
    }

    /// The three deadlines a box start depends on are in the one order that works.
    ///
    /// A start runs three clocks, and any pair inverted kills a start that was going to succeed:
    ///
    ///   the script's own bounds  <  the provisioning deadline  <  the agent launch's setup wait
    ///
    /// Both inversions have happened. `PROVISION_BUDGET` was 300s against a script allowing 600, and
    /// `INITIAL_SETUP_WAIT` was 600s against a budget of 900 — and the second is worse than it looks,
    /// because that wait OPENS FIRST: `start_box_inner` starts the session, reads the anchor, records
    /// the placement, and provisions last, so the setup wait is already running down before
    /// provisioning begins. Equal is not good enough; each has to outlast the one inside it.
    #[test]
    fn each_deadline_a_start_depends_on_outlasts_the_one_inside_it() {
        let script = bounds_in(KIT_STARTUP_SH).unwrap_or_else(|why| panic!("{why}"));
        let provisioning = PROVISION_BUDGET.as_secs();
        let setup_wait = setup_wait_secs();
        assert!(
            script < provisioning && provisioning < setup_wait,
            "the script allows itself {script}s, provisioning is given {provisioning}s, and the \
             agent launch waits {setup_wait}s for the marker provisioning writes. They have to \
             increase in that order — the innermost clock is the one doing the work, and whichever \
             of the outer two fires first turns its answer into a failure on a healthy fleet."
        );
    }

    /// The launcher's start-id block, lifted rather than restated — a copy here could mint ids the
    /// real launcher does not.
    fn launcher_writes_start_id(tmp: &std::path::Path) -> String {
        let lines: Vec<&str> = BOX_SESSION_SH.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.starts_with("start_id=\"$(date"))
            .expect("the start-id block moved");
        let block = lines[at..at + 2].join("\n");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                // `tmp_at` is the launcher's held `tmp` (SKEIN-1287); the plain path stands in.
                "set -uo pipefail; tmp={}; tmp_at=\"$tmp\"\n{}\n{block}",
                crate::util::sh_quote(&tmp.to_string_lossy()),
                crate::fleet::kit::launcher_write_helpers(),
            ))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "the launcher's start-id block failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::read_to_string(tmp.join("skein-start-id"))
            .expect("the launcher wrote no start id")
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
    /// provisioning runs (see `each_deadline_a_start_depends_on_outlasts_the_one_inside_it`).
    /// Observed live as the bare-name failure this drives: a box whose provisioning timed out came
    /// up "working", its wait satisfied by the ready marker of the start before.
    ///
    /// Two consecutive starts, three parties, all running their real lines: the launcher mints the
    /// id, the kit writes the markers, the wait reads them.
    #[test]
    fn a_restarted_boxs_agent_launch_waits_for_its_own_starts_provisioning() {
        let dir = tempdir();

        // Start 1 runs to completion — and, separately, leaves a failure marker behind, which is
        // what a start whose provisioning was killed leaves via the kit's EXIT trap.
        let first = launcher_writes_start_id(&dir);
        kit_marks(&dir, "touch \"$startup_ready\" \"$startup_failed\"");
        assert!(
            dir.join(format!("skein-startup.ready.{first}")).exists(),
            "the kit did not suffix its markers with the start id"
        );

        // Start 2: the launcher has run, provisioning has not. This is the window the wait opens
        // in, with both of start 1's markers still on disk.
        let second = launcher_writes_start_id(&dir);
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

        // And with no id at all — a per-VM sandbox, whose /tmp dies with it — the bare names still
        // carry the handshake, in both directions.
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
    /// This is the last block of provisioning, and its comment has always said "a box with no
    /// tracker is not a broken box, so this can never gate startup". Nothing made that true, twice
    /// over.
    ///
    /// First it FAILED starts: the script it runs reached GitHub over ssh with no bound, on a fleet
    /// with no token that clone sat on a credential prompt, provisioning was killed at its deadline,
    /// and the kill landed BEFORE `touch /tmp/skein-startup.ready` — so the EXIT trap wrote
    /// `startup_failed` and the next agent launch read a fully provisioned box as one whose setup
    /// had failed. The box worked. Nothing could start in it. Bounding the block fixed that.
    ///
    /// Then it COST them, and the bound is why nobody saw it: this test used to shorten
    /// `sync_budget=240` to 2 before running it, so it proved the block was bounded and never once
    /// asked what the bound was worth. On a live fleet, 2026-09-03, nine boxes out of nine
    /// spent 240s here — every one within a second of the others, on trees from 130 MB to 1.5 GB —
    /// and not one of them had an artifact to show for it. Four minutes per box, for nothing.
    ///
    /// So the budget is left ALONE now and the clock is the assertion. The stand-in hangs for 45s
    /// against a 240s bound: a block that waits for it takes 45s, and a block that has been put
    /// behind the marker and detached takes none of them.
    ///
    /// **What would make this fail:** dropping the `&` (or the redirections and `setsid` that make
    /// it real — the fleet agent reads to EOF, so a child still holding the pipe blocks the create
    /// exactly as before) takes the elapsed time to 45s; moving the block back above
    /// `touch "$startup_ready"` fails the ordering assertion, which is the half that decides
    /// whether a killed tracker can still condemn a working box.
    ///
    /// Linux because `timeout(1)` is GNU coreutils — and a box is Linux, which is why the script may
    /// depend on it at all.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tracker_install_that_hangs_does_not_hold_up_the_box() {
        // The marker first. Asserted on the real script, because the whole failure this block has
        // had twice is about which side of that line it falls on.
        // `rfind`, and the reason is a sabotage that this test survived when it should not have:
        // the direct-mode early exit near the top writes the same marker, so `find` matched THAT
        // one and the comparison held however far down the real write moved. The marker this test
        // is about is the last one — the end of provisioning.
        let ready_at = KIT_STARTUP_SH
            .rfind(r#"touch "$startup_ready""#)
            .expect("the ready marker is written somewhere");
        let sync_at = KIT_STARTUP_SH
            .rfind("sync_install=")
            .expect("the tracker block is still here");
        assert!(
            ready_at < sync_at,
            "the tracker wiring runs before the box is marked ready, so anything that kills it \
             mid-way leaves a fully provisioned box looking like a failed one"
        );

        // The block, lifted from the script rather than restated — a copy here would pass while the
        // real one hung.
        let block: String = KIT_STARTUP_SH
            .lines()
            .skip_while(|l| !l.starts_with("sync_install="))
            .take_while(|l| *l != "fi")
            .chain(std::iter::once("fi"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            block.contains("sync_budget") && block.contains("timeout"),
            "the tracker block is not the shape this test lifts:\n{block}"
        );

        let home = crate::testutil::tempdir();
        let dir = home.as_ref() as &std::path::Path;
        // Where the kit finds its helpers: skein's read-only copies, not the store (SKEIN-1149).
        let bin = dir.join("probe");
        std::fs::create_dir_all(&bin).expect("probe dir");
        // Hangs, the way a git clone waiting on a credential prompt hangs.
        std::fs::write(
            bin.join("sync-install.sh"),
            "#!/usr/bin/env bash\nsleep 45\n",
        )
        .expect("the stand-in script");

        // The budget is NOT shortened. That edit is what hid the cost for as long as it did.
        let script = format!(
            "skein_probe={p}\nmarkers={d}\n{block}\n",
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
            dir.join("skein-sync.log").exists(),
            "no log, so the wiring was not started at all — detaching it must not become skipping \
             it, or a box silently stops coming up with a tracker"
        );
    }

    /// The repairs that asked `sbx ls` about the host stop skipping themselves inside (SKEIN-469).
    ///
    /// `sbx::fleet_boxes` answers `None` in-fleet on purpose — `sbx ls` is a question about the
    /// HOST's machine, which nothing in here can reach. Five callers read that `None` as "I could
    /// not see the fleet" and declined to act, which is the right reflex for a wedged daemon and
    /// exactly wrong for a deployment where the answer is knowable without asking: **this process is
    /// running inside the sandbox it is asking about.**
    ///
    /// What it cost, before this: `heal_fleet` skipped the launcher, the in-sandbox agent and the
    /// docker config on every server start; the agent's own repair tick retired its watcher; doctor
    /// printed its own live sandbox as "cannot tell if it exists"; and `volume::migrate`'s
    /// refusal stopped firing, so a volume could be moved out from under running boxes.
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
        // An `sbx ls` that answers nothing, so anything still consulting it cannot pass by luck.
        std::env::set_var("SKEIN_LS_CMD", "exit 1");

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
        let said = absent_box_reason("never-placed")
            .expect("in-fleet, a box with no placement got no refusal at all");
        assert!(
            !said.contains("sbx has no sandbox by that name"),
            "the refusal cites an `sbx ls` that was never run: {said}"
        );

        // The host arm used to sit here: with `sbx` unable to answer, `None` had to survive, or a
        // wedged daemon would read as "absent" and skein would try to create a sandbox that already
        // existed. There is no host and no `sbx ls` to wedge (SKEIN-576) — and the `None` that arm
        // protected is now the answer for every name but this fleet's, which the second assertion
        // above holds shut.

        std::env::remove_var("SKEIN_LS_CMD");
        std::env::remove_var("SKEIN_HOME");
    }

    /// A box's agent is handed the scratch path as a VALUE, from the one constant that defines it.
    ///
    /// The launcher joins it to the box's own HOME, which is the only thing that can: `$HOME` there
    /// is the private home bwrap binds over the sandbox's, and no shell out here can name it. So
    /// what this pins is that the path is not spelled out a second time in the shell script — the
    /// end-to-end proof that the environment really carries it is
    /// `tests/fleet_launch/lifecycle.rs::a_box_lives_and_dies_inside_the_fleet_sandbox`, under real
    /// bwrap.
    #[test]
    fn a_box_is_handed_the_scratch_path_rather_than_left_to_derive_one() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        let mut env = env_pins();
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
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
            script.contains(&format!("SKEIN_MODEL_SCRATCH={}", sh_quote(MODEL_SCRATCH))),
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
            !script.contains("SKEIN_BOX_KINDS"),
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
    /// A box whose repo's store the sandbox cannot see is refused by [`start_box_inner`], and that
    /// refusal used to end "Rebuild the sandbox with the mounts it needs: `skein resize <memory>`
    /// … It carries every existing box across", above a line forbidding `sbx rm`. Every clause of
    /// that was wrong by then: `skein resize` refuses through [`fleet_lifecycle_refusal`] before it
    /// reaches any work, the phases that carried boxes across are deleted (SKEIN-679), and the
    /// command it warned against is the first half of the only thing that works. One person, one
    /// wall, three surfaces — and this was the surface still giving the old answer, found in a
    /// test's stdout rather than by anybody reading it.
    ///
    /// **Read out of the source**, because reaching this arm for real means a configured fleet and
    /// a `Place::exec` that answers — and what is being asserted is which *message* the arm
    /// composes, which is a property of what the function is allowed to contain.
    ///
    /// **What would make this fail**: putting `skein resize` back as the instruction, or writing a
    /// second way out here instead of delegating to the refusal the other two surfaces print.
    /// Proved — restoring the old three lines fired the first assertion.
    #[test]
    fn the_store_mount_refusal_points_at_the_host_rather_than_at_a_resize_that_refuses() {
        let body = code_of(fn_body(include_str!("start.rs"), "fn start_box_inner("));
        assert!(
            !body.contains("`skein resize"),
            "a box refused for a missing mount is told to run `skein resize`, which refuses \
             (SKEIN-679) and no longer carries anything across:\n{body}"
        );
        assert!(
            body.contains("fleet_lifecycle_refusal("),
            "this refusal writes its own way out instead of printing the one the cockpit and the \
             CLI print — three messages about one wall is how the stale one survived:\n{body}"
        );
        // And it must not argue with the message it just printed. The refusal hands over
        // `sbx rm -f` as step one, with what it costs and the save to take first; a "Do NOT
        // `sbx rm`" beside it steers somebody off the only act that works.
        assert!(
            !body.contains("sbx rm"),
            "the refusal forbids the command the message beside it instructs:\n{body}"
        );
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
    /// and stalls in it, and every other crossing answers `ok` and does nothing.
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
            let script = if argv.iter().any(|a| a.contains("SKEIN_RUNTIME_PACKAGES=")) {
                "printf 'npm warn deprecated\\nskein-step: installing npm packages\\n' >&2; sleep 6"
            } else {
                "cat >/dev/null; echo ok"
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
    /// its repo's rules. Driven through [`start_box`] for real, against a crossing that answers every
    /// command with `ok` and does nothing: the start fails at the launch, which is after the point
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
        // The rule is set from another box of the repo, the way the cockpit sets one.
        std::fs::create_dir_all(box_state(&crate::util::Name::new("thing-a").unwrap())).unwrap();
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
            Some(vec![
                "sh".into(),
                "-c".into(),
                "cat >/dev/null; echo ok".into(),
            ])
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
            "and `skein restart web-main` to cover it; `skein stop web-main` meanwhile keeps its \
             checkout"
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
    /// reason (the second half); the `sbx create` warning back (the last line).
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
        assert!(!said.contains("sbx create"), "{said}");
        drop(pins);
    }

    /// **Start records the fixes came too late for are carried away, and a create that failed
    /// since is not** (SKEIN-1919). What the owner's `starts/` held: `--help.err`, from before a
    /// box name could not begin with `-`; reasons for boxes destroyed before a destroy cleared
    /// them; and a reason on a placed, running box that a relaunch never forgot (SKEIN-1916).
    ///
    /// What would make it fail, row by row: not removing names that are no box name (`--help`);
    /// not judging a record by the cut (the old departed one stays, or the fresh create goes);
    /// counting a placed box as departed (the newer failure of `live-failed` goes); not removing a
    /// reason older than the box's placement (`live-answered` stays).
    #[test]
    fn records_from_before_the_fixes_are_swept_and_a_fresh_failed_create_is_kept() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::write(
            home.join("config.json"),
            serde_json::json!({ "fleet_sandbox": "skein-fleet" }).to_string(),
        )
        .unwrap();
        let starts = home.join("starts");
        std::fs::create_dir_all(&starts).unwrap();
        let age = |file: &str, at: std::time::SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(starts.join(file))
                .unwrap()
                .set_modified(at)
                .unwrap();
        };
        let cut: std::time::SystemTime =
            chrono::DateTime::parse_from_rfc3339(DESTROY_FORGETS_STARTS_SINCE)
                .unwrap()
                .into();
        let day = std::time::Duration::from_secs(86_400);

        std::fs::write(
            starts.join("--help.err"),
            "no registered repo for box --help",
        )
        .unwrap();
        remember_start_failure("departed", "fleet agent: command exited -15");
        remember_failed_step("departed", StartStep::Provision);
        age("departed.err", cut - 100 * day);
        age("departed.step", cut - 100 * day);
        remember_start_failure(
            "fresh-create",
            "clone: fatal: Remote branch feat/x not found",
        );
        for name in ["live-answered", "live-failed"] {
            record_place(
                name,
                &crate::place::PlaceRecord {
                    sandbox: "skein-fleet".into(),
                    ns_pid: 1,
                    generation: "test-boot".into(),
                    ns_start: 1,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let placed = crate::place::place_recorded_at("live-answered").unwrap();
        remember_start_failure("live-answered", "env exited non-zero");
        age("live-answered.err", placed - 50 * day);
        remember_start_failure("live-failed", "env exited non-zero");
        age("live-failed.err", placed + day);

        let said = sweep_stale_start_records();
        let mut left: Vec<String> = std::fs::read_dir(&starts)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["fresh-create.err", "live-failed.err"],
            "the sweep said:\n{}",
            said.join("\n")
        );
        assert_eq!(said.len(), 3, "one line per name swept: {said:?}");
        // Once: a second run finds nothing to say.
        assert_eq!(sweep_stale_start_records(), Vec::<String>::new());
        drop(pins);
    }
}
