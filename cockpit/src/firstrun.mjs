// First run (SKEIN-1606, plan 2.9, screen 9): six steps, each ticked from what the
// server already reports, so leaving and coming back carries on from where it was. Pure: the page
// (src/web/next/firstrun.js) asks the routes and draws what these say.
//
// The steps and what ticks each one:
//   1 machine   `GET /api/fleet/machine`'s `name`: this machine has been given one (SKEIN-1714).
//               First because it is about the machine, not GitHub, and asks one word; the name is
//               what another machine's take-over page calls this one, and the Mac's own name is
//               not visible from inside the sandbox, so only the person can say it.
//   2 sign-in   `GET /api/health`'s `logins`: an agent signed in once, for the whole fleet.
//   3 identity  `GET /api/fleet/git-grants`'s `identities`: one exists.
//   4 access    some identity holds a write token, or one holds the GitHub App and the App is
//               installed on at least one account (`GET /api/github/repos?identity=`'s
//               `app_installed_on`, which counts an installation given no repository yet), or the
//               owner chose reading only on this page.
//   5 repo      `GET /api/repos`: one that is not archived.
//   6 box       `GET /api/boxes`: one that came up (`firstRunCameUp`). A first box still starting,
//               or whose start failed, is named in the step instead of ticking it.
//
// The warden is not a step and is never asked about (docs/decisions/warden-audits-and-observes.md): with
// none, skein shows the person the command instead, so a fleet without one is ready.

export const FIRST_RUN_STEPS = [
  { key: "machine", title: "This machine" },
  { key: "signin", title: "Sign in" },
  { key: "identity", title: "GitHub identity" },
  { key: "access", title: "GitHub App or token" },
  { key: "repo", title: "First repo" },
  { key: "box", title: "First box" },
];

// How often the open GitHub step asks whether the App has been installed, in milliseconds. Each
// ask is a round trip to GitHub per installation, so it is asked only while that step is open.
export const FIRST_RUN_POLL_MS = 4000;

const holdsApp = i => (i.credentials || []).some(c => c.kind === "app");

// The identity the walk's actions are about ("Use it for", "Add a token to", and whose listing
// says where the App is installed): the one holding the App when one does, else the first.
// Whether the GitHub step is done is read from every identity, not only this one.
export function firstRunIdentity(grants) {
  const ids = (grants && grants.identities) || [];
  return ids.find(holdsApp) || ids[0] || null;
}

// The accounts the App is installed on, from a listing of an identity holding it: every
// installation GitHub has, one given no repository yet included. Its repository list is not read
// for this, because such an installation lists nothing there.
export function firstRunInstalledOn(listing) {
  const out = [];
  for (const owner of (listing && listing.app_installed_on) || []) {
    if (owner && !out.includes(owner)) out.push(owner);
  }
  return out;
}

// What is wrong with a machine name, or "" when it can be kept. The same rule as the server's
// (`fence::machine_name_problem`), asked first so the refusal is said without a round trip.
export function firstRunMachineProblem(name) {
  const n = String(name || "").trim();
  if (!n) return "Give this machine a name, such as mac-studio.";
  if (n.length > 63) return "A machine name is at most 63 characters.";
  if (!/^[A-Za-z0-9._-]+$/.test(n)) return "Use letters, digits, '.', '-' and '_' in a machine name, with no spaces: mac-studio, not Mac Studio.";
  return "";
}

// The GitHub step's own state, for the page to draw. `kind` is one of:
//   token    done: the identity holds a write token.
//   app      done: the App is installed on `owners`.
//   skipped  done: reading only, chosen on this page.
//   waiting  the identity holds the App and it can mint, but no installation has been seen: the
//            page shows the install link (`install`, the App's own install page, or "" while the
//            server does not know the App's name) and asks again until one is.
//   broken   the identity holds the App and it cannot mint (`problem` says why).
//   offer    the App is set up on this machine and not under this identity yet.
//   none     no App is set up on this machine; setting one up is done on Settings → GitHub identities.
//
// Every identity is read: a write token under any of them is done, and so is the App under any of
// them once it is installed somewhere.
export function firstRunAccess(grants, listing, skipped) {
  const ids = (grants && grants.identities) || [];
  for (const i of ids) {
    const token = (i.credentials || []).find(c => c.kind !== "app" && !c.reads_only);
    if (!token) continue;
    const detail = ((grants && grants.credentials) || []).find(c => c.id === token.id);
    return { kind: "token", done: true, label: (detail && detail.label) || token.id, identity: (i.name || "").trim() || i.id };
  }
  const holds = ids.some(holdsApp);
  const owners = holds ? firstRunInstalledOn(listing) : [];
  if (owners.length) return { kind: "app", done: true, owners };
  if (skipped) return { kind: "skipped", done: true };
  const appId = String((grants && grants.app_id) || "").trim();
  if (holds && grants && grants.app_ready) return { kind: "waiting", done: false, appId, install: firstRunInstallUrl(grants.app_install_url) };
  if (holds) return { kind: "broken", done: false, appId, problem: (grants && grants.app_problem) || "" };
  if (appId && grants && grants.app_ready) return { kind: "offer", done: false, appId };
  return { kind: "none", done: false, appId };
}

// `git-grants`' `app_install_url` when it is a GitHub App's own install page, else "" (SKEIN-1709).
// The page draws it as a link, so it is checked rather than trusted; the App's own page installs
// it on whichever account owns it, which the owner's list of their Apps does not for an App an
// organisation owns.
export function firstRunInstallUrl(url) {
  const u = String(url || "");
  return /^https:\/\/github\.com\/apps\/[A-Za-z0-9_-]{1,100}\/installations\/new$/.test(u) ? u : "";
}

// The steps, each `done`, `now` (the first one not done) or `todo`, with the line it shows.
// `state` is what the page has read: `{ machine, health, grants, listing, repos, boxes, skipped }`,
// any of which may still be missing; a step whose answer has not arrived is not done.
// Whether a box has come up at least once: its row has a checkout (`dir`), which its placement
// record names and a start writes only once the box is running, or it is in a state no first start is. One whose first
// start was stopped (`unmade`) has not.
export function firstRunCameUp(box) {
  return !!box && !box.unmade && (!!box.dir || !["starting", "failed"].includes(box.state || ""));
}

export function firstRunSteps(state) {
  const s = state || {};
  const logins = (s.health && s.health.logins) || [];
  const identity = firstRunIdentity(s.grants);
  // skein cannot read them (`idnUnread`): the page says so, and the step does not ask for a new one.
  const unread = !!(s.grants && s.grants.identities_unread);
  const access = firstRunAccess(s.grants, s.listing, s.skipped);
  const repos = (s.repos || []).filter(r => r && !r.archived);
  const boxes = (s.boxes || []).filter(Boolean);
  const up = boxes.filter(firstRunCameUp);
  // The box the step waits for: one starting before one that failed.
  const coming = up.length ? null : boxes.find(b => b.state === "starting") || boxes[0] || null;
  const named = identity ? ((identity.name || "").trim() || identity.id) : "";
  const machine = String((s.machine && s.machine.name) || "");
  const done = {
    machine: !!machine,
    signin: logins.length > 0,
    identity: !!identity,
    access: !!identity && access.done,
    repo: repos.length > 0,
    box: up.length > 0,
  };
  const note = {
    machine: done.machine
      ? `Called ${machine}. If another machine is ever asked to take this fleet over, it is told this name.`
      : "A name for this Mac, such as mac-studio. Another machine taking this fleet over is told it; the sandbox cannot see the Mac's own name.",
    signin: done.signin
      ? `Signed in (${logins.join(", ")}). Every box uses this login.`
      : "Once for the whole fleet: every box inherits it, and without it each one waits at a sign-in prompt.",
    identity: done.identity
      ? `${named}${identity.commit_name ? `, committing as ${identity.commit_name}${identity.commit_email ? ` <${identity.commit_email}>` : ""}` : ""}. You can add more later.`
      : unread ? "skein cannot read your GitHub identities, so it cannot say whether there is one."
      : "How boxes read and push, and who they commit as. You can add more later.",
    access: unread ? "Not known until skein can read your GitHub identities."
      : !identity ? "Comes after the identity."
      : access.kind === "token" ? `Boxes push with the token ${access.label}${access.identity !== named ? `, under ${access.identity}` : ""}.`
      : access.kind === "app" ? `The GitHub App is installed on ${access.owners.join(", ")}.`
      : access.kind === "skipped" ? "Reading only: boxes read public repos and cannot push until you add a token or the App."
      : access.kind === "waiting" ? "Install the App on GitHub. This step completes by itself when it is installed."
      : "A GitHub App, a token, or reading only for now.",
    repo: done.repo
      ? `${repos.length} repo${repos.length === 1 ? "" : "s"}: ${repos.map(r => r.id).join(", ")}.`
      : "Pick a repo. skein clones it into the sandbox.",
    box: done.box
      ? `${up.length} box${up.length === 1 ? "" : "es"}: ${up.map(b => b.name).join(", ")}.`
      : coming ? (coming.state === "starting" ? `${coming.name} is starting. This step completes by itself once it is up.`
        : `${coming.name} did not start. Opening it says why and starts it again.`)
      : "One agent with its own checkout and branch.",
  };
  let current = "";
  const steps = FIRST_RUN_STEPS.map((step, i) => {
    let at = done[step.key] ? "done" : current ? "todo" : "now";
    if (at === "now") current = step.key;
    return { ...step, n: i + 1, state: at, note: note[step.key] };
  });
  const left = steps.filter(x => x.state !== "done").length;
  const all = steps.length;
  return {
    steps, current, access, identity, unread, coming, up,
    left,
    head: left ? `${all - left} of ${all} done. You can leave and come back; it carries on from where it was.`
      : "All done.",
  };
}

// Screen 15, "Add your first repo": once every step before the repo is done and no repo is yet,
// the walk gives way to two choices, a GitHub repo or one only on this machine, with a way to add
// another identity. Null while any earlier step is still open, and once a repo is there (the walk
// then carries on at the first box). `github` is what the GitHub choice says and which of the add
// dialog's ways it opens on: with reading only chosen, nothing can list the identity's repos, so
// it opens on pasting a public repo's address.
export function firstRunNoRepos(walk) {
  if (!walk || walk.current !== "repo") return null;
  const who = walk.identity ? ((walk.identity.name || "").trim() || walk.identity.id) : "";
  const reading = !!walk.access && walk.access.kind === "skipped";
  return {
    head: `Set up is done. Boxes use the GitHub identity "${who}".`,
    github: reading
      ? { mode: "paste", button: "Paste an address",
          note: `Paste a public repo's address. Boxes can read it, and cannot push until you add a token or the App to "${who}".` }
      : { mode: "github", button: "Choose a repo",
          note: `Pick one of the repos "${who}" can reach, or make a new one. Boxes push their branches there.` },
  };
}

// Whether the open page should be asking about the App now: only while the GitHub step is the one
// open and waits on an installation.
export function firstRunPolls(walk) {
  return !!walk && walk.current === "access" && walk.access && walk.access.kind === "waiting";
}

// Whether a page just loaded should open on the walk rather than the Inbox: the fleet has been
// read and skein has made no box in it.
export function firstRunOpens(boxes, boxesRead) {
  return !!boxesRead && !(boxes || []).some(Boolean);
}

// The identity form's body for `POST /api/fleet/identities`, and what is wrong with it first.
// "Commits as" is `Name <email>`, or empty for the fleet's own committer.
export function firstRunIdentityBody(name, commitsAs) {
  const n = String(name || "").trim();
  if (!n) return { problem: "Give the identity a name, so you can tell it from any you add later." };
  const c = String(commitsAs || "").trim();
  if (!c) return { body: { name: n } };
  const m = /^(.*?)\s*<([^<>\s]+@[^<>\s]+)>$/.exec(c);
  if (!m || !m[1].trim()) return { problem: "Write who it commits as like this: Your Name <you@example.com>, or leave it empty." };
  return { body: { name: n, commit_name: m[1].trim(), commit_email: m[2] } };
}
