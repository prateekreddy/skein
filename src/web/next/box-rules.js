// ---------- a box's Rules: the standing rules it keeps (SKEIN-1593) ----------
//
// The box's own file, `~/.local/state/skein/standing-rules.md`, which `/skein-rule` and the
// `remember_rule` tool add to and the keeper re-reads into every compaction
// (src/plugin/hooks/keeper.ts). The server reads it inside the box (`/api/boxes/<name>/rules`,
// src/box_rules.rs), since the HOME in that path is the box's private one. Read-only until phase 4
// gives rules their own place.
const rulesPane = document.getElementById("bp-rules");
const rulesRead = new Map();   // box -> the last answer, for the tab's count
const rulesShown = name => NX.place === "box" && NX.box === name && paneOf(name) === "rules";

async function loadRules(name) {
  try {
    rulesRead.set(name, await boxAsk(`/api/boxes/${encodeURIComponent(name)}/rules`));
    return null;
  } catch (e) {
    rulesRead.delete(name);
    return e.message;
  } finally {
    if (NX.place === "box" && NX.box === name) renderBoxTabs();
  }
}
async function showRules(name) {
  if (!rulesRead.has(name)) rulesPane.innerHTML = `<div class="note">asking the box…</div>`;
  const failed = await loadRules(name);
  if (!rulesShown(name)) return;
  if (failed) { rulesPane.innerHTML = `<div class="note" id="rulesnote">could not read this box's rules: ${esc(failed)}</div>`; return; }
  const r = rulesRead.get(name);
  const list = r.rules.map((t, i) => `<li class="rule"><span class="rn mono">${i + 1}</span><span class="rt">${esc(t)}</span></li>`).join("");
  rulesPane.innerHTML = `<div class="rhd"><h2>Standing rules</h2><span class="dim">kept across every compaction</span></div>`
    + (list ? `<ol class="rules" id="ruleslist">${list}</ol>` : "")
    + (r.note ? `<div class="note" id="rulesnote">${esc(r.note)}</div>` : "")
    + `<div class="rfoot2 dim">Read from <span class="mono">${esc(r.path)}</span> in the box. Changing them from here comes later; for now the box records one when asked to remember it.</div>`;
}
