//! The launcher installed into the sandbox: its revision stamp, the cover text, and reading
//! what it reported back about a start.

use super::*;

/// Whether a box is running under the cover this build of skein installs.
///
/// One file read, the same record the board already opens for every row, and no subprocess — which
/// is the constraint that shaped this. The obvious implementation asks the box, and the board's
/// cost is measured (`tests/board_cost.rs`); a per-row exec to answer a question whose answer
/// changes only when somebody upgrades skein would be the most expensive cheap thing on the tick.
///
/// [`crate::place::PlaceRecord::launcher`] says why an empty revision reads as *older* rather than
/// as *unknown*.
///
/// Here rather than beside the record it reads, and the module graph is the reason: `place` does
/// not depend on `fleet` — SKEIN-22 removed the one edge it had — and this comparison needs the
/// launcher, which is `fleet`'s. A method on `PlaceRecord` would put that edge back to save an
/// import, and `module-check` said so within a minute of it being written.
pub fn cover_is_current(name: &str, record: &crate::place::PlaceRecord) -> bool {
    why_cover_is_stale(name, record).is_empty()
}

/// Which start-time decisions this box was born with that are not the ones skein would make now
/// — empty when it is current, which is all [`cover_is_current`] asks.
///
/// A list of reasons rather than a yes or no, because the cockpit says which one it is before it
/// restarts a whole box (SKEIN-1326): "started before the last update" and "started before its
/// GitHub access was changed" are different things to have done to you. Each entry is a key the page
/// has words for (`BOX_RESTART_REASONS`, cockpit/src/boxview.mjs).
///
/// **The pattern each entry follows**: the launcher reports a decision on stdout at start, the
/// placement record keeps it (`PlaceRecord`), and this compares it with what the configuration
/// says now. A decision added that way is one more `if` here, one more key in the page's words, and
/// one more assertion in `every_stale_decision_is_named_by_its_own_reason`.
pub fn why_cover_is_stale(name: &str, record: &crate::place::PlaceRecord) -> Vec<&'static str> {
    let mut stale = Vec::new();
    // [`crate::place::PlaceRecord::launcher`] says why an empty revision is stale, not unknown.
    if record.launcher.is_empty() || record.launcher != launcher_revision() {
        stale.push("launcher");
    }
    // **And the decisions the revision cannot see** (SKEIN-1331). `launcher_revision` hashes
    // `box-session.sh`, and each of these is a switch in skein's own records — flipping one changes
    // no byte of that script, so a box still running what it was born with looked exactly like one
    // running the current cover. `is_none_or` is the third answer: a launcher too old to say leaves
    // the box alone rather than being read as either position. Every box is scoped now
    // (SKEIN-1643), so a box born at fleet scope is one started before that, still running.
    if !record.scoped.is_none_or(|born| born) {
        stale.push("scope");
    }
    // Two keys for one decision, because two different switches move it and the person is told
    // which: the workshop setting, or a repository registered or removed under the box's name
    // (covered and uncovered).
    // The record was read under this name, so it mints; one that did not has no cover to compare.
    if let (Some(born), Some(checked)) = (record.exposure.as_deref(), Name::new(name)) {
        let now = box_exposure(&checked).spelled();
        if (born == "workshop") != (now == "workshop") {
            stale.push("workshop");
        } else if born != now {
            stale.push("exposure");
        }
    }
    if !record
        .telemetry
        .is_none_or(|born| born == crate::config::telemetry_plugin_allowed())
    {
        stale.push("telemetry");
    }
    // The agent CLIs and Rust toolchains it was born with, against what a start would bind now
    // (SKEIN-1372). Two keys, because the person is told which moved: `agent-cli` and
    // `rust-toolchain`. `None` is a launcher too old to say, left alone like the others.
    // Minted here because a record's name is read off disk; one `valid_name` refuses has no
    // checkout skein would have put there, so there are no versions to compare (SKEIN-1841).
    if let (Some(born), Some(name)) = (&record.versions, Name::new(name)) {
        stale.extend(super::versions::stale_keys(
            born,
            &super::versions::wanted_versions(&name),
        ));
    }
    // The kit that provisioned it (SKEIN-1327): run once at start and by nothing after, so a
    // release that changes only the kit leaves every running box on the old one. `None` is a
    // record from before the field, left alone like the others.
    if record
        .kit
        .as_deref()
        .is_some_and(|born| born != kit_revision())
    {
        stale.push("kit");
    }
    stale
}

/// Which kit a start provisions a box with — the hash, comments cut as in [`launcher_revision`],
/// of everything [`install_launcher`] puts in the sandbox that the provisioning run executes or
/// reads: the provisioning script, the browser linker beside it, and each helper the script names
/// under its `$skein_probe` directory (SKEIN-1327).
///
/// Those helpers are found by reading the script, not listed here, so a helper the kit starts
/// running is in the revision without anybody remembering to add it; `the_kit_revision_covers_every_file_the_kit_runs`
/// holds each name to a file the install actually writes.
///
/// Computed once, for the reason [`launcher_revision`] is.
pub fn kit_revision() -> String {
    static REVISION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REVISION
        .get_or_init(|| {
            let files = kit_files();
            revision_of_all(files.iter().map(|(_, body)| body.as_str()))
        })
        .clone()
}

/// The files [`kit_revision`] hashes, as `(name, body)` in the order the kit meets them; a helper
/// the script names that the install does not write is present with an empty body, which the test
/// beside this refuses.
fn kit_files() -> Vec<(String, String)> {
    let mut files = vec![
        ("skein-startup.sh".to_string(), KIT_STARTUP_SH.to_string()),
        (
            "skein-link-browsers.sh".to_string(),
            KIT_LINK_BROWSERS_SH.to_string(),
        ),
    ];
    // Where the kit's `$skein_probe` is: beside the installed script, in the turn-state plugin's
    // `probe` directory (`skein-startup.sh`, the line that sets `skein_probe`).
    let provision = box_provision_path();
    let beside = provision.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let probe = format!("{beside}/{}/probe/", crate::runtime::TURN_STATE_PLUGIN);
    let installed = crate::probes::plugin_install();
    for helper in kit_helpers() {
        let body = installed
            .iter()
            .find(|(path, _)| path.strip_prefix(&probe) == Some(helper.as_str()))
            .map(|(_, body)| body.clone())
            .unwrap_or_default();
        files.push((helper, body));
    }
    files
}

/// Every `$skein_probe/<file>` the provisioning script names, once each, in order.
fn kit_helpers() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in cover_text(KIT_STARTUP_SH) {
        let mut rest = line;
        while let Some(at) = rest.find("$skein_probe/") {
            rest = &rest[at + "$skein_probe/".len()..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                .collect();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// A running box's placement record, which says what it was started with — `None` for a box that
/// is not running, whose next start decides everything again.
///
/// For a decision that must hold until the box restarts rather than follow the configuration at
/// once: un-scoping a running box used to delete its tokens within a tick while it still had
/// `SKEIN_GIT_TOKENS` set, so it could not push at all until somebody restarted it (SKEIN-1331).
///
/// The record is read first, so a box skein never placed costs no liveness sweep.
pub fn running_record(name: &str) -> Option<crate::place::PlaceRecord> {
    let record = crate::place::shared_record(name)?;
    (fleet_liveness().get(name) == Some(&true)).then_some(record)
}

/// The line in `box-session.sh` that [`install_launcher`] replaces with [`launcher_revision`].
const LAUNCHER_REVISION_MARK: &str = "@SKEIN_LAUNCHER_REVISION@";

/// What isolation this build of skein gives a box — content-derived from the launcher's own body.
///
/// A box keeps the mount namespace it was born with. `install_launcher` refreshes the script in the
/// sandbox on every start and every heal, and none of that reaches a box that is already up: it is
/// covered by whatever `box-session.sh` said on the day it started, until somebody restarts it. So
/// there has to be a value that travels with the box, and this is it.
///
/// **Comments are cut, and nothing else is.** The narrower version — hash only the lines carrying a
/// bwrap mount directive — was written first and is wrong, for a reason worth keeping: the cover is
/// not only the binds, it is the conditions around them. `/run/user` and `/run/secrets` are tmpfs'd
/// for *non-privileged* boxes only, so a change to which boxes get that cover moves no `--tmpfs`
/// line at all, and a revision over the bind lines would go silent on exactly the class of change
/// this exists to catch. Coarse in the safe direction: a reworded error message asks somebody to
/// restart a box that did not need it, which costs a restart; the other direction costs the cover.
///
/// Comments are cut because they are the one edit that can never change what a box can reach, and
/// they are most of this file — the same argument [`crate::probes`]'s `probe_revision` makes for
/// hashing generated hook wiring rather than the probe scripts' bodies.
///
/// Computed once. It is a hash of a compile-time constant, so it cannot change while the process
/// runs — and the caller is the board, which asks it once per box per tick.
pub fn launcher_revision() -> String {
    static REVISION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REVISION.get_or_init(|| revision_of(BOX_SESSION_SH)).clone()
}

/// Would this text behave differently from that one — the hash behind [`launcher_revision`], over
/// [`cover_text`].
///
/// Private to the module on purpose: the production answers are about the two embedded scripts,
/// and a public version taking any script would invite a caller to ask about the copy on disk —
/// which is the question this whole mechanism exists because nobody can answer.
fn revision_of(script: &str) -> String {
    revision_of_all([script])
}

/// [`revision_of`] over several scripts, each ended by a NUL so that text moved from the end of
/// one into the start of the next is still a change.
fn revision_of_all<'a>(scripts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    let mut eat = |byte: u8| {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    };
    let mut scripts = scripts.into_iter().peekable();
    while let Some(script) = scripts.next() {
        for line in cover_text(script) {
            line.bytes().for_each(&mut eat);
            eat(b'\n');
        }
        if scripts.peek().is_some() {
            eat(0);
        }
    }
    format!("{hash:016x}")
}

/// A script with its comments and blank lines cut — what [`revision_of`] hashes. `#` opens a
/// whole-line comment in shell and in Python both, which is what lets one cut serve the launcher
/// and the agent.
///
/// Whole-line comments only. A `#` mid-line is a comment in shell and is also a character inside
/// quite ordinary strings here (`#{pid}` is tmux's format language, in the line that reports the
/// anchor), and a cut that took it would drop the anchor report from the revision.
fn cover_text(script: &str) -> impl Iterator<Item = &str> {
    script
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim_start().is_empty() && !line.trim_start().starts_with('#'))
}

/// The launcher's bytes with the revision of those bytes stamped into them.
///
/// Stamped rather than passed at launch, and the difference is the whole mechanism. A revision
/// skein handed the script on its command line would report what *skein* was running; the question
/// is what the *script* does, and the two disagree in precisely the case that matters — a sandbox
/// carrying a launcher older than the binary talking to it.
fn stamped_launcher() -> String {
    BOX_SESSION_SH.replace(LAUNCHER_REVISION_MARK, &launcher_revision())
}

/// What the launcher said about this box's ceiling: `capped <limits>`, or `uncapped <reason>`.
///
/// Reported rather than read, because there is nothing on the host to read. The launcher writes
/// `limits.state` into the box's own root, which is inside the sandbox — so "nothing reads that
/// file" was true for as long as it existed, and an uncapped box looked exactly like a capped one
/// from every surface skein has. It travels the way the anchor and the launcher revision do: over
/// the channel skein already has open, into the placement record, where a board tick reads it for
/// nothing.
///
/// Empty where no launcher answered — a record from before this, a launcher too old to print it, or
/// the adoption path. Read as *unknown*, not as *capped*: the whole point is that a box with no
/// ceiling is invisible, and defaulting to the reassuring answer would rebuild that.
///
/// **The first line, not the last**, for the reason [`launcher_from_launch`] gives (SKEIN-1492).
/// The launcher prints its own line before the box's namespace exists, so the first one is the
/// launcher's; a later `SKEIN_LIMITS capped …` is one the box can print, and read last-wins it
/// would let a box with no ceiling be reported as having one.
pub fn limits_from_launch(out: &str) -> String {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("SKEIN_LIMITS "))
        .next()
        .map(|state| state.trim().to_string())
        .unwrap_or_default()
}

/// One start-time decision the launcher reported as `<key> <value>` — **the first line, not the
/// last**, for the reason [`launcher_from_launch`] gives: a line after the launcher's own is one
/// the box's `~/.bash_profile` can print. Empty is the same as unsaid.
fn first_said(out: &str, key: &str) -> Option<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix(key)?.strip_prefix(' '))
        .next()
        .map(|said| said.trim().to_string())
        .filter(|said| !said.is_empty())
}

/// Whether the launcher scoped this box to its own repository on GitHub (`SKEIN_SCOPE repo`), held
/// it at fleet scope (`fleet`), or did not say (`None`) — see
/// [`crate::place::PlaceRecord::scoped`].
pub fn scope_from_launch(out: &str) -> Option<bool> {
    first_said(out, "SKEIN_SCOPE").map(|said| said == "repo")
}

/// Which mount cover the launcher gave this box (`SKEIN_EXPOSURE`), or `None` when it did not say.
pub fn exposure_from_launch(out: &str) -> Option<String> {
    first_said(out, "SKEIN_EXPOSURE")
}

/// Whether the launcher allowed the telemetry plugin in this box (`SKEIN_TELEMETRY`), or `None`.
pub fn telemetry_from_launch(out: &str) -> Option<bool> {
    first_said(out, "SKEIN_TELEMETRY").map(|said| said == "1")
}

/// Whether this box's session is behind the signal wall (SKEIN-1901): `scoped`, `unscoped <why>`
/// or `workshop`, as [`crate::scope::FACT`] says it, or `None` when nothing said.
pub fn signals_from_launch(out: &str) -> Option<String> {
    first_said(out, crate::scope::FACT)
}

/// What a running box's row says of the signal wall when its record holds no `SKEIN_SIGNALS`
/// (SKEIN-1915): a launcher from before the fact, so nothing says which side of the wall the box is
/// on. Never a word the launcher prints, so it cannot be mistaken for one of its answers.
pub const SIGNALS_UNRECORDED: &str = "unrecorded";

/// The signal-wall word for a running box's row, from its placement record (SKEIN-1915).
///
/// The record's own answer when it has one. When it has none, the box started on a launcher from
/// before `SKEIN_SIGNALS`, and an empty answer once read as a box behind the wall: `skein doctor`
/// said every box was, over boxes that had never been asked. So a silent record is
/// [`SIGNALS_UNRECORDED`] — except for the workshop box, which that same launcher already said was
/// the workshop as `SKEIN_EXPOSURE workshop`: `box-session.sh` decides both words from the one
/// `SKEIN_BOX_PRIVILEGED`, so a box whose exposure is `workshop` was outside the wall by design.
pub fn signals_on_row(rec: &crate::place::PlaceRecord) -> String {
    match (&rec.signals, rec.exposure.as_deref()) {
        (Some(said), _) => said.clone(),
        (None, Some("workshop")) => "workshop".to_string(),
        (None, _) => SIGNALS_UNRECORDED.to_string(),
    }
}

/// Why a box's signals are not walled in, when they are not and nobody chose that: the reason
/// after `unscoped`, or `None` for `scoped`, `workshop`, and a launcher that did not say.
pub fn signals_unscoped(signals: &str) -> Option<&str> {
    signals
        .strip_prefix("unscoped")
        .map(str::trim)
        .map(|why| match why.is_empty() {
            true => "reason not recorded",
            false => why,
        })
}

/// [`signals_unscoped`]'s reason, as a person reads it. `no-skein` is the launcher's own word for a
/// fleet with no skein where every box looks for it; anything else is the helper's sentence about
/// this kernel.
pub fn unscoped_reason(why: &str) -> String {
    match why {
        "no-skein" => "there was no skein in the fleet's .skein folder when it started".to_string(),
        kernel => kernel.to_string(),
    }
}

/// Everything the launcher asked skein to tell the person who started this box.
///
/// **This is the delivery half of SKEIN-846.** `box-session.sh` announced the workshop box, and
/// then the uncovered box beside it, with `echo … >&2` — and on the success path stderr goes
/// nowhere: [`crate::place::Place::bytes`] pipes it and reads it only in its `!status.success()`
/// branch, so every word of both banners was discarded by the one path that always runs. The
/// launcher writes them on STDOUT now, as `SKEIN_NOTICE <one line>`, which is the channel skein
/// already reads the anchor pid, the launcher revision and the ceiling off.
///
/// All of them, in order, rather than one line like its neighbours: those parse a fact with one
/// value, so a second line is either stale or not the launcher's. These are sentences, and a
/// launcher with two things to say must not have one of them silently dropped.
pub fn notices_from_launch(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("SKEIN_NOTICE "))
        .map(|said| said.trim().to_string())
        .filter(|said| !said.is_empty())
        .collect()
}

/// Put what the launcher said in front of the person who ran the command.
///
/// Plain `eprintln!`, which is the point: the callers here are `start_box` and a visiting box's
/// start, which run as `skein start` — from a terminal, or in the PTY the cockpit opens for it — so
/// their stderr is a screen somebody is looking at, which is exactly what the launcher's own stderr
/// was not. A relaunch is the other road: [`super::ensure_box_session_telling`] hands each notice
/// to its `tell`, which `skein attach` prints on its stderr and the cockpit's terminal handler
/// writes into the terminal's socket, because inside `skein-server` stderr is nobody's screen
/// (SKEIN-862, SKEIN-1837).
pub(super) fn say_what_the_launcher_said(out: &str) {
    for notice in notices_from_launch(out) {
        eprintln!("skein: {notice}");
    }
}

/// Whether a reported ceiling state is one that actually bounds the box.
///
/// The first word is the answer and the rest is the reason, so this is a prefix test rather than a
/// list of the three ways to be uncapped — a fourth reason added in the launcher tomorrow is
/// reported correctly by a host that has never heard of it.
pub fn is_capped(state: &str) -> bool {
    state.split_whitespace().next() == Some("capped")
}

/// The revision the launcher reported on stdout, or empty if it reported none.
///
/// Empty is a real answer and not a failure: a launcher old enough to predate this line cannot say
/// anything, and neither can the adoption path, where no launcher runs at all. Both mean the same
/// thing — this box's cover is not known to be the current one — and [`crate::place::PlaceRecord`]
/// stores it as such rather than guessing.
///
/// **The first line, not the last** (SKEIN-1326). The launcher prints its own line before any box
/// namespace exists, and then hands the box's start to a `bash -lc` inside the namespace — a login
/// shell, which reads `~/.bash_profile` from the box's own home, a file the box writes. Whatever
/// that profile prints lands on this same stdout, after the launcher's line. Read last-wins, a box
/// could print the current revision there and be reported as started under the current launcher by
/// one that was older, which is the one thing this value exists to say — and the cockpit's Restart
/// reads it to decide whether to restart the whole box or only its agent.
pub fn launcher_from_launch(out: &str) -> String {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("SKEIN_LAUNCHER "))
        .next()
        .map(|rev| rev.trim().to_string())
        .filter(|rev| !rev.is_empty() && rev != LAUNCHER_REVISION_MARK)
        .unwrap_or_default()
}

/// Write `box-session.sh` and the provisioning script into the sandbox, over stdin rather than as
/// arguments — both are large and `sbx exec`'s argv is visible in every process listing on the host.
pub fn install_launcher(sandbox: &str) -> Result<(), String> {
    let launcher = stamped_launcher();
    for (path, body) in [
        (box_session_path(), launcher.as_str()),
        (box_provision_path(), KIT_STARTUP_SH),
        (box_link_browsers_path(), KIT_LINK_BROWSERS_SH),
        (git_credential_helper_path(), GIT_CREDENTIAL_SH),
    ] {
        install_file(sandbox, &path, body)?;
    }
    // skein's box plugin, beside the launcher and under the same read-only `.skein`, so the plugin
    // every box loads is always this build's (box-plugin §2.1, SKEIN-1056). Both of its variants,
    // the full one and the turn-state one a fleet with the switch off loads (SKEIN-1062).
    for (path, body) in crate::probes::plugin_install() {
        install_file(sandbox, &path, &body)?;
    }
    Ok(())
}

/// Put one of [`install_launcher`]'s files in place, unless the sandbox already has exactly it.
///
/// **A file already holding these bytes at mode 755 is left alone** (SKEIN-1322). Each write is a
/// shell of its own, and the install is 61 files today (four scripts and both plugin variants), run
/// at server start and again at every box start, heal and relaunch. Timed in
/// `tests/ui/onboarding.mjs`'s first box start on a dev box, that was 3.5 s of a 4.8 s start, about
/// 57 ms a file, spent rewriting bytes the server's own start had just written. It is
/// also safer than rewriting: `cat >` truncates `box-session.sh` while another box's launcher may
/// be reading it, and bash reads a script as it runs it. The copy stays this build's, which is
/// what the rewrite was for — a file that differs in a byte or in its mode is written as before.
///
/// Read from this process only when it is standing in that sandbox
/// ([`crate::place::standing_in`]), where the sandbox's files are its own; any other address takes
/// the write, which refuses it in-band.
fn install_file(sandbox: &str, path: &str, body: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let already = crate::place::standing_in(sandbox).is_ok()
        && std::fs::metadata(path)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o7777 == 0o755)
        && std::fs::read(path).is_ok_and(|on_disk| on_disk == body.as_bytes());
    if already {
        return Ok(());
    }
    let dir = path
        .rsplit_once('/')
        .map(|(d, _)| d)
        .unwrap_or(crate::util::DEFAULT_FLEET_ROOT);
    let script = format!(
        "mkdir -p {} && cat > {} && chmod 755 {}",
        sh_quote(dir),
        sh_quote(path),
        sh_quote(path)
    );
    // The fleet sandbox itself, not a box inside it — no namespace to enter.
    own_sandbox(sandbox)
        .write(&script, body.as_bytes(), Duration::from_secs(30))
        .map_err(|why| install_failed(sandbox, path, dir, &why))
}

/// What [`install_file`] says when the write failed: the file, what it should be, and what is in
/// its way when this process can see that (SKEIN-1905).
///
/// **The shell's words alone name nothing.** On a sandbox whose coreutils are uutils (Ubuntu
/// 26.04), `mkdir -p <dir>` where `<dir>` is a plain file says `mkdir: Already exists` — no path —
/// and that reached the `repairs` check and `server-started.json` as the whole reason. So the path
/// and what was expected there lead, and the shell's words follow in brackets. Where this process
/// stands in the sandbox, it looks for the component of the path that is not a directory, which is
/// the cause in every case seen, rather than leaving the person to find it.
fn install_failed(sandbox: &str, path: &str, dir: &str, why: &str) -> String {
    let why = why.trim();
    let blocker = crate::place::standing_in(sandbox)
        .is_ok()
        .then(|| not_a_directory_on(path))
        .flatten();
    match blocker {
        Some(b) if b == path => format!(
            "{path} should be a file of mode 755 that skein installs, but a directory is there \
             ({why})"
        ),
        Some(b) => format!(
            "{path} should be a file of mode 755 that skein installs in the directory {dir}, but \
             {b} is not a directory ({why})"
        ),
        None => format!(
            "{path} should be a file of mode 755 that skein installs in the directory {dir}, and \
             writing it failed: {why}"
        ),
    }
}

/// The first thing on the way to `path` that is there and is not a directory — or `path` itself
/// when it is a directory, where a file belongs. `None` when nothing in the way can be seen.
fn not_a_directory_on(path: &str) -> Option<String> {
    let target = std::path::Path::new(path);
    if target.is_dir() {
        return Some(path.to_string());
    }
    let mut ancestors: Vec<&std::path::Path> = target.ancestors().skip(1).collect();
    ancestors.reverse();
    ancestors
        .into_iter()
        .find(|a| a.exists() && !a.is_dir())
        .map(|a| a.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The revision has to answer "would restarting this box change what it can reach", and the
    /// cheap way to get that wrong is to hash the file. Most of `box-session.sh` is prose — it is
    /// the file where the reasoning lives — so a hash over its bytes would ask every box in the
    /// fleet to restart because somebody fixed a typo, and the ask would stop being read.
    #[test]
    fn a_comment_is_not_a_reason_to_restart_a_box() {
        let commented = BOX_SESSION_SH.replace(
            "set -uo pipefail",
            "# a sentence somebody added while explaining this\nset -uo pipefail",
        );
        assert_ne!(commented, BOX_SESSION_SH, "the edit did not apply");
        assert_eq!(
            revision_of(&commented),
            revision_of(BOX_SESSION_SH),
            "a comment moved the revision, so a docs edit asks for a fleet restart"
        );
    }

    /// The other direction, and the one that costs a cover rather than a restart: anything the
    /// launcher *runs* has to move it, including the conditions around a bind rather than only the
    /// binds. `/run` is covered for non-privileged boxes only, so a change to WHICH boxes are
    /// covered moves no `--tmpfs` line — which is why the revision is not derived from those lines.
    #[test]
    fn a_change_to_who_gets_a_cover_moves_the_revision() {
        let before = revision_of(BOX_SESSION_SH);
        let widened = BOX_SESSION_SH.replace(
            "if [ \"${SKEIN_BOX_PRIVILEGED-}\" != \"1\" ]; then",
            "if true; then",
        );
        assert_ne!(widened, BOX_SESSION_SH, "the edit did not apply");
        assert_ne!(
            revision_of(&widened),
            before,
            "the cover changed for a whole class of boxes and the revision did not notice"
        );
    }

    /// What goes into the sandbox carries the revision of what went into the sandbox.
    ///
    /// Driven through `install_launcher` against a fake `sbx` that keeps what it is fed, rather
    /// than against `stamped_launcher` directly — which is the version this test was first written
    /// as, and it passed with `install_launcher` sending the unstamped constant. A test of the
    /// stamping function says nothing about whether the installer uses it, and that wiring is the
    /// entire mechanism: an unstamped launcher in the sandbox reports nothing, and every box it
    /// starts reads as uncovered forever.
    ///
    /// The marker is left in the repo's own copy on purpose — a made-up revision there would be a
    /// claim — so what is checked is that the installed bytes never carry it.
    ///
    /// **Kept through the execution seam, not a fake `sbx` on `$PATH`.** The fake was the thing
    /// that caught the bytes; with no hop to intercept it would be bypassed and `install_launcher`
    /// would write into the real fleet root (SKEIN-592). The seam substitutes the argv while
    /// leaving the pipe, the timeout and the exit handling production's — which is what makes
    /// "what was sent" the same bytes a sandbox would have received.
    #[test]
    fn the_installed_launcher_knows_which_launcher_it_is() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);
        // A fixture fleet root, and here it is not only about the guard: `install_launcher`
        // WRITES the launcher out to whatever root it resolves, and the seam is what keeps that
        // out of a real one. Left unset the root was `/boxes` — SKEIN-530's class, and the reason
        // `util::fleet_root` now refuses an unpinned test (SKEIN-690).
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        let kept = home.join("kept");
        std::fs::create_dir_all(&kept).unwrap();

        // Each write lands in the next numbered file, so "the FIRST thing installed" below is a
        // claim about ordering rather than about whichever write happened to be last.
        let into = kept.clone();
        let _stood_in = crate::place::seam::install(Box::new(move |_argv: &[String]| {
            let n = std::fs::read_dir(&into).map(|d| d.count()).unwrap_or(0);
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("cat > {}/{n}", into.display()),
            ])
        }));

        install_launcher("skein-fleet").expect("install the launcher into the stood-in sandbox");

        let installed = std::fs::read_to_string(kept.join("0")).expect("the launcher was sent");
        assert!(
            installed.starts_with("#!/usr/bin/env bash"),
            "the first thing installed was not the launcher"
        );
        assert!(
            !installed.contains(LAUNCHER_REVISION_MARK),
            "the launcher went into the sandbox unstamped, so every box it starts reports nothing"
        );
        assert!(
            installed.contains(&format!("launcher_revision=\"{}\"", launcher_revision())),
            "the stamp did not land on the line the script reads"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **skein's box plugin is installed where every box's argv looks for it**, byte for byte
    /// (SKEIN-1056) — both variants, the full one and the turn-state one (SKEIN-1062).
    ///
    /// Driven through the same seam as the launcher test above, keeping each write's argv beside
    /// its bytes. What would make it fail: the plugin loop dropped from `install_launcher` (boxes
    /// would be started with a `--plugin-dir` naming an empty directory), or its path computed
    /// from anything but `runtime::plugin_dir`, which is the path the adapter strings resolve to.
    #[test]
    fn the_box_plugin_is_installed_where_the_agent_is_told_to_load_it() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let kept = home.join("kept");
        std::fs::create_dir_all(&kept).unwrap();
        let into = kept.clone();
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let n = std::fs::read_dir(&into).map(|d| d.count()).unwrap_or(0) / 2;
            std::fs::write(into.join(format!("{n}.argv")), argv.join("\n")).unwrap();
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("cat > {}/{n}.body", into.display()),
            ])
        }));

        install_launcher("skein-fleet").expect("install into the stood-in sandbox");

        let writes: Vec<(String, String)> = (0..)
            .map_while(|n| {
                Some((
                    std::fs::read_to_string(kept.join(format!("{n}.argv"))).ok()?,
                    std::fs::read_to_string(kept.join(format!("{n}.body"))).ok()?,
                ))
            })
            .collect();
        for (path, body) in crate::probes::plugin_install() {
            let landed = writes
                .iter()
                .find(|(argv, _)| argv.contains(&format!("cat > {}", sh_quote(&path))))
                .unwrap_or_else(|| panic!("nothing was installed at {path}"));
            assert_eq!(landed.1, body, "{path} was installed with other bytes");
        }
    }

    /// **A second install writes only what changed** (SKEIN-1322): a file whose bytes and mode
    /// already match is not rewritten, and one that differs in either is.
    ///
    /// Driven through the seam with the production script itself, prefixed by a line that counts
    /// it, so the files really land in the fixture fleet and the second install meets what the
    /// first one left. What would make it fail: the comparison dropped from `install_file` (the
    /// second install rewrites every file again, 3.5 s of every box start), or the mode left out of
    /// it (a launcher a person made unexecutable stays that way and no box starts).
    #[test]
    fn a_second_install_rewrites_only_the_files_that_changed() {
        use std::os::unix::fs::PermissionsExt;
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let count = home.join("writes");
        let counted = count.clone();
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("echo w >> {}; {script}", counted.display()),
            ])
        }));
        let writes = || {
            std::fs::read_to_string(&count)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        install_launcher("skein-fleet").expect("the first install");
        let all = writes();
        let files = 4 + crate::probes::plugin_install().len();
        assert_eq!(
            all, files,
            "the first install did not write every file once"
        );

        install_launcher("skein-fleet").expect("the second install");
        assert_eq!(
            writes() - all,
            0,
            "a second install rewrote files that already held exactly these bytes"
        );

        let launcher = box_session_path();
        let hooks = crate::probes::plugin_install()[1].0.clone();
        let mut bytes = std::fs::read(&launcher).unwrap();
        bytes.push(b'\n');
        std::fs::write(&launcher, bytes).unwrap();
        std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o644)).unwrap();
        install_launcher("skein-fleet").expect("the third install");
        assert_eq!(
            writes() - all,
            2,
            "a file that differed in its bytes or its mode was not written again, or more than those two were"
        );
        assert_eq!(
            std::fs::read_to_string(&launcher).unwrap(),
            stamped_launcher(),
            "the changed launcher was not put back"
        );
        assert_eq!(
            std::fs::metadata(&hooks).unwrap().permissions().mode() & 0o777,
            0o755,
            "the file made 644 was not made executable again"
        );
    }

    /// **A launcher that could not be installed says which file, what it should be, and what is in
    /// its way** (SKEIN-1905). The fleet's `.skein` is a plain file here, so the `mkdir -p` the
    /// install runs fails; on uutils its words are `mkdir: Already exists` and nothing else, which
    /// is what the `repairs` check and `server-started.json` used to carry. Driven through the seam
    /// with the production script, so the shell really fails on the real path.
    ///
    /// What would make this fail: the error going back to the shell's words alone, or the search
    /// for what is in the way naming the wrong component (or none).
    #[test]
    fn an_install_that_failed_names_the_file_and_what_is_in_its_way() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        let root = home.join("fleet");
        env.set("SKEIN_FLEET_ROOT", &root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".skein"), "not a directory").unwrap();
        let _stood_in = crate::place::seam::install(Box::new(|argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            Some(vec!["sh".to_string(), "-c".into(), script])
        }));

        let said = install_launcher("skein-fleet").expect_err("an install over a file succeeded");
        let dot = root.join(".skein");
        assert!(
            said.starts_with(&format!(
                "{} should be a file of mode 755 that skein installs in the directory {}, but {} \
                 is not a directory (",
                box_session_path(),
                dot.display(),
                dot.display()
            )),
            "{said}"
        );
    }

    /// The marker line and the report have to agree, because nothing later can catch it if they do
    /// not: a launcher that prints an empty revision is indistinguishable from one too old to print
    /// anything, and both are reported as an older cover forever.
    #[test]
    fn the_launcher_reports_the_stamp_it_was_given() {
        let installed = stamped_launcher();
        let stamped: Vec<&str> = installed
            .lines()
            .filter(|l| l.trim_start().starts_with("launcher_revision="))
            .collect();
        assert_eq!(stamped.len(), 1, "expected one stamp line, got {stamped:?}");
        assert!(
            installed.contains("printf \"SKEIN_LAUNCHER %s\\n\" \"$launcher_revision\""),
            "the launcher does not report the variable it was stamped with"
        );
    }

    #[test]
    fn a_launcher_too_old_to_answer_says_nothing_rather_than_something() {
        assert_eq!(launcher_from_launch("SKEIN_LAUNCHER abc123\n"), "abc123");
        assert_eq!(
            launcher_from_launch("welcome to your box\nSKEIN_LAUNCHER abc123\nSKEIN_ANCHOR 42\n"),
            "abc123",
            "the marker was not found past a chatty profile"
        );
        assert_eq!(
            launcher_from_launch("SKEIN_ANCHOR 42\n"),
            "",
            "a launcher that predates the report was read as having answered"
        );
        // A box's own `~/.bash_profile` runs inside the namespace after the launcher has printed
        // its line, and prints to the same stdout. What would make this fail: `next_back()`, which
        // records the box's claim and calls an older box current (SKEIN-1326).
        assert_eq!(
            launcher_from_launch(&format!(
                "SKEIN_LAUNCHER 0000000000000000\nSKEIN_LAUNCHER {}\nSKEIN_ANCHOR 42\n",
                launcher_revision()
            )),
            "0000000000000000",
            "a revision printed after the launcher's own, where the box's login profile prints, \
             was recorded as the launcher that built the box"
        );
        assert_eq!(
            launcher_from_launch(&format!("SKEIN_LAUNCHER {LAUNCHER_REVISION_MARK}\n")),
            "",
            "an unstamped launcher's placeholder was taken for a revision, so every box it starts \
             would compare equal to every other and none of them to the current cover"
        );
    }

    /// Three answers and only one of them is "current", because the two ways of not knowing are
    /// both ways of not knowing. A record from before this field and a record from the adoption
    /// path are equally silent about what covers the box, and reading silence as agreement is how
    /// the fleet ends up with boxes nobody knows are uncovered — the state SKEIN-88 was filed from.
    #[test]
    fn a_box_that_cannot_say_which_cover_it_has_is_not_taken_to_have_the_current_one() {
        let current = launcher_revision();
        // A name no registered repo claims. What varies is the launcher revision, which is what
        // this test is about.
        assert!(
            cover_is_current(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: current.clone(),
                    ..Default::default()
                }
            ),
            "a box started by this launcher was asked to restart for the cover it already has"
        );
        assert!(
            !cover_is_current(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: String::new(),
                    ..Default::default()
                }
            ),
            "a record that says nothing was read as saying the cover is current"
        );
        assert!(
            !cover_is_current(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: "0000000000000000".into(),
                    ..Default::default()
                }
            ),
            "a box born under a different launcher was called current"
        );
        // And the empty case is not empty-equals-empty: a build whose own revision was somehow
        // blank must not make every silent record agree with it.
        assert!(
            !current.is_empty(),
            "this build has no launcher revision to compare against"
        );
    }

    /// **A kit-only change asks a running box to restart, and nothing else does** (SKEIN-1327).
    /// Kit A is this build's kit with one working line changed; kit B is this build's. A box
    /// provisioned under A, its launcher current, reads stale for `kit` alone; one provisioned
    /// under B reads current; a record from before the field is left alone.
    ///
    /// What would make this fail: dropping the kit comparison from `why_cover_is_stale` (the A row
    /// reads empty), or reading `None` as an answer (the last row reads `kit`).
    #[test]
    fn a_box_provisioned_under_an_older_kit_reads_stale_for_the_kit() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        let files = kit_files();
        assert_eq!(files[0].0, "skein-startup.sh");
        let older: Vec<String> = files
            .iter()
            .map(|(name, body)| match name.as_str() {
                "skein-startup.sh" => body.replacen("set -uo pipefail", "set -euo pipefail", 1),
                _ => body.clone(),
            })
            .collect();
        assert_ne!(older[0], files[0].1, "the plant did not change the kit");
        let kit_a = revision_of_all(older.iter().map(String::as_str));
        let kit_b = kit_revision();
        assert_ne!(kit_a, kit_b);
        let born = |kit: Option<&str>| {
            why_cover_is_stale(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: launcher_revision(),
                    kit: kit.map(str::to_string),
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            born(Some(&kit_a)),
            vec!["kit"],
            "a kit-only change went unnoticed"
        );
        assert_eq!(born(Some(&kit_b)), Vec::<&str>::new(), "nothing changed");
        assert_eq!(
            born(None),
            Vec::<&str>::new(),
            "a record from before the field took a side"
        );
    }

    /// **The kit revision covers what the kit runs, not only the script that runs it**: every
    /// helper `skein-startup.sh` names under `$skein_probe` is one the install writes, and a change
    /// to one of them (shared-home.sh, which makes the `~/shared` link) moves the revision, while a
    /// comment added to it does not.
    ///
    /// What would make this fail: hashing the startup script alone (the helper change leaves the
    /// hash alone), or a helper the kit runs that the install no longer writes (its body is empty).
    #[test]
    fn the_kit_revision_covers_every_file_the_kit_runs() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        let files = kit_files();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        for expected in [
            "box-self.sh",
            "shared-home.sh",
            "agent-guide.sh",
            "sync-install.sh",
        ] {
            assert!(
                names.contains(&expected),
                "{expected} is not in the kit revision: {names:?}"
            );
        }
        for (name, body) in &files {
            assert!(
                !body.is_empty(),
                "the kit runs {name}, and the install writes no such file"
            );
        }
        let with = |edit: &dyn Fn(&str) -> String| {
            revision_of_all(
                files
                    .iter()
                    .map(|(n, b)| {
                        if n == "shared-home.sh" {
                            edit(b)
                        } else {
                            b.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str),
            )
        };
        assert_eq!(with(&|b| b.to_string()), kit_revision());
        assert_ne!(with(&|b| format!("{b}\nexit 0\n")), kit_revision());
        assert_eq!(with(&|b| format!("{b}\n# a note\n")), kit_revision());
    }

    /// **Each stale decision is named by its own reason** (SKEIN-1326), because the cockpit says
    /// which before it restarts a whole box. Same name as the test above uses.
    ///
    /// What would make this fail: collapsing the reasons back to one (a box stale only for its
    /// scope would then read "launcher", or nothing), or dropping a comparison.
    #[test]
    fn every_stale_decision_is_named_by_its_own_reason() {
        // Pinned: the comparisons read `repos.json`, and an unpinned `$SKEIN_HOME` is refused.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let record = |launcher: &str| crate::place::PlaceRecord {
            launcher: launcher.to_string(),
            ..Default::default()
        };
        let current = launcher_revision();
        let named = |launcher: &str| why_cover_is_stale("no-such-repo-box", &record(launcher));
        assert_eq!(
            named(&current),
            Vec::<&str>::new(),
            "a current box has a reason to restart"
        );
        assert_eq!(named("0000000000000000"), vec!["launcher"]);
        assert_eq!(
            named(""),
            vec!["launcher"],
            "a silent record was read as current"
        );

        // SKEIN-1331: scope, exposure and telemetry, each against what this fixture's
        // configuration says now — scoped (every box is, SKEIN-1643), uncovered (no repository
        // matches the name), and no telemetry plugin. What would make these fail:
        // dropping a comparison (its row reads empty), comparing with the wrong decision (its row
        // reads another key), or reading `None` as an answer (the first row is not empty).
        env.set("SKEIN_FLEET_ROOT", home.as_ref() as &std::path::Path);
        let decided = |scoped, exposure: Option<&str>, telemetry| {
            why_cover_is_stale(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: current.clone(),
                    scoped,
                    exposure: exposure.map(str::to_string),
                    telemetry,
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            decided(None, None, None),
            Vec::<&str>::new(),
            "a launcher too old to say what it decided took a side"
        );
        assert_eq!(
            decided(Some(true), Some("uncovered"), Some(false)),
            Vec::<&str>::new(),
            "a box started with what skein would decide now has a reason to restart"
        );
        // Born at fleet scope, before it was removed: restarting is what scopes it.
        assert_eq!(decided(Some(false), None, None), vec!["scope"]);
        assert_eq!(decided(None, Some("covered"), None), vec!["exposure"]);
        assert_eq!(decided(None, Some("workshop"), None), vec!["workshop"]);
        assert_eq!(decided(None, None, Some(true)), vec!["telemetry"]);
        assert_eq!(
            decided(Some(false), Some("workshop"), Some(true)),
            vec!["scope", "workshop", "telemetry"]
        );

        // SKEIN-1372: the versions it was born with, against a fleet with nothing rolled out. What
        // would make these fail: dropping the versions comparison (the second row reads empty), or
        // reading `None` as an answer (the first row is not empty).
        let born = |versions: Option<&[(&str, &str)]>| {
            why_cover_is_stale(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: current.clone(),
                    versions: versions.map(|v| {
                        v.iter()
                            .map(|(k, e)| (k.to_string(), e.to_string()))
                            .collect()
                    }),
                    ..Default::default()
                },
            )
        };
        assert_eq!(born(None), Vec::<&str>::new());
        assert_eq!(born(Some(&[])), Vec::<&str>::new());
        assert_eq!(born(Some(&[("claude", "claude@1.0.0")])), vec!["agent-cli"]);
        assert_eq!(
            born(Some(&[("rust", "1.97.0-x86_64-unknown-linux-gnu")])),
            vec!["rust-toolchain"]
        );
    }

    /// **A box that came up uncovered is marked for a restart by the board's own read once its
    /// repository is registered again** (SKEIN-1827). `uncovered_box` tells a person to register the
    /// repository and restart; this is skein noticing the first half without being asked. The board
    /// asks [`why_cover_is_stale`] of every running box on every refresh (`src/board.rs`, its
    /// `cover`), so the registration turns the box's row to `older` with `exposure`, which the
    /// cockpit words as "its repository was added or removed" beside its Restart.
    ///
    /// What would make this fail: `why_cover_is_stale` not comparing the exposure a box was born
    /// with against [`box_exposure`] now (the second assertion reads empty), or reading the
    /// registration from anything but `repos.json` as it stands (the same).
    #[test]
    fn an_uncovered_box_is_marked_for_restart_once_its_repository_is_registered_again() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        let born_uncovered = crate::place::PlaceRecord {
            launcher: launcher_revision(),
            exposure: Some("uncovered".into()),
            ..Default::default()
        };
        assert_eq!(
            why_cover_is_stale("web-main", &born_uncovered),
            Vec::<&str>::new(),
            "a box still matching no repository was asked to restart, so the mark below means nothing"
        );
        let store = home.join("store");
        std::fs::create_dir_all(&store).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.invalid/web.git".into(),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }])
        .unwrap();
        assert_eq!(
            why_cover_is_stale("web-main", &born_uncovered),
            vec!["exposure"],
            "the repository was registered again and the board's read did not notice"
        );
    }

    /// **What the launcher says it decided is read off its first line** (SKEIN-1331), for the
    /// reason [`launcher_from_launch`] gives: a later line is one the box's own login profile can print.
    /// What would make this fail: reading the last line, or reading silence as an answer.
    #[test]
    fn a_launchers_start_time_decisions_are_its_first_word_on_each() {
        let said = "SKEIN_ANCHOR 42\nSKEIN_TELEMETRY 0\nSKEIN_EXPOSURE covered\nSKEIN_SCOPE repo\n\
                    SKEIN_SCOPE fleet\nSKEIN_EXPOSURE workshop\nSKEIN_TELEMETRY 1\n";
        assert_eq!(scope_from_launch(said), Some(true));
        assert_eq!(exposure_from_launch(said).as_deref(), Some("covered"));
        assert_eq!(telemetry_from_launch(said), Some(false));
        assert_eq!(scope_from_launch("SKEIN_SCOPE fleet\n"), Some(false));
        assert_eq!(telemetry_from_launch("SKEIN_TELEMETRY 1\n"), Some(true));
        let silent = "SKEIN_ANCHOR 42\nSKEIN_SCOPES repo\n";
        assert_eq!(scope_from_launch(silent), None);
        assert_eq!(exposure_from_launch(silent), None);
        assert_eq!(telemetry_from_launch(silent), None);
        // SKEIN-1901: the box's later line cannot take an unscoped start back.
        let unscoped = "SKEIN_SIGNALS unscoped no-skein\nSKEIN_ANCHOR 42\nSKEIN_SIGNALS scoped\n";
        assert_eq!(
            signals_from_launch(unscoped).as_deref(),
            Some("unscoped no-skein")
        );
        assert_eq!(signals_from_launch(silent), None);
        assert_eq!(signals_unscoped("unscoped no-skein"), Some("no-skein"));
        assert_eq!(signals_unscoped("unscoped"), Some("reason not recorded"));
        assert_eq!(signals_unscoped("scoped"), None);
        assert_eq!(signals_unscoped("workshop"), None);
        assert_eq!(signals_unscoped(""), None);
    }

    /// The host's reading of it, and the direction that must never be guessed.
    #[test]
    fn a_box_that_did_not_say_what_bounds_it_is_not_taken_to_be_bounded() {
        assert!(is_capped("capped max=1G,high=800M"));
        for silent in [
            "",
            "uncapped no-limit-computed",
            "uncapped no-cgroup-delegation",
        ] {
            assert!(
                !is_capped(silent),
                "{silent:?} was read as a box with a ceiling"
            );
        }
        assert_eq!(
            limits_from_launch("SKEIN_ANCHOR 42\nSKEIN_LIMITS capped max=1G\n"),
            "capped max=1G"
        );
        // The launcher's line is printed before the box exists, so it is the first; one after it
        // is the box's. Fails if `limits_from_launch` takes the last line (SKEIN-1492).
        assert_eq!(
            limits_from_launch(
                "SKEIN_LIMITS uncapped no-cgroup-delegation\nSKEIN_LIMITS capped max=1G\n"
            ),
            "uncapped no-cgroup-delegation",
            "a box that printed its own SKEIN_LIMITS line was reported as having a ceiling"
        );
        assert_eq!(
            limits_from_launch("SKEIN_ANCHOR 42\n"),
            "",
            "a launcher too old to report was read as having reported something"
        );
    }
}
