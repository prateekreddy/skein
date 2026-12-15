// ---------- Settings → Work tracking (SKEIN-1723) ----------
//
// One card per connection, each its gateway URL and the Plane token skein mints each box its own
// token with, saved whole as a field changes; Forget takes the stored token back and Remove the
// connection, each asked in its card first and then shown as the request to send from the Mac,
// since both are the host terminal's (SKEIN-1944); and Add a connection, a blank card that saves once it
// has a URL. What each says is cockpit/src/tracking.mjs; this asks and draws. A repo chooses its
// connection on its page (repo.js) and a box is wired up from its settings (box-settings.js).
//
// The routes are the existing ones: `GET /api/sync`, `POST /api/sync/connections` (the whole card;
// a token only when one was typed), and `DELETE /api/sync/connections/<id>/token` and
// `DELETE /api/sync/connections/<id>`, which the page shows and never sends, each answering the new `GET /api/sync` with a `warning` when
// there is something left to do.
//
// A token is typed into a password field and read from it when the request is made. It is never
// put in `TRK`, in the page's HTML, or in anything said back.
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js), which makes its nav button and
// its body and calls `showTracking` when it is chosen. Its own styles are added here.
const TRK = { status: null, error: "", adding: false, making: false, ask: null, said: {}, busy: "" };
let trkTicket = 0;
const trkEl = document.getElementById("tracking");
(() => {
  const style = document.createElement("style");
  style.textContent = `
  #tracking input[type=text], #tracking input[type=password] { height:26px; box-sizing:border-box; padding:0 8px; border-radius:6px;
    border:1px solid var(--border-2); background:var(--inset); color:var(--text); font-size:12px; font-family:var(--mono); min-width:0; width:min(420px, 100%); }
  #tracking .trkcards { display:flex; flex-direction:column; margin-top:8px; border-top:1px solid var(--line); }
  #tracking .idcred { border-top:0; border-bottom:1px solid var(--line); }
  #tracking .trkfoot { padding:10px 16px; }`;
  document.head.appendChild(style);
})();

function showTracking() { drawTracking(); loadTracking(); }
async function loadTracking() {
  const ticket = ++trkTicket;
  try {
    const s = await readJson("/api/sync");
    if (ticket !== trkTicket) return;
    if (!s) throw new Error("the server did not answer");
    TRK.status = s; TRK.error = "";
  } catch (e) {
    if (ticket !== trkTicket) return;
    TRK.error = `skein could not read the work-tracking connections: ${e.message}`;
  }
  drawTracking();
}

function trkCardHtml(c) {
  const k = trkCard(c);
  const id = c.id;
  const busy = TRK.busy === id;
  const ask = TRK.ask && TRK.ask.id === id ? TRK.ask.kind : "";
  const said = TRK.said[id];
  return `<div class="idcred" data-conn="${esc(id)}">`
    + `<div class="idcl"><input type="text" data-field="label" value="${esc(c.label)}" placeholder="name this backlog" spellcheck="false" aria-label="Its name">`
    + `<span class="idstate ${k.tone}" data-state>${esc(k.state)}</span><span class="dim mono">${esc(id)}</span></div>`
    + `<div class="idfields"><label>Gateway URL<input type="text" data-field="gateway_url" value="${esc(c.gateway_url)}" placeholder="https://plane.example.com" spellcheck="false"></label>`
    + `<label>Plane personal token<input type="password" data-field="token" placeholder="${esc(k.tokenHint)}" autocomplete="off" spellcheck="false"></label></div>`
    + `<span class="idsays">Used once per box, here on this machine, to mint that box its own token. No box is given this one.</span>`
    + `<div class="idacts"><span class="idsays" data-used>${esc(k.used)}</span><span class="pgrow"></span>`
    + (c.token_set ? `<button type="button" class="btn" data-trk="forget"${busy ? " disabled" : ""}>Forget token</button>` : "")
    + `<button type="button" class="btn danger" data-trk="remove"${busy ? " disabled" : ""}>Remove</button></div>`
    // Forgetting the token and removing the connection are the host terminal's (SKEIN-1944): each
    // asks here, says its cost, and shows the request to send from the Mac.
    + (ask === "forget" ? `<div class="idform" data-ask="forget"><span>${esc(k.forgetSays)}</span>`
      + hostFloorHtml("Forgetting a stored token", hostLine("DELETE", `/api/sync/connections/${encodeURIComponent(id)}/token`))
      + `<div class="idacts"><button type="button" class="btn" data-trk="cancel">Close</button></div></div>` : "")
    + (ask === "remove" ? `<div class="idform" data-ask="remove"><span>${esc(k.removeSays)}</span>`
      + (k.canRemove ? hostFloorHtml("Removing a connection", hostLine("DELETE", `/api/sync/connections/${encodeURIComponent(id)}`)) : "")
      + `<div class="idacts"><button type="button" class="btn" data-trk="cancel">Close</button></div></div>` : "")
    + `<div class="idsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said aria-live="polite">${esc((said && said.text) || "")}</div></div>`;
}
function trkNewHtml() {
  const said = TRK.said[""];
  return `<div class="idcred" data-conn="">`
    + `<div class="idcl"><input type="text" data-field="label" placeholder="name this backlog" spellcheck="false" aria-label="Its name"><span class="idstate dim">new</span></div>`
    + `<div class="idfields"><label>Gateway URL<input type="text" data-field="gateway_url" placeholder="https://plane.example.com" spellcheck="false"></label>`
    + `<label>Plane personal token<input type="password" data-field="token" placeholder="plane_api_…" autocomplete="off" spellcheck="false"></label></div>`
    + `<span class="idsays">Saved once it has a gateway URL. The token is made in Plane, under your avatar → Settings → Personal access tokens.</span>`
    + `<div class="idacts"><span class="pgrow"></span><button type="button" class="btn" data-trk="cancel-new">Cancel</button></div>`
    + `<div class="idsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said aria-live="polite">${esc((said && said.text) || "")}</div></div>`;
}

function drawTracking() {
  if (!trkEl || NX.setting !== "tracking") return;
  // What was typed and not yet saved survives a redraw, card by card; a token only in the DOM.
  const typed = [...trkEl.querySelectorAll("[data-conn] input[data-field]")]
    .filter(i => i.value !== i.defaultValue)
    .map(i => ({ conn: i.closest("[data-conn]").dataset.conn, field: i.dataset.field, value: i.value }));
  const focus = document.activeElement && trkEl.contains(document.activeElement) && document.activeElement.dataset.field
    ? { conn: document.activeElement.closest("[data-conn]").dataset.conn, field: document.activeElement.dataset.field } : null;
  const conns = (TRK.status && TRK.status.connections) || [];
  const note = TRK.status ? trkNote(TRK.status) : null;
  let html = `<div class="phead"><h1>Work tracking</h1><span class="dim" id="trksub">${TRK.status ? `${conns.length} connection${conns.length === 1 ? "" : "s"}. ` : ""}Which backlog a box claims work from.</span></div>`;
  if (TRK.error) html += `<div class="idbanner bad" id="trkerr">${esc(TRK.error)}</div>`;
  else if (!TRK.status) html += `<div class="note">asking for the connections…</div>`;
  else html += `<div class="idbanner${note.tone === "wait" ? " wait" : ""}" id="trknote">${esc(note.says)}</div>`;
  if (TRK.said.top) html += `<div class="idsaid ${TRK.said.top.tone || ""}" id="trksaid">${esc(TRK.said.top.text)}</div>`;
  if (TRK.status) {
    html += `<div class="trkcards">${conns.map(trkCardHtml).join("")}${TRK.adding ? trkNewHtml() : ""}</div>`;
    html += `<div class="trkfoot">${TRK.adding ? "" : `<button type="button" class="btn" id="trkadd">Add a connection</button>`}</div>`;
  }
  trkEl.innerHTML = html;
  for (const t of typed) {
    const i = trkEl.querySelector(`[data-conn="${CSS.escape(t.conn)}"] input[data-field="${t.field}"]`);
    if (i) i.value = t.value;
  }
  if (focus) trkEl.querySelector(`[data-conn="${CSS.escape(focus.conn)}"] input[data-field="${focus.field}"]`)?.focus();
}

// The answer of every write is the new `GET /api/sync`, with a `warning` when something is left
// to do (a token that could not be revoked yet).
async function trkSend(url, init) {
  const r = await fetch(url, init);
  if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
  return r.json();
}
async function trkSave(card) {
  const id = card.dataset.conn;
  const val = f => card.querySelector(`[data-field="${f}"]`).value;
  const body = trkSaveBody(id, { label: val("label"), gateway_url: val("gateway_url"), token: val("token") });
  if (!id && !body.gateway_url) return;
  // A new connection is made once: a second change while it is being saved would make another.
  if (!id && TRK.making) return;
  if (!id) TRK.making = true;
  TRK.said[id] = { text: "saving…", tone: "" };
  drawTracking();
  const before = new Set(((TRK.status && TRK.status.connections) || []).map(c => c.id));
  try {
    const s = await trkSend("/api/sync/connections", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    TRK.status = s;
    let saved = id;
    if (!id) {
      saved = ((s.connections || []).find(c => !before.has(c.id)) || {}).id || "";
      TRK.adding = false; delete TRK.said[""];
    }
    if (saved) TRK.said[saved] = { text: body.token ? "Saved, with its token." : "Saved.", tone: "ok" };
  } catch (e) {
    TRK.said[id] = { text: `Not saved: ${e.message}`, tone: "bad" };
    if (!id) TRK.making = false;
    drawTracking();
    return;
  }
  if (!id) TRK.making = false;
  // The card is drawn from the server's answer, not from what was typed: the token field is
  // emptied, so a saved token is not left typed on the page.
  for (const i of trkEl.querySelectorAll(`[data-conn="${CSS.escape(id)}"] input[data-field]`)) i.value = i.defaultValue;
  drawTracking();
}
if (trkEl) {
  trkEl.addEventListener("change", e => {
    const card = e.target.closest("[data-conn]");
    if (card && e.target.dataset.field) trkSave(card);
  });
  trkEl.addEventListener("click", e => {
    const t = e.target;
    if (t.closest("#trkadd")) {
      TRK.adding = true; delete TRK.said.top;
      drawTracking();
      trkEl.querySelector('[data-conn=""] [data-field="gateway_url"]')?.focus();
      return;
    }
    const b = t.closest("[data-trk]");
    if (!b) return;
    const id = b.closest("[data-conn]")?.dataset.conn || "";
    const act = b.dataset.trk;
    if (act === "cancel-new") { TRK.adding = false; delete TRK.said[""]; drawTracking(); }
    else if (act === "cancel") { TRK.ask = null; drawTracking(); }
    else if (act === "forget" || act === "remove") { TRK.ask = { id, kind: act }; delete TRK.said[id]; drawTracking(); }
  });
}
