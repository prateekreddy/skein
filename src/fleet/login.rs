//! What a login is and which copy is best: the launcher's merge, healing a dead login from a
//! live one, and sharing the fleet's login with every box.

use super::*;

/// Putting one login into one file — the ONE implementation of it, shared by both scripts that do.
///
/// **Two spellings of a merge is how the grants got destroyed.** `heal_logins_script` merges, and
/// its own comment claimed "the same rule the launcher's own credential sync already enforces";
/// [`share_login_script`] — the path an interactive `skein login` runs, and the one the owner
/// reports as the only one that works — did a whole-file `cp`. So every login handed every box the
/// sandbox's `mcpOAuth` and destroyed the box's own, which is its identity at a work-tracking
/// gateway and says nothing of whether its agent is signed in, so `rank` ignores those grants when
/// judging a login (SKEIN-489). A shared string cannot drift; two of them did.
///
/// Interpolated into a `format!`, so it carries no `{}` of its own to escape — which is the second
/// reason it is here rather than inline.
///
/// **Every file is reached without following a link below its home** (SKEIN-1316). A box writes
/// its own HOME, and this runs at fleet scope as the same uid, so a plain `open` of a box's
/// `.claude/.credentials.json` reads whatever the box linked there — another login the uid can
/// read, which the election then spreads to the box's siblings and, on the vacuum clause, to the
/// fleet's own copy. A link at `.claude` itself does the same for writes: the merge lands in the
/// directory the box chose, `$HOME/.claude` included, past the guard on that copy. So `held_dir`
/// opens the home (the sandbox's `$HOME`, or the fleet root, both named by skein rather than by a
/// box) and walks every component under it with `O_NOFOLLOW`, and `own` opens the file in that
/// held directory with `O_NOFOLLOW | O_NONBLOCK` and keeps it only if `fstat` says it is a regular
/// file: the launcher's `login_life` and `merge_login` read a box's copy the same way (SKEIN-1303),
/// and `boxfile` is the host's spelling of the same rule.
const LOGIN_MERGE_PY: &str = r#"
import errno, secrets, stat

KEYS = ("accessToken", "refreshToken")
# The directories a path is measured from: named by skein, never by a box. Below the longest one
# that contains a path, nothing is followed.
ANCHORS = tuple(a for a in (os.environ.get("HOME", ""), os.environ.get("SKEIN_LOGIN_ROOT", "")) if a)


def held_dir(path, make=False):
    """A descriptor for the directory at `path`, reached from its anchor without following a link.

    With `make`, a missing directory under the anchor is created, mode 0700, as the walk reaches it.
    Raises OSError for a link, a non-directory, or a path under no anchor."""
    under = [a for a in ANCHORS if path == a or path.startswith(a.rstrip("/") + "/")]
    if not under:
        raise OSError(path + " is under no home skein knows")
    anchor = max(under, key=len)
    fd = os.open(anchor, os.O_RDONLY | os.O_DIRECTORY)
    try:
        for part in [p for p in path[len(anchor):].split("/") if p]:
            if make:
                try:
                    os.mkdir(part, 0o700, dir_fd=fd)
                except FileExistsError:
                    pass
            below = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            os.close(fd)
            fd = below
    except BaseException:
        os.close(fd)
        raise
    return fd


def own(path):
    """`(json, stat)` of the regular file at `path`, or OSError/ValueError — never a link's target,
    never a FIFO's writer, never a file reached through a linked directory."""
    where = held_dir(os.path.dirname(path))
    try:
        fd = os.open(os.path.basename(path), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=where)
    finally:
        os.close(where)
    with os.fdopen(fd) as f:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise OSError(path + " is not a regular file")
        return json.load(f), st


def blocks(data):
    b = data.get("claudeAiOauth")
    if isinstance(b, dict):
        yield b


def carries(path):
    """Is there a login in this file at all — the husk test, and never `mcpOAuth`.

    A file can hold those grants beside blanked tokens, so counting them would make it a login."""
    try:
        data, _ = own(path)
    except Exception:
        return False
    if not isinstance(data, dict):
        return False
    return any(
        any(str(b.get(k) or "").strip() for k in KEYS) for b in blocks(data)
    )


def merged(source_path, dest_path):
    """The LOGIN blocks move; nothing else does.

    `mcpOAuth` in particular stays where it is: that block holds per-box grants for MCP servers, and
    a box's work-tracking gateway belongs to its repository.

    A destination that is there and cannot be read raises, so it is left as it is: it may hold those
    grants. Nothing at the name, a link or something else that is not a file (`own` refuses those
    with ELOOP, ENXIO or no errno), and a file that is not JSON all start empty, as the start's
    `merge_login` has it."""
    src, _ = own(source_path)
    try:
        dst, _ = own(dest_path)
    except OSError as e:
        if e.errno not in (None, errno.ENOENT, errno.ELOOP, errno.ENXIO):
            raise
        dst = {}
    except ValueError:
        dst = {}
    if not isinstance(dst, dict):
        dst = {}
    if isinstance(src.get("claudeAiOauth"), dict):
        dst["claudeAiOauth"] = src["claudeAiOauth"]
    return dst


def place(source_path, dest_path, times=None):
    """Give the destination the source's login, and say whether anything actually changed.

    Through a temporary and a rename, because a running agent reads this file and a half-written one
    is a logged-out box. `times` carries the SOURCE's timestamps IN NANOSECONDS where the caller
    wants the destination to age with the credential rather than with the copy — nanoseconds because
    the mtime is a tiebreak, and a copy rounded a hundred nanoseconds past its own source outranks
    it and starts the two trading places.

    Returns False when there was nothing to do, and then nothing is written: a tick that runs every
    minute must not rewrite identical bytes, or the mtime tiebreak above moves for nothing."""
    try:
        want = merged(source_path, dest_path)
    except Exception:
        return False
    try:
        have, _ = own(dest_path)
    except Exception:
        have = None
    if have == want:
        return False
    # Written inside the held directory, by name relative to it: a link at `.claude` (or anywhere
    # under the home) refuses the write rather than carrying it somewhere the box chose. The
    # temporary is a new file under an unguessable name — mode "x", so an existing name, a link
    # included, is refused rather than opened — at 0600 from its creation (a umask only narrows
    # it), and the rename replaces whatever was at the name rather than writing through it.
    try:
        where = held_dir(os.path.dirname(dest_path), make=True)
    except Exception:
        return False
    name = os.path.basename(dest_path)
    tmp = ".skein-login-" + secrets.token_hex(8)
    try:
        try:
            opener = lambda path, flags: os.open(path, flags | os.O_NOFOLLOW, 0o600, dir_fd=where)
            with open(tmp, "x", opener=opener) as f:
                json.dump(want, f)
            os.replace(tmp, name, src_dir_fd=where, dst_dir_fd=where)
        except Exception:
            try:
                os.unlink(tmp, dir_fd=where)
            except OSError:
                pass
            return False
        if times is not None:
            try:
                os.utime(name, ns=times, dir_fd=where, follow_symlinks=False)
            except (OSError, NotImplementedError):
                pass
    finally:
        os.close(where)
    return True
"#;

/// The files that make a login a login, relative to a HOME.
pub(super) const LOGIN_FILES: [&str; 1] = [".claude/.credentials.json"];

/// The token keys that mean "signed in", in Claude Code's `claudeAiOauth` block. Codex's
/// `auth.json` shapes were read here too until SKEIN-1511 removed that runtime.
pub(super) const LOGIN_KEYS: [&str; 2] = ["accessToken", "refreshToken"];

/// Does this credentials file actually contain a login?
///
/// The `claudeAiOauth` block, never `mcpOAuth`: that block holds a per-repo grant for an
/// MCP server, and an MCP token says nothing about whether the *agent* is signed in. Counting it
/// would make a login of a husk, a file with its tokens blanked and its grants kept.
///
/// Unparseable or empty ⇒ `false`, which is the safe direction: it only ever declines to propagate.
pub(super) fn carries_login(bytes: &[u8]) -> bool {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    let has = |b: Option<&serde_json::Value>| {
        b.and_then(|b| b.as_object()).is_some_and(|b| {
            LOGIN_KEYS.iter().any(|k| {
                b.get(*k)
                    .and_then(|t| t.as_str())
                    .is_some_and(|t| !t.trim().is_empty())
            })
        })
    };
    has(v.get("claudeAiOauth"))
}

/// What the host holds for one runtime, as reporting judges it.
///
/// [`carries_login`] answers "is there a login here" and nothing else; it never looks at expiry.
/// That is the right question for propagation (a dead token still seeds boxes — a heal can replace
/// it, where nothing can replace a void) and the wrong one for reporting: on a fleet-wide logout
/// every surface would say "signed in", so the symptom would read as "each box needs a login"
/// instead of "the fleet's credential is dead". This type is the reporting answer; propagation
/// keeps asking [`carries_login`], and the one guard there that consults expiry counts `Stale` as
/// usable, exactly as it counts `Live` (`login_move`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginState {
    /// A credential a box can use, or refresh into one.
    Live,
    /// Tokens whose refresh token has not expired, but whose last successful refresh is older than
    /// a working login goes without ([`STALE_AFTER_MS`]). Claude Code supersedes the previous
    /// refresh token on every refresh and nothing in the superseded file says so, so this is the
    /// one sign in the file that another copy may have taken its place
    /// (docs/decisions/login-is-judged-by-its-last-refresh.md). `refreshed_at_ms` is its
    /// `expiresAt`: the access token it last got worked until then. Of one file; the fleet's
    /// answer is its freshest copy's (`fleet::freshest_state`).
    Stale { refreshed_at_ms: i64 },
    /// Tokens are present but the refresh token died then — every box holds the same dead one,
    /// and the fix is one `skein login`, not one per box.
    Expired { at_ms: i64 },
    /// No credential: missing file, unparseable, a husk with its tokens blanked, one that Claude
    /// Code does not take for a login ([`login_state`]), or one that expires later than a real one
    /// can ([`EXPIRY_LIMIT_MS`]).
    Absent,
}

/// **How long past its `expiresAt` a login goes before reporting calls it [`LoginState::Stale`]:
/// 12 hours.**
///
/// The access token Claude Code holds lives about 8 hours (measured on a live fleet), and a working
/// login renews it the next time it is used after that, so `expiresAt` falls into the past every
/// few hours as an ordinary matter. [`heal_logins`] runs every 60 seconds and carries the freshest
/// box copy to the others, so a copy 12 hours past its `expiresAt` has gone 20 hours without a
/// refresh, two and a half token lives. The 4 hours beyond one token life are the margin for a box
/// that sits idle past its token's end before its next turn.
pub const STALE_AFTER_MS: i64 = 12 * 60 * 60 * 1000;

/// **How far ahead of now a login's `expiresAt` may be before no copy holding it is a candidate: 24
/// hours**, three lives of the access token it dates (about 8 hours, [`STALE_AFTER_MS`]).
///
/// `expiresAt` elects the copy every box is given, and a box writes its own copy. A real token can
/// expire at most one life from now, so a later date says nothing about a refresh that happened: it
/// is a made-up file, such as a test's. Such a copy is worth what no login is worth, in both elections
/// (`rank()` in [`heal_prelude`], and `boxstart::login_life`) and in reporting ([`login_state`]). The
/// two lives of margin are for a clock that is wrong and for a token that comes to live longer; if
/// one ever lives longer than this, the tick says which copies it turned down.
pub const EXPIRY_LIMIT_MS: i64 = 24 * 60 * 60 * 1000;

/// How long ago `then_ms` was, in whole hours.
pub fn hours_ago(then_ms: i64, now_ms: i64) -> i64 {
    (now_ms - then_ms).max(0) / (60 * 60 * 1000)
}

/// How long ago `then_ms` was, in the words a sentence about a login uses
/// ([`crate::state::login::hours_words`]).
pub fn login_ago(then_ms: i64, now_ms: i64) -> String {
    crate::state::login::hours_words(hours_ago(then_ms, now_ms))
}

/// **Judge one credentials file as reporting does**, against `now_ms`: what its tokens are worth
/// ([`tokens_state`]), of a login that Claude Code takes for one. One it does not take is
/// [`LoginState::Absent`], since the agent asks for a sign-in over it (SKEIN-2104).
pub fn login_state(bytes: &[u8], now_ms: i64) -> LoginState {
    match claude_takes(bytes) {
        true => tokens_state(bytes, now_ms),
        false => LoginState::Absent,
    }
}

/// Whether Claude Code takes the `claudeAiOauth` block for a login: an access token in it, and the
/// scope that lets it ask a model. With only a refresh token, or with no such scope, it says "Not
/// logged in" and never refreshes (`the_cli_and_skein_agree_on_which_file_is_a_login`).
///
/// **Reporting's question only.** What carries a login between copies asks whether one is present
/// ([`carries_login`], docs/decisions/propagation-is-not-reporting.md).
fn claude_takes(bytes: &[u8]) -> bool {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    let block = &v["claudeAiOauth"];
    let token = block["accessToken"].as_str().unwrap_or_default();
    let scopes = block["scopes"].as_array();
    !token.trim().is_empty() && scopes.is_some_and(|s| s.iter().any(|s| s == "user:inference"))
}

/// What the tokens in one credentials file are worth, against `now_ms`, whether or not Claude Code
/// takes the file for a login. The guard on the fleet's own move asks this (`login_move`).
///
/// **`refreshTokenExpiresAt` decides whether it is dead** — the same eyes as the launcher's heal
/// script (`rank()` in [`heal_logins_script`]), which keeps a copy as a candidate on that field
/// alone. Like the heal script, only a positive number counts as a recorded expiry, and a shape that
/// records none is not dead: the honest reading of "it did not say" is not "it is dead".
///
/// **`expiresAt` decides whether a copy that is not dead is [`LoginState::Stale`]**: its last
/// successful refresh, more than [`STALE_AFTER_MS`] ago. A past `expiresAt` inside that window is
/// the ordinary state of a healthy login, and a shape that records none is `Live`. The
/// `claudeAiOauth` block's fields are the ones believed, which is the heal script's walk exactly;
/// `the_host_and_the_launcher_agree_on_what_a_login_is` holds the two implementations together on
/// what is dead.
pub(super) fn tokens_state(bytes: &[u8], now_ms: i64) -> LoginState {
    if !carries_login(bytes) {
        return LoginState::Absent;
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return LoginState::Absent;
    };
    for block in [v.get("claudeAiOauth")]
        .into_iter()
        .flatten()
        .filter_map(|b| b.as_object())
    {
        let carries = LOGIN_KEYS.iter().any(|k| {
            block
                .get(*k)
                .and_then(|t| t.as_str())
                .is_some_and(|t| !t.trim().is_empty())
        });
        if !carries {
            continue;
        }
        let dies = block
            .get("refreshTokenExpiresAt")
            .and_then(|d| d.as_i64())
            .filter(|d| *d > 0);
        if let Some(at_ms) = dies.filter(|at_ms| *at_ms <= now_ms) {
            return LoginState::Expired { at_ms };
        }
        let refreshed = block
            .get("expiresAt")
            .and_then(|d| d.as_i64())
            .filter(|d| *d > 0);
        return match refreshed {
            Some(at_ms) if at_ms > now_ms.saturating_add(EXPIRY_LIMIT_MS) => LoginState::Absent,
            Some(refreshed_at_ms) if now_ms - refreshed_at_ms > STALE_AFTER_MS => {
                LoginState::Stale { refreshed_at_ms }
            }
            _ => LoginState::Live,
        };
    }
    // Unreachable while `carries_login` and the walk above agree on what carrying means — but if
    // they ever drift, declining to report a login is the direction that only under-claims.
    LoginState::Absent
}

/// One runtime's login as the host reports it. Reporting only — nothing that seeds or heals reads
/// this; those paths keep [`carries_login`] and [`heal_logins_script`]'s own judgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeLogin {
    pub runtime: &'static str,
    pub state: LoginState,
}

/// A runtime whose kept credential has died, and when — the "when" is what turns "each box wants a
/// login" into "the fleet's credential died Tuesday". Serialized into `/api/health`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExpiredLogin {
    pub runtime: String,
    /// RFC3339, UTC.
    pub expired_at: String,
}

/// A runtime whose kept credential is [`LoginState::Stale`], and when it last worked — the
/// `expiresAt` of the access token it last got. Serialized into `/api/health`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StaleLogin {
    pub runtime: String,
    /// RFC3339, UTC.
    pub worked_until: String,
    /// What it is, in one sentence ([`stale_login_says`]): the Inbox's headline for it.
    pub says: String,
}

/// What a stale fleet login is, in one sentence — the Inbox's headline for it and `skein doctor`'s
/// line, so the two say the same thing. `ago` is [`login_ago`]'s words, of the freshest copy.
pub fn stale_login_says(runtime: &str, ago: &str) -> String {
    format!(
        "No copy of the fleet's {runtime} sign-in has worked for {ago}, so it may have been \
         replaced by a sign-in made somewhere else."
    )
}

/// The judgement every heal script shares: what one copy of a login is worth (`rank()`), and that
/// rank as one word (`stamp_of()`), which is all of a copy that leaves the sandbox.
fn heal_prelude() -> String {
    let merge = LOGIN_MERGE_PY;
    let limit = EXPIRY_LIMIT_MS;
    format!(
        r#"import json, os, sys, tempfile, time

# WHICH COPY IS THE FLEET'S LOGIN, and which of the others have to be given it.
#
# Two fields, two jobs, and collapsing them into one is what broke this twice.
#
# `refreshTokenExpiresAt` decides CANDIDACY. A refresh token past its own expiry cannot be renewed
# into anything, so a copy holding one is not a source. A shape that records none stays a candidate
# and ranks below anything that does: the honest reading of "it did not say" is not "it is dead".
#
# `expiresAt` decides WHICH CANDIDATE WINS, and that half was missing. It is the only evidence IN
# THE FILE that a credential actually WORKS: an access token can only be obtained by successfully
# exercising the refresh token, so a fresh `expiresAt` reports a refresh that HAPPENED, where
# `refreshTokenExpiresAt` is a claim about the future that an invalidated credential goes on making
# to the day it was minted to die. A dead login cannot claim a refresh it never made.
#
# Measured on a live fleet, 2026-08-29: five copies, FOUR distinct refresh tokens, every one
# claiming hundreds of hours of life. Ranking by the claim elected a copy two boxes were already
# logged out of and left the working one last; ranking by the last successful refresh elects the
# copy that had just been used.
#
# And an `expiresAt` further ahead than a real token's life reports nothing that happened, so a copy
# holding one is no candidate either; `BEYOND` keeps the paths of those, for the tick to name.
NOW = time.time() * 1000
LIMIT = NOW + {limit}
BEYOND = set()
{merge}

def number(value):
    """The value if it is a real number, else None. `bool` is an `int` in Python, and `True` read as
    an expiry is a login dated 1970 — the launcher's `login_life` guards the same trap."""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    return value


def rank(path):
    """How good this credential is, or None if nothing may be seeded from it.

    A tuple, because it sorts: last successful refresh first, then the file's own mtime as the
    tiebreak for shapes that record no expiry at all.

    **This is the launcher's `login_life` written in another language, deliberately statement for
    statement** — the same walk over the same blocks, the same expiry fields, the
    same max across them, the same mtime tiebreak. It has to be: the two run on opposite sides of
    the box boundary on the same files, and when they drifted apart they elected opposite winners on
    a live fleet. `the_two_elections_agree_on_which_login_is_best` runs both over one fixture set
    and is what holds them together."""
    try:
        data, st = own(path)
    except Exception:
        return None
    if not isinstance(data, dict):
        return None
    found, worked = False, 0
    for b in blocks(data):
        # Never `mcpOAuth`: those grants are no login, and would make every corpse look alive.
        if not any(str(b.get(k) or "").strip() for k in KEYS):
            continue
        dies, v = number(b.get("refreshTokenExpiresAt")), number(b.get("expiresAt"))
        # Python reads `NaN` and `1e999` where the box's start calls the file not JSON.
        if any(n is not None and n - n != 0 for n in (dies, v)):
            continue
        if dies is not None and dies <= NOW:
            continue
        if v is not None and v > LIMIT:
            BEYOND.add(path)
            continue
        found = True
        if v is not None and v > 0:
            worked = max(worked, int(v))
    if not found:
        return None
    return (worked, st.st_mtime)


def stamp_of(key):
    """A rank as one word: what the plan is made from and what the copy is checked against before
    it is given anything."""
    return "none" if key is None else "%d:%r" % (key[0], key[1])
"#
    )
}

/// **What each copy of the fleet's login is worth, and nothing of what is in it**: one line per
/// copy, `rank<TAB><rel><TAB>fleet|box<TAB><stamp><TAB><path>`, the sandbox's `$HOME` copy first,
/// and a `beyond<TAB><path>` line for each that expires later than a real login can
/// ([`EXPIRY_LIMIT_MS`]). The copies are the sandbox's and those of `boxes`, and nothing else under
/// the fleet root is looked at. [`heal_logins`] reads it ([`heal_copies`]), the login noun decides
/// (`state::login::reconcile`), and [`heal_place_script`] carries the plan out.
///
/// Separated from [`heal_logins`] so a test can drive it against a fixture of box roots rather than
/// against a sandbox.
pub(super) fn heal_logins_script(boxes: &[Name]) -> String {
    let prelude = heal_prelude();
    let root = sh_quote(&fleet_root());
    let files = LOGIN_FILES
        .iter()
        .map(|rel| sh_quote(rel))
        .collect::<Vec<_>>()
        .join(" ");
    let homes = boxes
        .iter()
        .map(|name| format!(" {}/home/\"$rel\"", sh_quote(&box_root(name))))
        .collect::<String>();
    format!(
        r#"set -u
command -v python3 >/dev/null 2>&1 || exit 0
for rel in {files}; do
  SKEIN_LOGIN_ROOT={root} SKEIN_LOGIN_REL="$rel" python3 - "$HOME/$rel"{homes} <<'SKEIN_HEAL'
{prelude}

# **A box with no credentials file is a copy worth nothing, not no copy** (SKEIN-2104): signing out
# in Claude Code deletes the file, and such a box is given the login as one with blanked tokens is,
# and as its next start would give it. A box with no `.claude` has not started, and its start gives
# it one. The sandbox's own is listed whatever is there.
paths = sys.argv[1:2] + [p for p in sys.argv[2:] if os.path.isdir(os.path.dirname(p))]
rel = os.environ.get("SKEIN_LOGIN_REL", "")
for p in paths:
    whose = "fleet" if p == sys.argv[1] else "box"
    print("\t".join(["rank", rel, whose, stamp_of(rank(p)), p]))
    if p in BEYOND:
        print("beyond\t" + p)
SKEIN_HEAL
done
"#
    )
}

/// The copies [`heal_logins_script`] turned down for expiring later than a real login can, in a
/// sentence each.
fn beyond_said(ranks: &str) -> Vec<String> {
    ranks
        .lines()
        .filter_map(|line| line.strip_prefix("beyond\t"))
        .map(|path| {
            format!(
                "skein: the Claude login in {path} says it expires more than {} hours from now, \
                 which no real one does, so it is given to no other box and is replaced by one \
                 that works when there is one.",
                EXPIRY_LIMIT_MS / (60 * 60 * 1000)
            )
        })
        .collect()
}

/// **The boxes the fleet's login is shared between**: [`login_boxes`].
#[derive(Debug, Default, PartialEq)]
pub(super) struct LoginBoxes {
    /// Every box that is given the login and may be the source of it.
    pub boxes: Vec<Name>,
    /// Why each box skein could not tell about was left alone, a sentence each.
    pub left: Vec<String>,
}

/// **Which boxes share the fleet's login, from skein's own records and never from what a directory
/// holds**: every box placed in this fleet's sandbox except a visiting box, which runs another
/// machine's job and is neither given the login nor a source of it (`repos::visiting`).
///
/// Every repo's boxes are here, by design: one login serves the whole fleet and its refresh token
/// rotates, so a refresh in any box has to reach every other
/// (docs/decisions/login-is-judged-by-its-last-refresh.md).
///
/// A box is a visiting one by its placement record's purpose or by a visiting record of its name. A
/// box either of those cannot be read for is left alone, and said. A directory no record names is no
/// box. `Err` when the placement records cannot be listed.
pub(super) fn login_boxes() -> Result<LoginBoxes, String> {
    let placed = crate::place::placed_boxes(&fleet_sandbox())?;
    let visiting = crate::repos::visiting::all_or_why(&crate::config::skein_home());
    let left_alone = |name: &Name, why: &str| {
        format!(
            "skein: {name} is not given the fleet's Claude login, and the login in it is not \
             shared, because skein cannot tell what kind of box it is: {why}"
        )
    };
    let mut out = LoginBoxes::default();
    for (name, record) in placed.boxes {
        if record.purpose == crate::place::Purpose::Visiting {
            continue;
        }
        match &visiting {
            // Only a name with the prefix can be a visiting box's.
            Err(why) if name.starts_with(crate::repos::visiting::PREFIX) => {
                out.left.push(left_alone(&name, why));
            }
            Ok(all) if all.iter().any(|v| v.box_name == name.as_str()) => {}
            _ => out.boxes.push(name),
        }
    }
    out.left.extend(
        placed
            .unreadable
            .iter()
            .map(|u| left_alone(&u.name, &u.why)),
    );
    Ok(out)
}

/// The sentences of `now` that the last call did not have: a tick says a thing when it starts, and
/// again only after it has stopped.
fn newly(now: Vec<String>) -> Vec<String> {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let new = now.iter().filter(|s| !said.contains(s)).cloned().collect();
    *said = now;
    new
}

/// Each copy of one login file as [`heal_logins_script`] ranked it, with its stamp as printed.
pub(super) type Ranked = Vec<(crate::state::login::Copy, String)>;

/// One login file's plan, as [`heal_place_script`] carries it out: the fleet's own copy's path,
/// the source and its stamp, and each copy to give it to with the stamp it had.
pub(super) struct HealPlan {
    pub home: String,
    pub source: String,
    pub stamp: String,
    pub give: Vec<(String, String)>,
}

/// One login file's copies, read from what [`heal_logins_script`] printed, by the file they are
/// copies of. A line that does not read is not a copy.
pub(super) fn heal_copies(ranks: &str) -> Vec<(String, Ranked)> {
    let mut by_rel: Vec<(String, Ranked)> = Vec::new();
    for line in ranks.lines() {
        let mut f = line.splitn(5, '\t');
        let (Some("rank"), Some(rel), Some(whose), Some(stamp), Some(path)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        let rank = match stamp {
            "none" => None,
            s => match s.split_once(':').map(|(w, m)| (w.parse(), m.parse())) {
                Some((Ok(w), Ok(m))) => Some((w, m)),
                _ => continue,
            },
        };
        let copy = crate::state::login::Copy {
            path: path.to_string(),
            rank,
            fleet: whose == "fleet",
        };
        match by_rel.iter_mut().find(|(r, _)| r == rel) {
            Some((_, copies)) => copies.push((copy, stamp.to_string())),
            None => by_rel.push((rel.to_string(), vec![(copy, stamp.to_string())])),
        }
    }
    by_rel
}

/// **The plan carried out, inside the sandbox**: for each login file, `source`'s login given to
/// each copy the plan names, each only while its rank, and the source's, are still what the plan
/// was made from. A copy that refreshed in between is not overwritten with an older one; the next
/// tick plans again. Prints each path written, and a `promoted<TAB><source>` line when the fleet's
/// own copy was given a box's ([`heal_told`]).
pub(super) fn heal_place_script(plans: &[HealPlan]) -> String {
    let prelude = heal_prelude();
    let root = sh_quote(&fleet_root());
    let start = sh_quote(&super::boxstart::box_start_bin());
    let mut script = String::from("set -u\ncommand -v python3 >/dev/null 2>&1 || exit 0\n");
    for HealPlan {
        home: home_path,
        source,
        stamp: source_stamp,
        give,
    } in plans
    {
        let args = give
            .iter()
            .flat_map(|(path, stamp)| [sh_quote(path), sh_quote(stamp)])
            .collect::<Vec<_>>()
            .join(" ");
        script.push_str(&format!(
            r#"SKEIN_LOGIN_ROOT={root} SKEIN_BOX_START={start} python3 - {home} {source} {stamp} {args} <<'SKEIN_HEAL'
{prelude}

home_path, source, planned = sys.argv[1], sys.argv[2], sys.argv[3]
give = list(zip(sys.argv[4::2], sys.argv[5::2]))
# What a box's copy of the login ends in, under its root; and the roots of the boxes given one.
BOX_TAIL = "/home/.claude/.credentials.json"
healed = []
if stamp_of(rank(source)) != planned:
    sys.exit(0)
try:
    _, stamp = own(source)
except Exception:
    sys.exit(0)
for path, was in give:
    if stamp_of(rank(path)) != was:
        continue
    # The credential's own age travels with it, not the copy's — the same `utime` the launcher's
    # `merge_login` does. Without it a copy outranks its own source the instant it is written, the
    # two trade places every tick, and the mtime tiebreak above means nothing.
    if place(source, path, (stamp.st_atime_ns, stamp.st_mtime_ns)):
        print(path)
        # A box given a login is onboarded with it, below (SKEIN-958). The fleet's own `$HOME` is
        # not a box's, and a start does not write it either.
        if path != home_path and path.endswith(BOX_TAIL):
            healed.append(path[: -len(BOX_TAIL)])
        # The fleet's own copy was just replaced by a box's — the one direction ISO-5 guards, and
        # so a line of its own naming where it came from, which `heal_told` reports (SKEIN-516).
        if path == home_path:
            print("promoted\t" + source)

# **Onboarded by the start's own code, not a copy of it** (SKEIN-958). Claude Code shows its login
# screen on `hasCompletedOnboarding` and not on the credential, so a box given a login here asked to
# log in until it restarted. `skein box-start --onboard` is the rule a start applies, run by the
# same function; its stdout is kept out of what this prints, which is read as the paths placed.
start = os.environ.get("SKEIN_BOX_START", "")
if healed and start and os.access(start, os.X_OK):
    import subprocess
    try:
        subprocess.run([start, "box-start", "--onboard"] + healed, stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, timeout=30)
    except Exception:
        pass
SKEIN_HEAL
"#,
            home = sh_quote(home_path),
            source = sh_quote(source),
            stamp = sh_quote(source_stamp),
        ));
    }
    script
}

/// **One heal, through `run`**: the copies ranked, the login noun's plan made
/// (`state::login::reconcile`), and the plan carried out. `run` executes a script in the fleet
/// sandbox and answers its stdout. What the placing script printed is the answer, empty when the
/// plan gives nothing. `boxes` are whose copies there are beside the fleet's own
/// ([`login_boxes`]), and `tell` gets a sentence for each copy turned down ([`beyond_said`]).
pub(super) fn heal_with(
    boxes: &[Name],
    run: &dyn Fn(&str) -> Result<String, String>,
    tell: &mut dyn FnMut(String),
) -> Result<String, String> {
    move_with(boxes, run, tell, &crate::state::login::reconcile)
}

/// [`heal_with`], by the plan `decide` makes of the copies of each login file.
fn move_with(
    boxes: &[Name],
    run: &dyn Fn(&str) -> Result<String, String>,
    tell: &mut dyn FnMut(String),
    decide: &dyn Fn(&[crate::state::login::Copy]) -> Option<crate::state::login::Heal>,
) -> Result<String, String> {
    let ranks = run(&heal_logins_script(boxes))?;
    beyond_said(&ranks).into_iter().for_each(tell);
    let mut plans = Vec::new();
    for (_, copies) in heal_copies(&ranks) {
        let Some(home_path) = copies
            .iter()
            .find(|(c, _)| c.fleet)
            .map(|(c, _)| c.path.clone())
        else {
            continue;
        };
        let only: Vec<_> = copies.iter().map(|(c, _)| c.clone()).collect();
        let Some(heal) = decide(&only) else {
            continue;
        };
        let stamp_of = |path: &str| {
            copies
                .iter()
                .find(|(c, _)| c.path == path)
                .map(|(_, s)| s.clone())
                .unwrap_or_default()
        };
        if heal.give.is_empty() {
            continue;
        }
        let give = heal.give.iter().map(|p| (p.clone(), stamp_of(p))).collect();
        plans.push(HealPlan {
            home: home_path,
            source: heal.source.clone(),
            stamp: stamp_of(&heal.source),
            give,
        });
    }
    match plans.is_empty() {
        true => Ok(String::new()),
        false => run(&heal_place_script(&plans)),
    }
}

/// [`heal_with`] run by `bash` on this machine, with `home` as `$HOME`: a test's sandbox. Its boxes
/// are every directory under the fixture's fleet root.
#[cfg(test)]
pub(super) fn heal_by_bash(home: &std::path::Path) -> Result<String, String> {
    let boxes = crate::outbox::box_dirs(std::path::Path::new(&fleet_root()));
    heal_with(
        &boxes,
        &|script| {
            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(script)
                .env("HOME", home)
                .output()
                .map_err(|e| e.to_string())?;
            match out.status.success() {
                true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
                false => Err(format!(
                    "{}: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                )),
            }
        },
        &mut |_| {},
    )
}

/// Spread one still-working login across the fleet — the sandbox's copy and every box's — in both
/// directions.
///
/// **Up to the fleet only in a vacuum.** A credential flows DOWN from the fleet to a box, and UP
/// only when the fleet's own copy carries no login or one whose refresh token has expired
/// ([`crate::state::login::Rank`] is `None` for both). An expired refresh token cannot be renewed
/// into anything, so that copy is worth what no copy is worth: there is nothing to displace, and the
/// alternative is every box logged out. `boxstart::sync_login` keeps the same rule at a box's start.
///
/// **The fleet's copy is judged on its own fields, never on a box's.** Nothing in a file a box
/// writes is evidence about that file: a box can write `{"expiresAt": 9e15}` into its own private
/// HOME and rank above every other copy, and the fleet's copy still keeps its login (ISO-5,
/// docs/decisions/a-credential-never-wins-on-its-own-word.md). A fleet copy that was revoked while
/// its refresh token claims a future expiry reads as working, so no box's login replaces it.
///
/// Box to box is an election, the copy that refreshed last winning: boxes are one trust domain, and
/// a refresh has to travel from the box that made it to the ones whose copy it superseded
/// (SKEIN-488). A visiting box takes no part ([`login_boxes`]), and an `expiresAt` no real token
/// could have is no candidate ([`EXPIRY_LIMIT_MS`]).
///
/// **And it runs on a tick, not at box start.** The launcher's rule fires when a box's session
/// starts, so a login typed inside a running box healed nothing until that box was restarted — a
/// cure worse than the disease. Returns the paths it wrote, so the caller can say what changed.
///
/// **The last leg, which used to be missing.** Everything above happens inside the sandbox, between
/// `$HOME` and the box roots. Nothing that reports a login reads any of those: [`runtime_logins`]
/// reads `fleet-home` on the HOST and nothing else, and `expired_logins`, [`signed_in_runtimes`],
/// `skein doctor` and the cockpit's sign-in banner are all built from it. The only thing that ever
/// wrote `fleet-home` was [`sync_fleet_login`], called from `ensure_fleet` and from a resize — so a
/// login typed inside a box could travel the whole way to the sandbox's HOME on this tick and STILL
/// leave the banner up, correctly, for as long as the fleet was not rebuilt. The person had done
/// the work and skein threw it away; SKEIN-294 is that gap.
///
/// So the tick carries it the rest of the way, in the order the two legs have to happen: heal the
/// sandbox from whichever box holds the working login, then save the sandbox's copy to the host's.
/// It costs two more `cat`s a minute and almost never writes — [`login_move`] returns `Neither` when
/// the two copies are already the same bytes, which is the ordinary case.
pub fn heal_logins() -> Result<Vec<String>, String> {
    if !home_logins_are_ours() {
        return Ok(Vec::new());
    }
    let sandbox = fleet_sandbox();
    let boxes = login_boxes();
    let (names, mut say) = match &boxes {
        Ok(b) => (b.boxes.as_slice(), b.left.clone()),
        Err(_) => (&[][..], Vec::new()),
    };
    let healed = heal_with(
        names,
        &|script| sandbox_itself(&sandbox).exec(script, Duration::from_secs(60)),
        &mut |line| say.push(line),
    );
    for line in newly(say) {
        eprintln!("{line}");
    }
    let told = healed?;
    // After the heal and not before: the copy worth keeping is the one the election above just
    // settled on, and reading `$HOME` first would save whatever it was about to replace.
    //
    // **Save only** (SKEIN-349). The election has just written `$HOME`, so the one thing this must
    // not do is put the host's older copy back over it — which `Restore` is exactly for, and which
    // it would do on any pairing where the host's copy still works and the freshly elected one
    // does not. The other two call sites keep both directions; only here is one side known to be
    // newer than the other by construction.
    sync_fleet_login_saving_only(&sandbox);
    // Boxes that could not be listed are the pass's failure, once the fleet's own copy is saved.
    boxes?;
    Ok(heal_told(&told, &fleet_root()))
}

/// **Save the login of box `name`, which is about to be deleted, as the fleet's own** when it is the
/// only box and its login refreshed later than the fleet's ([`crate::state::login::last_of`]), in the
/// sandbox's `$HOME` and on the host, as [`heal_logins`] does with the one it elects. `Ok` when there
/// is nothing to save too: no login in it, one as good kept already, another box, whether or not its
/// login works, or a visiting box, which takes no part.
///
/// `Err` is a login that may be the last one and is not saved, or one skein could not tell about.
pub(crate) fn keep_login_of(name: &Name) -> Result<(), String> {
    if !home_logins_are_ours() {
        return Ok(());
    }
    let LoginBoxes { boxes, left } = login_boxes()?;
    if boxes != [name.clone()] || !left.is_empty() {
        return Ok(());
    }
    let sandbox = fleet_sandbox();
    let going = format!("{}/home/{}", box_root(name), LOGIN_FILES[0]);
    let last = std::cell::Cell::new(false);
    let told = move_with(
        &boxes,
        &|script| sandbox_itself(&sandbox).exec(script, Duration::from_secs(60)),
        &mut |_| {},
        &|copies| {
            let plan = crate::state::login::last_of(copies, &going);
            last.set(plan.is_some());
            plan
        },
    )?;
    if !last.get() {
        return Ok(());
    }
    if !told.lines().any(|line| line.starts_with("promoted\t")) {
        return Err("it could not be written as the fleet's own".to_string());
    }
    heal_told(&told, &fleet_root());
    sync_fleet_login_saving_only(&sandbox);
    Ok(())
}

/// **What one heal tick wrote, with every box login it promoted over the fleet's copy reported to
/// the audit log** (SKEIN-516).
///
/// The placing script ([`heal_place_script`]) prints each path it placed, and — after the fleet's own `$HOME` copy, the one that
/// seeds every box and is saved to the host — a `promoted<TAB><source>` line naming the box copy
/// it came from, `{root}/<box>/home/<rel>`. That is the one direction `state::login::reconcile` makes a
/// box earn (ISO-5): a box's credential becoming the fleet's is a thing done with the owner's login,
/// so it is in the host's log with the box it came from.
///
/// Its own function so the reading can be tested on output written by hand, as well as on what the
/// heal script prints when [`heal_logins`] is driven against a fixture.
pub(super) fn heal_told(told: &str, root: &str) -> Vec<String> {
    let mut written = Vec::new();
    for line in told.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.strip_prefix("promoted\t") {
            Some(source) => {
                let (from, rel) = promoted_from(source, root);
                crate::warden_client::reported(
                    "login-promoted",
                    "promoted a box's login over the fleet's copy",
                    &format!("{from}: {rel}"),
                );
            }
            None => written.push(line.to_string()),
        }
    }
    written
}

/// The box and the login file a promoted copy came from: `{root}/<box>/home/<rel>` read back into
/// `(<box>, <rel>)`. A path that is not under `root` is named whole rather than dropped — the
/// report is about something that happened, and a wrong-looking name is still a name.
fn promoted_from(source: &str, root: &str) -> (String, String) {
    let under = source
        .strip_prefix(root.trim_end_matches('/'))
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.split_once("/home/"));
    match under {
        Some((name, rel)) if !name.is_empty() && !name.contains('/') => {
            (name.to_string(), rel.to_string())
        }
        _ => (source.to_string(), String::new()),
    }
}

/// Put the fleet's login into every box that already exists, and answer with the ones it reached.
///
/// **The hole this fills.** The launcher reconciles logins at box session START and nowhere else,
/// so `skein login` reached new boxes and no running one — which it said out loud and nobody read
/// as the problem it is. When a login is invalidated fleet-wide, the only choices left were to
/// restart every box or to sign in on every box, and both are exactly what sharing a login exists
/// to prevent. Reported from daily use: "every time Claude logs me out, I have to login separately
/// on each box."
///
/// **No comparison, and that is the point.** `box-session.sh` argues at length that a credential may
/// flow DOWN from the fleet to a box but never UP, because nothing in a file a box writes is
/// evidence about that file — and between two that both carry a login it compares `expiresAt`. This
/// runs immediately after an interactive login, which is the one moment when there is nothing to
/// compare: a person has just authenticated, so the canonical copy is the freshest credential in the
/// fleet by construction. A box mid-refresh may hold one minted seconds earlier; replacing it with
/// the one minted now costs nothing, and asking would mean a second copy of a rule whose whole
/// safety argument is about direction.
///
/// **It never leaves the sandbox.** Source and destination are both paths the sandbox can see —
/// `$HOME/<rel>` and `<box root>/home/<rel>` — so this is one script over there rather than bytes
/// read to the host and written back. The host has no business holding this even in memory.
///
/// Stopped boxes are written too. A box that is not running has a private HOME sitting on disk that
/// its next start will use, and the launcher's own reconciliation would take this copy anyway.
///
/// Which boxes is [`login_boxes`]'s answer, so a visiting box is never one of them.
pub(super) fn share_login_with_boxes() -> Result<Shared, String> {
    if !home_logins_are_ours() {
        return Ok(Shared::default());
    }
    let LoginBoxes { boxes, left } = login_boxes()?;
    let sandbox = fleet_sandbox();
    let told =
        sandbox_itself(&sandbox).exec(&share_login_script(&boxes), Duration::from_secs(60))?;
    let reached = told
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    Ok(Shared { reached, left })
}

/// What [`share_login_with_boxes`] did: the boxes that hold the login now, and a sentence for each
/// that was left alone.
#[derive(Debug, Default)]
pub(super) struct Shared {
    pub reached: Vec<String>,
    pub left: Vec<String>,
}

/// The script [`share_login_with_boxes`] runs, separated so a test can drive it against a fixture
/// rather than against a fleet.
///
/// **It merges — it does not copy the file.** This copied `.credentials.json` whole, and that file
/// is not only the login: it carries an `mcpOAuth` grant per MCP server, which is a box's identity
/// at its own work-tracking gateway. So the one path reported as
/// working destroyed, on every single login, the per-box state that `heal_logins_script` takes
/// care to preserve — while claiming in that script's own comment that this path already enforced
/// the rule (SKEIN-489). [`LOGIN_MERGE_PY`] is now the only implementation either can reach.
///
/// Writes through a temporary file and a rename, because the destination is read by a running
/// agent: a half-written credentials file is a logged-out box, and writing straight over it has a
/// window where that is exactly what is on disk.
///
/// **Without python3 it writes nothing, says so and fails**, as [`heal_logins_script`] does nothing
/// there: the merge, and reaching a file without following a link the box made, are both python's.
fn share_login_script(boxes: &[Name]) -> String {
    let merge = LOGIN_MERGE_PY;
    let root = sh_quote(&fleet_root());
    let files = LOGIN_FILES
        .iter()
        .map(|rel| sh_quote(rel))
        .collect::<Vec<_>>()
        .join(" ");
    let roots = boxes
        .iter()
        .map(|name| format!(" {}", sh_quote(&box_root(name))))
        .collect::<String>();
    format!(
        r#"set -u
command -v python3 >/dev/null 2>&1 || {{ echo "there is no python3 in the fleet's sandbox, which sharing a login needs" >&2; exit 1; }}
for rel in {files}; do
  src="$HOME/$rel"
  [ -s "$src" ] || continue
  SKEIN_LOGIN_ROOT={root} python3 - "$rel" "$src"{roots} <<'SKEIN_SHARE'
import json, os, sys, tempfile
{merge}

rel = sys.argv[1]
source = sys.argv[2]
# **Only a real login travels.** This runs straight after an interactive login, and an interactive
# login can be abandoned — which leaves the file in place with its tokens blanked. Copying that
# husk into every box is a fleet-wide logout performed by the thing whose job is the opposite.
if not carries(source):
    sys.exit(0)
for root in sys.argv[3:]:
    home = os.path.join(root, "home")
    if not os.path.isdir(home):
        continue
    dst = os.path.join(home, rel)
    place(source, dst)
    # Named when the box HOLDS it, which is not the same as "was written": a box that already had
    # this login was reached too, and `place` deliberately writes nothing when there is no change.
    try:
        if own(dst)[0] == merged(source, dst):
            print(os.path.basename(root.rstrip("/")))
    except Exception:
        pass
SKEIN_SHARE
done
"#
    )
}

// What a box's own home says of its Claude login, read by the board (a box that has not started
// says it waits for sign-in) and by the agent-login health check (`health::prompts`).

/// The largest `~/.credentials.json` read: a few hundred bytes in practice.
const CREDENTIAL_CAP: u64 = 1 << 20;
/// The largest `~/.claude.json` read. Claude Code keeps every project's history in it, so it grows
/// with use; past this it is not judged, which is no claim.
const CONFIG_CAP: u64 = 64 << 20;

/// **What the home at `home` holds of a Claude login, read now** (SKEIN-1516), judged by the login
/// noun into the sign-in screen Claude Code will open on, if any.
///
/// The home is the box's, so this is hostile input read on skein's side, the rule
/// `fleet::heal_logins` keeps: the home is held open as a [`crate::boxfile::Dir`], `.claude` is
/// opened through it with `O_NOFOLLOW`, and each file through its held directory by
/// [`crate::boxfile::read`], which refuses a link, a FIFO and anything past its cap. A file that is
/// missing or empty is no login, or not onboarded, as Claude Code takes it; one that is a link, not
/// JSON or too large cannot be judged, which is no claim.
///
/// `fleet` is the state of the fleet's freshest copy anywhere ([`runtime_logins`]). A box whose own
/// copy is stale is said to be only when no fresher copy exists anywhere the heal could give it:
/// when one does, the heal hands it to the box (`state::login::reconcile` gives any copy strictly
/// worse than its best), and the box is judged as if it held a live one.
pub fn box_login(
    home: &std::path::Path,
    now_ms: i64,
    fleet: LoginState,
) -> Option<crate::state::login::LoginPrompt> {
    use crate::boxfile::{read, Dir};
    use crate::state::login::{Credential, Observed};
    use std::io::ErrorKind::NotFound;
    let home = Dir::open(home).ok()?;
    let credential = match Dir::open(&home.path(".claude"))
        .and_then(|claude| read(&claude.path(".credentials.json"), CREDENTIAL_CAP))
    {
        Err(e) if e.kind() == NotFound => Some(Credential::Absent),
        Err(_) => None,
        Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Some(Credential::Absent),
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .map(|_| match login_state(&bytes, now_ms) {
                LoginState::Live => Credential::Live,
                LoginState::Stale { refreshed_at_ms }
                    if !fresher_elsewhere(fleet, refreshed_at_ms) =>
                {
                    Credential::Stale {
                        hours_ago: hours_ago(refreshed_at_ms, now_ms),
                    }
                }
                LoginState::Stale { .. } => Credential::Live,
                LoginState::Expired { .. } => Credential::Expired,
                LoginState::Absent => Credential::Absent,
            }),
    };
    let onboarded = match credential {
        Some(Credential::Live | Credential::Stale { .. }) => {
            match read(&home.path(".claude.json"), CONFIG_CAP) {
                Err(e) if e.kind() == NotFound => Some(false),
                Err(_) => None,
                Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Some(false),
                Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .map(|v| {
                        v.get("hasCompletedOnboarding") == Some(&serde_json::Value::Bool(true))
                    }),
            }
        }
        _ => None,
    };
    crate::state::login::derive(&Observed {
        credential,
        onboarded,
    })
}

/// Whether the fleet holds a copy fresher than one that worked until `own_ms`, which the heal
/// would hand the box holding it. `Live` is fresher than any stale copy; a stale fleet is fresher
/// only when its freshest copy worked later.
fn fresher_elsewhere(fleet: LoginState, own_ms: i64) -> bool {
    match fleet {
        LoginState::Live => true,
        LoginState::Stale { refreshed_at_ms } => refreshed_at_ms > own_ms,
        LoginState::Expired { .. } | LoginState::Absent => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::testkit::place_box;
    use crate::testutil::*;

    /// Run the launcher's own credential sync over two fixture homes, handing back what each holds
    /// afterwards as `(box, sandbox)`.
    ///
    /// `newer` names the side that gets the later mtime — the tiebreak the rule used to apply to
    /// everything — so each case can say what should happen *despite* it. Stamped rather than slept
    /// into order: writing the two a second apart cost the suite ten seconds, and a suite slow
    /// enough to skip stops catching things.
    fn credential_sync(
        root: &std::path::Path,
        box_has: Option<&str>,
        sandbox_has: Option<&str>,
        newer: &str,
    ) -> (String, String) {
        let (box_side, sandbox_side, _) = credential_sync_said(root, box_has, sandbox_has, newer);
        (box_side, sandbox_side)
    }

    /// [`credential_sync`], with what the launcher said on stderr as the third part.
    fn credential_sync_said(
        root: &std::path::Path,
        box_has: Option<&str>,
        sandbox_has: Option<&str>,
        newer: &str,
    ) -> (String, String, String) {
        let rel = ".claude/.credentials.json";
        let home = root.join("boxhome");
        let sandbox = root.join("sandboxhome");
        for base in [&home, &sandbox] {
            let _ = std::fs::remove_dir_all(base);
            std::fs::create_dir_all(base.join(".claude")).unwrap();
        }
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let new = old + Duration::from_secs(10);
        for (which, body) in [("box", box_has), ("sandbox", sandbox_has)] {
            let Some(body) = body else { continue };
            let base = if which == "box" { &home } else { &sandbox };
            std::fs::write(base.join(rel), body).unwrap();
            let when = if which == newer { new } else { old };
            std::fs::File::options()
                .write(true)
                .open(base.join(rel))
                .and_then(|f| f.set_times(std::fs::FileTimes::new().set_modified(when)))
                .unwrap();
        }
        // `skein box-start`'s move, through the directories it holds; the sandbox's home is the
        // one it is handed as `HOME`.
        let hold = |p: std::path::PathBuf| super::super::boxstart::Held::open_path(&p).unwrap();
        let mut said = String::new();
        super::super::boxstart::sync_login(
            &hold(home.join(".claude")),
            &hold(sandbox.join(".claude")),
            "skein-test",
            &mut |line| {
                said.push_str(line);
                said.push('\n');
            },
        );
        (
            std::fs::read_to_string(home.join(rel)).unwrap_or_default(),
            std::fs::read_to_string(sandbox.join(rel)).unwrap_or_default(),
            said,
        )
    }

    /// Sharing a login must neither share nor destroy a box's MCP grants.
    ///
    /// `.credentials.json` holds an `mcpOAuth` block per MCP server as well as the agent's login,
    /// and those are per-repo: a box's work-tracking gateway belongs to its repository, which is the
    /// same reason `~/.claude.json` is kept private. The sync copied the file whole, so one box's
    /// grants landed in another and — the half that actually breaks things — the receiving box's own
    /// grants were *discarded* rather than merged. The symptom is an MCP server asking to be
    /// authorised again for no reason, a long way from this code.
    ///
    /// Latent today, because every box in the fleet happens to point at one gateway. The second repo
    /// with its own is when it would bite.
    #[test]
    fn syncing_a_login_leaves_each_boxs_own_mcp_grants_alone() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        // Two boxes, two repos, two gateways — the shape the fleet does not have yet.
        let with_mcp = |token: &str, server: &str, grant: &str| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"r"}},"mcpOAuth":{{"{server}":{{"accessToken":"{grant}"}}}}}}"#
            )
        };
        let (box_after, sandbox_after) = credential_sync(
            root,
            Some(&with_mcp(
                "skein-test-sk-old",
                "sync|aaaa",
                "mcp-for-my-repo",
            )),
            Some(&with_mcp(
                "skein-test-sk-new",
                "sync|bbbb",
                "mcp-for-another-repo",
            )),
            "sandbox",
        );

        // The login travels, which is the point of the sync.
        assert!(
            box_after.contains("skein-test-sk-new"),
            "the newer login did not reach the box:\n{box_after}"
        );
        // And the box keeps its own gateway grant, which is the point of this test.
        assert!(
            box_after.contains("mcp-for-my-repo"),
            "the box's own MCP grant was destroyed by a login sync:\n{box_after}"
        );
        assert!(
            !box_after.contains("mcp-for-another-repo"),
            "another repo's MCP grant was handed to this box:\n{box_after}"
        );
        // Symmetrically: nothing of the sandbox's moved but its login.
        assert!(
            sandbox_after.contains("mcp-for-another-repo")
                && !sandbox_after.contains("mcp-for-my-repo"),
            "the sandbox's MCP grants were disturbed:\n{sandbox_after}"
        );
    }

    /// A logout must not propagate, however new it is.
    ///
    /// Credentials sync both ways between a box and the sandbox so that logging in once is enough.
    /// "Newest wins" was the whole rule, and it cannot see the difference that matters: a file whose
    /// tokens have been blanked is a husk, and that husk is *newer* than the
    /// working copy it replaced. So a single logged-out box flowed its emptiness up on the next
    /// start, seeded every box created after it, and pulled it back down over logins that were fine
    /// — turning "log in once" into "log in to each box separately", which is the bug this was
    /// built to prevent. Found in the live fleet as boxes holding `"accessToken": ""`.
    ///
    /// Direction is not the fix and neither is order; the fix is that a file without a login never
    /// wins. These are the four states that can meet, driven through the launcher's own code.
    #[test]
    fn a_logged_out_box_cannot_log_out_the_fleet() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        // A real login, and a husk: identical structure, blanked tokens. The husk
        // is what the fleet actually had, so it is written as it was found rather than invented.
        let login = r#"{"claudeAiOauth":{"accessToken":"skein-test-sk-live","refreshToken":"skein-test-sk-ref","expiresAt":1786308957532},"mcpOAuth":{"sync|a":{"accessToken":"mcp-token"}}}"#;
        let husk = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0},"mcpOAuth":{"sync|a":{"accessToken":"mcp-token"}}}"#;
        let run = |box_has: Option<&str>, sandbox_has: Option<&str>, newer: &str| {
            credential_sync(root, box_has, sandbox_has, newer)
        };

        // The regression: a fresh logout must not overwrite an older, working login.
        let (box_side, sandbox_side) = run(Some(husk), Some(login), "box");
        assert!(
            sandbox_side.contains("skein-test-sk-live"),
            "a newer logout overwrote the sandbox's login — one box logs out the fleet:\n{sandbox_side}"
        );
        assert!(
            box_side.contains("skein-test-sk-live"),
            "the logged-out box was not healed from the sandbox's login:\n{box_side}"
        );

        // And the same in the other direction: the sandbox being the one that went stale.
        let (box_side, sandbox_side) = run(Some(login), Some(husk), "sandbox");
        assert!(
            box_side.contains("skein-test-sk-live") && sandbox_side.contains("skein-test-sk-live"),
            "a login was lost to a newer husk on the sandbox side:\nbox {box_side}\nsandbox {sandbox_side}"
        );

        // Two real logins still resolve by recency, which is what makes "log in anywhere" work.
        let fresher = login.replace("skein-test-sk-live", "skein-test-sk-fresh");
        let (box_side, sandbox_side) = run(Some(login), Some(&fresher), "sandbox");
        assert!(
            box_side.contains("skein-test-sk-fresh")
                && sandbox_side.contains("skein-test-sk-fresh"),
            "the newer of two logins did not win:\nbox {box_side}\nsandbox {sandbox_side}"
        );

        // Two husks are nothing to choose between, and neither is worth copying anywhere.
        let (box_side, sandbox_side) = run(Some(husk), Some(husk), "box");
        assert!(
            !box_side.contains("skein-test-sk-live")
                && !sandbox_side.contains("skein-test-sk-live"),
            "invented a login from two logouts"
        );

        // A box that has never run seeds from the sandbox — the original "log in once".
        let (box_side, _) = run(None, Some(login), "sandbox");
        assert!(
            box_side.contains("skein-test-sk-live"),
            "a new box did not inherit the login:\n{box_side}"
        );
    }

    /// The fleet's login flows DOWN into a box, and a box's never flows up over it.
    ///
    /// Two rules in one test because they are one rule seen from two sides.
    ///
    /// **Down**: mtime says when a file was written; `expiresAt` says which credential is better,
    /// and they come apart exactly where it costs — a box that starts rewrites its own copy, so it
    /// holds the newer mtime whether or not its token is the older one. Found in the live fleet as
    /// boxes sitting on tokens that had expired days earlier while other boxes held good ones.
    ///
    /// **Up**: nothing. The expiry is a number inside the file and the box side of that file is a
    /// box's to write, so it is not evidence about itself — see
    /// [`Self::a_box_cannot_poison_the_fleets_login_with_an_expiry_it_made_up`]. What a box holds
    /// stays where it is, and the box keeps it rather than being handed something worse.
    #[test]
    fn the_fleets_login_reaches_a_box_and_a_boxs_never_reaches_the_fleet() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        let cred = |tok: &str, exp: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{tok}","refreshToken":"r","expiresAt":{exp}}}}}"#
            )
        };
        let live = cred("skein-test-sk-live", hours_ahead(7));
        let stale = cred("skein-test-sk-stale", 1_700_000_000_000);

        // Down: the fleet's longer-lived login reaches the box despite the box's newer write.
        let (box_side, sandbox_side) = credential_sync(root, Some(&stale), Some(&live), "box");
        assert!(
            box_side.contains("skein-test-sk-live"),
            "a newer *write* of an expired token beat a live login:\nbox {box_side}"
        );
        assert!(
            sandbox_side.contains("skein-test-sk-live"),
            "the fleet's own copy was disturbed by a sync that had nothing to give it:\n{sandbox_side}"
        );

        // Up: it does not. The box keeps the better one; the fleet keeps what it had.
        let (box_side, sandbox_side) = credential_sync(root, Some(&live), Some(&stale), "sandbox");
        assert!(
            box_side.contains("skein-test-sk-live"),
            "the box was handed the worse of the two:\nbox {box_side}"
        );
        assert!(
            sandbox_side.contains("skein-test-sk-stale"),
            "a box wrote the fleet's login:\nsandbox {sandbox_side}"
        );
    }

    /// A box cannot take the fleet's login by claiming a better one.
    ///
    /// The attack in full, and it needed one line of JSON: a box writes its own credentials file
    /// with an expiry far in the future and a token of its choosing. Under expiry-wins that file was
    /// better than the fleet's by definition, so it was copied UP into the canonical copy — and
    /// every box started afterwards seeded from it. No signature, no second opinion, fleet-wide.
    ///
    /// It cannot be fixed by comparing a different field. A box legitimately holds the refresh
    /// token, so anything it can produce honestly it can produce dishonestly; no field in a file a
    /// box writes is evidence about that file. The direction carries the rule instead.
    #[test]
    fn a_box_cannot_poison_the_fleets_login_with_an_expiry_it_made_up() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        let cred = |token: &str, expires: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"r","expiresAt":{expires}}}}}"#
            )
        };
        let real = &cred("skein-test-sk-real", 1_750_000_000_000);
        // As late as a real token could be, so only the direction refuses it.
        let forged = &cred("skein-test-sk-attacker", hours_ahead(7));

        let (_, sandbox_side) = credential_sync(root, Some(forged), Some(real), "box");
        assert!(
            sandbox_side.contains("skein-test-sk-real"),
            "a box replaced the fleet's login with one it made up:\n{sandbox_side}"
        );
        assert!(
            !sandbox_side.contains("skein-test-sk-attacker"),
            "the forged token reached the copy every later box seeds from:\n{sandbox_side}"
        );
    }

    /// A box's login still heals a fleet that has none.
    ///
    /// The one direction that stays open, and it is open because there is nothing there to poison:
    /// the alternative is every box logged out, and any login is better than none. It is also what
    /// keeps the launcher's own fallback honest — log in inside one box, and a fleet with no
    /// canonical copy gets one.
    #[test]
    fn a_login_from_a_box_still_heals_a_fleet_that_has_none() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        let login = &format!(
            r#"{{"claudeAiOauth":{{"accessToken":"skein-test-sk-live","refreshToken":"r","expiresAt":{}}}}}"#,
            hours_ahead(7)
        );
        let husk = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}"#;

        for fleet_has in [None, Some(husk)] {
            let (_, sandbox_side) = credential_sync(root, Some(login), fleet_has, "sandbox");
            assert!(
                sandbox_side.contains("skein-test-sk-live"),
                "a fleet with no login of its own was left without one:\n{sandbox_side}"
            );
        }
    }

    /// **What a box says about the fleet's copy is what the launcher and the heal notice: expiry,
    /// and nothing else** (SKEIN-1819).
    ///
    /// A box holding a longer-lived login than the fleet's keeps it and says so on stderr. That
    /// line used to promise the box's login would reach the fleet's copy "if the fleet's stops
    /// working", which was true while a model call skein made with the fleet's copy could come
    /// back refused; that evidence went with skein's own model calls (SKEIN-1802), and what is
    /// left replaces the fleet's copy only when it holds no login or its refresh token has expired.
    ///
    /// A real revoked token cannot be made here. What stands in for one is exactly what a revoked
    /// copy looks like on disk: a credential whose refresh token claims a future expiry, older than
    /// the box's. Nothing in the file differs from a working copy, which is the point.
    ///
    /// What fails it: the old wording back (the `stops working` assertion); the line gone; the
    /// line no longer naming the expiry condition; and the launcher no longer reading an expired
    /// refresh token as no login, so the condition the line names is not the one acted on.
    #[test]
    fn a_box_says_the_fleets_copy_is_replaced_on_expiry_and_nothing_else() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        let cred = |tok: &str, expires: i64, refresh_dies: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{tok}","refreshToken":"r-{tok}","expiresAt":{expires},"refreshTokenExpiresAt":{refresh_dies}}}}}"#
            )
        };
        let year_3000 = 32_503_680_000_000i64;
        let boxs = cred("skein-test-sk-box", hours_ahead(7), year_3000);
        // The stand-in for a revoked fleet copy: alive by every field it carries.
        let revoked = cred("skein-test-sk-revoked", hours_ahead(1), year_3000);

        let (_, fleet_side, said) = credential_sync_said(root, Some(&boxs), Some(&revoked), "box");
        assert!(
            fleet_side.contains("skein-test-sk-revoked"),
            "a box wrote the fleet's copy, which the line says it cannot:\n{fleet_side}"
        );
        let lines: Vec<&str> = said
            .lines()
            .filter(|l| l.starts_with("skein: ") && l.contains("longer-lived"))
            .collect();
        assert_eq!(
            lines.len(),
            1,
            "the box kept a longer-lived login and did not say so once: {said:?}"
        );
        let line = lines[0];
        assert!(
            !line.contains("stops working"),
            "the line promises a non-working fleet copy is noticed; only expiry is: {line}"
        );
        assert!(
            line.contains("holds no login") && line.contains("refresh token has expired"),
            "the line does not name what the launcher and the heal actually notice: {line}"
        );
        assert!(
            line.contains("revoked")
                && line.contains("the fleet's own login needs signing in again"),
            "the line does not say a revoked copy goes unnoticed, or what to do about it: {line}"
        );

        // And the condition the line names is the one acted on: the same fleet copy with its
        // refresh token past is no login, so the box's goes up, and there is nothing to say.
        let expired = cred("skein-test-sk-revoked", hours_ahead(1), 1);
        let (_, fleet_side, said) = credential_sync_said(root, Some(&boxs), Some(&expired), "box");
        assert!(
            fleet_side.contains("skein-test-sk-box"),
            "a fleet copy whose refresh token has expired was not replaced, so the line names a \
             condition nothing acts on:\n{fleet_side}"
        );
        assert!(
            !said.contains("longer-lived"),
            "the box said it could not write a fleet copy it just replaced: {said:?}"
        );
    }

    fn hours_ahead(hours: i64) -> i64 {
        chrono::Utc::now().timestamp_millis() + hours * 60 * 60 * 1000
    }

    /// **A visiting box is never given the login and is never where one comes from, and a box skein
    /// cannot tell about is left alone and said**: not by the tick, and not after `skein login`.
    ///
    /// The fleet's own copy is dead and a visiting box holds the freshest login there is, so a
    /// visiting box taken as a source is seen in every other copy. One is a visiting box by its
    /// placement record and one by its visiting record alone.
    ///
    /// **What would make it fail**: the boxes taken from the fleet root's directories; either record
    /// not asked; an unreadable record taken for an ordinary box's.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_visiting_box_takes_no_part_in_the_fleets_login() {
        use crate::place::Purpose::{Manual, Visiting};
        let _g = env_lock();
        let (_warden, _warden_home, _heard) = audit_sink();
        let (volume, home) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &volume)
            .set("SKEIN_FLEET_ROOT", volume.join("fleet"));
        std::fs::write(
            crate::state::home::config(&volume),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        let at = |name: &str| {
            volume
                .join("fleet")
                .join(name)
                .join("home")
                .join(LOGIN_FILES[0])
        };
        let put = |at: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };
        let recorded =
            crate::repos::visiting::ensure(&volume, "f1ee7abc", "m3", "web", "amber").unwrap();
        let recorded = recorded.box_name.as_str();
        place_box("web-main", Manual);
        place_box("api-worker", Manual);
        place_box("visiting-placed", Visiting);
        place_box(recorded, Manual);
        place_box("torn", Manual);
        std::fs::write(crate::state::places::record(&volume, "torn"), "{").unwrap();
        let dead = a_login("skein-test-sk-dead", 1, 1);
        let guests = a_login("skein-test-sk-guest", hours_ahead(500), hours_ahead(8));
        let ours = a_login("skein-test-sk-ours", hours_ahead(500), hours_ahead(2));
        let left = [
            ("visiting-placed", guests.as_str()),
            (recorded, "{}"),
            ("torn", "{}"),
            ("no-record", "{}"),
        ];
        let untouched = |after: &str| {
            for (name, body) in left {
                assert_eq!(
                    std::fs::read_to_string(at(name)).unwrap(),
                    body,
                    "{name} {after}"
                );
            }
        };
        let holds = |at: std::path::PathBuf, token: &str| {
            std::fs::read_to_string(&at).unwrap().contains(token)
        };
        put(home.join(LOGIN_FILES[0]), &dead);
        put(at("web-main"), &dead);
        put(at("api-worker"), &ours);
        for (name, body) in left {
            put(at(name), body);
        }

        a_tick(&home);
        untouched("after the tick");
        assert!(holds(at("web-main"), "skein-test-sk-ours"));
        assert!(holds(home.join(LOGIN_FILES[0]), "skein-test-sk-ours"));

        let said = {
            let _stood_in = in_sandbox(&home);
            crate::fleet::after_login("claude")
        };
        untouched("after skein login");
        assert!(
            said[0].contains("2 existing box(es) now hold it: api-worker, web-main"),
            "{said:?}"
        );
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[1].contains("torn is not given"), "{said:?}");

        // Records that cannot be read say nothing about a box with a visiting name.
        let records = crate::state::home::machine(&volume).join("visiting.json");
        std::fs::write(records, "{").unwrap();
        let boxes = login_boxes().unwrap();
        let names: Vec<_> = boxes.boxes.iter().map(|n| n.as_str()).collect();
        assert_eq!(names, ["api-worker", "web-main"]);
        assert_eq!(boxes.left.len(), 2, "{:?}", boxes.left);
        assert!(boxes.left[0].contains(recorded), "{:?}", boxes.left);
    }

    /// **A login that expires later than a real one can is given to nobody, is replaced, and is
    /// said**, whoever holds it. A real token's whole life ahead still wins.
    ///
    /// **What would make it fail**: either election without [`EXPIRY_LIMIT_MS`], or a limit under a
    /// token's life.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_expiry_no_real_token_has_wins_nothing() {
        let _g = env_lock();
        let (home, boxes) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_FLEET_ROOT", &boxes);
        let put = |at: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, body).unwrap();
            at
        };
        let at = |name: &str| boxes.join(name).join("home").join(LOGIN_FILES[0]);
        let real = a_login("skein-test-sk-real", hours_ahead(500), hours_ahead(8));
        let made_up = a_login("skein-test-sk-made-up", hours_ahead(500), 9_999_999_999_999);
        let old = a_login("skein-test-sk-old", hours_ahead(500), 1);
        put(home.join(LOGIN_FILES[0]), &old);
        put(at("real"), &real);
        let planted = put(at("planted"), &made_up);
        put(at("other"), &old);

        let names = crate::outbox::box_dirs(&boxes);
        let mut said = Vec::new();
        let run = |script: &str| {
            let out = std::process::Command::new("bash")
                .args(["-c", script])
                .env("HOME", &home)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        heal_with(&names, &run, &mut |line| said.push(line)).unwrap();
        for name in ["planted", "other", "real"] {
            let now = std::fs::read_to_string(at(name)).unwrap();
            assert!(now.contains("skein-test-sk-real"), "{name}: {now}");
        }
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains(&planted.display().to_string()), "{said:?}");
        assert!(!said[0].contains("made-up"), "{said:?}");

        // And at a start: the fleet's replaces it in the box, and it fills no empty fleet copy.
        let start = tempdir();
        let (box_side, fleet_side) = credential_sync(&start, Some(&made_up), Some(&real), "box");
        assert!(box_side.contains("skein-test-sk-real"), "{box_side}");
        assert!(fleet_side.contains("skein-test-sk-real"), "{fleet_side}");
        let (_, fleet_side) = credential_sync(&start, Some(&made_up), None, "box");
        assert!(!fleet_side.contains("made-up"), "{fleet_side}");
        assert_eq!(
            tokens_state(made_up.as_bytes(), hours_ahead(0)),
            LoginState::Absent
        );
    }

    #[test]
    fn a_standing_sentence_is_said_once_until_it_stops() {
        let line = || vec!["skein-test: a standing sentence".to_string()];
        let _g = env_lock();
        newly(Vec::new());
        assert_eq!(newly(line()), line());
        assert!(newly(line()).is_empty());
        newly(Vec::new());
        assert_eq!(newly(line()), line());
        newly(Vec::new());
    }

    /// **Without python3 a login is shared with nobody, and that is said.** The box has left a link
    /// at the name a write by name would open.
    ///
    /// **What would make it fail**: any way of writing the login that does not go through python.
    #[cfg(target_os = "linux")]
    #[test]
    fn without_python_nothing_is_shared_and_it_says_so() {
        let _g = env_lock();
        let (home, boxes, bin) = (tempdir(), tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_FLEET_ROOT", &boxes);
        let own = home.join(LOGIN_FILES[0]);
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        let login = a_login("skein-test-sk", hours_ahead(500), hours_ahead(7));
        std::fs::write(&own, login).unwrap();
        let theirs = boxes.join("web-main/home/.claude");
        std::fs::create_dir_all(&theirs).unwrap();
        let beside = bin.join("beside");
        std::fs::write(&beside, "beside").unwrap();
        for name in [".credentials.json", ".credentials.json.skein-login"] {
            std::os::unix::fs::symlink(&beside, theirs.join(name)).unwrap();
        }
        for tool in ["cat", "mv", "rm", "mkdir", "dirname", "cp", "chmod"] {
            let real = ["/usr/bin", "/bin"].map(|d| std::path::Path::new(d).join(tool));
            let real = real.iter().find(|p| p.exists()).unwrap();
            std::os::unix::fs::symlink(real, bin.join(tool)).unwrap();
        }
        let out = std::process::Command::new("/bin/bash")
            .args(["-c", &share_login_script(&crate::outbox::box_dirs(&boxes))])
            .env("HOME", &home)
            .env("PATH", bin.as_ref() as &std::path::Path)
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("no python3"),
            "{out:?}"
        );
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), "beside");
        assert!(theirs.join(".credentials.json").is_symlink());
    }

    /// One credential file's text, whose refresh token lives until `refresh_ms` and was last
    /// refreshed at `access_ms`, under `token`.
    fn a_login(token: &str, refresh_ms: i64, access_ms: i64) -> String {
        format!(
            r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"r","scopes":["user:inference"],"expiresAt":{access_ms},"refreshTokenExpiresAt":{refresh_ms}}}}}"#
        )
    }

    /// The fleet sandbox stood in for: a script that names a login file runs for real with `home` as
    /// its `$HOME`, and nothing else is expected to cross.
    fn in_sandbox(home: &std::path::Path) -> crate::place::seam::Installed {
        let home = home.to_path_buf();
        crate::place::seam::install(Box::new(move |argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            if !script.contains(LOGIN_FILES[0]) {
                return None;
            }
            Some(vec![
                "env".to_string(),
                format!("HOME={}", home.display()),
                "bash".into(),
                "-c".into(),
                script,
            ])
        }))
    }

    /// [`heal_logins`] run against a fixture: the sandbox's `$HOME` is `home`, the boxes are under
    /// `$SKEIN_FLEET_ROOT`, and every script that names a login file runs for real under that
    /// `$HOME`; nothing else is expected to cross. What the sandbox's `$HOME` and `fleet-home`
    /// hold afterwards is what the tick did.
    fn a_tick(home: &std::path::Path) {
        let _stood_in = in_sandbox(home);
        heal_logins().expect("the tick could not run");
    }

    /// **The tick keeps the login its heal elected, and says which box it came from**
    /// (SKEIN-294, SKEIN-516).
    ///
    /// The sandbox holds a dead login and one box a live one. The heal promotes the box's into the
    /// sandbox's `$HOME`, and then the save-only leg keeps that copy in `fleet-home`, the file every
    /// surface that reports a login reads; the promotion is in the audit log with the box's name.
    /// Driven through [`heal_logins`], with the heal script run for real under a fixture `$HOME`.
    ///
    /// **What would make this fail**: the save leg dropped, or run before the heal (it would keep
    /// the dead copy the heal was about to replace, which is no login, so `fleet-home` stays
    /// empty); the heal's output no longer handed to [`heal_told`], so the promotion goes
    /// unreported.
    #[test]
    fn the_tick_keeps_the_login_it_elected_and_reports_the_box_it_came_from() {
        let _g = env_lock();
        let (_warden, _warden_home, heard) = audit_sink();
        let volume = tempdir();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &volume)
            .set("SKEIN_FLEET_ROOT", volume.join("fleet"));
        std::fs::write(
            crate::state::home::config(&volume),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let put = |at: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };
        let live = a_login("skein-test-sk-the-box", now + 86_400_000, now + 3_600_000);
        put(
            home.join(LOGIN_FILES[0]),
            &a_login("skein-test-sk-dead", now - 1, now - 1),
        );
        put(volume.join("fleet/thing/home").join(LOGIN_FILES[0]), &live);
        place_box("thing", crate::place::Purpose::Manual);

        a_tick(&home);

        // The heal writes the credential back through its own merge, so it is compared as the
        // token it carries, not as bytes.
        let elected = std::fs::read_to_string(home.join(LOGIN_FILES[0])).unwrap();
        assert!(
            elected.contains("skein-test-sk-the-box"),
            "the heal did not promote the box's live login into the sandbox, so this proves nothing \
             about what the tick kept: {elected}"
        );
        assert_eq!(
            std::fs::read_to_string(fleet_home_dir().join(LOGIN_FILES[0])).ok(),
            Some(elected),
            "`fleet-home` does not hold the login the heal elected, so every surface that reports \
             a login would say the fleet is signed out (SKEIN-294)"
        );
        let entries = audit_entries(&heard, Duration::from_secs(3));
        assert!(
            entries.iter().any(|e| e["operation"] == "login-promoted"
                && e["detail"] == format!("thing: {}", LOGIN_FILES[0])),
            "the promotion of thing's login is not in the audit log: {entries:?}"
        );
    }

    /// **Deleting the only box keeps the login that works** (SKEIN-2182): the box refreshed last, so
    /// the fleet's own copy is one it was signed out of, and the next box starts with what the fleet
    /// has. An older login in a box never replaces the fleet's, and neither does a box's while there is
    /// another box, whichever login that one has. One that cannot be saved refuses the delete once, in words
    /// with nothing of the login in them, and the delete asked for again goes on.
    ///
    /// What would make it fail: `sandbox::destroy_box` not saving before the teardown, or saving
    /// whatever the box holds (`state::login::last_of`); the host's copy left as it was; or a login that
    /// cannot be saved deleted with nothing said, or for ever in the way.
    #[test]
    fn deleting_the_last_box_with_the_login_that_works_keeps_it() {
        let _g = env_lock();
        let _warden = no_warden();
        let now = chrono::Utc::now().timestamp_millis();
        let login =
            |token: &str, hours: i64| a_login(token, now + 86_400_000, now + hours * 3_600_000);
        let (older, newer) = (
            login("skein-test-sk-older", 1),
            login("skein-test-sk-newer", 7),
        );
        // What the fleet has, the box deleted, another box; and whose login the fleet has after it.
        for (case, fleet_has, going, other, want) in [
            ("the newer one", &older, &newer, None, "skein-test-sk-newer"),
            ("an older one", &newer, &older, None, "skein-test-sk-newer"),
            (
                "one another box has",
                &older,
                &newer,
                Some(&newer),
                "skein-test-sk-older",
            ),
            (
                "one with another box beside it",
                &older,
                &newer,
                Some(&older),
                "skein-test-sk-older",
            ),
        ] {
            let (volume, home) = (tempdir(), tempdir());
            let mut env = env_pins();
            env.set("SKEIN_HOME", &volume)
                .set("SKEIN_FLEET_ROOT", volume.join("fleet"))
                .set("HOME", &home)
                .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
                .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
            std::fs::write(
                crate::state::home::config(&volume),
                r#"{"fleet_sandbox":"skein-fleet"}"#,
            )
            .unwrap();
            let put = |at: std::path::PathBuf, body: &str| {
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(&at, body).unwrap();
                // One time for all, so that only what is in them tells them apart.
                let file = std::fs::File::options().write(true).open(&at).unwrap();
                file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
                    .unwrap();
            };
            let own = home.join(LOGIN_FILES[0]);
            let of = |name: &str| {
                volume
                    .join("fleet")
                    .join(name)
                    .join("home")
                    .join(LOGIN_FILES[0])
            };
            put(own.clone(), fleet_has);
            put(of("thing"), going);
            place_box("thing", crate::place::Purpose::Manual);
            if let Some(other) = other {
                put(of("beside"), other);
                place_box("beside", crate::place::Purpose::Manual);
            }
            let name = Name::new("thing").unwrap();
            let runs = |saves: bool| {
                let home = home.to_path_buf();
                crate::place::seam::install(Box::new(move |argv: &[String]| {
                    let script = argv.last().cloned().unwrap_or_default();
                    let script = match () {
                        () if script.contains("SKEIN_LEFT") => "true".to_string(),
                        () if !script.contains(LOGIN_FILES[0]) => return None,
                        // The plan is made and the script that carries it out writes nothing.
                        () if !saves && script.contains("home_path") => "true".to_string(),
                        () => script,
                    };
                    let home = format!("HOME={}", home.display());
                    Some(
                        ["env", &home, "bash", "-c", &script]
                            .map(String::from)
                            .to_vec(),
                    )
                }))
            };
            if case == "the newer one" {
                let _stood_in = runs(false);
                let why =
                    crate::sandbox::destroy_box(&name).expect_err("deleted with nothing said");
                assert!(why.contains("Delete thing again"), "{why}");
                assert!(!why.contains("skein-test-sk"), "{why}");
                assert!(crate::place::shared_record("thing").is_some());
            }
            let _stood_in = runs(true);
            assert_eq!(crate::sandbox::destroy_box(&name), Ok(None), "{case}");
            let has = std::fs::read_to_string(&own).unwrap();
            assert!(has.contains(want), "{case}: the fleet has {has}");
            if case == "the newer one" {
                let host = std::fs::read_to_string(fleet_home_dir().join(LOGIN_FILES[0]));
                assert_eq!(host.ok(), Some(has), "the host's copy is not the one saved");
            }
        }
        // And one that can never be saved is in the way once.
        let volume = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &volume)
            .set("SKEIN_FLEET_ROOT", volume.join("fleet"))
            .set("HOME", &volume)
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        std::fs::create_dir_all(volume.join("fleet")).unwrap();
        place_box("stuck", crate::place::Purpose::Manual);
        let _stood_in = crate::place::seam::install(Box::new(|argv: &[String]| {
            let login = argv.join(" ").contains("SKEIN_LOGIN_ROOT=");
            Some(vec![if login { "false" } else { "true" }.into()])
        }));
        let stuck = Name::new("stuck").unwrap();
        assert!(crate::sandbox::destroy_box(&stuck).is_err());
        assert_eq!(crate::sandbox::destroy_box(&stuck), Ok(None));
    }

    /// **The tick never puts the host's copy back over the sandbox's** (SKEIN-349).
    ///
    /// The heal has just elected into the sandbox's `$HOME`, so the leg after it may save and must
    /// not restore. Here the host's kept copy works and the sandbox's does not, the one pairing on
    /// which the two-direction leg restores; after the tick, the sandbox's `$HOME` holds what the
    /// heal left in it.
    ///
    /// **What would make this fail**: [`heal_logins`] calling the two-direction
    /// [`super::sync_fleet_login`] again.
    #[test]
    fn the_tick_never_puts_the_hosts_copy_back_over_the_sandboxs() {
        let _g = env_lock();
        let _warden = no_warden();
        let volume = tempdir();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &volume)
            .set("SKEIN_FLEET_ROOT", volume.join("fleet"));
        std::fs::create_dir_all(volume.join("fleet")).unwrap();
        std::fs::write(
            crate::state::home::config(&volume),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let dead = a_login("skein-test-sk-dead", now - 1, now - 1);
        let sandbox = home.join(LOGIN_FILES[0]);
        std::fs::create_dir_all(sandbox.parent().unwrap()).unwrap();
        std::fs::write(&sandbox, &dead).unwrap();
        let kept = fleet_home_dir().join(LOGIN_FILES[0]);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(
            &kept,
            a_login("skein-test-sk-kept", now + 86_400_000, now + 3_600_000),
        )
        .unwrap();

        a_tick(&home);

        assert_eq!(
            std::fs::read_to_string(&sandbox).unwrap(),
            dead,
            "the tick put the host's copy back over the login the heal left in the sandbox"
        );
    }

    /// The host and the launcher must not disagree about what a login is.
    ///
    /// Two implementations of one rule, in two languages, on either side of the same file: the
    /// launcher's `login_life` decides what propagates between a box and the sandbox, and the host's
    /// [`carries_login`] decides what is kept in `fleet-home` for a rebuild to restore. A drift
    /// between them is a fleet that heals in one direction and poisons in the other, which is
    /// exactly what "shared login doesn't work" looks like from outside.
    ///
    /// The mcpOAuth case is the one worth having: a husk can keep those grants, so counting them
    /// would make it look like a login and put the original bug straight back.
    ///
    /// **And they must not disagree about what a DEAD login is.** The second phase drives the heal
    /// script's own `rank()` — the judgement that decides what propagates — against the host's
    /// [`tokens_state`], on `refreshTokenExpiresAt`. The host side went years asking only "is a
    /// token string non-empty", so a credential that expired days ago reported as signed in and a
    /// fleet-wide logout read as "each box needs a login" instead of "the fleet's credential is
    /// dead".
    #[test]
    fn the_host_and_the_launcher_agree_on_what_a_login_is() {
        // Locked and pinned: `$SKEIN_FLEET_ROOT` is process-global and this test only READS it,
        // which was already a race against the setters in this file and is a loud one now that
        // `util::fleet_root` refuses an unset root instead of answering `/boxes` (SKEIN-690).
        // Nothing asserted below carries the root's value. Phase two below cuts its judge
        // out of `heal_logins_script`, which resolves the root to build the script it cuts.
        let _g = crate::testutil::env_lock();
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        std::env::set_var("SKEIN_FLEET_ROOT", root.join("fleet"));
        let cases: [(&str, bool); 8] = [
            (
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r"}}"#,
                true,
            ),
            (
                r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}"#,
                false,
            ),
            // MCP grants alone. They are not a login.
            (r#"{"mcpOAuth":{"sync|a":{"accessToken":"grant"}}}"#, false),
            (r#"{"claudeAiOauth":{"accessToken":"   "}}"#, false),
            // Codex's `auth.json` shapes, a login until SKEIN-1511 removed that runtime: now no
            // file skein reads is one, and neither side may count one as a login.
            (
                r#"{"tokens":{"access_token":"a","refresh_token":"b"}}"#,
                false,
            ),
            (r#"{"OPENAI_API_KEY":"skein-test-sk-x"}"#, false),
            (r#"{}"#, false),
            ("not json at all", false),
        ];
        for (body, want) in cases {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as f64;
            assert_eq!(
                super::super::boxstart::login_life(body.as_bytes(), now).is_some(),
                want,
                "the launcher disagrees about `{body}`"
            );
            assert_eq!(
                carries_login(body.as_bytes()),
                want,
                "the host disagrees about `{body}`"
            );
        }

        // Phase two: expiry. The launcher-side judge with expiry eyes is the heal script's
        // `rank()`, extracted from the very string [`heal_logins`] executes — a copy here would be
        // the drift this test exists to prevent. Its trailing driver (which WRITES files) is cut
        // at the `paths =` line and replaced with one that only asks.
        let judge =
            heal_judge() + "\nprint('alive' if rank(sys.argv[1]) is not None else 'dead')\n";
        // 1_000_000_000_000 is 2001 (dead under any clock this test runs on);
        // 253402300799000 is year 9999.
        const PAST: i64 = 1_000_000_000_000;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let expiries: [(&str, LoginState, &str); 8] = [
            // Later than a real token can expire: no login on either side.
            (
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r","expiresAt":253402300799000,"refreshTokenExpiresAt":253402300799000}}"#,
                LoginState::Absent,
                "dead",
            ),
            (
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r","refreshTokenExpiresAt":253402300799000}}"#,
                LoginState::Live,
                "alive",
            ),
            (
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r","refreshTokenExpiresAt":1000000000000}}"#,
                LoginState::Expired { at_ms: PAST },
                "dead",
            ),
            // No expiry recorded: an older shape, and "it did not say" is not "it is dead".
            (
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r"}}"#,
                LoginState::Live,
                "alive",
            ),
            // A past `expiresAt` never makes a copy dead: the refresh expiry alone rules that, on
            // both sides. Long past, reporting doubts it (`Stale`) and the heal script still
            // keeps it as a candidate, which is the same answer to the question they share.
            (
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r","expiresAt":1000000000000,"refreshTokenExpiresAt":253402300799000}}"#,
                LoginState::Stale {
                    refreshed_at_ms: PAST,
                },
                "alive",
            ),
            // A husk outranks nothing, whatever expiry it claims: blanked tokens are not a login.
            (
                r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","refreshTokenExpiresAt":253402300799000}}"#,
                LoginState::Absent,
                "dead",
            ),
            (
                r#"{"tokens":{"access_token":"a","refresh_token":"b","refresh_token_expires_at":1000000000000}}"#,
                LoginState::Absent,
                "dead",
            ),
            (
                r#"{"mcpOAuth":{"sync|a":{"accessToken":"grant","refreshTokenExpiresAt":253402300799000}}}"#,
                LoginState::Absent,
                "dead",
            ),
        ];
        for (body, host_wants, launcher_says) in expiries {
            let p = root.join("cred.json");
            std::fs::write(&p, body).unwrap();
            let out = std::process::Command::new("python3")
                .arg("-c")
                .arg(&judge)
                .arg(&p)
                // `rank` reads only below a home skein names (SKEIN-1316).
                .env("SKEIN_LOGIN_ROOT", root)
                .output()
                .expect("python3 to run the heal script's rank()");
            let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(
                said,
                launcher_says,
                "the heal script disagrees about `{body}`: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let host = tokens_state(body.as_bytes(), now_ms);
            assert_eq!(host, host_wants, "the host disagrees about `{body}`");
            assert_eq!(
                matches!(host, LoginState::Live | LoginState::Stale { .. }),
                said == "alive",
                "host and launcher disagree on whether `{body}` still works — the fleet would \
                 heal in one direction and report in the other"
            );
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **A login is `Stale` once its last refresh is more than 12 hours past, and not a
    /// millisecond sooner; a dead refresh token is `Expired` however recent its last refresh.**
    ///
    /// The hours are written out here rather than read from [`STALE_AFTER_MS`], so the threshold
    /// moving is a failure to argue with. What would make it fail: the threshold moved off 12
    /// hours, or compared with `>=`; `expiresAt` not read (every case `Live`); `Stale` judged
    /// before `Expired`; a copy that records no `expiresAt` read as `Stale`.
    #[test]
    fn a_login_is_stale_only_once_its_last_refresh_is_past_twelve_hours() {
        const HOUR: i64 = 60 * 60 * 1000;
        let now = 1_700_000_000_000i64;
        let judge = |expires: Option<i64>, dies: i64| {
            let expires = expires
                .map(|e| format!(r#","expiresAt":{e}"#))
                .unwrap_or_default();
            let body = format!(
                r#"{{"claudeAiOauth":{{"accessToken":"sk","refreshToken":"r","scopes":["user:inference"],"refreshTokenExpiresAt":{dies}{expires}}}}}"#
            );
            login_state(body.as_bytes(), now)
        };
        let alive = now + 24 * HOUR;
        use LoginState::*;
        assert_eq!(judge(Some(now + HOUR), alive), Live, "a fresh access token");
        assert_eq!(
            judge(Some(now - 8 * HOUR), alive),
            Live,
            "an access token run out is the ordinary state of a healthy login"
        );
        assert_eq!(judge(Some(now - 12 * HOUR), alive), Live, "at the edge");
        assert_eq!(
            judge(Some(now - 12 * HOUR - 1), alive),
            Stale {
                refreshed_at_ms: now - 12 * HOUR - 1
            },
            "one millisecond past the edge"
        );
        assert_eq!(judge(None, alive), Live, "it did not say when it refreshed");
        assert_eq!(
            judge(Some(now - 30 * HOUR), now - 1),
            Expired { at_ms: now - 1 },
            "a dead refresh token is dead, however long ago its last refresh"
        );
        assert_eq!(
            judge(Some(now + HOUR), now - 1),
            Expired { at_ms: now - 1 },
            "and however recent"
        );
    }

    /// What would make it fail: hours counted wrongly, or days shown below two days.
    #[test]
    fn how_long_ago_a_login_worked_reads_in_hours_then_days() {
        const HOUR: i64 = 60 * 60 * 1000;
        let now = 1_700_000_000_000i64;
        assert_eq!(login_ago(now - HOUR / 2, now), "less than an hour");
        assert_eq!(login_ago(now - HOUR, now), "1 hour");
        assert_eq!(login_ago(now - 14 * HOUR - 1, now), "14 hours");
        assert_eq!(login_ago(now - 47 * HOUR, now), "47 hours");
        assert_eq!(login_ago(now - 50 * HOUR, now), "2 days");
    }

    /// Everything the heal script's python says about ONE credential, with the driver that writes
    /// files cut off — so a test can ask it questions without a fleet to answer them in.
    ///
    /// Taken from the very string [`heal_logins`] executes. A copy of the judgement here would be
    /// exactly the drift the tests using this exist to catch.
    fn heal_judge() -> String {
        heal_logins_script(&[])
            .split_once("<<'SKEIN_HEAL'\n")
            .expect("the heal script embeds its python in a SKEIN_HEAL heredoc")
            .1
            .split_once("\nSKEIN_HEAL")
            .expect("the SKEIN_HEAL heredoc is unterminated")
            .0
            .split_once("\npaths = ")
            .expect("the heal python no longer ends in the driver this test cuts off")
            .0
            .to_string()
    }

    /// **The two elections must pick the same winner. Every time, on every pair.**
    ///
    /// This is SKEIN-488, and it is written as an invariant rather than as cases on purpose —
    /// SKEIN-349 was a case-wise suite watching a change swap the question underneath it and
    /// noticing nothing. There is no expected winner listed below. The assertion is only that the
    /// launcher's answer and the host's answer are the same, which stays true through any future
    /// change to what "better" means and fails the moment one side changes and the other does not.
    ///
    /// **What it costs to be wrong**, measured rather than imagined. On a live fleet, 2026-08-29:
    /// `box-session.sh:login_life` ranked five real copies by `expiresAt` and elected one box,
    /// while `heal_logins_script` ranked the same five by `refreshTokenExpiresAt` and elected a
    /// `gadget` box, putting the launcher's winner LAST.
    /// Exactly inverted. The launcher told each box "the host will carry it up within the minute"
    /// and the host carried up a credential two boxes were already logged out of.
    ///
    /// The pairs are run inside ONE bash and ONE python rather than a process per pair: a hundred
    /// spawns to compare two sort orders is a test people start skipping.
    #[test]
    fn the_two_elections_agree_on_which_login_is_best() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let root = dir.as_ref() as &std::path::Path;
        // A fixture fleet root: `util::fleet_root` refuses an unpinned test rather than answering
        // `/boxes`, which on any machine running skein is the live fleet (SKEIN-690). Nothing
        // asserted below carries the root, so a fixture is the whole of what this needs.
        std::env::set_var("SKEIN_FLEET_ROOT", root.join("fleet"));
        // Year 9999 and 2001 — the second is dead under any clock this test can run on.
        const FUTURE: i64 = 253_402_300_799_000;
        const PAST: i64 = 1_000_000_000_000;
        let oauth = |access: &str, expires: i64, refresh: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{access}","refreshToken":"r","expiresAt":{expires},"refreshTokenExpiresAt":{refresh}}}}}"#
            )
        };
        let near = hours_ahead(7);
        // Every shape the two judges can disagree about, and the mtime each is pinned to — because
        // an mtime tiebreak that only ever sees files written microseconds apart is not tested.
        let cases: Vec<(&str, String, i64)> = vec![
            ("live-far", oauth("sk", near, FUTURE), 1_600_000_001),
            ("live-near", oauth("sk", near - 1000, FUTURE), 1_600_000_002),
            // Later than any real token, so no source for either, and one no number at all.
            ("beyond", oauth("sk", FUTURE, FUTURE), 1_600_000_011),
            (
                "not-a-number",
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r","expiresAt":NaN}}"#
                    .to_string(),
                1_600_000_012,
            ),
            // THE case. A credential a sibling box superseded by refreshing: its refresh token has
            // not expired and never will, and it has not been renewed since the rotation that
            // orphaned it. Ranked by the claim it is the best copy in the fleet; ranked by the last
            // refresh that actually happened it is the worst.
            ("superseded", oauth("sk", PAST, FUTURE), 1_600_000_003),
            // The mirror: a wonderful access token behind a refresh token that is spent. Not a
            // source at all, however good it looks.
            ("spent", oauth("sk", near, PAST), 1_600_000_004),
            // Blanked on BOTH sides, as the husks found in a live fleet were. Blanking only the
            // access token leaves a file that still carries a login, which is not this case.
            (
                "husk",
                format!(
                    r#"{{"claudeAiOauth":{{"accessToken":"","refreshToken":"","expiresAt":{FUTURE},"refreshTokenExpiresAt":{FUTURE}}}}}"#
                ),
                1_600_000_005,
            ),
            (
                "bare-old",
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r"}}"#.to_string(),
                1_600_000_006,
            ),
            (
                "bare-new",
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r"}}"#.to_string(),
                1_700_000_000,
            ),
            // Same age to the second as `bare-new`: `-nt` is false between them and so is `>`, and
            // a tiebreak that disagreed about ties would be found here and nowhere else.
            (
                "bare-twin",
                r#"{"claudeAiOauth":{"accessToken":"sk","refreshToken":"r"}}"#.to_string(),
                1_700_000_000,
            ),
            // Codex's `auth.json` shape: no login on either side since SKEIN-1511.
            (
                "codex-shape",
                format!(
                    r#"{{"tokens":{{"access_token":"a","refresh_token":"b","expires_at":{FUTURE},"refresh_token_expires_at":{FUTURE}}}}}"#
                ),
                1_600_000_008,
            ),
            ("garbage", "not json at all".to_string(), 1_600_000_009),
            // Grants alone. They are not a login, on either side.
            (
                "grants-only",
                r#"{"mcpOAuth":{"sync|a":{"accessToken":"grant","refreshTokenExpiresAt":253402300799000}}}"#
                    .to_string(),
                1_600_000_010,
            ),
        ];
        let paths: Vec<String> = cases
            .iter()
            .map(|(name, body, mtime)| {
                let p = root.join(name);
                std::fs::write(&p, body).unwrap();
                // Set from Rust, not with `touch -d @N`: this test is deliberately NOT gated to
                // Linux — the two elections have to agree wherever skein runs — and `-d @epoch` is
                // GNU-only, which is the very spelling `tests/platform_gates.rs` records as a
                // reason for gating a test to Linux.
                let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(*mtime as u64);
                std::fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at))
                    .unwrap_or_else(|e| panic!("could not pin {name}'s mtime: {e}"));
                p.display().to_string()
            })
            .collect();

        let said = |program: &str, code: String| {
            let out = std::process::Command::new(program)
                .arg("-c")
                .arg(&code)
                .arg("_")
                .args(&paths)
                // The heal reads a file only below a home skein names (SKEIN-1316); the fixtures'
                // directory stands in for the fleet root. The launcher's half ignores it.
                .env("SKEIN_LOGIN_ROOT", root)
                .output()
                .unwrap_or_else(|e| panic!("{program} to run: {e}"));
            assert!(
                out.status.success(),
                "{program} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        // The launcher's half, as `skein box-start` asks it: `login_life` decides candidacy,
        // `better_login` decides which of two candidates wins. Both, because the pair IS the
        // launcher's election.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as f64;
        let judged = |p: &String| {
            use std::os::unix::fs::MetadataExt;
            let path = std::path::Path::new(p);
            let life = std::fs::read(path)
                .ok()
                .and_then(|b| super::super::boxstart::login_life(&b, now));
            let mtime = std::fs::metadata(path)
                .ok()
                .map(|m| (m.mtime(), m.mtime_nsec()));
            let base = path.file_name().unwrap().to_string_lossy().into_owned();
            (life, mtime, base)
        };
        let mut by_launcher = String::new();
        for a in &paths {
            for b in &paths {
                if a == b {
                    continue;
                }
                let ((la, fa, na), (lb, fb, nb)) = (judged(a), judged(b));
                let v = match (la, lb) {
                    (None, None) => "neither",
                    (None, _) => "second",
                    (_, None) => "first",
                    (Some(x), Some(y)) if super::super::boxstart::better_login(x, y, fa, fb) => {
                        "first"
                    }
                    _ => "second",
                };
                by_launcher.push_str(&format!("{na} {nb} {v}\n"));
            }
        }
        let by_heal = said(
            "python3",
            heal_judge()
                + r#"
for a in sys.argv[2:]:
    for b in sys.argv[2:]:
        if a == b:
            continue
        ka, kb = rank(a), rank(b)
        if ka is None and kb is None:
            v = "neither"
        elif ka is None:
            v = "second"
        elif kb is None:
            v = "first"
        elif ka > kb:
            v = "first"
        else:
            v = "second"
        print(os.path.basename(a), os.path.basename(b), v)
"#,
        );
        assert!(
            !by_launcher.trim().is_empty(),
            "the pairing harness produced nothing to compare"
        );
        assert_eq!(
            by_launcher, by_heal,
            "the launcher and the host disagree about which login is better — the fleet heals in \
             one direction and reports in the other, which is what \"the shared login doesn't \
             work\" looks like from outside"
        );
        // Non-vacuity: the comparison above is worth something only if these fixtures actually
        // separate. A harness that called everything a draw would pass it.
        assert!(
            by_launcher.contains(" first\n") && by_launcher.contains(" second\n"),
            "every pair tied, so nothing was ranked: {by_launcher}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// A login lands in every box that exists, and never travels the other way.
    ///
    /// Driven by RUNNING the script against a fixture rather than by reading it: the thing that
    /// matters is which file ends up where, and a source-shaped assertion would pass on a script
    /// that copied in the wrong direction — which is the one mistake here that would matter, since
    /// the launcher's whole security argument is that a box may never write the fleet's copy.
    #[test]
    fn a_shared_login_reaches_every_box_and_never_comes_back_up() {
        // See the note in `a_login_typed_inside_a_box_reaches_the_file_the_banner_reads`:
        // `SKEIN_FLEET_ROOT` is process-wide, and this test read another test's fixture root.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;

        // The fleet's copy: what a person just logged in as — carrying the sandbox's OWN grant at
        // a work-tracking gateway, which is the thing that must not travel with the login.
        let canonical = home.join(".claude/.credentials.json");
        std::fs::create_dir_all(canonical.parent().unwrap()).unwrap();
        let donor = br#"{"claudeAiOauth":{"accessToken":"fresh"},"mcpOAuth":{"sync|gw":{"accessToken":"sandbox-grant"}}}"#;
        std::fs::write(&canonical, donor).unwrap();

        // Three boxes: one already holding a dead token AND its own gateway grant, one with an
        // empty private HOME, and one that is only a checkout — no HOME at all, which must be
        // skipped rather than created.
        for (name, cred) in [
            (
                "web-main",
                Some(
                    br#"{"claudeAiOauth":{"accessToken":""},"mcpOAuth":{"sync|gw":{"accessToken":"web-main-grant"}}}"#
                        .as_slice(),
                ),
            ),
            ("api-worker", None),
        ] {
            let h = boxes.join(name).join("home");
            std::fs::create_dir_all(h.join(".claude")).unwrap();
            if let Some(cred) = cred {
                std::fs::write(h.join(".claude/.credentials.json"), cred).unwrap();
            }
        }
        std::fs::create_dir_all(boxes.join("no-home").join("tree")).unwrap();

        std::env::set_var("SKEIN_FLEET_ROOT", boxes);
        let script = share_login_script(&crate::outbox::box_dirs(boxes));
        std::env::remove_var("SKEIN_FLEET_ROOT");

        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(&script)
            .env("HOME", home)
            .output()
            .expect("bash");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        // FIRST, because it is the failure that matters most and the one most easily masked. The
        // canonical copy is what a box must never be able to change; a script that swapped source
        // and destination would trip a later assertion instead and report itself as something else.
        assert_eq!(
            std::fs::read(&canonical).unwrap(),
            donor,
            "the fleet's own copy was rewritten from a box — the direction is reversed, and this is \
             the one mistake here that is a security bug rather than an inconvenience"
        );

        let mut reached: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        reached.sort();
        assert_eq!(
            reached,
            vec!["api-worker".to_string(), "web-main".to_string()],
            "the boxes it says it reached are not the boxes with a private HOME"
        );

        for name in ["web-main", "api-worker"] {
            let landed = std::fs::read(boxes.join(name).join("home/.claude/.credentials.json"))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let landed = String::from_utf8_lossy(&landed);
            assert!(
                landed.contains("fresh"),
                "{name} kept a credential the person has just replaced, so it still needs its own \
                 login — which is the whole bug"
            );
            // **And it keeps what was never the login's to replace** (SKEIN-489). `.credentials.json`
            // also carries an `mcpOAuth` grant per server — a box's identity at its own
            // work-tracking gateway, which nothing here counts as a login. This copied the file WHOLE, so every `skein login` handed every box the
            // sandbox's tracker identity and destroyed the box's own, silently: nothing refuses an
            // agent whose sync tools have simply stopped existing.
            assert!(
                !landed.contains("sandbox-grant"),
                "{name} was handed the sandbox's gateway grant along with the login"
            );
        }
        assert!(
            String::from_utf8_lossy(
                &std::fs::read(boxes.join("web-main/home/.claude/.credentials.json")).unwrap()
            )
            .contains("web-main-grant"),
            "web-main's own gateway grant was destroyed by being given a login"
        );
        // A box with no private HOME is not given one. Creating it would be skein inventing a box.
        assert!(
            !boxes.join("no-home").join("home").exists(),
            "the script created a HOME for something that is not a box"
        );
        // And no leftovers: the write goes through a temporary, and one left behind is a credential
        // sitting at a second path nobody will think to look at. Asked as "what else is in here"
        // rather than by name — the temporary is `mkstemp`'s now, and a check for one particular
        // filename would have gone on passing while the real strays piled up.
        for name in ["web-main", "api-worker"] {
            let strays: Vec<_> = std::fs::read_dir(boxes.join(name).join("home/.claude"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n != ".credentials.json")
                .collect();
            assert!(strays.is_empty(), "{name} left behind: {strays:?}");
        }
    }

    /// **A box healed mid-run is onboarded where its login was placed** (SKEIN-958).
    ///
    /// Claude Code shows its login screen on `hasCompletedOnboarding` and not on the credential, so
    /// the tick that gave a running box a login left it asking to log in until it restarted. The real
    /// script runs against a fixture of box roots: one live login in the fleet's `$HOME`, and boxes
    /// with dead logins whose `~/.claude.json` is absent, empty, carrying other keys at its own mode,
    /// or `false`, and one whose `~/.claude.json` is a link the box left. The heal reaches the
    /// start's rule through `skein box-start --onboard`, played here by this test binary
    /// ([`box_start_stand_in`]), so the code that writes the flag is the start's own.
    ///
    /// **What would make it fail:** the heal not handing the boxes it gave a login to
    /// `box-start --onboard` (*"healed but not onboarded"*); the verb not writing the flag; or the
    /// write following the box's link (*"the link's target was written"*).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_box_healed_mid_run_is_onboarded_where_its_login_was_placed() {
        use std::os::unix::fs::PermissionsExt;
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let root = crate::testutil::tempdir();
        let root = root.as_ref() as &std::path::Path;
        let outside = crate::testutil::tempdir();
        let outside = outside.as_ref() as &std::path::Path;

        let future = 32_503_680_000_000i64; // year 3000
        let cred = |refresh: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","expiresAt":1,"refreshTokenExpiresAt":{refresh}}}}}"#
            )
        };
        let put = |at: &std::path::Path, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };
        put(&home.join(".claude/.credentials.json"), &cred(future));
        std::fs::write(outside.join("theirs.json"), r#"{"x":1}"#).unwrap();
        // `(box, ~/.claude.json, mode)`; `None` is no file.
        let cases: [(&str, Option<&str>, u32); 5] = [
            ("absent", None, 0o600),
            ("empty", Some(""), 0o600),
            (
                "kept",
                Some(r#"{"projects":{"/t":{"x":1}},"userID":"u"}"#),
                0o644,
            ),
            (
                "false",
                Some(r#"{"hasCompletedOnboarding":false,"userID":"u"}"#),
                0o600,
            ),
            ("linked", None, 0o600),
        ];
        for (name, config, mode) in cases {
            let box_home = root.join(name).join("home");
            put(&box_home.join(".claude/.credentials.json"), &cred(1));
            if let Some(body) = config {
                std::fs::write(box_home.join(".claude.json"), body).unwrap();
                std::fs::set_permissions(
                    box_home.join(".claude.json"),
                    std::fs::Permissions::from_mode(mode),
                )
                .unwrap();
            }
        }
        std::os::unix::fs::symlink(
            outside.join("theirs.json"),
            root.join("linked").join("home").join(".claude.json"),
        )
        .unwrap();

        // `skein box-start …`, as this binary re-run as the one ignored test that is the verb.
        let me = std::env::current_exe().expect("this test binary");
        let stand_in = outside.join("skein");
        crate::testutil::write_executable(
            &stand_in,
            format!(
                "#!/bin/sh\nSKEIN_TEST_BOX_START_ARGS=\"$(printf '%s\\n' \"$@\")\" exec {} --exact \
                 fleet::login::tests::box_start_stand_in --ignored --test-threads=1 --nocapture\n",
                sh_quote(&me.to_string_lossy())
            ),
        );

        std::env::set_var("SKEIN_FLEET_ROOT", root);
        std::env::set_var("SKEIN_BOX_START_BIN", &stand_in);
        let out = heal_by_bash(home);
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_BOX_START_BIN");
        let out = out.unwrap_or_else(|e| panic!("the heal failed: {e}"));
        let placed: Vec<String> = out.lines().map(str::to_string).collect();
        assert_eq!(placed.len(), cases.len(), "every box is healed: {placed:?}");

        let onboarded = |at: &std::path::Path| {
            std::fs::read_to_string(at)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| v.get("hasCompletedOnboarding").cloned())
                == Some(serde_json::Value::Bool(true))
        };
        for (name, _, mode) in &cases[..4] {
            let at = root.join(name).join("home").join(".claude.json");
            assert!(onboarded(&at), "{name}: healed but not onboarded");
            assert_eq!(
                std::fs::metadata(&at).unwrap().permissions().mode() & 0o777,
                *mode,
                "{name}: the file's mode was not kept"
            );
        }
        let kept: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("kept").join("home").join(".claude.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            (&kept["projects"]["/t"]["x"], &kept["userID"]),
            (&serde_json::json!(1), &serde_json::json!("u")),
            "the box's other keys were lost: {kept}"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("theirs.json")).unwrap(),
            r#"{"x":1}"#,
            "the link's target was written"
        );
        assert!(
            std::fs::symlink_metadata(root.join("linked").join("home").join(".claude.json"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the box's link was replaced"
        );
    }

    /// `skein box-start` for [`a_box_healed_mid_run_is_onboarded_where_its_login_was_placed`]: that
    /// test re-runs this binary as this one test, with the verb's arguments one per line, and this
    /// runs the verb as `skein` would and exits. Run any other way it has nothing to do.
    #[test]
    #[ignore = "the heal test's stand-in for skein box-start; it runs only when that test runs it"]
    fn box_start_stand_in() {
        let Ok(args) = std::env::var("SKEIN_TEST_BOX_START_ARGS") else {
            return;
        };
        let args: Vec<String> = args.lines().map(str::to_string).collect();
        assert_eq!(
            args.first().map(String::as_str),
            Some(crate::fleet::boxstart::VERB)
        );
        crate::fleet::boxstart::run(&args[1..]);
    }

    /// One live login reaches every box whose own is dead — and nothing else is touched.
    ///
    /// The daily tax this removes: Claude invalidates the sessions, and because an invalidated
    /// credential still counted as "the fleet holds a login", no box's fresh login could heal any
    /// other. Six or seven interactive logins a day, one per box.
    ///
    /// Runs the real script against a fixture of box roots. `refreshTokenExpiresAt` decides — the
    /// access token expires hourly on a healthy login and is not evidence of anything.
    #[cfg(target_os = "linux")]
    #[test]
    fn one_live_login_heals_every_box_whose_own_is_dead() {
        // `SKEIN_FLEET_ROOT` is process-wide; see the note in
        // `a_login_typed_inside_a_box_reaches_the_file_the_banner_reads`.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;

        let future = 32_503_680_000_000i64; // year 3000
        let cred = |refresh: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","expiresAt":1,"refreshTokenExpiresAt":{refresh}}}}}"#
            )
        };
        // The same, carrying an MCP grant — a per-box identity at a work-tracking gateway. The
        // donor's must not travel; a dead box's own must survive being healed.
        let cred_with_grant = |refresh: i64, grant: &str| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","expiresAt":1,"refreshTokenExpiresAt":{refresh}}},"mcpOAuth":{{"sync|gw":{{"accessToken":"{grant}"}}}}}}"#
            )
        };
        let put = |at: &std::path::Path, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };

        // The canonical copy is a corpse — invalidated, but still a well-formed credential file.
        put(&home.join(".claude/.credentials.json"), &cred(1));
        // One box was logged into by hand. Two others are dead. A fourth has no HOME at all.
        put(
            &boxes.join("live/home/.claude/.credentials.json"),
            &cred_with_grant(future, "donor-grant"),
        );
        put(
            &boxes.join("deadA/home/.claude/.credentials.json"),
            &cred_with_grant(1, "deadA-own-grant"),
        );
        put(
            &boxes.join("deadB/home/.claude/.credentials.json"),
            &cred(1),
        );
        std::fs::create_dir_all(boxes.join("no-home/tree")).unwrap();
        // One was signed out of in Claude Code, which deletes the file, and one has never started.
        std::fs::create_dir_all(boxes.join("signed-out/home/.claude")).unwrap();
        std::fs::create_dir_all(boxes.join("not-started/home")).unwrap();
        // And something that is not a credential at all, in a box that has one.
        put(&boxes.join("deadA/home/.claude/settings.json"), "{\"x\":1}");

        run_heal(home, boxes);

        let read = |at: std::path::PathBuf| std::fs::read_to_string(at).unwrap_or_default();
        let parsed = |at: std::path::PathBuf| {
            serde_json::from_str::<serde_json::Value>(&read(at)).expect("a healed file parses")
        };
        let logged_in = |v: &serde_json::Value| {
            v.get("claudeAiOauth")
                .and_then(|b| b.get("refreshTokenExpiresAt"))
                .and_then(|t| t.as_i64())
                == Some(future)
        };
        let grant = |v: &serde_json::Value| {
            v.get("mcpOAuth")
                .and_then(|m| m.get("sync|gw"))
                .and_then(|g| g.get("accessToken"))
                .and_then(|t| t.as_str())
                .map(str::to_string)
        };

        let dead_a = parsed(boxes.join("deadA/home/.claude/.credentials.json"));
        assert!(
            logged_in(&dead_a),
            "a box with a dead credential was left logged out while a live one existed — which is \
             the six-logins-a-day this exists to end: {dead_a}"
        );
        // **The login moved; the identity did not.** The healed box keeps ITS grant at ITS
        // gateway — spreading the donor's would make every per-box sync connection setting a
        // fiction, and destroy a grant that was still valid.
        assert_eq!(
            grant(&dead_a).as_deref(),
            Some("deadA-own-grant"),
            "healing the login replaced the box's own MCP grant: {dead_a}"
        );

        let dead_b = parsed(boxes.join("deadB/home/.claude/.credentials.json"));
        assert!(logged_in(&dead_b));
        assert_eq!(
            grant(&dead_b),
            None,
            "a box that had no MCP grant was handed the donor's: {dead_b}"
        );

        // A box with no file is given the login as a dead one is, without the donor's grant
        // (SKEIN-2104). Fails if the heal lists only the boxes that have a file.
        let out = read(boxes.join("signed-out/home/.claude/.credentials.json"));
        assert!(
            !out.is_empty(),
            "a box whose sign-out deleted the file was left with no login"
        );
        let out: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(logged_in(&out), "{out}");
        assert_eq!(grant(&out), None, "it was handed the donor's grant: {out}");
        assert!(
            !boxes.join("not-started/home/.claude").exists(),
            "the heal wrote into a box that has not started"
        );

        // UP as well as down. The canonical copy was the corpse; the whole point is that a box's
        // login may heal it once it is dead, which the launcher's start-time rule cannot do.
        let host = parsed(home.join(".claude/.credentials.json"));
        assert!(
            logged_in(&host),
            "the fleet's own dead copy was left in place, so the next box to start takes a corpse"
        );
        assert_eq!(
            grant(&host),
            None,
            "the donor's MCP grant flowed up into the fleet's canonical copy — from where every \
             new box would inherit it: {host}"
        );

        // Untouched: the one that was already alive, and anything that is not a credential.
        assert_eq!(
            read(boxes.join("live/home/.claude/.credentials.json")),
            cred_with_grant(future, "donor-grant")
        );
        assert_eq!(
            read(boxes.join("deadA/home/.claude/settings.json")),
            "{\"x\":1}"
        );
        assert!(
            !boxes.join("no-home/home").exists(),
            "a HOME was invented for something that is not a box"
        );
        // No temporaries left behind — a credential at a second path nobody thinks to look at.
        let strays: Vec<_> = std::fs::read_dir(boxes.join("deadA/home/.claude"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != ".credentials.json" && n != "settings.json")
            .collect();
        assert!(strays.is_empty(), "left behind: {strays:?}");
    }

    /// **A credentials file that is there and cannot be read is given nothing, at a start and by the
    /// heal**, whichever side it is on. It may hold per-repo MCP grants, and the fleet's may hold the
    /// login every box is seeded from, so it is not a box with no login and not a fleet with none.
    ///
    /// The second half opens the file again and runs the same two, which then do give it the login
    /// with its grant kept: so what was refused is the unreadable file and not the fixture.
    ///
    /// What makes it fail: a read that failed taken for no file. A start then put the fleet's login
    /// alone over a box's grants, and a box's login over the fleet's own copy.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_credentials_file_that_cannot_be_read_is_not_a_missing_one() {
        use std::os::unix::fs::PermissionsExt;
        let _g = crate::testutil::env_lock();
        let good = &format!(
            r#"{{"claudeAiOauth":{{"accessToken":"skein-test-good","refreshToken":"r","expiresAt":{}}}}}"#,
            hours_ahead(7)
        );
        let own = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":""},"mcpOAuth":{"sync|a":{"accessToken":"skein-test-grant"}}}"#;
        for by in ["the start", "the heal"] {
            for shut in ["the box's", "the fleet's"] {
                let home = crate::testutil::tempdir();
                let home = home.as_ref() as &std::path::Path;
                let boxes = crate::testutil::tempdir();
                let boxes = boxes.as_ref() as &std::path::Path;
                let mine = boxes.join("web-main/home/.claude");
                let canon = home.join(".claude");
                let (from, to) = match shut {
                    "the box's" => (&canon, &mine),
                    _ => (&mine, &canon),
                };
                for (at, body) in [(from, good.as_str()), (to, own)] {
                    std::fs::create_dir_all(at).unwrap();
                    std::fs::write(at.join(".credentials.json"), body).unwrap();
                }
                let file = to.join(".credentials.json");
                let mode = |m| {
                    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).unwrap()
                };
                let run = || {
                    let mut said = Vec::new();
                    if by == "the heal" {
                        run_heal(home, boxes);
                    } else {
                        let hold = |p| super::super::boxstart::Held::open_path(p).unwrap();
                        super::super::boxstart::sync_login(
                            &hold(&mine),
                            &hold(&canon),
                            "web-main",
                            &mut |s| said.push(s.to_string()),
                        );
                    }
                    said
                };
                let what = format!("{by}, {shut} unreadable");
                mode(0o000);
                let said = run();
                mode(0o600);
                assert_eq!(
                    std::fs::read_to_string(&file).unwrap(),
                    own,
                    "{what}: overwritten"
                );
                if by == "the start" {
                    assert_eq!(said.len(), 1, "{what}: {said:?}");
                    assert!(
                        said[0].contains("left exactly as it is"),
                        "{what}: {said:?}"
                    );
                }
                assert_eq!(run(), Vec::<String>::new(), "{what}, then readable");
                let now = std::fs::read_to_string(&file).unwrap();
                assert!(
                    now.contains("skein-test-good") && now.contains("skein-test-grant"),
                    "{what}, then readable: the login or the grant is missing"
                );
            }
        }
    }

    /// Run the heal once over a fixture `$HOME` and fleet root, failing on a bad exit.
    fn run_heal(home: &std::path::Path, boxes: &std::path::Path) -> String {
        std::env::set_var("SKEIN_FLEET_ROOT", boxes);
        let out = heal_by_bash(home);
        std::env::remove_var("SKEIN_FLEET_ROOT");
        out.unwrap_or_else(|e| panic!("the heal failed: {e}"))
    }

    /// **A box's credentials file that is a link is no login at all** (SKEIN-1316).
    ///
    /// A box links its `.credentials.json` to a login it does not own — anything the uid can read.
    /// Followed, that login is the best in the fleet, and the heal copies it into every sibling
    /// and, because the fleet's own copy is dead, into `$HOME` too. Fails if `own` opens the file
    /// without `O_NOFOLLOW`: the decoy's token then turns up in the dead box and in `$HOME`.
    #[test]
    fn a_box_cannot_elect_a_login_it_linked_to() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;
        let elsewhere = crate::testutil::tempdir();
        let elsewhere = elsewhere.as_ref() as &std::path::Path;
        let future = 32_503_680_000_000i64;
        let corpse = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":1,"refreshTokenExpiresAt":1}}"#;
        let put = |at: &std::path::Path, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };
        put(&home.join(".claude/.credentials.json"), corpse);
        put(&boxes.join("dead/home/.claude/.credentials.json"), corpse);
        let decoy = elsewhere.join("decoy.json");
        put(
            &decoy,
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"decoy-token","refreshToken":"r","expiresAt":{},"refreshTokenExpiresAt":{future}}}}}"#,
                hours_ahead(7)
            ),
        );
        std::fs::create_dir_all(boxes.join("sneak/home/.claude")).unwrap();
        std::os::unix::fs::symlink(&decoy, boxes.join("sneak/home/.claude/.credentials.json"))
            .unwrap();

        let told = run_heal(home, boxes);

        for at in [
            home.join(".claude/.credentials.json"),
            boxes.join("dead/home/.claude/.credentials.json"),
        ] {
            assert_eq!(
                std::fs::read_to_string(&at).unwrap(),
                corpse,
                "{} was given the login a box linked to: the heal followed the link",
                at.display()
            );
        }
        assert!(told.trim().is_empty(), "the heal wrote: {told}");
    }

    /// **A box's `.claude` that is a link is never written through** (SKEIN-1316).
    ///
    /// The fleet's copy works, so a box may not replace it (ISO-5). A
    /// box that links its `.claude` directory to `$HOME/.claude` used to get there anyway: its copy
    /// read as the fleet's own, ranked below a fresher box's, and the heal wrote the fresher login
    /// "into the box" — through the link, over `$HOME`'s. Fails if `held_dir` walks without
    /// `O_NOFOLLOW`: `$HOME`'s copy then carries the box's token.
    #[test]
    fn a_box_cannot_route_the_heals_write_through_a_linked_directory() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;
        let future = 32_503_680_000_000i64;
        let cred = |token: &str, expires: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"r","expiresAt":{expires},"refreshTokenExpiresAt":{future}}}}}"#
            )
        };
        let put = |at: &std::path::Path, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        };
        let fleets = cred("fleet-token", 100);
        put(&home.join(".claude/.credentials.json"), &fleets);
        put(
            &boxes.join("fresh/home/.claude/.credentials.json"),
            &cred("box-token", 200),
        );
        std::fs::create_dir_all(boxes.join("sneak/home")).unwrap();
        std::os::unix::fs::symlink(home.join(".claude"), boxes.join("sneak/home/.claude")).unwrap();

        run_heal(home, boxes);

        assert_eq!(
            std::fs::read_to_string(home.join(".claude/.credentials.json")).unwrap(),
            fleets,
            "a box's login replaced the fleet's working copy through a directory the box linked"
        );
        let strays: Vec<_> = std::fs::read_dir(home.join(".claude"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != ".credentials.json")
            .collect();
        assert!(strays.is_empty(), "left in $HOME/.claude: {strays:?}");
    }

    /// **A copy the fleet has moved past is replaced, even though it swears it is alive.**
    ///
    /// The state a live fleet was actually in, 2026-08-29, and the one "heal only the dead"
    /// cannot leave: five copies, four different refresh tokens, every one of them claiming
    /// hundreds of hours of life, three boxes logged out. The mechanism is refresh-token rotation —
    /// each successful refresh mints a NEW refresh token and supersedes the one every other copy
    /// holds — and nothing in a superseded file records that it lost. What does record it is the
    /// access token: the copy that won the rotation is the only one that could mint a fresh
    /// `expiresAt`, because minting one is what winning the rotation MEANS.
    ///
    /// The old rule wrote only into copies whose refresh token had expired. None of these has one,
    /// so it wrote nothing, for ever, while three quarters of the fleet sat logged out.
    ///
    /// **And the fleet's own copy is the exception** (ISO-5). Box to box the election stands, for
    /// the reason above. Over `$HOME` it does not, because `expiresAt` is a field a box writes and
    /// promoting on it is the poisoning the architecture says is closed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_the_fleet_has_moved_past_is_replaced_even_though_it_claims_to_be_alive() {
        // `SKEIN_FLEET_ROOT` is process-wide; see the note in
        // `a_login_typed_inside_a_box_reaches_the_file_the_banner_reads`.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;

        let now_ms = chrono::Utc::now().timestamp_millis();
        let alive_for_weeks = now_ms + 60 * 86_400_000;
        // Every copy's refresh token is good for two months. The ONLY thing separating them is
        // when each was last actually renewed.
        let cred = |token: &str, renewed: i64, grant: &str| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"{token}-r","expiresAt":{renewed},"refreshTokenExpiresAt":{alive_for_weeks}}},"mcpOAuth":{{"sync|gw":{{"accessToken":"{grant}"}}}}}}"#
            )
        };
        let put = |at: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, body).unwrap();
            at
        };
        // The box that refreshed most recently: it holds the token the rotation left standing.
        let winner = put(
            boxes.join("web-main/home/.claude/.credentials.json"),
            &cred(
                "skein-test-sk-current",
                now_ms + 5 * 3_600_000,
                "web-main-grant",
            ),
        );
        // Superseded twelve hours ago and none the wiser. This is the logged-out box.
        let stale = put(
            boxes.join("api-worker/home/.claude/.credentials.json"),
            &cred(
                "skein-test-sk-superseded",
                now_ms - 12 * 3_600_000,
                "api-worker-grant",
            ),
        );
        // And the sandbox's own copy, older still — the one `fleet-home` is written from, so a
        // fleet that stops here reports itself signed out with a working login two feet away.
        let canon = put(
            home.join(".claude/.credentials.json"),
            &cred(
                "skein-test-sk-ancient",
                now_ms - 19 * 3_600_000,
                "sandbox-grant",
            ),
        );

        let run = || run_heal(home, boxes);
        let healed = run();

        let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
        // **The fleet's own copy is left exactly as it was** — ISO-5. Every one of these files
        // claims two months of life and the only thing separating them is a number a box writes,
        // so on that number alone a box has just told skein what the fleet's login is. The
        // assertion is here rather than in its own test because it is the same run: the box that
        // lost the rotation is healed in the same tick that leaves `$HOME` alone.
        assert!(
            read(&canon).contains("skein-test-sk-ancient"),
            "a box's copy replaced the fleet's own on the strength of a field the box wrote: {}",
            read(&canon)
        );
        assert!(
            !healed.contains(&canon.display().to_string()),
            "the tick reported writing the fleet's copy: {healed}"
        );

        // The logged-out box, healed from its sibling — which is SKEIN-488 and is the direction
        // that keeps working.
        let got = read(&stale);
        assert!(
            got.contains("skein-test-sk-current"),
            "the logged-out box kept a credential the fleet has moved past — it claims two months \
             of life and has not been renewed since a sibling's refresh orphaned it: {got}"
        );
        assert!(
            !got.contains("skein-test-sk-superseded") && !got.contains("skein-test-sk-ancient"),
            "the logged-out box still carries the old token beside the new one: {got}"
        );
        // Its own identity at its own work-tracking gateway survives being healed. The donor's
        // must not travel.
        assert!(
            got.contains("api-worker-grant") && !got.contains("web-main-grant"),
            "the logged-out box was handed the donor's MCP grants instead of keeping its own: {got}"
        );
        assert!(
            healed.contains(&stale.display().to_string()),
            "the logged-out box was rewritten and the tick said nothing about it"
        );
        // The winner is not touched, and the copies age with the CREDENTIAL rather than with the
        // copy — without that a healed file outranks its own source the instant it is written and
        // the two trade places every minute for ever.
        assert!(read(&winner).contains("web-main-grant"));
        let mtime = |p: &std::path::Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(
            mtime(&stale),
            mtime(&winner),
            "the copy did not take the credential's age"
        );

        // And then it is quiet: "nothing to do" has to mean no write at all, not a write of the
        // same bytes, or the copies' ages move every minute.
        assert_eq!(
            run(),
            "",
            "the second pass wrote again with nothing left to do"
        );
        assert_eq!(mtime(&stale), mtime(&winner));
    }

    /// Nothing is moved when every copy is dead, or when every copy is alive.
    ///
    /// The two ways a reconciler goes wrong: inventing a login out of corpses, and churning files
    /// that were already fine — the second is what turns a periodic tick into a source of writes
    /// under a running agent.
    #[cfg(target_os = "linux")]
    #[test]
    fn healing_does_nothing_when_there_is_nothing_to_heal() {
        // `SKEIN_FLEET_ROOT` is process-wide; see the note in
        // `a_login_typed_inside_a_box_reaches_the_file_the_banner_reads`.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let home = home.as_ref() as &std::path::Path;
        let boxes = crate::testutil::tempdir();
        let boxes = boxes.as_ref() as &std::path::Path;
        let cred = |refresh: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","refreshTokenExpiresAt":{refresh}}}}}"#
            )
        };
        let put = |at: std::path::PathBuf, body: &str| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, body).unwrap();
            at
        };
        let run = || run_heal(home, boxes).trim().to_string();

        // Everything dead: there is nothing to spread, and spreading a corpse would make every box
        // look logged in and fail on the first call.
        put(home.join(".claude/.credentials.json"), &cred(1));
        let a = put(boxes.join("a/home/.claude/.credentials.json"), &cred(1));
        assert_eq!(run(), "", "something was copied when nothing was alive");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), cred(1));

        // Everything alive: no writes at all. A tick that rewrites healthy files is a tick that
        // touches a file a running agent is reading, for no reason.
        let future = 32_503_680_000_000i64;
        put(home.join(".claude/.credentials.json"), &cred(future));
        put(
            boxes.join("a/home/.claude/.credentials.json"),
            &cred(future),
        );
        assert_eq!(run(), "", "healthy credentials were rewritten");
    }

    /// **A box's login promoted over the fleet's copy is in the audit log, naming the box**
    /// (SKEIN-516) — and a heal between boxes, which is SKEIN-488's ordinary traffic, is not.
    ///
    /// Driven on output written by hand, so both kinds of line are read;
    /// `the_tick_keeps_the_login_it_elected_and_reports_the_box_it_came_from` drives the tick
    /// itself. The concrete change that fails it: delete the `reported` call in [`heal_told`], and
    /// the sink hears nothing.
    #[test]
    fn a_boxs_login_promoted_over_the_fleets_copy_is_reported_with_the_box() {
        let _env = crate::testutil::env_lock();
        let (_warden, _warden_home, heard) = crate::testutil::audit_sink();
        let wait = Duration::from_secs(3);
        let told = "/fleet/example/home/.claude/.credentials.json\n\
                    /sandbox-home/.claude/.credentials.json\n\
                    promoted\t/fleet/thing/home/.claude/.credentials.json\n";

        let written = heal_told(told, "/fleet/");
        assert_eq!(
            written,
            [
                "/fleet/example/home/.claude/.credentials.json",
                "/sandbox-home/.claude/.credentials.json",
            ],
            "the marker line was counted as a path the tick wrote"
        );
        let entries = crate::testutil::audit_entries(&heard, wait);
        assert_eq!(entries.len(), 1, "one promotion, one entry: {entries:?}");
        assert_eq!(entries[0]["operation"], "login-promoted");
        assert_eq!(
            entries[0]["what"],
            "promoted a box's login over the fleet's copy"
        );
        assert_eq!(entries[0]["detail"], "thing: .claude/.credentials.json");

        heal_told("/fleet/example/home/.claude/.credentials.json\n", "/fleet");
        let quiet = crate::testutil::audit_entries(&heard, wait);
        assert!(
            quiet.is_empty(),
            "a heal between boxes was reported: {quiet:?}"
        );
    }
}
