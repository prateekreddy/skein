// Settings → Update (SKEIN-1724): skein's own build, and the versions boxes start on.
//
// What the pane decides, here so it can be called: which revisions disagree, how a revision is cut, what a
// refused token or a refused restart says, when a quiet log counts as no progress, and which
// version rows offer a press. The page (src/web/next/update.js) fetches, polls and draws.
//
// The routes: GET `/api/update` (`update::Reading`), GET `/api/update/release`, POST `/api/update/start`, GET
// `/api/update/log?from=`, POST `/api/update/cancel {run}`, GET and POST `/api/update/restart`, POST
// `/api/update/rollback {to}`, POST `/api/update/seal {to}`, GET
// `/api/fleet/versions`, POST `/api/fleet/versions/rollout {component, entry}` and
// `/api/fleet/versions/clean {kind, names}`.

// Every sentence the pane puts in front of a person, in one place, so it can be read as a whole.
export const UPD_WORDS = {
  noCheckout: "No checkout to build from: this skein was not installed by bootstrap.",
  noRemote: why => `Could not ask GitHub: ${why || "no reason recorded"}.`,
  behind: "A newer skein is on GitHub.",
  restartable: "A newer build is installed than the one answering this page. Restart to run it.",
  unbuilt: "The running binary is not the checkout beside it: a build that did not finish, or one from an edited tree.",
  newest: "This is the newest skein.",
  // A newer release (SKEIN-2187), with the way to it: skein itself is updated on this page, and the
  // VM it runs in by a command on the host.
  released: {
    note: version => `${version} is out`,
    out: version => `skein ${version} is out.`,
    skein: "Press Update skein, below, to get it.",
    machine: "The VM skein runs in is older. Run this on your host to update it:",
    both: "Press Update skein, below, to get it. The VM skein runs in is older as well: when that is done, run this on your host to update it.",
    ends: "The VM restarts, so everything running in your boxes ends; their files and chats are kept.",
  },
  onEarlier: "The cockpit is on an earlier build than the checkout beside it, as the line below says.",
  // The last update's build never answered and the doorway started the one before it (SKEIN-1869).
  // Said until an install succeeds, which removes `release-state`. The build from before releases
  // were kept has no revision to name it by, so it gets a sentence without the slot.
  fellBack: (failed, serving) => `The last update's build, ${failed}, did not start, so the cockpit is on the build before it, ${serving}.`,
  fellBackToBefore: failed => `The last update's build, ${failed}, did not start, so the cockpit is on the build that was installed before it.`,
  fellBackWhy: why => `The doorway gave up on it because ${why}. What it printed is in skein's server.log. Press Update skein to try it again.`,
  // A person's Roll back (SKEIN-1877): said until they roll forward or an install succeeds, both of
  // which remove `release-state`. Distinct from the fall-back above, which the doorway did by itself.
  rolledBack: (serving, left) => `Rolled back by you: the cockpit is on ${serving}, the build before ${left}.`,
  rolledBackToBefore: left => `Rolled back by you: the cockpit is on the build that was installed before ${left}.`,
  rolledBackWhy: "Roll forward runs the newer build again. Update skein installs the newest from GitHub.",
  // An update whose build answered and whose new doorway did not (SKEIN-1886): bootstrap.sh put the
  // doorway from before back. Said until an install succeeds or a roll, which replace `release-state`.
  doorwayRestored: build => `The last update's new doorway did not start, so the cockpit kept the doorway from before it. The new build, ${build}, is serving.`,
  doorwayRestoredWhy: "What the new doorway printed is in skein's server.log. Press Update skein to try it again.",
  // Server new, boxes old (SKEIN-1557): running boxes still on the launcher or setup scripts of the
  // build before, which only a restart of the whole box replaces. After a roll back the cockpit is
  // the older build, so the sentence does not call it new.
  boxesOld: names => `The cockpit is on the new build, but ${updBoxCount(names.length)} still ${names.length === 1 ? "runs" : "run"} as the build before it started ${names.length === 1 ? "it" : "them"}: ${names.join(", ")}.`,
  boxesOldRolled: names => `${updBoxCount(names.length)} started under a different build from the one the cockpit is on now: ${names.join(", ")}.`,
  boxesOldWhy: "A box picks up a build's launcher, setup scripts and agent tools only when it restarts. Restart them all here, or open one and press Restart; until then it keeps working as it is.",
  rollBack: "Roll back",
  rollForward: "Roll forward",
  askRollBack: b => `Roll back to ${b}? The cockpit restarts on it behind the same port, and this page reconnects by itself. Roll forward brings this build back.`,
  askRollBackToBefore: "Roll back to the build that was installed before this one? The cockpit restarts on it behind the same port, and this page reconnects by itself. Roll forward brings this build back.",
  askRollForward: b => `Roll forward to ${b}? The cockpit restarts on it behind the same port, and this page reconnects by itself.`,
  rollFailed: why => `Could not roll: ${why}`,
  // The sealing rule (TARGET.md 1c): an update that changes how skein keeps its data holds the
  // change back until the person seals it, so the build before can still open the data. From
  // `/api/update`'s `seal`; said only while there is something to seal.
  sealHeld: changes => `This update holds back ${changes.length === 1 ? "a change" : `${changes.length} changes`} to how skein keeps your data: ${changes.join("; ")}.`,
  sealWhy: "Until you seal it, skein keeps writing what the build before reads, so Roll back stays safe. Seal it once you are happy with this build.",
  seal: "Seal update",
  askSeal: "Seal this update? It is one way: skein makes the changes above, and from then on the build before cannot open your data, so rolling back to it stops working.",
  sealed: "Sealed. The build before can no longer open your data.",
  sealFailed: why => `Could not seal: ${why}`,
  rows: {
    running: "the binary answering this page",
    dirty: "built from an edited tree",
    source: "what a rebuild would compile",
    installed: "the build on disk, which a restart would run",
  },
  unknown: "unknown",
  // GitHub refused the token the check ran on, and the check asked again without it (SKEIN-1172);
  // by where that token came from (SKEIN-1179), because only some are replaced in the cockpit.
  // `set` is the host command that sets $GH_TOKEN, from `/api/update`, or nothing where there is none.
  tokenRefused: (source, set) => ({
    env: `GitHub refused the token in $GH_TOKEN, so the check asked without it. Set a new one where skein-server gets its environment${set ? ` (${set} on your host)` : ""}, then restart skein.`,
    repo: "GitHub refused the token you stored for this repository, so the check asked without it. Replace it under Settings → GitHub identities.",
    read: "GitHub refused your read token, so the check asked without it. Replace it under Settings → GitHub identities → Read-only token.",
    gh: "GitHub refused the gh login of the fleet sandbox skein runs in, so the check asked without it. Run gh auth login again in that sandbox's own shell (not in a box, whose home is its own), then restart skein.",
  })[source] || "GitHub refused your stored token, so the check asked without it. Replace it under Settings → GitHub identities.",
  update: "Update skein",
  updating: "Updating…",
  starting: "Starting…",
  updateSays: "Fetches, rebuilds in the sandbox and restarts the cockpit. It takes minutes, and this page reconnects by itself.",
  startFailed: why => `Could not start the update: ${why}`,
  updated: "skein is updated.",
  // After what happened, `updated` or `nowRunning`.
  reloading: did => `${did} Reloading…`,
  reloadHeld: did => `${did} This page has not reloaded by itself, because a reload drops anything typed or picked here and not sent or saved.`,
  reload: "Reload",
  failed: "The update failed. The log says where.",
  stalled: mins => `No progress: nothing has been written to the update log for ${mins} minutes.`,
  stalledWhy: "It may be waiting on a network that has stopped answering, or on one long build step. The log's last lines are below.",
  cancelCost: "Cancel stops this update where it is. If it had not yet installed the new build, the skein you are running is unchanged. Either way you can press Update skein again.",
  cancel: "Cancel update",
  cancelling: "Cancelling…",
  cancelled: "You cancelled the update. The log below shows where it stopped; press Update skein to try again.",
  cancelFailed: why => `Could not cancel the update: ${why}`,
  restart: "Restart on new build",
  restartSays: "Restarts the cockpit behind the same port. This page reconnects by itself in a few seconds.",
  restarting: "Restarting…",
  waiting: want => `Restarting on ${want}. Waiting for it to answer…`,
  nowRunning: build => `Now running ${build}.`,
  noDoorway: h => h && h.doorway
    ? `Not restarted: the doorway (pid ${h.doorway}) holds port ${h.port}, but this server (pid ${h.server}) is not the one behind it, so a reload would replace a different process. Stopping this one takes this page down until something starts the installed build in its place:`
    : `Not restarted: no skein doorway holds port ${h && h.port}, so this server (pid ${h && h.server}) was started some other way and a reload would not replace it. Stopping it takes this page down until something starts the installed build in its place:`,
  didNotTake: (h, want, secs) => h
    ? `The restart did not take: after ${secs} seconds this page is still served by ${h.build} (pid ${h.server}), not ${want}. ${h.doorway ? `The doorway (pid ${h.doorway}) holds port ${h.port}.` : `No skein doorway holds port ${h.port}.`} What the doorway says is here:`
    : `The restart did not take: nothing has answered this page for ${secs} seconds. The doorway should be starting ${want}; what it says is here:`,
  // What leaving the `kill` line unrun leaves (SKEIN-452): the third part of a proposed command.
  noDoorwayDeclined: h => `If you don't: this server (pid ${h && h.server}) goes on serving this page on the build it runs now, and the installed build waits until this server next stops. Nothing breaks.`,
  restartFailed: why => `Could not restart: ${why}`,
  // The fleet's versions (SKEIN-1372). Claude Code rolls out by itself above its floor (SKEIN-1617),
  // so it offers no Roll out (SKEIN-1655); a Rust toolchain changes only when Roll out is pressed.
  versions: "Agent versions",
  title: c => c === "rust" ? "Rust toolchain" : `${c} CLI`,
  current: e => `New boxes start on ${e}.`,
  none: (c, floor) => c === "rust"
    ? "Nothing rolled out: boxes use the toolchain the sandbox was set up with."
    // No box runs a CLI that was not rolled out (SKEIN-1382): the first box's start makes one.
    : floor
      ? `Nothing rolled out yet: the next box to start fetches ${c} ${floor}, tests skein's mod against it and rolls it out first.`
      : `Nothing rolled out yet: the next box to start fetches ${c}, tests it and rolls it out first.`,
  // A rollout the fleet's store no longer holds (SKEIN-1516): no start can hand a box that entry,
  // so the pane says what a start does instead, as `none` does.
  missing: (c, e, floor) => `${e} is rolled out, but the fleet's store no longer holds it, so no box can be given it. ` + (c === "rust"
    ? "Boxes use the toolchain the sandbox was set up with until a toolchain is rolled out again."
    : floor
      ? `The next box to start fetches ${c} ${floor}, tests skein's mod against it and rolls it out first.`
      : `The next box to start fetches ${c}, tests it and rolls it out first.`),
  // A toolchain whose fetch failed (SKEIN-1416). skein tries again by itself, so no step is
  // offered. "Add" because the fleet's first default is a copy of the sandbox's own, not a download.
  failedFetch: (e, when) => `Could not add ${e} to the fleet's store. skein tries again by itself ${when}.`,
  trySoon: "soon",
  tryIn: (n, unit) => `in about ${n} ${unit}${n === 1 ? "" : "s"}`,
  failedNoReason: "It gave no reason.",
  upstream: v => `Newest on npm: ${v}.`,
  floor: (c, v) => `${c} ${v} is the floor: the oldest version boxes may run, and the one CI checks skein's mod against. Each newer version that passes skein's own test of the mod rolls out by itself, and boxes move onto it when idle. Moving the floor is a change to src/claude-code.version, checked in CI first.`,
  rollout: "Roll out",
  remove: "Remove",
  keep: "Cancel",
  askRollout: e => `Roll out ${e}? Boxes started from now run it. Running boxes keep their version until they are idle, then restart onto it with their conversation reopened.`,
  askRemove: e => `Remove ${e}? No box uses it, and it is not the current version or the one kept for rollback.`,
  rolled: e => `Rolled out ${e}.`,
  removed: (e, size) => `Removed ${e} (${size}).`,
  rolloutFailed: (e, why) => `Could not roll out ${e}: ${why}`,
  removeFailed: (e, why) => `Could not remove ${e}: ${why}`,
  typescriptTitle: "TypeScript",
  typescript: (e, published) => `skein's mod is type-checked with ${e} before a claude version can be rolled out. `
    + (published ? "It is in the fleet's store." : "Not fetched yet: claude versions are tested once skein has it.")
    + " Moving it is a change to src/typescript.version, checked in CI first.",
};

// Which of the revisions disagree, as one sentence and its tone. The order matters: "there is a
// newer skein" is what somebody opened this for, and "the binary is not its checkout" is a rarer,
// different thing that must not be phrased as the same one. Not knowing the remote is never
// being behind: a verdict that read it so would light the button on a fleet that is current.
export function updVerdict(u) {
  u = u || {};
  if (!u.source) return { tone: "", text: UPD_WORDS.noCheckout };
  if (u.behind) return { tone: "behind", text: UPD_WORDS.behind };
  if (u.restartable) return { tone: "warn", text: UPD_WORDS.restartable };
  if (!u.remote) return { tone: "", text: UPD_WORDS.noRemote(u.why) };
  // On the build before, by a fall-back or a person's roll back: the checkout is the newer build,
  // so "a build that did not finish" would be a wrong guess at why they differ (SKEIN-1877).
  if (u.unbuilt && u.release && /^rolled-back/.test(u.release.state || "")) return { tone: "warn", text: UPD_WORDS.onEarlier };
  if (u.unbuilt) return { tone: "warn", text: UPD_WORDS.unbuilt };
  return { tone: "ok", text: UPD_WORDS.newest };
}

// The line about a newer release, from `/api/update/release` (`released::Released`), or null while
// nothing here is older than the latest: `note` for the rail, `text`, and the host's command with
// what running it ends.
export function updReleased(r) {
  if (!r || !r.version || !(r.skein || r.machine)) return null;
  const w = UPD_WORDS.released;
  return {
    note: w.note(r.version),
    text: `${w.out(r.version)} ${!r.machine ? w.skein : r.skein ? w.both : w.machine}`,
    cmd: r.machine || "",
    ends: r.machine ? w.ends : "",
  };
}

// The lasting line for an update whose build never answered, from `/api/update`'s `release`
// (`state::release::Shown`): `{ text, why }`, or null when the cockpit did not fall back. Only
// `rolled-back` is said here: with `stopped` nothing serves this page, and the doorway's own page
// says it. `before-releases` is the release name bootstrap.sh gives an install from before releases
// were kept, whose build has no revision to put in the slot.
export function updFellBack(r) {
  if (!r || r.state !== "rolled-back") return null;
  const failed = r.failed_build || r.failed || UPD_WORDS.unknown;
  const text = r.serving === "before-releases"
    ? UPD_WORDS.fellBackToBefore(failed)
    : UPD_WORDS.fellBack(failed, r.serving_build || r.serving || UPD_WORDS.unknown);
  return { text, why: r.failed_why ? UPD_WORDS.fellBackWhy(r.failed_why) : "" };
}

// The lasting line for a person's Roll back, from `/api/update`'s `release` (`state::release::Shown`
// with `state` `rolled-back-by-person`): `{ text, why }`, or null when they did not roll back.
// `serving` is the build they went back to and `previous` the newer one they left.
export function updRolledBack(r) {
  if (!r || r.state !== "rolled-back-by-person") return null;
  const left = r.previous_build || r.previous || UPD_WORDS.unknown;
  const text = r.serving === "before-releases"
    ? UPD_WORDS.rolledBackToBefore(left)
    : UPD_WORDS.rolledBack(r.serving_build || r.serving || UPD_WORDS.unknown, left);
  return { text, why: UPD_WORDS.rolledBackWhy };
}

// The lasting line for an update whose new doorway did not start, from `/api/update`'s `release`
// (`state::release::Shown` with `state` `doorway-restored`, `fleet::DOORWAY_RESTORED`): `{ text, why }`,
// or null when the doorway was not put back. `serving` is the new build, which is answering.
export function updDoorwayRestored(r) {
  if (!r || r.state !== "doorway-restored") return null;
  return { text: UPD_WORDS.doorwayRestored(r.serving_build || r.serving || UPD_WORDS.unknown), why: UPD_WORDS.doorwayRestoredWhy };
}

// "1 running box", "3 running boxes"; capitalised, since the roll back's sentence starts with it.
function updBoxCount(n) {
  return `${n} running ${n === 1 ? "box" : "boxes"}`;
}

// Which `stale` keys an update moves (`fleet::why_cover_is_stale`): the launcher, the kit
// and the tools its agent's session runs. The others are settings a person changed, which the box's own
// header says.
const UPD_BOX_KEYS = ["launcher", "kit", "plugin"];

// The lasting line for server new, boxes old (SKEIN-1557), from `/api/boxes` and `/api/update`'s
// `release`: `{ text, why, names }`, or null when every running box is on this build's launcher,
// kit and tools. A box the board reads `cover: "older"` is running (`board::BoxView::cover`), and an older
// cover with no keys is an older launcher, as the box header reads it (`boxHeadState`).
export function updBoxesOld(boxes, release) {
  const names = (Array.isArray(boxes) ? boxes : [])
    .filter(b => b && b.cover === "older" && typeof b.name === "string")
    .filter(b => !(b.stale || []).length || (b.stale || []).some(k => UPD_BOX_KEYS.includes(k)))
    .map(b => b.name)
    .sort();
  if (!names.length) return null;
  const rolled = /^rolled-back/.test((release && release.state) || "");
  return { text: rolled ? UPD_WORDS.boxesOldRolled(names) : UPD_WORDS.boxesOld(names), why: UPD_WORDS.boxesOldWhy, names };
}

// The Roll back button, from `/api/update`'s `skein`: `{ to, label, ask }` — `to` the release the
// press names to the server, `label` the button, `ask` its confirmation — or null when none is
// offered. None without a `previous` release, and none while the doorway's own fall-back stands:
// `previous` is then the build that did not start, and the line above it says to press Update.
// After a person's roll back, `previous` is the newer build, so the same button rolls forward.
export function updRoll(u) {
  const p = u && u.previous;
  if (!p) return null;
  const state = u.release && u.release.state;
  if (state === "rolled-back" || state === "stopped") return null;
  if (state === "rolled-back-by-person") {
    return { to: p.name, label: UPD_WORDS.rollForward, ask: UPD_WORDS.askRollForward(p.build || p.name) };
  }
  const ask = p.name === "before-releases" ? UPD_WORDS.askRollBackToBefore : UPD_WORDS.askRollBack(p.build || p.name);
  return { to: p.name, label: UPD_WORDS.rollBack, ask };
}

// A refused press's `{ tone, text }`. One with a `code` is the server's whole sentence, and quiet when
// there was nothing to do; any other is a failure, whose reason `failed` puts in words.
function updSaidWhy(r, failed) {
  const quiet = r.code === "nothing-newer" || r.code === "nothing-to-roll-to";
  return { tone: quiet ? "" : "warn", text: r.code ? r.error : failed(r.error || "no reason given") };
}

// What a refused roll says, as `updRestartRefused` does for a restart: `{ tone, text, cmd, declined }`.
// A refusal for want of a doorway is the restart's, for the restart's reason.
export function updRollRefused(r) {
  r = r || {};
  if (r.code === "no-doorway") return updRestartRefused(r);
  return { ...updSaidWhy(r, UPD_WORDS.rollFailed), cmd: "", declined: "" };
}

// The seal card, from `/api/update`'s `seal` (`{to, changes}` or null): `{ to, text, why, ask }`,
// `to` the schema the press names to the server, or null when there is nothing to seal.
export function updSeal(seal) {
  if (!seal || !seal.to || !Array.isArray(seal.changes) || !seal.changes.length) return null;
  return { to: seal.to, text: UPD_WORDS.sealHeld(seal.changes), why: UPD_WORDS.sealWhy, ask: UPD_WORDS.askSeal };
}

// What a seal press said: `{ tone, text }`.
export function updSealSaid(r) {
  r = r || {};
  if (r.ok) return { tone: "ok", text: UPD_WORDS.sealed };
  return updSaidWhy(r, UPD_WORDS.sealFailed);
}

// A revision cut to twelve characters by cutting the sha, never the string: `git describe --dirty`
// appends a marker, and a blind cut turned `89cf36b-dirty` into `89cf36b-dirt`. The marker is said in
// words by the row, so it is dropped here. "" for no revision.
export function updRev(r) {
  if (!r) return "";
  const s = String(r);
  return (s.endsWith("-dirty") ? s.slice(0, -"-dirty".length) : s).slice(0, 12);
}

// Seconds the log has gone unwritten, from one `/api/update/log` reading, while that counts as no
// progress: the server's `stalled` decides, never a clock here, and a run that ended is not stalled.
export function updQuiet(r) {
  return r && r.stalled && !r.done ? Number(r.quiet) || 0 : 0;
}
// The quiet as whole minutes, never under five (the server's threshold).
export function updStalledMinutes(quiet) {
  return Math.max(5, Math.floor((Number(quiet) || 0) / 60));
}

// What a refused restart says: `{ tone, text, cmd, declined }`, `cmd` a command to copy when there
// is one and `declined` what leaving it unrun leaves, "" when there is no command.
export function updRestartRefused(r) {
  r = r || {};
  if (r.code === "no-doorway") {
    const cmd = r.holder ? `kill ${r.holder.server}` : "";
    return { tone: "warn", text: UPD_WORDS.noDoorway(r.holder), cmd, declined: cmd ? UPD_WORDS.noDoorwayDeclined(r.holder) : "" };
  }
  return { ...updSaidWhy(r, UPD_WORDS.restartFailed), cmd: "", declined: "" };
}

// One version's state, in words.
export function updVersionStatus(e) {
  if (e.current) return "current";
  if (e.previous) return "kept for rollback";
  if (!e.tested) return "not tested yet";
  return e.tested.ok ? "passed its tests" : "failed its tests";
}

// When skein next tries a failed fetch, in words: `at` in epoch seconds, `now` in milliseconds. A
// time that has come is "soon", because the try waits for the next pass and for other fetches.
export function updNextTry(at, now) {
  const mins = Math.ceil(((Number(at) || 0) - now / 1000) / 60);
  if (mins <= 0) return UPD_WORDS.trySoon;
  return mins < 90 ? UPD_WORDS.tryIn(mins, "minute") : UPD_WORDS.tryIn(Math.round(mins / 60), "hour");
}

// `/api/fleet/versions` as what the pane draws: each component with anything to say, its rows
// newest first, and on each row whether Roll out and Remove are offered, and each toolchain whose
// fetch failed with what the failure said and when skein tries again. Roll out: never for a
// component that rolls out by itself or for the current version, and for an agent CLI only one that
// passed its tests. Remove: whatever the server says is removable, which it checks again.
export function updVersionView(view, now = Date.now()) {
  const comps = view && Array.isArray(view.components) ? view.components : [];
  const components = comps.filter(c => (c.entries || []).length || c.current || c.missing || (c.failed || []).length).map(c => ({
    component: c.component,
    kind: c.kind,
    title: UPD_WORDS.title(c.component),
    line: (c.current ? UPD_WORDS.current(c.current) : c.missing ? UPD_WORDS.missing(c.component, c.missing, c.floor) : UPD_WORDS.none(c.component, c.floor)) + (c.upstream ? ` ${UPD_WORDS.upstream(c.upstream)}` : ""),
    floor: c.floor ? UPD_WORDS.floor(c.component, c.floor) : "",
    waiting: Array.isArray(c.waiting_to_restart) ? c.waiting_to_restart : [],
    failed: (c.failed || []).map(f => ({ name: f.name, line: UPD_WORDS.failedFetch(f.name, updNextTry(f.next_try, now)), why: f.why || UPD_WORDS.failedNoReason })),
    entries: [...(c.entries || [])].reverse().map(e => ({
      name: e.name,
      status: updVersionStatus(e),
      bytes: Number(e.bytes) || 0,
      boxes: Array.isArray(e.boxes) ? e.boxes : [],
      rollout: !c.automatic && !e.current && (c.kind !== "agent-cli" || !!(e.tested && e.tested.ok)),
      remove: !!e.removable,
    })),
  }));
  const ts = view && view.typescript;
  return { components, typescript: ts ? UPD_WORDS.typescript(ts.entry, ts.published) : "" };
}
