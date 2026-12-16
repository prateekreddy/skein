//! skein's own settings, `config.json` under the home: their type, and the one read and the one
//! write of the file. The lock that makes a read-change-write one step is the caller's
//! (`config::update_config`); what each setting means to the rest of skein is said at its field.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// skein's app settings (`~/.skein/config.json`) — the toggles the cockpit exposes. Every field has a
/// serde default so old/partial files keep working as new settings are added. Matching `$SKEIN_*` env
/// vars still override these at runtime (env wins) for headless/CI use.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    // No `seed_gh_secret` and no `scope_git_to_repo` (SKEIN-1643). The first said boxes pushed as
    // the account, with the token an unscoped box kept; the second was the switch that let a box be
    // unscoped. Every box is scoped now, and a config.json that still carries either loads, for
    // `ssh_key`'s reason below.
    // No `default_agent`, `ai_enrichment`, `review_summaries`, `review_model`, `git_name` or
    // `git_email` (SKEIN-1735): settings the owner dropped with the old page. A box runs Claude, the
    // one runtime, unless one was picked for it; nothing in skein enriches the board or reads pull
    // requests with the model; each GitHub identity carries its own committer. A config.json that
    // still carries any of them loads and drops them on its next write, for `ssh_key`'s reason
    // below.
    // No `confirm_destroy` (SKEIN-1596). It let the cockpit skip Destroy's question, and a destroy
    // now takes the box's name typed, which nothing can skip. A config.json that still carries it
    // loads, for `ssh_key`'s reason below.
    // No `ssh_key` (SKEIN-947). It named a key file on the host, which skein in the fleet cannot
    // read, so nothing ever loaded it. A person runs `ssh-add` on the host and `sbx` forwards that
    // agent. A config.json written before still carries the key and still loads, because serde
    // ignores a field this struct does not have:
    // `a_config_that_still_names_an_ssh_key_loads_and_keeps_its_other_settings`.
    /// The GitHub App that mints per-repository write tokens, by id. Not a credential — the id is
    /// public, and the key it pairs with is a path (below) precisely so this file stays free of one.
    #[serde(default)]
    pub github_app_id: String,
    /// Path to the App's private key on the **host**. Empty ⇒ `~/.skein/private/github-app.pem`.
    ///
    /// A path rather than the key: `config.json` is written 0644 and round-trips through the browser
    /// on every settings save. The key is read by `openssl` and never enters skein's memory.
    #[serde(default)]
    pub github_app_key: String,
    /// The App's name in GitHub's addresses (`GET /app`'s `slug`), kept when it is set up from the
    /// identities page so its install link, `https://github.com/apps/<slug>/installations/new`, is
    /// served without asking GitHub (SKEIN-1683). Public, like the id. One whose id was typed in by
    /// hand gets it when `gitgate::app_slug` asks GitHub for it (SKEIN-1709).
    #[serde(default)]
    pub github_app_slug: String,
    /// Load skein's own plugin into every agent's session: the resource holds and the `skein_*`
    /// tools (box-plugin.md §2.1, SKEIN-1058). **On by default**, and fleet-wide on purpose: there is
    /// no per-box setting (owner's answer 4).
    ///
    /// Read on the host by [`crate::runtime::box_plugin`], which is what decides whether a start or
    /// resume passes `--plugin-dir`; a box cannot write this file, so a box cannot change it. It
    /// takes effect at a box's next session, because a running agent keeps the argv it started
    /// with. `$SKEIN_BOX_PLUGIN=off` holds it off ([`env_holds_off`]).
    #[serde(default = "default_true")]
    pub box_plugin: bool,
    /// **May Claude Code's built-in `telemetry` plugin run in the fleet's boxes?** (SKEIN-1225,
    /// fleet-wide since SKEIN-1607.)
    ///
    /// **Off unless it is switched on** (the owner, 2026-09-29: "Plugin only"). Off, every box has
    /// `enabledPlugins["telemetry@builtin"] = false` in its user settings, so Claude Code does not
    /// load the plugin that batches other built-in plugins' analytics rows to Anthropic. That is
    /// all it turns off: Claude Code's own usage statistics still go to Anthropic and its feature
    /// flags still evaluate, which is why this is not `DISABLE_TELEMETRY`. skein's own per-turn
    /// telemetry is a different thing again: it is written into the repo's store and goes nowhere
    /// else.
    ///
    /// **One setting for the fleet** (the owner's product review, 2026-11-24, A1). It was a switch
    /// per repo in `repos.json`, which nothing but a hand edit could turn on; a `repos.json` that
    /// still carries `anthropic_telemetry` loads and drops it on its next write.
    ///
    /// **The enforcement point is the launcher**: [`crate::fleet::session_script`] carries it as
    /// `SKEIN_BOX_TELEMETRY` ([`telemetry_plugin_allowed`]), and `box-session.sh` writes the
    /// setting into the box's own user settings, the one file every Claude session in the box
    /// reads whatever directory it starts in. Changing it reaches a box at its next start and not
    /// before.
    #[serde(default)]
    pub anthropic_telemetry: bool,

    /// The one sbx sandbox that hosts every box. **Naming it is the only supported shape.**
    ///
    /// Empty used to mean skein's original model — one microVM per box — and that is gone. It does not
    /// scale on one machine: a microVM's memory is a *reservation* whether the box is working or idle,
    /// and reservations sum. Eight boxes at ~18.6 GB each do not fit in 36 GB; eight sharing one
    /// ceiling do.
    ///
    /// Empty is now simply a fleet with no name, which nothing can start a box in — reported by
    /// `skein doctor` rather than quietly switching architectures. It is defaulted for exactly that
    /// reason, learned the hard way: every field here has a serde default, so one partial config write
    /// used to unmake the whole fleet by clearing this.
    #[serde(default = "default_fleet_sandbox")]
    pub fleet_sandbox: String,
    /// Memory for the fleet sandbox (`sbx -m`), e.g. "26g".
    ///
    /// This is a ceiling shared by every box, not one reservation each — which is the whole point.
    /// sbx's own default is half the host, and the fleet wants a deliberate number instead: too low
    /// and a single `cargo build` takes the fleet down with it.
    #[serde(default = "default_fleet_memory")]
    pub fleet_memory: String,
    /// CPUs for the fleet sandbox (`sbx --cpus`). Empty ⇒ every host CPU but one.
    ///
    /// Leaving one back is what keeps the machine answering while the fleet is busy: `--cpus 0`
    /// means *all* of them, and a fleet compiling on every core makes the host's own UI stutter.
    #[serde(default)]
    pub fleet_cpus: String,
    /// Root filesystem size for the fleet sandbox, e.g. "60g". Empty ⇒ sbx's default of 20 GB.
    ///
    /// Not a flag: sbx reads this from `DOCKER_SANDBOXES_ROOT_SIZE` in the environment of the
    /// process that starts its daemon, so skein passes it to `sbx create` rather than putting it in
    /// the argv. **It is fixed when the sandbox is created** — changing it later means recreating
    /// the sandbox, which discards every box's VM-local checkout, so snapshot first.
    ///
    /// 20 GB is one shared disk for the whole fleet, and it is the ceiling that binds first: eight
    /// boxes had used 7.8 GB of it with two `target/` directories doing most of that. A per-box VM
    /// never had to share.
    #[serde(default)]
    pub fleet_disk: String,
    /// Put dockerd's data on the same filesystem as the boxes, so [`Config::fleet_disk`] sizes
    /// everything and there is one number to raise instead of two.
    ///
    /// A sandbox otherwise carries two disks — the root the boxes live on, and a second one mounted
    /// at `/var/lib/docker` — each fixed at creation and each with its own ceiling. Two ceilings
    /// means guessing the split in advance and rebuilding the sandbox when the guess is wrong, which
    /// is the expensive way to be wrong: changing either size destroys and recreates the VM.
    ///
    /// The trade is deliberate and worth stating plainly, because it is a real one. Two disks are
    /// also two *firewalls*: a runaway `docker build` fills Docker's disk and cannot touch the
    /// boxes. Measured on this fleet — the root hit 100% while Docker's disk sat at 63% and every
    /// container kept running. Share them and one runaway takes out both. What is bought is that
    /// space is fungible: 200 GB of pool beats 100 GB each when the split was never knowable.
    ///
    /// Takes effect at dockerd's **next start**, which in practice means the next sandbox. Turning
    /// it on does not move anything: images and volumes on the old disk stay there, whole and
    /// untouched, and simply stop being visible to a dockerd now reading somewhere else.
    #[serde(default = "default_fleet_one_disk")]
    pub fleet_one_disk: bool,
    /// The most disk **one** box may use, e.g. "10g". Empty ⇒ unlimited.
    ///
    /// The fleet's disk is one filesystem shared by every box, so unlike memory there is no kernel
    /// ceiling standing between them: a box that fills it fills it for everyone, and the first
    /// symptom is another box's build failing with ENOSPC. A per-box override lives beside the box's
    /// other durable state, so raising one box's allowance is not a decision about all of them.
    #[serde(default = "default_box_disk_max")]
    pub box_disk_max: String,
    /// How many whole days a compiler artefact may go untouched before a full disk offers it back,
    /// and **0 turns the offer off**.
    ///
    /// This is the one figure in skein's disk work that is a judgement rather than a derivation,
    /// which is exactly why it is a setting and not a constant. Everything else
    /// [`crate::fleet`] offers to delete it can *prove* dead — a directory under `.skein` that is
    /// neither skein's own nor any live box's ([`crate::fleet::substrate_strays`]), or a build
    /// directory whose own dependency files name a source tree that is no longer on disk
    /// ([`crate::fleet::orphaned_builds`]). Cargo's superseded generations cannot be proved dead at
    /// all: rebuild a crate under a changed feature set and the old `.rlib` stays beside the new one
    /// under a different metadata hash for ever, and nothing in either file says which is which —
    /// cargo's own `.fingerprint` register does not either, because it keeps one per generation and
    /// removes none. The only handle left is how long since something read or wrote the file.
    ///
    /// **Five days by default**, the owner's own number, and the reason it has to be yours to change
    /// is that its correctness is local: a fleet whose lanes run for a week is wrong to call five
    /// days dead, and one that rebuilds hourly could halve it. Being wrong in either direction costs
    /// a **slower rebuild and never work** — the artefact is regenerated from source that was never
    /// touched — which is what makes an age acceptable evidence here and nowhere else in this
    /// module. `0` is a supported state and not a broken one: skein then says nothing about age at
    /// all, and the two provable sweeps above are unaffected.
    ///
    /// Read by [`crate::health::disk_health`], and only when a filesystem is already past its line.
    /// Whole days, counted the way `find -mtime +N` counts them, so the figure skein reports and the
    /// command it prints name the same files.
    #[serde(default = "default_stale_build_days")]
    pub stale_build_days: u32,
    /// How many whole days a tool version in a repo's tools area may go unused before skein lists
    /// it for removal, and **0 turns the list off** (SKEIN-1432, the owner's decision on SKEIN-1426:
    /// "the days figure is a setting, like the compiler-artefact one").
    ///
    /// Unused is the newest access time of the version's executables, which the file system
    /// updates at most once a day (`relatime`), so whole days are as fine as it can be read. The
    /// list is in each box's `skein_clean` and its resource signal, and on the repo's card; skein
    /// never removes a version itself, and a box can remove one only while no box of the repo has a
    /// file in it open (`fleet::repo_tools`). Being wrong costs a download: a version removed too
    /// early is installed again by the next build that asks for it.
    #[serde(default = "default_unused_tool_days")]
    pub unused_tool_days: u32,
    /// The most the fleet's shared Playwright browser store may hold, e.g. "6g" (SKEIN-1357). A
    /// fetch starts only while the store has room for [`Config::browser_fill_cap`] under this, so
    /// the store never passes it. Lowering it below what the store holds already is allowed: it
    /// removes nothing, and new browser requests wait until a clean makes room.
    ///
    /// Read at the moment a fetch is decided ([`crate::fleet::browsers::limits`]), so a change
    /// applies to the next request without a restart. Checked when saved
    /// ([`crate::fleet::browsers::limits_from`]); a hand-edited value that does not pass is ignored
    /// for the default, and the cockpit's browser view says so.
    #[serde(default = "default_browser_store_budget")]
    pub browser_store_budget: String,
    /// The most one browser fetch may add to that store, e.g. "2g" (SKEIN-1357). At least 512 MB,
    /// since one chromium with its headless shell is about 1 GB, and never more than the budget.
    #[serde(default = "default_browser_fill_cap")]
    pub browser_fill_cap: String,
    /// The hard memory cap for ONE box (cgroup `memory.max`). Empty ⇒ derived from
    /// [`Config::fleet_memory`].
    ///
    /// This is the protection the shared model needs, and the only one that is not optional: without
    /// it a single runaway box exhausts the VM and the kernel starts killing whichever process it
    /// likes — which is every *other* box's agent as readily as the guilty one. Capped below the
    /// fleet total, a runaway box can only kill itself.
    #[serde(default)]
    pub box_memory_max: String,
    /// The soft memory limit for one box (cgroup `memory.high`). Empty ⇒ derived.
    ///
    /// Deliberately below `memory.max`: past this the kernel throttles the box and reclaims rather
    /// than killing it, so a build that briefly wants more gets slower instead of dying. The gap
    /// between the two is the difference between a slow box and a lost turn.
    #[serde(default)]
    pub box_memory_high: String,
    /// Retired (SKEIN-1420): the heavy-work queue grants cores now, not slots, so a count of jobs
    /// has nothing left to limit. Kept so a `config.json` that set it still parses; not read.
    #[serde(default)]
    pub jobs_fleet_slots: u32,
    /// Retired (SKEIN-1420): a repo alone may now use every core, and another repo's waiting job
    /// goes first instead of a fixed cap. Kept so a `config.json` that set it still parses; not
    /// read.
    #[serde(default)]
    pub jobs_repo_cap: u32,
    /// The most cores one heavy job may ask for (`skein-job run --cores`). `0` ⇒
    /// `jobs::DEFAULT_MAX_CORES_PER_JOB`, 4.
    #[serde(default)]
    pub jobs_max_cores_per_job: u32,
    /// How far the cores granted to jobs may run past the machine's cores, since jobs rarely use
    /// all they ask for. `0` ⇒ `jobs::DEFAULT_OVERSUBSCRIBE`, 1.5.
    #[serde(default)]
    pub jobs_oversubscribe: f64,
    /// **Holds repos and boxes**: whether this machine may be given a repo or a box
    /// (`docs/designs/jobs-on-another-machine.md`, "The two switches"). On for a fresh install.
    ///
    /// Off, adding a repo, creating a box and importing a repo are refused with
    /// [`holds_refusal`]'s sentence. It cannot be turned off while the machine holds a repo: the
    /// settings route asks `repos::unless_holding`, which names them.
    #[serde(default = "default_true")]
    pub holds_repos: bool,
    /// **Takes jobs from other machines**: whether a heavy job another machine sends may run here.
    /// Off for a fresh install. Nothing sends one yet; the machine's status answer reports it, so
    /// another machine never offers one that would refuse.
    #[serde(default)]
    pub takes_jobs: bool,
}

/// The sandbox a fleet lives in unless told otherwise. One name, because a host with two fleets has
/// deliberately configured the second one.
pub(crate) fn default_fleet_sandbox() -> String {
    "skein-fleet".to_string()
}

pub(crate) fn default_box_disk_max() -> String {
    "10g".to_string()
}

/// About three versions of everything (SKEIN-1341's measurement); see [`Config::browser_store_budget`].
pub(crate) fn default_browser_store_budget() -> String {
    "6g".to_string()
}

/// Twice the largest fetch measured on 2026-10-29; see [`Config::browser_fill_cap`].
pub(crate) fn default_browser_fill_cap() -> String {
    "2g".to_string()
}

/// Five whole days. See [`Config::stale_build_days`] for why this one is the owner's to change.
pub(crate) fn default_stale_build_days() -> u32 {
    5
}

/// Thirty whole days. See [`Config::unused_tool_days`].
pub(crate) fn default_unused_tool_days() -> u32 {
    30
}

/// Off by default, and it must stay that way for a fleet that already exists.
///
/// Turning this on points dockerd somewhere new at its next start, and the images and volumes on
/// the old disk stop being visible — not deleted, but gone as far as anything asking Docker is
/// concerned. Defaulting it on would do that to an existing fleet the next time its daemon
/// restarted, with nothing having asked for it. It is a choice worth making deliberately.
pub(crate) fn default_fleet_one_disk() -> bool {
    false
}

pub(crate) fn default_true() -> bool {
    true
}

pub(crate) fn default_fleet_memory() -> String {
    "26g".to_string()
}

/// Every field here calls the SAME function its `#[serde(default = …)]` names.
///
/// The four booleans used to be spelled as a literal `true` while serde called `default_true`, which
/// is two spellings of one default and the classic way for the two to drift: a field whose serde
/// attribute changes leaves this impl quietly disagreeing, and the disagreement shows up as an
/// absent key behaving differently from a present one. Nothing tests the equivalence, so the fix is
/// to make there be nothing to test.
impl Default for Config {
    fn default() -> Self {
        Config {
            github_app_id: String::new(),
            github_app_key: String::new(),
            github_app_slug: String::new(),
            box_plugin: default_true(),
            anthropic_telemetry: false,
            fleet_sandbox: default_fleet_sandbox(),
            fleet_memory: default_fleet_memory(),
            fleet_cpus: String::new(),
            fleet_disk: String::new(),
            fleet_one_disk: default_fleet_one_disk(),
            box_disk_max: default_box_disk_max(),
            stale_build_days: default_stale_build_days(),
            unused_tool_days: default_unused_tool_days(),
            browser_store_budget: default_browser_store_budget(),
            browser_fill_cap: default_browser_fill_cap(),
            box_memory_max: String::new(),
            box_memory_high: String::new(),
            jobs_fleet_slots: 0,
            jobs_repo_cap: 0,
            jobs_max_cores_per_job: 0,
            jobs_oversubscribe: 0.0,
            holds_repos: true,
            takes_jobs: false,
        }
    }
}

/// The settings file, saying which of three things it is: `Ok(None)` for a file nobody has written
/// yet, `Ok(Some(config))` for one that parses, `Err` for one that is there and cannot be read as a
/// [`Config`], naming the file. Read through `util::read_settled`, so a file being replaced is read
/// whole.
pub fn read(home: &Path) -> Result<Option<Config>, String> {
    let path = super::home::config(home);
    let text = match crate::util::read_settled(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Write the settings whole, pretty and atomically, making the home if it is not there. Takes no
/// lock: the caller holds the settings lock across its read and this write.
pub fn write(home: &Path, config: &Config) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("mkdir {}: {e}", home.display()))?;
    let bytes = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&super::home::config(home), home, &bytes)
}

/// The value someone wrote for `key`, trimmed, or `None` when nobody did: no file, no such key, an
/// empty value or a file that is not JSON. A string is its text, anything else its JSON. Read from
/// the file and not from a [`Config`], whose serde defaults cannot be told from a choice
/// (`config::configured_field`).
pub fn written_field(home: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(super::home::config(home)).ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&text)
        .ok()?
        .get(key)?
        .clone();
    let value = match value {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    };
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What is written is what is read, and a field nobody wrote reads as nobody's.** `read`
    /// tells a first run (`None`) from a file that will not parse (`Err`, naming it), the
    /// distinction `config::save_config` refuses on; `written_field` answers only what the file
    /// says, never a default.
    ///
    /// What would make it fail: `write` not writing where `read` looks, an unparseable file read as
    /// absent, or `written_field` answering a serde default.
    #[test]
    fn settings_read_back_as_written_and_unwritten_fields_are_nobodys() {
        let home = crate::testutil::tempdir();
        assert!(matches!(read(&home), Ok(None)), "no file is a first run");
        assert_eq!(written_field(&home, "fleet_memory"), None);
        let config = Config {
            fleet_cpus: "6".into(),
            ..Config::default()
        };
        write(&home, &config).unwrap();
        let back = read(&home).unwrap().expect("a written file reads back");
        assert_eq!(back.fleet_cpus, "6");
        assert_eq!(written_field(&home, "fleet_cpus").as_deref(), Some("6"));
        std::fs::write(super::super::home::config(&home), r#"{"fleet_cpus": "  "}"#).unwrap();
        assert_eq!(
            written_field(&home, "fleet_cpus"),
            None,
            "an empty value is nobody's"
        );
        assert_eq!(
            written_field(&home, "fleet_memory"),
            None,
            "a default is nobody's"
        );
        std::fs::write(super::super::home::config(&home), "{not json").unwrap();
        let why = read(&home).expect_err("a file that will not parse is not a first run");
        assert!(
            why.contains("config.json"),
            "the refusal names the file: {why}"
        );
    }
}
