//! skein's own settings and the paths they live at (`~/.skein`).
//!
//! Deliberately free of credentials: `config.json` is written 0644 and is the exact object the
//! settings screen GETs and POSTs, so anything secret lives elsewhere (see [`crate::tracking`]).

use crate::state::settings::default_fleet_sandbox;
pub use crate::state::settings::Config;
use crate::util::*;
use std::env;
use std::fs;
use std::path::PathBuf;

/// skein's home dir (`$SKEIN_HOME`, else `~/.skein`): holds `repos.json`, the embedded `kit/`, and
/// (for URL-added repos) `repos/<id>/{work,store}`.
///
/// **A test that has not pinned `$SKEIN_HOME` panics here rather than being answered.** The
/// fallback below is right in production and catastrophic in a test: on a developer box
/// [`volume_marker`] resolves to the fleet's real home, so a fixture box name becomes a directory
/// under the owner's live `~/.skein/boxes`, beside the state skein has *decided* about every real
/// box. That is not hypothetical — a batch-resume test, since removed with Continue N, wrote
/// `~/.skein/boxes/box-route/resume.log` on this box, twice, and a fixture name that collided with
/// a real box would have written into that box's decisions instead (SKEIN-626). The sibling test
/// directly above it pins the variable and says why; the next one down did not carry it, which is
/// why the answer is a guard here rather than one more pinned test.
pub fn skein_home() -> PathBuf {
    if let Some(h) = env::var_os("SKEIN_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(h);
    }
    assert!(
        !in_test(),
        "$SKEIN_HOME is unset in a test process (${TEST_MARKER}). Refusing to fall back to the \
         fleet volume marker or $HOME/.skein: on a developer box that is the real ~/.skein, and a \
         test that writes there writes into live box state (SKEIN-626). Set $SKEIN_HOME to this \
         test's own temp directory — and $SKEIN_FLEET_ROOT with it if what you are exercising \
         resolves a fleet path."
    );
    if let Some(h) = volume_marker() {
        return h;
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".skein")
}

/// Where every credential skein keeps for itself on the volume lives: `$SKEIN_HOME/private/`
/// (SKEIN-1152, the volume half of secrets Rule 1).
///
/// One directory rather than a name per file, for the reason [`crate::fleet::fleet_private_dir`]
/// gives on the sandbox side: a credential put in the right place is covered by having been put
/// there, and [`crate::secret::write`] refuses a path with no `private` component, so the next
/// credential cannot be written beside `config.json` by forgetting. Each module still names its own
/// file under here.
pub fn private_dir() -> PathBuf {
    private_dir_in(&skein_home())
}

/// This installation's home, canonical, so `/home/x/.skein`, `/home/x/./.skein` and a symlinked
/// parent are one answer rather than three ways to be told a volume has moved when it has not.
/// The home itself when it cannot be resolved.
pub fn canonical_home() -> PathBuf {
    let home = skein_home();
    home.canonicalize().unwrap_or(home)
}

/// [`private_dir`] for a volume that is not this process's `$SKEIN_HOME` — a restore's target.
pub fn private_dir_in(home: &std::path::Path) -> PathBuf {
    crate::state::home::private(home)
}

/// The volume `bootstrap.sh` found, recorded beside the binaries it installed.
///
/// **Inside the sandbox, `$HOME/.skein` is the wrong answer and there is no second guess.** sbx
/// mounts the volume at its HOST absolute path while giving the sandbox a home of its own, so the
/// fallback below resolves to a container-local directory that is empty, is not the volume, and
/// does not survive the sandbox. The server never sees this because the supervisor passes
/// `$SKEIN_HOME` explicitly — but nothing passes it to the `skein` CLI, and every invocation of it
/// therefore read an empty home and reported an empty fleet. `skein repos` said "no repos yet"
/// about a fleet whose cockpit was showing them.
///
/// A file rather than re-deriving it: `bootstrap.sh` already does the `mountinfo` discovery, and
/// answering the same question two ways in two languages is how the two answers drift. It writes
/// what it found; this reads it.
///
/// Absent on a host, where the fleet root does not exist — so the fallback stays exactly what it
/// always was for a host-driven skein, which is the only deployment that has ever been right about
/// `$HOME`.
///
/// The root is [`crate::util::fleet_root`]'s, not a private `/boxes` default beside it: that copy
/// answered the live fleet to an unpinned test, safe only while [`skein_home`] asserts first (SKEIN-694).
fn volume_marker() -> Option<PathBuf> {
    let root = crate::util::fleet_root();
    let text = fs::read_to_string(PathBuf::from(root).join(".skein/skein-home")).ok()?;
    let path = text.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

pub(crate) fn repos_json() -> PathBuf {
    crate::state::home::repos(&crate::config::skein_home())
}

/// Why [`Config::holds_repos`] cannot be turned off while this machine holds `repos` (by id), with
/// the two ways out: moving each to another machine, or removing it from skein.
pub fn still_holding_said(repos: &[String]) -> String {
    let one = repos.len() == 1;
    format!(
        "{} holds {}, so it cannot be set to hold no repos. Move {} to another machine or remove {} \
         from skein first.",
        crate::fence::machine_name(),
        repos.join(", "),
        if one { "it" } else { "each" },
        if one { "it" } else { "them" },
    )
}

/// The sentence a repo add, a box create or a repo import is refused with on a machine whose
/// [`Config::holds_repos`] is off, or `None` when it is on.
///
/// The machine is named as the take-over page names it ([`crate::fence::machine_name`]).
pub fn holds_refusal() -> Option<String> {
    (!load_config().holds_repos).then(|| {
        format!(
            "{} is set to hold no repos; turn on Holds repos and boxes in its Fleet page",
            crate::fence::machine_name()
        )
    })
}

/// The sandbox a fleet lives in unless told otherwise. One name, because a host with two fleets has
/// deliberately configured the second one.

pub(crate) fn config_json() -> PathBuf {
    // state-paths: to name the file and say whether it is there; `state::settings` reads it
    crate::state::home::config(&crate::config::skein_home())
}

/// Read `config.json`, keeping "absent" and "present but unreadable" apart.
///
/// The distinction is the whole point. `Ok(None)` is a first run and not a problem. `Err` is a file
/// that exists and could not be turned into a [`Config`] — and that case used to be indistinguishable
/// from the first, because the error was thrown away and defaults returned in its place. One field
/// serde could not deserialise discarded *every* setting in the file, and since most defaults match
/// what a working install already had, the only visible symptom was whichever setting happened to
/// differ. The case that found it was `fleet_agent`, a setting deleted with the in-sandbox agent
/// (SKEIN-573): it defaulted to `false` then, so the transport silently stopped being installed while
/// the file said `true` and was right. A default is indistinguishable from a choice, so the failure
/// has to be *said*.
fn read_config() -> Result<Option<Config>, String> {
    crate::state::settings::read(&skein_home())
}

/// The settings file's path, but only once there is one.
///
/// skein does not write a `config.json` on a first run and should not: the file is a record of
/// choices, and an absent one means "every default this build has" — which is what lets a default
/// change reach an install that never had an opinion. So the places that name the path say whether
/// it is there, rather than pointing at a file that does not exist.
pub fn config_path_if_written() -> Option<String> {
    let path = config_json();
    path.exists()
        .then(|| crate::util::shorten(&path.to_string_lossy()))
}

/// The value someone actually *wrote* for `key`, or `None` when they never did.
///
/// Every field of [`Config`] has a serde default, which is what keeps old files working — and it
/// also means a loaded `Config` cannot tell a choice from a fallback. Usually that is fine: a
/// default is meant to be indistinguishable in use. It is not fine when the question is "has anyone
/// decided this yet?", which is exactly what sizing a new fleet asks: `fleet_memory` reads back
/// "26g" on a machine nobody has ever configured, because that is this build's default, and a
/// proposal that deferred to it would propose a number chosen for a different laptop.
///
/// So this reads the file, not the struct. Absent file, absent key, empty value and unreadable JSON
/// all answer `None` — in every one of them, nobody has said.
pub fn configured_field(key: &str) -> Option<String> {
    crate::state::settings::written_field(&skein_home(), key)
}

/// What is wrong with `config.json`, or `None` when it parses (or is simply not there yet).
///
/// Exposed so the board and `skein doctor` can say it out loud. A config skein cannot read is
/// invisible from the outside: every setting reads back as its default, and a default is
/// indistinguishable from a choice.
pub fn config_error() -> Option<String> {
    read_config().err()
}

/// Does `$name` hold a switch off?
///
/// **An environment variable may only turn things off** (the owner, 2026-09-27). It exists so a
/// fleet doing something you want stopped can be stopped from the command line that starts the
/// server; it must never defeat a switch the person turned off. An environment yes beating a
/// pause button was the case that decided it: the button wrote `false`, the env read back `true`,
/// and the cockpit said one thing while the fleet did another. So a yes in the
/// environment means nothing, and each switch reads `setting && !env_holds_off(..)`.
pub fn env_holds_off(name: &str) -> bool {
    matches!(
        env::var(name).ok().as_deref().map(str::trim),
        Some("off" | "0" | "false" | "no")
    )
}

/// The switches an environment variable can hold off, by the `Config` field each one holds.
pub const ENV_SWITCHES: [(&str, &str); 1] = [("box_plugin", "SKEIN_BOX_PLUGIN")];

/// Which settings the environment is holding right now: `Config` field → the variable holding it.
///
/// Only what is **in force**, so Settings can name the variable holding a control beside it exactly
/// when that control is not the one deciding, and say nothing otherwise. A note that is always
/// there reads as boilerplate and is right only when the variable happens to be set (SKEIN-1141
/// put one on each field; this makes it true).
pub fn held_by_env() -> std::collections::BTreeMap<&'static str, &'static str> {
    ENV_SWITCHES
        .iter()
        .filter(|(_, var)| env_holds_off(var))
        .map(|&(field, var)| (field, var))
        .collect()
}

/// May Claude Code's built-in `telemetry` plugin run in a box ([`Config::anthropic_telemetry`])?
///
/// The question `fleet::session_script` asks to decide `SKEIN_BOX_TELEMETRY`, and the one the
/// cover check asks to tell whether a running box was born with the answer skein gives now.
pub fn telemetry_plugin_allowed() -> bool {
    load_config().anthropic_telemetry
}

/// Load skein's app settings (defaults if the file is absent or unreadable).
pub fn load_config() -> Config {
    let mut cfg = read_or_default();
    // **A fleet always has a name** (SKEIN-484). The field carries a serde default, so an ABSENT
    // key already resolves to `skein-fleet` — but a key present and empty did not, and `""` is
    // exactly what a partial config write leaves behind, which the field's own comment above
    // records as having "unmade the whole fleet" once already.
    //
    // Repaired here rather than refused, because refusing costs a person their settings at the
    // moment they are least able to fix them, and there is only one honest reading of an empty
    // fleet name: nobody chose it. Every one of the ~43 callers of `place::fleet_sandbox` gets the
    // invariant for free, and `board::load_views` DEPENDS on it — with no name it would build the
    // board from `placed_boxes("")`, which matches nothing, and show an empty fleet as a fact.
    if cfg.fleet_sandbox.trim().is_empty() {
        cfg.fleet_sandbox = default_fleet_sandbox();
    }
    cfg
}

/// The settings as they are on disk, before [`load_config`] repairs what cannot be meant.
fn read_or_default() -> Config {
    match read_config() {
        Ok(Some(c)) => c,
        Ok(None) => Config::default(),
        Err(why) => {
            // Once per process. This is called on nearly every request, and a line per call would
            // bury the one line that matters under thousands of copies of itself.
            static TOLD: std::sync::Once = std::sync::Once::new();
            TOLD.call_once(|| {
                eprintln!(
                    "skein: cannot read your settings ({why}) — every setting is at its default \
                     until that file parses. The file is left alone: fix it, and skein reads it \
                     again the next time it looks — no restart."
                );
            });
            Config::default()
        }
    }
}

/// Persist skein's app settings to `~/.skein/config.json`.
pub fn save_config(c: &Config) -> Result<(), String> {
    // Refuse rather than overwrite, because this is the moment the settings are lost for good:
    // `load_config` has just handed the caller defaults for a file it could not parse, so writing
    // that struct back replaces every setting in the file with a default nobody chose — and the
    // file is the only copy. One toggle in the cockpit would have been enough.
    if let Err(why) = read_config() {
        return Err(format!(
            "not saving over settings skein cannot read ({why}). Saving now would replace every \
             setting in that file with a default. Fix or move the file, then save again."
        ));
    }
    with_lock(&config_lock(), || write_config(c))
}

/// Where the settings lock lives. Beside the file it guards, and hidden, because it is skein's own
/// bookkeeping rather than anything a person edits.
fn config_lock() -> std::path::PathBuf {
    crate::state::home::config_lock(&crate::config::skein_home())
}

/// Write the settings with the lock **already held**. Never call this without it.
fn write_config(c: &Config) -> Result<(), String> {
    crate::state::settings::write(&skein_home(), c)
}

/// Change the settings: read, apply, write — all under one lock.
///
/// **The read has to happen inside the lock**, which is the whole reason this exists rather than a
/// `lock(); save_config(load_config())` at each call site. Reading outside means acting on a value
/// that may already be stale, so the write puts back fields somebody else has since changed: two
/// cockpit tabs saving different settings, and one of them silently never happened.
///
/// `f` sees the current settings and mutates them in place. It returns whatever the caller wants
/// out of the transaction — usually `()`, sometimes the value it just set.
pub fn update_config<T>(f: impl FnOnce(&mut Config) -> Result<T, String>) -> Result<T, String> {
    with_lock(&config_lock(), || {
        // The same refusal `save_config` makes, for the same reason: `load_config` hands back
        // defaults for a file it could not parse, and writing those over the file loses every
        // setting in it.
        // `None` is a first run with no file yet, which is an empty opinion rather than an
        // unreadable one — it takes the defaults. An `Err` is the unreadable case, and is refused.
        let mut current = read_config()
            .map_err(|why| {
                format!(
                    "not saving over settings skein cannot read ({why}). Saving now would replace \
                     every setting in that file with a default. Fix or move the file, then save again."
                )
            })?
            .unwrap_or_default();
        // **A fleet always has a name on DISK too, not just in memory** (SKEIN-768). `load_config`
        // repairs a blank on the way out (see its own note), so `GET /api/settings` answered
        // `skein-fleet` for a file that held `""`: the pane, the board and `skein doctor` agreeing
        // on a name the file did not contain. These two lines and the two below are the same repair
        // on the way IN, and they are NOT duplicates of each other — deleting either one reopens a
        // different defect, and the test names which.
        //
        // **This one is for a closure that READS the name.** The cockpit's fleet-create route
        // returned `config.fleet_sandbox` out of its closure and refused on an empty one; with a
        // blank on disk that refusal fired on a fleet whose every other reader had been handed
        // `skein-fleet`. That route is deleted (SKEIN-1826) and no closure in `src/` reads the name
        // today, but the repair stays: it is what lets the next one trust it. Repairing before `f`
        // is the only thing that can reach a closure's read — the repair below runs after the
        // closure has already answered.
        if current.fleet_sandbox.trim().is_empty() {
            current.fleet_sandbox = default_fleet_sandbox();
        }
        let out = f(&mut current)?;
        // **This one is for a closure that CLEARS the name**, which the repair above cannot help
        // with: it has already run by the time `f` writes. `api_set_settings` merges the posted body
        // onto the stored settings, so `{"fleet_sandbox":""}` arrives as a closure that empties the
        // field on purpose — the defect as reported — and only a repair after `f` keeps that off
        // the disk. It is what makes the invariant hold *whatever route wrote it*: `update_config`
        // is the sole writer of `config.json` outside test code (`save_config`'s 47 call sites in
        // `src/` are all under `#[cfg(test)]`), so with this line a blank cannot reach the file by
        // any route at all.
        //
        // Repaired rather than refused, for `load_config`'s reason: there is one honest reading of
        // an empty fleet name, and it is that nobody chose it.
        if current.fleet_sandbox.trim().is_empty() {
            current.fleet_sandbox = default_fleet_sandbox();
        }
        write_config(&current)?;
        Ok(out)
    })
}

#[cfg(test)]
mod tests {

    /// **A fleet always has a name, whatever is in the file** (SKEIN-484).
    ///
    /// The serde default only covers an ABSENT key. A key present and EMPTY is what a partial
    /// config write leaves behind — the hazard `fleet_sandbox`'s own doc records as having "unmade
    /// the whole fleet" once — and it used to travel all the way to `board::load_views`, which
    /// would then build the board from `placed_boxes("")`: no matches, an empty fleet reported as
    /// a fact rather than as a failure to look.
    ///
    /// Asserted through `load_config` and the real file rather than on the struct, because the
    /// struct is not what anybody reads: the repair has to be where the ~43 callers of
    /// `place::fleet_sandbox` will get it.
    #[test]
    fn a_fleet_always_has_a_name_however_the_file_was_written() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", dir.as_ref() as &std::path::Path);
        let path = crate::state::home::config(dir.as_ref() as &std::path::Path);
        for written in [
            r#"{"fleet_sandbox":""}"#,
            r#"{"fleet_sandbox":"   "}"#,
            // And the case the serde default already covered, so the two cannot come apart.
            r#"{}"#,
        ] {
            std::fs::write(&path, written).unwrap();
            assert_eq!(
                load_config().fleet_sandbox.trim(),
                default_fleet_sandbox(),
                "a config written as {written} left the fleet unnamed"
            );
        }
        // Non-vacuity: a name that WAS chosen is kept, or the assertion above would pass on a
        // function that ignored the file entirely.
        std::fs::write(&path, r#"{"fleet_sandbox":"other-fleet"}"#).unwrap();
        assert_eq!(load_config().fleet_sandbox, "other-fleet");
        std::env::remove_var("SKEIN_HOME");
    }

    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// **A fresh install holds repos and takes no jobs, and Holds off is refused in the design's
    /// sentence, naming the machine the take-over page names** (SKEIN-1739).
    ///
    /// What would make it fail: either field's serde default changed (no file, and `{}`, read
    /// another way), `Config::default` disagreeing with the serde defaults, or `holds_refusal`
    /// reading the switch the wrong way round or saying another sentence.
    #[test]
    fn a_fresh_install_holds_repos_takes_no_jobs_and_holds_off_says_so() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        for written in [None, Some("{}")] {
            if let Some(text) = written {
                std::fs::write(crate::state::home::config(&home), text).unwrap();
            }
            let c = load_config();
            assert!(c.holds_repos, "{written:?}: a fresh install holds no repos");
            assert!(!c.takes_jobs, "{written:?}: a fresh install takes jobs");
            assert_eq!(holds_refusal(), None, "{written:?}");
        }
        assert!(Config::default().holds_repos && !Config::default().takes_jobs);
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"holds_repos":false}"#,
        )
        .unwrap();
        assert_eq!(
            holds_refusal().as_deref(),
            Some(
                format!(
                    "{} is set to hold no repos; turn on Holds repos and boxes in its Fleet page",
                    crate::fence::machine_name()
                )
                .as_str()
            )
        );
    }

    /// **The volume marker asks `util::fleet_root` where the fleet is, so it inherits its refusal**
    /// (SKEIN-694).
    ///
    /// Called directly rather than through [`skein_home`], because through `skein_home` it cannot be
    /// observed: an unpinned `$SKEIN_HOME` panics first. That is exactly what made the private copy
    /// safe and fragile at once — so this asks the function itself, which is what a second caller
    /// would do.
    ///
    /// **What makes it fail:** giving `volume_marker` its own `$SKEIN_FLEET_ROOT`-else-`/boxes`
    /// again. The unpinned half then gets an answer — whatever the live fleet's marker says, or
    /// `None` — instead of the refusal, and the second assertion names it. The first half is the
    /// control: a marker in a pinned fleet root IS read, so the refusal below is not simply a
    /// function that never answers.
    #[test]
    fn the_volume_marker_refuses_an_unpinned_fleet_root_like_every_other_fleet_path() {
        let _g = env_lock();
        let root = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_FLEET_ROOT", &root);
        std::fs::create_dir_all(root.join(".skein")).unwrap();
        std::fs::write(root.join(".skein/skein-home"), "/the/volume/home\n").unwrap();
        assert_eq!(
            volume_marker(),
            Some(PathBuf::from("/the/volume/home")),
            "a marker in the pinned fleet root was not read, so the refusal below proves nothing"
        );

        env.unset("SKEIN_FLEET_ROOT");
        let answered = std::panic::catch_unwind(volume_marker);
        assert!(
            answered.is_err(),
            "volume_marker answered {answered:?} to a test process with no $SKEIN_FLEET_ROOT — it \
             has its own copy of the /boxes default again, and on a developer box that reads the \
             owner's live fleet"
        );
    }

    /// **The pane and the file cannot disagree about the fleet's name, whatever route wrote it**
    /// (SKEIN-768).
    ///
    /// Stated as an invariant rather than as the case that found it, because the case was only one
    /// route: `POST /api/settings -d '{"fleet_sandbox":""}'` answered 200 and left `""` in the file
    /// while `GET /api/settings` went on reporting `skein-fleet`, since the GET returns
    /// `load_config()` (in `api_settings`), which repairs a blank, and the POST writes
    /// through `update_config`, which read the raw file and never saw the repair. Asserting that one
    /// POST would leave every other writer free to reintroduce it.
    ///
    /// Both halves are read the way the two halves of the defect were: the served value through
    /// `load_config`, exactly as the handler does, and the stored value out of the JSON text — not
    /// through any reader in this module, or a reader that repairs could make the two agree by
    /// repairing them both.
    ///
    /// `update_config` is the whole of "whatever route wrote it": it is the only writer of
    /// `config.json` outside test code. Every one of the 47 `save_config(` call sites under `src/`
    /// is inside a `#[cfg(test)]` module —
    /// `grep -rn 'save_config(' --include=*.rs src/ | grep -v 'fn save_config'`, and each hit
    /// compared against its file's `#[cfg(test)]` line.
    ///
    /// The change that makes this fail, named before it was written and then made: move the repair
    /// in `update_config` from after the caller's closure to before it. That is the placement that
    /// looks equivalent and is not — it repairs what the closure reads and not what it writes, so
    /// the `api_set_settings` shape below (a closure that deliberately clears the field) puts `""`
    /// back on disk and the first assertion fails, naming the two values.
    #[test]
    fn the_pane_and_the_file_cannot_disagree_about_the_fleets_name() {
        let _g = env_lock();
        let home = tempdir();
        // Pinned as well as `$SKEIN_HOME`: `util::fleet_root` falls back to `/boxes`, which on this
        // machine is the owner's live fleet (SKEIN-530, SKEIN-685, SKEIN-690).
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);

        // What the file itself says, straight out of its JSON. `None` is "no file, or no key".
        let file_says = || -> Option<String> {
            let text = fs::read_to_string(config_json()).ok()?;
            let parsed: serde_json::Value = serde_json::from_str(&text).ok()?;
            Some(parsed.get("fleet_sandbox")?.as_str()?.to_string())
        };
        let agree = |route: &str| {
            let served = load_config().fleet_sandbox;
            let stored = file_says();
            assert!(
                !served.trim().is_empty(),
                "after {route}, the settings pane would show no fleet name at all"
            );
            assert_eq!(
                Some(served.as_str()),
                stored.as_deref(),
                "after {route}, GET /api/settings says {served:?} and the file says {stored:?}"
            );
            served
        };

        // 1. The route that found it: `api_set_settings` merges the posted body onto the stored
        //    settings, so `{"fleet_sandbox":""}` reaches `update_config` as a closure that clears
        //    the field on purpose.
        update_config(|c| {
            c.fleet_sandbox = String::new();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            agree("a POST that cleared the fleet name"),
            default_fleet_sandbox()
        );

        // 2. The same thing spelled with spaces, which JSON, a form field and a shell all make easy
        //    to send and which `trim` is the only reader that notices.
        update_config(|c| {
            c.fleet_sandbox = "   ".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            agree("a POST of a whitespace-only fleet name"),
            default_fleet_sandbox()
        );

        // 3. A file that was ALREADY blank — hand-edited, or written by a build without this repair
        //    — and a closure that never names the field.
        //    Nothing in the closure can fix this one; only the write can.
        fs::write(config_json(), r#"{"fleet_sandbox":"","fleet_cpus":"2"}"#).unwrap();
        update_config(|c| {
            c.fleet_cpus = "4".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            agree("a resize against a file that was already blank"),
            default_fleet_sandbox()
        );
        // ...and the route's own change landed, so the agreement above is not the agreement of a
        // write that never happened.
        assert_eq!(load_config().fleet_cpus, "4");

        // 4. A first run: no file at all, which is an empty opinion rather than an unreadable one.
        fs::remove_file(config_json()).unwrap();
        update_config(|_| Ok(())).unwrap();
        assert_eq!(
            agree("the first write of a fresh install"),
            default_fleet_sandbox()
        );

        // 5. Non-vacuity for the whole test: a name somebody CHOSE is what both of them say. Every
        //    assertion above would pass on an `update_config` that stamped `skein-fleet` over the
        //    field on every write, which would lose the setting instead of repairing it.
        update_config(|c| {
            c.fleet_sandbox = "other-fleet".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(agree("a POST that named a fleet"), "other-fleet");
    }

    /// **And a closure that READS the fleet's name is never handed a blank one** (SKEIN-768).
    ///
    /// The sibling above is about what reaches the disk, and the repair that holds it runs after the
    /// caller's closure — too late to be of any use to a closure that reads the field. This is the
    /// other half, and it is a different defect rather than a restatement: the cockpit's
    /// fleet-create route, deleted since (SKEIN-1826), returned `config.fleet_sandbox.trim()` out of
    /// its closure and refused on an empty one (`no fleet sandbox is named (fleet_sandbox is
    /// empty)`), so with `""` on disk a create failed on a fleet that every other reader — the pane, the board,
    /// all ~43 `place::fleet_sandbox` callers — had been told was `skein-fleet`. Measured: against a
    /// server with one repair and not the other, that refusal was still reachable on the FIRST such
    /// call, and only stopped being reachable because the call itself repaired the file.
    ///
    /// A blank can no longer be written (that is the sibling), so what this covers is a file that
    /// already holds one: hand-edited, or left by a build older than this repair.
    ///
    /// The change that makes it fail, named before it was written and then made: delete the repair
    /// ABOVE `f` in `update_config`. It fails here and nowhere else — every route in the sibling
    /// stays green, because the repair after `f` still keeps the disk right. Deleting the repair
    /// BELOW `f` instead fails the sibling and leaves this one green. Neither can be removed
    /// quietly, which is the point of writing them as two tests.
    #[test]
    fn a_closure_that_reads_the_fleets_name_is_never_handed_a_blank_one() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);

        // The deleted create route's closure, spelled the way it spelled it — and what its caller
        // then tested was exactly `sandbox.is_empty()`.
        let what_the_closure_saw =
            || update_config(|c| Ok(c.fleet_sandbox.trim().to_string())).unwrap();

        for written in [
            r#"{"fleet_sandbox":""}"#,
            r#"{"fleet_sandbox":"   "}"#,
            // The absent key too, so the serde default and this repair cannot come apart.
            r#"{"fleet_cpus":"2"}"#,
        ] {
            fs::write(config_json(), written).unwrap();
            assert_eq!(
                what_the_closure_saw(),
                default_fleet_sandbox(),
                "a config written as {written} would refuse a fleet create for want of a name the \
                 rest of skein can see"
            );
        }

        // Non-vacuity: a name somebody chose is what the closure is handed, not the default. Without
        // this the assertions above would pass on an `update_config` that gave every closure
        // `skein-fleet` regardless of the file — which would refuse nothing and create the wrong
        // fleet.
        fs::write(config_json(), r#"{"fleet_sandbox":"other-fleet"}"#).unwrap();
        assert_eq!(what_the_closure_saw(), "other-fleet");
    }

    /// The exact shape that caused this: valid JSON, the setting the user wanted plainly visible,
    /// and one *other* field serde cannot deserialise.
    const ONE_BAD_FIELD: &str = r#"{
        "box_plugin": false,
        "anthropic_telemetry": "12",
        "ssh_key": "~/.ssh/id_ed25519"
    }"#;

    #[test]
    fn a_config_that_does_not_parse_is_reported_rather_than_silently_defaulted() {
        let _guard = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        fs::write(config_json(), ONE_BAD_FIELD).unwrap();

        // What the old code did, and why it was so hard to see: `box_plugin` reads back its default
        // while the file says the opposite, because one unrelated field discarded the whole object.
        // The setting is written here as the non-default so the discard is visible at all — a
        // fixture agreeing with the default would pass whether or not the file was read.
        assert!(load_config().box_plugin);
        let why = config_error().expect("an unparseable config must be reportable");
        // serde_json names the type and the position rather than the field, so the locator is what
        // makes this fixable — "somewhere in your config" would leave the user no better off than
        // the silence it replaced.
        assert!(
            why.contains("line 3") && why.contains("expected a boolean"),
            "the complaint must locate the failure, not just name the file: {why}"
        );

        env::remove_var("SKEIN_HOME");
    }

    /// The data-loss guard. Before this, `load_config` handed the settings screen a struct full of
    /// defaults and the next POST wrote them back — one toggle in the cockpit replaced every
    /// setting in the file with a default nobody chose, and the file was the only copy.
    #[test]
    fn saving_never_overwrites_settings_skein_could_not_read() {
        let _guard = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        fs::write(config_json(), ONE_BAD_FIELD).unwrap();

        let err = save_config(&Config::default()).expect_err("must refuse, not overwrite");
        assert!(
            err.contains("line 3"),
            "refusing is only useful if it says what to fix: {err}"
        );
        assert_eq!(
            fs::read_to_string(config_json()).unwrap(),
            ONE_BAD_FIELD,
            "the user's settings must still be on disk, byte for byte"
        );

        env::remove_var("SKEIN_HOME");
    }

    /// Two writers, and no update is lost.
    ///
    /// **Counting, not two different fields**, and that distinction is the whole test. The obvious
    /// version — thread A sets the memory, thread B sets the cpus, assert both stuck — passes
    /// against the unlocked code, because each thread writes the same value every round and the
    /// last writer of each field usually happens to be the right one. It was written that way
    /// first, checked against the broken shape, and passed. A test that cannot fail is worse than
    /// no test: it is a claim.
    ///
    /// Incrementing one field is the sensitive form. Every lost interleave is a lost `+1` that no
    /// later round puts back, so the final count is arithmetic rather than a race: with the lock
    /// held across read and write it is exactly `2 * ROUNDS`, and without it, it is not.
    #[test]
    fn two_writers_lose_nothing_between_them() {
        let _g = env_lock();
        let home = tempdir();
        // Bound after `home`, so the pin goes back before the directory it names is removed.
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        save_config(&Config {
            fleet_cpus: "0".into(),
            ..Config::default()
        })
        .unwrap();

        const ROUNDS: usize = 200;
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let hands: Vec<_> = (0..2)
            .map(|_| {
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    for _ in 0..ROUNDS {
                        update_config(|c| {
                            let n: usize = c.fleet_cpus.parse().unwrap_or(0);
                            c.fleet_cpus = (n + 1).to_string();
                            Ok(())
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for h in hands {
            h.join().unwrap();
        }

        assert_eq!(
            load_config().fleet_cpus,
            (ROUNDS * 2).to_string(),
            "updates were lost between two writers"
        );
    }

    /// A first run must not be mistaken for a broken file: there is nothing to protect yet, and
    /// refusing here would mean skein could never write its first config.
    #[test]
    fn an_absent_config_is_not_an_error_and_saves_normally() {
        let _guard = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);

        assert!(config_error().is_none());
        // Saved as the non-default, so this proves a round trip rather than agreeing with a default
        // it never had to read.
        let want = Config {
            box_plugin: false,
            ..Config::default()
        };
        save_config(&want).unwrap();
        assert!(!load_config().box_plugin);
        assert!(config_error().is_none());

        env::remove_var("SKEIN_HOME");
    }

    /// **A config.json from before SKEIN-947 still loads, and keeps every other setting in it.**
    ///
    /// `ssh_key` left `Config`, but files written while it was there still carry it. Two ways to
    /// get that wrong, and each fails an assertion here: a `deny_unknown_fields` on `Config`
    /// fails the whole parse, so `box_plugin` reads back as its default and `config_error`
    /// reports it. A field that came back under the old name would be read again, and nothing in
    /// the struct says so, which is why the serialised form is checked for the name as well.
    #[test]
    fn a_config_that_still_names_an_ssh_key_loads_and_keeps_its_other_settings() {
        let _g = env_lock();
        let home = tempdir();
        // Restored from `Drop`, so a failing assertion below cannot leave `$SKEIN_HOME` pointing at
        // a directory that is gone for the next test in this process.
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        fs::write(
            config_json(),
            r#"{"box_plugin": false, "ssh_key": "~/.ssh/id_ed25519"}"#,
        )
        .unwrap();

        assert!(
            config_error().is_none(),
            "an old config with ssh_key in it no longer parses: {:?}",
            config_error()
        );
        assert!(
            !load_config().box_plugin,
            "the other settings in an old config were dropped because it names ssh_key"
        );
        let written = serde_json::to_string(&load_config()).unwrap();
        assert!(
            !written.contains("ssh_key"),
            "Config carries ssh_key again, and nothing in the fleet can act on it: {written}"
        );
    }

    /// **A config.json or repos.json carrying a retired key still loads, keeps its other settings,
    /// and drops the key at the next write** (SKEIN-1513).
    ///
    /// What would make this fail: `deny_unknown_fields` on `Config` or `Repo`, so the file reads
    /// as unparseable and its settings as defaults.
    #[test]
    fn files_that_still_name_retired_keys_load_and_keep_their_other_settings() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        fs::write(
            config_json(),
            r#"{"box_plugin": false, "confirm_destroy": true, "scope_git_to_repo": false, "seed_gh_secret": true, "sync_gateway_url": "https://old.example", "base_branch": "develop", "default_agent": "claude", "ai_enrichment": true, "review_summaries": false, "review_model": "opus", "git_name": "Pat Person", "git_email": "pat@example.invalid"}"#,
        )
        .unwrap();
        fs::write(
            repos_json(),
            r#"[{"id": "old", "source": "https://example.com/o.git", "store": "/s", "sync_connection": "kept", "sync_gateway_url": "https://old.example"}]"#,
        )
        .unwrap();

        assert!(config_error().is_none(), "{:?}", config_error());
        assert!(!load_config().box_plugin, "the config's settings were lost");
        let repos = crate::repos::load_repos();
        assert_eq!(repos.len(), 1, "the repo list was read as empty");
        assert_eq!(repos[0].sync_connection, "kept");

        save_config(&load_config()).unwrap();
        crate::repos::save_repos(&repos).unwrap();
        for file in [config_json(), repos_json()] {
            let text = fs::read_to_string(&file).unwrap();
            assert!(
                !text.contains("sync_gateway_url")
                    && !text.contains("develop")
                    && !text.contains("confirm_destroy")
                    && !text.contains("scope_git_to_repo")
                    && !text.contains("seed_gh_secret")
                    && ![
                        "default_agent",
                        "ai_enrichment",
                        "review_summaries",
                        "review_model"
                    ]
                    .iter()
                    .any(|k| text.contains(k))
                    && !text.contains("git_name")
                    && !text.contains("git_email"),
                "a retired key was written back to {}: {text}",
                file.display()
            );
        }
    }
}
