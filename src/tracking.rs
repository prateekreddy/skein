//! Work tracking: named connections to a `sync` gateway, and wiring one box to one of them.
//!
//! A gateway URL and the personal token that mints tokens at it are ONE thing — a token minted
//! with PAT `A` is only valid where `A` authenticates — so [`SyncConnection`] holds the pair and a
//! repo selects a whole connection rather than describing half of one.
//!
//! Provisioning is an explicit act: it spends a network round trip and mints a real credential.
//! The one thing here that runs on a tick is [`retry_pending_revocations`]: a token that a tracking
//! change or a destroyed box left unrevoked is tried again until its tracker answers (SKEIN-1333,
//! SKEIN-1351).

use crate::config::*;
use crate::place::located;
use crate::repos::{load_repos, repo_for_box, Repo};
use crate::sbx::{not_up, NotUp};
use crate::util::*;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// The `sync` gateway a box talks to — its connection's, or empty when it isn't tracked.
#[cfg(test)]
fn sync_gateway_for_box(name: &str) -> String {
    connection_for_box(name)
        .unwrap()
        .map(|c| c.gateway_url)
        .unwrap_or_default()
}

pub use crate::state::connections::SyncConnection;

#[cfg(test)]
pub(crate) fn connections_json() -> PathBuf {
    // state-paths: for tests that write the file by hand; `state::connections` reads it
    crate::state::home::connections(&crate::config::skein_home())
}

/// A connection's personal token, in its own 0600 file rather than `connections.json`.
///
/// That file is written 0644 and is the exact object the settings screen GETs, so a field there
/// would be handed to every browser tab that opens Settings. The cockpit only ever learns whether
/// a token is set.
pub(crate) fn connection_token_path(id: &str) -> PathBuf {
    connection_tokens_dir().join(id)
}

/// `$SKEIN_HOME/private/tokens/` (SKEIN-1152; `tokens/` at the top of `$SKEIN_HOME` before it).
fn connection_tokens_dir() -> PathBuf {
    crate::config::private_dir().join("tokens")
}

/// An id is a filename under `tokens/`, so it is checked like one — no separators, no dots, no
/// leading dash. A token written to a path a caller chose is a path traversal wearing a config
/// field's clothes.
pub(crate) fn valid_connection_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A connection's personal token, or `None` when unset.
///
/// A [`crate::secret::Secret`], because this is the PAT that mints and revokes every agent token in
/// the fleet: it goes into a child's environment and nowhere else, and the two places that do that
/// are the only ones that call [`crate::secret::Secret::expose`].
pub fn connection_token(id: &str) -> Option<crate::secret::Secret> {
    if !valid_connection_id(id) {
        return None;
    }
    crate::secret::read(&connection_token_path(id))
        .ok()
        .flatten()
}

/// Store (or, with an empty value, forget) a connection's personal token.
///
/// `token` arrives as a `&str` because that is how it arrives: typed into the cockpit and carried
/// in a request body. It becomes a [`crate::secret::Secret`] at the last possible moment, which is
/// also the moment it stops being printable.
pub fn set_connection_token(id: &str, token: &str) -> Result<(), String> {
    if !valid_connection_id(id) {
        return Err(format!("not a connection id: {id:?}"));
    }
    let path = connection_token_path(id);
    let token = token.trim();
    if token.is_empty() {
        return crate::secret::forget(&path);
    }
    // Whatever was refused was the old token: the next pass tries this one.
    lock_refused().remove(id);
    let dir = connection_tokens_dir();
    crate::secret::make_dir(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    crate::secret::write(&path, &crate::secret::Secret::new(token))
}

/// Every configured connection, in the order they were added: none when none was added yet, or a
/// sentence saying the list cannot be read.
///
/// **An unreadable list is an error and never "no connections"**, as [`load_repos`] has it: read as
/// empty, it took the tracker's address out of every repo's boxes and gave a new connection the id,
/// and so the token file, of one already there. A caller that acts refuses with the reason or leaves
/// what is there; one for which "none" is right says so where it asks.
pub fn load_connections() -> Result<Vec<SyncConnection>, String> {
    let list = read_connections().map_err(|why| {
        // Once per process: this is on the path of every board render, and a line per call buries
        // the one line that matters. Same shape as `config::load_config`'s warning.
        static TOLD: std::sync::Once = std::sync::Once::new();
        TOLD.call_once(|| {
            eprintln!(
                "skein: cannot read your work-tracking connections ({why}) — nothing that needs \
                 them goes on until that file reads, and skein will refuse to write over it. Fix \
                 or move the file."
            );
        });
        format!("skein cannot read your work-tracking connections ({why})")
    })?;
    Ok(list.unwrap_or_default())
}

/// The connection list, saying which of the three things it is: `Ok(None)` for a file nobody has
/// written yet, `Ok(Some(list))` for one that parses, `Err` for one that is there and unreadable.
///
/// The three used to be two, and the missing distinction is the one that costs a credential: a
/// connection carries the gateway a repo claims work through, and its token is minted against it.
fn read_connections() -> Result<Option<Vec<SyncConnection>>, String> {
    crate::state::connections::read(&skein_home())
}

/// Persist the connection list (pretty, atomic).
///
/// Refuses over a file it cannot read, for `config::save_config`'s reason: the caller was handed an
/// empty list for a file that is unparseable rather than absent, and writing that back drops every
/// connection in it — leaving the tokens on disk pointing at nothing anybody can name.
pub fn save_connections(list: &[SyncConnection]) -> Result<(), String> {
    read_connections().map_err(unreadable_refusal)?;
    crate::state::connections::write(&skein_home(), list)
}

/// Read, change, write the connection list — with the lock held across all three, and **refusing
/// on a file it cannot read**.
///
/// This was [`crate::state::locks::update_json`], whose read answers `T::default()` for a file that is
/// missing *and* for one that is unreadable. That is right for a fresh install and wrong here for
/// the reason SKEIN-347 gives for `repos.json`: `upsert_connection` pushes one connection onto what
/// the read handed it, so an unparseable file turns adding a gateway into deleting every other one,
/// and answers Ok. The lock and the atomic write are unchanged — only the reading of "empty" is.
fn update_connections<T>(
    f: impl FnOnce(&mut Vec<SyncConnection>) -> Result<T, String>,
) -> Result<T, String> {
    // The same lock file `update_json` would take, `.connections.json.lock` beside the file.
    crate::state::locks::hold(&crate::state::locks::connections(&skein_home()), || {
        let mut current = read_connections()
            .map_err(unreadable_refusal)?
            .unwrap_or_default();
        let out = f(&mut current)?;
        crate::state::connections::write(&skein_home(), &current)?;
        Ok(out)
    })
}

/// What skein says instead of destroying the connection list, in all three places that could.
fn unreadable_refusal(why: String) -> String {
    format!(
        "not saving over work-tracking connections skein cannot read ({why}). Saving now would \
         replace every connection in that file — the gateway each repo claims work through — with \
         a default nobody chose. Fix or move the file, then try again."
    )
}

/// A connection id from a gateway URL: its host, minus the `mcp.`/`api.` everyone's is called.
pub(crate) fn connection_slug(url: &str) -> String {
    let host = url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    let host = host
        .strip_prefix("mcp.")
        .or_else(|| host.strip_prefix("api."))
        .unwrap_or(host);
    let mapped: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug: String = mapped.trim_matches('-').chars().take(64).collect();
    if slug.is_empty() {
        "tracker".into()
    } else {
        slug
    }
}

/// `base`, or `base-2`, `base-3`… — whichever is free.
pub(crate) fn unique_connection_id(base: &str, taken: &[SyncConnection]) -> String {
    let free = |id: &str| !taken.iter().any(|c| c.id == id);
    if free(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| free(id))
        .unwrap_or_else(|| base.to_string())
}

/// Create or update a connection. `id: None` mints one from the URL's host.
///
/// `token: None` leaves whatever is stored alone — a blank field on a settings screen means "I came
/// here to change something else", never "forget my credential". Forgetting is its own act.
///
/// The gateway's address is not changed while a token it gave is held or waits to be revoked
/// ([`refuse_a_moved_gateway`]).
pub fn upsert_connection(
    id: Option<&str>,
    label: &str,
    gateway_url: &str,
    token: Option<&str>,
) -> Result<SyncConnection, String> {
    let url = gateway_base(gateway_url).to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("a gateway URL has to start with http:// or https://".into());
    }
    // Before the token is saved: an id taken for free would put it over another connection's.
    let list = load_connections()?;
    let id = match id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => {
            if !valid_connection_id(id) {
                return Err("a connection id is lowercase letters, digits and dashes".into());
            }
            id.to_string()
        }
        None => unique_connection_id(&connection_slug(&url), &list),
    };
    if let Some(now) = list.iter().find(|c| c.id == id) {
        refuse_a_moved_gateway(now, &url)?;
    }
    let label = {
        let l = label.trim();
        if l.is_empty() {
            connection_slug(&url)
        } else {
            l.chars().take(80).collect()
        }
    };
    let conn = SyncConnection {
        id: id.clone(),
        label,
        gateway_url: url,
    };
    // The token first: a connection listed as ready before its credential landed would send someone
    // to press Track work against a gateway that will refuse them.
    if let Some(t) = token {
        set_connection_token(&id, t)?;
    }
    // Read-modify-write under the lock, and the list is re-read there: `list` above was loaded to
    // work out the id and the label, and adding this connection onto that snapshot would drop any
    // connection added since.
    update_connections(|all: &mut Vec<SyncConnection>| {
        match all.iter_mut().find(|c| c.id == id) {
            Some(existing) => *existing = conn.clone(),
            None => all.push(conn.clone()),
        }
        Ok(())
    })?;
    Ok(conn)
}

/// **Why removing connection `id`, or forgetting its token, must not go ahead**, if it must not
/// (SKEIN-1944): the name the cockpit shows it by, its label or its id when it has none, has to be
/// typed. Checked by each route before [`remove_connection`] or [`forget_connection_token`], so a
/// call that did not carry it changes nothing. `act` is what the press does ("remove it").
pub fn connection_confirm_refused(id: &str, typed: Option<&str>, act: &str) -> Result<(), String> {
    let name = load_connections()?
        .into_iter()
        .find(|c| c.id == id)
        .map(|c| c.label.trim().to_string())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| id.to_string());
    crate::util::typed_confirmation(&name, typed, "the connection's name", act)
}

/// Forget a connection and its token.
///
/// Refused while any repo still selects it, naming them: silently untracking three repos to honour
/// one click is a bigger edit than the click asked for. `Ok(Some(warning))` when a token waiting
/// to be revoked at it could not be, and skein stops trying ([`settle_pending_before_forgetting`]).
pub fn remove_connection(id: &str) -> Result<Option<String>, String> {
    refuse_while_held(id, "removing the connection")?;
    let users: Vec<String> = load_repos()?
        .into_iter()
        .filter(|r| r.sync_connection == id)
        .map(|r| r.id)
        .collect();
    if !users.is_empty() {
        return Err(format!(
            "{} still {} it — point {} at another connection first",
            users.join(", "),
            if users.len() == 1 { "uses" } else { "use" },
            if users.len() == 1 {
                "that repo"
            } else {
                "those repos"
            },
        ));
    }
    if !load_connections()?.iter().any(|c| c.id == id) {
        return Err(format!("no work-tracking connection called {id:?}"));
    }
    let warning = settle_pending_before_forgetting(id, "the connection is removed")?;
    update_connections(|all: &mut Vec<SyncConnection>| {
        let before = all.len();
        all.retain(|c| c.id != id);
        match all.len() == before {
            true => Err(format!("no work-tracking connection called {id:?}")),
            false => Ok(()),
        }
    })?;
    let _ = set_connection_token(id, "");
    Ok(warning)
}

/// The connection a repo claims work through, if it has one.
pub fn connection_for_repo(repo: &Repo) -> Result<Option<SyncConnection>, String> {
    connection_called(repo.sync_connection.trim())
}

/// The connection `id`, if there is one. An empty id is none, whatever the list says.
pub(crate) fn connection_called(id: &str) -> Result<Option<SyncConnection>, String> {
    if id.is_empty() {
        return Ok(None);
    }
    Ok(load_connections()?.into_iter().find(|c| c.id == id))
}

/// The connection a box claims work through.
///
/// A box whose repo is registered gets that repo's answer, and "none selected" means not tracked —
/// an explicit setting, not a gap to fill in. A box belonging to *no* registered repo (skein's old
/// single-repo layout) falls back to the sole connection when there is exactly one, because then
/// there is nothing to guess. With two, guessing is how a token gets minted against the wrong
/// backlog.
///
/// A box's own answer, when it was given one at creation, overrides its repo's.
///
/// The repo-level setting is a *default*, and it was the only setting there was — so a box on a
/// tracked repo was tracked whether or not that made sense for the work, and the only way to say
/// otherwise was to change the setting for every box of that repo at once.
///
/// `Err` when its repo cannot be told and it has no answer of its own, or while that answer is there
/// and cannot be read: its repo's would then be a guess. And while the connections cannot be read.
pub fn connection_for_box(name: &str) -> Result<Option<SyncConnection>, String> {
    // By names read from directories too, so the name is minted here: one that is not a box's has
    // made no choice of its own.
    let own = Name::new(name).map_or(Ok(None), |name| box_tracking(&name))?;
    match own {
        // An empty override is not a missing one: it is "this box does not claim work".
        Some(chosen) => connection_called(&chosen),
        None => inherited_connection(name),
    }
}

/// The connection a box with no choice of its own claims through: its repo's, or the only one there
/// is when it has no repo, which a repo that cannot be told is not.
fn inherited_connection(name: &str) -> Result<Option<SyncConnection>, String> {
    match repo_for_box(name)? {
        Some(repo) => connection_for_repo(&repo),
        None => {
            let mut list = load_connections()?;
            Ok((list.len() == 1).then(|| list.remove(0)))
        }
    }
}

/// Where skein records which connection minted the work-tracking token a box holds (SKEIN-1333).
///
/// Written when the token lands in the box and removed when it is revoked. Without it, the only
/// answer to "where was this token minted" was the box's CURRENT connection, so a token minted at
/// a connection the box no longer uses could never be revoked: destroy sent its DELETE to the new
/// gateway, and a box set to "not tracked" kept a token that still claimed work.
fn box_minted_path(name: &str) -> Option<PathBuf> {
    valid_name(name).then(|| crate::state::boxes::tracking_minted(&skein_home(), name))
}

/// Where a box's token was minted and the agent it was minted for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Minted {
    connection: String,
    agent: String,
}

/// What a box's token was minted as, when skein minted one: the connection's id and, on the next
/// line, the agent, left out for one named by its box alone. Refused while the record is there and
/// cannot be read: taken as "no token", the one the box holds would never be revoked, and the record
/// naming its tracker would be written over or removed.
fn minted_or_why(name: &str) -> Result<Option<Minted>, String> {
    let Some(path) = box_minted_path(name) else {
        return Ok(None);
    };
    match fs::read_to_string(&path) {
        Ok(s) => {
            let mut lines = s.trim().lines().map(|line| line.trim().to_string());
            let connection = lines.next().unwrap_or_default();
            let agent = lines.next().unwrap_or_else(|| name.to_string());
            Ok((!connection.is_empty()).then_some(Minted { connection, agent }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "skein cannot read which tracker gave {name} its work-tracking token ({}: {e})",
            path.display()
        )),
    }
}

/// [`minted_or_why`] for a change that is refused while it fails, saying so.
fn minted_to_change(name: &str) -> Result<Option<Minted>, String> {
    minted_or_why(name).map_err(|why| {
        format!(
            "{why}, so it could not revoke that token. Nothing is changed; make that file readable \
             by the user skein runs as, then try again"
        )
    })
}

fn record_minted(name: &str, connection: &str, agent: &str) -> Result<(), String> {
    if agent == name {
        return write_minted(name, connection);
    }
    write_minted(name, &format!("{connection}\n{agent}"))
}

fn write_minted(name: &str, text: &str) -> Result<(), String> {
    let path = box_minted_path(name).ok_or_else(|| format!("unusable box name {name:?}"))?;
    let dir = path.parent().ok_or("no parent directory")?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    write_atomic(&path, dir, text.as_bytes())
}

/// Forget the record of the token `name` was given as `agent`, which is revoked or queued.
fn forget_minted(name: &str, agent: &str) {
    if let Some(path) = box_minted_path(name) {
        let _ = fs::remove_file(path);
    }
    if agent == name {
        no_old_name(name);
    }
}

/// What the record says of a box that holds no token by skein's own knowledge, read as none by
/// [`minted_or_why`]. A box with no record at all may be one wired up before skein kept it, and its
/// token is then looked for at its current connection ([`held_token`]).
const HOLDS_NONE: &str = "\n";

/// Record that skein knows of no token box `name` holds, so none is looked for: a box that came here
/// with a repo moved from another machine, where its name may be in use, or whose token was dealt
/// with when its repo moved away.
pub(crate) fn record_holds_none(name: &str) {
    if let Err(why) = write_minted(name, HOLDS_NONE) {
        eprintln!("skein: could not note that {name} holds no work-tracking token: {why}");
    }
    no_old_name(name);
}

/// Whether [`record_holds_none`] was the last word on `name`. A file a crash left empty is not.
fn recorded_as_none(name: &str) -> bool {
    box_minted_path(name)
        .and_then(|path| fs::read_to_string(path).ok())
        .is_some_and(|text| text == HOLDS_NONE)
}

/// The longest agent name the gateway takes (its `agent` field); it cuts one there too.
const AGENT_MAX: usize = 40;

/// What skein's agents are called at a gateway (SKEIN-2188): `$SKEIN_HOME/tracking-names`.
///
/// A gateway names a token by its agent under the Plane token's account, minting a name again
/// replaces its token, and revoking one asks nothing else. So two machines of one person that both
/// named a token by its box alone took each other's.
struct AgentNames {
    /// This skein's part of every name: random, saying nothing of the machine or the person. It is
    /// in the home and goes with a move of the whole skein, which `fence::fleet_id_here` does not:
    /// a new sandbox makes a new one of those.
    id: String,
    /// The boxes there were when the id was made that may hold a token named by the box alone.
    old: Vec<String>,
}

/// The names, `None` before the first was made: no agent has the id in its name then.
fn agent_names() -> Result<Option<AgentNames>, String> {
    let path = crate::state::home::tracking_names(&skein_home());
    let refuse = |why: &str| crate::state::locks::unreadable_refusal(&path, why);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(refuse(&e.to_string())),
    };
    let mut lines = text.lines().map(str::to_string);
    let id = lines
        .next()
        .filter(|id| id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| refuse("its first line is not an id"))?;
    Ok(Some(AgentNames {
        id,
        old: lines.collect(),
    }))
}

fn write_agent_names(names: &AgentNames) -> Result<(), String> {
    let path = crate::state::home::tracking_names(&skein_home());
    let dir = path.parent().ok_or("no parent directory")?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let mut text = format!("{}\n", names.id);
    for name in &names.old {
        text.push_str(&format!("{name}\n"));
    }
    write_atomic(&path, dir, text.as_bytes())
}

/// The names, made the first time they are asked for: at the server's start, or by a wiring before
/// it. The boxes that may hold a token of the old name are noted with the id, so each is retired by
/// that name, and no box made later ever is.
pub fn settle_agent_names() -> Result<(), String> {
    names_here().map(drop)
}

fn names_here() -> Result<AgentNames, String> {
    if let Some(names) = agent_names()? {
        return Ok(names);
    }
    crate::state::locks::hold(&crate::state::locks::tracking_names(&skein_home()), || {
        if let Some(names) = agent_names()? {
            return Ok(names);
        }
        let mut old = boxes_kept()?;
        old.retain(|name| {
            valid_name(name)
                && match minted_or_why(name) {
                    Ok(None) => {
                        !recorded_as_none(name) && !matches!(connection_for_box(name), Ok(None))
                    }
                    _ => true,
                }
        });
        let names = AgentNames {
            id: format!("{:08x}", crate::util::unguessable() as u32),
            old,
        };
        write_agent_names(&names)?;
        Ok(names)
    })
}

/// Box `name` holds no token named by the box alone any more.
fn no_old_name(name: &str) {
    let listed = |names: &AgentNames| names.old.iter().any(|old| old == name);
    if !agent_names().is_ok_and(|names| names.as_ref().is_some_and(listed)) {
        return;
    }
    let lock = crate::state::locks::tracking_names(&skein_home());
    let done = crate::state::locks::hold(&lock, || {
        let Some(mut names) = agent_names()? else {
            return Ok(());
        };
        names.old.retain(|old| old != name);
        write_agent_names(&names)
    });
    if let Err(why) = done {
        eprintln!("skein: could not note that {name}'s old work-tracking token is gone: {why}");
    }
}

/// The agent box `name` is at a gateway: the box's name, then this skein's id. A name too long for
/// that, or one the gateway would write otherwise, is cut and told apart by a hash of the whole.
fn agent_of(name: &str, id: &str) -> String {
    let plain = format!("{name}.{id}");
    if plain.len() <= AGENT_MAX && plain == plain.to_lowercase() && valid_name(&plain) {
        return plain;
    }
    let mut hash = crate::util::Sha256::new();
    hash.update(name.as_bytes());
    let hash: String = hash.finish()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let room = AGENT_MAX - hash.len() - id.len() - 2;
    let start: String = name.to_lowercase().chars().take(room).collect();
    format!("{start}-{hash}.{id}")
}

/// Every box skein keeps something for, by name and sorted. `Err` when they cannot be listed, which
/// is not that there are none.
fn boxes_kept() -> Result<Vec<String>, String> {
    let root = crate::state::boxes::root(&skein_home());
    let cannot =
        |e: std::io::Error| format!("skein cannot list its boxes ({}: {e})", root.display());
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(cannot(e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        names.extend(
            entry
                .map_err(cannot)?
                .file_name()
                .to_str()
                .map(str::to_string),
        );
    }
    names.sort();
    Ok(names)
}

/// Every box holding a token minted at `connection`, by name and sorted — what a connection must
/// not be forgotten under, because its Plane token is the only thing that can revoke theirs.
/// `Err` while the boxes cannot be listed or one's record cannot be read, since that box may be one
/// of them.
fn boxes_holding_tokens_from(connection: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for name in boxes_kept().map_err(|why| format!("{why}, so nothing is changed. Try again"))? {
        if minted_to_change(&name)?.is_some_and(|m| m.connection == connection) {
            names.push(name);
        }
    }
    Ok(names)
}

/// The refusal for forgetting a connection, or its Plane token, while boxes hold tokens from it.
fn refuse_while_held(id: &str, what: &str) -> Result<(), String> {
    let holders = boxes_holding_tokens_from(id)?;
    if holders.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} still {} a work-tracking token from {id}, and {what} would leave no way to revoke it. \
         Set {} work tracking to another connection or to not tracked first — that revokes the \
         token — then try again",
        holders.join(", "),
        if holders.len() == 1 { "holds" } else { "hold" },
        if holders.len() == 1 { "its" } else { "their" },
    ))
}

/// The refusal for giving connection `now` another gateway address while a token the gateway at its
/// present one gave is held by a box or waits to be revoked. skein notes only which connection a
/// token is from, so the revocation would go to the new address, and a gateway there that knows no
/// such agent reads as nothing left to revoke.
fn refuse_a_moved_gateway(now: &SyncConnection, url: &str) -> Result<(), String> {
    let old = gateway_base(&now.gateway_url);
    if old.is_empty() || old == url {
        return Ok(());
    }
    let mut names = boxes_holding_tokens_from(&now.id)?;
    names.extend(
        pending_revocations()?
            .into_iter()
            .filter(|left| left.connection == now.id)
            .map(|left| left.name),
    );
    names.sort();
    names.dedup();
    if names.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the gateway at {old} gave {} a work-tracking token that is not revoked yet, and only that \
         gateway can revoke it, so its address is not changed. Add the new address as another \
         connection, and choose that one for the repos and boxes that use this one",
        names.join(", ")
    ))
}

/// Forget one connection's stored Plane token, keeping the connection — refused while a box holds a
/// token that only this Plane token can revoke (SKEIN-1333). `Ok(Some(warning))` as
/// [`remove_connection`] gives it.
pub fn forget_connection_token(id: &str) -> Result<Option<String>, String> {
    refuse_while_held(id, "forgetting its Plane token")?;
    let warning = settle_pending_before_forgetting(id, "its Plane token is forgotten")?;
    set_connection_token(id, "")?;
    Ok(warning)
}

/// Where skein keeps the revocations that a tracking change (SKEIN-1333) or a destroy (SKEIN-1351)
/// could not make, one `<box> <connection> <agent>` per line, the agent left out for a token named by
/// its box alone. Host-only: in `$SKEIN_HOME` itself, which no box is given, and
/// not under `boxes/<name>/`, so a box destroyed meanwhile does not take its pending revocation
/// with it.
fn pending_revocations_path() -> PathBuf {
    crate::state::home::tracking_revocations(&crate::config::skein_home())
}

/// A token still to be revoked: the box it was given, the connection that minted it, and the agent it
/// was minted for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub name: String,
    pub connection: String,
    pub agent: String,
}

/// Every revocation still waiting, in the order they were queued.
///
/// `Err` when the file is there and cannot be read, a line that is not an entry included: each entry
/// is a token still live at its tracker, and one dropped here is never revoked.
pub fn pending_revocations() -> Result<Vec<Waiting>, String> {
    let path = pending_revocations_path();
    let refuse = |why: &str| crate::state::locks::unreadable_refusal(&path, why);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(refuse(&e.to_string())),
    };
    text.lines()
        .map(str::trim)
        .enumerate()
        .filter(|(_, l)| !l.is_empty())
        .map(|(n, l)| {
            let (name, connection, agent) = match l.split(' ').collect::<Vec<_>>()[..] {
                [name, connection] => (name, connection, name),
                [name, connection, agent] => (name, connection, agent),
                _ => ("", "", ""),
            };
            if !valid_name(name) || !valid_connection_id(connection) || !valid_name(agent) {
                return Err(refuse(&format!(
                    "line {} is not a box, a connection and an agent",
                    n + 1
                )));
            }
            Ok(waiting(name, connection, agent))
        })
        .collect()
}

fn waiting(name: &str, connection: &str, agent: &str) -> Waiting {
    Waiting {
        name: name.to_string(),
        connection: connection.to_string(),
        agent: agent.to_string(),
    }
}

/// Change the pending list under its lock, and write it back.
fn update_pending<T>(f: impl FnOnce(&mut Vec<Waiting>) -> T) -> Result<T, String> {
    update_pending_then(f, || ())
}

/// [`update_pending`], with `then` run once the list is written and before the lock is let go.
fn update_pending_then<T>(
    f: impl FnOnce(&mut Vec<Waiting>) -> T,
    then: impl FnOnce(),
) -> Result<T, String> {
    let path = pending_revocations_path();
    let dir = path.parent().ok_or("no parent directory")?.to_path_buf();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let lock = crate::state::locks::tracking_revocations(&skein_home());
    crate::state::locks::hold(&lock, || {
        let mut list = pending_revocations()?;
        let out = f(&mut list);
        let line = |w: &Waiting| match w.agent == w.name {
            true => format!("{} {}\n", w.name, w.connection),
            false => format!("{} {} {}\n", w.name, w.connection, w.agent),
        };
        let body: String = list.iter().map(line).collect();
        write_atomic(&path, &dir, body.as_bytes())?;
        then();
        Ok(out)
    })
}

/// Queue the token `connection` gave `name` as `agent` for revocation, once, and forget the box's
/// record of it.
///
/// Both under the queue's lock (SKEIN-2065): a retry drops an entry whose box still has the record,
/// so one that ran between the two would leave the token in neither. The record is kept when the
/// queue cannot be written.
fn queue_revocation(name: &str, connection: &str, agent: &str) -> Result<(), String> {
    queue_then(name, connection, agent, || forget_minted(name, agent))
}

/// Queue a token for revocation, once, with `then` as [`update_pending_then`] runs it.
fn queue_then(
    name: &str,
    connection: &str,
    agent: &str,
    then: impl FnOnce(),
) -> Result<(), String> {
    update_pending_then(
        |list| {
            let entry = waiting(name, connection, agent);
            if !list.contains(&entry) {
                list.push(entry);
            }
        },
        then,
    )
}

fn drop_pending(name: &str, connection: &str, agent: &str) -> Result<(), String> {
    let entry = waiting(name, connection, agent);
    update_pending(|list| list.retain(|w| *w != entry))
}

/// Whether the token `connection` gave `name` as `agent` is still in the queue. A queue that cannot
/// be read is one nothing has been taken from.
fn still_waiting(name: &str, connection: &str, agent: &str) -> bool {
    pending_revocations().map_or(true, |list| {
        list.contains(&waiting(name, connection, agent))
    })
}

/// [`drop_pending`] for a box that holds a token of that agent from that connection again, which is
/// asked under the lock: the record may be of the very token being queued ([`queue_revocation`]).
fn drop_pending_if_held(entry: &Waiting) -> Result<(), String> {
    update_pending(|list| {
        if minted_or_why(&entry.name).is_ok_and(|held| held.is_some_and(|m| entry.is(&m))) {
            list.retain(|w| w != entry);
        }
    })
}

impl Waiting {
    /// Whether `held`, a token this entry's box holds, is at the name this entry would revoke.
    fn is(&self, held: &Minted) -> bool {
        self.connection == held.connection && self.agent == held.agent
    }
}

/// Try every pending revocation once, and say which went through. Run on a tick by the server.
///
/// A failure is silent and blocks nothing: the person was told when the box was changed or destroyed,
/// and the entry stays for the next pass. Two failures are not an outage:
///
/// * The tracker refuses the connection's own Plane token. No retry can work until the person saves
///   a new one, so it is kept for the Inbox to say, once, as one row ([`refused_revocations`]); the
///   entry stays, and the first pass with a token the tracker takes revokes it.
/// * The tracker has no such agent under that Plane token. There is nothing left to try, as after the
///   person revoked it by hand, so the entry is dropped.
///
/// Neither the box nor its repo is needed: an entry names the box's agent and the connection, which
/// holds the gateway and the Plane token. An entry for a box that holds a token of that agent from that
/// same connection again (it was wired up there since) is dropped untried, because the gateway names a token by
/// its agent, and the revocation would retire the token the box is using now. One for a box whose
/// record cannot be read is left for a later pass, for the same reason. `Err` while the queue cannot
/// be read.
///
/// One named by its box alone, whose repo has moved to another machine, is left, and never tried: the
/// box there may be using that agent ([`moved_away`]). A gateway that did not answer is asked nothing more in this
/// pass ([`Silent`]).
pub fn retry_pending_revocations() -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    let mut refused = std::collections::BTreeSet::new();
    let mut silent = Silent::default();
    for entry in pending_revocations()? {
        // Not beside a wiring of the box, whose record says it was given a newer token.
        let done = alone_with_token(&entry.name, || retry_one(&entry, &mut refused, &mut silent));
        said.extend(done);
    }
    *lock_refused() = refused;
    Ok(said)
}

/// Try one pending revocation for [`retry_pending_revocations`]: what to say of it once it is off the
/// queue. A connection whose Plane token is refused is added to `refused`, and not asked again.
fn retry_one(
    entry: &Waiting,
    refused: &mut std::collections::BTreeSet<String>,
    silent: &mut Silent,
) -> Option<String> {
    let Waiting {
        name,
        connection,
        agent,
    } = entry;
    // The pass listed the queue before it was alone with the box: a wiring since has settled this
    // entry, and its token would be the one revoked.
    if !still_waiting(name, connection, agent) || moved_away(name, agent) != Ok(false) {
        return None;
    }
    if minted_or_why(name).ok()?.is_some_and(|m| entry.is(&m)) {
        let _ = drop_pending_if_held(entry);
        return None;
    }
    // A list that cannot be read leaves the entry waiting, as a tracker that does not answer does.
    let conn = connection_called(connection).ok()??;
    if refused.contains(connection) {
        return None;
    }
    let done = match silent.revoke_at(agent, &conn, true) {
        Ok(()) => format!("revoked the work-tracking token {connection} gave {name}, on a retry"),
        Err(NotRevoked::NoSuchAgent(_)) => format!(
            "stopped trying to revoke the work-tracking token {connection} gave {name}: that \
             tracker has no active agent {agent} under the connection's Plane token"
        ),
        Err(NotRevoked::TokenRefused(_)) => {
            refused.insert(connection.to_string());
            return None;
        }
        Err(NotRevoked::NoAnswer(_) | NotRevoked::NotNow(_)) => return None,
    };
    drop_pending(name, connection, agent).ok().map(|()| done)
}

/// The connections whose own Plane token the tracker refused on the last retry. Kept in the server's
/// memory alone: its first pass after a start asks again.
fn lock_refused() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<String>> {
    static REFUSED: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    REFUSED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Old tokens skein cannot revoke because their tracker refuses the connection's own Plane token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedRevocations {
    pub connection: String,
    pub label: String,
    /// The boxes the tokens were minted for.
    pub boxes: Vec<String>,
    /// The agents they are at the tracker.
    pub agents: Vec<String>,
}

/// What only the person can move on: one entry per connection whose Plane token was refused on the
/// last retry while revocations wait there. Gone once a new token is saved for it, once nothing waits
/// there, or once the connection is removed.
pub fn refused_revocations() -> Vec<RefusedRevocations> {
    let refused = lock_refused().clone();
    if refused.is_empty() {
        return Vec::new();
    }
    // A queue that cannot be read fails the `revocations` reconciler, which says so.
    let pending = pending_revocations().unwrap_or_default();
    // Nor can one that cannot be read be given a new token, which is what this asks for.
    load_connections()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| refused.contains(&c.id))
        .filter_map(|c| {
            let (boxes, agents): (Vec<String>, Vec<String>) = pending
                .iter()
                .filter(|w| w.connection == c.id)
                .map(|w| (w.name.clone(), w.agent.clone()))
                .unzip();
            (!boxes.is_empty()).then_some(RefusedRevocations {
                connection: c.id,
                label: c.label,
                boxes,
                agents,
            })
        })
        .collect()
}

/// Queue the token each of `departed` still has on record, and forget the record (SKEIN-1351): the
/// server's start, over the boxes that are gone (`fleet::departed_box_names`). Such a record blocks
/// its connection's removal for a box nobody can move off it. One line per box for the log.
///
/// A destroy queues its box's token itself ([`destroyed_token`]), so these are the ones it could not
/// queue, and those of an older skein.
///
/// A record that cannot be read or queued is left for the next start. So is one from a connection
/// skein no longer has: nothing can revoke that token here, and the record blocks nothing.
pub fn queue_departed_tokens(departed: &[String]) -> Vec<String> {
    let mut said = Vec::new();
    for name in departed {
        let queued = match minted_or_why(name) {
            Ok(None) => continue,
            Ok(Some(Minted {
                connection: at,
                agent,
            })) if connection_is_gone(&at) => Err(format!(
                "it is from the {at} connection, which skein no longer has. Revoke the agent {agent} \
                 at that tracker by hand"
            )),
            Ok(Some(m)) => queue_revocation(name, &m.connection, &m.agent).map(|()| m.connection),
            Err(why) => Err(why),
        };
        said.push(match queued {
            Ok(at) => {
                format!("the work-tracking token {at} gave departed box {name} will be revoked")
            }
            Err(why) => format!(
                "the work-tracking token of departed box {name} was not queued to be revoked: {why}"
            ),
        });
    }
    said
}

/// Whether skein has no connection `id`. `false` while the connections cannot be read.
fn connection_is_gone(id: &str) -> bool {
    read_connections().is_ok_and(|list| !list.unwrap_or_default().iter().any(|c| c.id == id))
}

/// A work-tracking token that was not revoked: whose it is and why.
#[derive(Debug)]
pub(crate) struct LeftToken {
    /// The connection to try again at; `None` when skein cannot tell, or no longer has it.
    connection: Option<String>,
    /// skein has a record of minting it. Without one the token is a guess from the box's current
    /// connection, made for a box wired up before skein kept the record.
    recorded: bool,
    /// Its agent at the tracker.
    agent: String,
    why: NotRevoked,
}

impl LeftToken {
    /// What is left to say to the person who destroyed the box, if anything, given whether its token
    /// was `queued` to be tried again ([`destroyed_token`]).
    fn hand_on(self, name: &str, queued: Result<(), String>) -> Option<String> {
        let LeftToken {
            connection,
            recorded,
            agent,
            why,
        } = self;
        let by_hand = format!("revoke the agent {agent} at that tracker by hand");
        let could_not = format!("its work-tracking token could not be revoked ({why})");
        let Some(at) = connection else {
            return Some(format!(
                "{could_not}, and skein cannot try again. To be sure, {by_hand}"
            ));
        };
        // Settled meanwhile by a retry, or by the wiring of a new box of the name.
        let entry = waiting(name, &at, &agent);
        if queued.is_ok() && pending_revocations().is_ok_and(|list| !list.contains(&entry)) {
            return None;
        }
        if let NotRevoked::NoSuchAgent(_) = why {
            settled(name, &at, &agent, &queued);
            // A box never wired up had no token: nothing is left, and nothing to say.
            return recorded.then(|| {
                format!(
                    "{could_not}. If it was revoked there already, nothing is left to do. If the \
                     {at} connection's Plane token has since changed to another account's, {by_hand}"
                )
            });
        }
        if let Err(e) = queued {
            return Some(format!(
                "{could_not}, and skein could not note it to try again ({e}). To be sure, {by_hand}"
            ));
        }
        Some(match why {
            NotRevoked::TokenRefused(_) => format!(
                "{could_not}. Save a new Plane token for the {at} connection in Settings → Work \
                 tracking and skein revokes it by itself, or {by_hand}"
            ),
            _ => format!(
                "{could_not}. skein will try again by itself when that tracker answers; to be sure \
                 now, {by_hand}"
            ),
        })
    }
}

/// Why a token was not revoked, which decides whether trying again can help. It reads as the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NotRevoked {
    /// The gateway has no active agent of that name owned by the Plane token's account.
    NoSuchAgent(String),
    /// The connection's own Plane token was refused, or it has none.
    TokenRefused(String),
    /// The gateway could not be reached, or did not answer in time.
    NoAnswer(String),
    /// Anything else: the gateway is busy, or answered as something other than a gateway.
    NotNow(String),
}

impl std::fmt::Display for NotRevoked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (NotRevoked::NoSuchAgent(why)
        | NotRevoked::TokenRefused(why)
        | NotRevoked::NoAnswer(why)
        | NotRevoked::NotNow(why)) = self;
        f.write_str(why)
    }
}

/// The gateways that did not answer while several tokens are revoked one after another, each with
/// why: one is asked once, not once a token, since each question waits to its time limit.
#[derive(Default)]
struct Silent(std::collections::BTreeMap<String, String>);

impl Silent {
    /// [`revoke_at`], unless its gateway has already not answered.
    fn revoke_at(
        &mut self,
        agent: &str,
        conn: &SyncConnection,
        recorded: bool,
    ) -> Result<(), NotRevoked> {
        let gateway = gateway_base(&conn.gateway_url);
        if let Some(why) = self.0.get(gateway) {
            return Err(NotRevoked::NoAnswer(why.clone()));
        }
        let done = revoke_at(agent, conn, recorded);
        if let Err(NotRevoked::NoAnswer(why)) = &done {
            self.0.insert(gateway.to_string(), why.clone());
        }
        done
    }
}

/// **Whether the token of `agent`, given to box `name`, may be one the box has on another machine**
/// (SKEIN-2169): its repo has moved there and arrived, and the token is named by the box alone. The
/// gateway names a token by its agent, so the box there, wired up under the same account by a skein
/// that named it so, holds the token a revocation from here would retire, and none is made. A name
/// with this skein's id in it is no other machine's ([`agent_of`]). `Err` while the repo list cannot
/// be read, and then nothing is asked either.
fn moved_away(name: &str, agent: &str) -> Result<bool, String> {
    Ok(agent == name && repo_moved(name)?)
}

/// Whether box `name`'s repo has moved to another machine and arrived there.
fn repo_moved(name: &str) -> Result<bool, String> {
    Ok(repo_for_box(name)?
        .and_then(|repo| repo.moving)
        .is_some_and(|on| on.arrived))
}

/// Every box of repo `repo` that skein keeps something for, and every one gone that has a token in
/// the queue.
fn boxes_with_tokens(repo: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let queued = pending_revocations()?.into_iter().map(|w| w.name);
    for name in boxes_kept()?.into_iter().chain(queued) {
        if repo_for_box(&name)?.is_some_and(|r| r.id == repo) {
            names.push(name);
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Whether there is a box `name` here, not only what a deleted one leaves.
fn is_here(name: &str) -> bool {
    crate::place::shared_record(name).is_some() || PathBuf::from(fleet_root()).join(name).is_dir()
}

/// [`held_token`] for a box whose repo moved: a token skein has no record of is looked for only
/// where there is a box.
fn held_by_moved(name: &str) -> Result<Option<HeldToken>, LeftToken> {
    let held = held_token(name)?;
    Ok(held.filter(|held| held.recorded || is_here(name)))
}

/// **Revoke what the boxes of `repo` hold, as its arrival on another machine is recorded** and
/// before that machine is told (`repos::record_arrival`): none of its boxes has started there, so
/// none has a token there yet. One that could not be revoked waits in the queue, unless it is named by
/// its box alone: that one stays where it is noted, nothing asks for it again ([`moved_away`]), and
/// [`left_by_move`] names it.
pub(crate) fn revoke_for_arrival(repo: &str) {
    let names = match boxes_with_tokens(repo) {
        Ok(names) => names,
        Err(why) => return eprintln!("skein: no work-tracking token of {repo} was revoked: {why}"),
    };
    let mut silent = Silent::default();
    for name in names {
        alone_with_token(&name, || revoke_all_of(&name, &mut silent));
    }
}

/// Revoke the token box `name` holds and each of its own in the queue, for [`revoke_for_arrival`].
fn revoke_all_of(name: &str, silent: &mut Silent) {
    let none_left = match held_by_moved(name) {
        Ok(None) => true,
        Ok(Some(HeldToken {
            conn,
            recorded,
            agent,
        })) => match silent.revoke_at(&agent, &conn, recorded) {
            Ok(()) => true,
            // No record of one and none there: it never had one.
            Err(NotRevoked::NoSuchAgent(_)) => !recorded || agent != name,
            Err(_) if agent != name => queue_revocation(name, &conn.id, &agent).is_ok(),
            Err(_) => false,
        },
        Err(_) => false,
    };
    if none_left && is_here(name) {
        record_holds_none(name);
    }
    // Best effort: what cannot be revoked now stays queued.
    let conns = load_connections().unwrap_or_default();
    for Waiting {
        connection: at,
        agent,
        ..
    } in pending_revocations()
        .unwrap_or_default()
        .into_iter()
        .filter(|w| w.name == name)
    {
        let Some(conn) = conns.iter().find(|c| c.id == at) else {
            continue;
        };
        if let Ok(()) | Err(NotRevoked::NoSuchAgent(_)) = silent.revoke_at(&agent, conn, true) {
            let _ = drop_pending(name, &at, &agent);
        }
    }
}

/// Whether a token given here to box `name`, and named by the box alone, may still be live: on record
/// or in the queue. One with this skein's id in its name is revoked from here whatever moved.
fn may_be_live(name: &str) -> bool {
    pending_revocations().is_ok_and(|list| list.iter().any(|w| w.name == name && w.agent == name))
        || match held_by_moved(name) {
            Ok(None) => false,
            Ok(Some(held)) => held.agent == name,
            Err(left) => left.agent == name,
        }
}

/// What the person has to know of the tokens of `names`, which skein leaves as they are because
/// their repo moved.
fn if_not_wired_there(names: &[String]) -> String {
    let all = crate::util::and_list(names);
    match names {
        [one] => format!(
            "{one} may use that agent on the machine its repo moved to. If it is not wired up \
             there, revoke the agent {one} at its tracker by hand"
        ),
        _ => format!(
            "{all} may use those agents on the machine their repo moved to. Revoke by hand, at its \
             tracker, the agent of each that is not wired up there"
        ),
    }
}

fn left_as_is(names: &[String]) -> String {
    let (tokens, are) = match names {
        [_] => ("token", "it is"),
        _ => ("tokens", "they are"),
    };
    format!(
        "skein left any work-tracking {tokens} given here to {} as {are}, since {}",
        crate::util::and_list(names),
        if_not_wired_there(names)
    )
}

/// **What is left to say of the tokens of repo `repo`, which moved to another machine**: the boxes
/// that may still hold one given here, which skein does not ask for again. `None` when none does.
/// Read from the records each time, so it is as true of a move an earlier skein recorded and of one
/// cut short while its tokens were being revoked.
pub fn left_by_move(repo: &str) -> Option<String> {
    let names = match boxes_with_tokens(repo) {
        Ok(names) => names,
        Err(why) => {
            return Some(format!(
                "skein cannot tell which boxes of {repo} still hold a work-tracking token given \
                 here ({why})."
            ))
        }
    };
    let left: Vec<String> = names.into_iter().filter(|n| may_be_live(n)).collect();
    (!left.is_empty()).then(|| format!("{}.", left_as_is(&left)))
}

/// Forget what skein holds of box `name`'s tokens named by the box alone and ask the gateway nothing,
/// for a box whose repo moved away. Answers whether one may still be live. A token with this skein's id
/// in its name is queued to be revoked, and its record is kept when it cannot be.
fn let_go(name: &str) -> bool {
    let live = may_be_live(name);
    let own = minted_or_why(name).ok().flatten();
    match own.filter(|m| m.agent != name) {
        Some(m) => match queue_revocation(name, &m.connection, &m.agent) {
            Ok(()) => record_holds_none(name),
            Err(why) => eprintln!("skein: {name}'s work-tracking token was not queued: {why}"),
        },
        None => record_holds_none(name),
    }
    if let Err(why) = update_pending(|list| list.retain(|w| w.name != name || w.agent != name)) {
        eprintln!("skein: {name}'s old work-tracking tokens stay queued to be revoked: {why}");
    }
    live
}

/// [`let_go`] for a box deleted with the copy a move left here, and what is left to say of it.
pub(crate) fn let_go_of_deleted(name: &str) -> Option<String> {
    let live = let_go(name);
    if !matches!(minted_or_why(name), Ok(Some(_))) {
        forget_minted(name, name);
    }
    live.then(|| left_as_is(&[name.to_string()]))
}

/// The boxes of moved repo `repo` that may still have a token given here, `boxes` left out: deleted
/// before it moved.
pub(crate) fn others_with_tokens(repo: &str, boxes: &[String]) -> Vec<String> {
    let mut names = boxes_with_tokens(repo).unwrap_or_default();
    names.retain(|name| !boxes.contains(name) && may_be_live(name));
    names
}

/// **The boxes of `repo`, brought back from the machine it moved to, hold no token skein knows of**
/// (`repos::bring_back`): one given before the move is revoked, or replaced there, and its name may
/// be in use there still. Answers what to say of it, when any of them claims work through a tracker.
pub(crate) fn let_go_of_brought_back(repo: &str) -> Result<Option<String>, String> {
    let (mut again, mut live) = (Vec::new(), Vec::new());
    for name in boxes_with_tokens(repo)? {
        let here = is_here(&name);
        let tracked = !matches!(connection_for_box(&name), Ok(None));
        if let_go(&name) {
            live.push(name.clone());
        }
        if here && tracked {
            again.push(name);
        }
    }
    let mut said = Vec::new();
    if !again.is_empty() {
        let one = again.len() == 1;
        said.push(format!(
            "A work-tracking token given before the move may no longer work: wire {} up again in \
             {} own settings to claim work here.",
            crate::util::and_list(&again),
            if one { "its" } else { "their" },
        ));
    }
    if !live.is_empty() {
        said.push(format!(
            "skein did not revoke any given to {}: revoke the agent of each that is wired up on \
             neither machine at its tracker by hand.",
            crate::util::and_list(&live)
        ));
    }
    Ok((!said.is_empty()).then(|| said.join(" ")))
}

/// Before a connection or its Plane token is forgotten, try the revocations still waiting there
/// while its token can still make them, and stop waiting on the rest.
///
/// **A pending revocation does not block the removal**, unlike a box that holds a token from the
/// connection now: that box can be moved first, which revokes its token, but a revocation the
/// tracker keeps refusing would hold the connection for ever. So each is tried once, now; the ones
/// that fail are dropped from the queue, and the warning names each box, so the person can revoke
/// it by hand, which is all skein could still have done.
fn settle_pending_before_forgetting(id: &str, because: &str) -> Result<Option<String>, String> {
    let mut left = pending_revocations()?;
    left.retain(|w| w.connection == id);
    if left.is_empty() {
        return Ok(None);
    }
    let conn = connection_called(id)?;
    let (mut names, mut agents, mut whys) = (Vec::new(), Vec::new(), Vec::new());
    let mut silent = Silent::default();
    for Waiting { name, agent, .. } in left {
        let tried = alone_with_token(&name, || match (&conn, moved_away(&name, &agent)) {
            // Settled by a wiring since the queue was listed.
            _ if !still_waiting(&name, id, &agent) => Ok(()),
            (None, _) => Err("the connection is gone".to_string()),
            (_, Err(why)) => Err(why),
            (_, Ok(true)) => Err(
                "its repo moved to another machine, where the box may be using \
                                  that agent: revoke it only if it is not wired up there"
                    .to_string(),
            ),
            (Some(conn), Ok(false)) => silent
                .revoke_at(&agent, conn, true)
                .map_err(|why| why.to_string()),
        });
        if let Err(why) = tried {
            whys.push(format!("{name}: {why}"));
            names.push(name);
            agents.push(agent);
        }
    }
    update_pending(|list| list.retain(|w| w.connection != id))?;
    if names.is_empty() {
        return Ok(None);
    }
    let many = names.len() > 1;
    Ok(Some(format!(
        "the old work-tracking {} {id} gave {} could not be revoked ({}), and skein stops trying \
         now that {because}. To be sure, revoke the {} {} there by hand.",
        if many { "tokens" } else { "token" },
        names.join(", "),
        whys.join("; "),
        if many { "agents" } else { "agent" },
        agents.join(", "),
    )))
}

/// Revoke `minted`, the token `name` holds, or queue it to be tried again (SKEIN-1333, SKEIN-1753).
///
/// `Ok(None)` when it was revoked. `Ok(Some(what))` when it was not, what became of it in words that
/// follow "the token", and the record of it is dropped so the box no longer reads as holding it: it
/// could not be, and is queued; or the box's repo moved away, and it is not asked for
/// ([`moved_away`]). `Err` only when it could not even be queued, since then nothing would try again;
/// `unchanged` says what the caller then leaves alone. The one place a token is retired on a change,
/// so a box's own choice, its repo's connection and a wiring at another connection cannot word or
/// order it differently.
fn retire_minted(
    name: &str,
    minted: &Minted,
    unchanged: &str,
    silent: &mut Silent,
) -> Result<Option<String>, String> {
    let Minted { connection, agent } = minted;
    if moved_away(name, agent).map_err(|why| format!("{why}, so {unchanged}"))? {
        let there = if_not_wired_there(&[name.to_string()]);
        return Ok(let_go(name).then(|| format!("is left as it is, since {there}.")));
    }
    let Err(why) = revoke_held(name, silent) else {
        return Ok(None);
    };
    queue_revocation(name, connection, agent).map_err(|e| {
        format!(
            "{name} holds a work-tracking token from {connection} that could not be revoked ({why}), \
             and skein could not note it to try again ({e}), so {unchanged}. Try again once that \
             tracker answers"
        )
    })?;
    Ok(Some(format!(
        "could not be revoked ({why}). skein will try again when that tracker answers; to be sure \
         now, revoke the agent {agent} there by hand."
    )))
}

/// What became of the tokens a repo's boxes held when its connection changed (SKEIN-1753), in words
/// for the repo's page: `said` names the boxes whose old token was revoked (empty when none was),
/// and each warning a box whose token could not be and is queued to be tried again.
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct TokensRetired {
    pub said: String,
    pub warnings: Vec<String>,
}

/// Retire every token a box of `repo` holds from a connection other than `after`, the connection
/// the repo is about to claim through (`""` for not tracked) — called before the change is written.
///
/// **Only a box that follows its repo**: one given a connection of its own in its settings keeps
/// claiming through that, so the change is nothing to it. A box whose token is from `after` keeps
/// it. Every other box held a token that could still claim work where it was minted, which is what
/// a change of the repo's connection left behind before this: [`set_box_tracking`] revoked on a
/// box's own change, and a repo's change revoked nothing (SKEIN-1753).
///
/// Save and warn, as for a box's own change: a token that cannot be revoked now is queued
/// ([`retire_minted`]) and named in a warning. `Err` when one could not even be queued, or a box's
/// record of its token cannot be read, before any is retired.
pub fn retire_tokens_for_repo_change(repo: &str, after: &str) -> Result<TokensRetired, String> {
    let after = after.trim();
    let mut boxes: Vec<(String, Minted)> = Vec::new();
    for name in boxes_kept()?.iter().filter_map(|name| Name::new(name)) {
        if !repo_for_box(&name)?.is_some_and(|r| r.id == repo) {
            continue;
        }
        let Some(minted) = minted_to_change(&name)?.filter(|m| m.connection != after) else {
            continue;
        };
        if box_tracking(&name)?.is_none() {
            boxes.push((name.to_string(), minted));
        }
    }
    let mut out = TokensRetired::default();
    let mut revoked = Vec::new();
    let mut silent = Silent::default();
    for (name, minted) in boxes {
        let became = alone_with_token(&name, || {
            // A wiring since the boxes were listed has dealt with that one.
            if minted_to_change(&name)?.as_ref() != Some(&minted) {
                return Ok(None);
            }
            let unchanged = "the repo's work tracking was not changed";
            retire_minted(&name, &minted, unchanged, &mut silent).map(Some)
        })?;
        match became {
            None => {}
            Some(None) => revoked.push(name),
            Some(Some(what)) => out
                .warnings
                .push(format!("{name}'s token from {} {what}", minted.connection)),
        }
    }
    if !revoked.is_empty() {
        let one = revoked.len() == 1;
        // Each was revoked through that list just now, so it reads.
        let label = connection_called(after).ok().flatten().map(|c| c.label);
        out.said = format!(
            "Revoked the old work-tracking {} of {}. {}",
            if one { "token" } else { "tokens" },
            crate::util::and_list(&revoked),
            match (label, one) {
                (Some(label), true) =>
                    format!("Wire it up again in its own settings to claim work from {label}."),
                (Some(label), false) =>
                    format!("Wire each up again in its own settings to claim work from {label}."),
                (None, true) => "It claims no work now.".to_string(),
                (None, false) => "They claim no work now.".to_string(),
            }
        );
    }
    Ok(out)
}

/// Where a box's own tracking choice is recorded — beside its other durable host-side state, so it
/// survives the box being rebuilt, resized or migrated.
///
/// It takes a [`Name`], so neither the reader nor the writer below can be handed a string that
/// is not a path component. The route that sets it once lacked the guard nineteen of its
/// `:name` siblings had, which is how `..%2F..%2Fx` reached `~/.skein/boxes/<name>/tracking`; a
/// guard written once per route is a guard somebody omits, so this took its own `valid_name`
/// check. That check is now the type's, made where the name enters (SKEIN-1844): a caller cannot
/// omit it, because it cannot build the argument without it.
///
/// It cannot be an "is this a real box" check instead: the choice is recorded *before* the box is
/// launched, so at write time there is nothing to look up.
fn box_tracking_path(name: &Name) -> PathBuf {
    crate::state::boxes::tracking(&skein_home(), name.as_str())
}

/// The box's own choice: `Some(id)` to claim through that connection, `Some("")` to claim through
/// none, `None` when it never made one and inherits the repo's. `Err` when it made one that cannot be
/// read.
pub fn box_tracking(name: &Name) -> Result<Option<String>, String> {
    let path = box_tracking_path(name);
    match fs::read_to_string(&path) {
        Ok(s) => Ok(Some(s.trim().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "skein cannot read which tracker {name} was set to claim its work from ({}: {e})",
            path.display()
        )),
    }
}

/// Whether `choice` may be recorded as a box's tracking choice: empty, meaning "this box claims no
/// work", or the id of a connection that is configured.
///
/// Refusing it here is about diagnosis, not paths — the choice is file content, and a value that
/// names no connection simply finds none in [`connection_for_box`]. What it cost was that the box
/// then claimed through nothing while its file said something else, so nothing that read it could
/// tell "cleared on purpose" from a typo (SKEIN-538). A well-formed id is not enough for the same
/// reason: `plane2` is as much a typo as `Plane 2`, and was saved while only `plane` existed
/// (SKEIN-1134). Public so the route can answer with a 400 before the library is asked;
/// [`set_box_tracking`] applies it again so no other caller can skip it.
pub fn check_box_tracking_choice(choice: &str) -> Result<(), String> {
    let choice = choice.trim();
    if choice.is_empty() {
        return Ok(());
    }
    if !valid_connection_id(choice) {
        return Err(format!(
            "{choice:?} is not a connection id — an id is lowercase letters, digits and dashes, \
             and an empty one means this box claims no work"
        ));
    }
    let list = load_connections().map_err(|why| {
        format!("cannot check {choice:?}: {why}. Fix or move that file, then try again")
    })?;
    if list.iter().any(|c| c.id == choice) {
        return Ok(());
    }
    let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
    Err(match ids.is_empty() {
        true => format!(
            "{choice:?} is not one of your work-tracking connections — you have none yet. Add a \
             work-tracking connection first, or choose none so this box claims no work"
        ),
        false => format!(
            "{choice:?} is not one of your work-tracking connections ({}) — choose one of those, \
             or none so this box claims no work",
            ids.join(", ")
        ),
    })
}

/// Record (or clear) that choice. `None` returns the box to its repo's default.
///
/// **A change away from the connection that minted the box's token revokes that token first**
/// (SKEIN-1333). The choice used to be only a file, so a box set to "not tracked", or moved to
/// another connection, kept a token that could still claim work where it was minted.
///
/// **When the revocation fails, the change still goes through, and `Ok(Some(warning))` says so**
/// (the owner's decision of 2026-10-26, save and warn). The token is queued
/// ([`queue_revocation`]) and [`retry_pending_revocations`] tries it again until that tracker
/// answers. Only a failure to queue it refuses the change, since then nothing would try again.
///
/// Not beside a wiring of the box ([`alone_with_token`]).
pub fn set_box_tracking(name: &Name, choice: Option<&str>) -> Result<Option<String>, String> {
    alone_with_token(name, || change_box_tracking(name, choice))
}

fn change_box_tracking(name: &Name, choice: Option<&str>) -> Result<Option<String>, String> {
    let path = box_tracking_path(name);
    if let Some(choice) = choice {
        check_box_tracking_choice(choice)?;
    }
    let mut warning = None;
    if let Some(minted) = minted_to_change(name)? {
        let after = match choice {
            Some(chosen) => Some(chosen.trim().to_string()).filter(|c| !c.is_empty()),
            None => inherited_connection(name)?.map(|c| c.id),
        };
        if after.as_deref() != Some(minted.connection.as_str()) {
            let unchanged = "its work tracking was not changed";
            if let Some(what) = retire_minted(name, &minted, unchanged, &mut Silent::default())? {
                warning = Some(format!(
                    "{name}'s work tracking is changed, but the token {} gave it {what}",
                    minted.connection
                ));
            }
        }
    }
    let Some(choice) = choice else {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("clearing {}: {e}", path.display()))
            }
            _ => Ok(warning),
        };
    };
    let dir = path.parent().ok_or("no parent directory")?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    write_atomic(&path, dir, choice.trim().as_bytes())?;
    Ok(warning)
}

/// A gateway's own address, which its MCP endpoint and its `/v1` routes are both under, from either
/// spelling a person pastes: the address, or its `/mcp` endpoint.
pub(crate) fn gateway_base(url: &str) -> &str {
    let url = url.trim().trim_end_matches('/');
    match url.strip_suffix("/mcp") {
        // A host called mcp, not an endpoint.
        Some(rest) if !rest.ends_with('/') => rest,
        _ => url,
    }
}

/// The gateway's MCP endpoint for a configured URL, in either spelling.
pub fn sync_mcp_url(url: &str) -> String {
    format!("{}/mcp", gateway_base(url))
}

/// Pull the project uuid out of whatever the user pasted — a full Plane project URL
/// (`https://plane.host/<workspace>/projects/<uuid>/issues`) or the bare uuid.
///
/// Scanning for the shape rather than parsing the URL is deliberate: the uuid is the only part
/// skein needs, and Plane's URL layout is not skein's to depend on.
pub fn plane_project_id(raw: &str) -> Option<String> {
    let bytes: Vec<char> = raw.chars().collect();
    let is_hex = |c: char| c.is_ascii_hexdigit();
    // 8-4-4-4-12
    let groups = [8usize, 4, 4, 4, 12];
    'start: for start in 0..bytes.len() {
        let mut i = start;
        for (g, len) in groups.iter().enumerate() {
            if g > 0 {
                if bytes.get(i) != Some(&'-') {
                    continue 'start;
                }
                i += 1;
            }
            for _ in 0..*len {
                match bytes.get(i) {
                    Some(&c) if is_hex(c) => i += 1,
                    _ => continue 'start,
                }
            }
        }
        // Reject a longer hex run that merely contains a uuid-shaped prefix.
        if bytes.get(i).is_some_and(|&c| is_hex(c) || c == '-') {
            continue 'start;
        }
        if start > 0 && bytes.get(start - 1).is_some_and(|&c| is_hex(c) || c == '-') {
            continue 'start;
        }
        return Some(bytes[start..i].iter().collect::<String>().to_lowercase());
    }
    None
}

/// One connection as the cockpit sees it. No secret crosses this line — only whether one is
/// present, because "is it configured?" is the whole question a settings screen has to answer.
#[derive(Debug, Clone, Serialize)]
pub struct SyncConnectionView {
    pub id: String,
    pub label: String,
    pub gateway_url: String,
    pub token_set: bool,
    /// Both halves present, so a box on this connection can actually be wired up.
    pub ready: bool,
    /// Whether a box was given a token at it since its gateway URL and its token were last saved:
    /// a mint is the only time skein tries either ([`tried_since_saved`]).
    pub checked: bool,
    /// The repos that select it — what a delete would untrack, said before the click rather than
    /// after.
    pub repos: Vec<String>,
}

/// What the cockpit is told about work tracking.
#[derive(Debug, Clone, Serialize)]
pub struct SyncStatus {
    pub connections: Vec<SyncConnectionView>,
    /// At least one connection can mint — "is work tracking usable at all", for the nav pill.
    pub ready: bool,
}

/// Whether a box holds a token `connection` minted after both its own token and the list of
/// connections, where its gateway URL is, were last written. Any change to that list makes the
/// answer no until the next mint: which connection it was about is not kept, and "not checked" is
/// the safe one to say of a connection that works.
fn tried_since_saved(connection: &str) -> bool {
    let written = |path: &std::path::Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    let list = crate::state::connections::written_at(&skein_home());
    let (Some(token), Some(list)) = (written(&connection_token_path(connection)), list) else {
        return false;
    };
    let boxes = boxes_holding_tokens_from(connection).unwrap_or_default();
    (boxes.iter())
        .filter_map(|name| written(&box_minted_path(name)?))
        .any(|minted| minted >= token && minted >= list)
}

pub fn sync_status() -> SyncStatus {
    // A page's list: none is shown while they cannot be read, and every change to them is refused.
    // The connections are shown without the repos that use them while those cannot be read: the
    // repo list's own readers say that, and removing one is refused ([`remove_connection`]).
    let repos = load_repos().unwrap_or_default();
    let connections: Vec<SyncConnectionView> = load_connections()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let token_set = connection_token(&c.id).is_some();
            SyncConnectionView {
                ready: token_set && !c.gateway_url.is_empty(),
                checked: token_set && tried_since_saved(&c.id),
                token_set,
                repos: repos
                    .iter()
                    .filter(|r| r.sync_connection == c.id)
                    .map(|r| r.id.clone())
                    .collect(),
                id: c.id,
                label: c.label,
                gateway_url: c.gateway_url,
            }
        })
        .collect();
    SyncStatus {
        ready: connections.iter().any(|c| c.ready),
        connections,
    }
}

/// A minted per-agent gateway token. The token is returned once and never stored by skein — it goes
/// straight into the box that will use it.
#[derive(Debug, Clone)]
pub struct MintedToken {
    pub token: String,
    /// The namespaced name the gateway gave this agent (`<owner>/<agent>`).
    pub agent: String,
}

/// A connection saved with no gateway, refused where a token would be minted at it (SKEIN-752):
/// the sentence names the page that takes one, as the missing-token refusal beside it does.
fn no_gateway_url(label: &str) -> String {
    format!("the {label} connection has no gateway URL yet — add it in Settings → Work tracking")
}

/// Mint a gateway token for one box, from the operator's Plane personal token.
///
/// curl rather than an HTTP crate: skein already shells out to `gh` and `sbx`, and a work-tracking
/// setting is not worth a TLS stack in the dependency tree. The PAT travels in the child's
/// environment, not its argv — argv is world-readable in `ps`, and this is the one credential whose
/// leak would let someone bypass every lease in the fleet.
pub fn sync_mint_token(
    agent: &str,
    project_id: Option<&str>,
    conn: &SyncConnection,
) -> Result<MintedToken, String> {
    // The whole connection, not a URL: the PAT that authorises the mint and the gateway that
    // performs it are one credential in two halves, and pairing half of one with half of another is
    // how a box ends up holding a token for a backlog it is not talking to.
    let base = gateway_base(&conn.gateway_url).to_string();
    if base.is_empty() {
        return Err(no_gateway_url(&conn.label));
    }
    let token = connection_token(&conn.id)
        .ok_or_else(|| format!("no Plane token stored for {}", conn.label))?;
    let body = match project_id {
        Some(p) => format!(
            r#"{{"agent":{},"projectId":{}}}"#,
            json_str(agent),
            json_str(p)
        ),
        None => format!(r#"{{"agent":{}}}"#, json_str(agent)),
    };
    let script = format!(
        "curl -sS -m 30 -X POST {}/v1/agent-tokens \
         -H \"Authorization: Bearer $SKEIN_PLANE_TOKEN\" \
         -H 'Content-Type: application/json' -d {}",
        sh_quote(&base),
        sh_quote(&body)
    );
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(&script)
        .env("SKEIN_PLANE_TOKEN", token.expose());
    let out = bounded_output(&mut command, "curl", Duration::from_secs(45))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!(
                "the gateway at {base} could not be reached ({}) — check that address in Settings \
                 → Work tracking, then wire the box up again",
                out.status
            )
        } else {
            detail
        });
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).map_err(|_| gateway_said(&stdout))?;
    match parsed.get("token").and_then(|v| v.as_str()) {
        Some(token) => Ok(MintedToken {
            token: token.to_string(),
            agent: parsed
                .get("agent")
                .and_then(|v| v.as_str())
                .unwrap_or(agent)
                .to_string(),
        }),
        // A refusal is JSON too, and its `message` is written for a human — surface that rather
        // than "unexpected response", which sends the reader to the wrong place entirely.
        None => Err(gateway_said(&stdout)),
    }
}

/// The gateway's own words when it refuses, trimmed to something a toast can hold.
pub(crate) fn gateway_said(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(m) = v.get("message").and_then(|m| m.as_str()) {
            let recovery = v.get("recovery").and_then(|r| r.as_str()).unwrap_or("");
            return if recovery.is_empty() {
                m.to_string()
            } else {
                format!("{m} — {recovery}")
            };
        }
    }
    let one = body.trim().lines().next().unwrap_or("").trim();
    if one.is_empty() {
        "the gateway returned nothing".into()
    } else {
        one.chars().take(200).collect()
    }
}

/// Wire one box to the work tracker: mint its token, write it into the box, and register the MCP
/// server there.
///
/// The credential is written over the box's stdin, never as a command argument — `sbx exec`'s argv
/// is visible in `ps` on the host, and a token pasted into a shell history is a token that outlives
/// the box. Inside the box it lands in the box-private `~/.config/sync/env` at 0600, deliberately
/// not in the shared `.claude` store, which is mounted live into every other box for the repo.
///
/// One wiring of a box at a time ([`alone_with_token`]).
pub fn sync_provision_box(name: &Name) -> Result<String, String> {
    alone_with_token(name, || provision_box(name))
}

/// Run `f` with no wiring of box `name`, and no other revocation of a token of its, going on in this
/// process, which is the server, the only one that does either. The gateway names a token by its
/// agent alone, so a revocation of one token that ran beside the mint of the next would retire the
/// next.
fn alone_with_token<T>(name: &str, f: impl FnOnce() -> T) -> T {
    use std::sync::{Arc, Mutex};
    static BOXES: Mutex<std::collections::BTreeMap<String, Arc<Mutex<()>>>> =
        Mutex::new(std::collections::BTreeMap::new());
    let of_box = BOXES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(name.to_string())
        .or_default()
        .clone();
    let _alone = of_box.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

/// Take back the token `conn` just gave `name`, which did not get into the box: revoked now, or
/// queued to be tried again. What became of it, in words that follow why it did not get there.
fn take_back(name: &str, conn: &SyncConnection, agent: &str) -> String {
    let why = match revoke_at(agent, conn, true) {
        Ok(()) | Err(NotRevoked::NoSuchAgent(_)) => {
            forget_minted(name, agent);
            return "The token minted for it is revoked".into();
        }
        Err(why) => why,
    };
    let could_not = format!("The token minted for it could not be revoked ({why})");
    match queue_revocation(name, &conn.id, agent) {
        Ok(()) => format!("{could_not}, and skein will try again when that tracker answers"),
        Err(e) => format!(
            "{could_not}, and skein could not note it to try again ({e}). To be sure, revoke the \
             agent {agent} at that tracker by hand"
        ),
    }
}

/// Retire the token `held`, of the box's old name, once the box has its new one: revoked now, or left
/// in the queue. What to add to the wiring's reply, when it was not revoked.
fn retire_old_name(name: &str, held: HeldToken) -> String {
    let HeldToken {
        conn,
        recorded,
        agent,
    } = held;
    let Err(why) = revoke_at(&agent, &conn, recorded) else {
        // An entry that stays is asked for again, and the tracker answers that it has none.
        let _ = drop_pending(name, &conn.id, &agent);
        return String::new();
    };
    if let NotRevoked::NoSuchAgent(_) = why {
        let _ = drop_pending(name, &conn.id, &agent);
        return String::new();
    }
    match queue_then(name, &conn.id, &agent, || ()) {
        Ok(()) => format!(
            ". The token it had before could not be revoked ({why}). skein will try again when that \
             tracker answers"
        ),
        Err(e) => format!(
            ". The token it had before could not be revoked ({why}), and skein could not note it to \
             try again ({e}). To be sure, revoke the agent {agent} at that tracker by hand"
        ),
    }
}

/// [`sync_provision_box`], with no other wiring of the box going on.
fn provision_box(name: &Name) -> Result<String, String> {
    // Readiness is per BOX, not global: a repo on its own connection is ready even when the one
    // every other repo uses is not, which is exactly the "this product tracks somewhere else" case.
    let conn = connection_for_box(name)?.ok_or(
        "this box claims work from no tracker — choose a connection on its repo's page, under Work \
         tracking, or in its own settings",
    )?;
    let gateway = gateway_base(&conn.gateway_url).to_string();
    if gateway.is_empty() {
        return Err(no_gateway_url(&conn.label));
    }
    if connection_token(&conn.id).is_none() {
        return Err(format!(
            "no Plane token stored for {} — add one to that work-tracking connection",
            conn.label
        ));
    }
    match not_up(name) {
        None => {}
        Some(NotUp::NotRunning) => {
            return Err(format!(
                "{name} is not running, and a box is wired up while it runs: start it with `skein \
                 start {name}` or by opening it in the cockpit, then wire it up again"
            ))
        }
        Some(NotUp::CannotTell) => {
            return Err(format!(
                "skein could not tell whether {name} is running, and a box is wired up while it \
                 runs. Wire it up again"
            ))
        }
    }
    let agent = agent_of(name, &names_here()?.id);
    // A token of this agent given the box earlier at this gateway that is still waiting to be revoked
    // goes first: the gateway names a token by its agent, so revoking it after the new one is minted
    // would retire the new one (SKEIN-1333). At this gateway, not only by this connection: two
    // connections can name one gateway, and a revocation queued for the other would land on the
    // token minted now just the same.
    for Waiting {
        connection: queued, ..
    } in pending_revocations()?
        .into_iter()
        .filter(|w| w.name == name.as_str() && w.agent == agent)
    {
        let Some(old) = connection_called(&queued)? else {
            continue;
        };
        if !same_gateway(&old, &conn) {
            continue;
        }
        match revoke_at(&agent, &old, true) {
            // With no such agent there, no retry can land on the token minted now.
            Ok(()) | Err(NotRevoked::NoSuchAgent(_)) => {}
            Err(why) => {
                return Err(format!(
                    "the token {queued} gave {name} before is still waiting to be revoked ({why}), \
                     and a new one minted at that gateway now would be revoked with it. Try again \
                     once that tracker answers"
                ))
            }
        }
        drop_pending(name, &queued, &agent)?;
    }
    // A token the box holds from ANOTHER connection is retired before this one mints (SKEIN-1753):
    // a box wired at its repo's connection, the repo moved to another, and the box wired again
    // there, held two live tokens, and skein, recording only the newest, could never revoke the
    // first. Before the mint, for the reason above; and refused rather than queued when the old
    // connection names this gateway, since the retry would then retire the token minted now.
    let mut retired = String::new();
    if let Some(minted) = minted_to_change(name)?.filter(|m| m.connection != conn.id) {
        let old = &minted.connection;
        let at_this_gateway = minted.agent == agent
            && connection_called(old)?.is_some_and(|c| same_gateway(&c, &conn));
        if at_this_gateway {
            sync_revoke_token(name).map_err(|why| {
                format!(
                    "{name} holds a work-tracking token from {old} that could not be revoked \
                     ({why}), and {old} is at the same gateway, so a new one minted there now \
                     would be revoked with it. Try again once that tracker answers"
                )
            })?;
            retired = format!(". The token {old} gave it before is revoked.");
        } else {
            let unchanged = "it was not wired up";
            let what = retire_minted(name, &minted, unchanged, &mut Silent::default())?;
            retired = format!(
                ". The token {old} gave it before {}",
                what.unwrap_or("is revoked.".into())
            );
        }
    }
    let project = repo_for_box(name)?
        .map(|r| r.plane_project)
        .and_then(|p| plane_project_id(&p));
    // A token of the box's old name is not replaced by the mint. It works until the box has the new
    // one, and is queued before the record of it is written over, so it is never in neither.
    let old_name = held_token(name)
        .map_err(|left| left.why.to_string())?
        .filter(|held| held.agent != agent);
    let minted = sync_mint_token(&agent, project.as_deref(), &conn)?;

    // One heredoc-free write: the shell reads the file body from its own stdin, so nothing about
    // the token appears in any argument list on either side of the boundary.
    let env_file = placed_env_file(&gateway, &minted.token);
    let script = "umask 077; mkdir -p \"$HOME/.config/sync\"; cat > \"$HOME/.config/sync/env\"; \
                  chmod 600 \"$HOME/.config/sync/env\"";
    // The token is live from the mint on, so where it came from is recorded before it is written into
    // the box (SKEIN-1333): a destroy meanwhile, or a skein that dies here, leaves it known. When it
    // could not be recorded or written it is taken back at once, while no newer one can have been
    // minted under the box's name.
    let noted = match &old_name {
        // One skein has no record of is a guess, and is asked for once, below.
        Some(old) if old.recorded => queue_then(name, &old.conn.id, &old.agent, || ()),
        _ => Ok(()),
    };
    noted
        .and_then(|()| record_minted(name, &conn.id, &agent))
        .and_then(|()| located(name))
        .and_then(|p| p.write(script, env_file.as_bytes(), Duration::from_secs(30)))
        .map_err(|why| {
            let became = take_back(name, &conn, &agent);
            // The box still has the one it had.
            if let Some(old) = old_name.as_ref().filter(|old| old.recorded) {
                let kept = record_minted(name, &old.conn.id, &old.agent)
                    .and_then(|()| drop_pending(name, &old.conn.id, &old.agent));
                if let Err(why) = kept {
                    eprintln!("skein: {name}'s earlier work-tracking token is not kept: {why}");
                }
            }
            format!(
                "{name} was not wired up: its token could not be put in the box ({why}). \
                 {became}{retired}"
            )
        })?;
    if let Some(old) = old_name {
        retired.push_str(&retire_old_name(name, old));
    }
    no_old_name(name);

    // Registration itself is the store installer's job, not a second copy of that logic here: it is
    // the thing that knows the runtime, and it is the same script the kit runs at startup, so a
    // box wired up by hand and one wired up on creation cannot end up differently configured. FORCE
    // is exactly the "a new token has arrived" case it exists for. See [`SYNC_INSTALL_IN_BOX`].
    let report = located(name)
        .and_then(|p| p.exec(SYNC_INSTALL_IN_BOX, Duration::from_secs(60)))
        .unwrap_or_default();
    if report.contains("work tracking ready") {
        // The running agent read its MCP servers when it started, so it cannot see the tracker
        // installed just now: its tools arrive with the next start of the agent, which the reply
        // says, and `api_sync_provision` marks so the page can offer the restart (SKEIN-1616).
        Ok(format!(
            "{name} is tracking work as {}. Restart its agent to load the tracker's tools{retired}",
            minted.agent
        ))
    } else {
        // The token is in place either way, so say what is true: the credential landed, the
        // registration did not confirm. Reporting success here would be the exact silent-wrong-
        // result this whole surface exists to avoid.
        let last = report.trim().lines().last().unwrap_or("").trim();
        Err(format!(
            "token written, but registration did not confirm{} — the box can still be registered by hand against {}",
            if last.is_empty() {
                String::new()
            } else {
                format!(": {last}")
            },
            sync_mcp_url(&gateway)
        ) + &retired)
    }
}

/// Whether two connections mint at one gateway, which names a token by its agent alone.
fn same_gateway(a: &SyncConnection, b: &SyncConnection) -> bool {
    gateway_base(&a.gateway_url) == gateway_base(&b.gateway_url)
}

/// The body of a box's `~/.config/sync/env`: the gateway and the token minted for the box. Sourced
/// by `sync-install.sh`, and by the `headersHelper` it registers, which prints the token to Claude
/// Code as the `sync` server's `Authorization` header and nowhere else (SKEIN-1650).
pub(crate) fn placed_env_file(gateway: &str, token: &str) -> String {
    format!(
        "# written by skein — box-private, never the shared store\nexport SYNC_GATEWAY_URL={}\nexport SYNC_AGENT_TOKEN={}\n",
        sh_quote(gateway),
        sh_quote(token)
    )
}

/// The shell that runs the tracker's installer inside a box: skein's read-only copy under the fleet
/// root's `.skein` (SKEIN-1149), not the store's, which every box of the repo can write. The script
/// finds the store itself, through the box's own `.claude`, because that is the store however it
/// got mounted — a symlinked store, a repo that ships its own `.claude` with `skein/` linked inside
/// it, or a direct-mode checkout. `probes::every_start_helper_runs_from_the_read_only_plugin` holds
/// it there.
pub(crate) const SYNC_INSTALL_IN_BOX: &str =
    "script=\"${SKEIN_FLEET_ROOT:-/boxes}/.skein/plugin-turn-state/probe/sync-install.sh\"; \
     if [ -r \"$script\" ]; then SKEIN_SYNC_FORCE=1 bash \"$script\" 2>&1; \
     else echo 'skein: this box has no sync installer — its fleet'\\''s .skein does not carry one'; fi";

/// The shell that runs the tracker's refresh inside a box, from the same read-only copy as
/// [`SYNC_INSTALL_IN_BOX`] and for the same reason.
pub(crate) fn sync_refresh_in_box(force: bool) -> String {
    format!(
        "script=\"${{SKEIN_FLEET_ROOT:-/boxes}}/.skein/plugin-turn-state/probe/sync-refresh.sh\"; \
         if [ -r \"$script\" ]; then bash \"$script\"{}; \
         else echo 'skein: this box has no refresh script — its fleet'\\''s .skein does not carry one' >&2; fi",
        if force { " --force" } else { "" }
    )
}

/// Retire a box's tracker token at the gateway.
///
/// A destroyed box takes its filesystem with it but not its credential: the token stays valid
/// wherever it was copied, and it is a bearer token — nothing about it is bound to the box. So
/// teardown revokes it, from the same PAT that minted it (the gateway only lets you revoke your
/// own).
///
/// Silent no-op when tracking is not configured, so a destroy stays quiet for anyone not using it.
/// Never fatal to a destroy: refusing to finish one over a failed revocation would leave a box
/// nobody could remove while its tracker is down ([`LeftToken::hand_on`] says what becomes of it).
pub fn sync_revoke_token(name: &str) -> Result<(), String> {
    revoke_held(name, &mut Silent::default())
}

/// [`sync_revoke_token`], one of several.
fn revoke_held(name: &str, silent: &mut Silent) -> Result<(), String> {
    held_token(name)
        .and_then(|held| held.map_or(Ok(()), |held| held.revoke(name, silent)))
        .map_err(|left| left.why.to_string())
}

/// The token a box holds: where it is revoked, whether skein has a record of minting it, and its
/// agent.
#[derive(Debug)]
pub(crate) struct HeldToken {
    conn: SyncConnection,
    recorded: bool,
    agent: String,
}

impl HeldToken {
    fn revoke(self, name: &str, silent: &mut Silent) -> Result<(), LeftToken> {
        let HeldToken {
            conn,
            recorded,
            agent,
        } = self;
        silent
            .revoke_at(&agent, &conn, recorded)
            .map_err(|why| LeftToken {
                connection: Some(conn.id.clone()),
                recorded,
                agent: agent.clone(),
                why,
            })?;
        forget_minted(name, &agent);
        Ok(())
    }
}

/// The token of a box whose teardown has succeeded, to be revoked once skein's own records of the
/// box are gone ([`DestroyedToken::revoke`]).
#[must_use]
#[derive(Debug)]
pub(crate) enum DestroyedToken {
    ToRevoke {
        held: Result<Option<HeldToken>, LeftToken>,
        /// Whether it is waiting in the queue; `Ok` too when there is nothing to queue.
        queued: Result<(), String>,
    },
    /// The box's repo moved to another machine: nothing is asked now, and what is left to say
    /// ([`let_go`]).
    Moved(Option<String>),
}

/// Read which token a destroyed box held, while skein still knows the box, and queue it to be
/// revoked, forgetting the box's record of it.
///
/// Read now because a token skein has no record of minting is found through the box's repo, which
/// the destroy goes on to forget. Queued before it is asked for, so a skein that dies while asking
/// leaves it to the next retry, whatever other boxes there are (SKEIN-2065), and nothing after this
/// touches the record, which may by then be a new box's of the same name.
pub(crate) fn destroyed_token(name: &str) -> DestroyedToken {
    let held = match repo_moved(name) {
        Ok(true) => return DestroyedToken::Moved(let_go_of_deleted(name)),
        Ok(false) => held_token(name),
        // Not asked for while skein cannot tell: a retry asks once it can.
        Err(why) => match minted_or_why(name) {
            Ok(Some(minted)) => Err(LeftToken {
                connection: Some(minted.connection),
                recorded: true,
                agent: minted.agent,
                why: NotRevoked::NotNow(why),
            }),
            _ => held_token(name),
        },
    };
    let queued = match &held {
        Ok(None) => Ok(()),
        // With no Plane token or gateway there is nothing to ask, and `revoke_at` asks nothing.
        Ok(Some(HeldToken {
            conn,
            recorded: false,
            ..
        })) if connection_token(&conn.id).is_none() || conn.gateway_url.trim().is_empty() => Ok(()),
        Ok(Some(HeldToken { conn, agent, .. })) => queue_revocation(name, &conn.id, agent),
        Err(LeftToken {
            connection: Some(at),
            agent,
            ..
        }) => queue_revocation(name, at, agent),
        Err(_) => {
            // Kept while it cannot be read: it is the only note of which tracker to ask.
            if minted_or_why(name).is_ok() {
                forget_minted(name, name);
            }
            Ok(())
        }
    };
    DestroyedToken::ToRevoke { held, queued }
}

/// Nothing is left to revoke of the token `at` gave the destroyed box `name` as `agent`: its entry goes, or its
/// record when it could not be `queued`.
fn settled(name: &str, at: &str, agent: &str, queued: &Result<(), String>) {
    match queued {
        // An entry that stays is asked for again, and the tracker answers that it has none.
        Ok(()) => drop(drop_pending(name, at, agent)),
        Err(_) => forget_minted(name, agent),
    }
}

impl DestroyedToken {
    /// Revoke it, or leave it queued to be tried again. What is left to say to the person who
    /// destroyed the box, if anything.
    ///
    /// Not beside the wiring of a new box of the name, and not after one: it settled the entry
    /// before it minted, and the gateway would retire the new box's token.
    pub(crate) fn revoke(self, name: &str) -> Option<String> {
        match self {
            DestroyedToken::Moved(said) => said,
            DestroyedToken::ToRevoke { held, queued } => {
                alone_with_token(name, || DestroyedToken::ask(name, held, queued))
            }
        }
    }

    fn ask(
        name: &str,
        held: Result<Option<HeldToken>, LeftToken>,
        queued: Result<(), String>,
    ) -> Option<String> {
        let left = match held {
            Ok(None) => return None,
            Ok(Some(HeldToken { conn, agent, .. }))
                if queued.is_ok() && !still_waiting(name, &conn.id, &agent) =>
            {
                return None
            }
            Ok(Some(HeldToken {
                conn,
                recorded,
                agent,
            })) => match revoke_at(&agent, &conn, recorded) {
                Ok(()) => {
                    settled(name, &conn.id, &agent, &queued);
                    return None;
                }
                Err(why) => LeftToken {
                    connection: Some(conn.id),
                    recorded,
                    agent,
                    why,
                },
            },
            Err(left) => left,
        };
        left.hand_on(name, queued)
    }
}

/// The token box `name` holds, `None` when it holds none, or why skein cannot tell where to revoke it.
///
/// One skein has no record of has the box's name alone when the box was here before names had more
/// ([`AgentNames`]), and is looked for under this skein's own name otherwise: never under one that may
/// be another machine's.
fn held_token(name: &str) -> Result<Option<HeldToken>, LeftToken> {
    // The connection that MINTED the token (SKEIN-1333): a token is only revocable at the gateway
    // that issued it, with that connection's PAT. The box's current connection is the answer only
    // for a token minted before skein recorded where, and then silence is still the answer for a
    // box that was never tracked.
    let left = |connection, agent: &str, why| LeftToken {
        connection,
        recorded: true,
        agent: agent.to_string(),
        why,
    };
    let cannot = |why| left(None, name, NotRevoked::NotNow(why));
    let minted = minted_or_why(name).map_err(cannot)?;
    let conn = match &minted {
        Some(Minted {
            connection: id,
            agent,
        }) => {
            let list = read_connections().map_err(|why| {
                let why = format!("skein cannot read its work-tracking connections: {why}");
                left(Some(id.clone()), agent, NotRevoked::NotNow(why))
            })?;
            list.unwrap_or_default()
                .into_iter()
                .find(|c| &c.id == id)
                .ok_or_else(|| {
                    let why = format!(
                        "its token was minted at the {id} connection, which skein no longer has"
                    );
                    left(None, agent, NotRevoked::NotNow(why))
                })?
        }
        None if recorded_as_none(name) => return Ok(None),
        None => match connection_for_box(name) {
            Ok(Some(conn)) => conn,
            Ok(None) => return Ok(None),
            Err(why) => return Err(cannot(why)),
        },
    };
    let recorded = minted.is_some();
    let agent = match minted {
        Some(minted) => minted.agent,
        None => match agent_names().map_err(cannot)? {
            Some(names) if !names.old.iter().any(|old| old == name) => agent_of(name, &names.id),
            _ => name.to_string(),
        },
    };
    Ok(Some(HeldToken {
        conn,
        recorded,
        agent,
    }))
}

/// Ask `conn`'s gateway to retire the token named `agent`, with that connection's Plane token.
///
/// `recorded` says skein knows a token was minted there: with no Plane token or gateway stored,
/// that is a failure, and for a box never known to be tracked it is nothing to do.
fn revoke_at(agent: &str, conn: &SyncConnection, recorded: bool) -> Result<(), NotRevoked> {
    let base = gateway_base(&conn.gateway_url).to_string();
    let token = connection_token(&conn.id);
    let (Some(token), false) = (token, base.is_empty()) else {
        return match recorded {
            false => Ok(()),
            true => Err(NotRevoked::TokenRefused(format!(
                "its token was minted at {}, which has no Plane token or gateway stored now",
                conn.label
            ))),
        };
    };
    let script = format!(
        "curl -sS -m 20 -X DELETE {}/v1/agent-tokens/{} \
         -H \"Authorization: Bearer $SKEIN_PLANE_TOKEN\"",
        sh_quote(&base),
        sh_quote(agent)
    );
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(&script)
        .env("SKEIN_PLANE_TOKEN", token.expose());
    let out = bounded_output(&mut command, "curl", Duration::from_secs(30))
        .map_err(NotRevoked::NoAnswer)?;
    let body = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        return Err(NotRevoked::NoAnswer(format!(
            "the gateway at {base} could not be reached ({})",
            out.status
        )));
    }
    revocation_outcome(&body).map_err(|why| {
        // The gateway's own codes (`GatewayError`): any other refusal may pass, so it is retried.
        let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        match answer.get("error").and_then(|code| code.as_str()) {
            Some("NOT_FOUND") => NotRevoked::NoSuchAgent(why),
            Some("UNAUTHENTICATED") => NotRevoked::TokenRefused(why),
            _ => NotRevoked::NotNow(why),
        }
    })
}

/// Did the gateway actually retire the token?
///
/// Its own function because curl exiting 0 is not the claim — the claim is that the *gateway* said
/// it revoked something. A 404 for a box that was never wired up, an HTML error page from a proxy,
/// or a refusal all arrive as a successful transfer, and reading any of them as "revoked" would let
/// a live credential quietly outlive the box it was minted for.
pub(crate) fn revocation_outcome(body: &str) -> Result<(), String> {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) if v.get("revoked").is_some() => Ok(()),
        _ => Err(gateway_said(body)),
    }
}

/// What the agent the cockpit posts as is called, before this skein's id ([`answers_agent`]). The
/// gateway keys a token on its agent's name and minting one rotates it, so this is a name no box can
/// have: a box name never starts with a dot (`util::valid_name`), and the gateway keeps the dot (its
/// `agentName`).
const ANSWERS_AGENT: &str = ".skein-answers";

/// The agent this skein's cockpit posts as, at a box's gateway: with this skein's id, as a box's has
/// ([`agent_of`]), so two machines that post at once each have a token of their own (SKEIN-2196).
fn answers_agent() -> Result<String, String> {
    Ok(format!("{ANSWERS_AGENT}.{}", names_here()?.id))
}

/// Post `html` as a comment on tracker item `item` (such as `SKEIN-12`), through the gateway box
/// `box_name` claims work through, in its repo's project (SKEIN-1375).
///
/// The server holds no gateway token of its own, only each connection's Plane token, and the
/// gateway serves Plane's tools to agent tokens alone. So it does what wiring a box does — mint a
/// token with the connection's Plane token ([`sync_mint_token`]) — calls `plane_comments` once
/// through the gateway's `/v1/tools/call`, and revokes the token ([`revoke_at`]). The token lives
/// for those two calls, in this process and in curl's environment, and is never written down. The
/// gateway attributes the comment to the Plane token's owner: the person who answered
/// (docs/decisions/one-identity.md).
///
/// One at a time: every post mints the same name, and a second mint rotates the first token while
/// its call is still on the way, which the gateway would then refuse.
pub fn comment_on_item(box_name: &str, item: &str, html: &str) -> Result<(), String> {
    static POSTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = POSTING.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connection_for_box(box_name)?
        .ok_or_else(|| format!("{box_name} is not connected to a tracker"))?;
    let repo = repo_for_box(box_name)?.ok_or_else(|| {
        format!("{box_name} belongs to no repo skein knows, so it has no Plane project")
    })?;
    // Said where the owner reads it, the Inbox, so it names the setting on the repo's page that
    // fixes it (`repoTrackerRows` in src/web/next/repo.js labels it "Plane project").
    let project = plane_project_id(&repo.plane_project).ok_or_else(|| {
        let id = &repo.id;
        let what = if repo.plane_project.trim().is_empty() {
            "has no Plane project chosen"
        } else {
            "has a Plane project that is not a project's URL or uuid"
        };
        format!("the {id} repo {what}. Choose one under Plane project on the {id} repo's page")
    })?;
    let agent = answers_agent()?;
    let minted = sync_mint_token(&agent, Some(&project), &conn)?;
    let token = crate::secret::Secret::new(minted.token);
    let posted = call_tool(
        &conn,
        &token,
        "plane_comments",
        serde_json::json!({
            "action": "add",
            "project_id": project,
            "issue_id": item,
            "comment_html": html,
        }),
    );
    if let Err(why) = revoke_at(&agent, &conn, true) {
        // Minting the same name again rotates it, so a token left here lasts until the next answer.
        eprintln!("skein: the token minted to post on {item} was not revoked: {why}");
    }
    posted
}

/// Call one gateway tool as the agent `token` names, through `/v1/tools/call`. The token and the
/// body travel in curl's environment, not its argv. A tool's refusal comes back as a result with
/// `isError` set, not as a failed transfer, so that is read too.
fn call_tool(
    conn: &SyncConnection,
    token: &crate::secret::Secret,
    name: &str,
    arguments: serde_json::Value,
) -> Result<(), String> {
    let base = gateway_base(&conn.gateway_url).to_string();
    let body = serde_json::json!({ "name": name, "arguments": arguments }).to_string();
    let script = format!(
        "curl -sS -m 30 -X POST {}/v1/tools/call \
         -H \"Authorization: Bearer $SKEIN_AGENT_TOKEN\" \
         -H 'Content-Type: application/json' --data-binary \"$SKEIN_TOOL_BODY\"",
        sh_quote(&base)
    );
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(&script)
        .env("SKEIN_AGENT_TOKEN", token.expose())
        .env("SKEIN_TOOL_BODY", &body);
    let out = bounded_output(&mut command, "curl", Duration::from_secs(45))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        return Err(format!("the gateway could not be reached ({})", out.status));
    }
    tool_outcome(&stdout)
}

/// Did the gateway's tool do what it was asked? A result whose `isError` is not set; anything else
/// — a refusal, a gateway error, an HTML page from a proxy — is the gateway's words, trimmed.
pub(crate) fn tool_outcome(body: &str) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| gateway_said(body))?;
    if v.get("content").is_none() {
        return Err(gateway_said(body));
    }
    if v.get("isError").and_then(|e| e.as_bool()) != Some(true) {
        return Ok(());
    }
    let text = v["content"]
        .as_array()
        .and_then(|c| {
            c.iter()
                .find_map(|p| p.get("text").and_then(|t| t.as_str()))
        })
        .unwrap_or("");
    Err(gateway_said(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The records and the queue as they are for a token named by its box alone.
    fn record_minted(name: &str, connection: &str) -> Result<(), String> {
        super::record_minted(name, connection, name)
    }

    fn queue_revocation(name: &str, connection: &str) -> Result<(), String> {
        super::queue_revocation(name, connection, name)
    }

    fn forget_minted(name: &str) {
        super::forget_minted(name, name)
    }

    fn drop_pending(name: &str, connection: &str) -> Result<(), String> {
        super::drop_pending(name, connection, name)
    }

    /// The agent a wiring here makes of box `name`.
    fn agent_here(name: &str) -> String {
        agent_of(name, &names_here().unwrap().id)
    }

    fn pending_revocations() -> Result<Vec<(String, String)>, String> {
        let list = super::pending_revocations()?;
        Ok(list.into_iter().map(|w| (w.name, w.connection)).collect())
    }

    fn box_minted_at(name: &str) -> Option<String> {
        minted_or_why(name).unwrap().map(|m| m.connection)
    }
    use crate::kit::ensure_store;
    use crate::repos::save_repos;
    use crate::repos::set_repo_settings;
    use crate::sandbox::destroy_box;
    use crate::testutil::*;
    use std::path::Path;

    /// A box chooses at creation; the repo's setting is the default it starts from.
    ///
    /// Without this, "use sync for this box?" could only be answered for every box of a repo at
    /// once — so one box doing untracked exploratory work meant either untracking its repo or
    /// minting it a token against a backlog it will never claim from.
    #[test]
    fn a_box_can_claim_somewhere_other_than_its_repo_or_nowhere_at_all() {
        let _g = env_lock();
        let dir = tempdir();
        // Bound after `dir`, and from `Drop` rather than the last line: the `remove_var` that
        // used to sit at the end of this test was unwound past whenever an assertion above it
        // failed — which is the case its own comment described as recreating the tree as a leak
        // nobody owns.
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        upsert_connection(
            Some("team"),
            "team",
            "https://team.example",
            Some("pat_team"),
        )
        .unwrap();
        upsert_connection(
            Some("solo"),
            "solo",
            "https://solo.example",
            Some("pat_solo"),
        )
        .unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: "team".into(),
            ..Default::default()
        }])
        .unwrap();

        assert_eq!(
            connection_for_box("web-main").unwrap().map(|c| c.id),
            Some("team".to_string()),
            "no choice of its own means the repo's"
        );

        set_box_tracking(&crate::util::Name::new("web-main").unwrap(), Some("solo")).unwrap();
        assert_eq!(
            connection_for_box("web-main").unwrap().map(|c| c.id),
            Some("solo".to_string()),
            "the box's own choice wins over its repo's"
        );
        assert_eq!(
            connection_for_box("web-other").unwrap().map(|c| c.id),
            Some("team".to_string()),
            "and it is one box's choice, not the repo's — its siblings are untouched"
        );

        // A value that is no connection id is refused by the library as well as the route, and
        // leaves the choice that was there (SKEIN-538).
        assert!(
            set_box_tracking(
                &crate::util::Name::new("web-main").unwrap(),
                Some("../Solo")
            )
            .is_err(),
            "the library recorded a choice that is no connection id"
        );
        assert_eq!(
            box_tracking(&crate::util::Name::new("web-main").unwrap())
                .unwrap()
                .as_deref(),
            Some("solo")
        );

        // A well-formed id that names no configured connection is a typo too, and the refusal
        // lists the ones that exist so the person can see which they meant (SKEIN-1134).
        let why = set_box_tracking(&crate::util::Name::new("web-main").unwrap(), Some("solo2"))
            .expect_err("the library recorded a choice that names no configured connection");
        assert!(
            why.contains("\"solo2\"") && why.contains("(team, solo)"),
            "the refusal does not name the value and the connections that exist: {why}"
        );
        assert_eq!(
            box_tracking(&crate::util::Name::new("web-main").unwrap())
                .unwrap()
                .as_deref(),
            Some("solo")
        );

        // Empty is a decision, not an absence: this box claims nowhere.
        set_box_tracking(&crate::util::Name::new("web-main").unwrap(), Some("")).unwrap();
        assert!(connection_for_box("web-main").unwrap().is_none());
        assert_eq!(sync_gateway_for_box("web-main"), "");

        // Clearing hands the box back to its repo, rather than leaving it permanently untracked.
        set_box_tracking(&crate::util::Name::new("web-main").unwrap(), None).unwrap();
        assert_eq!(
            connection_for_box("web-main").unwrap().map(|c| c.id),
            Some("team".to_string())
        );
        // Idempotent: clearing a box that never chose is not an error.
        set_box_tracking(&crate::util::Name::new("web-main").unwrap(), None).unwrap();
    }

    #[test]
    fn a_repo_claims_work_through_the_connection_it_picks() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        upsert_connection(
            Some("shared"),
            "shared",
            "https://shared.example",
            Some("pat_shared"),
        )
        .unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: "shared".into(),
            ..Default::default()
        }])
        .unwrap();
        assert_eq!(sync_gateway_for_box("web-main"), "https://shared.example");
        // Two products tracked in different Plane instances can't share a claim namespace, and the
        // token a box carries is only valid at the gateway that minted it — so switching backlogs
        // switches the credential too, which is exactly what picking a whole connection buys.
        upsert_connection(Some("own"), "own", "https://own.example/", Some("pat_own")).unwrap();
        set_repo_settings("web", None, Some("own")).unwrap();
        assert_eq!(
            sync_gateway_for_box("web-main"),
            "https://own.example",
            "trailing slash trimmed so /mcp doesn't double up"
        );
        assert_eq!(
            connection_for_box("web-main")
                .unwrap()
                .and_then(|c| connection_token(&c.id))
                .map(|t| t.expose().to_string()),
            Some("pat_own".to_string()),
            "the PAT that mints has to be the one that authenticates AT that gateway"
        );
        assert_eq!(
            sync_mcp_url(&sync_gateway_for_box("web-main")),
            "https://own.example/mcp"
        );
        // Clearing means not tracked — an explicit setting, not a gap to be filled by a default.
        set_repo_settings("web", None, Some("")).unwrap();
        assert!(connection_for_box("web-main").unwrap().is_none());
        assert_eq!(sync_gateway_for_box("web-main"), "");
        // A selection naming nothing would read as "tracked" and behave as "not tracked".
        assert!(set_repo_settings("web", None, Some("nope")).is_err());
        // One call can carry every field, and the fields don't disturb each other.
        set_repo_settings("web", None, Some("own")).unwrap();
        let saved = load_repos()
            .unwrap()
            .into_iter()
            .find(|r| r.id == "web")
            .unwrap();
        assert_eq!(saved.sync_connection, "own");
        assert_eq!(saved.plane_project, "", "a field left None is left alone");
    }

    // A box that belongs to no registered repo is skein's old single-repo layout. One connection is
    // unambiguous; two is a guess, and the wrong guess mints a real credential against the wrong
    // backlog — so it declines rather than picking.
    #[test]
    fn an_unregistered_box_only_inherits_a_connection_when_there_is_no_choice() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        assert!(
            connection_for_box("stray-main").unwrap().is_none(),
            "none configured"
        );
        upsert_connection(Some("one"), "one", "https://one.example", None).unwrap();
        assert_eq!(
            connection_for_box("stray-main").unwrap().map(|c| c.id),
            Some("one".into())
        );
        upsert_connection(Some("two"), "two", "https://two.example", None).unwrap();
        assert!(
            connection_for_box("stray-main").unwrap().is_none(),
            "two backlogs and no repo to say which — refuse rather than guess"
        );
        // A *registered* repo with nothing picked is not a gap: it is "not tracked", and no number
        // of connections may override that.
        save_repos(&[Repo {
            id: "stray".into(),
            source: "/s".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        }])
        .unwrap();
        remove_connection("two").unwrap();
        assert!(
            connection_for_box("stray-main").unwrap().is_none(),
            "an explicit 'not tracked' outranks a sole connection"
        );
    }

    #[test]
    fn a_fresh_host_gets_no_connections_file() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        assert!(load_connections().unwrap().is_empty());
        assert!(
            !crate::state::home::connections(&dir).exists(),
            "reading no connections invents no file"
        );
    }

    // Removing a connection is a bigger edit than it looks: every repo pointing at it silently
    // stops tracking work. So it is refused, by name, rather than performed.
    #[test]
    fn a_connection_in_use_is_not_removed_out_from_under_its_repos() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        upsert_connection(
            Some("shared"),
            "shared",
            "https://shared.example",
            Some("pat"),
        )
        .unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: "shared".into(),
            ..Default::default()
        }])
        .unwrap();
        let e = remove_connection("shared").unwrap_err();
        assert!(e.contains("web"), "say which repo would lose tracking: {e}");
        assert!(remove_connection("ghost").is_err());
        set_repo_settings("web", None, Some("")).unwrap();
        remove_connection("shared").unwrap();
        assert!(load_connections().unwrap().is_empty());
        assert!(
            connection_token("shared").is_none(),
            "the credential goes with the connection — a token nothing points at is one nobody rotates"
        );
    }

    // An id becomes a filename under `tokens/`, so it is checked like one.
    #[test]
    fn a_connection_id_can_never_be_a_path() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        for bad in ["../evil", "a/b", ".ssh", "-lead", "UPPER"] {
            assert!(
                upsert_connection(Some(bad), "x", "https://x.example", Some("pat")).is_err(),
                "accepted {bad:?}"
            );
            assert!(set_connection_token(bad, "pat").is_err(), "wrote {bad:?}");
        }
        assert!(set_connection_token("", "pat").is_err());
        assert!(upsert_connection(None, "x", "not-a-url", None).is_err());
        // A derived id is always safe, however hostile the URL.
        let c = upsert_connection(None, "", "https://plane.example.com/mcp/", None).unwrap();
        assert_eq!(c.id, "plane-example-com", "mcp. stripped, dots to dashes");
        assert_eq!(c.label, "plane-example-com", "blank label ⇒ the host");
        assert_eq!(c.gateway_url, "https://plane.example.com");
        let d = upsert_connection(None, "", "https://plane.example.com", None).unwrap();
        assert_eq!(
            d.id, "plane-example-com-2",
            "a taken id is suffixed, never reused"
        );
    }

    // A project id is what an agent token binds to, and the only place a human ever sees one is
    // the Plane URL they are already looking at — so pasting that URL has to work.
    #[test]
    fn a_plane_project_is_read_out_of_whatever_was_pasted() {
        let id = "1e2a3b4c-5d6e-4f70-8912-abcdefabcdef";
        assert_eq!(plane_project_id(id).as_deref(), Some(id));
        assert_eq!(
            plane_project_id(&format!(
                "https://plane.example.net/acme/projects/{id}/issues"
            ))
            .as_deref(),
            Some(id)
        );
        assert_eq!(plane_project_id(&id.to_uppercase()).as_deref(), Some(id));
        assert_eq!(plane_project_id("  \n").as_deref(), None);
        assert_eq!(plane_project_id("my-project").as_deref(), None);
        // The dangerous near-miss: a longer hex run whose first 36 chars are uuid-shaped. Accepting
        // it would store a project that authenticates and then 403s inside a session hours later.
        assert_eq!(plane_project_id(&format!("{id}0")).as_deref(), None);
        assert_eq!(plane_project_id(&format!("0{id}")).as_deref(), None);
    }

    /// **A saved connection is checked once a box is given a token at it, and not before**
    /// (SKEIN-2149). What would make it fail: a gateway and token nobody tried said to be, or a mint
    /// from before the token or the gateway URL was changed still counting.
    #[test]
    fn a_connection_is_checked_by_a_mint_since_it_was_saved() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        let checked = || sync_status().connections[0].checked;
        upsert_connection(Some("shared"), "shared", "https://plane.example.com", None).unwrap();
        set_connection_token("shared", "skein-test-plane-secret").unwrap();
        assert!(sync_status().ready && !checked(), "nothing has tried it");
        record_minted("web-main", "shared").unwrap();
        assert!(checked(), "a box was given a token at it");
        // Later by the clock the files are dated by, however coarse it is.
        let later = |path: &std::path::Path, secs: u64| {
            let at = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
            fs::File::open(path).unwrap().set_modified(at).unwrap();
        };
        let minted = box_minted_path("web-main").unwrap();
        later(&connection_token_path("shared"), 10);
        assert!(!checked(), "the token has been replaced since");
        later(&minted, 20);
        assert!(checked());
        later(&crate::state::home::connections(&dir), 30);
        assert!(!checked(), "the gateway may have been changed since");
    }

    // The Plane token is the one credential whose leak would let someone bypass every lease in the
    // fleet, so where it lives and who can read it is a claim worth a test rather than a comment.
    #[test]
    fn a_connections_token_is_private_to_this_host_and_never_in_a_config_file() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        assert!(!sync_status().ready, "nothing configured ⇒ not ready");

        upsert_connection(Some("shared"), "shared", "https://plane.example.com", None).unwrap();
        assert!(!sync_status().ready, "a gateway alone cannot mint anything");
        set_connection_token("shared", "  skein-test-plane-secret  ").unwrap();
        assert_eq!(
            connection_token("shared")
                .map(|t| t.expose().to_string())
                .as_deref(),
            Some("skein-test-plane-secret"),
            "trimmed"
        );

        // Not in connections.json — the object the settings screen GETs.
        let listed = fs::read_to_string(crate::state::home::connections(&dir)).unwrap();
        assert!(
            !listed.contains("skein-test-plane-secret"),
            "the token must never be written where the settings form can read it: {listed}"
        );
        // ...and not in what the cockpit is told either.
        let status = sync_status();
        assert!(status.ready && status.connections[0].token_set);
        let json = serde_json::to_string(&status).unwrap();
        assert!(
            !json.contains("skein-test-plane-secret"),
            "leaked to the browser: {json}"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(
                crate::state::home::private(&dir)
                    .join("tokens")
                    .join("shared"),
            )
            .unwrap()
            .permissions()
            .mode();
            assert_eq!(mode & 0o777, 0o600, "the token file must be owner-only");
        }

        // A blank token on a save means "unchanged" — opening Settings to fix a URL must not
        // silently delete the credential that makes the connection work.
        upsert_connection(Some("shared"), "renamed", "https://plane.example.com", None).unwrap();
        assert!(
            connection_token("shared").is_some(),
            "a save is not a forget"
        );
        assert_eq!(sync_status().connections[0].label, "renamed");

        set_connection_token("shared", "").unwrap();
        assert!(connection_token("shared").is_none(), "empty forgets it");
        assert!(
            set_connection_token("shared", "").is_ok(),
            "forgetting twice is not an error"
        );
        assert!(!sync_status().ready);
    }

    #[test]
    fn the_gateway_endpoint_is_the_same_whichever_url_was_pasted() {
        let want = "https://plane.example.com/mcp";
        for pasted in [
            "https://plane.example.com",
            "https://plane.example.com/",
            "https://plane.example.com/mcp",
            "  https://plane.example.com/mcp  ",
        ] {
            assert_eq!(sync_mcp_url(pasted), want, "for {pasted:?}");
        }
    }

    // A refusal from the gateway is JSON written for a human. Showing "unexpected response" instead
    // sends the reader to the wrong place entirely — usually to the network, when the real problem
    // is that they pasted an agent token where a Plane one belongs.
    #[test]
    fn a_gateway_refusal_is_reported_in_the_gateways_own_words() {
        let body = r#"{"error":"UNAUTHENTICATED","message":"Plane rejected that personal token","recovery":"Create a new one under your profile"}"#;
        let said = gateway_said(body);
        assert!(
            said.contains("Plane rejected that personal token"),
            "{said}"
        );
        assert!(said.contains("Create a new one"), "{said}");
        // Not JSON at all — usually an HTML error page from something that is not the gateway.
        assert!(gateway_said("<html><body>404</body></html>").contains("html"));
        assert_eq!(gateway_said("   "), "the gateway returned nothing");
    }

    /// The same hash the scripts compute, so a fixture manifest says what a real install would have.
    /// Shelling out to `sha256sum` on purpose: a Rust implementation could agree with itself while
    /// disagreeing with the shell, which is the only thing that matters here.
    fn sha256_of(bytes: &[u8]) -> String {
        use std::io::Write;
        let mut child = Command::new("sha256sum")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let out = child.wait_with_output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .next()
            .unwrap()
            .to_string()
    }

    /// Run sync-refresh.sh against a store + project laid out like a wired box, and return its
    /// report (stdout is machine-readable, stderr is prose).
    fn refresh_run(
        store: &Path,
        project: &Path,
        boxhome: &Path,
        args: &[&str],
    ) -> (String, String) {
        let out = box_shell(
            boxhome
                .parent()
                .expect("a box home is under its test's directory"),
        )
        .arg(store.join("skein").join("bin").join("sync-refresh.sh"))
        .args(args)
        .env("HOME", boxhome)
        .env("WORKSPACE_DIR", project)
        .output()
        .unwrap();
        assert!(out.status.success(), "refresh must never fail a box");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The whole promise of the re-apply action in one test: it delivers a correction to what skein
    /// installed, and it does not touch what the box wrote.
    ///
    /// Worth doing end to end rather than unit-testing the classifier, because the failure that
    /// matters — silently overwriting a box's own rules — lives in the file handling, not the
    /// comparison. A box that finds its edits reverted has no reason to trust anything else here.
    #[test]
    fn a_refresh_replaces_what_skein_installed_and_keeps_what_the_box_wrote() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        let boxhome = home.join("boxhome");
        let state = boxhome.join(".local/state/skein");
        fs::create_dir_all(&state).unwrap();

        let slug = project.display().to_string().replace('/', "-");
        fs::write(state.join(format!("sync-{slug}.done")), "").unwrap();
        let src = store.join("skein").join("sync");

        // The skill: installed by skein, then upstream moved. The manifest carries what was written.
        fs::create_dir_all(store.join("skills/work-tracking")).unwrap();
        fs::write(store.join("skills/work-tracking/SKILL.md"), "OLD SKILL\n").unwrap();
        // The memory: the box rewrote it. No manifest entry can match, and it must survive.
        fs::create_dir_all(store.join("memory")).unwrap();
        fs::write(
            store.join("memory/work-tracking.md"),
            "the box's own words\n",
        )
        .unwrap();

        // The block: installed verbatim from the store, so it is skein's to correct. `block_of` in
        // the script reads the section without its trailing blank line, which is what is recorded.
        let block_now = fs::read_to_string(src.join("work-tracking.block.md")).unwrap();
        fs::write(
            project.join("CLAUDE.md"),
            format!("# proj\n\n---\n\n{block_now}\n## Later section\n\nkept\n"),
        )
        .unwrap();
        fs::write(
            state.join(format!("sync-{slug}.manifest")),
            format!(
                "skill\t{}\nmemory\t{}\nblock\t{}\n",
                sha256_of(b"OLD SKILL\n"),
                // A hash nothing can match: the box's memory is not what skein wrote.
                "0".repeat(64),
                sha256_of(block_now.trim_end().as_bytes()),
            ),
        )
        .unwrap();

        // Now move the reference on, exactly as a `git submodule update` + copy would.
        fs::write(src.join("work-tracking.skill.md"), "NEW SKILL\n").unwrap();
        fs::write(
            src.join("work-tracking.block.md"),
            "## Work tracking\n\nuse `decompose`, not capture per child\n",
        )
        .unwrap();

        let file = project.join("CLAUDE.md");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let was = fs::metadata(&file).unwrap().ino();
        let (report, _) = refresh_run(&store, &project, &boxhome, &[]);
        // A new file under the old one's name, so a stop part way leaves the old one whole.
        let now = fs::metadata(&file).unwrap();
        assert_ne!(now.ino(), was, "CLAUDE.md was rewritten in place");
        assert_eq!(now.permissions().mode() & 0o777, 0o640);

        assert!(
            report.contains("skill\tstale"),
            "the skill skein installed, now superseded, must be offered: {report}"
        );
        assert!(
            report.contains("memory\tyours"),
            "a memory the box rewrote must be recognised as the box's: {report}"
        );
        assert_eq!(
            fs::read_to_string(store.join("skills/work-tracking/SKILL.md")).unwrap(),
            "NEW SKILL\n",
            "the correction was not delivered"
        );
        assert_eq!(
            fs::read_to_string(store.join("memory/work-tracking.md")).unwrap(),
            "the box's own words\n",
            "skein overwrote an edit it could see — the one thing a refresh must never do"
        );
        let claude = fs::read_to_string(project.join("CLAUDE.md")).unwrap();
        assert!(
            claude.contains("use `decompose`, not capture per child"),
            "the block was not corrected: {claude}"
        );
        assert!(
            claude.contains("# proj")
                && claude.contains("## Later section")
                && claude.contains("kept"),
            "rewriting the section ate the rest of the file: {claude}"
        );
    }

    /// **A record of what skein installed that is there and cannot be read stops the refresh**: with
    /// `--force` too, nothing is rewritten and the record is left, and it says so.
    ///
    /// The skill is `unknown` without its record, which `--force` rewrites. A directory at the
    /// record's name, since no user reads one as a file, root included.
    ///
    /// What would make it fail: an unreadable record read as none (the skill is rewritten, and its
    /// new hash replaces every other entry).
    #[test]
    fn a_refresh_leaves_everything_while_its_record_cannot_be_read() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        let boxhome = home.join("boxhome");
        let state = boxhome.join(".local/state/skein");
        fs::create_dir_all(&state).unwrap();
        let slug = project.display().to_string().replace('/', "-");
        fs::write(state.join(format!("sync-{slug}.done")), "").unwrap();
        let record = state.join(format!("sync-{slug}.manifest"));
        fs::create_dir_all(&record).unwrap();
        let skill = store.join("skills/work-tracking/SKILL.md");
        fs::create_dir_all(skill.parent().unwrap()).unwrap();
        fs::write(&skill, "BEFORE\n").unwrap();

        let (_, said) = refresh_run(&store, &project, &boxhome, &["--force"]);
        assert!(
            said.contains("cannot read what skein installed here")
                && said.contains(&record.display().to_string()),
            "{said}"
        );
        assert_eq!(fs::read_to_string(&skill).unwrap(), "BEFORE\n");
        assert_eq!(fs::read_dir(&record).unwrap().count(), 0);
    }

    /// A box wired up before the manifest existed. Neither state is knowable, so the refusal has to
    /// be explicit rather than silently sorted into "stale" (overwrites edits) or "yours" (delivers
    /// nothing, forever).
    #[test]
    fn without_a_record_of_what_was_installed_a_refresh_asks_rather_than_guesses() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        let boxhome = home.join("boxhome");
        let state = boxhome.join(".local/state/skein");
        fs::create_dir_all(&state).unwrap();
        let slug = project.display().to_string().replace('/', "-");
        fs::write(state.join(format!("sync-{slug}.done")), "").unwrap();
        fs::create_dir_all(store.join("skills/work-tracking")).unwrap();
        fs::write(
            store.join("skills/work-tracking/SKILL.md"),
            "PRE-MANIFEST\n",
        )
        .unwrap();

        let (report, _) = refresh_run(&store, &project, &boxhome, &[]);
        assert!(report.contains("skill\tunknown"), "{report}");
        assert_eq!(
            fs::read_to_string(store.join("skills/work-tracking/SKILL.md")).unwrap(),
            "PRE-MANIFEST\n",
            "an unknown document was rewritten without being asked"
        );

        // `--force` is the evidence that was missing.
        let (forced, _) = refresh_run(&store, &project, &boxhome, &["--force"]);
        assert!(forced.contains("skill\tunknown"), "{forced}");
        assert_eq!(
            fs::read_to_string(store.join("skills/work-tracking/SKILL.md")).unwrap(),
            fs::read_to_string(store.join("skein/sync/work-tracking.skill.md")).unwrap(),
            "Replace did not take it"
        );
    }

    #[test]
    fn wiring_a_box_up_refuses_before_it_spends_anything() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        // Nothing configured: the error has to name which half is missing, because "not configured"
        // sends someone to re-check the field they already filled in.
        let e = sync_provision_box(&crate::util::Name::new("web-main").unwrap()).unwrap_err();
        assert!(e.contains("connection"), "{e}");
        upsert_connection(Some("shared"), "shared", "https://plane.example.com", None).unwrap();
        let e = sync_provision_box(&crate::util::Name::new("web-main").unwrap()).unwrap_err();
        assert!(e.contains("Plane token"), "{e}");
        // Configured, but the box is not running — refuse before minting a credential for a box
        // that cannot receive it.
        set_connection_token("shared", "skein-test-plane-x").unwrap();
        let e = sync_provision_box(&crate::util::Name::new("web-main").unwrap()).unwrap_err();
        // In full (SKEIN-752): it said "web-main is not running" and stopped.
        assert_eq!(
            e,
            "web-main is not running, and a box is wired up while it runs: start it with `skein \
             start web-main` or by opening it in the cockpit, then wire it up again"
        );
        // A connection with no gateway names where one is added (SKEIN-752).
        assert_eq!(
            sync_mint_token(
                "web-main",
                None,
                &SyncConnection {
                    id: "bare".into(),
                    label: "bare".into(),
                    gateway_url: " ".into(),
                }
            )
            .unwrap_err(),
            "the bare connection has no gateway URL yet — add it in Settings → Work tracking"
        );
        assert!(
            sync_mint_token(
                "web-main",
                None,
                &SyncConnection {
                    id: "shared".into(),
                    label: "shared".into(),
                    gateway_url: "http://127.0.0.1:9".into(),
                }
            )
            .is_err(),
            "minting must not be attempted against an unreachable gateway in a test"
        );
        // A curl that fails and says nothing: the refusal is skein's own words, and names the
        // gateway and where its address is checked (SKEIN-752). A stand-in ahead on `$PATH`, as
        // `repos::testkit::no_host_credential` puts its `gh`.
        let bin = dir.join("quiet-curl");
        fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(bin.join("curl"), "#!/bin/sh\nexit 7\n");
        env.set(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
        let why = sync_mint_token(
            "web-main",
            None,
            &SyncConnection {
                id: "shared".into(),
                label: "shared".into(),
                gateway_url: "http://127.0.0.1:9/".into(),
            },
        )
        .unwrap_err();
        assert!(
            why.starts_with("the gateway at http://127.0.0.1:9 could not be reached (")
                && why.ends_with(
                    ") — check that address in Settings → Work tracking, then wire the box up again"
                ),
            "{why}"
        );
    }

    // A destroyed box takes its disk with it, not its credential — the token is a bearer token and
    // nothing about it is bound to the box. Teardown therefore revokes it, and must not depend on
    // that succeeding: `sbx rm` has already run by then.
    #[test]
    fn retiring_a_box_retires_its_token_but_never_blocks_on_it() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        // Not configured at all ⇒ a silent no-op, so a destroy stays quiet for anyone not tracking.
        assert!(sync_revoke_token("web-main").is_ok(), "nothing to revoke");
        upsert_connection(Some("shared"), "shared", "https://plane.example.com", None).unwrap();
        assert!(
            sync_revoke_token("web-main").is_ok(),
            "a gateway with no stored PAT still has nothing to revoke"
        );
        // Configured, but pointed at nothing that answers: an error the caller LOGS rather than
        // one that aborts the teardown. The distinction is the whole point of the test.
        upsert_connection(
            Some("shared"),
            "shared",
            "http://127.0.0.1:9",
            Some("skein-test-plane-x"),
        )
        .unwrap();
        let why = sync_revoke_token("web-main")
            .expect_err("an unreachable gateway must be reported, not silently treated as revoked");
        // Which gateway, so the person told to revoke it by hand knows where (SKEIN-752).
        assert!(
            why.starts_with("the gateway at http://127.0.0.1:9 could not be reached (")
                && why.ends_with(')'),
            "{why}"
        );
    }

    // The installer is shell that runs inside a box, so reading it proves nothing. Run it against a
    // real store, a real project and a fake `claude`, and check what it actually did.
    #[test]
    fn the_store_installer_registers_the_box_then_writes_the_rules() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();

        // An ESTABLISHED box: a CLAUDE.md the team has evolved, memories they curated with their
        // own index, and a skills dir. Wiring up work
        // tracking must add to all of it and replace none of it.
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n\nsome direction\n").unwrap();
        fs::write(
            store.join("memory").join("MEMORY.md"),
            "- [Our own note](ours.md) — hard-won\n",
        )
        .unwrap();
        fs::write(store.join("memory").join("ours.md"), "the note itself\n").unwrap();
        fs::create_dir_all(store.join("skills").join("ours")).unwrap();
        fs::write(store.join("skills").join("ours").join("SKILL.md"), "ours\n").unwrap();

        // A `claude` that records how it was called. The registration is an argv claim — the URL,
        // the bearer, the scope — and argv is the only place that claim is observable.
        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("claude.log");
        crate::testutil::write_executable(
            bin.join("claude"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\nexit 0\n",
                log.display()
            ),
        );

        let boxhome = home.join("boxhome");
        fs::create_dir_all(&boxhome).unwrap();
        let run = || {
            box_shell(&home)
                .arg(store.join("skein").join("bin").join("sync-install.sh"))
                .env("HOME", &boxhome)
                .env("WORKSPACE_DIR", &project)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("SYNC_GATEWAY_URL", "https://gw.test/")
                .env("SYNC_AGENT_TOKEN", "skein-test-sync-agent")
                .output()
                .unwrap()
        };
        assert!(run().status.success());

        let calls = fs::read_to_string(&log).unwrap();
        // The plugin IS the registration for Claude now. Upstream ships the same `sync` server
        // inside it, so skein registering its own would shadow the plugin's — a hand-added entry
        // wins — and the box would end up with the tools and none of the monitor or hooks.
        // Over HTTPS by its URL, never the `owner/repo` shorthand the CLI may clone over ssh: a box
        // scoped to its own repository has no forwarded ssh-agent (SKEIN-1616).
        assert!(
            calls.contains("plugin marketplace add https://github.com/prateekreddy/sync.git"),
            "{calls}"
        );
        assert!(calls.contains("plugin install sync@sync"), "{calls}");
        assert!(
            !calls.contains("mcp add"),
            "skein must not register `sync` for Claude any more — the plugin declares it: {calls}"
        );
        // And the old one is taken away, because every box wired before today still carries it.
        assert!(calls.contains("mcp remove sync"), "{calls}");

        // The gateway still comes from the same place; only where it lands has changed. The plugin
        // declares its url as `${SYNC_MCP_URL:-…}`, which is upstream's supported seam and the only
        // one that survives a plugin update.
        let settings: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(boxhome.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(settings["env"]["SYNC_MCP_URL"], "https://gw.test/mcp");

        // The rules land only after registration, and they land in the STORE — this repo's
        // `.claude` — so every box of the repo sees them, not just the one that was wired up.
        let claude_md = fs::read_to_string(project.join("CLAUDE.md")).unwrap();
        assert!(claude_md.contains("## Work tracking"), "{claude_md}");
        assert!(
            claude_md.contains("some direction"),
            "it appends, never replaces"
        );
        assert!(store.join("memory/work-tracking.md").is_file());
        let index = fs::read_to_string(store.join("memory/MEMORY.md")).unwrap();
        assert!(index.contains("(work-tracking.md)"));

        // Nothing the box already had is touched. This is the whole contract for an existing box:
        // every write is an append or a create, never a replace.
        assert!(
            index.contains("[Our own note](ours.md)"),
            "the index was rewritten: {index}"
        );
        assert_eq!(
            fs::read_to_string(store.join("memory/ours.md")).unwrap(),
            "the note itself\n"
        );
        assert_eq!(
            fs::read_to_string(store.join("skills/ours/SKILL.md")).unwrap(),
            "ours\n"
        );

        // Once, then hands off: the box may delete what it does not want, and a later start must
        // not restore it. Re-running is also how a box start behaves, so this is the common path.
        fs::remove_file(store.join("memory/work-tracking.md")).unwrap();
        assert!(run().status.success());
        assert_eq!(
            fs::read_to_string(project.join("CLAUDE.md"))
                .unwrap()
                .matches("## Work tracking")
                .count(),
            1,
            "a second run appended the section again"
        );
        assert!(
            !store.join("memory/work-tracking.md").exists(),
            "a deleted memory came back — the box cannot make its own edits stick"
        );
    }

    /// **A CLAUDE.md git tracks is the repo's own, and a box start leaves it byte-identical**
    /// (SKEIN-1052), heading or not. A tracked file in a public repo used to be protected by its
    /// `## Work tracking` heading alone, so one rename put the owner's tracker section into every
    /// checkout's diff. The same start over an UNTRACKED CLAUDE.md still appends the section, which
    /// is what shows the run below reached the doc step rather than stopping short of it.
    #[test]
    fn a_tracked_claude_md_is_left_alone_and_an_untracked_one_still_gets_the_section() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (_store, project, bin, _log, boxhome) =
            token_box(&home, "sync_agent_0fake0test0token0");
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&project)
                .args(args)
                .env("HOME", &boxhome)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "CLAUDE.md"]);
        let tracked = fs::read(project.join("CLAUDE.md")).unwrap();
        assert!(!String::from_utf8_lossy(&tracked).contains("## Work tracking"));

        let out = token_box_start(&home, &project, &bin, &boxhome);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        assert!(said.contains("work tracking ready"), "{said}");
        assert_eq!(
            fs::read(project.join("CLAUDE.md")).unwrap(),
            tracked,
            "a box start wrote into a CLAUDE.md git tracks: {said}"
        );

        // The control: the same checkout, the file no longer tracked, and a fresh box.
        git(&["rm", "-q", "--cached", "CLAUDE.md"]);
        let home = tempdir();
        env.set("SKEIN_HOME", &home);
        let (_store, _p, bin, _log, boxhome) = token_box(&home, "sync_agent_0fake0test0token0");
        let out = token_box_start(&home, &project, &bin, &boxhome);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        let after = fs::read_to_string(project.join("CLAUDE.md")).unwrap();
        assert!(
            after.contains("## Work tracking") && after.starts_with("# proj\n"),
            "an untracked CLAUDE.md lacking the heading should get the section appended: {said}\n{after}"
        );
    }

    /// **A record of what skein installed that cannot be read is left, and the install says what it
    /// could not record.** A directory at the record's name, as in the refresh's test. What would
    /// make it fail: `note` reading it as none and writing its one line in its place.
    #[test]
    fn an_install_leaves_a_record_it_cannot_read_and_says_so() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (_store, project, bin, _log, boxhome) =
            token_box(&home, "sync_agent_0fake0test0token0");
        let slug = project.display().to_string().replace('/', "-");
        let record = boxhome.join(format!(".local/state/skein/sync-{slug}.manifest"));
        fs::create_dir_all(&record).unwrap();
        let out = token_box_start(&home, &project, &bin, &boxhome);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        assert!(said.contains("work tracking ready"), "{said}");
        assert!(
            said.contains("so the block it just installed is not recorded"),
            "{said}"
        );
        assert_eq!(fs::read_dir(&record).unwrap().count(), 0);
    }

    // The ordering claim, which until this test was only a comment: rules are written only AFTER a
    // runtime actually registered. An instruction to "call capture" in a box whose registration
    // failed is a rule the agent cannot follow and will learn to read past — and it would sit in
    // CLAUDE.md looking exactly like a working one.
    #[test]
    fn a_failed_registration_installs_no_rules_for_tools_that_are_not_there() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n").unwrap();

        // A `claude` that refuses — a bad URL, an unreachable gateway, a rejected token all land
        // here, so nothing registers.
        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(bin.join("claude"), "#!/bin/sh\nexit 1\n");
        let boxhome = home.join("boxhome");
        fs::create_dir_all(&boxhome).unwrap();

        let out = box_shell(&home)
            .arg(store.join("skein").join("bin").join("sync-install.sh"))
            .env("HOME", &boxhome)
            .env("WORKSPACE_DIR", &project)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SYNC_GATEWAY_URL", "https://gw.test")
            .env("SYNC_AGENT_TOKEN", "skein-test-sync-agent")
            .output()
            .unwrap();
        assert!(out.status.success(), "still must not gate startup");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains("no runtime registered"),
            "it has to say so: {said}"
        );
        assert!(
            !fs::read_to_string(project.join("CLAUDE.md"))
                .unwrap()
                .contains("Work tracking"),
            "rules were written for tools the box does not have"
        );
        assert!(!store.join("memory/work-tracking.md").exists());
        assert!(!store.join("skills/work-tracking/SKILL.md").exists());
        // And nothing was stamped, so fixing the cause and starting again still works.
        assert!(!boxhome.join(".local/state/skein").exists());
    }

    /// Wiring a repo to a tracker points every box of it at that gateway, in one write.
    ///
    /// The store is project scope for every box of the repo, and `env` is honoured there — so this
    /// reaches boxes that do not exist yet, which is what makes it one action per repo instead of
    /// one per box. Without it the plugin falls back to the default gateway compiled into it, and a
    /// box would quietly claim work on somebody else's tracker.
    #[test]
    fn a_repos_store_points_its_boxes_at_the_gateway_its_connection_names() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        fs::create_dir_all(&store).unwrap();

        crate::tracking::save_connections(&[crate::tracking::SyncConnection {
            id: "c1".into(),
            label: "ours".into(),
            gateway_url: "https://gw.test".into(),
        }])
        .unwrap();
        let repo = Repo {
            id: "r1".into(),
            source: "s".into(),
            store: store.display().to_string(),
            plane_project: String::new(),
            sync_connection: "c1".into(),
            ..Default::default()
        };
        save_repos(std::slice::from_ref(&repo)).unwrap();

        ensure_store(&store).unwrap();
        let gateway = store.join("skein/sync/gateway");
        // `/mcp` under the base, the same normalisation every other caller uses — a pasted endpoint
        // must not become `/mcp/mcp`.
        assert_eq!(
            fs::read_to_string(&gateway).unwrap().trim(),
            "https://gw.test/mcp"
        );

        // Unwired again: the file goes, rather than outliving the decision to disconnect. A stale
        // URL here is worse than none — it keeps pointing boxes at a tracker the repo has left.
        save_repos(&[Repo {
            sync_connection: String::new(),
            ..repo
        }])
        .unwrap();
        ensure_store(&store).unwrap();
        assert!(
            !gateway.exists(),
            "an unwired repo must stop pointing its boxes anywhere"
        );
    }

    /// A box with no minted token is still wired up: the URL alone is enough now.
    ///
    /// The token stopped being what Claude authenticates with the moment the plugin took over the
    /// server — it signs in over OAuth. Gating the whole install on a token would mean a repo could
    /// not be pointed at a tracker without one being minted per box, which is the per-box work this
    /// change exists to remove.
    #[test]
    fn the_url_alone_wires_a_box_up() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n").unwrap();

        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("claude.log");
        crate::testutil::write_executable(
            bin.join("claude"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\nexit 0\n",
                log.display()
            ),
        );

        // The URL arrives the way the host publishes it for the whole repo — a file in the store,
        // no token and no environment override anywhere. This is the chain end to end: the host
        // writes one file, and a box start turns it into that box's own user-scope setting, which
        // is the scope the plugin actually reads.
        fs::write(store.join("skein/sync/gateway"), "https://gw.test/mcp\n").unwrap();
        let boxhome = home.join("boxhome");
        fs::create_dir_all(&boxhome).unwrap();
        let out = box_shell(&home)
            .arg(store.join("skein").join("bin").join("sync-install.sh"))
            .env("HOME", &boxhome)
            .env("WORKSPACE_DIR", &project)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env_remove("SYNC_MCP_URL")
            .env_remove("SYNC_GATEWAY_URL")
            .env_remove("SYNC_AGENT_TOKEN")
            .output()
            .unwrap();
        assert!(out.status.success());

        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(
            calls.contains("plugin install sync@sync"),
            "no token is not a reason to skip the plugin: {} / {calls}",
            String::from_utf8_lossy(&out.stderr)
        );
        let settings: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(boxhome.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(settings["env"]["SYNC_MCP_URL"], "https://gw.test/mcp");
    }

    /// A box whose `~/.config/sync/env` holds a token, as `sync_provision_box` writes it.
    ///
    /// Its `claude` records every call and keeps `~/.claude.json` the way `mcp add-json -s user` and
    /// `mcp remove -s user` do, so a second start can see what the first one registered.
    fn token_box(home: &Path, token: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n").unwrap();
        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("claude.log");
        crate::testutil::write_executable(
            bin.join("claude"),
            format!(
                r#"#!/bin/sh
printf '%s\n' "$*" >> {log}
case "$*" in
"mcp add-json -s user sync "*) printf '{{"mcpServers":{{"sync":%s}}}}' "$6" > "$HOME/.claude.json" ;;
"mcp remove sync -s user") rm -f "$HOME/.claude.json" ;;
"mcp remove sync -s local" | "plugin list" | "plugin marketplace add "* | "plugin install sync@sync") ;;
*) printf '%s\n' "$*" >> {unmatched} ;;
esac
exit 0
"#,
                log = log.display(),
                unmatched = stub_unmatched(&bin).display()
            ),
        );
        let boxhome = home.join("boxhome");
        fs::create_dir_all(boxhome.join(".config/sync")).unwrap();
        fs::write(
            boxhome.join(".config/sync/env"),
            placed_env_file("https://gw.test/", token),
        )
        .unwrap();
        (store, project, bin, log, boxhome)
    }

    /// Where a `claude` stub in `bin` writes every call that matched none of its cases.
    fn stub_unmatched(bin: &Path) -> PathBuf {
        bin.with_file_name("claude.unmatched")
    }

    /// **A `claude` stub that matches none of its cases says so, by name** (SKEIN-396).
    ///
    /// A stub that falls through to a quiet default answers a call it was never written for as if
    /// it had been. Five stubs once read the prompt as `"$4"` after a flag moved it, matched
    /// nothing, and the suites blamed three different innocent things. Here the fall-through
    /// writes the call to [`stub_unmatched`] and every start asserts that file is empty, so a call
    /// whose argv changed shape, or one nobody wrote a case for, fails as this fixture and not as
    /// whatever the default answer led the script to do. A call the fixture means to answer with
    /// nothing has an empty case of its own. Not a non-zero exit: `sync-install.sh` reads some of
    /// these exits, so failing the call would change the path under test.
    fn assert_stub_matched(fixture: &str, bin: &Path) {
        let unmatched = fs::read_to_string(stub_unmatched(bin)).unwrap_or_default();
        assert!(
            unmatched.is_empty(),
            "the `claude` stub of tracking's `{fixture}` fixture matched none of its cases for \
             these calls, so the test below ran on a default answer nobody wrote:\n{unmatched}"
        );
    }

    /// One box start, with nothing about the token in the environment: only the placed file.
    fn token_box_start(
        home: &Path,
        project: &Path,
        bin: &Path,
        boxhome: &Path,
    ) -> std::process::Output {
        let out = box_shell(home)
            .arg(home.join("store/.claude/skein/bin/sync-install.sh"))
            .env("HOME", boxhome)
            .env("WORKSPACE_DIR", project)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env_remove("SYNC_GATEWAY_URL")
            .env_remove("SYNC_MCP_URL")
            .env_remove("SYNC_AGENT_TOKEN")
            .env_remove("SKEIN_SYNC_FORCE")
            .output()
            .unwrap();
        assert_stub_matched("token_box", bin);
        out
    }

    /// The `sync` entry a token box ended up with at user scope.
    fn user_sync_entry(boxhome: &Path) -> serde_json::Value {
        let raw = fs::read_to_string(boxhome.join(".claude.json")).unwrap_or_default();
        serde_json::from_str::<serde_json::Value>(&raw).unwrap_or_default()["mcpServers"]["sync"]
            .clone()
    }

    /// Run an entry's `headersHelper` the way Claude Code does: `sh -c`, the box's environment,
    /// and the server's name beside it.
    fn run_headers_helper(
        entry: &serde_json::Value,
        boxhome: &Path,
        session: Option<&str>,
    ) -> std::process::Output {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(
                entry["headersHelper"]
                    .as_str()
                    .expect("the entry has a headersHelper"),
            )
            .env_clear()
            .env("HOME", boxhome)
            .env("PATH", "/usr/bin:/bin")
            .env("CLAUDE_CODE_MCP_SERVER_NAME", "sync");
        if let Some(s) = session {
            cmd.env("CLAUDE_CODE_SESSION_ID", s);
        }
        cmd.output().unwrap()
    }

    /// SKEIN-1650: a box signs in to the tracker with the token skein minted into it, not by a
    /// browser OAuth it cannot finish. The `sync` server is a user-scope entry whose
    /// `headersHelper` reads `~/.config/sync/env`, at the same URL the plugin's entry expands —
    /// which is what makes Claude Code skip the plugin's as a duplicate, so the box has one `sync`
    /// server and not two. The token is in the placed file and in the helper's stdout, and nowhere
    /// else: not in an argument, not in a config, not in anything the installer prints.
    #[test]
    fn a_box_with_a_placed_token_signs_in_with_it_through_a_headers_helper() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let token = "sync_agent_0fake0test0token0";
        let (_store, project, bin, log, boxhome) = token_box(&home, token);

        let out = token_box_start(&home, &project, &bin, &boxhome);
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{said}");
        assert!(said.contains("work tracking ready"), "{said}");

        // Registered at user scope, at exactly the URL the plugin's entry is pointed at.
        let calls = fs::read_to_string(&log).unwrap();
        assert!(calls.contains("mcp add-json -s user sync "), "{calls}");
        let entry = user_sync_entry(&boxhome);
        let settings: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(boxhome.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(entry["type"], "http", "{entry}");
        assert_eq!(entry["url"], "https://gw.test/mcp", "{entry}");
        assert_eq!(
            entry["url"], settings["env"]["SYNC_MCP_URL"],
            "the entry and the plugin's server must share one URL, or Claude Code runs both"
        );
        // And the installer's own clean-up of skein's old entry did not take this one away.
        let last_sync_call = calls
            .lines()
            .rev()
            .find(|l| l.starts_with("mcp ") && l.contains(" sync"))
            .unwrap_or("");
        assert!(
            last_sync_call.starts_with("mcp add-json"),
            "the entry was removed after it was written: {calls}"
        );

        // The token went nowhere but the placed file.
        assert!(!calls.contains(token), "a token in claude's argv: {calls}");
        assert!(!said.contains(token), "the installer printed the token");
        assert!(
            !fs::read_to_string(boxhome.join(".claude.json"))
                .unwrap()
                .contains(token),
            "the token was written into the config"
        );

        // The helper prints the header Claude Code wants — a JSON object of strings — and
        // nothing on stderr, where a session would log it.
        let helped = run_headers_helper(&entry, &boxhome, Some("sess-1234"));
        assert!(helped.status.success(), "{helped:?}");
        assert!(helped.stderr.is_empty(), "{helped:?}");
        let headers: serde_json::Value = serde_json::from_slice(&helped.stdout).unwrap();
        assert_eq!(
            headers,
            serde_json::json!({
                "Authorization": format!("Bearer {token}"),
                "X-Sync-Session": "sess-1234",
            })
        );
        // Without the session's id it leaves `X-Sync-Session` to the static header beside it,
        // which takes the id the way the plugin's own entry does, rather than sending it empty.
        let helped = run_headers_helper(&entry, &boxhome, None);
        let headers: serde_json::Value = serde_json::from_slice(&helped.stdout).unwrap();
        assert_eq!(
            headers,
            serde_json::json!({ "Authorization": format!("Bearer {token}") })
        );
        assert_eq!(
            entry["headers"]["X-Sync-Session"],
            "${CLAUDE_CODE_SESSION_ID:-}"
        );

        // A rotated token is read at the next connect, with the entry untouched.
        let rotated = "sync_agent_0fake0rotated0";
        fs::write(
            boxhome.join(".config/sync/env"),
            placed_env_file("https://gw.test/", rotated),
        )
        .unwrap();
        let headers: serde_json::Value =
            serde_json::from_slice(&run_headers_helper(&entry, &boxhome, None).stdout).unwrap();
        assert_eq!(headers["Authorization"], format!("Bearer {rotated}"));

        // With the file gone the helper fails and prints nothing, which Claude Code reports as a
        // helper that did not return a value — not a header with an empty bearer.
        fs::remove_file(boxhome.join(".config/sync/env")).unwrap();
        let helped = run_headers_helper(&entry, &boxhome, None);
        assert!(!helped.status.success());
        assert!(helped.stdout.is_empty(), "{helped:?}");
    }

    /// **The server a token box registers is one whose `held` and `why` every box allows**
    /// (SKEIN-1666). Claude Code lists a server's tools as `mcp__<name>__<tool>`, so a box is
    /// started with a placed token, the name it registered is read off the `claude` call it made,
    /// and the two rules are looked for under that name and under the plugin's, in the list and in
    /// what the kit's merge reads ([`crate::probes::settings_defaults`]).
    ///
    /// What would make it fail: `mcp__sync__held` or `mcp__sync__why` leaving
    /// [`crate::probes::TRACKER_READ_TOOLS`] (a token box asks its person for `held`, and skein's
    /// mod skips its once-a-session ask); `sync-install.sh` registering the server under another
    /// name with the list left as it was (the stub matches only `sync`, and says so by name);
    /// `settings_defaults` writing some other list.
    #[test]
    fn the_server_a_token_box_registers_has_its_read_tools_allowed() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (_store, project, bin, log, boxhome) = token_box(&home, "sync_agent_0fake0test0token0");
        let out = token_box_start(&home, &project, &bin, &boxhome);
        assert!(out.status.success(), "{out:?}");

        let calls = fs::read_to_string(&log).unwrap();
        let names: Vec<&str> = calls
            .lines()
            .filter_map(|l| l.strip_prefix("mcp add-json -s user "))
            .filter_map(|rest| rest.split_whitespace().next())
            .collect();
        assert_eq!(
            names,
            ["sync"],
            "the servers a token box registered: {calls}"
        );

        let allowed = crate::probes::TRACKER_READ_TOOLS;
        assert_eq!(
            crate::probes::settings_defaults()["allow"],
            serde_json::json!(allowed),
            "the kit's merge reads some other list than the one every box is given"
        );
        for server in [names[0], "plugin_sync_sync"] {
            for tool in ["held", "why"] {
                let rule = format!("mcp__{server}__{tool}");
                assert!(
                    allowed.contains(&rule.as_str()),
                    "{rule} is not allowed, so a box that has {server} asks its person for \
                     {tool}: {allowed:?}"
                );
            }
        }
        assert_eq!(allowed.len(), 4, "held and why, and no other");
    }

    /// A start whose entry is already right reads one file and calls nothing: every box start
    /// runs this, ahead of the stamp gate.
    #[test]
    fn a_token_box_whose_entry_is_current_is_not_registered_again() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (_store, project, bin, log, boxhome) = token_box(&home, "sync_agent_0fake0");
        assert!(token_box_start(&home, &project, &bin, &boxhome)
            .status
            .success());
        fs::write(&log, "").unwrap();
        assert!(token_box_start(&home, &project, &bin, &boxhome)
            .status
            .success());
        let calls = fs::read_to_string(&log).unwrap();
        assert!(
            !calls.lines().any(|l| l.starts_with("mcp ")),
            "a current entry was rewritten: {calls}"
        );
        assert_eq!(user_sync_entry(&boxhome)["url"], "https://gw.test/mcp");
    }

    /// When the plugin's URL could not be written, the entry is not written either: the two would
    /// disagree, Claude Code would not take them for one server, and the box would get two.
    #[test]
    fn a_token_box_gets_no_entry_whose_url_the_plugin_does_not_share() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (_store, project, bin, log, boxhome) = token_box(&home, "sync_agent_0fake0");
        // A settings file the installer cannot parse is one it refuses to rewrite.
        fs::create_dir_all(boxhome.join(".claude")).unwrap();
        fs::write(boxhome.join(".claude/settings.json"), "{ not json").unwrap();
        let out = token_box_start(&home, &project, &bin, &boxhome);
        assert!(out.status.success());
        let calls = fs::read_to_string(&log).unwrap();
        assert!(!calls.contains("mcp add-json"), "{calls}");
        assert!(user_sync_entry(&boxhome).is_null());
    }

    /// A box wired up before the plugin existed still gets it.
    ///
    /// This is the whole reason the plugin sits ahead of the stamp gate. The stamp means "this box
    /// owns its CLAUDE.md, memory and skill now", and re-asserting over it is what that gate exists
    /// to prevent — but the plugin is not a re-assertion, it is something upstream started shipping
    /// after these boxes were wired. Behind the gate it would have reached only boxes created from
    /// here on, which for an established fleet is none of them.
    #[test]
    fn an_already_wired_box_still_picks_up_the_plugin() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        // The box's own CLAUDE.md, as it has evolved since — untouched by anything below.
        fs::write(project.join("CLAUDE.md"), "# proj\n\nours\n").unwrap();

        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("claude.log");
        crate::testutil::write_executable(
            bin.join("claude"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\nexit 0\n",
                log.display()
            ),
        );

        // Wired up on some earlier day: the stamp is there, and so is the skill it installed.
        let boxhome = home.join("boxhome");
        let state = boxhome.join(".local/state/skein");
        fs::create_dir_all(&state).unwrap();
        let slug = project.display().to_string().replace('/', "-");
        fs::write(state.join(format!("sync-{slug}.done")), "").unwrap();

        let out = box_shell(&home)
            .arg(store.join("skein").join("bin").join("sync-install.sh"))
            .env("HOME", &boxhome)
            .env("WORKSPACE_DIR", &project)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SYNC_GATEWAY_URL", "https://gw.test/")
            .env("SYNC_AGENT_TOKEN", "skein-test-sync-agent")
            .output()
            .unwrap();
        assert!(out.status.success());

        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(
            calls.contains("plugin install sync@sync"),
            "a stamped box must still get the plugin: {calls}"
        );
        assert!(
            boxhome.join(".claude/skein-sync-plugin.done").is_file(),
            "and record it beside the plugin, so the next start is a file test rather than a \
             subprocess"
        );
        // Everything the stamp protects is still untouched: the gate did its job for the things it
        // was guarding, and only the plugin came through ahead of it.
        assert_eq!(
            fs::read_to_string(project.join("CLAUDE.md")).unwrap(),
            "# proj\n\nours\n"
        );

        // Second start: the marker is believed, and `claude` is not asked again.
        fs::write(&log, "").unwrap();
        let out = box_shell(&home)
            .arg(store.join("skein").join("bin").join("sync-install.sh"))
            .env("HOME", &boxhome)
            .env("WORKSPACE_DIR", &project)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SYNC_GATEWAY_URL", "https://gw.test/")
            .env("SYNC_AGENT_TOKEN", "skein-test-sync-agent")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(
            !fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("plugin install"),
            "installed once, then the box owns it — removing it must stay removed"
        );
    }

    /// **A box already set up still points its tracker at the gateway its repo publishes, and
    /// follows it when it moves** (SKEIN-1340). The URL used to be written only past the stamp
    /// gate, so a stamped box — set up before the setting existed, or seeded with another box's
    /// stamps (SKEIN-1233) — never got it, and its plugin reached a built-in gateway instead: "the
    /// sync server isn't connected here (SYNC_MCP_URL isn't set)".
    ///
    /// What would make it fail: the URL written behind the stamp gate again (no `SYNC_MCP_URL`
    /// after the first start, the old one after the second); the gate letting anything else
    /// through (the box's CLAUDE.md changes).
    #[test]
    fn a_stamped_box_still_follows_the_gateway_its_repo_publishes() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (store, project, bin, _log, boxhome) = plugin_box(&home);
        fs::write(project.join("CLAUDE.md"), "# proj\n\nours\n").unwrap();
        let state = boxhome.join(".local/state/skein");
        fs::create_dir_all(&state).unwrap();
        let slug = project.display().to_string().replace('/', "-");
        fs::write(state.join(format!("sync-{slug}.done")), "").unwrap();

        let start = || {
            let out = box_shell(&home)
                .arg(store.join("skein").join("bin").join("sync-install.sh"))
                .env("HOME", &boxhome)
                .env("WORKSPACE_DIR", &project)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env_remove("SYNC_MCP_URL")
                .env_remove("SYNC_GATEWAY_URL")
                .env_remove("SYNC_AGENT_TOKEN")
                .env_remove("SKEIN_SYNC_FORCE")
                .output()
                .unwrap();
            assert!(out.status.success());
            assert_stub_matched("plugin_box", &bin);
            let settings: serde_json::Value = serde_json::from_str(
                &fs::read_to_string(boxhome.join(".claude/settings.json")).unwrap_or_default(),
            )
            .unwrap_or_default();
            settings["env"]["SYNC_MCP_URL"].clone()
        };
        fs::write(store.join("skein/sync/gateway"), "https://gw.test/mcp\n").unwrap();
        assert_eq!(
            start(),
            "https://gw.test/mcp",
            "a stamped box got no gateway"
        );
        fs::write(store.join("skein/sync/gateway"), "https://gw2.test/mcp\n").unwrap();
        assert_eq!(
            start(),
            "https://gw2.test/mcp",
            "a stamped box kept the gateway its repo moved away from"
        );
        assert_eq!(
            fs::read_to_string(project.join("CLAUDE.md")).unwrap(),
            "# proj\n\nours\n",
            "the gate let more than the gateway through"
        );
    }

    /// A box with no installer or refresh script under its fleet's `.skein` says so, and blames
    /// that, not "this box's store" (SKEIN-1155): both helpers run from skein's read-only plugin
    /// there (SKEIN-1149), and the store has nothing to do with their absence. Run through `bash`
    /// rather than read as Rust strings, because the apostrophe is a quote closed and reopened.
    ///
    /// What would make it fail: either sentence reworded, or its `'\\''` escape broken.
    #[test]
    fn a_box_with_no_fleet_helper_blames_its_fleets_skein() {
        let empty = tempdir();
        let run = |script: &str| {
            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(script)
                .env("SKEIN_FLEET_ROOT", empty.as_ref() as &Path)
                .output()
                .unwrap();
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        };
        assert_eq!(
            run(SYNC_INSTALL_IN_BOX).trim_end(),
            "skein: this box has no sync installer — its fleet's .skein does not carry one"
        );
        assert_eq!(
            run(&sync_refresh_in_box(false)).trim_end(),
            "skein: this box has no refresh script — its fleet's .skein does not carry one"
        );
    }

    /// **A box whose repo is unwired gives back the `SYNC_MCP_URL` skein wrote, and only that one**
    /// (SKEIN-1343). The script used to stop at "no URL" and leave the old one in the box's
    /// `~/.claude/settings.json`, so its plugin went on reaching a gateway the repo had left.
    ///
    /// The second start runs with `SYNC_MCP_URL` already in its environment, because under Claude
    /// Code it is: the session exports `settings.json`'s `env`, so the stale value is offered back
    /// as if it were an override.
    ///
    /// What would make it fail: the `exit 0` leaving the setting alone again, or the inherited
    /// value taken as an override (the first assertion); removing the setting whatever its value
    /// (the second).
    #[test]
    fn an_unwired_repos_box_loses_the_url_skein_wrote_but_keeps_one_set_by_hand() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (store, project, bin, _log, boxhome) = plugin_box(&home);
        let settings_path = boxhome.join(".claude/settings.json");
        let start = |inherited: Option<&str>| {
            let mut cmd = box_shell(&home);
            cmd.arg(store.join("skein").join("bin").join("sync-install.sh"))
                .env("HOME", &boxhome)
                .env("WORKSPACE_DIR", &project)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env_remove("SYNC_MCP_URL")
                .env_remove("SYNC_GATEWAY_URL")
                .env_remove("SYNC_AGENT_TOKEN")
                .env_remove("SKEIN_SYNC_FORCE");
            if let Some(url) = inherited {
                cmd.env("SYNC_MCP_URL", url);
            }
            let out = cmd.output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_stub_matched("plugin_box", &bin);
            let settings: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&settings_path).unwrap_or_default())
                    .unwrap_or_default();
            settings["env"]["SYNC_MCP_URL"].clone()
        };

        fs::write(store.join("skein/sync/gateway"), "https://gw.test/mcp\n").unwrap();
        assert_eq!(
            start(None),
            "https://gw.test/mcp",
            "the wired box got no URL, so its removal below would prove nothing"
        );
        fs::remove_file(store.join("skein/sync/gateway")).unwrap();
        assert_eq!(
            start(Some("https://gw.test/mcp")),
            serde_json::Value::Null,
            "a box whose repo was unwired kept the SYNC_MCP_URL skein wrote for it"
        );

        // Set by hand, with skein's record of its own earlier write still there to be confused with.
        fs::write(store.join("skein/sync/gateway"), "https://gw.test/mcp\n").unwrap();
        start(None);
        fs::remove_file(store.join("skein/sync/gateway")).unwrap();
        let mut settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
        settings["env"]["SYNC_MCP_URL"] = "https://mine.test/mcp".into();
        fs::write(&settings_path, settings.to_string()).unwrap();
        assert_eq!(
            start(None),
            "https://mine.test/mcp",
            "a SYNC_MCP_URL set by hand was removed as if skein had written it"
        );
    }

    /// A box laid out for the plugin tests: a store, a project, and a `claude` on PATH that keeps
    /// Claude Code's own record of installed plugins the way the real one does, so the script's
    /// file test and its `plugin list` both see what the fake installed. Returns the store, the
    /// project, the fake's bin dir, the log of its calls, and the box's home.
    fn plugin_box(home: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n").unwrap();
        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("claude.log");
        crate::testutil::write_executable(bin.join("claude"), format!(
                "#!/bin/sh\n\
                 printf '%s\\n' \"$*\" >> {log}\n\
                 rec=\"$HOME/.claude/plugins/installed_plugins.json\"\n\
                 case \"$*\" in\n\
                 \"plugin install sync@sync\")\n\
                 mkdir -p \"$HOME/.claude/plugins\"\n\
                 printf '{{\"version\":2,\"plugins\":{{\"sync@sync\":[]}}}}' > \"$rec\" ;;\n\
                 \"plugin list\") grep -q '\"sync@sync\"' \"$rec\" 2>/dev/null && echo '  sync@sync' ;;\n\
                 \"plugin marketplace add \"* | \"plugin marketplace update sync\" | \"mcp remove sync -s \"*) ;;\n\
                 *) printf '%s\\n' \"$*\" >> {unmatched} ;;\n\
                 esac\n\
                 exit 0\n",
                log = log.display(),
                unmatched = stub_unmatched(&bin).display()
            ));
        let boxhome = home.join("boxhome");
        fs::create_dir_all(&boxhome).unwrap();
        (store, project, bin, log, boxhome)
    }

    fn plugin_box_start(store: &Path, project: &Path, bin: &Path, boxhome: &Path) {
        let out = box_shell(
            boxhome
                .parent()
                .expect("a box home is under its test's directory"),
        )
        .arg(store.join("skein").join("bin").join("sync-install.sh"))
        .env("HOME", boxhome)
        .env("WORKSPACE_DIR", project)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("SYNC_GATEWAY_URL", "https://gw.test/")
        .env_remove("SKEIN_SYNC_FORCE")
        .output()
        .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_stub_matched("plugin_box", bin);
    }

    /// SKEIN-1233. A new box's `~/.local/state` was seeded by copying the sandbox's, which is the
    /// privileged box's own home, so it arrived carrying that box's `sync-plugin.done`; SKEIN-1234
    /// stopped the copy, and boxes seeded before then still hold one. The plugin itself lives in
    /// the box's own `~/.claude`, which has none. Believing the copied marker left seventeen boxes
    /// of eighteen without the plugin; the box must decide from its own `~/.claude`.
    #[test]
    fn a_box_seeded_with_another_boxs_plugin_marker_still_gets_the_plugin() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (store, project, bin, log, boxhome) = plugin_box(&home);
        // What the seed hands a new box: the privileged box's marker, and no plugin of its own.
        let seeded = boxhome.join(".local/state/skein");
        fs::create_dir_all(&seeded).unwrap();
        fs::write(seeded.join("sync-plugin.done"), "").unwrap();
        assert!(!boxhome
            .join(".claude/plugins/installed_plugins.json")
            .exists());

        plugin_box_start(&store, &project, &bin, &boxhome);

        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(
            calls.contains("plugin install sync@sync"),
            "a marker copied from another box's home decided this box's plugin: {calls}"
        );
        assert!(
            fs::read_to_string(boxhome.join(".claude/plugins/installed_plugins.json"))
                .unwrap()
                .contains("\"sync@sync\""),
            "the box ends up with the plugin in its own ~/.claude"
        );
    }

    /// The owner's rule, kept across the marker's move: a box that removed the plugin itself is
    /// not given it back. Started from a box that had the plugin BEFORE the marker moved — so it
    /// has the plugin and no new marker — because that is the case the move could break: its first
    /// start after the change must record the plugin, or its later removal reads as "never had it".
    #[test]
    fn a_box_that_removed_the_plugin_itself_does_not_get_it_back() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let (store, project, bin, log, boxhome) = plugin_box(&home);
        let record = boxhome.join(".claude/plugins/installed_plugins.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(&record, r#"{"version":2,"plugins":{"sync@sync":[]}}"#).unwrap();

        plugin_box_start(&store, &project, &bin, &boxhome);
        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(
            !calls.contains("plugin install"),
            "a box that has the plugin is not installed over: {calls}"
        );

        // The box removes it, as `claude plugin uninstall` would.
        fs::write(&record, r#"{"version":2,"plugins":{}}"#).unwrap();
        fs::write(&log, "").unwrap();
        plugin_box_start(&store, &project, &bin, &boxhome);
        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(
            !calls.contains("plugin install") && !calls.contains("marketplace add"),
            "a box that removed the plugin itself got it back at its next start: {calls}"
        );
    }

    /// With the plugin installed, skein must NOT also write its own copy of
    /// the skill.
    ///
    /// Two copies of one skill is a fork, not a redundancy. The vendored copy is pinned to whatever
    /// upstream commit skein last pulled, so the first time an argument name changes the box holds
    /// two contradictory descriptions of the same tool with nothing to say which is older — and the
    /// skill's own advice is to trust the tool list over anything written in it, which is advice a
    /// stale copy gives just as confidently.
    #[test]
    fn the_plugins_skill_is_not_shadowed_by_a_vendored_copy() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n").unwrap();

        let bin = home.join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(bin.join("claude"), "#!/bin/sh\nexit 0\n");

        let boxhome = home.join("boxhome");
        fs::create_dir_all(&boxhome).unwrap();
        let out = box_shell(&home)
            .arg(store.join("skein").join("bin").join("sync-install.sh"))
            .env("HOME", &boxhome)
            .env("WORKSPACE_DIR", &project)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SYNC_GATEWAY_URL", "https://gw.test/")
            .env("SYNC_AGENT_TOKEN", "skein-test-sync-agent")
            .output()
            .unwrap();
        assert!(out.status.success());

        assert!(
            !store.join("skills/work-tracking/SKILL.md").exists(),
            "the plugin ships this skill and keeps it current; skein's pinned copy must not sit \
             beside it: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // The two skein still owns, because the plugin cannot write either: the block is per-repo
        // and always in context, and the memory is in skein's own format.
        let claude_md = fs::read_to_string(project.join("CLAUDE.md")).unwrap();
        assert!(claude_md.contains("## Work tracking"), "{claude_md}");
        assert!(store.join("memory/work-tracking.md").is_file());
    }

    // A box with no credentials is not a broken box: startup runs this on every box, so it has to
    // be silent and change nothing until there is something to register.
    #[test]
    fn the_store_installer_does_nothing_at_all_without_credentials() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let store = home.join("store").join(".claude");
        ensure_store(&store).unwrap();
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("CLAUDE.md"), "# proj\n").unwrap();
        let boxhome = home.join("boxhome");
        fs::create_dir_all(&boxhome).unwrap();

        let out = box_shell(&home)
            .arg(store.join("skein").join("bin").join("sync-install.sh"))
            .env("HOME", &boxhome)
            .env("WORKSPACE_DIR", &project)
            .env_remove("SYNC_GATEWAY_URL")
            .env_remove("SYNC_AGENT_TOKEN")
            // Cleared explicitly, because this one is inherited from the *developer's* environment
            // rather than set by the fixture: Claude Code injects `env` from settings into every
            // subprocess it spawns, so a machine that has this variable set at all would otherwise
            // make the installer wire a box up here and the test would fail describing a bug that
            // does not exist.
            .env_remove("SYNC_MCP_URL")
            .output()
            .unwrap();
        assert!(out.status.success(), "it must never gate a box's startup");
        assert!(
            out.stderr.is_empty(),
            "a box without a tracker should start silently: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!fs::read_to_string(project.join("CLAUDE.md"))
            .unwrap()
            .contains("Work tracking"));
        assert!(!store.join("memory/work-tracking.md").exists());
    }

    // The wiring, not the helper: a correct `sync_revoke_token` that teardown never calls leaves
    // exactly the live credential this exists to retire. Proven against a real socket, so the whole
    // path — destroy → curl → method, URL and bearer — is what is asserted.
    #[test]
    fn destroying_a_box_actually_sends_the_revocation() {
        use std::io::{Read, Write};
        let _g = env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        // And the fleet root, since SKEIN-736: `destroy_box` now asks `fleet::presence`
        // whether the box is really gone before removing what skein decided about it, and
        // `util::fleet_root` refuses an unpinned test rather than falling back to `/boxes` — a live
        // fleet on any machine running skein. Through `env_pins`, so it goes back on a failing
        // assertion too (SKEIN-696).
        let fleet = tempdir();
        env.set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Deadlined, not blocking: a regression here is "teardown stopped calling revoke", and a
        // blocking accept() turns that into a hung suite instead of a red test — which is how a
        // guard stops being read at all.
        listener.set_nonblocking(true).unwrap();
        let seen = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut buf = [0u8; 2048];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 22\r\n\r\n{\"revoked\":\"pro/gone\"}",
                        );
                        return String::from_utf8_lossy(&buf[..n]).into_owned();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return String::new(); // nothing ever asked to revoke
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(e) => return format!("accept failed: {e}"),
                }
            }
        });

        upsert_connection(
            Some("shared"),
            "shared",
            &format!("http://127.0.0.1:{port}"),
            Some("skein-test-plane-secret"),
        )
        .unwrap();
        // The box is placed and its teardown's crossing succeeds having done nothing, so what is
        // under test is only what destroy asks the gateway.
        crate::testutil::placed("gone");
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);

        destroy_box(&crate::util::Name::new("gone").unwrap()).unwrap();
        let request = seen.join().unwrap();
        assert!(
            !request.is_empty(),
            "teardown never asked the gateway to revoke anything — the box is gone, its token is not"
        );
        assert!(
            request.starts_with("DELETE /v1/agent-tokens/gone "),
            "{request}"
        );
        assert!(
            request.contains("Authorization: Bearer skein-test-plane-secret"),
            "the PAT is what authorises a revocation — the box's own token cannot: {request}"
        );
    }

    /// A gateway that answers one request, as `revoked`, and hands back what it was asked — or an
    /// empty string when nothing asked within the deadline.
    fn one_revocation() -> (u16, std::thread::JoinHandle<String>) {
        answering_once(r#"{"revoked":"pro/worker"}"#)
    }

    /// A gateway that answers one request with `body`, and hands back what it was asked — or an
    /// empty string when nothing asked within the deadline.
    fn answering_once(body: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let seen = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut buf = [0u8; 2048];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let _ = stream.write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        );
                        return String::from_utf8_lossy(&buf[..n]).into_owned();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return String::new();
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(e) => return format!("accept failed: {e}"),
                }
            }
        });
        (port, seen)
    }

    /// A port where a connection is refused: port 1, which nothing in a test binds, and which no
    /// `bind(0)` or outgoing connection is ever handed, being below the ephemeral range. It was a
    /// number bound and let go, back in that range at once, where a sibling's server could take it
    /// and answer what was meant to be refused (SKEIN-795, SKEIN-1963).
    fn nobody_listening() -> u16 {
        1
    }

    /// **Moving a box off the connection that minted its token revokes that token there**
    /// (SKEIN-1333), for both ways off it: another connection, and "not tracked".
    ///
    /// What would make it fail: `set_box_tracking` writing the choice and nothing else (no request
    /// reaches the old gateway, and the box goes on claiming work with a live token);
    /// `sync_revoke_token` asking the box's CURRENT connection rather than the one that minted the
    /// token (the DELETE carries the new connection's Plane token, or goes nowhere for "not
    /// tracked"); or the record kept after a revocation.
    #[test]
    fn changing_a_boxs_tracking_revokes_the_token_minted_at_the_old_connection() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        for choice in ["other", ""] {
            let (port, seen) = one_revocation();
            upsert_connection(
                Some("old"),
                "old",
                &format!("http://127.0.0.1:{port}"),
                Some("skein-test-old-plane"),
            )
            .unwrap();
            upsert_connection(
                Some("other"),
                "other",
                &format!("http://127.0.0.1:{}", nobody_listening()),
                Some("skein-test-other-plane"),
            )
            .unwrap();
            set_box_tracking(&crate::util::Name::new("worker").unwrap(), Some("old")).unwrap();
            record_minted("worker", "old").unwrap();

            set_box_tracking(&crate::util::Name::new("worker").unwrap(), Some(choice)).unwrap();
            let request = seen.join().unwrap();
            assert!(
                request.starts_with("DELETE /v1/agent-tokens/worker ")
                    && request.contains("Authorization: Bearer skein-test-old-plane"),
                "moving the box to {choice:?} did not revoke its token at the connection that \
                 minted it: {request:?}"
            );
            assert_eq!(
                box_minted_at("worker"),
                None,
                "a revoked token is still recorded"
            );
            assert_eq!(
                box_tracking(&crate::util::Name::new("worker").unwrap())
                    .unwrap()
                    .as_deref(),
                Some(choice)
            );
        }
    }

    /// **A queue of revocations skein cannot read is never written over**, and a change that would
    /// have to queue one is refused with the file named, the box's record of its token kept.
    ///
    /// What would make it fail: `pending_revocations` taking a failed read, or a line it cannot
    /// make out, as nothing waiting. The write after it would drop `web-two`'s entry, and that
    /// token would stay live at its tracker with nothing to revoke it.
    #[test]
    fn revocations_skein_cannot_read_are_never_written_over() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        let gone = format!("http://127.0.0.1:{}", nobody_listening());
        upsert_connection(Some("old"), "old", &gone, Some("skein-test-old-plane")).unwrap();
        queue_revocation("web-two", "old").unwrap();
        let file = pending_revocations_path();
        let damaged = format!("{}web-thr", fs::read_to_string(&file).unwrap());
        fs::write(&file, &damaged).unwrap();

        let worker = crate::util::Name::new("worker").unwrap();
        record_minted("worker", "old").unwrap();
        for why in [
            set_box_tracking(&worker, Some("")).unwrap_err(),
            retry_pending_revocations().unwrap_err(),
            settle_pending_before_forgetting("old", "it is removed").unwrap_err(),
        ] {
            assert!(why.contains(&file.display().to_string()), "{why}");
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), damaged);
        assert_eq!(box_minted_at("worker").as_deref(), Some("old"));
        assert_eq!(box_tracking(&worker), Ok(None), "the change went through");
    }

    /// **A box whose record of its token cannot be read keeps its tracking, and says which file.**
    /// What would make it fail: `set_box_tracking` reading the record as "no token": the change
    /// goes through, and the token the box holds is neither revoked nor queued.
    #[test]
    fn a_token_record_skein_cannot_read_refuses_the_change() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        let worker = crate::util::Name::new("worker").unwrap();
        // A directory at the name: no user reads one as a file, root included.
        let record = box_minted_path("worker").unwrap();
        fs::create_dir_all(&record).unwrap();
        let why = set_box_tracking(&worker, Some("")).unwrap_err();
        assert!(why.contains(&record.display().to_string()), "{why}");
        assert_eq!(box_tracking(&worker), Ok(None), "the change went through");
    }

    /// **Nothing that a box's token depends on goes while its record cannot be read**: the
    /// connection, its Plane token and the repo's choice of it are all kept, naming the file; the
    /// box's revocation is not sent on a guess; and one waiting is left for a later pass.
    ///
    /// What would make it fail: any of them reading the record as "no token": the connection is
    /// removed under a live token, the repo changes with no word about it, or the token the box may
    /// be using is revoked.
    #[test]
    fn a_token_record_skein_cannot_read_keeps_what_could_revoke_it() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        upsert_connection(
            Some("old"),
            "old",
            &format!("http://127.0.0.1:{}", nobody_listening()),
            Some("skein-test-old-plane"),
        )
        .unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            sync_connection: "old".into(),
            ..Default::default()
        }])
        .unwrap();
        queue_revocation("web-worker", "old").unwrap();
        let record = box_minted_path("web-worker").unwrap();
        fs::create_dir_all(&record).unwrap();

        for (what, refused) in [
            ("the connection", remove_connection("old").map(drop)),
            ("its Plane token", forget_connection_token("old").map(drop)),
            (
                "the repo's change",
                retire_tokens_for_repo_change("web", "").map(drop),
            ),
            ("the revocation", sync_revoke_token("web-worker")),
        ] {
            let why = refused.expect_err(what);
            assert!(why.contains(&record.display().to_string()), "{what}: {why}");
        }
        assert_eq!(load_connections().unwrap().len(), 1);
        assert!(connection_token("old").is_some());
        assert_eq!(retry_pending_revocations().unwrap(), Vec::<String>::new());
        assert_eq!(
            pending_revocations().unwrap(),
            [("web-worker".to_string(), "old".to_string())]
        );
    }

    /// **When the old token cannot be revoked, the change goes through, says so, and the
    /// revocation is tried again until the tracker answers** (SKEIN-1333, the owner's decision of
    /// 2026-10-26: save and warn).
    ///
    /// What would make it fail: the change refused as before (`unwrap` on the `Err`); no warning
    /// (`Ok(None)`); the revocation not queued (`pending_revocations` empty, and the retry sends
    /// nothing); the retry asking anywhere but the connection that minted the token; a revoked
    /// entry kept; or the retry revoking a token the box was given at that connection since.
    #[test]
    fn a_tracking_change_whose_revocation_fails_goes_through_warns_and_retries() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        upsert_connection(
            Some("old"),
            "old",
            &format!("http://127.0.0.1:{}", nobody_listening()),
            Some("skein-test-old-plane"),
        )
        .unwrap();
        set_box_tracking(&crate::util::Name::new("worker").unwrap(), Some("old")).unwrap();
        record_minted("worker", "old").unwrap();

        let warning = set_box_tracking(&crate::util::Name::new("worker").unwrap(), Some(""))
            .unwrap()
            .expect("the change went through without a word about the token");
        assert!(
            warning.starts_with("worker's work tracking is changed, but the token old gave it")
                && warning.contains("revoke the agent worker there by hand"),
            "{warning}"
        );
        assert_eq!(
            box_tracking(&crate::util::Name::new("worker").unwrap())
                .unwrap()
                .as_deref(),
            Some("")
        );
        assert_eq!(box_minted_at("worker"), None);
        let queued = vec![("worker".to_string(), "old".to_string())];
        assert_eq!(pending_revocations().unwrap(), queued);

        // The tracker still down: the retry says nothing, and the entry stays.
        assert!(retry_pending_revocations().unwrap().is_empty());
        assert_eq!(pending_revocations().unwrap(), queued);

        // It answers: the next retry revokes there, with that connection's Plane token.
        let (port, seen) = one_revocation();
        moved_to("old", &format!("http://127.0.0.1:{port}"));
        assert_eq!(retry_pending_revocations().unwrap().len(), 1);
        let request = seen.join().unwrap();
        assert!(
            request.starts_with("DELETE /v1/agent-tokens/worker ")
                && request.contains("Authorization: Bearer skein-test-old-plane"),
            "{request:?}"
        );
        assert!(pending_revocations().unwrap().is_empty());

        // An entry for a box wired up at that connection again is dropped, never sent: the
        // gateway names a token by its agent, so it would retire the box's new one.
        let (port, seen) = one_revocation();
        moved_to("old", &format!("http://127.0.0.1:{port}"));
        queue_revocation("worker", "old").unwrap();
        record_minted("worker", "old").unwrap();
        assert!(retry_pending_revocations().unwrap().is_empty());
        assert!(pending_revocations().unwrap().is_empty());
        assert_eq!(
            seen.join().unwrap(),
            "",
            "the box's current token was revoked"
        );
    }

    /// Give connection `id` another address, as a test's gateway that comes back on another port.
    fn moved_to(id: &str, url: &str) {
        update_connections(|all: &mut Vec<SyncConnection>| {
            all.iter_mut().find(|c| c.id == id).unwrap().gateway_url = url.into();
            Ok(())
        })
        .unwrap();
    }

    /// **A connection's gateway address is not changed while a token that gateway gave is held or
    /// waits to be revoked**, and the refusal says what to do. Its name and its Plane token can be
    /// changed meanwhile, and its address once nothing is left to revoke.
    ///
    /// What would make it fail: [`upsert_connection`] saving the new address, so the revocation is
    /// asked of a gateway that did not give the token; only one of the two looked for; or a save that
    /// leaves the address as it is refused.
    #[test]
    fn a_gateways_address_stays_while_a_token_it_gave_is_not_revoked() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        let save = |label: &str, url: &str, token| upsert_connection(Some("a"), label, url, token);
        let is_at = || load_connections().unwrap().remove(0).gateway_url;
        save("A", "https://one.example", Some("skein-test-plane")).unwrap();
        for held in [true, false] {
            match held {
                true => record_minted("web-main", "a").unwrap(),
                false => queue_revocation("web-main", "a").unwrap(),
            }
            let why = save("A", "https://two.example", Some("skein-test-other"))
                .expect_err("the address changed under a token");
            assert!(
                why.starts_with("the gateway at https://one.example gave web-main ")
                    && why.contains("Add the new address as another connection"),
                "{why}"
            );
            assert_eq!(is_at(), "https://one.example");
            assert_eq!(
                connection_token("a").unwrap().expose(),
                "skein-test-plane",
                "a refused save kept its token"
            );
            save("renamed", "https://one.example/", None).unwrap();
        }
        drop_pending("web-main", "a").unwrap();
        save("A", "https://two.example", None).unwrap();
        assert_eq!(is_at(), "https://two.example");
    }

    /// **A revocation still waiting does not hold a connection for ever** (SKEIN-1333): forgetting
    /// the connection, or its Plane token, tries it once more while the token can, and when that
    /// fails goes ahead and says which agent to revoke by hand.
    ///
    /// What would make it fail: `refuse_while_held` counting queued revocations (the removal is
    /// refused); `settle_pending_before_forgetting` not run (no warning, and the entry is left
    /// queued against a connection that is gone); or a revocation that succeeds still warned about.
    #[test]
    fn a_revocation_still_waiting_does_not_hold_a_connection_for_ever() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        let (port, seen) = one_revocation();
        for (id, port) in [("up", port), ("down", nobody_listening())] {
            upsert_connection(
                Some(id),
                id,
                &format!("http://127.0.0.1:{port}"),
                Some("skein-test-plane"),
            )
            .unwrap();
            queue_revocation("worker", id).unwrap();
        }

        assert_eq!(forget_connection_token("up"), Ok(None));
        assert!(seen
            .join()
            .unwrap()
            .starts_with("DELETE /v1/agent-tokens/worker "));

        let warning = remove_connection("down")
            .unwrap()
            .expect("a token that could not be revoked was dropped without a word");
        assert!(
            warning.contains("down gave worker could not be revoked")
                && warning.contains("revoke the agent worker there by hand"),
            "{warning}"
        );
        assert!(!load_connections().unwrap().iter().any(|c| c.id == "down"));
        assert!(pending_revocations().unwrap().is_empty());
    }

    /// **A connection, or its Plane token, cannot be forgotten while a box holds a token only it
    /// can revoke** (SKEIN-1333) — and the refusal names the box. What would make it fail: either
    /// refusal dropped (the connection or its token goes, and the box's token can never be revoked).
    #[test]
    fn a_connection_whose_tokens_are_held_is_not_forgotten() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        upsert_connection(
            Some("old"),
            "old",
            "http://127.0.0.1:9",
            Some("skein-test-old-plane"),
        )
        .unwrap();
        record_minted("worker", "old").unwrap();
        for refused in [remove_connection("old"), forget_connection_token("old")] {
            let why = refused.unwrap_err();
            assert!(
                why.contains("worker") && why.contains("still holds"),
                "{why}"
            );
        }
        assert!(load_connections().unwrap().iter().any(|c| c.id == "old"));
        assert!(connection_token("old").is_some());
        // And with nothing held, both go as before.
        forget_minted("worker");
        forget_connection_token("old").unwrap();
        remove_connection("old").unwrap();
    }

    /// **Destroying a box whose token cannot be revoked says so, to whoever destroyed it**
    /// (SKEIN-1333). It used to find no Plane token, return `Ok`, and say nothing. What would make
    /// it fail: `destroy_box` dropping the revocation's error, or `sync_revoke_token` reading a
    /// token minted at a connection skein no longer has as nothing to revoke.
    #[test]
    fn destroying_a_box_whose_token_cannot_be_revoked_says_so() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        let fleet = tempdir();
        env.set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::testutil::placed("gone");
        record_minted("gone", "vanished").unwrap();
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);

        let warning = destroy_box(&crate::util::Name::new("gone").unwrap()).unwrap();
        let warning = warning.expect("a token nothing could revoke was not reported");
        assert!(
            warning.contains("could not be revoked") && warning.contains("vanished"),
            "{warning}"
        );
    }

    /// A home, a fleet and a placed box `gone` whose teardown succeeds having done nothing, with a
    /// token on record from the connection `old`.
    fn destroyable(env: &mut crate::testutil::EnvPins, home: &TempDir, fleet: &TempDir) {
        env.set("SKEIN_HOME", home);
        env.set("SKEIN_FLEET_ROOT", fleet);
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::testutil::placed("gone");
        record_minted("gone", "old").unwrap();
    }

    fn old_connection(port: u16, token: &str) {
        let url = format!("http://127.0.0.1:{port}");
        if load_connections().unwrap().iter().any(|c| c.id == "old") {
            moved_to("old", &url);
        }
        upsert_connection(Some("old"), "Old tracker", &url, Some(token)).unwrap();
    }

    fn waiting() -> Vec<(String, String)> {
        pending_revocations().unwrap()
    }

    /// **A destroyed box's token is tried again without the box, and never holds its connection**
    /// (SKEIN-1351).
    ///
    /// What would make it fail: `destroyed_token` not queueing (nothing waits, and the retry asks
    /// nobody), or keeping the record (`remove_connection` is refused, naming a box that is gone);
    /// or the removal dropping the waiting token without a word.
    #[test]
    fn a_destroyed_boxs_token_is_tried_again_and_does_not_hold_its_connection() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        destroyable(&mut env, &home, &fleet);
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
        let gone = crate::util::Name::new("gone").unwrap();
        let queued = [("gone".to_string(), "old".to_string())];

        old_connection(nobody_listening(), "skein-test-old-plane");
        let warning = destroy_box(&gone).unwrap().expect("nothing was said");
        assert!(
            warning.contains("skein will try again by itself")
                && warning.contains("revoke the agent gone"),
            "{warning}"
        );
        assert_eq!(waiting(), queued);
        assert_eq!(box_minted_at("gone"), None);

        let (port, seen) = one_revocation();
        old_connection(port, "skein-test-old-plane");
        assert_eq!(retry_pending_revocations().unwrap().len(), 1);
        let request = seen.join().unwrap();
        assert!(
            request.starts_with("DELETE /v1/agent-tokens/gone ")
                && request.contains("Authorization: Bearer skein-test-old-plane"),
            "{request:?}"
        );
        assert!(waiting().is_empty());

        // And with the tracker still down, the connection goes, handing the token to the person.
        old_connection(nobody_listening(), "skein-test-old-plane");
        crate::testutil::placed("gone");
        record_minted("gone", "old").unwrap();
        destroy_box(&gone).unwrap();
        assert_eq!(waiting(), queued);
        let handed = remove_connection("old").expect("a destroyed box held its connection");
        assert!(
            handed.is_some_and(|w| w.contains("revoke the agent gone there by hand")),
            "the token still waiting was dropped without a word"
        );
        assert!(waiting().is_empty());
    }

    /// Every file under `root` with what it holds, but for the locks taken on the way.
    fn everything_in(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut all = std::collections::BTreeMap::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_none_or(|e| e != "lock") {
                    all.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        all
    }

    /// **A box whose destroy is refused keeps everything it had, its tracker token included**
    /// (SKEIN-2064): it goes on running, and with the token revoked it could claim no work.
    ///
    /// What would make it fail: `destroy_box_inner` revoking the token before the teardown answers
    /// (the gateway is asked, and the record of the token goes), or forgetting anything of the box
    /// there.
    #[test]
    fn a_box_whose_destroy_is_refused_keeps_its_token_and_everything_else() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        destroyable(&mut env, &home, &fleet);
        let gone = crate::util::Name::new("gone").unwrap();
        let turn = crate::reports::report("gone", crate::reports::TURN);
        fs::create_dir_all(turn.parent().unwrap()).unwrap();
        fs::write(&turn, "{}").unwrap();
        let declared = crate::state::declared::of_box(&home, &gone);
        fs::create_dir_all(&declared).unwrap();
        fs::write(declared.join("disk"), "20").unwrap();

        // The session still answers, and the teardown could not be run at all.
        for answer in ["echo SKEIN_STILL_RUNNING", "exit 1"] {
            let gateway = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            gateway.set_nonblocking(true).unwrap();
            // Taken and closed unanswered, so a revocation sent here fails at once.
            let asked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let port = gateway.local_addr().unwrap().port();
            old_connection(port, "skein-test-old-plane");
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (heard, stop) = (asked.clone(), done.clone());
            let listening = std::thread::spawn(move || loop {
                use std::sync::atomic::Ordering::SeqCst;
                let last = stop.load(SeqCst);
                match gateway.accept() {
                    Ok(_) => heard.store(true, SeqCst),
                    Err(_) if last => return,
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            });
            let had = (everything_in(&home), everything_in(&fleet));
            let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
                crate::place::seam::asks(argv, &[crate::testutil::crossings::DELETE])
                    .then(|| vec!["sh".into(), "-c".into(), answer.into()])
            }));

            let refused = destroy_box(&gone);
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            listening.join().unwrap();
            assert!(
                !asked.load(std::sync::atomic::Ordering::SeqCst),
                "{answer}: the token of a box that is still there was revoked: {refused:?}"
            );
            assert!(refused.is_err(), "{answer}: {refused:?}");
            assert_eq!(
                (everything_in(&home), everything_in(&fleet)),
                had,
                "{answer}: a refused destroy took something away"
            );
        }
    }

    /// **A skein that dies while it revokes a destroyed box's token leaves it queued, though that was
    /// the last box there was** (SKEIN-2064, SKEIN-2065), for a token it has a record of minting and
    /// for one it finds through the box's connection alone. What skein has on disk is read as the
    /// tracker is asked, which is what a skein that died there would leave.
    ///
    /// **And a new box of the name can be made and wired up meanwhile, and keeps its token**: what
    /// the destroy does once the tracker has answered is only to its own entry in the queue.
    ///
    /// What would make it fail: `destroyed_token` not queueing the token (nothing waits, and the
    /// server's start looks for departed boxes only while it sees another box), or the tracker asked
    /// while the box is still on record or held; or the revocation forgetting the record of a token
    /// by the box's name once it is done (the new box's is gone).
    #[test]
    fn a_token_being_revoked_is_queued_and_does_not_hold_the_boxs_name() {
        for recorded in [true, false] {
            let _g = env_lock();
            let _warden = crate::testutil::no_warden();
            let (home, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            destroyable(&mut env, &home, &fleet);
            if !recorded {
                forget_minted("gone");
            }
            let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
            let gateway = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            old_connection(gateway.local_addr().unwrap().port(), "skein-test-old-plane");

            let gone = crate::util::Name::new("gone").unwrap();
            let name = gone.clone();
            let destroying = std::thread::spawn(move || destroy_box(&name));
            gateway.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let asking = loop {
                match gateway.accept() {
                    Ok((asking, _)) => break asking,
                    Err(_) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("recorded {recorded}: the tracker was not asked: {e}"),
                }
            };
            let left = (waiting(), box_minted_at("gone"));
            let on_record = crate::place::shared_record("gone").is_some();
            let lock = crate::state::locks::box_start(&home, "gone");
            let held = crate::state::locks::take_within(&lock, Duration::ZERO);
            let free = matches!(held, Ok(Some(_)));
            drop(held);
            // The new box, wired up: its wiring takes the old token out of the queue first.
            drop_pending("gone", "old").unwrap();
            crate::testutil::placed("gone");
            record_minted("gone", "old").unwrap();
            // Closed unanswered, so the destroy goes on to its end.
            drop(asking);
            drop(gateway);
            let said = destroying.join().unwrap();
            assert_eq!(
                left,
                (vec![("gone".to_string(), "old".to_string())], None),
                "recorded {recorded}: no later pass would revoke it"
            );
            assert!(
                !on_record && free,
                "recorded {recorded}: {on_record} {free}"
            );
            assert_eq!(said, Ok(None), "recorded {recorded}");
            assert_eq!(box_minted_at("gone").as_deref(), Some("old"));
            assert!(crate::place::shared_record("gone").is_some());
            assert_eq!(waiting(), [], "the new box's token would be revoked");
        }
    }

    /// **A token queued while a retry pass runs stays queued** (SKEIN-2065). A pass drops an entry
    /// whose box still has a record of a token from that connection, taking it for a newer token.
    ///
    /// What would make it fail: the pass dropping the entry on what it read before it had the queue's
    /// lock; or `queue_revocation` letting the lock go before the record is forgotten, which is
    /// looked for over many queueings, since it lasts a moment.
    #[test]
    fn a_token_queued_during_a_retry_pass_is_not_dropped() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        // No Plane token, so a pass that does not drop the entry asks nobody and leaves it.
        upsert_connection(Some("old"), "old", "http://127.0.0.1:9", None).unwrap();
        let lock = crate::state::locks::tracking_revocations(&dir);

        // A queueing part-way: the entry is written, the record still there, the lock held.
        queue_revocation("worker", "old").unwrap();
        record_minted("worker", "old").unwrap();
        let queueing = crate::state::locks::take(&lock).unwrap();
        let pass = std::thread::spawn(retry_pending_revocations);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!pass.is_finished(), "the pass did not wait for the queue");
        forget_minted("worker");
        drop(queueing);
        pass.join().unwrap().unwrap();
        assert_eq!(waiting(), [("worker".to_string(), "old".to_string())]);
        drop_pending("worker", "old").unwrap();

        let done = std::sync::Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let watching = std::thread::spawn(move || {
            let mut both = 0;
            while !stop.load(Ordering::SeqCst) {
                if let Ok(Some(_held)) = crate::state::locks::take_within(&lock, Duration::ZERO) {
                    both += usize::from(box_minted_at("worker").is_some() && !waiting().is_empty());
                }
                std::thread::sleep(Duration::from_micros(20));
            }
            both
        });
        for _ in 0..400 {
            record_minted("worker", "old").unwrap();
            queue_revocation("worker", "old").unwrap();
            drop_pending("worker", "old").unwrap();
        }
        done.store(true, Ordering::SeqCst);
        assert_eq!(
            watching.join().unwrap(),
            0,
            "a token was seen queued with its record still there, which a pass drops"
        );
    }

    /// **A Plane token the tracker refuses is said once, and a new one is all it takes**
    /// (SKEIN-1351).
    ///
    /// What would make it fail: `retry_pending_revocations` keeping the refusal to itself (nothing for
    /// the Inbox to say), an outage counted as one, the entry dropped (the new token revokes
    /// nothing), or the row staying after a token is saved.
    #[test]
    fn a_refused_plane_token_is_said_until_a_new_one_is_saved() {
        const REFUSED: &str =
            r#"{"error":"UNAUTHENTICATED","message":"Plane rejected that token"}"#;
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        destroyable(&mut env, &home, &fleet);
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);

        let (port, seen) = answering_once(REFUSED);
        old_connection(port, "skein-test-old-plane");
        let warning = destroy_box(&crate::util::Name::new("gone").unwrap()).unwrap();
        seen.join().unwrap();
        assert!(
            warning.is_some_and(|w| w.contains("Save a new Plane token for the old connection")),
            "the person was not told what would let skein revoke it"
        );
        old_connection(nobody_listening(), "skein-test-old-plane");
        assert!(retry_pending_revocations().unwrap().is_empty());
        assert_eq!(refused_revocations(), [], "an outage read as a refusal");

        let (port, seen) = answering_once(REFUSED);
        old_connection(port, "skein-test-old-plane");
        assert!(retry_pending_revocations().unwrap().is_empty());
        seen.join().unwrap();
        assert_eq!(
            refused_revocations(),
            [RefusedRevocations {
                connection: "old".into(),
                label: "Old tracker".into(),
                boxes: vec!["gone".into()],
                agents: vec!["gone".into()],
            }]
        );

        let (port, seen) = one_revocation();
        old_connection(port, "skein-test-new-plane");
        assert_eq!(refused_revocations(), []);
        assert_eq!(retry_pending_revocations().unwrap().len(), 1);
        assert!(seen.join().unwrap().contains("Bearer skein-test-new-plane"));
        assert!(waiting().is_empty());
    }

    /// **A token its tracker no longer knows is not tried for ever** (SKEIN-1351), which is what a
    /// person revoking it by hand leaves. A destroy that finds that says so and queues nothing.
    ///
    /// What would make it fail: a `NOT_FOUND` answer read as an outage, so the entry stays and every
    /// pass asks again, or a destroy queues it.
    #[test]
    fn a_token_the_tracker_does_not_know_is_not_retried() {
        const UNKNOWN: &str = r#"{"error":"NOT_FOUND","message":"No active agent named gone"}"#;
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        destroyable(&mut env, &home, &fleet);
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);

        let (port, seen) = answering_once(UNKNOWN);
        old_connection(port, "skein-test-old-plane");
        let warning = destroy_box(&crate::util::Name::new("gone").unwrap()).unwrap();
        seen.join().unwrap();
        assert!(
            warning.is_some_and(|w| w.contains("If it was revoked there already")),
            "a token skein stopped on was not handed to the person"
        );
        assert!(waiting().is_empty());
        assert_eq!(box_minted_at("gone"), None);

        queue_revocation("gone", "old").unwrap();
        let (port, seen) = answering_once(UNKNOWN);
        old_connection(port, "skein-test-old-plane");
        let said = retry_pending_revocations().unwrap();
        seen.join().unwrap();
        assert!(
            said.len() == 1 && said[0].contains("no active agent gone"),
            "{said:?}"
        );
        assert!(waiting().is_empty());
    }

    // The transfer succeeding is not the claim; the gateway saying it revoked something is. Every
    // case below arrives as a perfectly successful curl, and reading any of them as "done" would
    // leave a live bearer token behind a box that no longer exists.
    #[test]
    fn only_the_gateway_saying_revoked_counts_as_revoked() {
        assert!(revocation_outcome(r#"{"revoked":"pro/web-main"}"#).is_ok());
        let e =
            revocation_outcome(r#"{"error":"NOT_FOUND","message":"no such agent"}"#).unwrap_err();
        assert!(e.contains("no such agent"), "{e}");
        // A proxy or the wrong host answering 200 with a page.
        assert!(revocation_outcome("<html>not the gateway</html>").is_err());
        // The shape that would slip through a bare "is it JSON?" check.
        assert!(revocation_outcome(r#"{"ok":true}"#).is_err());
        assert!(revocation_outcome("").is_err());
    }

    /// **A connections file skein cannot read is never written over.**
    ///
    /// (SKEIN-347.)
    ///
    /// `upsert_connection` pushes one connection onto whatever the read handed it and writes the
    /// whole list back. Read through `update_json`, an unparseable `connections.json` answered
    /// `Vec::default()`, so adding one gateway deleted every other — and each deleted connection
    /// leaves its 0600 token behind on disk, pointing at a gateway nothing can name any more.
    ///
    /// The corruption is the crash artifact, not an invention: zero bytes is what a crash between
    /// `write_atomic`'s write and its rename leaves, and zero bytes are unparseable JSON.
    #[test]
    fn connections_skein_cannot_read_are_not_overwritten() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        std::fs::create_dir_all(home.as_ref() as &std::path::Path).unwrap();

        let path = connections_json();
        std::fs::write(&path, b"").unwrap();

        assert!(
            load_connections().is_err(),
            "an unreadable file was reported as a list of connections"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"",
            "reading an unreadable connections file changed it"
        );

        // Its token is the one a new connection of the same address would be filed under.
        let id = connection_slug("https://mcp.new.example");
        set_connection_token(&id, "kept").unwrap();
        let added = upsert_connection(None, "new", "https://mcp.new.example", Some("typed"));
        assert_eq!(connection_token(&id).unwrap().expose(), "kept");
        assert!(
            added.is_err(),
            "adding a connection over an unreadable list reported success"
        );
        assert!(
            added.unwrap_err().contains("cannot read"),
            "the refusal has to say the list could not be read"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"",
            "the unreadable connections file was replaced by an add"
        );

        assert!(
            save_connections(&[]).is_err(),
            "a whole-list save went over an unreadable connections file"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"");
    }

    /// **A box name that is a path is refused where the path is built, not only where the request
    /// arrives.**
    ///
    /// The distinction is the whole of SKEIN-632 and it is not theoretical here.
    /// The route takes a box name it has checked and answers 400, so
    /// `tests/server/requests.rs`'s `a_request_string_that_becomes_a_path_cannot_climb_out_of_skein_home`
    /// stays **green with [`box_tracking_path`]'s guard deleted** — the route answers first and the
    /// library's refusal is never reached. Measured, not reasoned: the guard was replaced with a
    /// bare `Some(..)` and that test still passed. So the route test proves the route, and this one
    /// is what holds the library.
    ///
    /// **What would make this fail:** turning `valid_name(name).then(..)` in [`box_tracking_path`]
    /// into `Some(..)`. Done, and the `climb` row goes red naming the input it accepted. The
    /// containment assertion was proved separately, by making that same change *and* neutering the
    /// three in-loop assertions: `set_box_tracking` then returns `Ok` and a real directory appears
    /// at `<parent of $SKEIN_HOME>/skein-tracking-escape-<pid>`, which is the escape itself rather
    /// than a claim about a string.
    #[test]
    fn a_traversing_box_name_cannot_record_a_tracking_choice_outside_the_boxes_directory() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        // A configured `solo`, so the ordinary write names a connection that exists (SKEIN-1134).
        upsert_connection(Some("solo"), "solo", "https://solo.example", None).unwrap();

        // The present half, first and in the same test: an absence that was never a presence
        // proves nothing, so every refusal below is measured against a write that does happen.
        set_box_tracking(&crate::util::Name::new("web-main").unwrap(), Some("solo"))
            .expect("an ordinary name records a choice");
        assert!(
            crate::state::boxes::of_box(&dir, "web-main")
                .join("tracking")
                .exists(),
            "the ordinary write left no file, which would make every refusal below vacuous"
        );
        assert_eq!(
            box_tracking(&crate::util::Name::new("web-main").unwrap())
                .unwrap()
                .as_deref(),
            Some("solo")
        );

        // Named inputs rather than a generic "some bad name": a path that climbs, the bare
        // climb, a separator, nothing at all, a NUL, an absolute path, and the single dot that
        // `Path::join` resolves to the parent itself.
        //
        // The reader, the writer and the path all take a `Name` (SKEIN-1844), so what is asserted
        // is that none of these mints one: a name that does not mint cannot be handed to them.
        for climbing in [
            "../../elsewhere",
            "..",
            "a/b",
            "",
            "x\0y",
            "/etc/passwd",
            ".",
        ] {
            assert!(
                Name::new(climbing).is_none(),
                "{climbing:?} minted as a box name, so it could be built into a tracking path"
            );
        }
    }

    /// A box `sync_provision_box` reads as running and can write into, and the repo `web` it
    /// belongs to claiming through `connection`. Running by the fleet's own question: a socket
    /// that accepts at `<fleet root>/<name>/session.sock` (`place::local_liveness`). Keep the
    /// listener for as long as the box should read as running.
    fn running_box(name: &str, fleet: &Path, connection: &str) -> std::os::unix::net::UnixListener {
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: fleet.join("store").to_string_lossy().into_owned(),
            sync_connection: connection.into(),
            ..Default::default()
        }])
        .unwrap();
        crate::testutil::placed(name);
        fs::create_dir_all(fleet.join(name)).unwrap();
        std::os::unix::net::UnixListener::bind(fleet.join(name).join("session.sock")).unwrap()
    }

    /// The crossing into a box: the commands that wire it up succeed having done nothing, and what
    /// they are handed on stdin (the env file, token and all) is read and thrown away.
    fn into_the_box() -> crate::place::seam::Installed {
        crate::place::seam::expecting(&[crate::testutil::crossings::WIRE])
    }

    /// A mint's answer, as the gateway gives it. The token is a fake: nothing here is a secret.
    const MINTED: &str = r#"{"token":"skein-test-minted-fake","agent":"pro/web-worker"}"#;

    /// **Wiring a box again at its repo's new connection revokes the token the old one gave it,
    /// before the new one is minted** (SKEIN-1753): box wired at A, repo switched to B by a change
    /// that revoked nothing (the repo record as it stood before skein revoked on a change), box
    /// wired at B.
    ///
    /// What would make it fail: `sync_provision_box` minting at B without asking about the token
    /// recorded from A (A's gateway is never asked, and `record_minted` overwrites the only record
    /// that A's token exists); revoking at B instead of A (the DELETE carries B's Plane token); or
    /// not saying so in its answer.
    #[test]
    fn wiring_a_box_again_at_its_repos_new_connection_revokes_the_token_from_the_old_one() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let _crossing = into_the_box();
        let (dir, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let (a_port, at_a) = one_revocation();
        let (b_port, at_b) = answering_once(MINTED);
        upsert_connection(
            Some("a"),
            "A",
            &format!("http://127.0.0.1:{a_port}"),
            Some("skein-test-a-plane"),
        )
        .unwrap();
        upsert_connection(
            Some("b"),
            "B",
            &format!("http://127.0.0.1:{b_port}"),
            Some("skein-test-b-plane"),
        )
        .unwrap();
        let _running = running_box("web-worker", &fleet, "b");
        record_minted("web-worker", "a").unwrap();

        // The installer's run through the crossing does nothing, so the registration does not
        // confirm: Err, with the token in place, which is the same path for what is asserted here.
        let said = sync_provision_box(&crate::util::Name::new("web-worker").unwrap())
            .unwrap_or_else(|e| e);
        let (asked_a, asked_b) = (at_a.join().unwrap(), at_b.join().unwrap());
        assert!(
            asked_a.starts_with("DELETE /v1/agent-tokens/web-worker ")
                && asked_a.contains("Authorization: Bearer skein-test-a-plane"),
            "wiring at B did not revoke the token A gave the box, at A: {asked_a:?}"
        );
        assert!(
            asked_b.starts_with("POST /v1/agent-tokens ")
                && asked_b.contains("Authorization: Bearer skein-test-b-plane"),
            "the box was not wired at B: {asked_b:?}"
        );
        assert_eq!(box_minted_at("web-worker").as_deref(), Some("b"));
        assert!(
            pending_revocations().unwrap().is_empty(),
            "{:?}",
            pending_revocations().unwrap()
        );
        assert!(
            said.contains("The token a gave it before is revoked."),
            "{said}"
        );
        assert!(
            !said.contains("skein-test-minted-fake"),
            "the answer carried the token"
        );
    }

    /// **When that old token cannot be revoked, the wiring goes on and says so, and the revocation
    /// is queued — unless the old connection is at the same gateway, where it is refused before
    /// anything is minted** (SKEIN-1753): the gateway names a token by its agent, so a revocation
    /// tried at that gateway after the mint retires the new token.
    ///
    /// What would make it fail: a failed revocation refusing the wiring, or dropped without being
    /// queued or said (A's token is live and nobody will try again); or, at one gateway, the mint
    /// going first (the gateway is asked to POST before, or instead of, the DELETE) or the failure
    /// queued (the retry would revoke the token minted now); or a revocation already queued under
    /// another connection at this gateway left until after the mint.
    #[test]
    fn an_old_token_that_cannot_be_revoked_is_queued_unless_the_gateway_is_the_same() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let _crossing = into_the_box();
        let (dir, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let (b_port, at_b) = answering_once(MINTED);
        let down = format!("http://127.0.0.1:{}", nobody_listening());
        upsert_connection(Some("a"), "A", &down, Some("skein-test-a-plane")).unwrap();
        upsert_connection(
            Some("b"),
            "B",
            &format!("http://127.0.0.1:{b_port}"),
            Some("skein-test-b-plane"),
        )
        .unwrap();
        let _running = running_box("web-worker", &fleet, "b");
        record_minted("web-worker", "a").unwrap();

        let said = sync_provision_box(&crate::util::Name::new("web-worker").unwrap())
            .unwrap_or_else(|e| e);
        assert!(
            at_b.join().unwrap().starts_with("POST /v1/agent-tokens "),
            "not wired at B: {said}"
        );
        assert!(
            said.contains("The token a gave it before could not be revoked")
                && said.contains("revoke the agent web-worker there by hand"),
            "{said}"
        );
        assert_eq!(
            pending_revocations().unwrap(),
            vec![("web-worker".to_string(), "a".to_string())]
        );
        assert_eq!(box_minted_at("web-worker").as_deref(), Some("b"));

        // A and B at one gateway: its answer to the DELETE is not a revocation, so it is refused.
        drop_pending("web-worker", "a").unwrap();
        let agent = agent_here("web-worker");
        let (port, seen) = answering_once(MINTED);
        let one = format!("http://127.0.0.1:{port}");
        moved_to("a", &one);
        moved_to("b", &one);
        super::record_minted("web-worker", "a", &agent).unwrap();
        let refused =
            sync_provision_box(&crate::util::Name::new("web-worker").unwrap()).unwrap_err();
        let asked = seen.join().unwrap();
        assert!(
            asked.starts_with(&format!("DELETE /v1/agent-tokens/{agent} ")),
            "the first thing asked was {asked:?}"
        );
        assert!(refused.contains("same gateway"), "{refused}");
        assert!(
            pending_revocations().unwrap().is_empty(),
            "{:?}",
            pending_revocations().unwrap()
        );
        assert_eq!(
            box_minted_at("web-worker").as_deref(),
            Some("a"),
            "nothing was minted, so A's is still the token"
        );

        // A revocation queued under A, still waiting, with B at the same gateway: it goes first,
        // and the wiring is refused when it cannot.
        forget_minted("web-worker");
        super::queue_revocation("web-worker", "a", &agent).unwrap();
        let (port, seen) = answering_once(MINTED);
        let one = format!("http://127.0.0.1:{port}");
        moved_to("a", &one);
        moved_to("b", &one);
        let refused =
            sync_provision_box(&crate::util::Name::new("web-worker").unwrap()).unwrap_err();
        let asked = seen.join().unwrap();
        assert!(
            asked.starts_with(&format!("DELETE /v1/agent-tokens/{agent} ")),
            "the first thing asked was {asked:?}"
        );
        assert!(refused.contains("still waiting to be revoked"), "{refused}");
        assert_eq!(box_minted_at("web-worker"), None);
    }

    /// **Changing a repo's connection revokes the token each of its boxes holds from the old one,
    /// and says so; a box with a connection of its own is not touched** (SKEIN-1753). Then the
    /// failure: the change is saved, the box named in a warning, its revocation queued.
    ///
    /// What would make it fail: `set_repo_settings` writing the field and nothing else (A is never
    /// asked, and the box claims work at A with a live token); revoking a box that chose its own
    /// connection (its record goes, or the second request finds nobody and warns); the answer not
    /// naming the box; or a failure refusing the change or going unsaid and unqueued.
    #[test]
    fn changing_a_repos_connection_revokes_the_tokens_its_boxes_hold_from_the_old_one() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        let (a_port, at_a) = one_revocation();
        upsert_connection(
            Some("a"),
            "A",
            &format!("http://127.0.0.1:{a_port}"),
            Some("skein-test-a-plane"),
        )
        .unwrap();
        upsert_connection(
            Some("b"),
            "B",
            &format!("http://127.0.0.1:{}", nobody_listening()),
            Some("skein-test-b-plane"),
        )
        .unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            sync_connection: "a".into(),
            ..Default::default()
        }])
        .unwrap();
        record_minted("web-one", "a").unwrap();
        set_box_tracking(&crate::util::Name::new("web-two").unwrap(), Some("a")).unwrap();
        record_minted("web-two", "a").unwrap();

        let (repo, retired) = set_repo_settings("web", None, Some("b")).unwrap();
        let asked = at_a.join().unwrap();
        assert!(
            asked.starts_with("DELETE /v1/agent-tokens/web-one ")
                && asked.contains("Authorization: Bearer skein-test-a-plane"),
            "moving the repo to B did not revoke web-one's token at A: {asked:?}"
        );
        assert_eq!(repo.sync_connection, "b");
        assert_eq!(
            box_minted_at("web-one"),
            None,
            "a revoked token is still recorded"
        );
        assert_eq!(
            box_minted_at("web-two").as_deref(),
            Some("a"),
            "a box with its own connection lost its token"
        );
        assert_eq!(
            retired,
            TokensRetired {
                said:
                    "Revoked the old work-tracking token of web-one. Wire it up again in its own \
                       settings to claim work from B."
                        .into(),
                warnings: vec![],
            }
        );

        // B's tracker does not answer: saved anyway, said, and queued.
        record_minted("web-one", "b").unwrap();
        let (repo, retired) = set_repo_settings("web", None, Some("")).unwrap();
        assert_eq!(repo.sync_connection, "");
        assert_eq!(retired.said, "");
        assert!(
            retired.warnings.len() == 1
                && retired.warnings[0].starts_with("web-one's token from b could not be revoked")
                && retired.warnings[0].contains("revoke the agent web-one there by hand"),
            "{:?}",
            retired.warnings
        );
        assert_eq!(
            pending_revocations().unwrap(),
            vec![("web-one".to_string(), "b".to_string())]
        );
        assert_eq!(box_minted_at("web-one"), None);
    }

    /// A gateway that answers `bodies` in turn, one request each, and hands back every request it
    /// was asked, whole: headers and body, read to the end of `Content-Length`, because curl may
    /// send the body after the headers. Stops at the first request not made within the deadline.
    fn gateway_in_turn(bodies: Vec<&'static str>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let seen = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for body in bodies {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(_) if std::time::Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(20))
                        }
                        Err(_) => return asked,
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let text = String::from_utf8_lossy(&got).into_owned();
                    if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                        let want = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|n| n.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if rest.len() >= want {
                            break;
                        }
                    }
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
                asked.push(String::from_utf8_lossy(&got).into_owned());
            }
            asked
        });
        (port, seen)
    }

    /// A box that reads as running, of a repo that claims work through connection `a` at `port`, and a
    /// crossing whose first write of the token into it takes half a second and fails; every later
    /// one succeeds. `tell` is sent to as that first write begins.
    fn a_write_that_fails_once(
        fleet: &Path,
        port: u16,
        tell: std::sync::mpsc::Sender<()>,
    ) -> (
        std::os::unix::net::UnixListener,
        crate::place::seam::Installed,
    ) {
        upsert_connection(
            Some("a"),
            "A",
            &format!("http://127.0.0.1:{port}"),
            Some("skein-test-a-plane"),
        )
        .unwrap();
        let running = running_box("web-worker", fleet, "a");
        let failed = std::sync::atomic::AtomicBool::new(false);
        let tell = std::sync::Mutex::new(tell);
        let crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let writes = argv
                .iter()
                .any(|a| a.contains("cat > \"$HOME/.config/sync/env\""));
            let fails = writes && !failed.swap(true, std::sync::atomic::Ordering::SeqCst);
            if fails {
                let _ = tell.lock().unwrap().send(());
            }
            match fails {
                true => Some(vec![
                    "sh".to_string(),
                    "-c".into(),
                    "cat >/dev/null; sleep 0.5; exit 1".into(),
                ]),
                false => crate::place::seam::nothing(argv, &[crate::testutil::crossings::WIRE]),
            }
        }));
        (running, crossing)
    }

    /// The method and path of each request.
    fn lines_of(asked: &[String]) -> Vec<String> {
        asked
            .iter()
            .map(|r| r.split(" HTTP/").next().unwrap_or("").to_string())
            .collect()
    }

    /// **A token that could not be put in the box is revoked at once, or queued when that fails too**,
    /// and the answer says which.
    ///
    /// What would make it fail: `provision_box` returning on the failed write with the token live and
    /// neither revoked nor queued, or left on record as one the box holds.
    #[test]
    fn a_token_that_did_not_get_into_the_box_is_revoked_or_queued() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let name = Name::new("web-worker").unwrap();
        for answers in [true, false] {
            let (dir, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            env.set("SKEIN_HOME", &dir);
            env.set("SKEIN_FLEET_ROOT", &fleet);
            let bodies = match answers {
                true => vec![MINTED, r#"{"revoked":"pro/web-worker"}"#],
                false => vec![MINTED],
            };
            let (port, seen) = gateway_in_turn(bodies);
            let _box = a_write_that_fails_once(&fleet, port, std::sync::mpsc::channel().0);
            let why = sync_provision_box(&name).unwrap_err();
            let queued = pending_revocations().unwrap();
            assert_eq!(box_minted_at("web-worker"), None, "{why}");
            let revoked = format!("DELETE /v1/agent-tokens/{}", agent_here("web-worker"));
            match answers {
                true => {
                    assert_eq!(
                        lines_of(&seen.join().unwrap()),
                        ["POST /v1/agent-tokens", &revoked],
                        "{why}"
                    );
                    assert!(why.contains("The token minted for it is revoked"), "{why}");
                    assert!(queued.is_empty(), "{queued:?}");
                }
                false => {
                    let entry = ("web-worker".to_string(), "a".to_string());
                    assert_eq!(queued, [entry], "{why}");
                    assert!(why.contains("skein will try again"), "{why}");
                }
            }
            assert!(!why.contains("skein-test-minted-fake"), "{why}");
        }
    }

    /// **The token taken back is never a newer one**: a second wiring of the box, asked for while the
    /// first is failing, mints only once the first has taken its own back.
    ///
    /// What would make it fail: two wirings of one box running at once, so the second's mint comes
    /// before the first's revocation, which then retires the token the box holds.
    #[test]
    fn a_wiring_that_fails_does_not_take_back_the_token_of_the_next() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let (dir, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let (port, seen) = gateway_in_turn(vec![MINTED, r#"{"revoked":"pro/web-worker"}"#, MINTED]);
        let (tell, writing) = std::sync::mpsc::channel();
        let _box = a_write_that_fails_once(&fleet, port, tell);
        let wire = || std::thread::spawn(|| sync_provision_box(&Name::new("web-worker").unwrap()));
        let first = wire();
        writing
            .recv_timeout(Duration::from_secs(10))
            .expect("the first wiring never wrote");
        let second = wire();
        let said = (first.join().unwrap(), second.join().unwrap());
        assert_eq!(
            lines_of(&seen.join().unwrap()),
            [
                "POST /v1/agent-tokens".to_string(),
                format!("DELETE /v1/agent-tokens/{}", agent_here("web-worker")),
                "POST /v1/agent-tokens".to_string()
            ],
            "{said:?}"
        );
        assert_eq!(box_minted_at("web-worker").as_deref(), Some("a"));
        assert!(pending_revocations().unwrap().is_empty());
    }

    /// A stand-in for a gateway that names a token by its agent alone: a mint replaces the agent's
    /// token, a revocation retires whichever it has, and one of an agent with none is not found. One
    /// that is mute takes each request and never answers it.
    struct StandIn {
        url: String,
        live: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, String>>>,
        asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        over: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// While set, a revocation is refused as one too many.
        busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// The agent another machine mints for and revokes while a tool call here is on its way.
        meanwhile: std::sync::Arc<std::sync::Mutex<Option<String>>>,
        serving: Option<std::thread::JoinHandle<()>>,
    }

    impl StandIn {
        fn new() -> StandIn {
            StandIn::that(true)
        }

        fn mute() -> StandIn {
            StandIn::that(false)
        }

        fn that(answers: bool) -> StandIn {
            use std::io::{Read, Write};
            use std::sync::atomic::Ordering;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let (live, asked, over) = <(
                std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, String>>>,
                std::sync::Arc<std::sync::Mutex<Vec<String>>>,
                std::sync::Arc<std::sync::atomic::AtomicBool>,
            )>::default();
            let (tokens, heard, stop) = (live.clone(), asked.clone(), over.clone());
            let busy = std::sync::Arc::<std::sync::atomic::AtomicBool>::default();
            let refuses = busy.clone();
            let meanwhile = std::sync::Arc::<std::sync::Mutex<Option<String>>>::default();
            let elsewhere = meanwhile.clone();
            let serving = std::thread::spawn(move || {
                let mut given = 0;
                while !stop.load(Ordering::SeqCst) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    stream.set_nonblocking(false).unwrap();
                    let (mut request, mut buf) = (Vec::new(), [0u8; 4096]);
                    let text = loop {
                        let n = stream.read(&mut buf).unwrap_or(0);
                        request.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&request).into_owned();
                        let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                            let length = head.lines().find_map(|line| {
                                let (name, n) = line.split_once(": ")?;
                                (name.eq_ignore_ascii_case("content-length"))
                                    .then(|| n.parse::<usize>().ok())?
                            });
                            body.len() >= length.unwrap_or(0)
                        });
                        if n == 0 || whole {
                            break text;
                        }
                    };
                    let line = text.split(" HTTP/").next().unwrap_or("").to_string();
                    heard.lock().unwrap().push(line.clone());
                    if !answers {
                        continue;
                    }
                    let mut tokens = tokens.lock().unwrap();
                    let body = match line.split_once(" /v1/agent-tokens") {
                        Some(("POST", "")) => {
                            let sent = text.split_once("\r\n\r\n").unwrap().1;
                            let sent: serde_json::Value = serde_json::from_str(sent).unwrap();
                            let agent = sent["agent"].as_str().unwrap().to_string();
                            given += 1;
                            let token = format!("skein-test-fake-{given}");
                            tokens.insert(agent.clone(), token.clone());
                            serde_json::json!({ "token": token, "agent": agent })
                        }
                        Some(("DELETE", _)) if refuses.load(Ordering::SeqCst) => {
                            serde_json::json!({ "error": "RATE_LIMITED", "message": "too many" })
                        }
                        Some(("DELETE", agent)) => match tokens.remove(&agent[1..]) {
                            Some(_) => serde_json::json!({ "revoked": agent[1..] }),
                            None => {
                                serde_json::json!({ "error": "NOT_FOUND", "message": "no such agent" })
                            }
                        },
                        _ if line == "POST /v1/tools/call" => {
                            if let Some(agent) = elsewhere.lock().unwrap().take() {
                                tokens.insert(agent.clone(), "skein-test-fake-theirs".into());
                                tokens.remove(&agent);
                            }
                            let live = |t: &String| text.contains(&format!("Bearer {t}\r\n"));
                            match tokens.values().any(live) {
                                true => serde_json::json!({ "content": [] }),
                                false => serde_json::json!({ "error": "UNAUTHENTICATED",
                                    "message": "Unknown or revoked agent token" }),
                            }
                        }
                        _ => serde_json::json!({ "error": "NO_ROUTE", "message": line }),
                    }
                    .to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            StandIn {
                url,
                live,
                asked,
                over,
                busy,
                meanwhile,
                serving: Some(serving),
            }
        }

        fn token_of(&self, agent: &str) -> Option<String> {
            self.live.lock().unwrap().get(agent).cloned()
        }

        /// What was asked since this was last read.
        fn asked(&self) -> Vec<String> {
            std::mem::take(&mut self.asked.lock().unwrap())
        }

        /// Mint for `agent` as another machine of the same person does.
        fn mint_elsewhere(&self, agent: &str) -> String {
            let conn = SyncConnection {
                id: "old".into(),
                label: "there".into(),
                gateway_url: self.url.clone(),
            };
            sync_mint_token(agent, None, &conn).unwrap().token
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            self.over.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = self.serving.take().map(|t| t.join());
        }
    }

    /// The bundle of the move in [`moving_repo`].
    const BUNDLE: &str = "0123456789abcdef0123456789abcdef";

    /// Repo `web`, moving to another machine, with its box `web-one` placed here and wired up at the
    /// connection `old` to `gateway`.
    fn moving_repo(home: &Path, fleet: &Path, gateway: &StandIn, arrived: bool) {
        upsert_connection(Some("old"), "Old", &gateway.url, Some("skein-test-plane")).unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: home.join("store").to_string_lossy().into_owned(),
            sync_connection: "old".into(),
            archived: true,
            moving: Some(crate::repos::Move {
                bundle: BUNDLE.into(),
                at: "2026-12-11T10:00:00Z".into(),
                arrived,
                ..Default::default()
            }),
            ..Default::default()
        }])
        .unwrap();
        crate::testutil::placed("web-one");
        fs::create_dir_all(fleet.join("web-one/tree")).unwrap();
        gateway.mint_elsewhere("web-one");
        record_minted("web-one", "old").unwrap();
        gateway.asked();
    }

    fn arrives() -> String {
        let code = crate::repos::arrival_code(BUNDLE);
        crate::repos::confirm_arrival("web", &code).unwrap().answer
    }

    fn copy_deleted() -> Vec<String> {
        let boxes = ["web-one".to_string()];
        crate::sandbox::delete_copy_left_behind("web", &boxes, &[], Some("web"))
            .unwrap()
            .warnings
    }

    /// **The box a move brought to another machine keeps the tracker token it was given there,
    /// whatever is done with the copy here** (SKEIN-2169), in each order: the arrival recorded with
    /// the gateway up; with it down; and by a skein that revoked nothing then, with the revocation
    /// waiting in the queue. One given here is revoked before the other machine is told, or named each time
    /// it may still be live.
    ///
    /// What would make it fail: the delete, or a retry, asking the gateway for a token of a box whose
    /// repo moved (the token there is retired); the arrival revoking nothing, or a second ask for its
    /// code revoking again; or one left alive not said.
    #[test]
    fn a_moved_box_keeps_the_token_it_was_given_where_it_went() {
        for case in ["up", "down", "an earlier skein"] {
            let _g = env_lock();
            let _warden = crate::testutil::no_warden();
            let (home, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            destroyable(&mut env, &home, &fleet);
            let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
            let gateway = StandIn::new();
            moving_repo(&home, &fleet, &gateway, case == "an earlier skein");
            match case {
                "up" => {
                    arrives();
                    assert_eq!(gateway.token_of("web-one"), None, "not revoked on arrival");
                    assert_eq!(left_by_move("web"), None);
                }
                "down" => {
                    moved_to("old", &format!("http://127.0.0.1:{}", nobody_listening()));
                    arrives();
                    moved_to("old", &gateway.url);
                }
                _ => queue_revocation("web-one", "old").unwrap(),
            }
            let live = case != "up";
            if live {
                let left = left_by_move("web").expect("a live token was left unsaid");
                assert!(left.contains("revoke the agent web-one"), "{case}: {left}");
            }

            let theirs = gateway.mint_elsewhere("web-one");
            gateway.asked();
            arrives();
            assert_eq!(retry_pending_revocations(), Ok(Vec::new()), "{case}");
            let said = copy_deleted();
            assert_eq!(retry_pending_revocations(), Ok(Vec::new()), "{case}");
            assert_eq!(gateway.asked(), Vec::<String>::new(), "{case}");
            assert_eq!(gateway.token_of("web-one"), Some(theirs), "{case}");
            assert_eq!(waiting(), [], "{case}");
            assert_eq!(
                said.iter()
                    .filter(|s| s.contains("web-one at its tracker by hand"))
                    .count(),
                usize::from(live),
                "{case}: {said:?}"
            );
        }
    }

    /// **A copy brought back holds no token skein would revoke**, since the machine it went to may be
    /// using its name: its boxes are said to want wiring up again, and a tracking change or a delete of
    /// one asks the gateway nothing until it is.
    ///
    /// What would make it fail: `bring_back` leaving the record, or removing it, so the box's token is
    /// looked for at its connection; or the wiring up not said.
    #[test]
    fn a_box_brought_back_does_not_revoke_the_token_of_the_one_there() {
        for up in [true, false] {
            let _g = env_lock();
            let _warden = crate::testutil::no_warden();
            let (home, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            destroyable(&mut env, &home, &fleet);
            let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
            let gateway = StandIn::new();
            moving_repo(&home, &fleet, &gateway, !up);
            arrives();
            let theirs = gateway.mint_elsewhere("web-one");
            gateway.asked();
            let said = crate::repos::bring_back("web", Some("web"))
                .unwrap()
                .warnings;
            assert!(
                said.len() == 1 && said[0].contains("wire web-one up again"),
                "{said:?}"
            );
            assert_eq!(said[0].contains("on neither machine"), !up, "{said:?}");
            let one = Name::new("web-one").unwrap();
            assert_eq!(set_box_tracking(&one, Some("")), Ok(None));
            set_box_tracking(&one, None).unwrap();
            assert_eq!(destroy_box(&one), Ok(None));
            assert_eq!(gateway.asked(), Vec::<String>::new());
            assert_eq!(gateway.token_of("web-one"), Some(theirs));
        }
    }

    /// A machine of one person: its own home and fleet, with the running box `web-one` claiming work
    /// at `gateway`, and [`Machine::here`] to be on it.
    struct Machine {
        home: TempDir,
        fleet: TempDir,
        _running: std::os::unix::net::UnixListener,
    }

    impl Machine {
        fn new(env: &mut crate::testutil::EnvPins, gateway: &StandIn) -> Machine {
            let (home, fleet) = (tempdir(), tempdir());
            env.set("SKEIN_HOME", &home);
            env.set("SKEIN_FLEET_ROOT", &fleet);
            upsert_connection(Some("old"), "Old", &gateway.url, Some("skein-test-plane")).unwrap();
            let running = running_box("web-one", &fleet, "old");
            Machine {
                home,
                fleet,
                _running: running,
            }
        }

        fn here(&self, env: &mut crate::testutil::EnvPins) {
            env.set("SKEIN_HOME", &self.home);
            env.set("SKEIN_FLEET_ROOT", &self.fleet);
        }
    }

    fn wire(name: &str) -> String {
        sync_provision_box(&Name::new(name).unwrap()).unwrap_or_else(|e| e)
    }

    /// Each live token's agent.
    fn live(gateway: &StandIn) -> Vec<String> {
        gateway.live.lock().unwrap().keys().cloned().collect()
    }

    /// **Two boxes of one name on two machines hold a token each, and nothing done with one touches
    /// the other's** (SKEIN-2188): not its wiring, a tracking change, a revocation that waited in the
    /// queue, or its deletion.
    ///
    /// What would make it fail: a box's agent named by the box alone, so the second wiring replaces
    /// the first's token and each revocation takes the one there is.
    #[test]
    fn two_boxes_of_one_name_on_two_machines_never_touch_each_others_token() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let _crossing = into_the_box();
        let mut env = env_pins();
        let gateway = StandIn::new();
        let first = Machine::new(&mut env, &gateway);
        let said = wire("web-one");
        let agent = live(&gateway).pop().expect(&said);
        let theirs = gateway.token_of(&agent);
        let _second = Machine::new(&mut env, &gateway);
        let one = Name::new("web-one").unwrap();
        type Act = fn(&Name);
        let acts: [(&str, Act); 3] = [
            ("a tracking change", |one| {
                set_box_tracking(one, Some("")).unwrap();
                set_box_tracking(one, None).unwrap();
            }),
            ("a retry", |one| {
                let held = minted_or_why(one).unwrap().unwrap();
                super::queue_revocation(one, "old", &held.agent).unwrap();
                assert_eq!(retry_pending_revocations().unwrap().len(), 1);
            }),
            ("a delete", |one| {
                assert_eq!(destroyed_token(one).revoke(one), None);
            }),
        ];
        for (what, act) in acts {
            wire("web-one");
            assert_eq!(gateway.token_of(&agent), theirs, "a wiring before {what}");
            assert_eq!(live(&gateway).len(), 2, "{what}: {:?}", live(&gateway));
            act(&one);
            assert_eq!(live(&gateway), std::slice::from_ref(&agent), "{what}");
            assert_eq!(gateway.token_of(&agent), theirs, "{what}");
        }
        first.here(&mut env);
        assert_eq!(sync_revoke_token("web-one"), Ok(()));
        assert_eq!(live(&gateway), Vec::<String>::new());
    }

    /// **An older skein on another machine, which names a token by its box alone, cannot take the token
    /// a box is given here**, by revoking that name or by minting it.
    ///
    /// What would make it fail: the token minted under the box's name alone.
    #[test]
    fn an_older_skein_elsewhere_does_not_take_a_boxs_token() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let _crossing = into_the_box();
        let mut env = env_pins();
        let gateway = StandIn::new();
        let _here = Machine::new(&mut env, &gateway);
        let said = wire("web-one");
        let held: Vec<_> = live(&gateway);
        assert_eq!(held.len(), 1, "{said}");
        let ours = gateway.token_of(&held[0]);
        let conn = connection_called("old").unwrap().unwrap();
        let _ = revoke_at("web-one", &conn, true);
        assert_eq!(gateway.token_of(&held[0]), ours, "revoked from elsewhere");
        gateway.mint_elsewhere("web-one");
        assert_eq!(gateway.token_of(&held[0]), ours, "replaced from elsewhere");
    }

    /// **A box wired up before its agent's name had more than the box's keeps its token until it has
    /// one of the new name, and then the old one is revoked, or waits to be**: through the start that
    /// makes the id, and a wiring that fails. So does one skein has no record of, and a box made
    /// later is never asked for by the old name.
    ///
    /// What would make it fail: the start asking the gateway; the old token left live once the new one
    /// is in the box; revoked, or no longer on record, when the new one did not get there; dropped
    /// when the gateway would not revoke it; or `held_token` guessing the old name for every box.
    #[test]
    fn a_present_box_keeps_its_token_until_it_has_one_of_the_new_name() {
        for recorded in [true, false] {
            let _g = env_lock();
            let _warden = crate::testutil::no_warden();
            let (home, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            env.set("SKEIN_HOME", &home);
            env.set("SKEIN_FLEET_ROOT", &fleet);
            let gateway = StandIn::new();
            let port = gateway.url.rsplit(':').next().unwrap().parse().unwrap();
            let _box = a_write_that_fails_once(&fleet, port, std::sync::mpsc::channel().0);
            set_connection_token("old", "skein-test-plane").unwrap();
            let old = gateway.mint_elsewhere("web-worker");
            fs::create_dir_all(crate::state::boxes::root(&home).join("web-worker")).unwrap();
            if recorded {
                record_minted("web-worker", "a").unwrap();
            }
            gateway.asked();

            settle_agent_names().unwrap();
            assert_eq!(gateway.asked(), Vec::<String>::new());
            let said = wire("web-worker");
            assert!(said.contains("was not wired up"), "{said}");
            assert_eq!(live(&gateway), ["web-worker"], "after a failed wiring");
            assert_eq!(gateway.token_of("web-worker"), Some(old));
            if recorded {
                assert_eq!(box_minted_at("web-worker").as_deref(), Some("a"));
                assert_eq!(waiting(), []);

                gateway
                    .busy
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                let said = wire("web-worker");
                assert!(said.contains("skein will try again"), "{said}");
                gateway
                    .busy
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                assert_eq!(live(&gateway).len(), 2);
                assert_eq!(retry_pending_revocations().unwrap().len(), 1);
            } else {
                wire("web-worker");
            }
            assert_eq!(live(&gateway), [agent_here("web-worker")], "{recorded}");
            assert_eq!(waiting(), []);

            fs::create_dir_all(crate::state::boxes::root(&home).join("web-later")).unwrap();
            let theirs = gateway.mint_elsewhere("web-later");
            assert_eq!(
                connection_for_box("web-later")
                    .unwrap()
                    .map(|c| c.id)
                    .as_deref(),
                Some("a")
            );
            assert_eq!(destroyed_token("web-later").revoke("web-later"), None);
            assert_eq!(gateway.token_of("web-later"), Some(theirs));
        }
    }

    /// **A token with this skein's id in its name is revoked from here whatever its repo moved to**:
    /// one the arrival could not revoke is tried again, nothing is left for the person to do, and the
    /// box of that name there keeps its own, whichever skein gave it. The same of a copy brought back,
    /// and of one deleted.
    ///
    /// What would make it fail: `moved_away` holding for every token of a moved repo, so the one given
    /// here is left live or handed to the person; or a revocation from here asking for the box's name
    /// alone.
    #[test]
    fn a_moved_boxs_old_token_is_retired_without_touching_the_one_it_has_there() {
        for after in ["nothing", "brought back", "deleted"] {
            let _g = env_lock();
            let _warden = crate::testutil::no_warden();
            let (home, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            destroyable(&mut env, &home, &fleet);
            let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
            let gateway = StandIn::new();
            moving_repo(&home, &fleet, &gateway, false);
            let agent = agent_here("web-one");
            super::record_minted("web-one", "old", &agent).unwrap();
            gateway.mint_elsewhere(&agent);
            moved_to("old", &format!("http://127.0.0.1:{}", nobody_listening()));
            arrives();
            moved_to("old", &gateway.url);
            assert_eq!(left_by_move("web"), None);
            let theirs = gateway.mint_elsewhere("web-one");
            match after {
                "brought back" => {
                    crate::repos::bring_back("web", Some("web")).unwrap();
                }
                "deleted" => assert_eq!(copy_deleted(), Vec::<String>::new()),
                _ => {}
            }
            assert_eq!(retry_pending_revocations().unwrap().len(), 1, "{after}");
            assert_eq!(live(&gateway), ["web-one"], "{after}");
            assert_eq!(gateway.token_of("web-one"), Some(theirs), "{after}");
            assert_eq!(waiting(), [], "{after}");
        }
    }

    /// **A skein's part of its agents' names is its own and stays the same**: over a restart, and in
    /// the new sandbox its home moves to, where the fleet's own id is another. It is eight random hex
    /// digits, so it says nothing of the machine or the person.
    ///
    /// What would make it fail: the id kept or made from what a new sandbox makes again, such as
    /// `fence::fleet_id_here`; made afresh at each start; or one that is the same on two machines.
    #[test]
    fn a_skeins_part_of_an_agents_name_is_its_own_and_goes_with_its_home() {
        let _g = env_lock();
        let mut env = env_pins();
        let (home, other) = (tempdir(), tempdir());
        let mut fleets = Vec::new();
        let mut agents = Vec::new();
        for at in [&home, &home, &other] {
            let fleet = tempdir();
            env.set("SKEIN_HOME", at);
            env.set("SKEIN_FLEET_ROOT", &fleet);
            fleets.push(crate::fence::fleet_id_minted().unwrap());
            settle_agent_names().unwrap();
            agents.push(agent_here("web-one"));
        }
        assert_ne!(fleets[0], fleets[1], "not a new sandbox");
        assert_eq!(agents[0], agents[1]);
        assert_ne!(agents[1], agents[2], "two machines, one name");
        let id = agents[0].strip_prefix("web-one.").unwrap();
        assert!(
            id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()),
            "{id}"
        );
    }

    /// **An agent's name is one the gateway takes as it is**, whatever the box is called: at most 40 of
    /// `a-z0-9._-`. Two boxes it would call the same are told apart.
    ///
    /// What would make it fail: a long name sent whole, which is refused; one cut at the end, which
    /// takes the id off; or capitals sent, which the gateway makes small.
    #[test]
    fn an_agents_name_is_one_the_gateway_takes_as_it_is() {
        let long = "a-very-long-box-name-that-goes-on-and-on";
        let names = [
            "web-one",
            "Web-one",
            "web-one.",
            long,
            &format!("{long}-2"),
            &"x".repeat(31),
            &"x".repeat(128),
        ];
        let agents = names.map(|name| agent_of(name, "0a1b2c3d"));
        for agent in &agents {
            assert!(agent.len() <= 40 && valid_name(agent), "{agent}");
            assert!(agent.ends_with(".0a1b2c3d"), "{agent}");
            assert!(
                agent.chars().all(|c| c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, '.' | '_' | '-')),
                "{agent}"
            );
        }
        let apart: std::collections::BTreeSet<_> = agents.iter().collect();
        assert_eq!(apart.len(), names.len(), "{agents:?}");
    }

    /// **Nothing that revokes a box's token does so beside a wiring of the box** or after one it did
    /// not know of: each waits, and then leaves the token minted meanwhile alone when the wiring
    /// settled the one it was for.
    ///
    /// What would make it fail: `set_box_tracking`, `retire_tokens_for_repo_change`,
    /// `DestroyedToken::revoke`, `settle_pending_before_forgetting` or a retry asking outside
    /// `alone_with_token`, or on what it read before it was alone.
    #[test]
    fn no_revocation_goes_beside_a_wiring() {
        type Act = fn();
        let acts: [(&str, bool, Act); 5] = [
            ("a tracking change", false, || {
                let one = Name::new("web-one").unwrap();
                set_box_tracking(&one, Some("")).unwrap();
            }),
            ("a repo's change", false, || {
                retire_tokens_for_repo_change("web", "").unwrap();
            }),
            ("a delete", true, || {
                record_minted("web-one", "old").unwrap();
                destroyed_token("web-one").revoke("web-one");
            }),
            ("a retry", true, || {
                retry_pending_revocations().unwrap();
            }),
            ("a removal", true, || {
                settle_pending_before_forgetting("old", "it is removed").unwrap();
            }),
        ];
        for (what, queued, act) in acts {
            let _g = env_lock();
            let (home, fleet) = (tempdir(), tempdir());
            let mut env = env_pins();
            env.set("SKEIN_HOME", &home);
            env.set("SKEIN_FLEET_ROOT", &fleet);
            let gateway = StandIn::new();
            moving_repo(&home, &fleet, &gateway, false);
            if queued {
                queue_revocation("web-one", "old").unwrap();
            }
            let theirs = alone_with_token("web-one", || {
                let acting = std::thread::spawn(act);
                std::thread::sleep(Duration::from_millis(400));
                assert_eq!(
                    gateway.asked(),
                    Vec::<String>::new(),
                    "{what} went beside it"
                );
                assert!(!acting.is_finished(), "{what} did not wait");
                // The wiring, through another connection to the same gateway.
                drop_pending("web-one", "old").unwrap();
                let theirs = gateway.mint_elsewhere("web-one");
                record_minted("web-one", "other").unwrap();
                gateway.asked();
                (acting, theirs)
            });
            theirs.0.join().unwrap();
            if queued {
                assert_eq!(gateway.asked(), Vec::<String>::new(), "{what}");
                assert_eq!(gateway.token_of("web-one"), Some(theirs.1), "{what}");
            }
        }
    }

    /// **A gateway that does not answer is asked once, however many tokens are to be revoked there**,
    /// and each keeps its place in the queue.
    ///
    /// What would make it fail: a retry, a repo's change or a connection's removal asking it again for
    /// the next box, each to its time limit.
    #[test]
    fn a_gateway_that_does_not_answer_is_asked_once() {
        let _g = env_lock();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let gateway = StandIn::mute();
        upsert_connection(Some("old"), "Old", &gateway.url, Some("skein-test-plane")).unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: "/s".into(),
            sync_connection: "old".into(),
            ..Default::default()
        }])
        .unwrap();
        let boxes = ["web-one", "web-three", "web-two"];
        for name in boxes {
            record_minted(name, "old").unwrap();
        }
        let retired = retire_tokens_for_repo_change("web", "").unwrap();
        assert_eq!(gateway.asked().len(), 1, "a repo's change");
        assert_eq!(retired.warnings.len(), 3, "{retired:?}");
        assert_eq!(retry_pending_revocations(), Ok(Vec::new()));
        assert_eq!(gateway.asked().len(), 1, "a retry");
        assert_eq!(waiting(), boxes.map(|b| (b.to_string(), "old".to_string())));
        let warning = forget_connection_token("old")
            .unwrap()
            .expect("nothing was said");
        assert_eq!(gateway.asked().len(), 1, "its Plane token forgotten");
        assert!(boxes.iter().all(|b| warning.contains(b)), "{warning}");
    }

    /// **A gateway given as its `/mcp` endpoint mints and revokes**, one saved now and one an earlier
    /// skein saved so.
    ///
    /// What would make it fail: the address kept or asked as it was pasted, so `/mcp/v1/agent-tokens`
    /// is what is asked.
    #[test]
    fn a_gateway_pasted_as_its_mcp_endpoint_can_mint() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let gateway = StandIn::new();
        let pasted = format!("{}/mcp/", gateway.url);
        for saved_before in [false, true] {
            let mut conn =
                upsert_connection(Some("old"), "Old", &pasted, Some("skein-test-plane")).unwrap();
            assert_eq!(conn.gateway_url, gateway.url);
            if saved_before {
                conn.gateway_url = pasted.clone();
            }
            sync_mint_token("web-one", None, &conn).unwrap();
            revoke_at("web-one", &conn, true).unwrap();
        }
        let once = ["POST /v1/agent-tokens", "DELETE /v1/agent-tokens/web-one"];
        assert_eq!(gateway.asked(), [once, once].concat());
        // A host called mcp is no endpoint.
        assert_eq!(sync_mcp_url("//mcp"), "//mcp/mcp");
    }

    /// **A connection stays while skein cannot list the boxes that may hold a token from it**, with its
    /// address, its Plane token and its repo's choice of it.
    ///
    /// What would make it fail: a boxes' folder that cannot be listed read as no boxes.
    #[test]
    fn a_connection_stays_while_the_boxes_cannot_be_listed() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        upsert_connection(
            Some("old"),
            "Old",
            "https://one.example",
            Some("skein-test-plane"),
        )
        .unwrap();
        // A file where the folder is: no user lists one, root included.
        fs::write(crate::state::boxes::root(&home), "").unwrap();
        for (what, refused) in [
            ("its removal", remove_connection("old").map(drop)),
            ("its Plane token", forget_connection_token("old").map(drop)),
            (
                "its address",
                upsert_connection(Some("old"), "Old", "https://two.example", None).map(drop),
            ),
            (
                "a repo's change",
                retire_tokens_for_repo_change("web", "").map(drop),
            ),
        ] {
            let why = refused.expect_err(what);
            assert!(why.contains("cannot list its boxes"), "{what}: {why}");
        }
        assert_eq!(
            load_connections().unwrap()[0].gateway_url,
            "https://one.example"
        );
        assert!(connection_token("old").is_some());
    }

    /// **A box whose own tracking choice cannot be read is not given its repo's**: it is not wired up,
    /// and its repo's change of connection is refused, each naming the file.
    ///
    /// What would make it fail: `box_tracking` answering a failed read as "never chose".
    #[test]
    fn a_box_whose_choice_cannot_be_read_is_not_wired_as_its_repo() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let _crossing = into_the_box();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let gateway = StandIn::new();
        upsert_connection(Some("old"), "Old", &gateway.url, Some("skein-test-plane")).unwrap();
        let _running = running_box("web-worker", &fleet, "old");
        let name = Name::new("web-worker").unwrap();
        let choice = box_tracking_path(&name);
        fs::create_dir_all(&choice).unwrap();
        record_minted("web-worker", "old").unwrap();
        for why in [
            sync_provision_box(&name).unwrap_err(),
            retire_tokens_for_repo_change("web", "").unwrap_err(),
        ] {
            assert!(why.contains(&choice.display().to_string()), "{why}");
        }
        assert_eq!(gateway.asked(), Vec::<String>::new());
    }

    /// The tracker project the fixture's repo names.
    const PROJECT: &str = "5b00388b-e528-4770-94f5-c0e9dccfcfb5";

    /// A home where box `web-main` belongs to repo `web`, which claims work through the connection
    /// at `port` in [`PROJECT`].
    fn tracked_box(port: u16) {
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            sync_connection: "t".into(),
            plane_project: PROJECT.into(),
            ..Default::default()
        }])
        .unwrap();
        upsert_connection(
            Some("t"),
            "T",
            &format!("http://127.0.0.1:{port}"),
            Some("skein-test-plane-secret"),
        )
        .unwrap();
    }

    /// **An answer is posted on its item by minting a token, calling `plane_comments` with it, and
    /// revoking it** (SKEIN-1375), each at the box's own connection.
    ///
    /// What would make it fail: the mint not authorised by the connection's Plane token, or made
    /// under a box's name (it would rotate that box's token); the call not carrying the minted
    /// token, or the item, the repo's project or the comment not in it; the token not revoked
    /// after.
    #[test]
    fn an_answer_is_posted_on_its_item_with_a_token_minted_and_revoked_for_it() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let (port, seen) = gateway_in_turn(vec![
            r#"{"token":"skein-test-answers-fake","agent":"pro/.skein-answers"}"#,
            r#"{"content":[{"type":"text","text":"{\"id\":\"c-1\"}"}]}"#,
            r#"{"revoked":"pro/.skein-answers"}"#,
        ]);
        tracked_box(port);

        let posted = comment_on_item("web-main", "SKEIN-12", "<p>keep &amp; drop</p>");
        let asked = seen.join().unwrap();
        assert_eq!(posted, Ok(()), "{asked:#?}");
        assert_eq!(asked.len(), 3, "{asked:#?}");
        let agent = answers_agent().unwrap();
        assert!(
            asked[0].starts_with("POST /v1/agent-tokens ")
                && asked[0].contains("Authorization: Bearer skein-test-plane-secret")
                && asked[0].contains(&format!(r#""agent":"{agent}""#))
                && asked[0].contains(PROJECT),
            "not minted as the answers agent with the Plane token: {}",
            asked[0]
        );
        let body: serde_json::Value =
            serde_json::from_str(asked[1].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(
            asked[1].starts_with("POST /v1/tools/call ")
                && asked[1].contains("Authorization: Bearer skein-test-answers-fake"),
            "the comment was not asked for with the minted token: {}",
            asked[1]
        );
        assert_eq!(
            body,
            serde_json::json!({"name": "plane_comments", "arguments": {"action": "add",
                "project_id": PROJECT, "issue_id": "SKEIN-12",
                "comment_html": "<p>keep &amp; drop</p>"}}),
        );
        assert!(
            asked[2].starts_with(&format!("DELETE /v1/agent-tokens/{agent} "))
                && asked[2].contains("Authorization: Bearer skein-test-plane-secret"),
            "the minted token was not revoked: {}",
            asked[2]
        );
    }

    /// **Two machines that post an answer at once each post theirs** (SKEIN-2196): the token one mints
    /// for it is not the other's to replace or revoke.
    ///
    /// What would make it fail: the answers agent called the same on both, so the other machine's
    /// revocation retires the token this one's comment is sent with.
    #[test]
    fn two_machines_that_post_an_answer_at_once_each_post_theirs() {
        let _g = env_lock();
        let mut env = env_pins();
        let gateway = StandIn::new();
        let port = gateway.url.rsplit(':').next().unwrap().parse().unwrap();
        let (here, there) = (tempdir(), tempdir());
        for home in [&here, &there] {
            env.set("SKEIN_HOME", home);
            env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
            tracked_box(port);
        }
        let post = || comment_on_item("web-main", "SKEIN-12", "<p>x</p>");
        assert_eq!(post(), Ok(()));
        let asked = gateway.asked();
        let theirs = asked[2].strip_prefix("DELETE /v1/agent-tokens/").unwrap();

        env.set("SKEIN_HOME", &here);
        env.set("SKEIN_FLEET_ROOT", here.join("fleet"));
        *gateway.meanwhile.lock().unwrap() = Some(theirs.to_string());
        assert_eq!(post(), Ok(()), "the other machine took this one's token");
        assert_eq!(live(&gateway), Vec::<String>::new(), "a token was left");
    }

    /// **A tool's refusal is a failure, in the gateway's words, and the token is still revoked.**
    /// The gateway answers a refused tool with a result marked `isError`, over a transfer that
    /// succeeded.
    ///
    /// What would make it fail: `tool_outcome` reading any JSON as success (the refusal reads as
    /// posted), or the revocation skipped when the call failed.
    #[test]
    fn a_refused_comment_is_said_and_its_token_still_revoked() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let (port, seen) = gateway_in_turn(vec![
            r#"{"token":"skein-test-answers-fake","agent":"pro/.skein-answers"}"#,
            r#"{"isError":true,"content":[{"type":"text","text":"NOT_FOUND: no item SKEIN-12\n\nWhat to do: check the id"}]}"#,
            r#"{"revoked":"pro/.skein-answers"}"#,
        ]);
        tracked_box(port);

        let posted = comment_on_item("web-main", "SKEIN-12", "<p>x</p>");
        let asked = seen.join().unwrap();
        assert_eq!(posted, Err("NOT_FOUND: no item SKEIN-12".to_string()));
        assert!(
            asked.len() == 3
                && asked[2].starts_with(&format!(
                    "DELETE /v1/agent-tokens/{} ",
                    answers_agent().unwrap()
                )),
            "{asked:#?}"
        );
    }

    /// **A box with no tracker, or a repo with no usable project, is refused before the gateway
    /// is asked anything**, in words that say which, and a repo's missing project names the repo
    /// and the setting on its page that fixes it.
    ///
    /// What would make it fail: a mint tried with no project (the gateway would mint a token
    /// scoped to nothing, and the comment would be refused for want of a project); the refusal
    /// naming the box rather than its repo, or not saying where on the repo's page to choose one.
    #[test]
    fn nothing_is_minted_for_a_box_with_no_tracker_project() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let (port, seen) = gateway_in_turn(vec![r#"{}"#]);
        tracked_box(port);
        let mut repos = load_repos().unwrap();
        repos[0].plane_project = String::new();
        save_repos(&repos).unwrap();
        assert_eq!(
            comment_on_item("web-main", "SKEIN-12", "<p>x</p>"),
            Err("the web repo has no Plane project chosen. Choose one under Plane project on the web repo's page".to_string())
        );
        repos[0].plane_project = "not a project".into();
        save_repos(&repos).unwrap();
        assert_eq!(
            comment_on_item("web-main", "SKEIN-12", "<p>x</p>"),
            Err("the web repo has a Plane project that is not a project's URL or uuid. Choose one under Plane project on the web repo's page".to_string())
        );
        repos[0].plane_project = PROJECT.into();
        repos[0].sync_connection = String::new();
        save_repos(&repos).unwrap();
        assert_eq!(
            comment_on_item("web-main", "SKEIN-12", "<p>x</p>"),
            Err("web-main is not connected to a tracker".to_string())
        );
        assert!(seen.join().unwrap().is_empty(), "the gateway was asked");
    }
}
