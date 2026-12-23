//! A box's placement record, `places/<box>.json` under the skein home: where a box living in the
//! shared sandbox runs, written when its session starts and forgotten when it is destroyed. The
//! path and the format are here; `place::record` writes, reads and sweeps them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The directory of every placement record: `places/`.
pub fn dir(home: &Path) -> PathBuf {
    home.join("places")
}

/// Box `name`'s placement record: `places/<name>.json`. The caller has checked the name.
pub fn record(home: &Path, name: &str) -> PathBuf {
    dir(home).join(format!("{name}.json"))
}

/// The box a file in [`dir`] is the record of, from its file name; `None` for any other file, such
/// as the lock files beside the records. The caller still checks it is a box name.
pub fn name_of(file: &str) -> Option<&str> {
    file.strip_suffix(".json")
}

/// What skein records about a box living in a shared sandbox, written when its session starts.
///
/// A file rather than a lookup, because the namespace's anchor pid is knowable only to whoever
/// launched it, and skein must be able to reach a box after a restart of its own.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaceRecord {
    pub sandbox: String,
    /// The box's tmux server — see `place::Where::Shared::ns_pid` for why it is that process and not
    /// the one that launched it.
    pub ns_pid: u32,
    pub home: String,
    pub tree: String,
    #[serde(default)]
    pub sock: String,
    /// Which *boot of the sandbox* [`Self::ns_pid`] belongs to — its `boot_id`.
    ///
    /// A pid is only a name inside one boot. Cycling the sandbox resets the pid space, so every
    /// anchor recorded before it names a different process afterwards, and entering one would put
    /// skein in whatever now happens to hold that number. A *skein* restart does not do this, which
    /// is the distinction that matters: the record has to outlive skein and must not outlive the
    /// sandbox, and only a stamp can tell those two restarts apart.
    ///
    /// Empty in a record written before this existed. Treated as unverifiable, never as a match.
    #[serde(default)]
    pub generation: String,
    /// Field 22 of `/proc/<ns_pid>/stat`, the process start time.
    ///
    /// Pids recycle *within* a boot, so the generation stamp alone is not enough. Together they are
    /// an identity: generation guards the sandbox cycle, start time guards recycling inside one.
    ///
    /// Zero in a record written before this existed. Treated as unverifiable, never as a match.
    #[serde(default)]
    pub ns_start: u64,
    /// Which launcher and shims this box was started with: `fleet::launcher_revision`, as the
    /// launcher that started it reported it on stdout. What skein decided for the start is
    /// [`Self::born`]'s.
    ///
    /// Recorded because it is unreadable afterwards. `install_launcher` refreshes the script in the
    /// sandbox at every start and every heal, so the copy on disk says what the NEXT box will get
    /// and says nothing about the ones already running — and a box keeps its namespace for as long
    /// as it lives. Found the hard way: a box reporting itself ordinary, with `/boxes/` fully
    /// listed and a live `$SSH_AUTH_SOCK`, because it started the day before the cover did.
    ///
    /// Empty where no launcher answered — a record written before this field, a launcher older than
    /// the line that prints it, or a `skein start` of a box already running by a skein that wrote
    /// this over as empty (until SKEIN-2061). All three mean the same thing and it is not
    /// "current": the honest reading is *unknown*, and unknown is reported as an older cover,
    /// because the one direction that must never be guessed is this one.
    #[serde(default)]
    pub launcher: String,
    /// What the launcher said about this box's memory ceiling — `capped <limits>`, or `uncapped`
    /// with the reason it could not be.
    ///
    /// Recorded because, before it was, a box with no ceiling looked exactly like a box with one
    /// on every surface skein has — while being the box that can take the whole fleet down with a
    /// runaway build, which is what the launcher's own comment says the ceiling is there to stop.
    /// A start copies it from the `limits.state` the launcher leaves in the box's host state
    /// directory (`fleet::ceiling_said`, SKEIN-1518 slice 5), which a covered box cannot
    /// write.
    ///
    /// Empty where no launcher answered. Read as *unknown*, never as *capped*.
    #[serde(default)]
    pub ceiling: String,
    /// Whether this box was BORN scoped to its own repository on GitHub — its start's
    /// `fleet::BoxSpec` says so for every box since SKEIN-1518 — or holding the fleet-wide credential (`fleet`), which a launcher from before
    /// that scope was removed (SKEIN-1643) could start a box with; every box starts scoped now, so
    /// `fleet` is a running box that has not restarted since. The rest of the start-time
    /// decisions travel the same way and for one reason: each is a switch in skein's configuration
    /// whose effect a start builds once, and flipping it changes not one byte of
    /// `box-session.sh`, so `fleet::launcher_revision`, which hashes that file, cannot see it. A
    /// running box keeps what it started with until it restarts, and the host can only say so if
    /// the start recorded what it gave (SKEIN-1331). `None` for each is a start too old to say, read as
    /// neither answer, and left alone rather than asked to restart. Every start keeps them in
    /// [`Self::born`] too, which is what "restart to apply" reads; this, [`Self::exposure`] and
    /// [`Self::versions`] stay for the rows and the depot, which read one fact.
    #[serde(default)]
    pub scoped: Option<bool>,
    /// The mount cover the box was born under: `covered`, `workshop` or `uncovered` —
    /// `fleet::Exposure::spelled` of the cover its spec named (`fleet::BoxSpec::exposure`).
    #[serde(default)]
    pub exposure: Option<String>,
    /// Whether Claude Code's built-in telemetry plugin was allowed in a box started before
    /// [`Self::born`], which keeps it now. No start writes it.
    #[serde(default)]
    pub telemetry: Option<bool>,
    /// Whether this box's session was put behind the signal wall at start (SKEIN-1901, the wall is
    /// SKEIN-1898): `scoped`, `unscoped <why>`, or `workshop` — `fleet::signals_said`, what the
    /// start left in the box's host state. An unscoped box can signal skein and every other
    /// box, and the start's sentence about it went to a stderr nobody reads (SKEIN-846), so this
    /// is the one place it is kept. `None` is a start too old to say, read as neither answer.
    #[serde(default)]
    pub signals: Option<String>,
    /// The depot entries this box was given at start: each agent CLI's version and its Rust
    /// toolchains, as its spec named them (`fleet::BoxSpec::versions`, SKEIN-1372, SKEIN-1518).
    /// Each entry is immutable, so this is what the box runs until it restarts. A component absent
    /// from the map is one the box runs the sandbox's own copy of. `None` is a record from before
    /// skein kept this, read as neither current nor stale, as [`Self::scoped`] is.
    #[serde(default)]
    pub versions: Option<std::collections::BTreeMap<String, String>>,
    /// Which kit provisioned this box at its start — `fleet::kit_revision` of the provisioning
    /// script and the helpers it runs, as this build installed them beside the launcher
    /// (SKEIN-1327).
    ///
    /// The kit runs once per start, inside the box, and nothing re-runs it while the box lives —
    /// an agent-only restart does not — so a release that changes only the kit reaches new boxes
    /// and no running one, and `fleet::launcher_revision`, which hashes `box-session.sh`, cannot
    /// see it. Written by the host rather than reported by the box: skein installs the kit in the
    /// same step that starts the box, so what it installed is what the start ran. `None` is a
    /// record from before this field, read as neither answer, as [`Self::scoped`] is.
    #[serde(default)]
    pub kit: Option<String>,
    /// What this box was started with ([`BornAs`], SKEIN-1518). `None` is a box started before
    /// this field, or one whose record a `skein start` wrote over while it ran (until SKEIN-2061);
    /// `fleet::why_cover_is_stale` then reads the fields that were kept before it.
    #[serde(default)]
    pub born: Option<BornAs>,
    /// The walls of a box started before [`Self::born`]: what `fleet::walls::cover` was given, and
    /// the lines it rendered. No start writes it now. `None` is read as neither answer, as
    /// [`Self::scoped`] is.
    #[serde(default)]
    pub walls: Option<WallsBorn>,
    /// Why this box exists — see [`Purpose`].
    ///
    /// Recorded here rather than derived, because nothing else on the host can answer it: a box
    /// skein opened to review a pull request has the same checkout, the same store and the same
    /// session as one a person made, and the intention behind it survives only if it is written
    /// down at the moment it is acted on.
    ///
    /// Absent ⇒ [`Purpose::Manual`], which is a fact about the past rather than a guess: every
    /// record written before this field was written by a skein that made boxes only when asked.
    ///
    /// **No constructor, and the derived `Default` carries the fixtures.** Adding this field found
    /// nineteen struct literals that build a record, eighteen of them test fixtures with no opinion
    /// about any of it; a constructor taking every field would have been the same nineteen edits
    /// under another name, and one taking only the purpose would leave the other nine fields
    /// positional. So the fixtures now end at `..Default::default()` and the next field added here
    /// costs them nothing — while the ONE site that actually decides, `fleet::start_box_inner`,
    /// names the variant out loud precisely so a new purpose cannot arrive there by default.
    #[serde(default, deserialize_with = "purpose_or_manual")]
    pub purpose: Purpose,
}

/// Everything one box's start is given, decided before it runs.
///
/// Fields are the start's inputs in skein's own types; `fleet::BoxSpec::render` is the one place
/// they become the environment and the words the start reads. `Default` is a spec with nothing in it,
/// which a test fills in field by field.
///
/// **Here and not in `fleet`** because the placement record keeps the one a box was started with
/// ([`BornAs`]), and `state` does not depend on `fleet`, which decides it (`fleet::spec`).
///
/// **No field holds a credential, only where one is or what it is for**: this is written to a file.
/// A value of the environment a start inherits is never here, only its name ([`Self::inherits`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxSpec {
    /// The skein that runs the start, `skein box-start --launch`, in front of the launcher
    /// (`fleet::boxstart::box_start_bin`).
    pub start_bin: String,
    /// The workshop box: exempt from the mount cover by a switch somebody threw. Already `false`
    /// for a visiting box, which is never the workshop box whatever the switch says.
    pub privileged: bool,
    /// A box running another machine's job (SKEIN-1742): no login, no keys, no gateways.
    pub visiting: bool,
    /// The host mounts the box is covered from, one per line (`fleet::mount_manifest`). Empty when skein
    /// could not name this box's repository, which is what leaves a box uncovered.
    pub mounts: String,
    /// This box's repository store, bound back through the cover. Empty with no repository.
    pub store: String,
    /// The master copy of a repo that lives only on this machine (SKEIN-1660), else empty.
    pub master: String,
    /// Whether Claude Code's built-in telemetry plugin may run in this box (SKEIN-1225).
    pub telemetry: bool,
    /// The repository this box may write on GitHub, `owner/name`, or empty.
    pub repo: String,
    /// The sandbox this box lives in, for sentences about it.
    pub fleet_name: String,
    /// The depot entries this box is given, by key: each agent CLI and its Rust toolchains
    /// (SKEIN-1372), only ones the depot holds in a shape a box can be given
    /// (`versions::wanted_versions`). The start binds what this names.
    pub versions: std::collections::BTreeMap<String, String>,
    /// The kinds of project the repo is, when they can be told (SKEIN-1373).
    pub kinds: Option<String>,
    /// The repo tools area this box gets, by repo id (`fleet::tools_area_id`): its repo's, or a visiting
    /// box's repo's. Empty for a box with no area.
    pub tools: String,
    /// `$SKEIN_FLEET_ROOT`, which every box's root and the fleet's `.skein` are under.
    pub fleet_root: String,
    /// The sandbox user's `HOME`, the sandbox's runtime directory and its shell-environment file:
    /// where the walls put the peer network, the `/run` cover and the `.sh` cover (slice 8b).
    pub home: String,
    pub runtime_dir: String,
    pub shell_env_file: String,
    /// The box's own root, pidfile and host state directory.
    pub root: String,
    pub pidfile: String,
    pub state: String,
    /// The box's cgroup ceiling, the fleet's shared ceilings, and its guarantees.
    pub limits: String,
    pub fleet_limits: String,
    pub guarantees: String,
    /// The cgroup tree every write a start makes is under (SKEIN-1842).
    pub cgroup_root: String,
    /// The boxes' cgroup below it (`fleet::boxes_cgroup_rel`, SKEIN-2020).
    pub boxes_cgroup: String,
    /// Where this box's agent keeps its model scratch: the sandbox user's `HOME` joined to
    /// `fleet::MODEL_SCRATCH`, or empty when there is no `HOME` to join it to. See
    /// `BoxSpec::identity_env`.
    pub model_scratch: String,
    /// The names this box inherits from the environment of whatever starts it (`fleet::inherits`);
    /// everything else is removed in front of the start. Empty, as in `Default`, inherits
    /// nothing.
    pub inherits: Vec<String>,
    /// Whether the box's "GitHub through the broker" switch is on (`ghbroker::on_for`), whether or
    /// not there was a broker to send it to ([`Self::gh_broker`]): what [`Self::inherits`] leaves out
    /// follows the switch.
    pub brokered: bool,
    /// The GitHub broker this box goes through (SKEIN-2002), as `<port> <broker dir>`, or empty
    /// when the fleet has started none (`fleet::gh_broker`). The start reads the box's key and the CA from the
    /// directory, outside the box, so neither is on this command line.
    pub gh_broker: String,
}

/// **What a box was started with, kept so a later skein can say what a restart would change**
/// (`fleet::why_cover_is_stale`, SKEIN-1518): the spec, and the two parts of the start that skein
/// works out from the spec alone. A later skein works those out again from this same spec, so a
/// difference is a change in skein's code; a difference between this spec and the one it would
/// start the box with now is a change in what skein was told.
///
/// Written by the host from what it decided, never from anything the box said, and `places/` is
/// under skein's home, which a covered box cannot open (`tests/isolation_bwrap/homewalls.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BornAs {
    pub spec: BoxSpec,
    /// Its walls, as `SKEIN_BOX_WALLS` gave them to the start (`fleet::BoxSpec::walls`).
    pub walls: String,
    /// The environment skein sets in the box, name and value (`fleet::BoxSpec::environment`). What
    /// the start works out in the sandbox is not here (`place::SESSION_NAMES`' `held` names), and
    /// one of those is the GitHub broker's address with the box's key in it.
    #[serde(default)]
    pub environment: std::collections::BTreeMap<String, String>,
}

/// **The walls of a box started before [`BornAs`] was kept** (SKEIN-1518, slice 8): the inputs
/// `fleet::walls::cover` was given and the lines it rendered. Read for such a box, and written by
/// nothing now; it goes once no running box was started that long ago.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallsBorn {
    pub fleet_root: String,
    pub root: String,
    pub state: String,
    pub mounts: String,
    pub store: String,
    pub master: String,
    pub privileged: bool,
    pub visiting: bool,
    pub home: String,
    pub runtime_dir: String,
    pub shell_env_file: String,
    /// `SKEIN_BOX_WALLS` as the start was handed it.
    pub rendered: String,
}

/// Why a box exists: a person asked for it, or skein started it to do a job of its own.
///
/// **An enum and not a `bool`.** One bit ("managed or not") is all the board needs today, and a
/// `bool` would carry it. The bit is not the question, though — about a box skein started, the very
/// next question is always *managed for what*, and that answer is what decides how it is announced,
/// what skein may do to it unasked, and when it is finished (a visiting box is done when its job
/// is; a box a person made is never done). A `bool` widened later
/// means a wire break on every surface that reads it, and there are three; a variant added here is
/// a variant. Callers that only want the bit ask [`Self::managed`].
///
/// The variant name is what lands on disk (`"purpose": "visiting"`), so an unrecognised one is a
/// record a *newer* skein wrote — which is why reading it is lenient rather than an error. A
/// placement record that will not parse is a box skein can no longer reach, and downgrading skein
/// must not strand the boxes it left running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// A person made this box and drives it. Every box on every fleet today, and the reading for
    /// every record written before this field existed — the only one that can be right, since a
    /// skein that wrote no purpose was a skein that only made boxes for people.
    #[default]
    Manual,
    /// skein made this box to run another machine's heavy job (SKEIN-1742,
    /// `docs/designs/jobs-on-another-machine.md`, "The visiting box"): no agent, no store, no
    /// token, login, `~/shared` or Docker. `repos::visiting` says whose it is.
    Visiting,
}

impl Purpose {
    /// The word for this purpose in a sentence a person reads.
    ///
    /// Separate from the serde name on purpose, though they agree today: what lands on disk is a
    /// wire format and must not drift, while what a refusal says is prose and may be improved. The
    /// caller that needs it is `fleet::start_box_inner`'s collision guard, which has to name both
    /// what is already there and what was asked for — "already a manual box, and this would start
    /// it as a visiting one" is a sentence somebody can act on; two enum variants printed with
    /// `{:?}` is not.
    pub fn spelled(self) -> &'static str {
        match self {
            Purpose::Manual => "manual",
            Purpose::Visiting => "visiting",
        }
    }
}

/// A purpose skein does not recognise reads as [`Purpose::Manual`], never as a parse failure.
///
/// The `#[serde(default)]` beside this covers the absent field — the 13 records already on disk.
/// This covers the other direction: a record written by a later skein with a purpose this one has
/// never heard of. Both are the same judgement, that an unreadable placement record costs a
/// reachable box, and neither is worth that.
fn purpose_or_manual<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Purpose, D::Error> {
    Ok(match String::deserialize(de) {
        Ok(word) => serde_json::from_value(serde_json::Value::String(word)).unwrap_or_default(),
        Err(_) => Purpose::default(),
    })
}
