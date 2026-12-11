// ---------- Settings → Keyboard shortcuts, and `?` (SKEIN-1727) ----------
//
// The keys /next acts on, rendered from `nextKeySheet` (cockpit/src/keys.mjs) with the actions
// boot.js's dispatcher handles, so the list is the dispatcher's own: a key the page does not act
// on is not listed, and one it starts acting on appears. `?` and the palette open it.
//
// **It places itself**, as Settings → Fleet does (fleetset.js): its nav button and page are added
// here, and `showSetting` and `loadView` are wrapped so "keys" is a Settings page a reload comes
// back to. This file's include line must come after fleetset.js's and before boot.js's, which
// calls `loadView`.
const ksEl = (() => {
  const page = document.querySelector(".setpage");
  const nav = page && page.querySelector(".setnav");
  if (!page || !nav) return null;
  const b = document.createElement("button");
  b.type = "button"; b.className = "navi"; b.dataset.setting = "keys";
  b.innerHTML = `<span class="t">Keyboard shortcuts</span>`;
  nav.insertBefore(b, nav.querySelector(".note"));
  const body = document.createElement("div");
  body.className = "setbody"; body.id = "keysheet"; body.hidden = true;
  body.setAttribute("aria-label", "Keyboard shortcuts");
  page.appendChild(body);
  return body;
})();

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

const ksShowBase = showSetting;
showSetting = function (which) {
  if (which) NX.setting = which;
  if (NX.setting !== "keys") {
    if (ksEl) ksEl.hidden = true;
    return ksShowBase();
  }
  for (const b of document.querySelectorAll(".setnav [data-setting]")) {
    const on = b.dataset.setting === "keys";
    b.classList.toggle("on", on);
    if (on) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
  }
  for (const el of document.querySelectorAll(".setpage .setbody")) el.hidden = el !== ksEl;
  if (NX.place !== "settings") return;
  drawKeySheet();
  saveView();
};
const ksLoadViewBase = loadView;
loadView = function () {
  ksLoadViewBase();
  try {
    const v = JSON.parse(localStorage.getItem(NX_SAVED) || "null");
    if (v && v.setting === "keys") NX.setting = "keys";
  } catch { /* a convenience */ }
};
