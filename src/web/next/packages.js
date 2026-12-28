// ---------- Settings → System packages (SKEIN-2183) ----------
//
// The apt and npm packages the owner approved, which skein installs again in a rebuilt sandbox
// (`GET /api/fleet/packages`): which boxes asked, when it was approved, and whether it is installed.
// Remove asks in the row, then takes the approval back (`POST /api/fleet/packages/remove`), which
// answers the list as it then is. It uninstalls nothing, and the page says so.
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js).
const PKG = { list: null, error: "", ask: "", busy: false, said: "", tone: "" };
let pkgTicket = 0; // a read answered after a later read or a Remove is dropped
const pkgEl = document.getElementById("syspackages");
const pkgKey = p => `${p.kind}:${p.name}`;

function showPackages() { drawPackages(); loadPackages(); }
// What was asked and said goes with the page, and not with a window turned or resized under it.
function packagesLeft() { Object.assign(PKG, { ask: "", said: "", tone: "" }); }

async function loadPackages() {
  const ticket = ++pkgTicket;
  let list = null, error = "";
  try { list = await readOrWhy("/api/fleet/packages"); } catch (e) { error = e.message; }
  if (ticket !== pkgTicket) return;
  if (list) PKG.list = list;
  PKG.error = error;
  drawPackages();
}

function pkgRowHtml(p) {
  const key = pkgKey(p);
  const at = new Date(p.at || "");
  const day = Number.isNaN(at.getTime()) ? "" : at.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  const asked = p.boxes.length ? `Asked for by ${p.boxes.join(", ")}` : "The box that asked for it is gone";
  return `<div class="idcred" data-pkg="${esc(key)}"><div class="idcl"><span class="mono">${esc(p.name)}</span><span class="dim">${esc(p.kind)}</span>`
    + `<span class="idstate ${p.not_installed ? "bad" : "ok"}">${p.not_installed ? "not installed" : "installed"}</span><span class="pgrow"></span>`
    + (PKG.ask === key ? "" : `<button type="button" class="btn danger" data-pkgask="${esc(key)}"${PKG.busy ? " disabled" : ""} aria-label="Remove ${esc(p.name)}">Remove</button>`) + `</div>`
    + `<span class="idsays">${esc(`${asked}${day ? `, approved ${day}` : ""}.`)}</span>`
    + (p.not_installed ? `<span class="idsays">${esc(`The last box start could not install it: ${p.not_installed}`)}</span>` : "")
    + (PKG.ask === key ? `<div class="idform"><span>${esc(`Take back your approval of ${p.name}? To have it again, a box has to ask and you approve it.`)}</span><div class="idacts">`
      + `<button type="button" class="btn" data-pkgkeep${PKG.busy ? " disabled" : ""}>Keep it</button>`
      + `<button type="button" class="btn danger" data-pkggo="${esc(key)}"${PKG.busy ? " disabled" : ""}>Remove ${esc(p.name)}</button></div></div>` : "")
    + `</div>`;
}

function drawPackages() {
  if (!pkgEl || pkgEl.hidden) return;
  let html = `<div class="phead"><h1>System packages</h1><span class="dim">What you approved, installed for every box.</span></div>`
    + `<div class="idbanner">Remove takes your approval back; the package stays installed for every box until the fleet’s sandbox is made again, and is not installed after that.</div>`;
  if (PKG.said) html += `<div class="idsaid ${PKG.tone} pkgsaid" id="pkgsaid" aria-live="polite">${esc(PKG.said)}</div>`;
  if (PKG.error) html += unreadNote("the packages you approved", PKG.error);
  else if (!PKG.list) html += `<div class="note">asking…</div>`;
  else if (!PKG.list.length) html += `<div class="note">No packages. A box asks for one in the Inbox, and the ones you approve there are listed here.</div>`;
  else html += `<div class="pkgrows">${PKG.list.map(pkgRowHtml).join("")}</div>`;
  redraw(pkgEl, html);
}

async function pkgRemove(key) {
  const p = (PKG.list || []).find(x => pkgKey(x) === key);
  if (!p || PKG.busy) return;
  PKG.busy = true;
  drawPackages();
  try {
    const list = await ask("/api/fleet/packages/remove", { method: "POST", json: { kind: p.kind, name: p.name } });
    pkgTicket++;
    Object.assign(PKG, { list, error: "", said: `${p.name} is removed.`, tone: "ok" });
  } catch (e) {
    Object.assign(PKG, { said: `Not removed: ${e.message}`, tone: "bad" });
  }
  Object.assign(PKG, { ask: "", busy: false });
  drawPackages();
}

if (pkgEl) {
  const style = document.createElement("style");
  style.textContent = `
  #syspackages .pkgrows { margin-top:8px; border-bottom:1px solid var(--line); }
  #syspackages .pkgsaid { padding:8px 16px 0; }`;
  document.head.appendChild(style);
  pkgEl.addEventListener("click", e => {
    const b = e.target.closest("button");
    if (!b) return;
    if ("readagain" in b.dataset) loadPackages();
    else if (b.dataset.pkgask) { Object.assign(PKG, { ask: b.dataset.pkgask, said: "", tone: "" }); drawPackages(); }
    else if ("pkgkeep" in b.dataset) { PKG.ask = ""; drawPackages(); }
    else if (b.dataset.pkggo) pkgRemove(b.dataset.pkggo);
  });
}
