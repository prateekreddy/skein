// The take-over banner, loaded by both cockpit pages. It covers the page only when the server says
// another fleet owns this volume. The button asks first, in the page, with Cancel focused.
// Also the cover of a page loaded while skein is still starting, which goes by itself.
(() => {
  const el = (tag, css, text) => {
    const node = document.createElement(tag);
    if (css) node.style.cssText = css;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const BUTTON = "font:inherit;padding:7px 14px;border-radius:6px;border:1px solid #4a4f58;"
    + "background:#24272d;color:#e6e8ec;cursor:pointer";
  const PRIMARY = BUTTON + ";background:#e0a458;border-color:#e0a458;color:#16181c";

  function cover() {
    document.getElementById("fence-banner")?.remove();
    const over = el("div", "position:fixed;inset:0;z-index:2147483647;background:#0e0f11;"
      + "color:#e6e8ec;display:flex;align-items:center;justify-content:center;padding:16px;"
      + "font:14px/1.5 ui-sans-serif,system-ui,sans-serif;overflow:auto");
    over.id = "fence-banner";
    over.setAttribute("role", "alertdialog");
    over.setAttribute("aria-labelledby", "fence-title");
    const card = el("div", "max-width:560px;width:100%;background:#16181c;border:1px solid #24272d;"
      + "border-radius:10px;padding:22px");
    over.append(card);
    document.body.append(over);
    return card;
  }

  function show(state, note) {
    banner(cover(), state, note);
  }

  // skein answers and is not ready (src/bin/skein-server/starting.rs): which step it is on, asked
  // every second, and the ordinary page once any other answer comes.
  async function starting(said) {
    const card = cover();
    const began = Date.now();
    let command = said.command;
    const title = el("h2", "margin:0 0 10px;font-size:18px", "skein is starting");
    title.id = "fence-title";
    const step = el("p", "margin:0 0 10px");
    step.id = "starting-step";
    step.setAttribute("role", "status");
    const next = el("p", "margin:0;color:#9aa0aa");
    const line = el("code", "display:block;margin-top:10px;padding:8px;background:#0e0f11;border-radius:6px;"
      + "font-size:12px;overflow-wrap:anywhere;user-select:all");
    line.id = "starting-command";
    card.append(title, step, next, line);
    for (;;) {
      const words = said ? said.error.replace("skein is starting. ", "") : "It stopped answering. This page asks again by itself.";
      if (step.textContent !== words) step.textContent = words;
      // `slow` is one step's; a server that keeps ending and starting again has none.
      const help = command && (said?.slow || Date.now() - began > 90000);
      next.textContent = help ? "To start it again, run this on your host:" : "This page opens by itself when it is ready.";
      line.textContent = help ? command : "";
      line.style.display = help ? "block" : "none";
      await new Promise(r => setTimeout(r, 1000));
      try {
        const res = await fetch("/api/fleet/owner", { signal: AbortSignal.timeout(5000) });
        said = await saysStarting(res);
        if (!said) return location.reload();
        command = said.command;
      } catch { said = null; }
    }
  }
  async function saysStarting(res) {
    if (res.status !== 503) return null;
    const said = await res.json().catch(() => null);
    return said?.starting ? said : null;
  }

  // `RESTORED_FLEET` in src/fence.rs.
  const RESTORED = "restored-backup";

  const ago = secs => secs < 90 ? `${secs} second${secs === 1 ? "" : "s"}`
    : secs < 5400 ? `${Math.round(secs / 60)} minutes`
    : secs < 172800 ? `${Math.round(secs / 3600)} hours`
    : `${Math.round(secs / 86400)} days`;

  // A running owner says it is there every `heard_every_secs` (`fence::beat`); three missed beats
  // is a skein that is not running. `null` is one that has never said so for this ownership.
  function running(state) {
    const heard = state.heard_secs_ago;
    return typeof heard === "number" && heard <= 3 * (state.heard_every_secs || 5);
  }

  function heard(state) {
    const { owner } = state;
    const secs = state.heard_secs_ago;
    if (typeof secs !== "number") {
      return `skein on ${owner.machine} has not been heard from since it took charge: it has not run since, or it is an older skein that does not say.`;
    }
    if (running(state)) {
      return `skein on ${owner.machine} was last heard from ${ago(secs)} ago, so it is running now.`;
    }
    return `skein on ${owner.machine} was last heard from ${ago(secs)} ago, so it is probably not running.`;
  }

  function banner(card, state, note) {
    const { owner, claim } = state;
    card.replaceChildren();
    const restored = owner.fleet_id === RESTORED;
    const title = el("h2", "margin:0 0 10px;font-size:18px",
      restored ? "These boxes were restored from a backup" : "Another fleet owns these boxes");
    title.id = "fence-title";
    card.append(title);
    const who = el("p", "margin:0 0 10px");
    who.id = "fence-owner";
    who.textContent = restored
      ? "Boxes will not start here until you take them over."
      : `They belong to fleet ${owner.fleet_id} on ${owner.machine}. `
        + "Boxes will not start here while that is so.";
    card.append(who);
    if (!restored) {
      if (state.stepped_back_at) {
        const when = new Date(state.stepped_back_at * 1000).toLocaleString();
        const back = el("p", "margin:0 0 10px",
          `This machine was in charge until ${when}, and stopped by itself when it was taken over. `
          + "Boxes that were already running here were left running.");
        back.id = "fence-stepped-back";
        card.append(back);
      }
      const last = el("p", "margin:0 0 10px", heard(state));
      last.id = "fence-heard";
      card.append(last);
    }
    card.append(el("p", "margin:0 0 14px", restored
      ? "Take over only if the fleet this backup came from is stopped. If it is still running, "
        + "both could push to the same branches and work on the same tasks."
      : "Take over only if that fleet is stopped. If it is "
        + "still running, two fleets would run the same boxes and could overwrite each other's work."));
    if (note) {
      const said = el("p", "margin:0 0 14px;color:#e0a458", note);
      said.id = "fence-note";
      said.setAttribute("role", "status");
      card.append(said);
    }
    const take = el("button", PRIMARY, "Take over this fleet");
    take.type = "button";
    take.id = "fence-take";
    take.onclick = () => ask(card, state);
    card.append(take);
    if (claim) {
      card.append(el("p", "margin:16px 0 4px;color:#9aa0aa;font-size:12px", "Or run this inside the sandbox:"));
      const line = el("code", "display:block;padding:8px;background:#0e0f11;border-radius:6px;"
        + "font-size:12px;overflow-wrap:anywhere;user-select:all", claim);
      line.id = "fence-claim";
      card.append(line);
    }
    take.focus();
  }

  function ask(card, state) {
    const { owner } = state;
    card.replaceChildren();
    const restored = owner.fleet_id === RESTORED;
    const title = el("h2", "margin:0 0 10px;font-size:18px",
      restored ? "Take over this restored backup?" : `Take over from ${owner.fleet_id}?`);
    title.id = "fence-title";
    card.append(title);
    card.append(el("p", "margin:0 0 16px", restored
      ? "Confirm that the fleet this backup came from is stopped. No box or file is deleted."
      : running(state)
        ? `skein on ${owner.machine} is running now. If you take over, it stops by itself within `
          + `${state.heard_every_secs || 5} seconds and is refused from then on, but boxes already `
          + "running there keep running until you stop them. No box or file is deleted."
        : `Confirm that the fleet on ${owner.machine} is stopped. `
          + "Once this fleet takes over, that one is refused, even if it starts again. No box or file "
          + "is deleted."));
    const row = el("div", "display:flex;gap:8px;justify-content:flex-end");
    const cancel = el("button", BUTTON, "Cancel");
    cancel.type = "button";
    cancel.id = "fence-cancel";
    cancel.onclick = () => banner(card, state);
    const yes = el("button", PRIMARY, "Take over");
    yes.type = "button";
    yes.id = "fence-confirm";
    yes.onclick = () => takeOver(card, state);
    row.append(cancel, yes);
    card.append(row);
    card.onkeydown = e => { if (e.key === "Escape" && card.contains(cancel)) cancel.click(); };
    cancel.focus();
  }

  function working(card, text) {
    card.replaceChildren();
    const said = el("p", "margin:0", text);
    said.id = "fence-result";
    said.setAttribute("role", "status");
    card.append(said);
  }

  async function takeOver(card, state) {
    working(card, "Taking over…");
    let res, body;
    try {
      res = await fetch("/api/fleet/take-over", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ fleet_id: state.owner.fleet_id, epoch: state.owner.epoch }),
      });
      body = await res.json();
    } catch {
      return banner(card, state, "The cockpit did not answer, so this may not have happened. Reload to see who owns the fleet.");
    }
    if (!res.ok) {
      const fresh = await read();
      if (fresh?.fenced) return banner(card, fresh, body.error || "Nothing was taken over.");
      return banner(card, state, body.error || "Nothing was taken over.");
    }
    if (!body.restarting) {
      return working(card, "This fleet owns the boxes now. Restart skein-server to finish.");
    }
    working(card, "This fleet owns the boxes now. Restarting the cockpit…");
    for (let i = 0; i < 120; i++) {
      await new Promise(r => setTimeout(r, 500));
      const now = await read();
      if (now && !now.fenced) {
        const health = await fetch("/api/health").then(r => r.json()).catch(() => null);
        if (health && !health.fenced) return location.reload();
      }
    }
    working(card, "This fleet owns the boxes, but the cockpit has not come back. Reload this page.");
  }

  async function read() {
    try {
      const res = await fetch("/api/fleet/owner");
      return res.ok ? await res.json() : null;
    } catch { return null; }
  }

  const start = async () => {
    const res = await fetch("/api/fleet/owner").catch(() => null);
    if (!res) return;
    const said = await saysStarting(res);
    if (said) return starting(said);
    const state = res.ok ? await res.json().catch(() => null) : null;
    if (state?.fenced) show(state);
  };
  if (document.body) start();
  else document.addEventListener("DOMContentLoaded", start);
})();
