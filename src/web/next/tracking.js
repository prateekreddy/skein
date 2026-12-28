// ---------- Settings → Work tracking (SKEIN-1723) ----------
//
// One card per connection, each its gateway URL and the Plane token skein mints each box its own
// token with, saved whole as a field changes; Forget takes the stored token back and Remove the
// connection, each asked in its card first and pressed only once the connection's name is typed
// (SKEIN-1944); and Add a connection, a blank card that saves once it
// has a URL. What each says is cockpit/src/tracking.mjs; this asks and draws. A repo chooses its
// connection on its page (repo.js) and a box is wired up from its settings (box-settings.js).
//
// The routes are the existing ones: `GET /api/sync`, `POST /api/sync/connections` (the whole card;
// a token only when one was typed), `DELETE /api/sync/connections/<id>/token` and
// `DELETE /api/sync/connections/<id>`, each with `{"name": <typed>}` and answering the new `GET /api/sync` with a `warning` when
// there is something left to do.
//
// A token is typed into a password field and read from it when the request is made. It is never
// put in `TRK`, in the page's HTML, or in anything said back.
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js), which makes its nav button and
// its body and calls `showTracking` when it is chosen. Its own styles are added here.
const TRK = { status: null, error: "", adding: false, blank: null, ask: null, said: {}, busy: "" };
// What is kept of a card over a reload (typed.js), by its connection; "" is the blank one's. Never
// its token.
const TRK_KEPT = ["label", "gateway_url"];
const trkKept = (field, id) => `tracking/${field}${id ? `/${id}` : ""}`;
if (TRK_KEPT.some(f => FORM_WORDS.has(trkKept(f, "")))) { TRK.adding = true; TRK.blank = { id: "" }; }
// Moved by each read as it starts and by each write as it is answered: a read answered after either
// is older than what is on the page, and is dropped.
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
  const said = TRK.said[id] || (TRK_KEPT.some(f => twUnsaved(trkKept(f, id), c[f])) ? { text: NOT_SAVED_YET, tone: "" } : null);
  return `<div class="idcred" data-conn="${esc(id)}" data-subject="${esc(id)}">`
    + `<div class="idcl"><input type="text" data-field="label" data-keep="tracking/label" value="${esc(c.label)}" placeholder="name this backlog" spellcheck="false" aria-label="Its name">`
    + `<span class="idstate ${k.tone}" data-state>${esc(k.state)}</span><span class="dim mono">${esc(id)}</span></div>`
    + `<div class="idfields"><label>Gateway URL<input type="text" data-field="gateway_url" data-keep="tracking/gateway_url" data-keep-address value="${esc(c.gateway_url)}" placeholder="https://plane.example.com" spellcheck="false"></label>`
    + `<label>Plane personal token<input type="password" data-field="token" placeholder="${esc(k.tokenHint)}" autocomplete="off" spellcheck="false"></label></div>`
    + `<span class="idsays">Used once per box, here on this machine, to mint that box its own token. No box is given this one.</span>`
    + `<div class="idacts"><span class="idsays" data-used>${esc(k.used)}</span><span class="pgrow"></span>`
    + (c.token_set ? `<button type="button" class="btn" data-trk="forget"${busy ? " disabled" : ""}>Forget token</button>` : "")
    + `<button type="button" class="btn danger" data-trk="remove"${busy ? " disabled" : ""}>Remove</button></div>`
    + (ask === "forget" ? `<div class="idform" data-ask="forget"><span>${esc(k.forgetSays)}</span>${trkTypedHtml(c, busy)}<div class="idacts">`
      + `<button type="button" class="btn" data-trk="cancel">Keep it</button><button type="button" class="btn danger" data-trk="forget-go"${busy || !trkArmed(c, TRK.ask.typed) ? " disabled" : ""}>Forget the token</button></div></div>` : "")
    + (ask === "remove" ? `<div class="idform" data-ask="remove"><span>${esc(k.removeSays)}</span>${k.canRemove ? trkTypedHtml(c, busy) : ""}<div class="idacts">`
      + `<button type="button" class="btn" data-trk="cancel">${k.canRemove ? "Keep it" : "Close"}</button>`
      + (k.canRemove ? `<button type="button" class="btn danger" data-trk="remove-go"${busy || !trkArmed(c, TRK.ask.typed) ? " disabled" : ""}>Remove ${esc(trkName(c))}</button>` : "") + `</div></div>` : "")
    + `<div class="idsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said aria-live="polite">${esc((said && said.text) || "")}</div></div>`;
}
// The field Remove and Forget token are armed by: the connection's name, typed (SKEIN-1944).
function trkTypedHtml(c, busy) {
  return `<label class="rptype"><span>Type <span class="mono">${esc(trkName(c))}</span> to confirm</span><input type="text" data-trktyped value="${esc(TRK.ask.typed || "")}" spellcheck="false" autocomplete="off" aria-label="The connection's name"${busy ? " disabled" : ""}></label>`;
}
const trkConn = id => ((TRK.status && TRK.status.connections) || []).find(c => c.id === id) || null;
function trkNewHtml() {
  const said = TRK.said[""];
  return `<div class="idcred" data-conn="" data-subject="">`
    + `<div class="idcl"><input type="text" data-field="label" data-keep="tracking/label" placeholder="name this backlog" spellcheck="false" aria-label="Its name"><span class="idstate dim">new</span></div>`
    + `<div class="idfields"><label>Gateway URL<input type="text" data-field="gateway_url" data-keep="tracking/gateway_url" data-keep-address placeholder="https://plane.example.com" spellcheck="false"></label>`
    + `<label>Plane personal token<input type="password" data-field="token" placeholder="plane_api_…" autocomplete="off" spellcheck="false"></label></div>`
    + `<span class="idsays">Saved once it has a gateway URL. The token is made in Plane, under your avatar → Settings → Personal access tokens.</span>`
    + `<div class="idacts"><span class="pgrow"></span><button type="button" class="btn" data-trk="cancel-new">Cancel</button></div>`
    + `<div class="idsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said aria-live="polite">${esc((said && said.text) || "")}</div></div>`;
}

function drawTracking() {
  if (!trkEl || NX.setting !== "tracking") return;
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
  // What was typed and not yet saved survives it, card by card (redraw.js): each card's
  // subject is its connection, so a token typed in one card is never put in another's field.
  redraw(trkEl, html);
}

// The answer of every write is the new `GET /api/sync`, with a `warning` when something is left
// to do (a token that could not be revoked yet).
const trkSend = (url, init) => ask(url, { line: true, ...init });
// One save at a time, each the card as it was when the field was left. What is typed in the card
// meanwhile stays (`rdSent`, redraw.js).
let trkSaving = Promise.resolve();
function trkSave(card) {
  const field = f => card.querySelector(`[data-field="${f}"]`);
  const fields = ["label", "gateway_url", "token"].map(field);
  if (!card.dataset.conn && !field("gateway_url").value.trim()) return;
  const [label, gateway_url, token] = fields.map(f => f.value);
  const settle = rdSent(fields);
  const to = card.dataset.conn ? { id: card.dataset.conn } : TRK.blank;
  trkSaving = trkSaving.then(() => trkSaveCard(to, { label, gateway_url, token }, settle));
}
// `to` is whose card it is. The blank one's (`TRK.blank`) has its id once a save made the
// connection, so a second change queued behind that one changes it rather than making another.
async function trkSaveCard(to, sent, settle) {
  const id = to.id;
  if (id ? !trkConn(id) : !TRK.adding || to !== TRK.blank) return;
  const body = trkSaveBody(id, sent);
  TRK.said[id] = { text: "saving…", tone: "" };
  // After the event the save began in: a Tab out of a field fires its change before the focus moves,
  // and the field it is going to would be replaced on the way.
  setTimeout(drawTracking);
  const before = new Set(((TRK.status && TRK.status.connections) || []).map(c => c.id));
  try {
    const s = await trkSend("/api/sync/connections", { method: "POST", json: body });
    TRK.status = s; trkTicket++;
    let saved = id;
    if (!id) {
      saved = ((s.connections || []).find(c => !before.has(c.id)) || {}).id || "";
      TRK.adding = false; delete TRK.said[""];
      // The blank card is that connection's from here, so what is being typed in it stays.
      to.id = saved;
      const card = trkEl.querySelector('[data-conn=""]');
      if (card && saved) { card.dataset.conn = saved; card.dataset.subject = saved; }
    }
    // What was sent is kept no longer; what was typed since is, as the connection's.
    for (const f of TRK_KEPT) {
      const words = FORM_WORDS.get(trkKept(f, id));
      if (words === undefined) continue;
      FORM_WORDS.delete(trkKept(f, id));
      if (words.trim() !== sent[f].trim()) FORM_WORDS.set(trkKept(f, saved), words);
    }
    settle(true);
    if (saved) TRK.said[saved] = { text: body.token ? "Saved, with its token." : "Saved.", tone: "ok" };
  } catch (e) {
    TRK.said[id] = { text: `Not saved: ${e.message}`, tone: "bad" };
  }
  // The card is drawn from the server's answer, not from what was typed: the token field is
  // emptied, so a saved token is not left typed on the page.
  drawTracking();
}
// The connection's name as typed goes with the press, and the server refuses it without
// (`tracking::connection_confirm_refused`).
async function trkDrop(id, kind) {
  const typed = (TRK.ask && TRK.ask.id === id && TRK.ask.typed) || "";
  if (!trkArmed(trkConn(id), typed) || TRK.busy) return;
  TRK.busy = id;
  drawTracking();
  const url = kind === "forget" ? `/api/sync/connections/${encodeURIComponent(id)}/token` : `/api/sync/connections/${encodeURIComponent(id)}`;
  try {
    const s = await trkSend(url, { method: "DELETE", json: { name: typed.trim() } });
    TRK.status = s; trkTicket++; TRK.ask = null;
    const said = kind === "forget" ? "Its token is forgotten." : `${id} is removed.`;
    if (kind === "forget") TRK.said[id] = { text: s.warning ? `${said} ${s.warning}` : said, tone: s.warning ? "bad" : "ok" };
    else {
      TRK.said.top = { text: s.warning ? `${said} ${s.warning}` : said, tone: s.warning ? "bad" : "ok" };
      for (const f of TRK_KEPT) FORM_WORDS.delete(trkKept(f, id));
    }
  } catch (e) {
    TRK.said[id] = { text: `${kind === "forget" ? "Not forgotten" : "Not removed"}: ${e.message}`, tone: "bad" };
  }
  TRK.busy = "";
  drawTracking();
}

if (trkEl) {
  trkEl.addEventListener("change", e => {
    const card = e.target.closest("[data-conn]");
    if (card && e.target.dataset.field) trkSave(card);
  });
  // The typed name arms the press in place: a redraw would take the caret out of the field.
  trkEl.addEventListener("input", e => {
    if (!e.target.hasAttribute("data-trktyped") || !TRK.ask) return;
    TRK.ask.typed = e.target.value;
    const go = trkEl.querySelector(`[data-conn="${CSS.escape(TRK.ask.id)}"] [data-trk="${TRK.ask.kind}-go"]`);
    if (go) go.disabled = !trkArmed(trkConn(TRK.ask.id), TRK.ask.typed) || !!TRK.busy;
  });
  trkEl.addEventListener("keydown", e => {
    if (e.key !== "Enter" || !e.target.hasAttribute("data-trktyped") || !TRK.ask) return;
    e.preventDefault();
    trkDrop(TRK.ask.id, TRK.ask.kind);
  });
  trkEl.addEventListener("click", e => {
    const t = e.target;
    if (t.closest("#trkadd")) {
      TRK.adding = true; TRK.blank = { id: "" }; delete TRK.said.top;
      drawTracking();
      trkEl.querySelector('[data-conn=""] [data-field="gateway_url"]')?.focus();
      return;
    }
    const b = t.closest("[data-trk]");
    if (!b) return;
    const id = b.closest("[data-conn]")?.dataset.conn || "";
    const act = b.dataset.trk;
    if (act === "cancel-new") { TRK.adding = false; for (const f of TRK_KEPT) FORM_WORDS.delete(trkKept(f, "")); delete TRK.said[""]; drawTracking(); }
    else if (act === "cancel") { TRK.ask = null; drawTracking(); }
    else if (act === "forget" || act === "remove") {
      TRK.ask = { id, kind: act, typed: "" }; delete TRK.said[id]; drawTracking();
      trkEl.querySelector(`[data-conn="${CSS.escape(id)}"] [data-trktyped]`)?.focus();
    }
    else if (act === "forget-go") trkDrop(id, "forget");
    else if (act === "remove-go") trkDrop(id, "remove");
  });
}
