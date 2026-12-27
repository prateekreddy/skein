// The fleet's agent login, as the Inbox lists it and as its terminal reports it (SKEIN-1725).
//
// **Two things say a login needs the owner.** A `login` row on `/api/queue` is the fleet's own
// login for a runtime, found dead (`fleet::expired_logins`, `queue::Source::Login`): every box is
// handed that login when it starts, so while it is dead a box that starts or restarts has no
// working one. Its item is drawn from that row, the read the Inbox's headline (`queue::Standing`)
// counts, so the two cannot disagree while a login dies or comes back (SKEIN-1964); it was drawn
// from `/api/health`, read on another clock. The `agent_login` check is a box
// that will open on Claude Code's sign-in screen (`health::prompts::login_health`); that is a queue
// row already, a failed check, and its fix starts with "Log in to claude" when the fleet holds no
// working Claude login (`logins` does not list it). Both get the same answer: the agent's own sign-in, in a
// terminal on the page, over `GET /api/login/<runtime>/terminal`.
//
// **What the terminal says is the server's.** Its text frames are skein's own voice: first the
// coaching line for Claude ("type /login once it starts…"), then, after the login exits, what became
// of it (`fleet::after_login`, or "login exited N — nothing changed"). The last of those that is not
// the coaching is the outcome the page shows when the terminal closes.

// The Inbox's items for the fleet's dead or stale logins, one per runtime, ahead of the queue's other
// rows: a login is what every box's next start depends on. `rows` is `/api/queue`'s `waiting`; a
// `login` row names its runtime. A dead one (`state` "expired") carries when its login died as
// `asked`; a stale one (`state` "stale", `fleet::stale_logins`) is a login no copy of which, on any
// box, has refreshed for long, which may have been replaced, and its `headline` is the server's
// sentence for it. A stale
// item is not drawn as broken, because skein cannot tell that it is. `stamp` formats the server's
// UTC moment in the reader's zone (`localStamp`). Every word the server or the runtime wrote is
// escaped by the page.
export function loginItems(rows, stamp = s => s) {
  const dead = (Array.isArray(rows) ? rows : []).filter(r => r && r.source === "login");
  const seen = new Set();
  const out = [];
  for (const l of dead) {
    const runtime = typeof l.name === "string" ? l.name.trim() : "";
    if (!runtime || seen.has(runtime)) continue;
    seen.add(runtime);
    const at = l.asked ? stamp(l.asked) : "";
    if (l.state === "stale") {
      out.push({
        key: `login/${runtime}`,
        source: "login",
        tag: "Sign in",
        bad: false,
        box: "",
        check: `${runtime} login`,
        repo: "",
        text: typeof l.headline === "string" && l.headline ? l.headline : `The fleet's ${runtime} sign-in may have been replaced by a sign-in made somewhere else.`,
        why: "",
        stops: "Every box is handed the fleet's sign-in when it starts, and no box holds a newer one. If it was replaced, a box that starts or restarts waits at its sign-in screen.",
        fix: `Log in to ${runtime}, below, signs the fleet in again, and every box inherits it.`,
        blocked: "",
        id: "",
        asked: "",
        secs: null,
        login: runtime,
      });
      continue;
    }
    const text = `The fleet's ${runtime} login expired${at ? ` ${at}` : ""}.`;
    out.push({
      key: `login/${runtime}`,
      source: "login",
      tag: "Sign in",
      bad: true,
      box: "",
      check: `${runtime} login`,
      repo: "",
      text,
      why: "",
      // What a dead login stops, drawn under "What it stops"; `why` is a box's own words, and
      // this is skein's.
      stops: "Every box is handed the fleet's login when it starts, so until this one is renewed a box that starts or restarts has no working login.",
      fix: `Log in to ${runtime}, below, opens its sign-in in a terminal here, and this goes once it works.`,
      blocked: "",
      id: "",
      asked: "",
      secs: null,
      login: runtime,
    });
  }
  return out;
}

// The runtime whose login the `agent_login` check's row is to offer, or "" when it is not to offer
// one: only while the fleet holds no working Claude login, because then there is no login for a
// restart to hand the box, which is what the check's own fix says. With one, the fix is the restart.
export function loginForCheck(item, health) {
  if (!item || item.source !== "setup" || item.check !== "agent_login") return "";
  const live = health && Array.isArray(health.logins) ? health.logins : null;
  // Not read yet: no claim either way, so no button that may be the wrong answer.
  if (!live) return "";
  return live.includes("claude") ? "" : "claude";
}

// The boxes `/api/health`'s `agent_login` check names as waiting at Claude Code's sign-in screen,
// by name (`HealthCheck::boxes`, SKEIN-1760), whatever the fleet's login is.
const signInBoxes = health => {
  const named = health && health.agent_login && Array.isArray(health.agent_login.boxes) ? health.agent_login.boxes : [];
  return [...new Set(named.filter(n => typeof n === "string" && n.trim()).map(n => n.trim()))];
};

// The boxes the `agent_login` check's row is to offer a Restart for: each box it names, once the
// fleet holds a working Claude login, which is when the check's own fix is the restart; none while
// it holds none (that row offers the login, `loginForCheck`) or before health is read.
export function loginRestarts(item, health) {
  if (!item || item.source !== "setup" || item.check !== "agent_login") return [];
  const live = health && Array.isArray(health.logins) ? health.logins : null;
  if (!live || !live.includes("claude")) return [];
  return signInBoxes(health);
}

// What else a restart of box `name` must pick up, as `boxRestartPlan`'s `also`
// (cockpit/src/boxview.mjs): `login` while it is at the sign-in screen and the fleet holds a working
// login, because the launcher hands a box that login only as the box starts. One answer for the
// Inbox's Restart and the box view's, so the two are the same restart, asked the same way.
export function loginRestartAlso(name, health) {
  const live = health && Array.isArray(health.logins) && health.logins.includes("claude");
  return live && signInBoxes(health).includes(name) ? ["login"] : [];
}

// What the Inbox says once a restart it sent for a box at the sign-in screen has answered and
// health has been read again. `plan` is the `boxRestartPlan` it sent, `answer` the route's `{ok,
// error}`. A refusal is the server's reason and what to do; a restart that worked is judged by
// health, not by the answer: `ok` only once the check no longer names the box.
export function loginRestarted(name, plan, answer, health) {
  if (!answer || !answer.ok) {
    return { ok: false, text: `${plan.failed}: ${String((answer && answer.error) || "no reason given").trim().replace(/[.\s]+$/, "")}. Restart it again. Until a restart works, ${name} waits at Claude Code's sign-in screen and does no work.` };
  }
  if (!signInBoxes(health).includes(name)) {
    return { ok: true, text: `${plan.done} It started with the fleet's login, and Claude Code no longer waits at its sign-in screen.` };
  }
  return { ok: false, text: `${plan.done} It still opens on Claude Code's sign-in screen, so its start did not take the fleet's login. Open the box to see its screen, or restart it again.` };
}

// The Inbox's whole list: the queue's dead logins first (`rows`, `/api/queue`'s `waiting`), then
// its other items (`items`, `inboxItems` of the same rows), the `agent_login` row among them
// carrying the login it offers (`loginForCheck`) or the boxes it offers to restart
// (`loginRestarts`), which `/api/health` decides.
export function loginsAndItems(rows, items, health, stamp) {
  const rest = (Array.isArray(items) ? items : []).map(i => {
    const login = loginForCheck(i, health);
    if (login) return { ...i, login };
    const restarts = loginRestarts(i, health);
    return restarts.length ? { ...i, restarts } : i;
  });
  return [...loginItems(rows, stamp), ...rest];
}

// The server's sentence in one text frame of the login terminal, or "" for a frame that is not an
// outcome: the "skein: " it is said under taken off, and the coaching line left out, so a login
// abandoned before it began does not report an instruction as what happened.
export function loginOutcome(frame) {
  const line = String(frame || "").replace(/^\s*skein:\s*/, "").trim();
  if (!line || line.startsWith("type /login")) return "";
  return line;
}

// What the page says once the terminal has closed and health has been read again: whether the
// runtime is signed in now, and what the server last said. `live` is `/api/health`'s answer read
// after the close: true when the runtime is no longer among `expired_logins` and is among `logins`.
// `button` is what the page it is said on calls the button that signs in.
export function loginClosed(runtime, said, live, button = `Log in to ${runtime}`) {
  const told = String(said || "").trim();
  const close = s => (/[.!?]$/.test(s) ? s : `${s}.`);
  if (live) return { ok: true, text: told ? `Signed in to ${runtime}: ${close(told)}` : `Signed in to ${runtime}.` };
  return {
    ok: false,
    text: told
      ? `${close(told.charAt(0).toUpperCase() + told.slice(1))} ${runtime} is still not signed in; try again with ${button}. ${loginUntil(runtime)}`
      : `The sign-in closed and ${runtime} is still not signed in. Try again with ${button}, and type /login once it starts. ${loginUntil(runtime)}`,
  };
}

// What not logging in again costs, said after the command (SKEIN-1839): the fleet's login is what
// every box is handed when it starts.
const loginUntil = runtime => `Until one works, every box that starts or restarts has no working ${runtime} login.`;

// Whether `/api/health` says a runtime's fleet login works: listed as signed in, and not dead.
export function loginLive(health, runtime) {
  if (!health) return false;
  const dead = Array.isArray(health.expired_logins) && health.expired_logins.some(l => l && l.runtime === runtime);
  return !dead && Array.isArray(health.logins) && health.logins.includes(runtime);
}
