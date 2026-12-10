// ---------- a box's settings, beside its tabs (screen 12, SKEIN-1593) ----------
//
// The existing routes: `GET /api/boxes/<name>/settings` for what is set and what is in force, and
// one POST per setting (`tracking`, `identity`, `disk`, `git-scope`, `privileged`). Each change is
// saved as it is made, alone, and its row says whether it saved or the server's reason it did not.
// Each setting says when it takes effect; which is which is cockpit/src/boxview.mjs's
// `BOX_SETTING_WHEN`, from the code that reads each one.
//
// Not here yet: renaming a box (no route renames one), starting the agent with the sandbox (no
// setting holds it), and Stop and Delete, which are the Destroy and stop item's (plan 1.10).
const boxSetEl = document.getElementById("boxset");
let boxSetOpen = false;
let boxSetTicket = 0;
let boxSetFor = "";

function toggleBoxSettings() {
  boxSetOpen = !boxSetOpen;
  boxSetEl.hidden = !boxSetOpen;
  renderBoxHead();
  if (boxSetOpen) loadBoxSettings(NX.box);
  const s = termOnScreen();
  if (s) requestAnimationFrame(() => fitTerm(s));
}
async function loadBoxSettings(name) {
  if (!name) return;
  const ticket = ++boxSetTicket;
  if (boxSetFor !== name) boxSetEl.innerHTML = `<div class="bshead"><h2>Settings</h2></div><div class="note">asking for this box's settings…</div>`;
  boxSetFor = name;
  let cur, sync;
  try {
    [cur, sync] = await Promise.all([
      boxAsk(`/api/boxes/${encodeURIComponent(name)}/settings`),
      boxAsk("/api/sync").catch(() => ({ connections: [] })),
    ]);
  } catch (e) {
    if (ticket === boxSetTicket) boxSetEl.innerHTML = `<div class="bshead"><h2>Settings</h2></div><div class="note" id="bsnote">could not read ${esc(name)}'s settings: ${esc(e.message)}</div>`;
    return;
  }
  if (ticket !== boxSetTicket) return;
  renderBoxSettings(name, boxSettingRows(cur, (sync && sync.connections) || []));
}
function settingControl(r) {
  const dis = r.disabled ? " disabled" : "";
  if (r.kind === "select") {
    return `<select data-set="${r.key}"${dis}>${r.options.map(o => `<option value="${esc(o.value)}"${o.value === r.value ? " selected" : ""}>${esc(o.label)}</option>`).join("")}</select>`;
  }
  if (r.kind === "text") return `<input type="text" data-set="${r.key}" value="${esc(r.value)}" placeholder="${esc(r.placeholder)}" spellcheck="false"${dis}>`;
  if (r.kind === "pair") {
    return `<span class="bspair"><input type="text" data-set="${r.key}" data-i="0" value="${esc(r.value[0])}" placeholder="${esc(r.placeholder[0])}" spellcheck="false" aria-label="Name">`
      + `<input type="text" data-set="${r.key}" data-i="1" value="${esc(r.value[1])}" placeholder="${esc(r.placeholder[1])}" spellcheck="false" aria-label="Email"></span>`;
  }
  if (r.kind === "switch") return `<button type="button" class="sw${r.value ? " on" : ""}" role="switch" aria-checked="${r.value}" data-set="${r.key}"${dis}><span></span></button>`;
  return `<span class="mono">${esc(r.value)}</span>`;
}
function renderBoxSettings(name, rows) {
  boxSetEl.innerHTML = `<div class="bshead"><h2>Settings</h2><span class="dim mono">${esc(name)}</span><span class="grow"></span>`
    + `<button type="button" class="btn quiet" id="bsclose" aria-label="Close the settings">×</button></div>`
    + `<div class="bsrows">${rows.map(r => `<div class="bsrow" data-row="${r.key}"><div class="bsk"><span class="bsl">${esc(r.label)}</span>`
      + `<span class="bswhen">${esc(r.when)}</span></div><div class="bsv">${settingControl(r)}</div>`
      + (r.hint ? `<div class="bshint dim">${esc(r.hint)}</div>` : "")
      + `<div class="bssaid" data-said="${r.key}" aria-live="polite"></div></div>`).join("")}</div>`
    + `<div class="bsfoot dim">Each change is saved as you make it.</div>`;
}
// Save one setting: its write alone, then the panel read again so it shows what is now in force.
async function saveBoxSetting(name, key, value) {
  const w = boxSettingWrite(key, value);
  if (!w) return;
  const said = boxSetEl.querySelector(`[data-said="${key}"]`);
  if (said) { said.textContent = "saving…"; said.className = "bssaid"; }
  let warning = "";
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/${w.path}`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(w.body),
    });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    if (r.status === 200) warning = ((await r.json().catch(() => ({}))).warning) || "";
  } catch (e) {
    if (said) { said.textContent = `Not saved: ${e.message}`; said.className = "bssaid bad"; }
    return;
  }
  if (boxSetFor !== name) return;
  await loadBoxSettings(name);
  const again = boxSetEl.querySelector(`[data-said="${key}"]`);
  if (again) { again.textContent = warning ? `Saved, but ${warning}` : "Saved."; again.className = `bssaid${warning ? " bad" : " ok"}`; }
}
boxSetEl.addEventListener("click", e => {
  if (e.target.closest("#bsclose")) { toggleBoxSettings(); return; }
  const sw = e.target.closest("button.sw[data-set]");
  if (sw && !sw.disabled) saveBoxSetting(boxSetFor, sw.dataset.set, !sw.classList.contains("on"));
});
boxSetEl.addEventListener("change", e => {
  const el = e.target.closest("[data-set]");
  if (!el) return;
  const key = el.dataset.set;
  if (key === "identity") {
    const [n, m] = boxSetEl.querySelectorAll('[data-set="identity"]');
    saveBoxSetting(boxSetFor, key, [n.value, m.value]);
  } else saveBoxSetting(boxSetFor, key, el.value);
});
