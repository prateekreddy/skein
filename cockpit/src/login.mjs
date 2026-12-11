// The fleet's agent login, as the Inbox lists it and as its terminal reports it (SKEIN-1725).
//
// **Two things in `/api/health` say a login needs the owner.** `expired_logins` is the fleet's own
// login for a runtime, found dead (`fleet::expired_logins`): every box is handed that login when it
// starts, so while it is dead a box that starts or restarts has no working one. It is not a check,
// so `/api/queue` has no row for it, and the Inbox makes one here. The `agent_login` check is a box
// that will open on Claude Code's sign-in screen (`health::prompts::login_health`); that is a queue
// row already, a failed check, and its fix starts with `skein login` when the fleet holds no working
// Claude login (`logins` does not list it). Both get the same answer: the agent's own sign-in, in a
// terminal on the page, over `GET /api/login/<runtime>/terminal`.
//
// **What the terminal says is the server's.** Its text frames are skein's own voice: first the
// coaching line for Claude ("type /login once it starts…"), then, after the login exits, what became
// of it (`fleet::after_login`, or "login exited N — nothing changed"). The last of those that is not
// the coaching is the outcome the page shows when the terminal closes.

// The Inbox's items for the fleet's dead logins, one per runtime, ahead of the queue's rows: a
// login is what every box's next start depends on. `stamp` formats the server's UTC moment in the
// reader's zone (`localStamp`). Every word the server or the runtime wrote is escaped by the page.
//
// Two witnesses, two sentences, as on the old banner: the credential's own expiry date is knowable
// with nothing running, while a refusal is something that happened at a moment, and says so.
export function loginItems(health, stamp = s => s) {
  const dead = health && Array.isArray(health.expired_logins) ? health.expired_logins : [];
  const seen = new Set();
  const out = [];
  for (const l of dead) {
    const runtime = l && typeof l.runtime === "string" ? l.runtime.trim() : "";
    if (!runtime || seen.has(runtime)) continue;
    seen.add(runtime);
    const at = l.expired_at ? stamp(l.expired_at) : "";
    const said = String(l.said || "").trim();
    const text = l.witness === "refusal"
      ? `The fleet's ${runtime} login was refused${at ? ` at ${at}` : ""}${said ? `: ${said.replace(/[.\s]+$/, "")}` : ""}.`
      : `The fleet's ${runtime} login expired${at ? ` ${at}` : ""}.`;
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
      stops: "Every box is handed the fleet's login when it starts, so until this one is renewed a box that starts or restarts has no working login, and skein's own model calls are refused.",
      fix: `Log in below, in the terminal it opens. \`skein login\` in a shell does the same, and this goes once either works.`,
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

// The Inbox's whole list: the fleet's dead logins first, then the queue's items, the `agent_login`
// row among them carrying the login it offers (`loginForCheck`).
export function loginsAndItems(items, health, stamp) {
  const rest = (Array.isArray(items) ? items : []).map(i => {
    const login = loginForCheck(i, health);
    return login ? { ...i, login } : i;
  });
  return [...loginItems(health, stamp), ...rest];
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
export function loginClosed(runtime, said, live) {
  const told = String(said || "").trim();
  const close = s => (/[.!?]$/.test(s) ? s : `${s}.`);
  if (live) return { ok: true, text: told ? `Signed in to ${runtime}: ${close(told)}` : `Signed in to ${runtime}.` };
  return {
    ok: false,
    text: told
      ? `${close(told.charAt(0).toUpperCase() + told.slice(1))} ${runtime} is still not signed in; log in again, or run \`skein login\` in a shell.`
      : `The sign-in closed and ${runtime} is still not signed in. Log in again, and type /login once it starts; or run \`skein login\` in a shell.`,
  };
}

// Whether `/api/health` says a runtime's fleet login works: listed as signed in, and not dead.
export function loginLive(health, runtime) {
  if (!health) return false;
  const dead = Array.isArray(health.expired_logins) && health.expired_logins.some(l => l && l.runtime === runtime);
  return !dead && Array.isArray(health.logins) && health.logins.includes(runtime);
}
