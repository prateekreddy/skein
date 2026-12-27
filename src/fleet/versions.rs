//! The agent CLIs and Rust toolchains every box runs, each a known version that skein fetched,
//! checked and rolled out, and the "restart to apply" that follows a rollout (SKEIN-1372).
//!
//! Two kinds of entry in the fleet depot (`fleet::depot`), and one rule for when a box moves onto a
//! new one. The owner's decisions of 2026-10-30, which this module is the whole of:
//!
//!  1. **A new CLI version is fetched, tested and rolled out automatically, above a floor.**
//!     [`watch_pass`] asks the npm registry what the newest claude-code is, fills each
//!     one the depot lacks in a namespace that sees no box, and tests it from the published entry
//!     ([`test_cli`]). The newest that passes is rolled out with no press ([`roll_forward`],
//!     SKEIN-1617, the owner's A9 of 2026-12-09, which replaced "Roll out" for Claude Code); the
//!     floor is `src/claude-code.version`. A Rust toolchain is still rolled out by the owner's press
//!     ([`rollout`]).
//!  2. **A box moves only when it is idle.** A rollout changes what the NEXT start binds. A running
//!     box keeps the entry it started with (each entry is immutable) and is shown "restart to
//!     apply" ([`stale_keys`], read by `fleet::why_cover_is_stale`). [`restart_onto_rollouts`]
//!     restarts it once it is idle, and never while it works.
//!  3. **Rust is per repo.** A repo whose tree names a toolchain in `rust-toolchain.toml` (or
//!     `rust-toolchain`) gets that toolchain, fetched once into the depot and shared read-only.
//!     Every other repo gets the fleet's default, which is rolled out like a CLI.
//!
//! **How a box gets its versions.** skein computes the map ([`wanted_versions`]), which names only
//! entries the depot holds in a shape a box can be given ([`cli_is_bindable`]); the box's spec
//! carries it (`BoxSpec::versions`, SKEIN-1518 slice 4) and hands it to the start in
//! `SKEIN_BOX_VERSIONS`, and `skein box-start` binds each named entry read-only where the box's PATH or
//! rustup already looks. The placement record keeps the spec's map: the launcher used to print what
//! it bound on a `SKEIN_VERSIONS` line for skein to parse back, an echo of what skein had just
//! told it, on a stream the box's own profile also writes. "Restart to apply" is then a diff of the
//! recorded map against the one skein would hand over now, for these two rows (`docs/architecture.md` §4.2).
//!
//! **And one kind no box is given**: the TypeScript skein's mod is type-checked with ([`TYPESCRIPT`],
//! SKEIN-1396), pinned in `src/typescript.version`, fetched by [`watch_pass`] and bound only into the
//! check of a claude-code entry.
//!
//! **What is kept.** Every entry a placed box records, the current version of each component and
//! the one before it, for rollback. Removing the rest is offered ([`clean`]); for Claude Code,
//! which is fetched on skein's own clock, the watch also removes it by itself, keeping the floor
//! and npm's newest besides, which it would only fetch again ([`let_go_of_unneeded`], SKEIN-1656).

use super::depot::{self, Kind, Links};
use super::*;
use crate::state::versions::next_try;
pub use crate::state::versions::{CheckResult, Rolled, Rollouts, Tested};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

// ------------------------------------------------------------------------------------------------
// The two kinds
// ------------------------------------------------------------------------------------------------

/// An agent CLI as the depot holds it: one npm prefix per version, holding that one package.
pub const AGENT_CLI: Kind = Kind {
    name: "agent-cli",
    at: None,
    noun: "an agent-cli entry",
    bookkeeping: &[],
    entry_is_nameable: cli_entry_is_nameable,
    // npm's `bin/<command>` is a relative link into the package, and that is how a prefix says
    // which file the command is.
    links: Links::Internal,
    // Measured on the fleet's sandbox, 2026-10-30: claude-code 2.1.314 is 558 MB with its native
    // binary. About twice that, for growth.
    fill_cap: 1200 << 20,
    // About four versions of each, which covers what running boxes use plus one for rollback.
    budget: 8 << 30,
    deadline: Duration::from_secs(20 * 60),
};

/// A Rust toolchain as the depot holds it: the directory rustup keeps under `toolchains/<name>`.
pub const RUST_TOOLCHAIN: Kind = Kind {
    name: "rust-toolchain",
    at: None,
    noun: "a rust-toolchain entry",
    bookkeeping: &[],
    entry_is_nameable: toolchain_is_nameable,
    // The fleet's toolchain has none (`find -type l`, 2026-10-30); a relative one inside the entry
    // is harmless, so a future component that adds one is not refused for it.
    links: Links::Internal,
    // The fleet's stable-aarch64 toolchain with the default profile is 1.6 GB.
    fill_cap: 3 << 30,
    budget: 12 << 30,
    deadline: Duration::from_secs(30 * 60),
};

/// The TypeScript compiler skein's mod is type-checked with (SKEIN-1396): one npm prefix per
/// version, `typescript@<version>`, holding that one package. Only the claude-code check reads it,
/// bound read-only at `/tsc` ([`checks_for`]); no box is given it, and it is no rollout component,
/// so it is not in [`CLIS`].
pub const TYPESCRIPT: Kind = Kind {
    name: "typescript",
    at: None,
    noun: "a typescript entry",
    bookkeeping: &[],
    entry_is_nameable: typescript_entry_is_nameable,
    // npm's `bin/tsc` is a relative link into the package, as an agent CLI's command is.
    links: Links::Internal,
    // Measured on the fleet's sandbox, 2026-10-30: typescript 5.9.3 installed with
    // `--ignore-scripts` into an empty prefix is 23.6 MB (22.5 MiB), two links and no other special
    // file, in under 3 s. About five times that, for growth.
    fill_cap: 128 << 20,
    // The pin and the one before it, many times over.
    budget: 1 << 30,
    deadline: Duration::from_secs(5 * 60),
};

/// One agent CLI skein manages: the runtime's name, the npm package, the command it installs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cli {
    pub runtime: &'static str,
    pub package: &'static str,
    pub command: &'static str,
}

/// The CLIs skein fetches, and the ones a box's npm prefix is projected with
/// (`fleet::binds::cli_rows`).
pub const CLIS: [Cli; 1] = [Cli {
    runtime: "claude",
    package: "@anthropic-ai/claude-code",
    command: "claude",
}];

/// The component the fleet's default Rust toolchain is rolled out under.
pub const RUST: &str = "rust";
/// The key a box's own repo toolchain is recorded under.
pub const RUST_REPO: &str = "rust-repo";
/// The key for a toolchain the box's repo pins and the depot does not hold yet (SKEIN-1415). The
/// launcher binds nothing for it: it names the entry in the box's rustup shim, which tells a cargo
/// run in the repo what is missing in place of rustup's read-only-file-system error. The box's
/// spec names it like a bound entry, so the box records what it was told, and when the entry arrives
/// the box is stale for `rust-toolchain` and moves onto it when idle, as onto any rollout.
pub const RUST_REPO_MISSING: &str = "rust-repo-missing";

fn cli(runtime: &str) -> Option<&'static Cli> {
    CLIS.iter().find(|c| c.runtime == runtime)
}

/// A plain release number, `<major>.<minor>.<patch>`, no leading zeros, no pre-release tag. It
/// reaches `npm install` on a command line and becomes a path, so it is a whitelist.
pub fn version_is_nameable(v: &str) -> bool {
    let number = |s: &str| {
        !s.is_empty()
            && s.len() <= 6
            && s.chars().all(|c| c.is_ascii_digit())
            && (s == "0" || !s.starts_with('0'))
    };
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| number(p))
}

/// `<runtime>@<version>`, split, for a runtime skein manages and a plain version.
pub fn cli_entry_parts(entry: &str) -> Option<(&'static Cli, &str)> {
    let (runtime, version) = entry.split_once('@')?;
    let cli = cli(runtime)?;
    version_is_nameable(version).then_some((cli, version))
}

fn cli_entry_is_nameable(entry: &str) -> bool {
    cli_entry_parts(entry).is_some()
}

/// Is `entry` the shape of an entry of any kind the depot holds: what [`fill_entry`] may have
/// recorded a failure for ([`Rollouts::failed`]).
fn any_entry_is_nameable(entry: &str) -> bool {
    cli_entry_is_nameable(entry)
        || toolchain_is_nameable(entry)
        || typescript_entry_is_nameable(entry)
}

/// `typescript@<version>`, a plain version, and nothing else.
fn typescript_entry_is_nameable(entry: &str) -> bool {
    entry
        .strip_prefix("typescript@")
        .is_some_and(version_is_nameable)
}

/// The host's target triple, as rustup names toolchains for it.
pub fn host_triple() -> String {
    format!("{}-unknown-linux-gnu", std::env::consts::ARCH)
}

/// A dated channel, `nightly-2026-08-01` or `beta-2026-08-01`.
fn dated_channel(s: &str) -> bool {
    let Some(date) = s
        .strip_prefix("nightly-")
        .or_else(|| s.strip_prefix("beta-"))
    else {
        return false;
    };
    let b = date.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && date
            .chars()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// A channel that names one toolchain for ever: `1.<minor>.<patch>` or a dated nightly or beta.
/// `stable`, `beta`, `nightly` and `1.80` name whatever upstream has today, which an immutable entry
/// cannot be.
pub fn channel_is_pinned(c: &str) -> bool {
    (version_is_nameable(c) && c.starts_with("1.")) || dated_channel(c)
}

/// `<pinned channel>-<triple>`, the name rustup gives the toolchain, split into its channel and
/// triple.
fn toolchain_base_parts(name: &str) -> Option<(&str, &str)> {
    if name.len() > 80 {
        return None;
    }
    let triple_ok = |t: &str| {
        let parts: Vec<&str> = t.split('-').collect();
        (3..=4).contains(&parts.len())
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            })
    };
    // A dated channel has two dashes of its own; a version has none.
    let split = if name.starts_with("nightly-") || name.starts_with("beta-") {
        name.match_indices('-').nth(3).map(|(i, _)| i)
    } else {
        name.find('-')
    };
    let at = split?;
    let (channel, triple) = (&name[..at], &name[at + 1..]);
    (channel_is_pinned(channel) && triple_ok(triple)).then_some((channel, triple))
}

/// The components every toolchain entry holds, so an entry's name never lists them: the minimal
/// profile's three, and the clippy and rustfmt the fleet's agents run on every repo.
const BASELINE_COMPONENTS: [&str; 5] = ["cargo", "clippy", "rust-std", "rustc", "rustfmt"];

/// The most extra components, and the most extra targets, one entry may hold. A repo's file names
/// them and a box writes that file, so each one is a fetch skein makes on the box's say.
const MAX_EXTRAS: usize = 8;

/// A rustup component name: `llvm-tools`, `rust-src`, `rust-analyzer`. Lowercase words joined by
/// single dashes, starting with a letter. It reaches rustup's command line and the entry's name.
fn component_is_nameable(c: &str) -> bool {
    c.len() <= 40
        && c.starts_with(|ch: char| ch.is_ascii_lowercase())
        && c.split('-').all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        })
}

/// A target triple: `wasm32-unknown-unknown`, `thumbv8m.main-none-eabi`. Two to five dashed parts
/// of lowercase letters, digits, `_` and `.`, each starting with a letter or digit, so never `..`.
fn target_is_nameable(t: &str) -> bool {
    let parts: Vec<&str> = t.split('-').collect();
    t.len() <= 60
        && (2..=5).contains(&parts.len())
        && parts.iter().all(|p| {
            p.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && !p.contains("..")
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
        })
}

/// A toolchain entry, read from its name: the toolchain rustup knows it by, and the components and
/// targets it holds beyond [`BASELINE_COMPONENTS`] and its own host target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainEntry<'a> {
    /// `<pinned channel>-<triple>`: the directory name rustup looks for under `toolchains/`.
    pub toolchain: &'a str,
    pub components: Vec<&'a str>,
    pub targets: Vec<&'a str>,
}

/// **A toolchain entry's name says what it holds** (SKEIN-1415):
/// `<channel>-<triple>[+<component>…][@<target>…]`, for example
/// `1.98.1-aarch64-unknown-linux-gnu@wasm32-unknown-unknown`, or
/// `1.98.1-aarch64-unknown-linux-gnu+llvm-tools+rust-src@wasm32-unknown-unknown`. Two repos pinning
/// one version with different targets are two entries, and two that ask for the same set are one.
/// Neither `+` nor `@` can appear in a channel, component or target, so the split is unambiguous,
/// and the name is cut at either to find the toolchain (`fleet::binds::rust`). Only the canonical spelling is an entry:
/// each list sorted, without repeats, without a baseline component or the host target, so one set
/// has one name.
pub fn toolchain_entry_parts(entry: &str) -> Option<ToolchainEntry<'_>> {
    if entry.len() > 240 {
        return None;
    }
    let (head, targets) = match entry.split_once('@') {
        Some((h, t)) => (h, t.split('@').collect::<Vec<_>>()),
        None => (entry, Vec::new()),
    };
    let (toolchain, components) = match head.split_once('+') {
        Some((tc, c)) => (tc, c.split('+').collect::<Vec<_>>()),
        None => (head, Vec::new()),
    };
    let (_, triple) = toolchain_base_parts(toolchain)?;
    let ascending = |v: &[&str]| v.windows(2).all(|w| w[0] < w[1]);
    let ok = components.len() <= MAX_EXTRAS
        && targets.len() <= MAX_EXTRAS
        && ascending(&components)
        && ascending(&targets)
        && components
            .iter()
            .all(|c| component_is_nameable(c) && !BASELINE_COMPONENTS.contains(c))
        && targets
            .iter()
            .all(|t| target_is_nameable(t) && *t != triple);
    ok.then_some(ToolchainEntry {
        toolchain,
        components,
        targets,
    })
}

/// The entry name for `toolchain` with these components and targets, in the canonical spelling
/// [`toolchain_entry_parts`] reads: the baseline components and the host target are dropped, the
/// rest sorted. `None` when any name is not the shape of one, or there are too many.
pub fn toolchain_entry(
    toolchain: &str,
    components: &[String],
    targets: &[String],
) -> Option<String> {
    let (_, triple) = toolchain_base_parts(toolchain)?;
    // Each name is checked before it is joined: `a+b` is not a component, though its two halves,
    // read back from the joined name, would each be one.
    if !(components.iter().all(|c| component_is_nameable(c))
        && targets.iter().all(|t| target_is_nameable(t)))
    {
        return None;
    }
    let components: BTreeSet<&str> = components
        .iter()
        .map(String::as_str)
        .filter(|c| !BASELINE_COMPONENTS.contains(c))
        .collect();
    let targets: BTreeSet<&str> = targets
        .iter()
        .map(String::as_str)
        .filter(|t| *t != triple)
        .collect();
    let mut name = toolchain.to_string();
    for c in &components {
        name.push('+');
        name.push_str(c);
    }
    for t in &targets {
        name.push('@');
        name.push_str(t);
    }
    toolchain_entry_parts(&name).is_some().then_some(name)
}

fn toolchain_is_nameable(name: &str) -> bool {
    toolchain_entry_parts(name).is_some()
}

/// The kind a component's entries are of.
pub fn kind_of(component: &str) -> Option<&'static Kind> {
    if cli(component).is_some() {
        Some(&AGENT_CLI)
    } else if component == RUST {
        Some(&RUST_TOOLCHAIN)
    } else {
        None
    }
}

// ------------------------------------------------------------------------------------------------
// What is rolled out, and what was tested
// ------------------------------------------------------------------------------------------------

/// The record, or an empty one when there is none yet or it does not parse: then nothing is rolled
/// out, and every box binds what it bound before this existed.
pub fn rollouts() -> Rollouts {
    crate::state::versions::read(&crate::config::skein_home())
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub(super) fn update_rollouts<R>(
    f: impl FnOnce(&mut Rollouts) -> Result<R, String>,
) -> Result<R, String> {
    crate::state::versions::update(&crate::config::skein_home(), f)
}

/// Make `entry` the version every box of `component` starts on from now: the owner's press for a
/// Rust toolchain, and for Claude Code what [`roll_forward`] does on its own (SKEIN-1617).
///
/// Refused unless the entry is published, is of that component, and, for a CLI, passes its tests
/// now ([`passes_now`]); for Claude Code, also unless it is at or above the floor in
/// `src/claude-code.version`. A running box is not touched: it shows "restart to apply" and moves
/// when it is idle.
pub fn rollout(component: &str, entry: &str) -> Result<Rolled, String> {
    let kind = kind_of(component).ok_or_else(|| format!("{component:?} is not a component"))?;
    if !depot::is_published(kind, entry) {
        return Err(format!("{entry} is not in the fleet's {} store", kind.name));
    }
    if let Some((cli, version)) = cli_entry_parts(entry) {
        if cli.runtime != component {
            return Err(format!("{entry} is not a version of {component}"));
        }
        if let Some(pin) = pinned(component).filter(|p| !at_or_above(version, p)) {
            return Err(format!(
                "{component} {pin} is the oldest version skein's mod is checked against in CI, so \
                 {version} cannot be rolled out. The floor is src/claude-code.version, moved by a \
                 reviewed commit."
            ));
        }
    } else if component != RUST {
        return Err(format!("{entry} is not a version of {component}"));
    }
    update_rollouts(|r| {
        if kind.name == AGENT_CLI.name && !passes_now(&r.tested, entry) {
            return Err(format!(
                "{entry} has not passed its tests against the skein that runs now, so it cannot \
                 be rolled out. Run its tests first."
            ));
        }
        let was = r.current.get(component).map(|c| c.entry.clone());
        let rolled = Rolled {
            entry: entry.to_string(),
            previous: was.filter(|w| w != entry),
            at: chrono::Utc::now().timestamp(),
        };
        r.current.insert(component.to_string(), rolled.clone());
        Ok(rolled)
    })
}

// ------------------------------------------------------------------------------------------------
// What a box gets
// ------------------------------------------------------------------------------------------------

/// The toolchain entry a box's tree names, read **as data**: `rust-toolchain.toml`'s
/// `[toolchain]` `channel`, `components` and `targets`, or the one line of a legacy
/// `rust-toolchain`, named as [`toolchain_entry`] names it. `None` when there is no file, the file
/// is a link or larger than 4 KB, it names a channel that moves (`stable`, `nightly`, `1.80`),
/// which the fleet's default then serves, or any component or target is not the shape of one.
///
/// The tree is the box's, so this is hostile input read on skein's side: opened without following
/// a link at its last component, read to a bound, and only a pinned channel's exact shape, and
/// component and target names of their exact shapes, are used. A file with one bad name pins
/// nothing, rather than a toolchain that silently lacks what the repo asked for. The file's
/// `profile` is not read: every entry is the minimal profile plus the baseline and what the file
/// names, and a box's rustup never installs, so the profile has nothing to choose.
pub fn repo_toolchain(tree: &Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    for (file, toml) in [("rust-toolchain.toml", true), ("rust-toolchain", false)] {
        let Ok(f) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(tree.join(file))
        else {
            continue;
        };
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return None;
        }
        let mut text = String::new();
        if f.take(4097).read_to_string(&mut text).is_err() || text.len() > 4096 {
            return None;
        }
        let (channel, components, targets) = if toml || text.contains("[toolchain]") {
            (
                toml_string(&toml_value(&text, "channel")?)?,
                toml_list(toml_value(&text, "components").as_deref())?,
                toml_list(toml_value(&text, "targets").as_deref())?,
            )
        } else {
            let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
            (line.to_string(), Vec::new(), Vec::new())
        };
        let triple = host_triple();
        let channel = channel
            .strip_suffix(&format!("-{triple}"))
            .unwrap_or(&channel)
            .to_string();
        if !channel_is_pinned(&channel) {
            return None;
        }
        return toolchain_entry(&format!("{channel}-{triple}"), &components, &targets);
    }
    None
}

/// The raw value of `key = …` in the `[toolchain]` table, comments dropped, and nothing cleverer.
/// An array that opens on the key's line and closes on a later one is joined into one line.
fn toml_value(text: &str, key: &str) -> Option<String> {
    let mut in_table = false;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            in_table = line == "[toolchain]";
            continue;
        }
        if !in_table {
            continue;
        }
        let Some((k, value)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let mut v = value.trim().to_string();
        if v.starts_with('[') {
            // An array never closed comes back unclosed, for `toml_list` to refuse, rather than
            // as no value, which would read as no list at all.
            while !v.contains(']') {
                let Some(more) = lines.next() else { break };
                v.push_str(more.split('#').next().unwrap_or("").trim());
            }
        }
        return Some(v);
    }
    None
}

/// A TOML basic or literal string, `"x"` or `'x'`, unquoted.
fn toml_string(v: &str) -> Option<String> {
    let v = v.trim();
    v.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .map(str::to_string)
}

/// A TOML array of strings, `["a", 'b',]`; empty when the key is absent, `None` when it is not
/// that shape. The names in it are checked by [`toolchain_entry`], not here.
fn toml_list(v: Option<&str>) -> Option<Vec<String>> {
    let Some(v) = v else {
        return Some(Vec::new());
    };
    let inner = v.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    for item in inner.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        out.push(toml_string(item)?);
    }
    (out.len() <= 2 * MAX_EXTRAS).then_some(out)
}

/// The versions skein would hand box `name` if it started now: each CLI's and the default
/// toolchain's current entry, each only when it is published, and the box's own repo toolchain:
/// under [`RUST_REPO`] when it is published, under [`RUST_REPO_MISSING`] when it is not. A
/// component with nothing rolled out is absent, and the box binds what it did before.
///
/// **A repo's pin does not wait for a fleet default** (SKEIN-1415). With none rolled out, the
/// start puts the box's rustup home together from the bootstrap's own toolchains, still the
/// default, and the repo's entry beside them (`fleet::binds::rust`).
pub fn wanted_versions(name: &Name) -> BTreeMap<String, String> {
    wanted_with(&rollouts(), &Path::new(&box_root(name)).join("tree"))
}

fn wanted_with(r: &Rollouts, tree: &Path) -> BTreeMap<String, String> {
    let mut want = BTreeMap::new();
    for c in CLIS {
        if let Some(entry) = shown(r, c.runtime).starts_on {
            want.insert(c.runtime.to_string(), entry);
        }
    }
    let default = shown(r, RUST).starts_on;
    if let Some(default) = &default {
        want.insert(RUST.to_string(), default.clone());
    }
    if let Some(own) = repo_toolchain(tree).filter(|own| default.as_ref() != Some(own)) {
        let key = match depot::is_published(&RUST_TOOLCHAIN, &own) {
            true => RUST_REPO,
            false => RUST_REPO_MISSING,
        };
        want.insert(key.to_string(), own);
    }
    want
}

/// **The entry new boxes of `component` start on, derived from what the store holds**: the
/// rollout record's entry when the store holds it in a shape a box can be given ([`cli_is_bindable`]
/// for a CLI, published for the default toolchain), else none, with the entry named as missing
/// (`crate::state::versions`). [`wanted_versions`] and [`view`] both read it, so what the Update
/// pane says new boxes start on is what a start hands them.
pub fn shown(r: &Rollouts, component: &str) -> crate::state::versions::Shown {
    use crate::state::versions::{derive, Declared, Observed, Record};
    let entry = r.current.get(component).map(|c| c.entry.as_str());
    let placed = entry.is_some_and(|e| match cli(component) {
        Some(c) => cli_is_bindable(c, e),
        None => component == RUST && depot::is_published(&RUST_TOOLCHAIN, e),
    });
    derive(&Record {
        declared: Declared { entry },
        observed: Observed { placed },
    })
}

/// **Whether a box can be given CLI entry `entry`**: published, and its command the link npm made
/// into the entry's own package, `../lib/node_modules/<package>/…` with no `..` past that, with the
/// package directory there. A start binds the package at the box's npm prefix and makes the
/// command that same link, so an entry that fails this has no command a box could run. The
/// launcher used to make this check itself and leave such an entry out of what it reported bound;
/// now the spec never names one (SKEIN-1518 slice 4), so the record and "restart to apply" agree
/// with what the box runs.
pub fn cli_is_bindable(cli: &Cli, entry: &str) -> bool {
    if !depot::is_published(&AGENT_CLI, entry) {
        return false;
    }
    let at = depot::kind_dir(&AGENT_CLI).join(entry);
    let Ok(link) = std::fs::read_link(at.join("bin").join(cli.command)) else {
        return false;
    };
    let Some(link) = link.to_str() else {
        return false;
    };
    link.strip_prefix(&format!("../lib/node_modules/{}/", cli.package))
        .is_some_and(|rest| !rest.is_empty() && !format!("/{rest}/").contains("/../"))
        && std::fs::symlink_metadata(at.join("lib/node_modules").join(cli.package))
            .is_ok_and(|m| m.is_dir())
}

/// The map as the launcher takes it, `key=entry` separated by spaces.
pub fn versions_env(want: &BTreeMap<String, String>) -> String {
    want.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The stale-reason keys for a box born with `born` when skein would now hand it `now`:
/// `agent-cli` when a CLI moved, `rust-toolchain` when its toolchain did. Each is "restart to
/// apply" on a box (`BOX_RESTART_REASONS`, cockpit/src/boxview.mjs).
pub fn stale_keys(
    born: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
) -> Vec<&'static str> {
    let moved = |k: &str| born.get(k) != now.get(k);
    let mut keys = Vec::new();
    if CLIS.iter().any(|c| moved(c.runtime)) {
        keys.push("agent-cli");
    }
    if moved(RUST) || moved(RUST_REPO) || moved(RUST_REPO_MISSING) {
        keys.push("rust-toolchain");
    }
    keys
}

/// The stale keys this module owns, for the restart rule: a box stale for nothing else is restarted
/// by [`restart_onto_rollouts`] when it is idle.
pub const VERSION_KEYS: [&str; 2] = ["agent-cli", "rust-toolchain"];

/// One component a running box is behind on, for the box's own signal file and the cockpit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Pending {
    pub component: String,
    /// What the box runs, or empty when it runs the sandbox's own copy.
    pub have: String,
    /// What a restart gives it, or empty when a restart takes it back to the sandbox's own copy.
    pub new: String,
}

/// What box `name` would get from a restart, against what it was born with. A missing repo
/// toolchain is not a version a restart gives, so [`RUST_REPO_MISSING`] is never one; when its
/// entry arrives, the `rust-repo` row says so.
pub fn pending_for(record: &crate::place::PlaceRecord, name: &Name) -> Vec<Pending> {
    let Some(born) = &record.versions else {
        return Vec::new();
    };
    let now = wanted_versions(name);
    let keys: BTreeSet<&String> = born.keys().chain(now.keys()).collect();
    keys.into_iter()
        // A key skein no longer manages (`codex`, on a box started before SKEIN-1511) is nothing a
        // restart would give it, so it is not a version the box is behind on.
        .filter(|k| cli(k).is_some() || matches!(k.as_str(), RUST | RUST_REPO))
        .filter(|k| born.get(*k) != now.get(*k))
        .map(|k| Pending {
            component: k.clone(),
            have: born.get(k).cloned().unwrap_or_default(),
            new: now.get(k).cloned().unwrap_or_default(),
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------
// Fill and test
// ------------------------------------------------------------------------------------------------

/// npm, in the depot's namespace, installing `package@version` into an empty prefix named for the
/// entry. `scripts` says whether the package's install scripts run there.
fn npm_prefix_fill(entry: &str, package: &str, version: &str, scripts: bool) -> depot::Fill {
    let mut fetch: Vec<String> = vec![
        "npm".into(),
        "install".into(),
        "--global".into(),
        "--prefix".into(),
        format!("/stage/out/{entry}"),
        "--no-fund".into(),
        "--no-audit".into(),
    ];
    if !scripts {
        fetch.push("--ignore-scripts".into());
    }
    fetch.push(format!("{package}@{version}"));
    depot::Fill {
        fetch,
        env: vec![
            ("npm_config_cache".into(), "/stage/npm".into()),
            ("npm_config_update_notifier".into(), "false".into()),
        ],
        read_only: Vec::new(),
        out: "out".into(),
    }
}

/// The fill for a CLI version: one package into an empty prefix named for the entry. The package's
/// install script runs there (claude-code's places its native binary), as upstream code,
/// unprivileged, writing only staging.
pub fn cli_fill(entry: &str) -> Result<depot::Fill, String> {
    let (cli, version) = cli_entry_parts(entry)
        .ok_or_else(|| format!("{entry:?} is not a CLI and a version, like claude@2.1.314"))?;
    Ok(npm_prefix_fill(entry, cli.package, version, true))
}

/// The fill for a TypeScript version: the same, with `--ignore-scripts`. TypeScript has no install
/// script, so the tarball npm checks against its integrity is all that lands.
pub fn typescript_fill(entry: &str) -> Result<depot::Fill, String> {
    let version = entry
        .strip_prefix("typescript@")
        .filter(|v| version_is_nameable(v))
        .ok_or_else(|| {
            format!("{entry:?} is not typescript and a version, like typescript@5.9.3")
        })?;
    Ok(npm_prefix_fill(entry, "typescript", version, false))
}

/// The fill for a toolchain entry: the sandbox's own rustup, bound read-only into the depot's
/// namespace, installing into a rustup home inside staging. rustup checks every component against
/// the channel manifest's sha256.
///
/// It installs the entry's toolchain with the minimal profile, [`BASELINE_COMPONENTS`]' clippy and
/// rustfmt and the components the entry's name lists, and the targets it lists (SKEIN-1415), then
/// moves rustup's `toolchains/<toolchain>` to `out/<entry>`, since the entry is named for all of
/// that and rustup names the directory for the toolchain alone. Every name reaches the command as
/// its own argument, after the shell's script, so none of it is ever read as shell.
pub fn toolchain_fill(name: &str) -> Result<depot::Fill, String> {
    let entry = toolchain_entry_parts(name).ok_or_else(|| {
        format!(
            "{name:?} is not a pinned toolchain, like 1.98.0-{} or 1.98.0-{}@wasm32-unknown-unknown",
            host_triple(),
            host_triple()
        )
    })?;
    let rustup = format!("{}/cargo/bin/rustup", skein_toolchain_path());
    let components = ["clippy", "rustfmt"]
        .into_iter()
        .chain(entry.components.iter().copied())
        .collect::<Vec<_>>()
        .join(",");
    let mut fetch: Vec<String> = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"set -e; r=$1; e=$2; t=$3; shift 3; "$r" toolchain install "$t" "$@"; mv -- "/stage/rh/toolchains/$t" "/stage/out/$e""#.into(),
        "sh".into(),
        "/opt/skein-rustup/rustup".into(),
        name.into(),
        entry.toolchain.into(),
        "--profile".into(),
        "minimal".into(),
        "--component".into(),
        components,
    ];
    if !entry.targets.is_empty() {
        fetch.push("--target".into());
        fetch.push(entry.targets.join(","));
    }
    fetch.push("--no-self-update".into());
    Ok(depot::Fill {
        fetch,
        env: vec![
            ("RUSTUP_HOME".into(), "/stage/rh".into()),
            ("CARGO_HOME".into(), "/stage/ch".into()),
        ],
        read_only: vec![(rustup, "/opt/skein-rustup/rustup".into())],
        out: "out".into(),
    })
}

/// The one Claude Code version skein's mod is checked against, and so the one the fleet may roll
/// out (SKEIN-1380, the owner's option (a)). `src/claude-code.version` is the only place it is
/// written: CI's `plugin` job reads the same file, and `the_ci_pins_are_the_fleets_pins` fails if
/// either stops doing so. Moving it is a reviewed commit, whose CI runs `tools/plugin-check.sh`
/// against the new build before any box can be given it.
pub const CLAUDE_CODE_PIN: &str = include_str!("../claude-code.version");

/// The one TypeScript version skein's mod is type-checked with, by CI and by the fleet's check of a
/// claude-code entry alike (SKEIN-1396). `src/typescript.version` is the only place it is written:
/// CI's `plugin` job reads the same file, and `the_ci_pins_are_the_fleets_pins` fails if
/// either stops doing so.
pub const TYPESCRIPT_PIN: &str = include_str!("../typescript.version");

/// The depot entry of the pinned TypeScript, `typescript@<pin>`.
pub fn typescript_entry() -> String {
    format!("typescript@{}", TYPESCRIPT_PIN.trim())
}

/// The floor of `runtime`, when it has one: claude-code does. A component with a floor is one that
/// [`rolls_out_by_itself`]. `src/claude-code.version` is the
/// oldest version the fleet may run, the one CI checks the mod against; any newer version that
/// passes the fleet's own check of the mod rolls out without a press (SKEIN-1617, the owner's
/// decision A9 of 2026-12-09, option (a) of plan 4.4).
pub fn pinned(runtime: &str) -> Option<&'static str> {
    (runtime == "claude").then(|| CLAUDE_CODE_PIN.trim())
}

/// **Does `component` roll out with no press** ([`roll_forward`]): Claude Code does, above its
/// floor, so the cockpit offers it no "Roll out" and the route refuses one (SKEIN-1655). A Rust
/// toolchain is rolled out by the owner's press.
pub fn rolls_out_by_itself(component: &str) -> bool {
    pinned(component).is_some()
}

/// A plain `major.minor.patch` as numbers, for ordering. `None` for anything
/// [`version_is_nameable`] refuses.
fn version_order(v: &str) -> Option<(u32, u32, u32)> {
    if !version_is_nameable(v) {
        return None;
    }
    let mut n = v.split('.').map(|p| p.parse::<u32>().ok());
    Some((n.next()??, n.next()??, n.next()??))
}

/// Is `v` the floor `floor` or newer? A version that cannot be ordered is not.
fn at_or_above(v: &str, floor: &str) -> bool {
    matches!((version_order(v), version_order(floor)), (Some(a), Some(b)) if a >= b)
}

/// **The skein plugin this build hands every box**, named by the SHA-256 of its files
/// (`runtime::PLUGIN_FILES`, path and content). A claude-code entry's pass is a pass of this plugin
/// only: a skein upgrade that changes the plugin makes every record from before it stale.
pub fn plugin_build() -> String {
    let mut h = crate::util::Sha256::new();
    for (rel, body) in crate::runtime::PLUGIN_FILES {
        h.update(rel.as_bytes());
        h.update(&[0]);
        h.update(body.as_bytes());
        h.update(&[0]);
    }
    h.finish()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Does the checkout at `source`, whose plugin `tools/plugin-check.sh` tests, hold the plugin this
/// build hands its boxes? An update that did not finish leaves a newer one there, and a roll back
/// does.
fn checkout_has_this_plugin(source: &str) -> bool {
    let plugin = Path::new(source).join("src/plugin");
    crate::runtime::PLUGIN_FILES
        .iter()
        .all(|(rel, body)| std::fs::read(plugin.join(rel)).is_ok_and(|b| b == body.as_bytes()))
}

/// Does `entry`'s record say it passed, **against what a test of it would use now**: for
/// claude-code, the pinned TypeScript and this build's plugin. A pass from before either moved is
/// not a pass.
pub fn passes_now(tested: &BTreeMap<String, Tested>, entry: &str) -> bool {
    let Some(t) = tested.get(entry).filter(|t| t.ok) else {
        return false;
    };
    match cli_entry_parts(entry) {
        Some((cli, _)) if cli.runtime == "claude" => {
            t.typescript == typescript_for(cli) && t.plugin.as_deref() == Some(&plugin_build())
        }
        _ => true,
    }
}

/// Does `entry` need testing: it has no record, or one made against a TypeScript or plugin other
/// than a test would use now. A claude-code entry below the floor is never tested, since it can
/// never be rolled out.
fn needs_test(tested: &BTreeMap<String, Tested>, entry: &str) -> bool {
    let Some((cli, version)) = cli_entry_parts(entry) else {
        return false;
    };
    if pinned(cli.runtime).is_some_and(|floor| !at_or_above(version, floor)) {
        return false;
    }
    match tested.get(entry) {
        None => true,
        Some(t) => {
            t.typescript != typescript_for(cli)
                || (cli.runtime == "claude" && t.plugin.as_deref() != Some(&plugin_build()))
        }
    }
}

/// **The Claude Code version every box should be on**: the newest published entry at or above the
/// floor that [`passes_now`]. `None` when none does; then nothing moves.
pub fn candidate(tested: &BTreeMap<String, Tested>, published: &[String]) -> Option<String> {
    let floor = pinned("claude")?;
    published
        .iter()
        .filter_map(|e| match cli_entry_parts(e) {
            Some((cli, v)) if cli.runtime == "claude" && at_or_above(v, floor) => {
                Some((version_order(v)?, e))
            }
            _ => None,
        })
        .filter(|(_, e)| passes_now(tested, e))
        .max()
        .map(|(_, e)| e.clone())
}

/// **The rollout without a press** (SKEIN-1617): make [`candidate`] the current Claude Code when it
/// is not already. Each running box then moves onto it at its own idle moment
/// ([`restart_onto_rollouts`]). Returns a line for the server's log when it did something.
///
/// **Only an entry a box can be given is a candidate** ([`cli_is_bindable`], SKEIN-1967). A current
/// entry the store holds but no box could run, its command not the link npm made, is then not the
/// candidate, so this rolls back to the newest one that is, the way it rolls forward. A published
/// entry is never filled again in place, because boxes may still bind it.
pub fn roll_forward() -> Option<String> {
    let r = rollouts();
    let current = r.current.get("claude").map(|c| c.entry.clone());
    let bindable: Vec<String> = depot::published(&AGENT_CLI)
        .into_iter()
        .filter(|e| cli_entry_parts(e).is_some_and(|(cli, _)| cli_is_bindable(cli, e)))
        .collect();
    let Some(next) = candidate(&r.tested, &bindable) else {
        return current.map(|c| match bindable.contains(&c) {
            true => format!(
                "no Claude Code version passes skein's test of its mod now; boxes stay on {c}"
            ),
            false => format!(
                "{c} is rolled out but no box can be given it, and no other Claude Code version \
                 passes skein's test of its mod now"
            ),
        });
    };
    if current.as_deref() == Some(next.as_str()) {
        return None;
    }
    Some(match rollout("claude", &next) {
        Ok(_) => format!(
            "rolled out {next}: it passed skein's test of its mod; each box moves when it is idle"
        ),
        Err(e) => format!("could not roll out {next}: {e}"),
    })
}

/// The Claude Code entry every box starting now binds: what the Update pane says new boxes start
/// on ([`shown`]), so the current rollout when the depot holds it in a shape a box can be given.
/// `None` on a fleet that has never rolled one out, and on one whose rollout no box could run,
/// which [`ensure_claude`] then rolls back.
pub fn rolled_out_claude() -> Option<String> {
    shown(&rollouts(), "claude").starts_on
}

/// **The one way a box gets Claude Code** (SKEIN-1382): a rolled-out depot entry, and on a fleet
/// with none yet, the one this makes before the first box starts.
///
/// The launch used to `npm install` claude-code into the sandbox's own prefix whenever a box could
/// not find one, so a fresh fleet's first CLI, and every box's on a fleet with nothing rolled out,
/// was whatever npm had that day, untested and changed in place under running boxes. Now a fleet
/// with nothing rolled out fetches the floor (`src/claude-code.version`, the version CI checks the
/// mod against) and the pinned TypeScript into the depot, tests the mod against them, and rolls the
/// floor out: the same fill, test and [`roll_forward`] the watch runs, minus the registry, since
/// the watch moves the fleet past the floor on its own clock afterwards. A fleet that has a rollout
/// does none of it, so every later start costs one read of `versions.json`. A rollout the store
/// holds but no box could run counts as none (SKEIN-1967): the start rolls back to the newest
/// entry that passes and can be given, and the Update pane, which reads the same [`shown`], says
/// that entry from then on.
///
/// Fails, in a sentence for the person starting the box, when no entry passes: a box started then
/// would come up without its agent.
pub fn ensure_claude(sandbox: &str, step: &dyn Fn(&str)) -> Result<String, String> {
    if let Some(entry) = rolled_out_claude() {
        return Ok(entry);
    }
    let floor = format!("claude@{}", CLAUDE_CODE_PIN.trim());
    let ts = typescript_entry();
    let mut said = Vec::new();
    for (kind, entry, fill) in [
        (&AGENT_CLI, &floor, cli_fill(&floor)),
        (&TYPESCRIPT, &ts, typescript_fill(&ts)),
    ] {
        if depot::is_published(kind, entry) {
            continue;
        }
        step(&format!("fetching {entry} for the fleet"));
        if let Err(e) = fill.and_then(|f| fill_entry(sandbox, kind, entry, &f)) {
            said.push(format!(
                "could not fetch {entry}: {}",
                e.lines().last().unwrap_or("")
            ));
        }
    }
    // A failed test of the floor is made again rather than believed: with nothing else to give a box,
    // it is all that a start can try again.
    if rollouts().tested.get(&floor).is_some_and(|t| !t.ok) {
        update_rollouts(|r| {
            r.tested.remove(&floor);
            Ok(())
        })?;
    }
    step("testing Claude Code against skein's mod");
    said.extend(test_pass(sandbox));
    said.extend(roll_forward());
    rolled_out_claude().ok_or_else(|| match floor_unbindable(&floor) {
        Some(removable) => floor_cannot_be_given(&floor, removable, &said),
        None => no_claude_yet(&floor, &said),
    })
}

/// Whether the floor is in the store in a shape no box can be given ([`cli_is_bindable`]), and if
/// so whether a person can remove it under Settings → Update ([`clean`] refuses what [`kept`]
/// holds). `None` when it is not there or a box can be given it.
///
/// The start does not take it away and fetch it again itself (SKEIN-1968): a published entry is
/// never filled in place ([`fill_entry`]), the depot keeps the floor for the watch
/// ([`kept_by_the_watch`]), and one the record or a box still names may be bound into a box now.
/// And a fetch of the same release lays it out the same way, which is the likelier cause.
fn floor_unbindable(floor: &str) -> Option<bool> {
    let (c, _) = cli_entry_parts(floor)?;
    if !depot::is_published(&AGENT_CLI, floor) || cli_is_bindable(c, floor) {
        return None;
    }
    Some(kept(&AGENT_CLI).is_ok_and(|k| !k.contains(floor)))
}

/// What a start says when the floor is in the store but no box can be given it, and no other
/// version passes: [`no_claude_yet`] would say it is still being fetched and tested, which nothing
/// is doing.
fn floor_cannot_be_given(floor: &str, removable: bool, said: &[String]) -> String {
    let others = if said.is_empty() {
        String::new()
    } else {
        format!(" ({})", said.join("; "))
    };
    let remove = if removable {
        format!(
            " Or remove {floor} under Settings → Update and start the box again: the start \
             fetches it afresh."
        )
    } else {
        String::new()
    };
    format!(
        "this fleet has no Claude Code a box can run, so a box would start without its agent. \
         {floor} is in the fleet's store, but its claude command is not the link npm makes into \
         its package, so no box can be given it, and no other version passes skein's test of its \
         mod{others}. The version watch fetches npm's newest Claude Code and tests it; once one \
         passes, starting the box again uses it, and Settings → Update shows when.{remove}"
    )
}

/// What a start says when [`ensure_claude`] found no Claude Code it could roll out.
fn no_claude_yet(floor: &str, said: &[String]) -> String {
    let what = if said.is_empty() {
        "nothing was fetched or tested".to_string()
    } else {
        said.join("; ")
    };
    format!(
        "this fleet has no Claude Code yet, so a box would start without its agent. skein fetches \
         {floor} and tests its mod against it before any box runs it, and that did not finish: \
         {what}. Starting the box again tries again, and Settings → Update shows what was fetched \
         and tested."
    )
}

/// A check run against a CLI entry before it may be rolled out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliCheck {
    pub name: &'static str,
    /// The command, run in [`check_script`]'s namespace: the entry read-only at `/cli`, with
    /// `/cli/bin` first on `PATH`, and skein's own source read-only at `/skein-src`.
    pub argv: Vec<String>,
    /// Variables set for it.
    pub env: Vec<(String, String)>,
    /// Paths bound read-only into its namespace besides, `(source in the sandbox, path inside)`.
    pub binds: Vec<(String, String)>,
}

/// Every check for `version` of `cli`. First the version check (SKEIN-870's lesson: the version is
/// what the binary says when asked, not what a file name claims). Then, for Claude Code, **the
/// mod's own check** (SKEIN-1359): `tools/plugin-check.sh` from skein's source, with the entry's
/// `claude` first on `PATH` and `CLAUDE_CODE_VERSION` set, so it refuses a build other than the one
/// under test. It validates and tests `src/plugin` with that build, runs it headless offline, and
/// type-checks the hooks module against the declarations that build lays, with the pinned
/// TypeScript at `typescript` bound read-only at `/tsc` and named by `TSC` (SKEIN-1396). A check the
/// script says it cannot run (exit 2, a tool missing) is a failure: an untested build is not rolled
/// out.
pub fn checks_for(cli: &Cli, version: &str, typescript: &Path) -> Vec<CliCheck> {
    let mut all = vec![CliCheck {
        name: "version",
        argv: vec![format!("/cli/bin/{}", cli.command), "--version".into()],
        env: Vec::new(),
        binds: Vec::new(),
    }];
    if cli.runtime == "claude" {
        all.push(CliCheck {
            name: "plugin-check",
            argv: vec!["bash".into(), "/skein-src/tools/plugin-check.sh".into()],
            env: vec![
                ("CLAUDE_CODE_VERSION".into(), version.to_string()),
                ("TSC".into(), "/tsc/bin/tsc".into()),
            ],
            binds: vec![(typescript.display().to_string(), "/tsc".into())],
        });
    }
    all
}

/// The namespace a check runs in: the entry read-only at `/cli`, skein's source read-only at
/// `/skein-src`, the check's own binds, `/usr` and `/etc`, all read-only, a private `/tmp` as `HOME` and `TMPDIR`, **no
/// network**, a cleared environment, its own PID namespace, ended with its parent.
fn check_script(entry_dir: &str, source: &str, check: &CliCheck) -> String {
    let argv = check
        .argv
        .iter()
        .map(|a| sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let env: String = check
        .env
        .iter()
        .map(|(k, v)| format!(" --setenv {} {}", sh_quote(k), sh_quote(v)))
        .collect();
    let binds: String = check
        .binds
        .iter()
        .map(|(from, to)| format!(" --ro-bind {} {}", sh_quote(from), sh_quote(to)))
        .collect();
    format!(
        "timeout -k 5 600 bwrap --unshare-all --unshare-pid --die-with-parent --new-session \
         --clearenv --ro-bind /usr /usr --ro-bind-try /bin /bin --ro-bind-try /lib /lib \
         --ro-bind-try /lib64 /lib64 --ro-bind /etc /etc --proc /proc --dev /dev --tmpfs /tmp \
         --ro-bind {entry} /cli --ro-bind-try {source} /skein-src{binds} --chdir /tmp \
         --setenv HOME /tmp --setenv TMPDIR /tmp --setenv PATH /cli/bin:/usr/local/bin:/usr/bin:/bin \
         --setenv DISABLE_AUTOUPDATER 1{env} -- {argv} 2>&1",
        entry = sh_quote(entry_dir),
        source = sh_quote(source),
    )
}

/// Does the entry look like the prefix a start projects: `bin/<command>` a link into
/// `lib/node_modules/<package>/`?
fn cli_entry_shape(entry_dir: &Path, cli: &Cli) -> Result<(), String> {
    let link = entry_dir.join("bin").join(cli.command);
    let target = std::fs::read_link(&link)
        .map_err(|_| format!("bin/{} is not a link npm made", cli.command))?;
    let want = format!("../lib/node_modules/{}/", cli.package);
    let t = target.to_string_lossy();
    if !t.starts_with(&want) || t.contains("/../") {
        return Err(format!(
            "bin/{} leads to {t}, not into {}",
            cli.command, cli.package
        ));
    }
    if !entry_dir
        .join("lib/node_modules")
        .join(cli.package)
        .is_dir()
    {
        return Err(format!("the entry has no lib/node_modules/{}", cli.package));
    }
    Ok(())
}

/// The TypeScript entry a test of `cli` is run with: the pinned one for Claude Code, whose mod's
/// check type-checks with it, and none for any other CLI.
fn typescript_for(cli: &Cli) -> Option<String> {
    (cli.runtime == "claude").then(typescript_entry)
}

/// Run every check for a published CLI entry, and record the outcome. A check passes when it exits
/// 0; the version check also needs the entry's version in what the binary said.
///
/// A claude-code entry is not tested at all until the pinned TypeScript is published: its mod's
/// check would only say a tool is missing, and that is no verdict on the build, so nothing is
/// recorded and the next pass tries again. Nor is it while the checkout's plugin is not this build's
/// ([`checkout_has_this_plugin`]). Neither is a check that could not be run, or was ended
/// before it had its answer: by `timeout`, whose own status is 124 or 137, or by a signal.
pub fn test_cli(sandbox: &str, entry: &str) -> Result<Tested, String> {
    let (cli, version) =
        cli_entry_parts(entry).ok_or_else(|| format!("{entry:?} is not a CLI and a version"))?;
    if !depot::is_published(&AGENT_CLI, entry) {
        return Err(format!("{entry} is not in the fleet's agent-cli store"));
    }
    let typescript = typescript_for(cli);
    if let Some(ts) = typescript
        .as_deref()
        .filter(|ts| !depot::is_published(&TYPESCRIPT, ts))
    {
        return Err(format!(
            "{entry} waits for {ts}, which its mod's check needs and the fleet's store does not \
             have yet"
        ));
    }
    let source = skein_source_path();
    if cli.runtime == "claude" && !checkout_has_this_plugin(&source) {
        return Err(format!(
            "{entry} is not tested: the source in {source} holds another version of skein's plugin \
             than this skein gives its boxes. Update skein, and it is"
        ));
    }
    let ts_dir = depot::kind_dir(&TYPESCRIPT).join(typescript.as_deref().unwrap_or_default());
    let dir = depot::kind_dir(&AGENT_CLI).join(entry);
    let plugin = (cli.runtime == "claude").then(plugin_build);
    let mut tested = Tested {
        ok: true,
        at: chrono::Utc::now().timestamp(),
        checks: Vec::new(),
        typescript,
        plugin,
    };
    if let Err(why) = cli_entry_shape(&dir, cli) {
        tested.ok = false;
        tested.checks.push(CheckResult {
            name: "shape".into(),
            ok: false,
            said: why,
        });
    } else {
        for check in checks_for(cli, version, &ts_dir) {
            let ran = crate::place::sandbox_itself(sandbox).attempt(
                &check_script(&dir.display().to_string(), &source, &check),
                &[],
                Duration::from_secs(660),
            );
            let ran = ran.map_err(|e| format!("its {} check did not run: {e}", check.name))?;
            if matches!(ran.code, 124 | 137 | -1) {
                return Err(format!(
                    "its {} check was ended before it had an answer, as on a machine that is very \
                     busy or short of memory",
                    check.name
                ));
            }
            let said = String::from_utf8_lossy(&ran.out).trim().to_string();
            let ok = ran.code == 0 && (check.name != "version" || said.contains(version));
            let lines: Vec<&str> = said.lines().collect();
            let said = lines[lines.len().saturating_sub(8)..].join("\n");
            tested.ok &= ok;
            tested.checks.push(CheckResult {
                name: check.name.into(),
                ok,
                said,
            });
        }
    }
    let record = tested.clone();
    update_rollouts(|r| {
        r.tested.insert(entry.to_string(), record);
        Ok(())
    })?;
    Ok(tested)
}

/// Fill `entry` of `kind` with `fill`, recording a failure for the cockpit and for the next try.
pub fn fill_entry(
    sandbox: &str,
    kind: &Kind,
    entry: &str,
    fill: &depot::Fill,
) -> Result<(), String> {
    fill_entry_by(sandbox, kind, entry, fill, &epoch_now)
}

fn epoch_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// [`fill_entry`] with the clock it is given, read once the fill is over: a fill can take half an
/// hour, and the wait before the next try starts when it failed.
fn fill_entry_by(
    sandbox: &str,
    kind: &Kind,
    entry: &str,
    fill: &depot::Fill,
    clock: &dyn Fn() -> i64,
) -> Result<(), String> {
    if depot::is_published(kind, entry) {
        return Ok(());
    }
    let outcome = depot::fill_with(sandbox, kind, fill).and_then(|(staged, _)| {
        staged
            .entries
            .iter()
            .any(|e| e == entry)
            .then_some(())
            .ok_or_else(|| {
                format!(
                    "the fetch staged {} and not {entry}",
                    staged.entries.join(", ")
                )
            })
    });
    let failed = outcome.as_ref().err().cloned();
    update_rollouts(|r| {
        match &failed {
            Some(why) => r.fill_failed(entry, why, clock()),
            None => r.forget_failure(entry),
        };
        Ok(())
    })?;
    outcome
}

/// The newest version of each CLI on the npm registry: `npm view <package> version`, which reads
/// the registry's metadata and runs nothing of the package's.
fn upstream_versions(sandbox: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for c in CLIS {
        let script = format!(
            "timeout 60 npm view {} version 2>/dev/null",
            sh_quote(c.package)
        );
        if let Ok(out) =
            crate::place::sandbox_itself(sandbox).exec(&script, Duration::from_secs(90))
        {
            let v = out.trim();
            if version_is_nameable(v) {
                found.insert(c.runtime.to_string(), v.to_string());
            }
        }
    }
    found
}

/// **A CLI update, start to finish** (the owner's decisions 1 and A9): ask the registry, fill each
/// version [`fetched_versions`] names that the depot lacks and the pinned TypeScript if it lacks
/// that, test every entry that needs it ([`test_pass`]), roll out the newest Claude Code that
/// passes ([`roll_forward`]), and then let go of the Claude Code versions nothing names
/// ([`let_go_of_unneeded`]), and of any version of an agent CLI skein no longer runs that no box
/// records ([`let_go_of_stranded`]). Before the tests, the bootstrap's Rust toolchain is adopted as the
/// fleet's first default if it never has been ([`adopt_default_toolchain`]). Returns a line for each
/// thing it did, for the server's log.
pub fn watch_pass(sandbox: &str) -> Vec<String> {
    let mut said = Vec::new();
    depot::sweep_staging(&AGENT_CLI);
    depot::sweep_staging(&RUST_TOOLCHAIN);
    depot::sweep_staging(&TYPESCRIPT);
    let upstream = upstream_versions(sandbox);
    let _ = update_rollouts(|r| {
        r.upstream.extend(upstream.clone());
        Ok(())
    });
    for entry in fetched_versions(&upstream) {
        if depot::is_published(&AGENT_CLI, &entry) {
            continue;
        }
        match cli_fill(&entry).and_then(|f| fill_entry(sandbox, &AGENT_CLI, &entry, &f)) {
            Ok(()) => said.push(format!("fetched {entry} for the fleet")),
            Err(e) => said.push(format!(
                "could not fetch {entry}: {}",
                e.lines().last().unwrap_or("")
            )),
        }
    }
    // The TypeScript claude-code's mod is type-checked with (SKEIN-1396), before anything is
    // tested with it.
    let ts = typescript_entry();
    if !depot::is_published(&TYPESCRIPT, &ts) {
        match typescript_fill(&ts).and_then(|f| fill_entry(sandbox, &TYPESCRIPT, &ts, &f)) {
            Ok(()) => said.push(format!("fetched {ts} for the mod's check")),
            Err(e) => said.push(format!(
                "could not fetch {ts}: {}",
                e.lines().last().unwrap_or("")
            )),
        }
    }
    said.extend(adopt_default_toolchain(sandbox, adopt_bootstrap_toolchain));
    said.extend(test_pass(sandbox));
    said.extend(roll_forward());
    said.extend(let_go_of_unneeded());
    said.extend(let_go_of_stranded());
    said
}

/// The entries the watch fetches: for a CLI with a floor, the floor and npm's newest when it is
/// newer; for any other, npm's newest. A release below the floor is never fetched.
pub fn fetched_versions(upstream: &BTreeMap<String, String>) -> BTreeSet<String> {
    let mut wanted = BTreeSet::new();
    for c in CLIS {
        let newest = upstream.get(c.runtime);
        match pinned(c.runtime) {
            Some(floor) => {
                wanted.insert(format!("{}@{floor}", c.runtime));
                if let Some(v) = newest.filter(|v| at_or_above(v, floor)) {
                    wanted.insert(format!("{}@{v}", c.runtime));
                }
            }
            None => {
                if let Some(v) = newest {
                    wanted.insert(format!("{}@{v}", c.runtime));
                }
            }
        }
    }
    wanted
}

/// Test every published CLI entry that [`needs_test`]: no record, or one from a TypeScript or a
/// plugin other than the one it would be tested with now. Returns a line for each.
pub fn test_pass(sandbox: &str) -> Vec<String> {
    let mut said = Vec::new();
    let tested = rollouts().tested;
    for entry in depot::published(&AGENT_CLI) {
        if !needs_test(&tested, &entry) {
            continue;
        }
        match test_cli(sandbox, &entry) {
            Ok(t) if t.ok => said.push(format!("{entry} passed its tests; it can be rolled out")),
            Ok(_) => said.push(format!("{entry} failed its tests")),
            Err(e) => said.push(format!("could not test {entry}: {e}")),
        }
    }
    said
}

/// Fill the toolchain any placed box's repo names that the depot lacks, one per pass, whether or
/// not the fleet has a default rolled out: a start binds a repo's entry beside the
/// bootstrap's toolchain as well as beside a default (SKEIN-1415).
///
/// A fill that failed is tried again once its wait is over ([`next_try`]), which is read from the
/// record, so a restart of the server neither shortens nor restarts it. One never tried goes first,
/// then the one tried longest ago, so one that keeps failing holds up no other. The failure and its
/// reason stay in the record until a fill works or no box's repo names the toolchain any more, and
/// [`view`] shows them.
///
/// [`watch_pass`] retries what it fetches on its own clock instead: a CLI's newest version changes
/// under it, and boxes run on the one they have.
pub fn serve_repo_toolchains(sandbox: &str) -> Vec<String> {
    serve_repo_toolchains_by(sandbox, &epoch_now)
}

fn serve_repo_toolchains_by(sandbox: &str, clock: &dyn Fn() -> i64) -> Vec<String> {
    let mut wants: BTreeSet<String> = BTreeSet::new();
    // Only the name is needed — the toolchain is read from the box's own checkout — so a box whose
    // record could not be read is still served (SKEIN-360). A `places` that could not be listed is
    // said in the server's log, and the pass serves nothing until it can be.
    let placed = match crate::place::placed_boxes(sandbox) {
        Ok(placed) => placed,
        Err(why) => {
            return vec![format!(
                "could not list the boxes to see which Rust toolchains they need ({why}); none is \
                 fetched until that directory can be read"
            )]
        }
    };
    for name in placed.names() {
        if let Some(t) = repo_toolchain(&Path::new(&box_root(name)).join("tree")) {
            wants.insert(t);
        }
    }
    let lacking = |entry: &str| !depot::is_published(&RUST_TOOLCHAIN, entry);
    let mut r = rollouts();
    let adopting = r.adopted.is_none() && !r.current.contains_key(RUST);
    let adoption: BTreeSet<String> = r
        .tried
        .iter()
        .filter(|(_, t)| adopting && t.adoption)
        .map(|(entry, _)| entry.clone())
        .collect();
    let keep = |entry: &str| {
        !toolchain_is_nameable(entry)
            || (lacking(entry) && (wants.contains(entry) || adoption.contains(entry)))
    };
    if !r.failed.keys().all(|entry| keep(entry)) {
        let _ = update_rollouts(|r| {
            r.keep_failures(keep);
            Ok(())
        });
        r = rollouts();
    }
    let now = clock();
    let tried_at = |entry: &str| r.tried.get(entry).map(|t| t.at);
    // A try recorded later than now is from before the clock was set back, and holds nothing up.
    let due = |entry: &str| match r.failed.get(entry) {
        Some(why) => {
            next_try(why, r.tried.get(entry)) <= now || tried_at(entry).is_some_and(|at| at > now)
        }
        None => true,
    };
    let Some(want) = wants
        .iter()
        .filter(|want| lacking(want) && due(want))
        .min_by_key(|want| (r.failed.contains_key(*want), tried_at(want)))
    else {
        return Vec::new();
    };
    vec![match toolchain_fill(want)
        .and_then(|f| fill_entry_by(sandbox, &RUST_TOOLCHAIN, want, &f, clock))
    {
        Ok(()) => format!("fetched Rust {want} for the fleet"),
        Err(e) => format!(
            "could not fetch Rust {want}: {}",
            e.lines().last().unwrap_or("")
        ),
    }]
}

/// **The fleet's first default Rust toolchain** (SKEIN-1417): the bootstrap's toolchain, adopted into
/// the depot by `adopt` ([`adopt_bootstrap_toolchain`] outside a test), where the versions view
/// offers "Roll out" for it. Adopting rolls nothing out; the press still does.
///
/// Once: nothing when an adoption is recorded in [`Rollouts::adopted`], so a person's Remove of the
/// adopted entry stands, and nothing when a Rust default is already rolled out. An adoption that
/// fails is tried again at the next [`watch_pass`], six hours later; it is a copy of a toolchain
/// already in the sandbox, never a fetch.
pub fn adopt_default_toolchain(
    sandbox: &str,
    adopt: impl FnOnce(&str) -> Result<String, String>,
) -> Option<String> {
    let r = rollouts();
    if r.adopted.is_some() || r.current.contains_key(RUST) {
        return None;
    }
    Some(match adopt(sandbox) {
        Ok(name) => match update_rollouts(|r| {
            r.adopted = Some(name.clone());
            Ok(())
        }) {
            Ok(()) => format!(
                "adopted the bootstrap's Rust toolchain as {name}, which can now be rolled out as \
                 the fleet's default"
            ),
            Err(e) => format!(
                "adopted the bootstrap's Rust toolchain as {name}, and could not record that it \
                 was ({e}), so the next pass adopts it again"
            ),
        },
        Err(e) => format!(
            "could not adopt the bootstrap's Rust toolchain as the fleet's default: {}",
            e.lines().last().unwrap_or("")
        ),
    })
}

/// Publish the toolchain `bootstrap.sh` installed as the depot's first Rust entry, named for the
/// version its `rustc` reports, so it can be rolled out as the fleet's default. A
/// copy, made in the depot's namespace from the toolchain bound read-only.
pub fn adopt_bootstrap_toolchain(sandbox: &str) -> Result<String, String> {
    let triple = host_triple();
    let from = format!(
        "{}/rustup/toolchains/stable-{triple}",
        skein_toolchain_path()
    );
    let said = crate::place::sandbox_itself(sandbox)
        .exec(
            &format!("{}/bin/rustc --version", sh_quote(&from)),
            Duration::from_secs(30),
        )
        .map_err(|e| format!("the fleet's toolchain does not answer: {e}"))?;
    let version = said
        .split_whitespace()
        .nth(1)
        .filter(|v| version_is_nameable(v))
        .ok_or_else(|| format!("cannot read a version from {said:?}"))?;
    let name = format!("{version}-{triple}");
    let fill = depot::Fill {
        fetch: vec![
            "cp".into(),
            "-a".into(),
            "--".into(),
            "/adopt".into(),
            format!("/stage/out/{name}"),
        ],
        env: Vec::new(),
        read_only: vec![(from, "/adopt".into())],
        out: "out".into(),
    };
    fill_entry(sandbox, &RUST_TOOLCHAIN, &name, &fill).inspect_err(|_| {
        let _ = update_rollouts(|r| {
            if let Some(tried) = r.tried.get_mut(&name) {
                tried.adoption = true;
            }
            Ok(())
        });
    })?;
    Ok(name)
}

// ------------------------------------------------------------------------------------------------
// The view, and the clean
// ------------------------------------------------------------------------------------------------

/// Every entry a placed box records, running or stopped, plus each component's current and previous.
/// A stopped box starts on the current entry, but its record is kept as a use until it does, so a
/// clean never removes something a person could still be looking at.
///
/// Every sandbox's records, and `Err` on any record or listing it could not read: a box whose
/// versions are unknown may be using any entry, so nothing is offered for removal. The listing
/// used to flatten its own error to no records, which offered every entry no rollout kept.
pub fn kept(kind: &Kind) -> Result<BTreeSet<String>, String> {
    let mut keep = BTreeSet::new();
    let r = rollouts();
    for (component, rolled) in &r.current {
        if kind_of(component).is_some_and(|k| k.name == kind.name) {
            keep.insert(rolled.entry.clone());
            keep.extend(rolled.previous.clone());
        }
    }
    let records = crate::place::place_records().map_err(|why| {
        format!("skein cannot list the boxes ({why}), so it cannot say which versions they use")
    })?;
    for (name, record) in records {
        let record = record.map_err(|why| {
            format!(
                "skein cannot read {name}'s placement record ({why}), so it cannot say which \
                 versions {name} uses"
            )
        })?;
        keep.extend(record.versions.unwrap_or_default().into_values());
    }
    Ok(keep)
}

/// One entry, for the cockpit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EntryView {
    pub name: String,
    pub bytes: u64,
    /// The boxes whose placement record names it.
    pub boxes: Vec<String>,
    pub tested: Option<Tested>,
    pub current: bool,
    pub previous: bool,
    /// Whether the clean would remove it now.
    pub removable: bool,
}

/// A Rust toolchain the store lacks because getting it failed ([`Rollouts::failed`]), for the
/// cockpit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FailedFetch {
    pub name: String,
    /// What the failure said: the last lines the fetch printed, or skein's own reason.
    pub why: String,
    /// When skein tries again, in epoch seconds; a moment already past when it is due ([`next_try`]).
    pub next_try: i64,
}

/// One component, for the cockpit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ComponentView {
    pub component: String,
    pub kind: String,
    /// `current`, `missing` or `none`, as [`shown`] derives it.
    pub status: &'static str,
    /// The entry new boxes start on: the rollout, only while the store holds it ([`shown`]).
    pub current: Option<String>,
    /// The rolled-out entry the store does not hold, which no box can be given.
    pub missing: Option<String>,
    pub previous: Option<String>,
    /// The newest version upstream, for a CLI.
    pub upstream: Option<String>,
    /// The oldest version boxes may run, for a CLI with a floor (`src/claude-code.version`): the
    /// one CI checks the mod against. Every newer version that passes rolls out by itself.
    pub floor: Option<String>,
    /// Whether this component rolls out with no press ([`rolls_out_by_itself`]); the cockpit then
    /// offers no "Roll out" for it.
    pub automatic: bool,
    pub entries: Vec<EntryView>,
    /// The toolchains skein could not get, each with when it tries again.
    /// Empty for a CLI, which [`watch_pass`] fetches again every pass.
    pub failed: Vec<FailedFetch>,
    /// Running boxes still on another entry, which move when they are idle, each with what
    /// holds it back now.
    pub waiting_to_restart: Vec<Waiting>,
}

/// One running box that is behind a rollout, and why it has not moved yet (SKEIN-1680): the
/// reading [`restart_onto_rollouts`] makes of it ([`held_back`]), as the cockpit words it
/// (`cockpit/src/waiting.mjs`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Waiting {
    pub name: String,
    /// `idle`, `turn`, `asking`, `subagents`, `owner`, `processes`, `no-facts`, `not-reporting`,
    /// `requests-unread` or `processes-unread`.
    pub why: &'static str,
    /// What `why` is about: the minutes of idleness a box that did not ask must show (`idle`),
    /// how many subagents run (`subagents`), the processes by name (`processes`); else empty.
    pub what: Vec<String>,
}

/// Why box `name`, which is behind a rollout, has not been restarted onto it: read now, through
/// the same [`Boxes`] and the same rule as the restart pass.
pub fn waiting(name: &str, fleet: &impl Boxes) -> Waiting {
    use super::idle::Held;
    let (why, what) = match held_back(&fleet.now(name), fleet) {
        None => ("idle", vec![(IDLE_GRACE.as_secs() / 60).to_string()]),
        Some(Held::Turn) => ("turn", vec![]),
        Some(Held::Asking) => ("asking", vec![]),
        // The engine's word for a person being asked in the session; every other state that is
        // not `waiting` (`working`, `compacting`) is a turn under way.
        Some(Held::State(s)) if s == "needs-input" => ("asking", vec![]),
        Some(Held::State(_)) => ("turn", vec![]),
        Some(Held::Subagents(n)) => ("subagents", vec![n.to_string()]),
        Some(Held::Owner) => ("owner", vec![]),
        Some(Held::Running(found)) => ("processes", found),
        Some(Held::NoFacts) => ("no-facts", vec![]),
        Some(Held::NotReporting) => ("not-reporting", vec![]),
        Some(Held::OwnerUnread) => ("requests-unread", vec![]),
        Some(Held::ProcessesUnread) => ("processes-unread", vec![]),
    };
    Waiting {
        name: name.to_string(),
        why,
        what,
    }
}

/// **The boxes not known to be stopped that are still on another entry than a restart would give
/// them**, by component:
/// what Settings -> Update lists as waiting to restart ([`ComponentView::waiting_to_restart`]) and
/// `skein doctor`'s `box agent` line names, read from each box's placement record ([`pending_for`]).
/// A box's own pinned toolchain counts under [`RUST`]. One computation for both, so the page and the
/// doctor cannot disagree about which boxes are behind.
pub fn running_behind(
    placed: &[(Name, crate::place::PlaceRecord)],
) -> BTreeMap<String, Vec<String>> {
    let mut behind: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, record) in placed {
        if unstopped_record(name).is_none() {
            continue;
        }
        for p in pending_for(record, name) {
            let c = if p.component == RUST_REPO {
                RUST
            } else {
                &p.component
            };
            behind
                .entry(c.to_string())
                .or_default()
                .push(name.to_string());
        }
    }
    behind
}

/// What the depot holds per component, who uses what, and what can be rolled out or removed.
/// `fleet` is asked why each running box that is behind has not moved ([`waiting`]).
pub fn view(fleet: &impl Boxes) -> Vec<ComponentView> {
    let r = rollouts();
    let mut users: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // Who uses what is for reading, and a census that failed shows fewer users (SKEIN-360). It
    // cannot cost an entry: `removable` is [`kept`]'s answer, which refuses on the same failure,
    // so with an unreadable record or `places` nothing is offered for removal at all.
    let placed = crate::place::placed_boxes(&crate::place::fleet_sandbox())
        .map(|placed| placed.boxes)
        .unwrap_or_default();
    for (name, record) in &placed {
        for entry in record.versions.clone().unwrap_or_default().into_values() {
            users.entry(entry).or_default().push(name.to_string());
        }
    }
    let mut behind = running_behind(&placed);
    let kept_cli = kept(&AGENT_CLI).ok();
    let kept_rust = kept(&RUST_TOOLCHAIN).ok();
    let mut out = Vec::new();
    let components: Vec<&str> = CLIS.iter().map(|c| c.runtime).chain([RUST]).collect();
    for component in components {
        let kind = kind_of(component).expect("a component");
        let kept = if kind.name == AGENT_CLI.name {
            &kept_cli
        } else {
            &kept_rust
        };
        let rolled = r.current.get(component);
        let now = shown(&r, component);
        let entries = depot::published(kind)
            .into_iter()
            .filter(|e| match cli_entry_parts(e) {
                Some((c, _)) => c.runtime == component,
                None => component == RUST,
            })
            .map(|name| EntryView {
                bytes: depot::entry_bytes(kind, &name),
                boxes: users.get(&name).cloned().unwrap_or_default(),
                tested: r.tested.get(&name).cloned(),
                current: now.starts_on.as_deref() == Some(name.as_str()),
                previous: rolled.is_some_and(|c| c.previous.as_deref() == Some(name.as_str())),
                removable: kept.as_ref().is_some_and(|k| !k.contains(&name)),
                name,
            })
            .collect();
        out.push(ComponentView {
            component: component.to_string(),
            kind: kind.name.to_string(),
            status: now.status,
            current: now.starts_on.clone(),
            missing: now.missing.clone(),
            previous: rolled.and_then(|c| c.previous.clone()),
            upstream: r.upstream.get(component).cloned(),
            floor: pinned(component).map(str::to_string),
            automatic: rolls_out_by_itself(component),
            entries,
            failed: r
                .failed
                .iter()
                .filter(|(e, _)| component == RUST && toolchain_is_nameable(e))
                .filter(|(e, _)| !depot::is_published(kind, e))
                .map(|(name, why)| FailedFetch {
                    name: name.clone(),
                    why: why.clone(),
                    next_try: next_try(why, r.tried.get(name)),
                })
                .collect(),
            waiting_to_restart: behind
                .remove(component)
                .unwrap_or_default()
                .iter()
                .map(|name| waiting(name, fleet))
                .collect(),
        });
    }
    out
}

/// The TypeScript skein's mod is type-checked with, for the cockpit: read-only, since it is moved
/// only by a reviewed change to `src/typescript.version`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TypeScriptView {
    /// `typescript@<pin>`.
    pub entry: String,
    /// Whether the fleet's store has it yet.
    pub published: bool,
}

/// The pinned TypeScript, and whether the depot has it.
pub fn typescript_view() -> TypeScriptView {
    let entry = typescript_entry();
    TypeScriptView {
        published: depot::is_published(&TYPESCRIPT, &entry),
        entry,
    }
}

/// Remove entries the person confirmed, each only if nothing keeps it at the moment of removal.
pub fn clean(kind_name: &str, names: &[String]) -> Result<depot::Cleaned, String> {
    let kind = [&AGENT_CLI, &RUST_TOOLCHAIN]
        .into_iter()
        .find(|k| k.name == kind_name)
        .ok_or_else(|| format!("{kind_name:?} is not a kind of version skein keeps"))?;
    let done = depot::remove_unused(kind, names, || kept(kind))?;
    let _ = update_rollouts(|r| {
        for n in names {
            r.tested.remove(n);
        }
        Ok(())
    });
    Ok(done)
}

/// What the version watch must keep of Claude Code besides [`kept`]: the floor and npm's newest,
/// which [`fetched_versions`] names. Removing either would only have the next pass fetch it again,
/// hundreds of MB each, and test it again (SKEIN-1656).
fn kept_by_the_watch(r: &Rollouts) -> BTreeSet<String> {
    fetched_versions(&r.upstream)
}

/// Everything [`unneeded_claude`] keeps, or `None` when no Claude Code is rolled out yet. The
/// record of rollouts is read strictly here: read as empty, a record that does not parse would name
/// no current and no previous.
fn claude_keep() -> Result<Option<BTreeSet<String>>, String> {
    let r: Rollouts = crate::state::versions::read(&crate::config::skein_home())
        .map_err(|e| format!("skein cannot read its record of rollouts: {e}"))?
        .unwrap_or_default();
    if !r.current.contains_key("claude") {
        return Ok(None);
    }
    let mut keep = kept(&AGENT_CLI)?;
    keep.extend(kept_by_the_watch(&r));
    Ok(Some(keep))
}

/// **The Claude Code entries nothing names** (SKEIN-1656): published, and neither a version a
/// placed box records, running or stopped, nor the current one, nor the one before it kept for
/// rollback ([`kept`]), nor one the watch would fetch again ([`kept_by_the_watch`]).
///
/// Empty, rather than a guess, whenever skein cannot say what is in use: no record of rollouts, one
/// that does not parse (read as empty it would name no current and no previous), no Claude Code
/// rolled out yet, or a placement record that cannot be read. Only Claude Code (every entry of
/// [`AGENT_CLI`] is one): it is the one component fetched on skein's own clock, and a Rust
/// toolchain changes only by the owner's press.
pub fn unneeded_claude() -> Result<Vec<String>, String> {
    let Some(keep) = claude_keep()? else {
        return Ok(Vec::new());
    };
    Ok(depot::published(&AGENT_CLI)
        .into_iter()
        .filter(|e| !keep.contains(e))
        .collect())
}

/// **Let go of the Claude Code versions nothing names**, at the end of each [`watch_pass`], once
/// any rollout of that pass is recorded. What is removed is checked again under the depot's lock
/// at the moment of removal ([`depot::remove_unused`]), against the same rule. Returns a line for
/// the server's log when it removed something or could not decide.
pub fn let_go_of_unneeded() -> Option<String> {
    let names = match unneeded_claude() {
        Ok(names) if names.is_empty() => return None,
        Ok(names) => names,
        Err(e) => return Some(format!("kept every Claude Code version: {e}")),
    };
    let still_kept =
        || claude_keep()?.ok_or_else(|| "no Claude Code is rolled out any more".to_string());
    match depot::remove_unused(&AGENT_CLI, &names, still_kept) {
        Ok(done) => {
            let _ = update_rollouts(|r| {
                for n in &done.removed {
                    r.tested.remove(n);
                }
                Ok(())
            });
            Some(format!(
                "removed {} from the fleet's depot, {} MB: no box records it, and it is not the \
                 current Claude Code, the one kept for rollback, the floor or npm's newest",
                done.removed.join(", "),
                done.freed / (1024 * 1024)
            ))
        }
        Err(e) => Some(format!("kept every Claude Code version: {e}")),
    }
}

/// **Let go of the depot's entries for agent CLIs skein no longer runs** (SKEIN-1863), at the end
/// of each [`watch_pass`] beside [`let_go_of_unneeded`]: an entry such as `codex@0.166.0`, left
/// when SKEIN-1511 removed the Codex runtime, that [`cli_entry_is_nameable`] no longer accepts. No
/// view lists it, so no clean offers it, and the owner chose automatic removal (SKEIN-1656).
///
/// An entry a placed box records, running or stopped, is kept: that box's launcher bound it, and
/// its record is the only thing that says so ([`kept`]). The rest is removed, and the record of
/// tests forgets every name the depot can no longer hold that no box records, both under the
/// depot's lock ([`depot::remove_stranded`]). So do the record of failed fills, for a name no kind
/// of the depot's can hold that no box records, and the rollouts, for a component [`kind_of`] does
/// not know, with the rollback it kept (SKEIN-1867): no view reads either, since [`view`] walks
/// [`CLIS`] and [`RUST`] and shows no failed fill but a toolchain's. Returns a line for the server's log when it
/// removed an entry or could not decide; nothing for a stranded entry a box still binds, which is
/// the same every pass until that box is placed again.
pub fn let_go_of_stranded() -> Option<String> {
    let r = rollouts();
    let nothing_stranded = depot::stranded(&AGENT_CLI).is_empty()
        && r.tested.keys().all(|k| cli_entry_is_nameable(k))
        && r.failed.keys().all(|k| any_entry_is_nameable(k))
        && r.current.keys().all(|c| kind_of(c).is_some());
    if nothing_stranded {
        return None;
    }
    let forget = |bound: &BTreeSet<String>| {
        update_rollouts(|r| {
            r.tested
                .retain(|k, _| cli_entry_is_nameable(k) || bound.contains(k));
            r.keep_failures(|k| any_entry_is_nameable(k) || bound.contains(k));
            r.current.retain(|c, _| kind_of(c).is_some());
            Ok(())
        })
    };
    match depot::remove_stranded(&AGENT_CLI, || kept(&AGENT_CLI), forget) {
        Ok(done) if done.removed.is_empty() => None,
        Ok(done) => Some(format!(
            "removed {} from the fleet's depot, {} MB: skein no longer runs that agent CLI, and no \
             box records it",
            done.removed.join(", "),
            done.freed / (1024 * 1024)
        )),
        Err(e) => Some(format!(
            "kept the depot's versions of agent CLIs skein no longer runs: {e}"
        )),
    }
}

// ------------------------------------------------------------------------------------------------
// Restart to apply
// ------------------------------------------------------------------------------------------------

/// How long a box must have been idle, by the fallback reading, before skein restarts it onto a
/// rollout on its own. Long enough that a person reading the box's last answer is not cut off.
pub const IDLE_GRACE: Duration = Duration::from_secs(10 * 60);

/// Has box `name` asked? By skein's copies of the `restart` envelopes in its outbox that wait
/// (`self_asks::restart_asked`), never by a file the box can still change.
pub fn restart_requested(name: &str) -> bool {
    Name::new(name).is_some_and(|n| super::self_asks::restart_asked(&n))
}

/// A box as the restart pass needs it: its name, its turn state by its engine
/// (`board::engine_state`) and the engine's own turn facts when its mod writes them
/// (`board::engine_exact`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxNow {
    pub name: String,
    pub state: String,
    pub exact: Option<super::idle::ExactTurn>,
}

/// When each box was first seen idle in the current stretch, so the grace is a stretch of idleness
/// and not one reading.
#[derive(Debug, Default)]
pub struct IdleMemory(
    std::sync::Mutex<BTreeMap<String, std::time::Instant>>,
    /// Said already that the record of rollouts cannot be read.
    std::sync::atomic::AtomicBool,
);

/// **What the restart pass reads of a box, and what it does to one**: the board and the box, as
/// skein-server hands them over, and as a test stands in for them.
pub trait Boxes {
    /// Why the box's start is stale (`fleet::why_cover_is_stale`).
    fn stale_of(&self, name: &str) -> Vec<&'static str>;
    /// The box's turn read again, at the moment of the restart.
    fn now(&self, name: &str) -> BoxNow;
    /// Whether anything the box asked of the owner waits (`queue::waits_on_owner`).
    fn waits_on_owner(&self, name: &str) -> Result<bool, String>;
    /// The box's processes that are not its agent's (`fleet::idle::others_now`).
    fn others(&self, name: &str) -> Result<Vec<String>, String>;
    /// What the box's engine holds in the background, one line each (`board::engine_watchers`).
    fn watchers(&self, name: &str) -> Vec<String>;
    /// The whole-box restart, then its agent reopened on its conversation. `Ok(Some)` is a box that
    /// was restarted and whose agent was not reopened (`sandbox::restart_box_and_reopen`).
    fn restart(&self, name: &str) -> Result<Option<String>, String>;
    /// Put a note in the box's own inbox (`mailbox::send_message`, kind [`RESTARTED_KIND`]).
    fn tell(&self, name: &str, note: &str) -> Result<(), String>;
}

/// The kind of the inbox note a restarted box is left: the one note that wakes an idle agent
/// (`src/plugin/hooks/wake.ts`), since it is the agent that has to start its watchers again.
pub const RESTARTED_KIND: &str = "restarted";

/// **What a restarted box is told**, or `None` when nothing was running in the background: then
/// nothing is sent, and the agent waits at its prompt where it was.
///
/// The watchers are the box's own report, out of a file every box of its repo can write
/// (`signals::engine_watchers`), and this note arrives as skein's. So they are quoted, one a
/// line, under a sentence that says whose words they are.
pub fn restarted_note(watchers: &[String]) -> Option<String> {
    if watchers.is_empty() {
        return None;
    }
    let quoted: Vec<String> = watchers.iter().map(|w| format!("> {w}")).collect();
    Some(format!(
        "this box was restarted onto a new version while it was idle, and what it ran in the \
         background stopped with it. Before the restart its session reported these running (its \
         own words, quoted). Start again the ones you still need:\n{}",
        quoted.join("\n")
    ))
}

/// **What holds box `b` back from an unattended restart**, or `None` when it is truly idle
/// (`fleet::idle::truly_held`). The turn first, so the owner's requests and the process table are
/// read only for a box at rest. The one reading both [`restart_onto_rollouts`] and the cockpit's
/// view ([`waiting`]) make, so what the pane says holds a box is what holds it.
pub fn held_back(b: &BoxNow, fleet: &impl Boxes) -> Option<super::idle::Held> {
    use super::idle::{truly_held, unattended_held};
    match unattended_held(b.exact.as_ref(), &b.state) {
        None => truly_held(
            b.exact.as_ref(),
            &b.state,
            fleet.waits_on_owner(&b.name),
            fleet.others(&b.name),
        ),
        held => held,
    }
}

/// **The restart rule** (the owner's decisions 2 and A9): a running box that is behind on a
/// rolled-out version is restarted onto it when, and only when, it is truly idle
/// (`fleet::idle::truly`): its turn ended by its engine's own facts with no question open and no
/// subagent running, nothing it asked of the owner waits, and no process runs in it but its
/// agent's. All of it is read at the moment of the restart as well as before.
///
/// A box that asked ([`restart_requested`]) is restarted at its first idle reading; one that did
/// not, after [`IDLE_GRACE`] of continuous idleness. A box that is working, waiting on a person,
/// waiting on an answer from the owner, running something of its own, or whose state, facts,
/// requests or processes skein cannot read is never restarted, and its idle stretch starts again.
///
/// **What the engine holds in the background does not hold a restart back, and is not lost**
/// (the owner, 2026-12-02): the shells and monitors the agent started through its engine are
/// read just before the restart, which ends them, and the restarted box is left a note naming
/// them ([`restarted_note`]). With none, nothing is sent to it.
///
/// `fleet` is the board and the box ([`Boxes`]). The owner's requests and the processes are read
/// for a box only once it is behind and its turn is idle. Returns what it did, for the server's
/// log.
pub fn restart_onto_rollouts(
    boxes: &[BoxNow],
    now: std::time::Instant,
    memory: &IdleMemory,
    fleet: &impl Boxes,
) -> Vec<String> {
    let is_idle = |b: &BoxNow| held_back(b, fleet).is_none();
    let mut said = Vec::new();
    // Read as empty, such a record makes every box look behind, and its start refuses it.
    if let Err(why) = crate::state::versions::read(&crate::config::skein_home()) {
        if !memory.1.swap(true, std::sync::atomic::Ordering::Relaxed) {
            said.push(format!(
                "no box is restarted onto a rolled-out version until this can be read: {why}"
            ));
        }
        return said;
    }
    memory.1.store(false, std::sync::atomic::Ordering::Relaxed);
    let mut since = memory.0.lock().unwrap_or_else(|e| e.into_inner());
    since.retain(|n, _| boxes.iter().any(|b| &b.name == n));
    for b in boxes {
        use crate::state::versions::{reconcile, Running, Step};
        let behind = fleet
            .stale_of(&b.name)
            .into_iter()
            .any(|k| VERSION_KEYS.contains(&k));
        // Idleness and the box's own ask are read only for a box that is behind, as before.
        let idle = behind && is_idle(b);
        let idle_for = match idle {
            true => now.saturating_duration_since(*since.entry(b.name.clone()).or_insert(now)),
            false => std::time::Duration::ZERO,
        };
        let asked = idle && restart_requested(&b.name);
        match reconcile(
            &Running {
                behind,
                idle,
                asked,
                idle_for,
            },
            IDLE_GRACE,
        ) {
            Step::Forget => {
                since.remove(&b.name);
                continue;
            }
            Step::Wait => continue,
            Step::Restart => {}
        }
        // Read again at the moment of the restart: the reading above is up to a minute old, and a
        // box that started working since is exactly the one this must not cut off.
        if !is_idle(&fleet.now(&b.name)) {
            since.remove(&b.name);
            continue;
        }
        since.remove(&b.name);
        // Before the restart: the new session's signal starts with none.
        let watchers = fleet.watchers(&b.name);
        match fleet.restart(&b.name) {
            Ok(not_reopened) => {
                if let Some(n) = Name::new(&b.name) {
                    super::self_asks::restarted(&n);
                }
                said.push(format!(
                    "restarted {} onto the rolled-out versions, {}",
                    b.name,
                    if asked {
                        "as it asked"
                    } else {
                        "after it was idle"
                    }
                ));
                said.extend(not_reopened.map(|why| format!("{}: {why}", b.name)));
                if let Some(note) = restarted_note(&watchers) {
                    match fleet.tell(&b.name, &note) {
                        Ok(()) => said.push(format!(
                            "told {} what it ran in the background before the restart: {}",
                            b.name,
                            watchers.join("; ")
                        )),
                        Err(e) => said.push(format!(
                            "could not tell {} what it ran in the background before the \
                             restart ({e}): {}",
                            b.name,
                            watchers.join("; ")
                        )),
                    }
                }
            }
            // The log is then the only record of what it ran: nothing is told to a box that was not
            // restarted.
            Err(e) => said.push(match watchers.is_empty() {
                true => format!("could not restart {} onto the rollout: {e}", b.name),
                false => format!(
                    "could not restart {} onto the rollout: {e} (in the background it ran: {})",
                    b.name,
                    watchers.join("; ")
                ),
            }),
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// **Only a CLI and a plain version, or a pinned toolchain and a triple, is an entry.**
    ///
    /// What would make it fail: `version_is_nameable` accepting a pre-release, a leading zero or a
    /// fourth part; `cli_entry_parts` accepting a runtime skein does not manage;
    /// `toolchain_is_nameable` accepting a moving channel (`stable-…`) or a path.
    #[test]
    fn only_a_known_cli_and_a_plain_version_or_a_pinned_toolchain_is_an_entry() {
        for good in ["claude@2.1.314", "claude@0.0.1"] {
            assert!(cli_entry_is_nameable(good), "{good}");
        }
        for bad in [
            "claude",
            "claude@",
            "claude@2.1",
            "claude@2.1.314.1",
            "claude@02.1.3",
            concat!("claude@2.1.3-", "beta"),
            "gemini@1.0.0",
            "claude@2.1.3/..",
            "../claude@2.1.3",
            "claude@latest",
        ] {
            assert!(!cli_entry_is_nameable(bad), "{bad:?}");
        }
        for good in [
            "1.98.0-aarch64-unknown-linux-gnu",
            "1.97.0-x86_64-unknown-linux-gnu",
            "nightly-2026-08-01-x86_64-unknown-linux-gnu",
            "beta-2026-08-01-aarch64-unknown-linux-musl",
        ] {
            assert!(toolchain_is_nameable(good), "{good}");
        }
        for bad in [
            "stable-aarch64-unknown-linux-gnu",
            "nightly-aarch64-unknown-linux-gnu",
            "1.98-aarch64-unknown-linux-gnu",
            "1.98.0",
            "1.98.0-../../etc",
            "1.98.0-Aarch64-unknown-linux-gnu",
            "nightly-2026-8-01-x86_64-unknown-linux-gnu",
            "2.0.0-x86_64-unknown-linux-gnu",
        ] {
            assert!(!toolchain_is_nameable(bad), "{bad:?}");
        }
    }

    /// **A moved CLI is `agent-cli`, a moved default or repo toolchain is `rust-toolchain`, and
    /// nothing moved is nothing.**
    ///
    /// What would make it fail: `stale_keys` comparing only keys present on one side (a component
    /// rolled out for the first time would not show), or forgetting `rust-repo`.
    #[test]
    fn a_moved_version_is_named_by_its_own_key() {
        let m = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let born = m(&[("claude", "claude@1.0.0"), ("rust", "1.97.0-x")]);
        assert!(stale_keys(&born, &born).is_empty());
        assert_eq!(
            stale_keys(
                &born,
                &m(&[("claude", "claude@1.0.1"), ("rust", "1.97.0-x")])
            ),
            ["agent-cli"]
        );
        assert_eq!(
            stale_keys(
                &born,
                &m(&[("claude", "claude@1.0.1"), ("rust", "1.97.0-x")])
            ),
            ["agent-cli"]
        );
        assert_eq!(
            stale_keys(
                &born,
                &m(&[
                    ("claude", "claude@1.0.0"),
                    ("rust", "1.97.0-x"),
                    ("rust-repo", "1.96.0-x")
                ])
            ),
            ["rust-toolchain"]
        );
    }

    /// **A repo's toolchain file is read as data, and only a pinned channel is used.**
    ///
    /// What would make it fail: following a link at the file's name; taking `channel` from another
    /// table; accepting `stable` (then the default never applies); dropping the size bound.
    #[test]
    fn a_repos_toolchain_file_names_its_toolchain_and_nothing_else_does() {
        let dir = tempdir();
        let t = host_triple();
        let tree = |files: &[(&str, &str)]| {
            let d = dir.join(format!("t{}", rand_suffix()));
            std::fs::create_dir_all(&d).unwrap();
            for (f, body) in files {
                std::fs::write(d.join(f), body).unwrap();
            }
            d
        };
        let toml = tree(&[(
            "rust-toolchain.toml",
            "[other]\nchannel = \"1.1.1\"\n[toolchain]\n# pinned\nchannel = \"1.97.0\" # here\ncomponents = [\"clippy\"]\n",
        )]);
        assert_eq!(repo_toolchain(&toml), Some(format!("1.97.0-{t}")));
        let legacy = tree(&[("rust-toolchain", "nightly-2026-08-01\n")]);
        assert_eq!(
            repo_toolchain(&legacy),
            Some(format!("nightly-2026-08-01-{t}"))
        );
        let full = tree(&[(
            "rust-toolchain.toml",
            &format!("[toolchain]\nchannel = \"1.97.0-{t}\"\n"),
        )]);
        assert_eq!(repo_toolchain(&full), Some(format!("1.97.0-{t}")));
        for moving in ["stable", "nightly", "1.80", "1.97.0; rm -rf /"] {
            let d = tree(&[(
                "rust-toolchain.toml",
                &format!("[toolchain]\nchannel = \"{moving}\"\n"),
            )]);
            assert_eq!(repo_toolchain(&d), None, "{moving}");
        }
        let big = tree(&[(
            "rust-toolchain.toml",
            &format!("[toolchain]\nchannel = \"1.97.0\"\n{}", "#".repeat(5000)),
        )]);
        assert_eq!(repo_toolchain(&big), None);
        let linked = tree(&[]);
        std::os::unix::fs::symlink(
            toml.join("rust-toolchain.toml"),
            linked.join("rust-toolchain.toml"),
        )
        .unwrap();
        assert_eq!(repo_toolchain(&linked), None, "a link was followed");
        assert_eq!(repo_toolchain(&tree(&[])), None);
    }

    /// A tree holding one `rust-toolchain.toml` with `body`.
    fn toml_tree(dir: &Path, body: &str) -> PathBuf {
        let d = dir.join(format!("t{}", rand_suffix()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("rust-toolchain.toml"), body).unwrap();
        d
    }

    /// **A toolchain entry is named for everything it holds: the toolchain, then the components and
    /// targets beyond the baseline, in one spelling per set** (SKEIN-1415).
    ///
    /// What would make it fail: `repo_toolchain` reading only the channel (synapse's file names
    /// `1.98.1-<triple>` and the box gets no wasm32); `toolchain_entry` not sorting or not dropping
    /// repeats (the two spellings of one set are two entries); not dropping the baseline or the host
    /// target (a file naming only clippy and rustfmt is no longer the plain entry a default is);
    /// `toml_value` not joining a multi-line array.
    #[test]
    fn a_toolchain_entry_is_named_for_everything_it_holds() {
        let dir = tempdir();
        let t = host_triple();
        let synapse = toml_tree(
            &dir,
            "[toolchain]\nchannel = \"1.98.1\"\ncomponents = [\"clippy\", \"rustfmt\"]\ntargets = [\"wasm32-unknown-unknown\"]\n",
        );
        assert_eq!(
            repo_toolchain(&synapse),
            Some(format!("1.98.1-{t}@wasm32-unknown-unknown"))
        );
        let other_target = toml_tree(
            &dir,
            "[toolchain]\nchannel = \"1.98.1\"\ntargets = [\"thumbv8m.main-none-eabi\"]\n",
        );
        assert_eq!(
            repo_toolchain(&other_target),
            Some(format!("1.98.1-{t}@thumbv8m.main-none-eabi"))
        );
        let one = toml_tree(
            &dir,
            &format!(
                "[toolchain]\nchannel = \"1.98.1\"\ncomponents = [\n  \"rust-src\", # for the analyzer\n  'llvm-tools',\n  \"clippy\",\n]\ntargets = [\"wasm32-unknown-unknown\", \"{t}\", \"x86_64-unknown-linux-musl\"]\n"
            ),
        );
        let same = toml_tree(
            &dir,
            "[toolchain]\nchannel = \"1.98.1\"\ntargets = [\"x86_64-unknown-linux-musl\", \"wasm32-unknown-unknown\", \"wasm32-unknown-unknown\"]\ncomponents = [\"llvm-tools\", \"rust-src\", \"llvm-tools\"]\n",
        );
        let named = format!(
            "1.98.1-{t}+llvm-tools+rust-src@wasm32-unknown-unknown@x86_64-unknown-linux-musl"
        );
        assert_eq!(repo_toolchain(&one), Some(named.clone()));
        assert_eq!(repo_toolchain(&same), Some(named.clone()));
        let parts = toolchain_entry_parts(&named).expect("the name reads back");
        assert_eq!(parts.toolchain, format!("1.98.1-{t}"));
        assert_eq!(parts.components, ["llvm-tools", "rust-src"]);
        assert_eq!(
            parts.targets,
            ["wasm32-unknown-unknown", "x86_64-unknown-linux-musl"]
        );
        let baseline = toml_tree(
            &dir,
            &format!("[toolchain]\nchannel = \"1.98.1\"\ncomponents = [\"clippy\", \"rustfmt\", \"rust-std\"]\ntargets = [\"{t}\"]\n"),
        );
        assert_eq!(repo_toolchain(&baseline), Some(format!("1.98.1-{t}")));
    }

    /// **A toolchain file with one name that is not the shape of one pins nothing, and no entry
    /// name but the canonical one is an entry.** The file is in the box's tree, so every name in it
    /// is the box's say.
    ///
    /// What would make it fail: `target_is_nameable` or `component_is_nameable` letting a path, a
    /// space, a shell word, a capital or `..` through; `toml_list` skipping an item it cannot read
    /// instead of refusing the file; dropping `MAX_EXTRAS`; `toolchain_entry_parts` accepting an
    /// unsorted list, a baseline component, the host target or an empty list (two names for one
    /// set, or a name the launcher would bind at a path skein never fetched).
    #[test]
    fn a_hostile_toolchain_file_pins_nothing() {
        let dir = tempdir();
        let t = host_triple();
        for targets in [
            "[\"../../etc\"]",
            "[\"wasm32/unknown-unknown\"]",
            "[\"wasm32-unknown..-unknown\"]",
            "[\"wasm32-unknown-unknown; rm -rf ~\"]",
            "[\"$(id)-unknown-unknown\"]",
            "[\"WASM32-unknown-unknown\"]",
            "[\"wasm32 unknown unknown\"]",
            "[\"wasm32\"]",
            "[\"wasm32-unknown-unknown\", 7]",
            "[\"wasm32-unknown-unknown\"",
            "\"wasm32-unknown-unknown\"",
            "[\"a+b-c-d\"]",
            "[\"a@b-c-d\"]",
            "[\"t0-a-b\", \"t1-a-b\", \"t2-a-b\", \"t3-a-b\", \"t4-a-b\", \"t5-a-b\", \"t6-a-b\", \"t7-a-b\", \"t8-a-b\"]",
        ] {
            let d = toml_tree(
                &dir,
                &format!("[toolchain]\nchannel = \"1.98.1\"\ntargets = {targets}\n"),
            );
            assert_eq!(repo_toolchain(&d), None, "targets = {targets}");
        }
        for components in [
            "[\"clippy;id\"]",
            "[\"rust src\"]",
            "[\"Rust-src\"]",
            "[\"-src\"]",
            "[\"rust--src\"]",
            "[\"../x\"]",
            "[\"a+b\"]",
        ] {
            let d = toml_tree(
                &dir,
                &format!("[toolchain]\nchannel = \"1.98.1\"\ncomponents = {components}\n"),
            );
            assert_eq!(repo_toolchain(&d), None, "components = {components}");
        }
        let base = format!("1.98.1-{t}");
        for bad in [
            format!("{base}@x86_64-unknown-linux-musl@wasm32-unknown-unknown"),
            format!("{base}@wasm32-unknown-unknown@wasm32-unknown-unknown"),
            format!("{base}+rust-src+llvm-tools"),
            format!("{base}+clippy"),
            format!("{base}@{t}"),
            format!("{base}@"),
            format!("{base}+"),
            format!("{base}+@wasm32-unknown-unknown"),
            format!("{base}@wasm32-unknown-unknown/.."),
            format!("{base}@..-a"),
            format!("stable-{t}@wasm32-unknown-unknown"),
            // Each target the right shape, the whole past the 240 bytes a name may be.
            format!(
                "{base}{}",
                (0..4)
                    .map(|i| format!("@t{i}-{}", "a".repeat(55)))
                    .collect::<String>()
            ),
        ] {
            assert!(!toolchain_is_nameable(&bad), "{bad:?}");
            assert!(toolchain_fill(&bad).is_err(), "{bad:?} was filled");
        }
    }

    /// **The fill installs the entry's toolchain with clippy, rustfmt and every component and
    /// target its name lists, and names the result for the entry.**
    ///
    /// What would make it fail: `toolchain_fill` dropping `--target` or the entry's components (the
    /// wasm32 entry is filled without wasm32, the bug SKEIN-1415 was filed for); not moving rustup's
    /// directory to the entry's name (the staged name is the toolchain's, and `fill_entry` refuses
    /// it as "staged … and not …"); passing a name inside the shell script rather than after it.
    #[test]
    fn the_fill_installs_what_the_entry_is_named_for() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let t = host_triple();
        let script = r#"set -e; r=$1; e=$2; t=$3; shift 3; "$r" toolchain install "$t" "$@"; mv -- "/stage/rh/toolchains/$t" "/stage/out/$e""#;
        let entry =
            format!("1.98.1-{t}+llvm-tools@wasm32-unknown-unknown@x86_64-unknown-linux-musl");
        let fill = toolchain_fill(&entry).expect("a canonical entry is filled");
        assert_eq!(
            fill.fetch,
            [
                "/bin/sh",
                "-c",
                script,
                "sh",
                "/opt/skein-rustup/rustup",
                entry.as_str(),
                &format!("1.98.1-{t}"),
                "--profile",
                "minimal",
                "--component",
                "clippy,rustfmt,llvm-tools",
                "--target",
                "wasm32-unknown-unknown,x86_64-unknown-linux-musl",
                "--no-self-update",
            ]
        );
        assert_eq!(fill.out, "out");
        let plain = toolchain_fill(&format!("1.98.1-{t}")).expect("a plain entry is filled");
        assert_eq!(
            plain.fetch[5..],
            [
                format!("1.98.1-{t}"),
                format!("1.98.1-{t}"),
                "--profile".into(),
                "minimal".into(),
                "--component".into(),
                "clippy,rustfmt".into(),
                "--no-self-update".into(),
            ]
        );
    }

    /// **A repo's pin is handed to its boxes with no fleet default rolled out, as `rust-repo` when
    /// the depot has it and as `rust-repo-missing` when it does not; and a box told it is missing
    /// is stale once it arrives.**
    ///
    /// What would make it fail: `wanted_with` looking at the repo's file only inside `if let
    /// Some(default)` (the SKEIN-1415 gap: nothing comes back without a default); handing over an
    /// unpublished entry as `rust-repo` (the launcher binds nothing and the record says it did);
    /// `stale_keys` not comparing `rust-repo-missing`.
    #[test]
    fn a_repos_pin_is_handed_over_without_a_fleet_default() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let t = host_triple();
        let tree = toml_tree(
            &dir,
            "[toolchain]\nchannel = \"1.98.1\"\ntargets = [\"wasm32-unknown-unknown\"]\n",
        );
        let entry = format!("1.98.1-{t}@wasm32-unknown-unknown");
        let none = Rollouts::default();
        let missing = wanted_with(&none, &tree);
        assert_eq!(
            missing,
            BTreeMap::from([(RUST_REPO_MISSING.to_string(), entry.clone())])
        );
        publish_fixture(&RUST_TOOLCHAIN, &entry);
        let bound = wanted_with(&none, &tree);
        assert_eq!(
            bound,
            BTreeMap::from([(RUST_REPO.to_string(), entry.clone())])
        );
        assert_eq!(stale_keys(&missing, &bound), ["rust-toolchain"]);
        // The same toolchain without wasm32 as the default is another entry, so the repo's is
        // still handed over beside it.
        let plain = format!("1.98.1-{t}");
        publish_fixture(&RUST_TOOLCHAIN, &plain);
        let mut with_default = Rollouts::default();
        with_default.current.insert(
            RUST.into(),
            Rolled {
                entry: plain.clone(),
                ..Default::default()
            },
        );
        assert_eq!(
            wanted_with(&with_default, &tree),
            BTreeMap::from([
                (RUST.to_string(), plain.clone()),
                (RUST_REPO.to_string(), entry.clone()),
            ])
        );
        with_default.current.get_mut(RUST).unwrap().entry = entry.clone();
        assert_eq!(
            wanted_with(&with_default, &tree),
            BTreeMap::from([(RUST.to_string(), entry.clone())])
        );
    }

    fn rand_suffix() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::SeqCst)
    }

    fn publish_fixture(kind: &Kind, entry: &str) {
        let out = tempdir().join("out");
        std::fs::create_dir_all(out.join(entry).join("bin")).unwrap();
        std::fs::write(out.join(entry).join("bin/x"), "x").unwrap();
        // A CLI entry laid out as npm lays one out, so a box can be given it (`cli_is_bindable`).
        if let Some((cli, _)) = cli_entry_parts(entry).filter(|_| kind.name == AGENT_CLI.name) {
            let package = out.join(entry).join("lib/node_modules").join(cli.package);
            std::fs::create_dir_all(package.join("bin")).unwrap();
            std::fs::write(package.join("bin/cli.exe"), "x").unwrap();
            std::os::unix::fs::symlink(
                format!("../lib/node_modules/{}/bin/cli.exe", cli.package),
                out.join(entry).join("bin").join(cli.command),
            )
            .unwrap();
        }
        let staged = depot::verify(&out, kind).unwrap();
        depot::publish(&out, &depot::kind_dir(kind), &staged).unwrap();
    }

    /// A CLI entry in the store with a `bin/` but no command linked into its package: published,
    /// and nothing a box can be given ([`cli_is_bindable`]).
    fn publish_unbindable(entry: &str) {
        let out = tempdir().join("out");
        std::fs::create_dir_all(out.join(entry).join("bin")).unwrap();
        std::fs::write(out.join(entry).join("bin/x"), "x").unwrap();
        let staged = depot::verify(&out, &AGENT_CLI).unwrap();
        depot::publish(&out, &depot::kind_dir(&AGENT_CLI), &staged).unwrap();
        assert!(depot::is_published(&AGENT_CLI, entry));
    }

    /// A record that passed against what a test would use now: the pinned TypeScript and this
    /// build's plugin.
    fn passing() -> Tested {
        Tested {
            ok: true,
            typescript: Some(typescript_entry()),
            plugin: Some(plugin_build()),
            ..Default::default()
        }
    }

    /// A scratch fleet root and skein home under `dir`, for the let-go tests.
    fn let_go_fleet(dir: &Path) -> crate::testutil::EnvPins {
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        pins
    }

    /// **Only a Claude Code version nothing names is let go** (SKEIN-1656): a version a stopped
    /// box still records, the current one, the one before it, the floor and npm's newest all stay,
    /// and what goes is gone from the depot and from the record of tests.
    ///
    /// What would make it fail: [`kept`] not reading the placement records (the stopped box's
    /// version goes), or not keeping `previous` (the rollback goes); [`unneeded_claude`] not
    /// keeping what the watch fetches (the floor and npm's newest go, to be fetched again next
    /// pass); [`let_go_of_unneeded`] not removing what it chose, or keeping a removed entry's
    /// test record.
    #[test]
    fn only_a_version_nothing_names_is_let_go() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let (a, b, c) = version_order(pinned("claude").unwrap()).unwrap();
        let v = |n: u32| format!("claude@{a}.{b}.{}", c + n);
        let stopped_pins = "claude@1.0.0".to_string();
        let gone = ["claude@1.0.1".to_string(), v(3)];
        let stays = [stopped_pins.clone(), v(0), v(1), v(2), v(4)];
        for e in gone.iter().chain(&stays) {
            publish_fixture(&AGENT_CLI, e);
        }
        update_rollouts(|r| {
            r.current.insert(
                "claude".into(),
                Rolled {
                    entry: v(2),
                    previous: Some(v(1)),
                    at: 0,
                },
            );
            r.upstream
                .insert("claude".into(), v(4).trim_start_matches("claude@").into());
            for e in gone.iter().chain(&stays) {
                r.tested.insert(e.clone(), passing());
            }
            Ok(())
        })
        .unwrap();
        // A box that is not running: its record is all that says it will start on this version.
        crate::place::record_place(
            "stopped-main",
            &crate::place::PlaceRecord {
                versions: Some(BTreeMap::from([("claude".into(), stopped_pins.clone())])),
                ..Default::default()
            },
        )
        .unwrap();

        let chosen: BTreeSet<String> = unneeded_claude().unwrap().into_iter().collect();
        assert_eq!(chosen, gone.iter().cloned().collect::<BTreeSet<_>>());

        let said = let_go_of_unneeded().expect("something was removed");
        assert!(said.contains(&gone[0]) && said.contains(&gone[1]), "{said}");
        for e in &gone {
            assert!(!depot::is_published(&AGENT_CLI, e), "{e} is still there");
        }
        for e in &stays {
            assert!(depot::is_published(&AGENT_CLI, e), "{e} was removed");
        }
        let tested = rollouts().tested;
        assert!(gone.iter().all(|e| !tested.contains_key(e)), "{tested:?}");
        assert!(stays.iter().all(|e| tested.contains_key(e)), "{tested:?}");
        assert_eq!(let_go_of_unneeded(), None, "a second pass found more");
    }

    /// **Nothing is let go when skein cannot say what is in use** (SKEIN-1656): no Claude Code
    /// rolled out yet, a record of rollouts that does not parse, or a placement record that does
    /// not.
    ///
    /// What would make it fail: [`claude_keep`] going ahead with no current rollout (every entry
    /// no box records would go), reading a broken record of rollouts as empty (the current and
    /// the rollback would go), or [`kept`] passing over a placement record it cannot read (the
    /// versions that box uses would go).
    #[test]
    fn nothing_is_let_go_when_skein_cannot_say_what_is_in_use() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let old = "claude@1.0.1".to_string();
        publish_fixture(&AGENT_CLI, &old);
        assert_eq!(unneeded_claude().unwrap(), Vec::<String>::new());
        assert_eq!(let_go_of_unneeded(), None);

        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(
            crate::state::home::versions(&crate::config::skein_home()),
            "{ not json",
        )
        .unwrap();
        let why = unneeded_claude().expect_err("a broken record read as empty");
        assert!(why.contains("record of rollouts"), "{why}");
        let said = let_go_of_unneeded().expect("it says why it kept everything");
        assert!(said.starts_with("kept every"), "{said}");
        assert!(depot::is_published(&AGENT_CLI, &old));

        std::fs::remove_file(crate::state::home::versions(&crate::config::skein_home())).unwrap();
        update_rollouts(|r| {
            r.current.insert(
                "claude".into(),
                Rolled {
                    entry: format!("claude@{}", pinned("claude").unwrap()),
                    previous: None,
                    at: 0,
                },
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(unneeded_claude().unwrap(), vec![old.clone()]);
        let places = dir.join("home/places");
        std::fs::create_dir_all(&places).unwrap();
        std::fs::write(places.join("broken-main.json"), "{ not json").unwrap();
        assert!(
            unneeded_claude().is_err(),
            "an unreadable placement was passed over"
        );
        assert!(let_go_of_unneeded().is_some_and(|s| s.starts_with("kept every")));
        assert!(depot::is_published(&AGENT_CLI, &old));
    }

    /// An entry as a skein that still ran its CLI published it, read-only, made by hand: the
    /// depot's own check now refuses its name.
    fn stranded_fixture(entry: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let at = depot::kind_dir(&AGENT_CLI).join(entry);
        std::fs::create_dir_all(at.join("bin")).unwrap();
        std::fs::write(at.join("bin/x"), "x").unwrap();
        for d in [at.join("bin"), at.clone()] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        at
    }

    /// **A version of an agent CLI skein no longer runs is let go unless a box records it**
    /// (SKEIN-1863): `codex@` entries left by SKEIN-1511's removal of the Codex runtime, which
    /// [`depot::published`] passes over. The one no box records goes from the depot and from the
    /// record of tests; the one a stopped box records stays in both; a Claude Code version is not
    /// this arm's to judge; and nothing goes while a placement record cannot be read.
    ///
    /// What would make it fail: [`let_go_of_stranded`] or [`depot::stranded`] not reaching names
    /// [`cli_entry_is_nameable`] refuses (`codex@0.166.0` stays); [`depot::remove_stranded`] not
    /// checking what boxes bind (`codex@0.165.0` goes); the forgetting not checking it either (its
    /// test record goes); or a broken placement record read as no records (`codex@0.164.0` goes).
    #[test]
    fn a_version_of_a_cli_skein_no_longer_runs_is_let_go_unless_a_box_records_it() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let unbound = "codex@0.166.0".to_string();
        let bound = "codex@0.165.0".to_string();
        let never_fetched = "codex@0.100.0".to_string();
        let claude = format!("claude@{}", pinned("claude").unwrap());
        let unbound_at = stranded_fixture(&unbound);
        let bound_at = stranded_fixture(&bound);
        publish_fixture(&AGENT_CLI, &claude);
        update_rollouts(|r| {
            for e in [&unbound, &bound, &never_fetched, &claude] {
                r.tested.insert(e.clone(), passing());
            }
            Ok(())
        })
        .unwrap();
        // Placed before SKEIN-1511, not running: its launcher bound codex, and its record says so.
        crate::place::record_place(
            "stopped-main",
            &crate::place::PlaceRecord {
                versions: Some(BTreeMap::from([("codex".into(), bound.clone())])),
                ..Default::default()
            },
        )
        .unwrap();
        // Both are there, and stranded, before the pass: an absence that was never a presence
        // proves nothing.
        assert_eq!(
            depot::stranded(&AGENT_CLI),
            vec![bound.clone(), unbound.clone()]
        );
        assert!(depot::published(&AGENT_CLI) == vec![claude.clone()]);

        let said = let_go_of_stranded().expect("something was removed");
        assert!(said.contains(&unbound) && !said.contains(&bound), "{said}");
        assert!(!unbound_at.exists(), "{unbound} is still in the depot");
        assert!(
            bound_at.is_dir(),
            "{bound}, which a box records, was removed"
        );
        assert!(
            depot::is_published(&AGENT_CLI, &claude),
            "{claude} was removed"
        );
        let tested = rollouts().tested;
        assert!(!tested.contains_key(&unbound), "{tested:?}");
        assert!(!tested.contains_key(&never_fetched), "{tested:?}");
        assert!(
            tested.contains_key(&bound),
            "a bound entry was forgotten: {tested:?}"
        );
        assert!(tested.contains_key(&claude), "{tested:?}");
        assert_eq!(let_go_of_stranded(), None, "a second pass found more");

        let unreadable = "codex@0.164.0".to_string();
        let unreadable_at = stranded_fixture(&unreadable);
        let places = dir.join("home/places");
        std::fs::write(places.join("broken-main.json"), "{ not json").unwrap();
        let said = let_go_of_stranded().expect("it says why it kept everything");
        assert!(said.starts_with("kept the depot's versions"), "{said}");
        assert!(
            unreadable_at.is_dir(),
            "removed with a placement record unread"
        );
    }

    /// **The record of a CLI skein no longer runs is let go with it** (SKEIN-1867): a failed fill of
    /// `codex@0.166.0` and a `codex` rollout with its rollback, from a `versions.json` written
    /// before SKEIN-1511, with no stranded entry in the depot. Each is gone after one pass; a
    /// failed fill a stopped box records stays, and so do a failed toolchain fill and the `claude`
    /// rollout.
    ///
    /// What would make it fail: the forgetting not reaching [`Rollouts::failed`] (the codex failure
    /// stays) or not checking what boxes bind there (`codex@0.165.0`'s goes); not reaching
    /// [`Rollouts::current`] (the `codex` rollout stays); or the early return of
    /// [`let_go_of_stranded`] reading only the depot and `tested`, so a pass with nothing else
    /// stale does nothing: each half runs alone, a failure first and then a rollout.
    #[test]
    fn the_record_of_a_cli_skein_no_longer_runs_is_let_go_unless_a_box_records_it() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let unbound = "codex@0.166.0";
        let bound = "codex@0.165.0";
        let toolchain = format!("1.80.0-{}", host_triple());
        assert!(toolchain_is_nameable(&toolchain), "{toolchain}");
        let claude = format!("claude@{}", pinned("claude").unwrap());
        crate::place::record_place(
            "stopped-main",
            &crate::place::PlaceRecord {
                versions: Some(BTreeMap::from([("codex".into(), bound.to_string())])),
                ..Default::default()
            },
        )
        .unwrap();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let fixture = serde_json::json!({
            "current": {
                "claude": { "entry": claude, "previous": null, "at": 1 },
            },
            "failed": {
                unbound: "npm said no",
                bound: "npm said no",
                toolchain.as_str(): "rustup said no",
            },
        });
        std::fs::write(crate::state::home::versions(&home), fixture.to_string()).unwrap();
        // The stale keys are there before the pass, read through the real record, and nothing is
        // stranded in the depot or `tested`: only the new arms can find them.
        let before = rollouts();
        assert!(before.failed.contains_key(unbound), "{before:?}");
        assert!(depot::stranded(&AGENT_CLI).is_empty());
        assert!(before.tested.is_empty());

        assert_eq!(let_go_of_stranded(), None, "nothing was in the depot");
        let after = rollouts();
        assert!(
            !after.failed.contains_key(unbound),
            "the failed fill of {unbound} was kept: {:?}",
            after.failed
        );
        assert!(
            after.failed.contains_key(bound),
            "a failed fill a box records was forgotten: {:?}",
            after.failed
        );
        assert!(after.failed.contains_key(&toolchain), "{:?}", after.failed);
        assert!(after.current.contains_key("claude"), "{:?}", after.current);

        // Only the rollout is stale now: the bound failure, kept above, would run the pass by
        // itself every time, so it goes, as it would once that box is placed again.
        update_rollouts(|r| {
            r.failed.remove(bound);
            r.current.insert(
                "codex".into(),
                Rolled {
                    entry: unbound.into(),
                    previous: Some(bound.into()),
                    at: 1,
                },
            );
            Ok(())
        })
        .unwrap();
        assert!(rollouts().current.contains_key("codex"));
        assert_eq!(let_go_of_stranded(), None);
        let after = rollouts();
        assert!(
            !after.current.contains_key("codex"),
            "the codex rollout and its rollback were kept: {:?}",
            after.current
        );
        assert_eq!(
            after.current.get("claude").map(|c| c.entry.as_str()),
            Some(claude.as_str())
        );
        assert!(after.failed.contains_key(&toolchain), "{:?}", after.failed);
    }

    /// The version one patch above the floor.
    fn above_floor() -> String {
        let (a, b, c) = version_order(pinned("claude").unwrap()).unwrap();
        format!("{a}.{b}.{}", c + 1)
    }

    /// **A CLI is rolled out only once it has passed its tests against the skein that runs now,
    /// the version before it is kept as the rollback, and Claude Code never below its floor.**
    ///
    /// What would make it fail: `rollout` skipping the `tested` check (the untested entry rolls out),
    /// accepting a pass against another plugin (`stale` rolls out), not carrying `previous`, not
    /// holding claude to the floor in `src/claude-code.version` (the tested `claude@1.0.0` rolls
    /// out), or holding it to the pin exactly again (the passing version above the floor is
    /// refused).
    #[test]
    fn an_untested_cli_is_not_rolled_out_and_the_last_one_is_kept() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let pin = format!("claude@{}", pinned("claude").expect("claude is pinned"));
        for e in ["claude@1.0.0", pin.as_str()] {
            publish_fixture(&AGENT_CLI, e);
        }
        let why = rollout("claude", &pin).expect_err("untested");
        assert!(why.contains("has not passed its tests"), "{why}");
        let newer = format!("claude@{}", above_floor());
        publish_fixture(&AGENT_CLI, &newer);
        update_rollouts(|r| {
            for e in ["claude@1.0.0", pin.as_str()] {
                r.tested.insert(e.into(), passing());
            }
            r.tested.insert(
                newer.clone(),
                Tested {
                    plugin: Some("another plugin".into()),
                    ..passing()
                },
            );
            Ok(())
        })
        .unwrap();
        let stale = rollout("claude", &newer).expect_err("passed against another plugin");
        assert!(stale.contains("has not passed its tests"), "{stale}");
        // A runtime skein no longer manages cannot be rolled out, whatever the record says of it.
        assert!(rollout("codex", "codex@1.0.0").is_err());
        assert!(
            rollout("codex", "claude@1.0.0").is_err(),
            "a claude entry rolled out as a retired runtime"
        );
        let off_pin = rollout("claude", "claude@1.0.0").expect_err("claude is pinned");
        assert!(off_pin.contains("src/claude-code.version"), "{off_pin}");
        update_rollouts(|r| {
            r.current.insert(
                "claude".into(),
                Rolled {
                    entry: "claude@1.0.0".into(),
                    previous: None,
                    at: 0,
                },
            );
            Ok(())
        })
        .unwrap();
        let rolled = rollout("claude", &pin).expect("the pin rolls out");
        assert_eq!(rolled.previous.as_deref(), Some("claude@1.0.0"));
        let want = wanted_versions(&crate::util::Name::new("web-main").unwrap());
        assert_eq!(want.get("claude"), Some(&pin));
        update_rollouts(|r| {
            r.tested.insert(newer.clone(), passing());
            Ok(())
        })
        .unwrap();
        let rolled =
            rollout("claude", &newer).expect("a passing version above the floor rolls out");
        assert_eq!(rolled.previous.as_deref(), Some(pin.as_str()));
        depot::make_writable(&dir);
    }

    /// **CI checks the mod with the Claude Code and the TypeScript the fleet uses: both sides read
    /// `src/claude-code.version` and `src/typescript.version`, and nothing writes either number a
    /// second time** (SKEIN-1380, SKEIN-1396).
    ///
    /// It reads the workflow's text because that text is what GitHub runs, and nothing here can run
    /// it: a job with a stale number of its own passes, on a version the fleet does not use.
    ///
    /// What would make it fail: the `plugin` job no longer reading a file into its variable, or not
    /// installing what it read; either variable set to a literal, or either number anywhere in the
    /// workflow; a pin file that is not one plain version.
    #[test]
    fn the_ci_pins_are_the_fleets_pins() {
        assert_eq!(
            typescript_entry(),
            format!("typescript@{}", TYPESCRIPT_PIN.trim())
        );
        let ci = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"),
        )
        .expect("the CI workflow");
        let job = ci
            .split("\n  plugin:\n")
            .nth(1)
            .expect("the CI workflow has no `plugin` job");
        let job = job.split("\n\n").next().unwrap_or(job);
        for (file, var, package, pin) in [
            (
                "src/claude-code.version",
                "CLAUDE_CODE_VERSION",
                "@anthropic-ai/claude-code",
                pinned("claude").expect("claude is pinned"),
            ),
            (
                "src/typescript.version",
                "TYPESCRIPT_VERSION",
                "typescript",
                TYPESCRIPT_PIN.trim(),
            ),
        ] {
            assert!(version_is_nameable(pin), "{file} is {pin:?}");
            assert!(
                job.lines().any(|l| l.contains(file)
                    && l.contains(&format!("{var}="))
                    && l.contains("GITHUB_ENV")),
                "the plugin job does not read {var} from {file}:\n{job}"
            );
            assert!(
                job.contains(&format!("{package}@${var}")),
                "the plugin job does not install the {package} it read:\n{job}"
            );
            assert!(
                !ci.contains(&format!("{var}:")) && !ci.contains(pin),
                "the workflow gives {var} a value of its own beside {file}, which says {pin}"
            );
        }
    }

    /// **Only `typescript@` and a plain version is a TypeScript entry.**
    ///
    /// What would make it fail: `TYPESCRIPT` naming its entries with `cli_entry_is_nameable` (the
    /// TypeScript entry is refused and `claude@2.1.314` accepted), or a check that takes any
    /// version (`latest` and a pre-release accepted).
    #[test]
    fn only_typescript_and_a_plain_version_is_a_typescript_entry() {
        let named = TYPESCRIPT.entry_is_nameable;
        assert!(named("typescript@5.9.3"), "typescript@5.9.3");
        assert!(named(&typescript_entry()), "the pin's own entry");
        for bad in [
            "typescript@latest",
            concat!("typescript@5.9.3-", "beta"),
            "typescript@5.9",
            "typescript@",
            "typescript",
            "claude@2.1.314",
            "codex@0.170.0",
            "typescript@5.9.3/..",
        ] {
            assert!(!named(bad), "{bad:?}");
        }
        assert!(typescript_fill("typescript@latest").is_err());
        let fill = typescript_fill("typescript@5.9.3").expect("a TypeScript fill");
        assert!(
            fill.fetch.iter().any(|w| w == "--ignore-scripts")
                && fill.fetch.last().map(String::as_str) == Some("typescript@5.9.3"),
            "{:?}",
            fill.fetch
        );
    }

    /// **The mod's check is given the pinned `tsc`, read-only at `/tsc` and named by `TSC`, and
    /// no other check is.**
    ///
    /// What would make it fail: dropping the `TSC` variable or the `/tsc` bind from the
    /// plugin-check row; giving them to the version check; `check_script` not emitting
    /// a check's binds as `--ro-bind`.
    #[test]
    fn the_mod_check_is_given_the_pinned_tsc() {
        let ts = Path::new("/depot/typescript").join(typescript_entry());
        let claude = cli("claude").unwrap();
        let checks = checks_for(claude, "2.1.314", &ts);
        let plugin = checks
            .iter()
            .find(|c| c.name == "plugin-check")
            .expect("claude's checks have the mod's check");
        assert_eq!(
            plugin.binds,
            [(ts.display().to_string(), "/tsc".to_string())]
        );
        assert!(
            plugin
                .env
                .contains(&("TSC".to_string(), "/tsc/bin/tsc".to_string())),
            "{:?}",
            plugin.env
        );
        let script = check_script("/depot/agent-cli/claude@2.1.314", "/src", plugin);
        assert!(
            script.contains(&format!(
                " --ro-bind {} {} ",
                sh_quote(&ts.display().to_string()),
                sh_quote("/tsc")
            )),
            "{script}"
        );
        let others: Vec<&CliCheck> = checks.iter().filter(|c| c.name != "plugin-check").collect();
        for c in others {
            assert!(
                c.binds.is_empty() && !c.env.iter().any(|(k, _)| k == "TSC"),
                "{c:?}"
            );
            assert!(!check_script("/e", "/src", c).contains("/tsc"), "{c:?}");
        }
    }

    /// **The restart rule: an idle box that is behind is restarted; a working one, one waiting on a
    /// person, one whose state is unknown, or one behind on nothing, is not; and without an ask the
    /// grace must pass first.**
    ///
    /// What would make it fail: dropping the idle check (the working box restarts); dropping the
    /// re-read at the press (`busy-at-press` restarts); restarting without the grace when nothing
    /// was asked (`idle-not-asked` restarts on the first pass); counting a non-version key;
    /// restarting a box whose question waits on the owner (`asks-owner`), whose requests cannot be
    /// read (`owner-unread`), or which asked the owner between the reading and the press
    /// (`asks-at-press`).
    /// **The cockpit's view names Claude Code's floor and says it rolls out by itself; a Rust
    /// toolchain has no floor and is the owner's press** (SKEIN-1655).
    ///
    /// What would make it fail: `view` leaving `automatic` false for claude (the cockpit would
    /// offer its "Roll out" again), setting it for rust (the toolchain's only press disappears),
    /// or naming anything but `src/claude-code.version` as claude's floor.
    #[test]
    fn the_view_names_claudes_floor_and_offers_a_press_only_for_rust() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let seen: Vec<(String, Option<String>, bool)> = view(&Fake::default())
            .into_iter()
            .map(|c| (c.component, c.floor, c.automatic))
            .collect();
        assert_eq!(
            seen,
            vec![
                (
                    "claude".to_string(),
                    Some(CLAUDE_CODE_PIN.trim().to_string()),
                    true
                ),
                (RUST.to_string(), None, false),
            ]
        );
    }

    /// **What the Update pane says new boxes start on is what the store holds, never the rollout
    /// record alone** (SKEIN-1516): a rolled-out entry the store has is `current`, on its row and
    /// in the map a box is started with; one the store does not have is `missing`, no row calls it
    /// current, and no box is handed it.
    ///
    /// What would make it fail: [`view`] copying `Rollouts::current` into
    /// `ComponentView::current` or an entry's `current` flag without asking the store (the pane
    /// says "New boxes start on" an entry no start hands over), or [`wanted_versions`] and the view
    /// answering from different readings.
    #[test]
    fn a_rollout_the_store_does_not_hold_is_shown_missing_not_current() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let floor = pinned("claude").unwrap().to_string();
        let held = format!("claude@{floor}");
        let (a, b, c) = version_order(&floor).unwrap();
        let gone = format!("claude@{a}.{b}.{}", c + 1);
        publish_fixture(&AGENT_CLI, &held);
        let roll = |entry: &str| {
            update_rollouts(|r| {
                r.current.insert(
                    "claude".into(),
                    Rolled {
                        entry: entry.to_string(),
                        ..Default::default()
                    },
                );
                Ok(())
            })
            .unwrap()
        };
        let claude = || {
            view(&Fake::default())
                .into_iter()
                .find(|v| v.component == "claude")
                .unwrap()
        };
        let tree = dir.join("no-tree");
        roll(&held);
        let shown = claude();
        assert_eq!(
            (
                shown.status,
                shown.current.as_deref(),
                shown.missing.as_deref()
            ),
            ("current", Some(held.as_str()), None)
        );
        assert!(shown.entries.iter().any(|e| e.name == held && e.current));
        assert_eq!(wanted_with(&rollouts(), &tree).get("claude"), Some(&held));

        roll(&gone);
        let shown = claude();
        assert_eq!(
            (
                shown.status,
                shown.current.as_deref(),
                shown.missing.as_deref()
            ),
            ("missing", None, Some(gone.as_str())),
            "the record names {gone}, which the store does not hold"
        );
        assert!(
            shown.entries.iter().all(|e| !e.current),
            "{:?}",
            shown.entries
        );
        assert_eq!(wanted_with(&rollouts(), &tree).get("claude"), None);
    }

    /// **A rollout the store holds but no box could run is rolled back at the next start, and the
    /// pane and the start then name the same entry** (SKEIN-1967).
    ///
    /// The floor is published as npm lays it out and passes; a newer entry passes too but is
    /// published with no command linked into its package, and is the rollout. Before the start the
    /// pane says it is missing and no start would hand it over; after it, both say the floor.
    ///
    /// What would make it fail: [`roll_forward`] choosing among every published entry rather than
    /// the bindable ones (the broken entry stays the candidate, nothing moves, and the start fails:
    /// `rolled back`); [`rolled_out_claude`] reading the record and the store's `is_published` alone
    /// again (the start hands over the broken entry while the pane says missing: `agree`).
    #[test]
    fn a_rollout_no_box_can_run_is_rolled_back_at_the_next_start() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let floor = format!("claude@{}", pinned("claude").unwrap());
        let broken = format!("claude@{}", above_floor());
        publish_fixture(&AGENT_CLI, &floor);
        publish_fixture(&TYPESCRIPT, &typescript_entry());
        publish_unbindable(&broken);
        update_rollouts(|r| {
            for e in [&floor, &broken] {
                r.tested.insert(e.to_string(), passing());
            }
            r.current.insert(
                "claude".into(),
                Rolled {
                    entry: broken.clone(),
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
        let claude = || {
            let v = view(&Fake::default())
                .into_iter()
                .find(|v| v.component == "claude")
                .unwrap();
            (v.status, v.current, v.missing)
        };
        assert_eq!(
            claude(),
            ("missing", None, Some(broken.clone())),
            "the pane before the start"
        );
        assert_eq!(
            rolled_out_claude(),
            None,
            "agree: a start hands over {broken}"
        );

        let got = ensure_claude("no-sandbox", &|_| {})
            .unwrap_or_else(|why| panic!("rolled back: the start found no Claude Code: {why}"));
        assert_eq!(got, floor, "rolled back: {:?}", rollouts().current);
        assert_eq!(
            claude(),
            ("current", Some(floor.clone()), None),
            "agree: the pane after the start"
        );
        assert_eq!(
            wanted_with(&rollouts(), &dir.join("no-tree")).get("claude"),
            Some(&floor)
        );
        assert_eq!(
            rollouts().current["claude"].previous.as_deref(),
            Some(broken.as_str())
        );
        depot::make_writable(&dir);
    }

    /// **A test that never had its answer is not a failed one** (SKEIN-2165), and a start tests a floor
    /// that failed again, so "starting the box again tries again" is true.
    ///
    /// A stand-in for each check ends as a killed one does, then as a failed one, then answers.
    ///
    /// What would make it fail: [`test_cli`] recording a check that was ended (`ended`: the record is
    /// there), or [`ensure_claude`] believing the failed record (`again`: the last start is refused).
    #[test]
    fn a_test_that_was_cut_off_or_failed_is_made_again_by_the_next_start() {
        let _g = env_lock();
        let dir = tempdir();
        let check = dir.join("check").display().to_string();
        let floor = format!("claude@{}", pinned("claude").unwrap());
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let ran = check.clone();
        let _seam = crate::place::seam::install(Box::new(move |_| Some(vec![ran.clone()])));
        publish_fixture(&AGENT_CLI, &floor);
        publish_fixture(&TYPESCRIPT, &typescript_entry());
        // The plugin this build gives its boxes, in the checkout as an update leaves it.
        let source = dir.join("fleet/.skein/src/src");
        std::fs::create_dir_all(&source).unwrap();
        let ours = concat!(env!("CARGO_MANIFEST_DIR"), "/src/plugin");
        std::os::unix::fs::symlink(ours, source.join("plugin")).unwrap();
        let start = |body: &str| {
            crate::testutil::write_executable(&check, format!("#!/bin/sh\n{body}\n"));
            ensure_claude(&crate::place::fleet_sandbox(), &|_| {})
        };
        let cut = start("exit 137").unwrap_err();
        assert!(cut.contains("was ended before it had an answer"), "{cut}");
        assert!(!rollouts().tested.contains_key(&floor), "ended");
        let failed = start("echo no; exit 1").unwrap_err();
        assert!(failed.contains("failed its tests"), "{failed}");
        let version = pinned("claude").unwrap();
        assert_eq!(start(&format!("echo {version}")), Ok(floor), "again");
        depot::make_writable(&dir);
    }

    /// **A floor no box can be given, with nothing else passing, is said as that, with the steps
    /// that clear it, not as a fetch still under way** (SKEIN-1968).
    ///
    /// The floor is published with no command linked into its package and has passed; nothing else
    /// is in the store. The start finds nothing it can hand over and fetches nothing, since the
    /// floor is there.
    ///
    /// What would make it fail: [`ensure_claude`] answering with [`no_claude_yet`] whatever the
    /// floor's shape (`truthful`: it says skein fetches and tests the floor, and that nothing was
    /// fetched or tested); [`floor_unbindable`] offering the removal of a floor [`clean`] would
    /// refuse (`kept`: once the floor is the rollout, the removal is not offered).
    #[test]
    fn a_floor_no_box_can_be_given_is_said_as_that_with_what_clears_it() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let floor = format!("claude@{}", pinned("claude").unwrap());
        publish_unbindable(&floor);
        publish_fixture(&TYPESCRIPT, &typescript_entry());
        update_rollouts(|r| {
            r.tested.insert(floor.clone(), passing());
            Ok(())
        })
        .unwrap();

        let why = ensure_claude("no-sandbox", &|_| {}).expect_err("no box can be given the floor");
        for said in [
            format!("{floor} is in the fleet's store"),
            "no box can be given it".to_string(),
            "The version watch fetches npm's newest".to_string(),
            format!("remove {floor} under Settings → Update"),
        ] {
            assert!(why.contains(&said), "truthful: {said:?} is not in {why:?}");
        }
        assert!(
            !why.contains("nothing was fetched or tested"),
            "truthful: {why}"
        );

        // Rolled out before it could no longer be given: `clean` keeps the rollout, so the start
        // does not offer to remove it.
        update_rollouts(|r| {
            r.current.insert(
                "claude".into(),
                Rolled {
                    entry: floor.clone(),
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
        assert!(clean(AGENT_CLI.name, std::slice::from_ref(&floor)).is_err());
        let why = ensure_claude("no-sandbox", &|_| {}).expect_err("still none");
        assert!(why.contains("no box can be given it"), "{why}");
        assert!(
            !why.contains("under Settings → Update and start"),
            "kept: the start offered to remove the rollout, which clean refuses: {why}"
        );
        depot::make_writable(&dir);
    }

    /// **The newest Claude Code at or above the floor that passes now is the one every box should
    /// be on; what is fetched and tested is the floor and anything newer, never older.**
    ///
    /// What would make it fail: `candidate` taking a failing entry (`failing`), one that passed
    /// against another plugin or TypeScript (`old-plugin`, `old-ts`), one below the floor that
    /// passed (`below`), or the lowest rather than the newest; `fetched_versions` dropping npm's
    /// newest or fetching a release below the floor; `needs_test` not retesting a pass against an
    /// old plugin, or testing an entry below the floor.
    #[test]
    fn the_newest_version_that_passes_now_is_the_candidate_and_the_pin_is_the_floor() {
        let floor = pinned("claude").unwrap().to_string();
        let (a, b, c) = version_order(&floor).unwrap();
        let v = |n: u32| format!("claude@{a}.{b}.{}", c + n);
        let below = format!("claude@{a}.{b}.{}", c.saturating_sub(1));
        assert_ne!(
            below,
            v(0),
            "the floor's patch is 0; this test needs one below it"
        );
        let mut tested = BTreeMap::new();
        tested.insert(below.clone(), passing());
        tested.insert(v(0), passing());
        tested.insert(v(1), passing());
        tested.insert(
            v(2),
            Tested {
                ok: false,
                ..passing()
            },
        );
        tested.insert(
            v(3),
            Tested {
                plugin: Some("old-plugin".into()),
                ..passing()
            },
        );
        tested.insert(
            v(4),
            Tested {
                typescript: Some("typescript@0.0.1".into()),
                ..passing()
            },
        );
        let published: Vec<String> = [below.clone(), v(0), v(1), v(2), v(3), v(4), v(5)].into();
        assert_eq!(candidate(&tested, &published), Some(v(1)));
        // With nothing passing at or above the floor, nothing is chosen.
        assert_eq!(candidate(&tested, &[below.clone(), v(2)]), None);

        assert!(
            needs_test(&tested, &v(3)),
            "a pass against an old plugin was kept"
        );
        assert!(
            needs_test(&tested, &v(4)),
            "a pass against an old TypeScript was kept"
        );
        assert!(
            needs_test(&tested, &v(5)),
            "an untested entry was not tested"
        );
        assert!(!needs_test(&tested, &v(1)), "a pass now was tested again");
        assert!(
            !needs_test(&BTreeMap::new(), &below),
            "an entry below the floor was tested"
        );

        let newest =
            |n: u32| BTreeMap::from([("claude".to_string(), format!("{a}.{b}.{}", c + n))]);
        assert_eq!(
            fetched_versions(&newest(2)),
            BTreeSet::from([v(0), v(2)]),
            "the floor and npm's newest"
        );
        assert_eq!(fetched_versions(&BTreeMap::new()), BTreeSet::from([v(0)]));
        let older = BTreeMap::from([("claude".to_string(), below[7..].to_string())]);
        assert_eq!(
            fetched_versions(&older),
            BTreeSet::from([v(0)]),
            "a release below the floor was fetched"
        );
    }

    /// The board and the boxes of [`only_an_idle_box_behind_on_a_version_is_restarted`], by box
    /// name. A name ending `-at-press` reads at rest the first time it is asked in a pass and
    /// not the second, which is the reading at the moment of the restart.
    #[derive(Default)]
    struct Fake {
        owner_reads: std::cell::Cell<u32>,
        process_reads: std::cell::Cell<u32>,
        restarted: std::cell::RefCell<Vec<String>>,
        told: std::cell::RefCell<Vec<(String, String)>>,
    }

    const AT_REST: Option<super::super::idle::ExactTurn> = Some(super::super::idle::ExactTurn {
        turn_complete: true,
        open_asks: 0,
        running_subagents: 0,
    });

    impl Boxes for Fake {
        fn stale_of(&self, n: &str) -> Vec<&'static str> {
            match n {
                "launcher-only" => vec!["launcher"],
                _ => vec!["agent-cli"],
            }
        }
        fn now(&self, n: &str) -> BoxNow {
            BoxNow {
                name: n.into(),
                state: match n {
                    "busy-at-press" | "working" => "working",
                    "compacting" => "compacting",
                    "needs-person" => "needs-input",
                    "unknown" => "",
                    _ => "waiting",
                }
                .into(),
                exact: match n {
                    "subagent-at-press" | "subagent" => {
                        AT_REST.map(|e| super::super::idle::ExactTurn {
                            running_subagents: 1,
                            ..e
                        })
                    }
                    "mid-turn" => AT_REST.map(|e| super::super::idle::ExactTurn {
                        turn_complete: false,
                        ..e
                    }),
                    "asks-in-session" => {
                        AT_REST.map(|e| super::super::idle::ExactTurn { open_asks: 1, ..e })
                    }
                    "no-facts" => None,
                    _ => AT_REST,
                },
            }
        }
        fn waits_on_owner(&self, n: &str) -> Result<bool, String> {
            match n {
                "asks-owner" => Ok(true),
                "owner-unread" => Err("the queue cannot be read".to_string()),
                "asks-at-press" => {
                    self.owner_reads.set(self.owner_reads.get() + 1);
                    Ok(self.owner_reads.get().is_multiple_of(2))
                }
                _ => Ok(false),
            }
        }
        fn others(&self, n: &str) -> Result<Vec<String>, String> {
            match n {
                "other-process" => Ok(vec!["node (pid 7)".to_string()]),
                "processes-unread" => Err("its session is not among its processes".to_string()),
                "process-at-press" => {
                    self.process_reads.set(self.process_reads.get() + 1);
                    match self.process_reads.get().is_multiple_of(2) {
                        true => Ok(vec!["cargo (pid 9)".to_string()]),
                        false => Ok(vec![]),
                    }
                }
                _ => Ok(vec![]),
            }
        }
        fn watchers(&self, n: &str) -> Vec<String> {
            // A restart ends them, and the new session's signal starts with none.
            if self.restarted.borrow().iter().any(|r| r == n) {
                return vec![];
            }
            match n {
                "watchers" | "restart-fails" | "not-reopened" => {
                    vec![
                        "shell: npm run dev".to_string(),
                        "monitor: the log".to_string(),
                    ]
                }
                _ => vec![],
            }
        }
        fn restart(&self, n: &str) -> Result<Option<String>, String> {
            if n == "restart-fails" {
                return Err("no".to_string());
            }
            self.restarted.borrow_mut().push(n.to_string());
            Ok((n == "not-reopened").then(|| "up, with no agent".to_string()))
        }
        fn tell(&self, n: &str, note: &str) -> Result<(), String> {
            self.told
                .borrow_mut()
                .push((n.to_string(), note.to_string()));
            Ok(())
        }
    }

    /// **A box that is behind is shown with the reading that holds it back, and an idle one with
    /// how long it must stay idle** (SKEIN-1680).
    ///
    /// What would make it fail: [`waiting`] reading the box some other way than the restart pass
    /// does (a box with no turn facts shown as idle, which is the box that never moves); two
    /// readings sharing a word (`no-facts`, which a restart cures, said as `not-reporting`); the
    /// subagent count or the process names dropped; `needs-input` said as a turn under way; the
    /// grace written as a number of its own instead of [`IDLE_GRACE`].
    #[test]
    fn a_box_behind_a_rollout_is_shown_with_what_holds_it_back() {
        let fleet = Fake::default();
        let seen: Vec<(&str, &str, Vec<String>)> = [
            "idle-asked",
            "working",
            "compacting",
            "mid-turn",
            "needs-person",
            "asks-in-session",
            "subagent",
            "asks-owner",
            "other-process",
            "no-facts",
            "unknown",
            "owner-unread",
            "processes-unread",
        ]
        .into_iter()
        .map(|n| {
            let w = waiting(n, &fleet);
            assert_eq!(w.name, n);
            (n, w.why, w.what)
        })
        .collect();
        let s = |v: &str| vec![v.to_string()];
        assert_eq!(
            seen,
            [
                (
                    "idle-asked",
                    "idle",
                    s(&(IDLE_GRACE.as_secs() / 60).to_string())
                ),
                ("working", "turn", vec![]),
                ("compacting", "turn", vec![]),
                ("mid-turn", "turn", vec![]),
                ("needs-person", "asking", vec![]),
                ("asks-in-session", "asking", vec![]),
                ("subagent", "subagents", s("1")),
                ("asks-owner", "owner", vec![]),
                ("other-process", "processes", s("node (pid 7)")),
                ("no-facts", "no-facts", vec![]),
                ("unknown", "not-reporting", vec![]),
                ("owner-unread", "requests-unread", vec![]),
                ("processes-unread", "processes-unread", vec![]),
            ]
        );
        assert_eq!(
            serde_json::to_value(waiting("other-process", &fleet)).unwrap(),
            serde_json::json!({ "name": "other-process", "why": "processes", "what": ["node (pid 7)"] })
        );
    }

    /// **Only a box that is behind and truly idle is restarted, at the moment it asked or after
    /// the grace, and it is told what it ran in the background** (SKEIN-1372, SKEIN-1617,
    /// SKEIN-1654).
    ///
    /// Every box but `idle-not-asked` asked to be restarted, so only its own reading holds it
    /// back. What would make each assertion fail:
    ///   * `working`, `needs-person`, `unknown`: restarting on any state but the engine's
    ///     `waiting`;
    ///   * `busy-at-press`, `asks-at-press`, `subagent-at-press`, `process-at-press`: not reading
    ///     the turn, the owner's queue, the engine's facts or the processes again at the moment
    ///     of the restart;
    ///   * `launcher-only`: restarting for a stale key that is not a version;
    ///   * `asks-owner`, `owner-unread`: ignoring what waits on the owner, or reading an
    ///     unreadable queue as nothing waiting;
    ///   * `no-facts`: falling back to the state when the engine's facts are missing, which is
    ///     the reading that cannot see a background subagent;
    ///   * `subagent`: not handing the engine's facts to the idle test;
    ///   * `other-process`, `processes-unread`: dropping the process check, or reading a table
    ///     skein could not read as nothing running;
    ///   * `watchers` told and `idle-asked` not: reading the watchers after the restart that ends
    ///     them (the fake then has none, as the new session's signal has), not leaving the note,
    ///     or sending one to a box that ran nothing;
    ///   * `restart-fails` not told: telling a box it was restarted when it was not, and its
    ///     watchers missing from the log, which is then their only record;
    ///   * `not-reopened` told, and its ask answered: taking a box that is up without its agent for
    ///     one that was not restarted;
    ///   * the grace: restarting a box that did not ask at its first idle reading.
    #[test]
    fn only_an_idle_box_behind_on_a_version_is_restarted() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let subagent = AT_REST.map(|e| super::super::idle::ExactTurn {
            running_subagents: 1,
            ..e
        });
        let boxes: Vec<BoxNow> = [
            ("idle-asked", "waiting", AT_REST),
            ("idle-not-asked", "waiting", AT_REST),
            ("working", "working", AT_REST),
            ("needs-person", "needs-input", AT_REST),
            ("unknown", "", AT_REST),
            ("busy-at-press", "waiting", AT_REST),
            ("launcher-only", "waiting", AT_REST),
            ("asks-owner", "waiting", AT_REST),
            ("owner-unread", "waiting", AT_REST),
            ("asks-at-press", "waiting", AT_REST),
            ("no-facts", "waiting", None),
            ("subagent", "waiting", subagent),
            ("subagent-at-press", "waiting", AT_REST),
            ("other-process", "waiting", AT_REST),
            ("processes-unread", "waiting", AT_REST),
            ("process-at-press", "waiting", AT_REST),
            ("watchers", "waiting", AT_REST),
            ("restart-fails", "waiting", AT_REST),
            ("not-reopened", "waiting", AT_REST),
        ]
        .into_iter()
        .map(|(n, s, exact)| BoxNow {
            name: n.into(),
            state: s.into(),
            exact,
        })
        .collect();
        // Each asks as `skein_resources` with `restart: when-idle` does, a `restart` envelope in
        // its outbox, and skein's outbox pass takes it.
        for b in boxes.iter().filter(|b| b.name != "idle-not-asked") {
            let name = Name::new(&b.name).unwrap();
            let id = format!("r-{}", b.name);
            let envelope = serde_json::json!({"schema": 1, "id": id, "kind": "restart",
                "at": "2026-12-15T10:00:00Z", "body": {"when": "idle"}});
            crate::outbox::file_for(&name, &id, envelope.to_string().as_bytes()).unwrap();
            crate::outbox::copy_box(&name, |env| super::super::self_asks::judge(&b.name, env))
                .unwrap();
            assert!(restart_requested(&b.name), "{} did not ask", b.name);
        }
        let asked = Name::new("idle-asked").unwrap();
        let memory = IdleMemory::default();
        let fleet = Fake::default();
        let t0 = std::time::Instant::now();
        let said = restart_onto_rollouts(&boxes, t0, &memory, &fleet);
        assert_eq!(
            *fleet.restarted.borrow(),
            ["idle-asked", "watchers", "not-reopened"]
        );
        assert!(
            !restart_requested("idle-asked")
                && !restart_requested("not-reopened")
                && restart_requested("restart-fails"),
            "the ask was not consumed by the restart, or was consumed by one that failed"
        );
        let told = std::fs::read_dir(crate::mailbox::owner_inbox(&asked))
            .unwrap()
            .flatten()
            .filter_map(|e| {
                serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(e.path()).ok()?)
                    .ok()
            })
            .map(|m| crate::mailbox::told(&m))
            .collect::<Vec<_>>();
        assert_eq!(
            told,
            [
                "restart request r-idle-asked, granted: skein restarted this box onto the \
              rolled-out versions while it was idle"
            ],
            "the box was not told its ask was carried out"
        );
        let note = "this box was restarted onto a new version while it was idle, and what it ran \
                    in the background stopped with it. Before the restart its session reported \
                    these running (its own words, quoted). Start again the ones you still \
                    need:\n> shell: npm run dev\n> monitor: the log";
        assert_eq!(
            *fleet.told.borrow(),
            ["watchers", "not-reopened"].map(|n| (n.to_string(), note.to_string()))
        );
        assert_eq!(
            said,
            [
                "restarted idle-asked onto the rolled-out versions, as it asked",
                "restarted watchers onto the rolled-out versions, as it asked",
                "told watchers what it ran in the background before the restart: shell: npm run \
                 dev; monitor: the log",
                "could not restart restart-fails onto the rollout: no (in the background it ran: \
                 shell: npm run dev; monitor: the log)",
                "restarted not-reopened onto the rolled-out versions, as it asked",
                "not-reopened: up, with no agent",
                "told not-reopened what it ran in the background before the restart: shell: npm \
                 run dev; monitor: the log",
            ]
        );
        restart_onto_rollouts(
            &boxes,
            t0 + IDLE_GRACE - Duration::from_secs(1),
            &memory,
            &fleet,
        );
        assert_eq!(
            *fleet.restarted.borrow(),
            ["idle-asked", "watchers", "not-reopened"],
            "the grace was not waited out"
        );
        restart_onto_rollouts(&boxes, t0 + IDLE_GRACE, &memory, &fleet);
        assert_eq!(
            *fleet.restarted.borrow(),
            ["idle-asked", "watchers", "not-reopened", "idle-not-asked"]
        );
        assert_eq!(
            fleet.told.borrow().len(),
            2,
            "a box that ran nothing was told"
        );
    }

    /// **A record of rollouts that cannot be read restarts no box, and is said once** until it can
    /// be read again. Read as empty it makes every box look behind, and each idle one was asked to
    /// restart every minute, which its start then refused.
    ///
    /// What would make it fail: the pass reading such a record as nothing rolled out.
    #[test]
    fn an_unreadable_record_of_rollouts_restarts_no_box_and_is_said_once() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let record = crate::state::home::versions(&crate::config::skein_home());
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let boxes = [BoxNow {
            name: "idle-not-asked".into(),
            state: "waiting".into(),
            exact: AT_REST,
        }];
        let (memory, fleet) = (IdleMemory::default(), Fake::default());
        let t0 = std::time::Instant::now();
        let pass =
            |secs| restart_onto_rollouts(&boxes, t0 + Duration::from_secs(secs), &memory, &fleet);
        let grace = IDLE_GRACE.as_secs();
        std::fs::write(&record, "{").unwrap();
        let said = pass(0);
        assert!(
            said.len() == 1 && said[0].contains("versions.json"),
            "{said:?}"
        );
        assert_eq!(pass(grace), Vec::<String>::new(), "said again");
        assert!(fleet.restarted.borrow().is_empty());
        std::fs::remove_file(&record).unwrap();
        pass(grace + 1);
        pass(2 * grace + 1);
        assert_eq!(*fleet.restarted.borrow(), ["idle-not-asked"]);
    }

    /// A sandbox this skein is not standing in, so a fetch is refused before anything runs.
    const ELSEWHERE: &str = "not-the-sandbox-skein-runs-in";

    /// A box in [`ELSEWHERE`] whose repo pins Rust `version`; the entry it needs.
    fn box_pinning(name: &str, version: &str) -> String {
        crate::place::record_place(
            name,
            &crate::place::PlaceRecord {
                sandbox: ELSEWHERE.into(),
                ..Default::default()
            },
        )
        .unwrap();
        let tree = Path::new(&box_root(&Name::new(name).unwrap())).join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("rust-toolchain"), format!("{version}\n")).unwrap();
        format!("{version}-{}", host_triple())
    }

    /// The failed fetches the cockpit is given, by component.
    fn failures_shown() -> Vec<(String, Vec<FailedFetch>)> {
        view(&Fake::default())
            .into_iter()
            .map(|c| (c.component, c.failed))
            .collect()
    }

    /// The toolchain the pass at `now` tried and could not fetch, or `None` when it tried nothing.
    fn tried_at(now: i64) -> Option<String> {
        let said = serve_repo_toolchains_by(ELSEWHERE, &|| now);
        assert!(said.len() <= 1, "more than one fetch in a pass: {said:?}");
        let (entry, _) = said
            .first()?
            .strip_prefix("could not fetch Rust ")?
            .split_once(": ")?;
        Some(entry.to_string())
    }

    /// **A repo's toolchain that could not be fetched is in the view with its reason and its next
    /// try, and is tried again at that moment and not before** (SKEIN-1416). Every pass reads the
    /// waits from `versions.json`, as the first pass after a restart of the server does.
    ///
    /// What would make it fail: [`view`] leaving out [`Rollouts::failed`], or showing a failure for
    /// a toolchain the store holds, or a CLI's; a pass skipping what failed for ever (nothing tried
    /// at 300 s), or trying it at every pass (tried at 299 s); or the second wait no longer than
    /// the first.
    #[test]
    fn a_toolchain_that_could_not_be_fetched_is_shown_and_tried_again_when_due() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let entry = box_pinning("web-main", "1.80.0");
        assert!(
            failures_shown().iter().all(|(_, f)| f.is_empty()),
            "{:?}",
            failures_shown()
        );

        let t0 = 1_000_000;
        assert_eq!(tried_at(t0).as_ref(), Some(&entry));
        let why = rollouts().failed[&entry].clone();
        assert!(!why.is_empty());
        update_rollouts(|r| {
            r.fill_failed("claude@9.9.9", "npm said no", t0);
            Ok(())
        })
        .unwrap();
        let shown = |next_try| {
            let failed = FailedFetch {
                name: entry.clone(),
                why: why.clone(),
                next_try,
            };
            [
                ("claude".to_string(), vec![]),
                (RUST.to_string(), vec![failed]),
            ]
        };
        assert_eq!(failures_shown(), shown(t0 + 300));

        assert_eq!(tried_at(t0 + 299), None, "tried before its wait was over");
        let t1 = t0 + 300;
        assert_eq!(tried_at(t1).as_ref(), Some(&entry), "not tried when due");
        assert_eq!(failures_shown(), shown(t1 + 1_800));
        assert_eq!(tried_at(t1 + 1_799), None, "the second wait did not grow");
        // The clock was set back a day: the wait is not measured from a moment yet to come.
        assert_eq!(tried_at(t1 - 86_400).as_ref(), Some(&entry));

        publish_fixture(&RUST_TOOLCHAIN, &entry);
        assert!(
            failures_shown().iter().all(|(_, f)| f.is_empty()),
            "{:?}",
            failures_shown()
        );
    }

    /// **The wait starts when the fetch failed, not when it began** (SKEIN-1416): a fetch that
    /// times out takes half an hour, and a wait counted from its start would be over already.
    ///
    /// What would make it fail: [`fill_entry_by`] reading its clock before the fill.
    #[test]
    fn the_wait_starts_when_the_fetch_failed() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let entry = box_pinning("web-main", "1.80.0");
        // A clock the fill moves by half an hour: a fill makes the store's directory first.
        let store = depot::kind_dir(&RUST_TOOLCHAIN);
        assert!(!store.exists());
        let clock = || if store.exists() { 1_800 } else { 0 };
        serve_repo_toolchains_by(ELSEWHERE, &clock);
        assert_eq!(rollouts().tried[&entry].at, 1_800);
    }

    /// **Failures from a `versions.json` that records no tries are due at once, one fetch a pass,
    /// after a toolchain never tried** (SKEIN-1416): what an update finds from the skein that gave
    /// up after one try.
    ///
    /// What would make it fail: a failure with no recorded try never due; every due fetch made in
    /// one pass; or the order by name alone, which has the first name, due again after five
    /// minutes, tried before the others were tried once.
    #[test]
    fn failures_from_before_retries_are_tried_soon_one_at_a_time() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let a = box_pinning("a-main", "1.80.0");
        let b = box_pinning("b-main", "1.81.0");
        let new = box_pinning("c-main", "1.82.0");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let old = serde_json::json!({ "failed": { a.as_str(): "no such host", b.as_str(): "no" } });
        std::fs::write(crate::state::home::versions(&home), old.to_string()).unwrap();

        let t0 = 1_000_000;
        let order: Vec<_> = (0..4).map(|pass| tried_at(t0 + pass * 300)).collect();
        assert_eq!(order, [Some(new.clone()), Some(a), Some(b), Some(new)]);
    }

    /// **A failure no box's repo pins any more is forgotten, tries and all; a failed adoption of
    /// the bootstrap's toolchain, which none ever pinned, stays while there is no default**
    /// (SKEIN-1416).
    ///
    /// What would make it fail: the pass keeping what nothing wants; forgetting the failure and not
    /// its tries, so the toolchain pinned again starts on a long wait; or the adoption's failure
    /// forgotten by the pass that follows it, so the cockpit never says it.
    #[test]
    fn a_failure_no_repo_pins_any_more_is_forgotten() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        let entry = box_pinning("web-main", "1.80.0");
        let adopted = format!("1.91.0-{}", host_triple());
        let t0 = 1_000_000;
        tried_at(t0);
        update_rollouts(|r| {
            r.fill_failed(&adopted, "no room", t0);
            r.tried.get_mut(&adopted).unwrap().adoption = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(rollouts().failed.len(), 2);

        box_pinning("web-main", "stable");
        assert_eq!(tried_at(t0 + 1), None);
        let r = rollouts();
        assert_eq!(r.failed.keys().collect::<Vec<_>>(), [&adopted]);
        assert_eq!(r.tried.keys().collect::<Vec<_>>(), [&adopted]);
        let watch = crate::state::versions::WATCH_EVERY.as_secs() as i64;
        assert_eq!(failures_shown()[1].1[0].next_try, t0 + watch);

        box_pinning("web-main", "1.80.0");
        assert_eq!(tried_at(t0 + 2), Some(entry));

        rollout_of(&adopted);
        tried_at(t0 + 3);
        assert!(!rollouts().failed.contains_key(&adopted));
    }

    /// Record `entry` as the fleet's default Rust toolchain.
    fn rollout_of(entry: &str) {
        publish_fixture(&RUST_TOOLCHAIN, entry);
        rollout(RUST, entry).unwrap();
    }

    /// **The watch pass adopts the bootstrap's Rust toolchain once, and the adopted entry is one the
    /// versions view offers to roll out** (SKEIN-1417).
    ///
    /// What would make it fail: [`watch_pass`] not calling [`adopt_default_toolchain`] (no line
    /// about the adoption from a pass over an empty record); the step adopting again once an
    /// adoption is recorded, which would undo a person's Remove six hours later, or while a
    /// default is already rolled out; the adoption not recorded; or the entry not shown as a Rust
    /// entry that is not current, which is what the cockpit offers "Roll out" for
    /// (`updVersionView` in cockpit/src/update.mjs).
    #[test]
    fn the_watch_adopts_the_bootstraps_toolchain_once_as_a_default_to_roll_out() {
        let _g = env_lock();
        let dir = tempdir();
        let _pins = let_go_fleet(&dir);
        // A sandbox this skein is not standing in: every command the pass sends is refused at
        // once, so nothing is fetched and nothing is copied, and what it says is the wiring.
        let elsewhere = "not-the-sandbox-skein-runs-in";
        let adopting = |said: &[String]| {
            said.iter()
                .filter(|l| l.contains("adopt the bootstrap's Rust toolchain"))
                .count()
        };
        let said = watch_pass(elsewhere);
        assert_eq!(adopting(&said), 1, "the pass said: {said:?}");
        assert_eq!(
            rollouts().adopted,
            None,
            "a failed adoption is not recorded"
        );

        // The step itself, with an adoption that succeeds.
        let name = format!("1.91.0-{}", host_triple());
        let got = adopt_default_toolchain(elsewhere, |_| {
            publish_fixture(&RUST_TOOLCHAIN, &name);
            Ok(name.clone())
        });
        assert!(got.is_some_and(|l| l.contains(&name)));
        assert_eq!(rollouts().adopted.as_deref(), Some(name.as_str()));
        let rust = view(&Fake::default())
            .into_iter()
            .find(|c| c.component == RUST)
            .expect("the rust component");
        assert!(!rust.automatic);
        assert_eq!(rust.current, None);
        assert_eq!(
            rust.entries
                .iter()
                .map(|e| (e.name.as_str(), e.current))
                .collect::<Vec<_>>(),
            [(name.as_str(), false)]
        );

        // Once: neither the step nor the pass adopts again.
        let again = adopt_default_toolchain(elsewhere, |_| panic!("adopted a second time"));
        assert_eq!(again, None);
        assert_eq!(adopting(&watch_pass(elsewhere)), 0);

        // Nor over a default already rolled out, with no adoption recorded.
        update_rollouts(|r| {
            r.adopted = None;
            Ok(())
        })
        .unwrap();
        rollout(RUST, &name).unwrap();
        assert_eq!(
            adopt_default_toolchain(elsewhere, |_| panic!("adopted over a rolled-out default")),
            None
        );
    }
}
