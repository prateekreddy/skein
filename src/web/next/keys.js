// ---------- Settings → Keyboard shortcuts, and `?` (SKEIN-1727) ----------
//
// The keys the page acts on, rendered from `nextKeySheet` (cockpit/src/keys.mjs) with the actions
// boot.js's dispatcher handles, so the list is the dispatcher's own: a key the page does not act
// on is not listed, and one it starts acting on appears. `?` and the palette open it.
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js), which makes its nav button and
// its body and calls `drawKeySheet` when it is chosen.
const ksEl = document.getElementById("keysheet");

function drawKeySheet() {
  if (!ksEl) return;
  const kbd = k => k === "…" ? `<span class="dim">…</span>` : `<kbd>${esc(glyph(k))}</kbd>`;
  ksEl.innerHTML = `<div class="phead"><h1>Keyboard shortcuts</h1></div><div class="kswrap">`
    + nextKeySheet(MAC, Object.keys(NX_KEY_ACTS)).map(s => `<section class="kssec"><div class="lab">${esc(s.sec)}</div>`
      + s.items.map(([keys, says]) => `<div class="ksrow"><span class="kskeys">${keys.map(kbd).join(" ")}</span>`
        + `<span class="kssays">${esc(says)}</span></div>`).join("")
      + `</section>`).join("")
    + `</div>`;
}
function openKeySheet() {
  NX.setting = "keys";
  go("settings");
}
