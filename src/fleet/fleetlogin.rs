//! The fleet's own copy of a login, kept on the host volume so it outlives the sandbox: saving it
//! there, putting it back into a rebuilt sandbox, deciding which way a login moves, and the
//! `skein login` command lines.

use super::*;

/// May this process move logins in and out of `$HOME`? In a fleet, always. **A test's skein only when
/// `$HOME` is one the test gave it**: with none it is the home of the person running the suite, and
/// a login found there would be copied into the fixture, or replaced by one of the fixture's.
pub(super) fn home_logins_are_ours() -> bool {
    crate::place::may_change_this_machine()
        || is_not_the_persons(
            std::env::var_os("HOME")
                .as_deref()
                .map(std::path::Path::new),
            account_home().as_deref(),
        )
}

/// Whether `home` is known to be another directory than `account`, the account's own home. Not
/// known when either is missing.
pub(super) fn is_not_the_persons(
    home: Option<&std::path::Path>,
    account: Option<&std::path::Path>,
) -> bool {
    matches!((home, account), (Some(home), Some(account)) if !same_place(home, account))
}

/// The home this process's account has in the user database, whatever `$HOME` says.
fn account_home() -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: zeroed is a valid `passwd`; every pointer below is into `buf`, which outlives its use.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut found = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        )
    };
    if rc != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    Some(std::ffi::OsStr::from_bytes(dir.to_bytes()).into())
}

/// Whether two paths are one directory, by name or once links are followed.
fn same_place(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Where the fleet's logins are kept on the HOST, so they outlive the sandbox.
///
/// Not the shared project store — that is data the boxes read, and a credential has no business in
/// it. This is skein's own directory, beside the box state it already keeps there.
///
/// Under `$SKEIN_HOME/private/` (SKEIN-1152): what it exists to keep is a credential, and
/// [`crate::secret::write_bytes`] writes one nowhere else.
pub(crate) fn fleet_home_dir() -> std::path::PathBuf {
    crate::config::private_dir().join("fleet-home")
}

/// Every runtime the fleet could hold a login for, each with the [`LoginState`] of the freshest
/// copy the fleet holds anywhere ([`freshest_state`]).
///
/// The question is "does the fleet hold a working sign-in for this runtime", and the answer is in
/// whichever copy refreshed last. The fleet's own kept copy under `fleet-home` is read first and
/// is read on the HOST, so this still answers the first question a new user has ("did `skein login`
/// work?") with the fleet down, during setup, before any box exists. Each box's copy beside it is
/// read where the fleet root can be reached: a box's refresh supersedes the fleet's own copy, and
/// the heal never replaces that copy with a box's (`state::login::reconcile`), so judged alone it would
/// read as stale on any fleet whose boxes are working.
pub fn runtime_logins() -> Vec<RuntimeLogin> {
    let dir = fleet_home_dir();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let root = std::path::PathBuf::from(fleet_root());
    let boxes = login_boxes().unwrap_or_default().boxes;
    LOGIN_FILES
        .iter()
        .map(|rel| {
            let mut copies: Vec<Vec<u8>> = std::fs::read(dir.join(rel)).into_iter().collect();
            copies.extend(box_copies(&root, &boxes, rel));
            RuntimeLogin {
                runtime: runtime_of(rel),
                state: freshest_state(&copies, now_ms),
            }
        })
        .collect()
}

/// The largest credentials file read from a box: a few hundred bytes in practice.
const BOX_COPY_CAP: u64 = 1 << 20;

/// The copy of `rel` below each of `boxes`' homes, under `root`: the copies the heal elects from
/// beside the fleet's own ([`login_boxes`]). Each is the box's to write, so every step is a held directory opened with
/// `O_NOFOLLOW` and the file is read through the last one with a cap ([`crate::boxfile`]); a step
/// that is a link, or a file that is not regular, is no copy.
fn box_copies(root: &std::path::Path, boxes: &[Name], rel: &str) -> Vec<Vec<u8>> {
    let Ok(fleet) = crate::boxfile::Dir::open(root) else {
        return Vec::new();
    };
    let steps: Vec<&str> = rel.split('/').collect();
    let Some((file, dirs)) = steps.split_last() else {
        return Vec::new();
    };
    boxes
        .iter()
        .filter_map(|name| {
            let mut at = crate::boxfile::Dir::open(&fleet.path(name.as_str())).ok()?;
            for step in std::iter::once("home").chain(dirs.iter().copied()) {
                at = crate::boxfile::Dir::open(&at.path(step)).ok()?;
            }
            crate::boxfile::read(&at.path(file), BOX_COPY_CAP).ok()
        })
        .collect()
}

/// **The state of the freshest of `copies`, by the heal's own ranking** — so reporting and the heal
/// never disagree about which copy is the fleet's best.
///
/// The ranking is [`super::boxstart::login_life`], the box's election, which
/// `the_two_elections_agree_on_which_login_is_best` holds to the heal script's `rank()`: a copy
/// whose refresh token is alive is a candidate, and the latest `expiresAt` among them wins. The
/// winner's state is the answer, so the fleet is `Stale` only when even its freshest copy is. With
/// no candidate at all, the first copy that carries a login says why (its refresh token died), and
/// with none of those the fleet holds nothing.
pub fn freshest_state(copies: &[Vec<u8>], now_ms: i64) -> LoginState {
    let best = copies
        .iter()
        .filter_map(|c| super::boxstart::login_life(c, now_ms as f64).map(|life| (life, c)))
        .max_by_key(|(life, _)| *life);
    if let Some((_, copy)) = best {
        return login_state(copy, now_ms);
    }
    copies
        .iter()
        .map(|c| login_state(c, now_ms))
        .find(|s| !matches!(s, LoginState::Absent))
        .unwrap_or(LoginState::Absent)
}

/// Whose credential one of [`LOGIN_FILES`] is.
pub(super) fn runtime_of(_rel: &str) -> &'static str {
    "claude"
}

/// Which runtimes have a login the fleet can hand to a new box **that still works**: the freshest
/// copy anywhere in the fleet ([`runtime_logins`]) is [`LoginState::Live`].
///
/// `Live` only. An expired credential is deliberately not "signed in": reporting it
/// as one is how a fleet-wide logout read as "each box needs a login". Nor is a stale one: no copy
/// anywhere in the fleet has refreshed for longer than a working login goes without. Neither is dropped from
/// what flows — seeding and healing keep the token, which a heal can replace where a void cannot
/// be; [`expired_logins`] and [`stale_logins`] are where they are reported instead.
pub fn signed_in_runtimes() -> Vec<String> {
    signed_in_runtimes_of(&runtime_logins())
}

/// [`signed_in_runtimes`] over logins already read.
pub fn signed_in_runtimes_of(logins: &[RuntimeLogin]) -> Vec<String> {
    logins
        .iter()
        .filter(|l| matches!(l.state, LoginState::Live))
        .map(|l| l.runtime.to_string())
        .collect()
}

/// The runtimes whose credential has died, with when — see [`ExpiredLogin`].
///
/// No copy anywhere in the fleet has a refresh token still alive, and the first that carries a
/// login has its `refreshTokenExpiresAt` already in the past ([`freshest_state`]). A second witness used
/// to ride beside it — a model call skein made that came back refused — and went with skein's own
/// model calls (SKEIN-1802): with no call, there is no refusal to report.
pub fn expired_logins() -> Vec<ExpiredLogin> {
    expired_of(&runtime_logins())
}

/// [`expired_logins`] over logins already read.
pub fn expired_of(logins: &[RuntimeLogin]) -> Vec<ExpiredLogin> {
    logins
        .iter()
        .filter_map(|l| match l.state {
            LoginState::Expired { at_ms } => Some(ExpiredLogin {
                runtime: l.runtime.to_string(),
                expired_at: chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms)
                    .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                    // A timestamp outside chrono's range is still a death date, just not a sayable
                    // one; the raw milliseconds beat inventing a calendar date.
                    .unwrap_or_else(|| format!("{at_ms}ms")),
            }),
            _ => None,
        })
        .collect()
}

/// The runtimes whose kept credential is [`LoginState::Stale`], with when it last worked — see
/// [`StaleLogin`]. Reporting only, like everything built on [`runtime_logins`].
pub fn stale_logins() -> Vec<StaleLogin> {
    stale_of(&runtime_logins(), chrono::Utc::now().timestamp_millis())
}

/// [`stale_logins`] over logins already read.
pub fn stale_of(logins: &[RuntimeLogin], now_ms: i64) -> Vec<StaleLogin> {
    logins
        .iter()
        .filter_map(|l| match l.state {
            LoginState::Stale { refreshed_at_ms } => Some(StaleLogin {
                runtime: l.runtime.to_string(),
                worked_until: chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
                    refreshed_at_ms,
                )
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                .unwrap_or_else(|| format!("{refreshed_at_ms}ms")),
                says: stale_login_says(l.runtime, &login_ago(refreshed_at_ms, now_ms)),
            }),
            _ => None,
        })
        .collect()
}

/// Keep the fleet's login on the host, and put it back into a sandbox that has none.
///
/// `skein login` writes into the sandbox's own HOME, which is VM-local — so a resize destroyed it
/// along with everything else, and "log in once" quietly became "log in after every resize".
/// Measured: after a rebuild the sandbox came back with `cred=GONE`.
///
/// Newest wins, in one direction at a time: a sandbox that has the credential is the live copy and
/// refreshes the host's; a sandbox without one is freshly built and gets the host's back. Boxes
/// already reconcile into the sandbox at session start, so a re-login anywhere reaches here too.
///
/// Best-effort by design: a fleet running on API keys has no login to carry, and failing a launch
/// over that would be absurd.
///
/// And a credentials file is not a login. `box-session.sh` learned that — a file can be there with
/// its tokens blanked, and that husk is *newer* than the working copy it
/// replaced — but this side was still "non-empty wins", so the sandbox's husk overwrote the host's
/// saved login and the fleet lost the copy it keeps precisely so a rebuild can restore it. Same bug,
/// one layer up. [`carries_login`] is the same test the launcher applies, kept in step by
/// `the_host_and_the_launcher_agree_on_what_a_login_is`.
pub fn sync_fleet_login(sandbox: &str) {
    for (rel, why) in sync_fleet_login_with(sandbox, true) {
        eprintln!("{}", login_unread(rel, sandbox, &why, true));
    }
}

/// The same last leg, refusing to move a credential DOWN into the sandbox.
///
/// For the one caller that has just elected a login into `$HOME` itself ([`heal_logins`]): there,
/// the sandbox's copy is newer than the host's by construction, so a `Restore` would undo the heal
/// it was called to finish.
pub fn sync_fleet_login_saving_only(sandbox: &str) {
    for (rel, why) in sync_fleet_login_with(sandbox, false) {
        eprintln!("{}", login_unread(rel, sandbox, &why, false));
    }
}

/// Returns the login files that could not be read out of the sandbox, and why.
///
/// **A failed read is not an absent login.** This asked for the bytes with `.unwrap_or_default()`,
/// so an exec that timed out, or a sandbox that was not answering, produced an empty `Vec<u8>` —
/// and [`login_move`] then judged that emptiness as the sandbox carrying no credential. From there
/// `(absent here, present there)` is `Restore`, which pushes the host's copy back down over a live
/// login the read simply failed to see; and at a resize the same emptiness means nothing is saved
/// before the HOME that held it is destroyed. The liveness rule below (SKEIN-294) reasons about
/// what the bytes say, and was written assuming the bytes are what is on disk.
///
/// So a file that could not be read is skipped entirely — neither direction moves — and named to
/// the caller, which decides whether that is a warning or a reason to stop.
fn sync_fleet_login_with(sandbox: &str, allow_restore: bool) -> Vec<(&'static str, String)> {
    if !home_logins_are_ours() {
        return Vec::new();
    }
    let fleet = sandbox_itself(sandbox);
    let dir = fleet_home_dir();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut unread: Vec<(&'static str, String)> = Vec::new();
    for rel in LOGIN_FILES {
        let host = dir.join(rel);
        // `|| true` inside the script keeps an ABSENT file a successful, empty read — which is a
        // real answer and the one this loop is mostly given. An `Err` here is the transport
        // failing: no such sandbox, a timeout, an exec that could not start.
        let in_sandbox = match fleet.bytes(
            &format!("cat \"$HOME\"/{} 2>/dev/null || true", sh_quote(rel)),
            Duration::from_secs(20),
        ) {
            Ok(bytes) => bytes,
            Err(why) => {
                unread.push((rel, why));
                continue;
            }
        };
        let saved = std::fs::read(&host).ok();
        match login_move(&in_sandbox, saved.as_deref(), now_ms) {
            LoginMove::Save => {
                // This is the fleet's kept copy of its own login: the file that exists so a rebuild
                // can put the credential back. It was written with a bare `fs::write` straight over
                // the target and chmodded afterwards, which is two faults on the one file that must
                // survive. A crash mid-write leaves a truncated credential where a whole one was —
                // and `carries_login` reads a truncated file as NO login, so the fleet would quietly
                // believe it had never been signed in. The chmod-after leaves it readable at the
                // process umask in between. Both are `crate::secret::write_bytes`'s job now.
                //
                // `write_bytes` and not `write`: this is a JSON document that has to land exactly
                // as it came out of the sandbox, and a `Secret` would trim it.
                if let Some(parent) = host.parent() {
                    let _ = crate::secret::make_dir(parent);
                    if crate::secret::write_bytes(&host, &in_sandbox).is_err() {
                        eprintln!(
                            "{}",
                            login_unsaved(rel, sandbox, &host.display().to_string())
                        );
                    }
                }
            }
            LoginMove::Restore if !allow_restore => {}
            LoginMove::Restore => {
                // `umask 077` around the `cat`, so a login this CREATES is owner-only from its
                // first byte rather than from the chmod after — the rule `crate::secret::write`
                // keeps, spelled in the shell this write is made in. The chmod stays for a file
                // that already existed, whose mode a `cat >` keeps. Not a temp and a rename, which
                // would replace a symlink at this path where the `cat` writes through it, and
                // nothing here says which of the two the sandbox's HOME relies on.
                let restore = format!(
                    "mkdir -p \"$(dirname \"$HOME\"/{r})\" && (umask 077; cat > \"$HOME\"/{r}) && chmod 600 \"$HOME\"/{r}",
                    r = sh_quote(rel)
                );
                let saved = saved.expect("Restore is only returned when the host has a copy");
                if let Err(e) = fleet.write(&restore, &saved, Duration::from_secs(30)) {
                    eprintln!("{}", login_unrestored(rel, sandbox, &e));
                }
            }
            LoginMove::Neither => {}
        }
    }
    unread
}

/// A login file skein could not read out of the sandbox (SKEIN-752). Both readers retry by
/// themselves: [`heal_logins`] reads it once a minute through [`sync_fleet_login_saving_only`], and
/// every box start reads it through [`sync_fleet_login`]. So the step is to do nothing unless the
/// line comes back, and then the reason in it is what to fix. `whole` is the box-start wording,
/// which also says why the host's copy was left alone.
fn login_unread(rel: &str, sandbox: &str, why: &str, whole: bool) -> String {
    let left = match whole {
        true => {
            "the host's kept copy is left exactly as it was, because a read that failed says \
                 nothing about what is in there"
        }
        false => "left alone",
    };
    format!(
        "skein: could not read the {rel} login out of {sandbox} ({why}) — {left}. skein reads it \
         again within a minute; if this keeps coming back, the reason in brackets is what to fix."
    )
}

/// The host's kept copy of a login could not be written (SKEIN-752). The minute's heal saves it
/// again whenever the sandbox's copy is the newer, so this clears by itself once `path` takes a
/// write; the path is named because it is the host's file, and the one thing to check.
fn login_unsaved(rel: &str, sandbox: &str, path: &str) -> String {
    format!(
        "skein: could not save the {rel} login out of {sandbox} — the copy that was already there \
         is untouched. skein saves it again within a minute; if this keeps coming back, {path} is \
         what it cannot write."
    )
}

/// A login could not be put back into the sandbox, which happens only at a box start
/// ([`sync_fleet_login`] is the one caller that restores) (SKEIN-752). The next box start tries
/// again, and `skein login` signs the sandbox in directly, without the kept copy.
fn login_unrestored(rel: &str, sandbox: &str, e: &str) -> String {
    format!(
        "skein: could not restore the {rel} login into {sandbox}: {e}. A box started now may have \
         to sign in; the next box start tries again, and `skein login` signs the fleet in directly."
    )
}

/// `skein login` whose login program exited non-zero — most often a person leaving it (SKEIN-752).
/// Nothing is handed to the boxes on that path ([`after_login`] runs only on a clean exit), so the
/// step is the same command again.
fn login_exited(runtime: &str, sandbox: &str, code: i32) -> String {
    format!(
        "login in {sandbox} exited {code}, so nothing was handed to the boxes. `skein login \
         {runtime}` starts it again."
    )
}

/// Which way a login should move between the sandbox and the host's kept copy.
#[derive(Debug, PartialEq, Eq)]
enum LoginMove {
    /// The sandbox has the live login; the host's copy is refreshed from it.
    Save,
    /// The sandbox has none; the host puts its copy back.
    Restore,
    /// Nobody has a login to move. Not an error — a fleet on API keys never has one.
    Neither,
}

/// The rule, as a decision rather than as control flow — because getting it wrong is silent, and
/// costs the fleet the copy it keeps precisely so a rebuild can restore it.
///
/// "The sandbox has a file" was the old test, and a husk is a file. A sandbox holding one therefore
/// overwrote a perfectly good saved login, and after that there was nothing left to heal from.
///
/// **Then the same hole one notch along.** The husk was caught and the *expired* credential was
/// not: [`carries_login`] never looks at expiry, so a sandbox holding an invalidated token still
/// answered "I have a login" and still overwrote the host's live one. That was survivable while
/// this ran twice in a fleet's life — at `ensure_fleet` and at a resize. [`heal_logins`] now runs
/// it every minute, and at that frequency the window is not a window: any minute the sandbox's copy
/// is dead and the host's is not, the kept copy is destroyed and there is nothing left to restore
/// from. So the question this asks is [`tokens_state`]'s, not [`carries_login`]'s — which is also
/// the question the launcher's `login_life` asks one layer down — though only since SKEIN-488,
/// which is worth knowing before trusting this sentence: it was written as "has always asked" and
/// it was not true. `login_life` read `expiresAt` and this reads `refreshTokenExpiresAt`, so on a
/// live fleet the two ranked the same five files in opposite orders. They ask one question each
/// now, deliberately: `refreshTokenExpiresAt` whether a copy may be seeded FROM, `expiresAt` which
/// of the copies that may is best.
///
/// A dead token is still not worthless: a heal can refresh one where it cannot conjure a void. So
/// it fills an empty kept copy, and never displaces a working one.
fn login_move(in_sandbox: &[u8], on_host: Option<&[u8]>, now_ms: i64) -> LoginMove {
    // Two copies of the same bytes have nowhere to move, and a tick that runs every minute must be
    // idle when they agree rather than rewrite the file and its mtime each time.
    if on_host == Some(in_sandbox) {
        return LoginMove::Neither;
    }
    // **Presence decides the direction; expiry is only ever allowed to guard it** (SKEIN-349).
    //
    // This asked `login_state` for a day and it broke the shared login fleet-wide. The rule it
    // violated is written twice in this file — on [`LoginState`], "propagation keeps asking
    // `carries_login`", and on [`RuntimeLogin`], "nothing that seeds or heals reads this" — and the
    // reason is given there too: a dead token still seeds boxes, because a heal can replace it and
    // nothing can replace a void. Judged on expiry, two expired copies matched neither arm, fell to
    // `Neither`, and the last leg of the chain moved nothing at all — which is precisely the state
    // a fleet is in while somebody is trying to log back in. Reported live: "the shared login stuff
    // also seems to be failing while it was working earlier."
    let here = carries_login(in_sandbox);
    let there = on_host.is_some_and(carries_login);
    // Whether the refresh token can still be spent, and nothing more. `Stale` is reporting's doubt
    // about which copy refreshed last; a copy it doubts is as usable here as a `Live` one, so the
    // match is written out rather than `matches!(_, Live)` (docs/decisions/propagation-is-not-reporting.md).
    let live = |bytes: &[u8]| match tokens_state(bytes, now_ms) {
        LoginState::Live | LoginState::Stale { .. } => true,
        LoginState::Expired { .. } | LoginState::Absent => false,
    };
    match (here, there) {
        // **The one thing expiry may still say**, and the concern that produced the wrong answer
        // first time round: at once a minute, an invalidated copy must not destroy a live one. Where
        // both sides carry a credential and only the HOST's still works, the host's wins.
        (true, true) if !live(in_sandbox) && on_host.is_some_and(live) => LoginMove::Restore,
        // Otherwise the sandbox wins, because the sandbox is where a person logs in. This is the leg
        // a box-side `/login` travels: the heal script has just carried it from the box's private
        // HOME into the sandbox's, and this carries it the rest of the way to the file every surface
        // reads. A credential skein cannot vouch for still travels — see above.
        (true, _) => LoginMove::Save,
        // Nothing in the sandbox and something on the host: put the host's back. Covers a freshly
        // rebuilt sandbox (empty HOME) and a logged-out one (no file, or a husk).
        (false, true) => LoginMove::Restore,
        // Two voids. Not an error — a fleet on API keys never has one.
        (false, false) => LoginMove::Neither,
    }
}

/// The command that authenticates `runtime` inside the fleet sandbox, and why it differs per runtime.
///
/// `claude login` does not exist.
///
/// Claude's headless-looking option, `setup-token`, was tried here and does not do what this needs:
/// it returns a long-lived token to export as an environment variable and leaves no credential
/// behind, so the sandbox still answered "Not logged in · Please run /login" and `~/.claude` held
/// nothing but `backups`. Seeding a box copies FILES, so the flow that writes one is the flow that
/// works — `/login` inside the TUI. An unknown runtime gets a plain shell rather than a command
/// that fails in an unhelpful way.
///
/// **It brings its own scratch directory**, from [`model_scratch_export`], for the same reason
/// [`MODEL_SCRATCH`] gives — and this is the entry point that reported the fault. The login runs the
/// CLI in the fleet's shared `/tmp`, where something root-owned had already made `claude-1000`, so
/// the flow that OAuth completed for still ended in "Refusing to use it" (SKEIN-289). Here rather
/// than at the two call sites: `skein login` and the cockpit's login terminal both come through
/// this function, and a fix at one of them would have left the other reporting it.
///
/// Prefixed on the front of every arm, including `exec bash -l` — a runtime skein does not know
/// still gets a shell whose agent, whatever it is, is not standing in the shared `/tmp`.
///
/// **And it runs the `claude` every box runs** (SKEIN-1382): the rolled-out depot entry's `bin`
/// first on the PATH, then [`crate::place::box_path`] of the sandbox's own `$HOME`. The cockpit's
/// login terminal is spawned with skein-server's environment, and the server runs on the fixed
/// `FLEET_PATH` (door.sh's `skein_door_start`, SKEIN-840), which has no npm-global `bin`; `bash -l`
/// rebuilds no PATH on this substrate (`Place::wrap` carries the measurement), so the PATH has to
/// be handed over. Without the entry first, the login ran whatever the sandbox's own prefix held,
/// which no box runs any more. On a fleet with nothing rolled out there may be no `claude` at all
/// until the first box starts ([`super::versions::ensure_claude`]), and the login says so rather
/// than leaving bash's "command not found".
pub fn fleet_login_command(runtime: &str) -> String {
    let command = match runtime {
        // then /login inside it
        "claude" => format!(
            "command -v claude >/dev/null 2>&1 || {{ echo {}; exit 1; }}\nclaude",
            sh_quote(NO_CLAUDE_TO_LOG_IN)
        ),
        _ => "exec bash -l".to_string(),
    };
    let rolled = super::versions::rolled_out_claude()
        .filter(|_| runtime == "claude")
        .map(|entry| {
            format!(
                "{}:",
                super::depot::kind_dir(&super::versions::AGENT_CLI)
                    .join(entry)
                    .join("bin")
                    .display()
            )
        })
        .unwrap_or_default();
    format!(
        "{}\nexport PATH=\"{rolled}{}\"\n{command}",
        model_scratch_export(),
        crate::place::box_path("$HOME")
    )
}

/// What the login says on a fleet that has no Claude Code yet.
const NO_CLAUDE_TO_LOG_IN: &str = "This fleet has no Claude Code yet. skein fetches and tests it \
     as the first box starts: start a box, then log in again.";

/// Log in to a runtime once, in the sandbox's own HOME, so every box inherits it.
///
/// The sandbox is deliberately not on the board — it is not a box — so there is otherwise no way to
/// reach the one HOME that seeds all the others. Interactive by construction: every one of these
/// flows prints a URL and waits, so the terminal has to be the user's.
pub fn fleet_login(runtime: &str) -> Result<(), String> {
    let sandbox = fleet_sandbox();
    // A terminal can wait for the fleet's first Claude Code, so `skein login` gets it the way a
    // start does rather than saying there is none (SKEIN-1382).
    if runtime == "claude" {
        super::versions::ensure_claude(&sandbox, &|words| eprintln!("skein: {words}…"))?;
    }
    let (program, argv) = login_argv(&sandbox, runtime);
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    match run_attached(program, &args)? {
        0 => Ok(()),
        code => Err(login_exited(runtime, &sandbox, code)),
    }
}

/// The login command as something a server can spawn on a PTY it owns, rather than run attached
/// to its own terminal. Same argv as [`fleet_login`] — this exists because the
/// cockpit's login route needs the (program, argv) shape and `login_argv` is deliberately private:
/// which sandbox the login runs in is this module's decision, not a caller's.
///
/// **It returns the pair rather than a `Result`, and the narrowing is the fix** (SKEIN-774). This
/// had exactly one failure — `fleet_sandbox().is_empty()` — which [`crate::config::load_config`]
/// forecloses and SKEIN-756 deleted along with the other sixteen copies of it, leaving an `Err` no
/// value could inhabit. A signature that promises a failure that cannot happen is the same fiction
/// one level up, and it is not free: the cockpit's login route carried a refusal arm for it, with a
/// sentence, a close code and a "press log in again" step that SKEIN-702 spent effort writing for a
/// pane nobody can be shown. [`login_argv`] returns a tuple and cannot fail, so neither can this.
pub fn login_spawn_argv(runtime: &str) -> (&'static str, Vec<String>) {
    let sandbox = fleet_sandbox();
    login_argv(&sandbox, runtime)
}

/// Everything a successful login must be followed by: handing it to the boxes already running.
///
/// Returns the outcome as sentences rather than printing them, because the two callers speak
/// different surfaces: `cmd_login` eprintlns them, the login WebSocket sends them down the socket.
///
/// A sign-in can end with no login made: the flow is the agent's own, and leaving it is a clean exit
/// too. Then there is nothing to hand over, and that is what is said. The login is saved first, so
/// that the answer here, and the health report the page reads next, know of one just made.
pub fn after_login(runtime: &str) -> Vec<String> {
    sync_fleet_login_saving_only(&fleet_sandbox());
    let works = runtime_logins().iter().any(|l| {
        l.runtime == runtime && !matches!(l.state, LoginState::Absent | LoginState::Expired { .. })
    });
    if !works {
        return vec![format!("no {runtime} login was made")];
    }
    // Into the boxes that already exist. Without this the story was "restart twelve boxes or sign
    // in twelve times" — which is what sharing a login exists to prevent. Best-effort: the login
    // itself succeeded, and failing now would report a working login as a failure.
    let (shared, left) = match share_login_with_boxes() {
        Ok(Shared { reached, left }) => (Ok(reached), left),
        Err(why) => (Err(why), Vec::new()),
    };
    let mut said = vec![share_outcome(runtime, shared)];
    said.extend(left);
    crate::reconcile::happened(crate::reconcile::Happened::Logins);
    said
}

/// The one sentence [`after_login`] says about handing the login to running boxes. Split from the
/// call so every arm is testable without a sandbox to share into.
fn share_outcome(runtime: &str, shared: Result<Vec<String>, String>) -> String {
    match shared {
        Ok(reached) if reached.is_empty() => format!(
            "every new box inherits this {runtime} login; there are no existing boxes to give it to"
        ),
        Ok(reached) => format!(
            "every new box inherits this {runtime} login, and {} existing box(es) now hold it: {}",
            reached.len(),
            reached.join(", ")
        ),
        Err(why) => format!(
            "logged in, but could not hand it to the boxes already running ({why}) — they pick it \
             up when their session next starts"
        ),
    }
}

/// The program and arguments a `skein login` runs, split out so both shapes can be read.
///
/// The same command either way; what differs is whether skein has to get to the sandbox first. In
/// the fleet it is already there, so the login runs directly — and it must, because `sbx` is not in
/// the sandbox to run it with. The terminal is the user's in both, which is the whole reason this is
/// an attached run rather than a captured one: the device flows print a URL and wait for somebody to
/// open it.
pub(super) fn login_argv(sandbox: &str, runtime: &str) -> (&'static str, Vec<String>) {
    // **One arm** (SKEIN-576). The `sbx exec -it` hop was the host's way of getting to the sandbox
    // before running the same command; skein is already in it, and `sbx` is not here to run. The
    // terminal is the person's either way, which is why this is an attached run rather than a
    // captured one: the device flows print a URL and wait for somebody to open it.
    let _ = sandbox;
    (
        "bash",
        vec!["-lc".to_string(), fleet_login_command(runtime)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// The host's copy of the fleet login is the last resort, so a husk must never reach it.
    ///
    /// `fleet-home` exists for one job: a sandbox rebuild destroys its HOME, and this is what puts
    /// the login back. The test was "the sandbox has a file", and a logged-out sandbox has a file —
    /// so a single logout overwrote the saved login and there was then nothing left to restore
    /// from. Same shape as the bug the launcher was already fixed for, one layer up and untested.
    #[test]
    fn a_logged_out_sandbox_cannot_destroy_the_fleets_kept_login() {
        let now = 1_700_000_000_000i64;
        let login = br#"{"claudeAiOauth":{"accessToken":"skein-test-sk-live","refreshToken":"r"}}"#;
        let husk = br#"{"claudeAiOauth":{"accessToken":"","refreshToken":""}}"#;

        // The regression, and the only case that loses data.
        assert_eq!(
            login_move(husk, Some(login), now),
            LoginMove::Restore,
            "a logged-out sandbox overwrote the host's saved login"
        );
        // A live sandbox is the live copy; the host follows it, including across a token refresh.
        assert_eq!(login_move(login, Some(husk), now), LoginMove::Save);
        assert_eq!(login_move(login, None, now), LoginMove::Save);
        // A freshly rebuilt sandbox: empty HOME, and the host has the answer.
        assert_eq!(login_move(b"", Some(login), now), LoginMove::Restore);
        // Nothing anywhere is normal on API keys, and writing a husk into a sandbox helps nobody.
        assert_eq!(login_move(b"", None, now), LoginMove::Neither);
        assert_eq!(login_move(husk, Some(husk), now), LoginMove::Neither);
        assert_eq!(login_move(husk, None, now), LoginMove::Neither);
    }

    /// The same hole one notch along: an *invalidated* sandbox login is not a login either.
    ///
    /// A husk was caught; an expired credential was not, because the test was [`carries_login`],
    /// which never looks at expiry. That was survivable while [`sync_fleet_login`] ran twice in a
    /// fleet's life. [`heal_logins`] now runs it every minute, and at that rate "a window where the
    /// sandbox's copy is dead and the host's is not" is simply Tuesday: the kept copy is destroyed
    /// and there is then nothing left to restore from — which is the exact sentence
    /// `a_logged_out_sandbox_cannot_destroy_the_fleets_kept_login` exists to prevent.
    #[test]
    fn an_invalidated_sandbox_login_cannot_destroy_the_fleets_kept_one_either() {
        let now = 1_700_000_000_000i64;
        let live = br#"{"claudeAiOauth":{"accessToken":"skein-test-sk-live","refreshToken":"r"}}"#;
        let dead = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-old","refreshToken":"r","refreshTokenExpiresAt":{}}}}}"#,
            now - 1
        );
        let dead = dead.as_bytes();

        // The point of the whole test. Before this, `carries_login(dead)` was true and this Saved.
        assert_eq!(
            login_move(dead, Some(live), now),
            LoginMove::Restore,
            "an expired sandbox credential overwrote the host's working one"
        );
        // A dead token still beats a void: a heal can refresh one and cannot conjure the other, so
        // an empty kept copy is filled rather than left empty.
        assert_eq!(login_move(dead, None, now), LoginMove::Save);
        assert_eq!(login_move(b"", Some(dead), now), LoginMove::Restore);
        // Two corpses, and the sandbox's wins — the ordinary `carries_login` direction (SKEIN-349).
        //
        // This asserted `Neither` for a day, on the reasoning that "moving one over the other buys
        // nothing and costs the mtime". "Buys nothing" was wrong on the fleet, because with both
        // copies expired this arm was the whole of the shared login and it moved nothing at all.
        let other_dead = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-other","refreshToken":"r","refreshTokenExpiresAt":{}}}}}"#,
            now - 2
        );
        assert_eq!(
            login_move(dead, Some(other_dead.as_bytes()), now),
            LoginMove::Save
        );
        // And a live sandbox still wins over a dead host copy, which is the leg a box-side login
        // travels once the heal script has carried it into the sandbox's HOME.
        assert_eq!(login_move(live, Some(dead), now), LoginMove::Save);
    }

    /// The whole journey a box-side `/login` has to walk, driven end to end.
    ///
    /// **This is SKEIN-294.** The two legs were each right and the second one did not run. Leg one
    /// is the heal ([`heal_logins`], deciding by `state::login::reconcile`), which elects the best
    /// credential among the sandbox's `$HOME` and every box root and heals the dead ones — it already carried a box's login UP into the
    /// sandbox, every minute, on the host's authority rather than the box's. Leg two is
    /// [`sync_fleet_login`], which writes `fleet-home` — the ONLY file anything reporting a login
    /// reads ([`runtime_logins`] and everything built on it: `expired_logins`,
    /// [`signed_in_runtimes`], `skein doctor`, the cockpit's banner). Leg two was called from
    /// `ensure_fleet` and from a resize, and nowhere else. So a person could log in inside a box,
    /// watch leg one carry it up within the minute, and still be looking at a banner saying the
    /// fleet is signed out — correctly, because `fleet-home` still held the dead one. The work was
    /// done and thrown away.
    ///
    /// Driven by RUNNING the real script against a fixture and feeding its actual output bytes to
    /// the real decision, because the failure was precisely that two correct halves did not meet:
    /// asserting on either half alone is what let this survive.
    #[test]
    fn a_login_typed_inside_a_box_reaches_the_file_the_banner_reads() {
        // `SKEIN_FLEET_ROOT` is process-wide and three tests in this file set it to build a script.
        // Without this they interleave and each reads a fixture root belonging to another test —
        // which is how `a_shared_login_reaches_every_box_and_never_comes_back_up` began failing
        // when this test was added, having been latent since it was written.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;

        let now_ms = chrono::Utc::now().timestamp_millis();
        let live = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-typed-in-a-box","refreshToken":"r","refreshTokenExpiresAt":{}}}}}"#,
            now_ms + 86_400_000
        );
        // The state the fleet is in at the exact moment somebody logs in inside a box: invalidated
        // everywhere. Not a husk — a husk was already caught. This is a real token that died.
        let dead = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-invalidated","refreshToken":"r","refreshTokenExpiresAt":{}}}}}"#,
            now_ms - 1
        );

        let sandbox_home = home.join(".claude/.credentials.json");
        std::fs::create_dir_all(sandbox_home.parent().unwrap()).unwrap();
        std::fs::write(&sandbox_home, dead.as_bytes()).unwrap();
        for (name, cred) in [("web-main", &live), ("api-worker", &dead)] {
            let h = boxes.join(name).join("home/.claude");
            std::fs::create_dir_all(&h).unwrap();
            std::fs::write(h.join(".credentials.json"), cred.as_bytes()).unwrap();
        }

        std::env::set_var("SKEIN_FLEET_ROOT", boxes);
        let out = heal_by_bash(home);
        std::env::remove_var("SKEIN_FLEET_ROOT");
        out.unwrap_or_else(|e| panic!("the heal failed: {e}"));

        // Leg one: the box's login is now the sandbox's. This part already worked.
        let in_sandbox = std::fs::read(&sandbox_home).unwrap();
        assert!(
            String::from_utf8_lossy(&in_sandbox).contains("skein-test-sk-typed-in-a-box"),
            "the heal did not carry the box's login up into the sandbox's HOME"
        );

        // Leg two, and the whole point: the host's kept copy — the file the banner reads — takes
        // it. Before SKEIN-294 nothing called this between one `ensure_fleet` and the next.
        assert_eq!(
            login_move(&in_sandbox, Some(dead.as_bytes()), now_ms),
            LoginMove::Save,
            "the login reached the sandbox and stopped there; `fleet-home` kept the dead token, so \
             every surface that reports a login still says the fleet is signed out"
        );
        // And the tick that now runs both legs must be idle once they agree.
        assert_eq!(
            login_move(&in_sandbox, Some(&in_sandbox), now_ms),
            LoginMove::Neither
        );
    }

    /// **Propagation does not consult expiry, and this is the test whose absence let it** (SKEIN-349).
    ///
    /// The rule is written twice in this file — "propagation keeps asking `carries_login`" on
    /// [`LoginState`], and "nothing that seeds or heals reads this" on [`RuntimeLogin`] — and for a
    /// day `login_move` broke it anyway. The pairing tests above all passed, because every one of
    /// them asserts an OUTCOME for a pair of inputs and none of them asserted the INVARIANT. So a
    /// change that swapped the question ("is there a credential" for "does it still work") was
    /// invisible until the owner's shared login stopped moving fleet-wide.
    ///
    /// What it holds: an expired credential travels exactly as far as a live one, and a stale one
    /// ([`LoginState::Stale`], reporting's doubt about who refreshed last) exactly as far as a live
    /// one too. The direction may only differ where the guard applies — a copy whose refresh token
    /// still works is never overwritten by a dead one.
    ///
    /// What would make it fail: the guard asking `matches!(_, LoginState::Live)`, which reads a
    /// stale copy as dead, so a stale sandbox copy stops reaching a host holding a live one and a
    /// dead sandbox copy overwrites a stale host one; or any move deciding on expiry.
    #[test]
    fn an_expired_credential_propagates_exactly_as_far_as_a_live_one() {
        let now = 1_700_000_000_000i64;
        let fresh = now + 60_000;
        let long_ago = now - 13 * 60 * 60 * 1000;
        let cred = |tag: &str, dies: i64, worked: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-{tag}","refreshToken":"r","refreshTokenExpiresAt":{dies},"expiresAt":{worked}}}}}"#
            )
        };
        let live = |tag: &str| cred(tag, now + 60_000, fresh);
        let stale = |tag: &str| cred(tag, now + 60_000, long_ago);
        let dead = |tag: &str| cred(tag, now - 60_000, fresh);
        // The three kinds are what they are named, or the moves below prove nothing about them.
        assert_eq!(tokens_state(live("a").as_bytes(), now), LoginState::Live);
        assert!(matches!(
            tokens_state(stale("a").as_bytes(), now),
            LoginState::Stale { .. }
        ));
        assert!(matches!(
            tokens_state(dead("a").as_bytes(), now),
            LoginState::Expired { .. }
        ));
        // The same three moves, once for a credential that works, once for one reporting doubts
        // and once for one that is dead. Identical expectations is the whole assertion.
        for (dies, worked) in [
            (now + 60_000, fresh),
            (now + 60_000, long_ago),
            (now - 60_000, fresh),
        ] {
            let a = cred("a", dies, worked);
            let b = cred("b", dies, worked);
            assert_eq!(
                login_move(a.as_bytes(), None, now),
                LoginMove::Save,
                "a credential in the sandbox reaches the host whatever reporting says of it"
            );
            assert_eq!(
                login_move(b"", Some(a.as_bytes()), now),
                LoginMove::Restore,
                "and comes back the other way when the sandbox has none"
            );
            assert_eq!(
                login_move(a.as_bytes(), Some(b.as_bytes()), now),
                LoginMove::Save,
                "two of the same kind move the ordinary way: the sandbox is where a person logs in"
            );
        }
        // The guard, which is the ONLY thing expiry is allowed to decide.
        assert_eq!(
            login_move(dead("x").as_bytes(), Some(live("y").as_bytes()), now),
            LoginMove::Restore,
            "and a working host copy is never overwritten by a dead sandbox one"
        );
        assert_eq!(
            login_move(dead("x").as_bytes(), Some(stale("y").as_bytes()), now),
            LoginMove::Restore,
            "a stale host copy is guarded exactly as a live one is"
        );
        // Not the other way round: a live sandbox credential still wins, and so does a stale one.
        assert_eq!(
            login_move(live("x").as_bytes(), Some(dead("y").as_bytes()), now),
            LoginMove::Save
        );
        assert_eq!(
            login_move(stale("x").as_bytes(), Some(live("y").as_bytes()), now),
            login_move(live("x").as_bytes(), Some(live("y").as_bytes()), now),
            "a stale sandbox copy moves exactly as a live one would"
        );
    }

    /// The fleet's stale login is reported with when it last worked, and an expired or live one is
    /// not reported as stale. What would make it fail: `stale_logins` reading the wrong state, or
    /// dating the report from anything but the copy's `expiresAt`.
    #[test]
    fn a_stale_login_is_reported_with_when_it_last_worked() {
        let now = 1_700_000_000_000i64;
        let worked = now - 14 * 60 * 60 * 1000;
        let said = stale_of(
            &[
                RuntimeLogin {
                    runtime: "claude",
                    state: LoginState::Stale {
                        refreshed_at_ms: worked,
                    },
                },
                RuntimeLogin {
                    runtime: "other",
                    state: LoginState::Expired { at_ms: worked },
                },
                RuntimeLogin {
                    runtime: "third",
                    state: LoginState::Live,
                },
            ],
            now,
        );
        assert_eq!(
            said,
            vec![StaleLogin {
                runtime: "claude".into(),
                worked_until: "2023-11-14T08:13:20Z".into(),
                says: "No copy of the fleet's claude sign-in has worked for 14 hours, so it may \
                       have been replaced by a sign-in made somewhere else."
                    .into(),
            }]
        );
        assert!(
            signed_in_runtimes_of(&[RuntimeLogin {
                runtime: "claude",
                state: LoginState::Stale {
                    refreshed_at_ms: worked
                },
            }])
            .is_empty(),
            "a stale login is reported as signed in"
        );
    }

    /// **The fleet's login is its freshest copy's, by the heal's own ranking** (SKEIN-490). What
    /// would make it fail: judging by the fleet's own copy (the first) instead of the freshest, so a
    /// fleet whose own copy a box's refresh superseded reads as stale; ranking by anything but a
    /// live refresh token and then `expiresAt`; a dead fleet reported as holding nothing.
    #[test]
    fn the_fleets_login_is_judged_by_its_freshest_copy_anywhere() {
        const HOUR: i64 = 60 * 60 * 1000;
        let now = 1_700_000_000_000i64;
        let copy = |dies: i64, worked: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","scopes":["user:inference"],"refreshTokenExpiresAt":{dies},"expiresAt":{worked}}}}}"#
            )
            .into_bytes()
        };
        let alive = now + 24 * HOUR;
        let superseded = copy(alive, now - 30 * HOUR);
        let fresh = copy(alive, now + HOUR);
        let dead = copy(now - 1, now + 2 * HOUR);
        assert_eq!(
            freshest_state(&[superseded.clone(), fresh.clone()], now),
            LoginState::Live,
            "the fleet's own copy was superseded by a box that refreshed since"
        );
        assert_eq!(
            freshest_state(&[superseded.clone(), copy(alive, now - 13 * HOUR)], now),
            LoginState::Stale {
                refreshed_at_ms: now - 13 * HOUR
            },
            "no copy has refreshed for 13 hours: stale, as of the freshest"
        );
        assert_eq!(
            freshest_state(&[dead.clone(), superseded.clone()], now),
            LoginState::Stale {
                refreshed_at_ms: now - 30 * HOUR
            },
            "a dead copy is no candidate, however recent its access token"
        );
        assert_eq!(
            freshest_state(std::slice::from_ref(&dead), now),
            LoginState::Expired { at_ms: now - 1 }
        );
        assert_eq!(freshest_state(&[], now), LoginState::Absent);
        assert_eq!(freshest_state(&[b"{}".to_vec()], now), LoginState::Absent);
    }

    /// **`runtime_logins` reads every box's copy beside the fleet's own** — the copies the heal
    /// elects from — so a fleet whose own kept copy is long superseded, with one box holding a
    /// working one, is signed in and not stale. What would make it fail: `runtime_logins` reading
    /// only `fleet-home` (it reports stale and not signed in), or a box's copy reached through a link.
    #[test]
    fn a_fleet_whose_own_copy_was_superseded_by_a_box_is_signed_in() {
        const HOUR: i64 = 60 * 60 * 1000;
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", dir.join("skein"))
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let now = chrono::Utc::now().timestamp_millis();
        let copy = |worked: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","scopes":["user:inference"],"refreshTokenExpiresAt":{},"expiresAt":{worked}}}}}"#,
                now + 24 * HOUR
            )
        };
        let write = |path: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        };
        let rel = LOGIN_FILES[0];
        write(fleet_home_dir().join(rel), &copy(now - 30 * HOUR));
        let claude = || {
            runtime_logins()
                .into_iter()
                .find(|l| l.runtime == "claude")
                .unwrap()
                .state
        };
        use crate::place::Purpose;
        let place_box = crate::fleet::testkit::place_box;
        // A visiting box's copy is no box's of this fleet, and is not read.
        write(dir.join("fleet/guest/home").join(rel), &copy(now + HOUR));
        place_box("guest", Purpose::Visiting);
        place_box("linked", Purpose::Manual);
        place_box("web-main", Purpose::Manual);
        // Alone, the fleet's own copy is stale: this is what the boxes are about to change.
        assert!(
            matches!(claude(), LoginState::Stale { .. }),
            "{:?}",
            claude()
        );
        // A box's copy reached through a link is not the box's, and is not read.
        let elsewhere = dir.join("elsewhere.json");
        std::fs::write(&elsewhere, copy(now + HOUR)).unwrap();
        std::fs::create_dir_all(dir.join("fleet/linked/home/.claude")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("fleet/linked/home").join(rel)).unwrap();
        assert!(
            matches!(claude(), LoginState::Stale { .. }),
            "a link was followed"
        );
        // A box that refreshed since holds the working one.
        write(dir.join("fleet/web-main/home").join(rel), &copy(now + HOUR));
        assert_eq!(claude(), LoginState::Live);
        assert_eq!(signed_in_runtimes(), ["claude".to_string()]);
        assert!(stale_logins().is_empty());
    }

    /// Rewriting the same bytes is not free: [`heal_logins`] runs [`sync_fleet_login`] every
    /// minute, and an unchanged file rewritten each time is a write, and a new mtime, a minute for
    /// nothing.
    #[test]
    fn an_unchanged_login_is_not_rewritten_every_minute() {
        let now = 1_700_000_000_000i64;
        let login = br#"{"claudeAiOauth":{"accessToken":"skein-test-sk-live","refreshToken":"r"}}"#;
        assert_eq!(
            login_move(login, Some(login), now),
            LoginMove::Neither,
            "the tick would rewrite an identical credential every minute"
        );
        // Including when there is nothing to write on either side.
        assert_eq!(login_move(b"", Some(b""), now), LoginMove::Neither);
    }

    /// In-fleet the login is a shell, not a hop through `sbx` to a sandbox that is not there.
    ///
    /// This half used to ride along on a test about the agent's socket address, and would have gone
    /// out with the agent (SKEIN-521) had it not been rehomed: it is about the login rather than the
    /// transport. `sbx` does not exist inside the sandbox to be run, so a login that still addressed
    /// one fails at exec — with the fleet's terminal as the surface that reports it.
    ///
    /// The neighbouring test RUNS this argv, which is stronger, but it returns early when a login
    /// shell rewrites PATH out from under the stub. So the shape is pinned here, where nothing can
    /// skip it.
    #[test]
    fn the_in_fleet_login_is_a_shell_rather_than_a_hop_to_a_sandbox() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        std::env::set_var("SKEIN_HOME", dir.join("home"));

        let (program, argv) = login_argv("skein-fleet", "claude");
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");

        assert_eq!(
            program, "bash",
            "the in-fleet login runs a program the sandbox does not have"
        );
        assert_eq!(&argv[..1], ["-lc"]);
        assert!(
            !argv.iter().any(|a| a == "skein-fleet"),
            "the in-fleet login still addresses a sandbox: {argv:?}"
        );
    }

    /// The cockpit's login pane spawns exactly what `skein login` attaches to.
    ///
    /// [`login_spawn_argv`] is the server's entry point and [`fleet_login`] is the CLI's, and both
    /// are one line over [`login_argv`] — which is the whole reason the private builder exists.
    /// Nothing asserted they agree, because until SKEIN-774 `login_spawn_argv` returned a `Result`
    /// and the two shapes could not be compared without unwrapping a failure that could not happen.
    /// Now they can, so the claim in the doc comment is checked rather than stated: a divergence
    /// here is a cockpit login that runs a different command from the one a person is told to run.
    ///
    /// Both halves are read under one [`crate::testutil::env_lock`], because
    /// [`crate::place::fleet_sandbox`] resolves the config and an equality between two readings of
    /// a moving value proves nothing.
    #[test]
    fn the_cockpit_login_pane_spawns_exactly_what_skein_login_attaches_to() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        std::env::set_var("SKEIN_HOME", dir.join("home"));

        let sandbox = fleet_sandbox();
        let attached = login_argv(&sandbox, "claude");
        let spawned = login_spawn_argv("claude");

        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");

        assert_eq!(
            spawned, attached,
            "the cockpit login pane and `skein login` no longer run the same command"
        );
        assert!(
            spawned.1.iter().any(|a| a.contains("claude")),
            "the runtime never reached the command the pane spawns: {spawned:?}"
        );
    }

    /// The login terminal brings its own scratch directory, and it is the same one the model call
    /// brings — asserted on the environment the login's child actually receives.
    ///
    /// This is the entry point that reported SKEIN-289: the OAuth flow completed, and the CLI then
    /// refused with `Temp directory /tmp/claude-1000 is owned by uid 0`. Both surfaces that log a
    /// fleet in — `skein login` and the cockpit's login terminal — come through `login_argv`, so
    /// this drives that argv rather than either caller.
    ///
    /// Run rather than matched: a substring check would pass on an export the shell never reached
    /// (after the `exec`, inside a false branch, quoted so it is one word). The stub stands in for
    /// `claude` and prints what it was handed.
    #[cfg(unix)]
    #[test]
    fn the_login_terminal_brings_the_same_scratch_directory_the_model_call_does() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        // The login reads which Claude Code is rolled out; here, none.
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", dir.join("skein"))
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let home = dir.join("sandbox-home");
        // Where a box's PATH looks first, because that is the PATH the login hands its runtime.
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("claude");
        crate::testutil::write_executable(
            &stub,
            "#!/usr/bin/env bash\nprintf '%s' \"${CLAUDE_CODE_TMPDIR:-the shared /tmp}\"\n",
        );

        // In-fleet, because that is the arm whose argv this machine can actually run: the host arm
        // is the same command behind an `sbx exec` hop, which the assertion below pins separately.
        let (program, argv) = login_argv("skein-fleet", "claude");

        let out = std::process::Command::new(program)
            .args(&argv)
            .env("HOME", &home)
            .env("PATH", crate::place::FLEET_PATH)
            .output()
            .expect("run the login command");
        let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
        // Not skipped when empty, as it was while the stub stood at the head of the caller's PATH,
        // where a login shell's profile could rewrite it away. The login sets the box's PATH after
        // the profile has run, so a stub it did not reach is the login's fault and fails here.
        assert_eq!(
            said,
            model_scratch_dir(&home).display().to_string(),
            "the login started the runtime in the shared /tmp, where anything that got there first \
             makes it refuse — the failure the owner met with a login that had otherwise worked"
        );

        // And the host arm carries the identical command, so the hop is a hop and not a second
        // login with its own environment.
        let (_, host_argv) = login_argv("skein-fleet", "claude");
        assert_eq!(
            host_argv.last(),
            argv.last(),
            "the login through `sbx exec` runs a different command from the in-fleet one"
        );
    }

    /// **The login runs the Claude Code every box runs, and says so when there is none**
    /// (SKEIN-1382). A `claude` in the sandbox's own `~/.local/bin` is what the login found first
    /// before; with a rollout, the rolled-out entry's runs instead. With neither, the login says the
    /// fleet has none yet rather than leaving bash's "command not found".
    ///
    /// What makes it fail: the entry's `bin` not put first on the PATH (the sandbox's stub answers);
    /// the guard dropped (bash's own error, not the sentence).
    #[cfg(unix)]
    #[test]
    fn the_login_runs_the_rolled_out_claude_and_says_when_there_is_none() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", dir.join("skein"))
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let home = dir.join("sandbox-home");
        std::fs::create_dir_all(&home).unwrap();
        let run = || {
            let (program, argv) = login_argv("skein-fleet", "claude");
            let out = std::process::Command::new(program)
                .args(&argv)
                .env_clear()
                .env("HOME", &home)
                .env("PATH", crate::place::FLEET_PATH)
                .output()
                .expect("run the login command");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let stub = |at: &std::path::Path, says: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            crate::testutil::write_executable(at, format!("#!/bin/sh\necho {says}\n"));
        };
        if crate::place::box_path("$HOME")
            .split(':')
            .any(|d| !d.contains("$HOME") && std::path::Path::new(d).join("claude").exists())
        {
            eprintln!("this machine has a claude on the box PATH; the none half is not exercised");
        } else {
            assert_eq!(run(), NO_CLAUDE_TO_LOG_IN, "none");
        }

        stub(&home.join(".local/bin/claude"), "the-sandbox-own");
        crate::testutil::plant_claude_rollout();
        let entry = super::super::versions::rolled_out_claude().expect("planted");
        stub(
            &super::super::depot::kind_dir(&super::super::versions::AGENT_CLI)
                .join(&entry)
                .join("bin/claude"),
            "the-rolled-out-one",
        );
        assert_eq!(
            run(),
            "the-rolled-out-one",
            "the login ran another claude than the one every box runs"
        );
    }

    /// `after_login` says what the share did. Pinned on the one arm a unit test reaches
    /// deterministically (a config that names no sandbox), because every other arm needs a sandbox
    /// to actually share into.
    #[test]
    fn after_login_says_what_the_share_did() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home).set("HOME", &home);
        // A fleet root of its own. The seam below means the share script never runs at all, so
        // this is the second lock on the same door rather than the one that matters — and it is
        // here because of what is behind the door: `share_login_script` globs `<fleet root>/*/`
        // and MERGES this process's credentials into every box's `home/.claude/`. Run against the
        // default `/boxes` that is the owner's live fleet, which is what happened for as long as
        // this test rested on a neighbour (SKEIN-646).
        let fleet = crate::testutil::tempdir();
        env.set("SKEIN_FLEET_ROOT", &fleet);
        // A sandbox that cannot exist.
        //
        // This used to be the whole reason the share failed, and it stopped being one: skein runs
        // *inside* the fleet sandbox now (SKEIN-576), so `sandbox_itself(name).exec` no longer hops
        // anywhere and the name it is given is never looked up. What made the share fail after that
        // was an accident in another test — a neighbour that leaves `$HOME` unset, which makes the
        // share script's `set -u` abort. Alone, with a real `$HOME`, this test ran the live share
        // against the live fleet and asserted the wrong arm.
        //
        // A login to hand over, where the one just made is: the sandbox's own HOME.
        let ahead = |hours: i64| (chrono::Utc::now().timestamp_millis() + hours * 3_600_000);
        let made = home.join(LOGIN_FILES[0]);
        std::fs::create_dir_all(made.parent().unwrap()).unwrap();
        std::fs::write(
            &made,
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","scopes":["user:inference"],"refreshTokenExpiresAt":{},"expiresAt":{}}}}}"#,
                ahead(500),
                ahead(8)
            ),
        )
        .unwrap();
        // The config still names an impossible sandbox, because `fleet_sandbox()` must answer
        // something and a test that let it answer `skein-fleet` would be naming this machine's real
        // fleet in a string it hands to a shell.
        std::fs::write(
            crate::config::config_json(),
            r#"{"fleet_sandbox": "skein-no-such-sandbox-for-tests"}"#,
        )
        .unwrap();
        // What actually makes the share fail, said by the test rather than inherited: the one seam
        // a fleet-scope command passes through, standing in with a command that refuses. The timeout
        // and the exit-code handling stay production's, so the `Err` arm is reached the way a real
        // failure reaches it.
        let _stood_in = crate::place::seam::install(Box::new(|argv: &[String]| {
            // The read that saves the login, whose HOME is the fixture's here.
            if crate::place::seam::asks(argv, &[&["cat \"$HOME\"/"]]) {
                return Some(argv.to_vec());
            }
            if !crate::place::seam::asks(argv, &[&["SKEIN_SHARE"]]) {
                return None;
            }
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                "echo 'no sandbox to share into' >&2; exit 1".into(),
            ])
        }));

        let said = after_login("claude");
        assert_eq!(said.len(), 1, "one outcome sentence, got: {said:?}");
        // The failure's own words belong to whatever refused — a missing sandbox, a timeout, a
        // transport that could not start — and pinning them here would make this a test of that
        // message rather than of the wiring. What must hold is the SHAPE `share_outcome` promises:
        // the login worked, the running boxes did not get it, and here is what happens next.
        assert!(
            said[0].contains("logged in, but could not hand it to the boxes already running")
                && said[0].contains("session next starts"),
            "the share outcome must say why it could not hand the login over and what happens \
             instead: {}",
            said[0]
        );

        // Left without signing in, or with only a login that has died: nothing is handed over, so
        // nothing says that new boxes inherit one.
        let dead = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","scopes":["user:inference"],"refreshTokenExpiresAt":{},"expiresAt":{}}}}}"#,
            ahead(-1),
            ahead(-9)
        );
        for body in ["{}", dead.as_str()] {
            std::fs::write(&made, body).unwrap();
            std::fs::remove_dir_all(fleet_home_dir()).ok();
            assert_eq!(after_login("claude"), ["no claude login was made"]);
        }
    }

    /// Every arm of the share sentence, without a sandbox to share into. The wording is the
    /// contract: the CLI prints these lines and the login socket sends them, so a drifted sentence
    /// drifts on two surfaces at once.
    #[test]
    fn the_share_outcome_has_a_sentence_for_each_arm() {
        let none = share_outcome("claude", Ok(vec![]));
        assert!(
            none.contains("no existing boxes"),
            "an empty fleet must be told it lost nothing: {none}"
        );
        let some = share_outcome("claude", Ok(vec!["alpha".into(), "beta".into()]));
        assert!(
            some.contains("2 existing box(es)") && some.contains("alpha, beta"),
            "the boxes that now hold the login must be named: {some}"
        );
        let err = share_outcome("claude", Err("sandbox down".into()));
        assert!(
            err.contains("sandbox down") && err.contains("session next starts"),
            "a failed share must carry the why and the recovery: {err}"
        );
    }

    /// **A login skein could not read is not a login that is absent** (SKEIN-347).
    ///
    /// The capture asked the sandbox for the bytes with `.unwrap_or_default()`, so an exec that
    /// timed out, or a sandbox that was not answering, produced an empty `Vec<u8>` — and
    /// `login_move` judged that emptiness as "the sandbox carries no credential". From there
    /// `(absent here, present there)` is `Restore`, which pushes the host's copy back DOWN over a
    /// live login the read simply failed to see.
    ///
    /// Asked of [`sync_fleet_login_with`], which every sync goes through. `capture_fleet_login`,
    /// which turned its failures into an `Err` for the resize that was about to destroy the HOME,
    /// went with that resize (SKEIN-1811); the property it was tested through did not.
    ///
    /// Driven against a sandbox that does not exist, because that is a read that genuinely fails
    /// rather than one that answers "no file" — and the two used to be the same value.
    #[test]
    fn a_login_read_that_failed_moves_nothing_and_says_so() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // Pinned because this reaches a `Place`. It used to be safe by a SECOND condition rather
        // than by design — the agent client needed an address AND a token, and an empty temp
        // `$SKEIN_HOME` gave it no token, so the call fell to the fake `sbx` below. That was one
        // minted token away from not being true: the five tests
        // that reached this machine's live fleet on 2026-09-05 were exactly the ones that minted a
        // token into their own `$SKEIN_HOME` first (SKEIN-530).
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        // A home of the test's own, or the sync would move no login at all (`home_logins_are_ours`).
        let mut pins = env_pins();
        pins.set("HOME", &home);

        let kept = fleet_home_dir().join(LOGIN_FILES[0]);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        let live = br#"{"claudeAiOauth":{"accessToken":"skein-test-sk-live","refreshToken":"r"}}"#;
        std::fs::write(&kept, live).unwrap();

        let failed = sync_fleet_login_with("skein-no-such-sandbox-for-a-test", true);
        assert!(
            failed.iter().any(|(rel, _)| *rel == LOGIN_FILES[0]),
            "a read that could not run reported no failure for the login file it could not read: \
             {failed:?}"
        );
        assert_eq!(
            std::fs::read(&kept).unwrap(),
            live,
            "a failed read was treated as an absent login and moved the kept copy"
        );

        std::env::remove_var("SKEIN_HOME");
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **A fleet that is saved, destroyed and created again on the host comes back logged in**
    /// (SKEIN-714).
    ///
    /// The item was filed when the only thing that copied the login out was a resize nobody could
    /// reach, so `skein save`, `sbx rm -f` and `sbx create` left the login inside the sandbox that
    /// was deleted. Today the kept copy is under `$SKEIN_HOME/private/fleet-home`, on the volume
    /// the create line mounts first ([`fleet_serve_mounts`]) and a destroy does not touch; the
    /// minute's [`heal_logins`] writes it; and the first box start in a new sandbox,
    /// [`ensure_fleet`], puts it back. This drives that whole sequence against one pinned
    /// `$SKEIN_HOME` and two sandbox HOMEs, the second empty, as a rebuilt one is.
    ///
    /// The crossing is stood in for so each script runs under the fixture's sandbox HOME: the login
    /// scripts for real, every other provisioning step as `true`. The credential is a fixture, and
    /// what is asserted is file presence and that the bytes match, never what they say.
    ///
    /// **What would make it fail:** [`ensure_fleet`] no longer restoring the kept copy (the last
    /// assertion), or the tick no longer saving it to the volume (the first).
    #[test]
    fn a_fleet_rebuilt_on_the_host_comes_back_with_its_login() {
        use std::sync::{Arc, Mutex};
        let _g = env_lock();
        // The host volume, which `sbx rm -f` leaves alone.
        let volume = tempdir();
        // The first sandbox's own HOME, and the rebuilt one's: VM-local, so not the same directory.
        let first = tempdir();
        let rebuilt = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &volume);
        env.set("SKEIN_FLEET_ROOT", volume.join("fleet"));
        std::fs::create_dir_all(volume.join("fleet")).unwrap();
        std::fs::write(
            crate::state::home::config(&volume),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();

        let sandbox_home = Arc::new(Mutex::new(first.to_path_buf()));
        let ran = Arc::new(Mutex::new(0usize));
        let (at, count) = (sandbox_home.clone(), ran.clone());
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            if !script.contains(LOGIN_FILES[0]) {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::FLEET,
                        crate::testutil::crossings::INSTALL,
                    ],
                );
            }
            *count.lock().unwrap() += 1;
            Some(vec![
                "env".to_string(),
                format!("HOME={}", at.lock().unwrap().display()),
                "bash".into(),
                "-c".into(),
                script,
            ])
        }));

        // `skein login` in the first sandbox, then the minute's tick.
        let logged_in = first.join(LOGIN_FILES[0]);
        std::fs::create_dir_all(logged_in.parent().unwrap()).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        std::fs::write(
            &logged_in,
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-before-rebuild","refreshToken":"r","scopes":["user:inference"],"refreshTokenExpiresAt":{}}}}}"#,
                now_ms + 86_400_000
            ),
        )
        .unwrap();
        heal_logins().expect("the tick could not run");
        let kept = fleet_home_dir().join(LOGIN_FILES[0]);
        assert!(
            kept.starts_with(volume.as_ref() as &std::path::Path) && kept.exists(),
            "the tick did not keep the login on the volume, so a rebuild has nothing to put back"
        );

        // `sbx rm -f` and `sbx create`: the first sandbox's HOME is gone, the new one is empty, and
        // the volume is the same.
        drop(first);
        *sandbox_home.lock().unwrap() = rebuilt.to_path_buf();
        assert_eq!(
            signed_in_runtimes(),
            ["claude"],
            "the rebuilt fleet reported itself signed out before any box started"
        );

        // The first box start in the new sandbox.
        *ran.lock().unwrap() = 0;
        let _ = ensure_fleet("skein-fleet");
        let restored = rebuilt.join(LOGIN_FILES[0]);
        assert!(
            restored.exists(),
            "a fleet rebuilt on the host came back with no login: the first box start did not put \
             the kept copy back, so the person has to `skein login` again"
        );
        assert!(
            std::fs::read(&restored).unwrap() == std::fs::read(&kept).unwrap(),
            "the login put back into the rebuilt sandbox is not the one the volume kept"
        );
        assert!(
            *ran.lock().unwrap() >= 1,
            "no login script reached the rebuilt sandbox, so the restore above was not this one's"
        );
    }

    /// **A login that could not be read or put back says what tries again** (SKEIN-752): the
    /// minute's heal reads it, and a box start restores it.
    ///
    /// **What would make this fail:** either line going back to saying only what was not damaged.
    #[test]
    fn a_login_that_could_not_be_read_or_restored_says_what_tries_again() {
        assert!(login_unread(
            ".claude/.credentials.json",
            "skein-fleet",
            "timed out",
            true
        )
        .contains("skein reads it again within a minute; if this keeps coming back"));
        assert!(
            login_unrestored(".claude/.credentials.json", "skein-fleet", "e").contains(
                "the next box start tries again, and `skein login` signs the fleet in directly"
            )
        );
    }

    /// **A kept copy that could not be written names its file, and a login left early names the
    /// command again** (SKEIN-752).
    ///
    /// **What would make this fail:** the save line dropping the path, or the exit going back to a
    /// bare code.
    #[test]
    fn a_login_not_saved_or_left_early_says_what_next() {
        assert!(
            login_unsaved(".claude/.credentials.json", "skein-fleet", "/v/kept.json")
                .contains("/v/kept.json is what it cannot write")
        );
        assert!(login_exited("claude", "skein-fleet", 130)
            .contains("nothing was handed to the boxes. `skein login claude` starts it again"));
    }
}
