// First run at /next (SKEIN-1606, plan 2.9, screen 9): five steps, each ticked from what the
// server already reports, so leaving and coming back carries on from where it was. Pure: the page
// (src/web/next/firstrun.js) asks the routes and draws what these say.
//
// The steps and what ticks each one:
//   1 sign-in   `GET /api/health`'s `logins`: an agent signed in once, for the whole fleet.
//   2 identity  `GET /api/fleet/git-grants`'s `identities`: one exists.
//   3 access    that identity holds a write token, or holds the GitHub App and the App is
//               installed somewhere (`GET /api/github/repos?identity=` lists a repository it
//               reached through the App), or the owner chose reading only on this page.
//   4 repo      `GET /api/repos`: one that is not archived.
//   5 box       `GET /api/boxes`: one skein made.
//
// The warden is not a step and is never asked about (docs/decisions/warden-or-prompt.md): with
// none, skein shows the person the command instead, so a fleet without one is ready.

export const FIRST_RUN_STEPS = [
  { key: "signin", title: "Sign in" },
  { key: "identity", title: "GitHub identity" },
  { key: "access", title: "GitHub App or token" },
  { key: "repo", title: "First repo" },
  { key: "box", title: "First box" },
];

// How often the open GitHub step asks whether the App has been installed, in milliseconds. Each
// ask is a round trip to GitHub per installation, so it is asked only while that step is open.
export const FIRST_RUN_POLL_MS = 4000;

// The identity the walk is about: the one holding the App when one does, else the first.
export function firstRunIdentity(grants) {
  const ids = (grants && grants.identities) || [];
  return ids.find(i => (i.credentials || []).some(c => c.kind === "app")) || ids[0] || null;
}

// The accounts the App is installed on, as far as one listing shows: the owner of every
// repository the listing reached through the App, each once, in the order listed. An
// installation that has been given no repository lists nothing and so is not seen here.
export function firstRunInstalledOn(listing) {
  const out = [];
  for (const r of (listing && listing.repos) || []) {
    if (r.credential !== "app") continue;
    const owner = String(r.slug || "").split("/")[0];
    if (owner && !out.includes(owner)) out.push(owner);
  }
  return out;
}

// The GitHub step's own state, for the page to draw. `kind` is one of:
//   token    done: the identity holds a write token.
//   app      done: the App is installed on `owners`.
//   skipped  done: reading only, chosen on this page.
//   waiting  the identity holds the App and it can mint, but no installation has been seen: the
//            page shows the install link and asks again until one is.
//   broken   the identity holds the App and it cannot mint (`problem` says why).
//   offer    the App is set up on this machine and not under this identity yet.
//   none     no App is set up on this machine; setting one up is done on the current cockpit.
export function firstRunAccess(grants, listing, skipped) {
  const identity = firstRunIdentity(grants);
  const creds = (identity && identity.credentials) || [];
  const token = creds.find(c => c.kind !== "app" && !c.reads_only);
  if (token) {
    const detail = ((grants && grants.credentials) || []).find(c => c.id === token.id);
    return { kind: "token", done: true, label: (detail && detail.label) || token.id };
  }
  const holds = creds.some(c => c.kind === "app");
  const owners = holds ? firstRunInstalledOn(listing) : [];
  if (owners.length) return { kind: "app", done: true, owners };
  if (skipped) return { kind: "skipped", done: true };
  const appId = String((grants && grants.app_id) || "").trim();
  if (holds && grants && grants.app_ready) return { kind: "waiting", done: false, appId };
  if (holds) return { kind: "broken", done: false, appId, problem: (grants && grants.app_problem) || "" };
  if (appId && grants && grants.app_ready) return { kind: "offer", done: false, appId };
  return { kind: "none", done: false, appId };
}

// The five steps, each `done`, `now` (the first one not done) or `todo`, with the line it shows.
// `state` is what the page has read: `{ health, grants, listing, repos, boxes, skipped }`, any of
// which may still be missing; a step whose answer has not arrived is not done.
export function firstRunSteps(state) {
  const s = state || {};
  const logins = (s.health && s.health.logins) || [];
  const identity = firstRunIdentity(s.grants);
  const access = firstRunAccess(s.grants, s.listing, s.skipped);
  const repos = (s.repos || []).filter(r => r && !r.archived);
  const boxes = (s.boxes || []).filter(b => b && !b.foreign);
  const named = identity ? ((identity.name || "").trim() || identity.id) : "";
  const done = {
    signin: logins.length > 0,
    identity: !!identity,
    access: !!identity && access.done,
    repo: repos.length > 0,
    box: boxes.length > 0,
  };
  const note = {
    signin: done.signin
      ? `Signed in (${logins.join(", ")}). Every box uses this login.`
      : "Once for the whole fleet: every box inherits it, and without it each one waits at a sign-in prompt.",
    identity: done.identity
      ? `${named}${identity.commit_name ? `, committing as ${identity.commit_name}${identity.commit_email ? ` <${identity.commit_email}>` : ""}` : ""}. You can add more later.`
      : "How boxes read and push, and who they commit as. You can add more later.",
    access: !identity ? "Comes after the identity."
      : access.kind === "token" ? `Boxes push with the token ${access.label}.`
      : access.kind === "app" ? `The GitHub App is installed on ${access.owners.join(", ")}.`
      : access.kind === "skipped" ? "Reading only: boxes read public repos and cannot push until you add a token or the App."
      : access.kind === "waiting" ? "Install the App on GitHub. This step completes by itself when it is installed."
      : "A GitHub App, a token, or reading only for now.",
    repo: done.repo
      ? `${repos.length} repo${repos.length === 1 ? "" : "s"}: ${repos.map(r => r.id).join(", ")}.`
      : "Pick a repo. skein clones it into the sandbox.",
    box: done.box
      ? `${boxes.length} box${boxes.length === 1 ? "" : "es"}: ${boxes.map(b => b.name).join(", ")}.`
      : "One agent with its own checkout and branch.",
  };
  let current = "";
  const steps = FIRST_RUN_STEPS.map((step, i) => {
    let at = done[step.key] ? "done" : current ? "todo" : "now";
    if (at === "now") current = step.key;
    return { ...step, n: i + 1, state: at, note: note[step.key] };
  });
  const left = steps.filter(x => x.state !== "done").length;
  return {
    steps, current, access, identity,
    left,
    head: left ? `${5 - left} of 5 done. You can leave and come back; it carries on from where it was.`
      : "All five done.",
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
  return !!boxesRead && !(boxes || []).some(b => b && !b.foreign);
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
