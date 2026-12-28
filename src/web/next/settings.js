// ---------- Settings' pages, declared once (SKEIN-1754) ----------
//
// Every page under Settings is one row here: its key (what `NX.setting` holds and a reload brings
// back), its label in the nav, the id of its body, and how it draws once it is on screen. The nav's
// buttons and the bodies are made from this list, `showSetting` dispatches on it, `loadView`
// (state.js) brings back only a key it names, and the palette (palette.js) offers one Places row
// per page. A new page is one row here and its part's include line in shell.html; nothing else
// names it.
//
// `show` runs only while Settings is on screen, after the page's body is unhidden, so a page may
// read its body's `hidden` to know it is the one showing. The functions it calls are declared by
// the page's own part, later in the one script; they are looked up when `show` runs, not here.
// `left` runs whenever another page or another place is shown, so it may run with nothing to do.
// `again` reads the page's values again when the tab gets the focus, since another tab or a command
// may have changed them; what is typed in a field and not saved stays in it (typed.js).
// `find` is what the palette calls the page where its nav label alone would read as something else
// (Fleet is also a place), and `hint` replaces the palette's "Settings" beside it.
//
// This part's include line comes right after state.js's: the bodies have to exist before the parts
// that look them up by id (cost.js, identities.js, update.js, fleetset.js, packages.js, machines.js, tracking.js, keys.js).
const SETTING_PAGES = [
  { key: "cost", label: "Cost", body: "cost", show: () => renderCost() },
  { key: "identities", label: "GitHub identities", body: "identities", show: () => { drawIds(); loadIds(); } },
  { key: "update", label: "Update", find: "Update skein", body: "update", show: () => showUpdate() },
  { key: "fleet", label: "Fleet", find: "Fleet settings", body: "fleetset", show: () => { drawFleetSet(); loadFleetSet(); }, again: () => loadFleetSet() },
  { key: "packages", label: "System packages", body: "syspackages", show: () => showPackages(), again: () => loadPackages(), left: () => packagesLeft() },
  { key: "machines", label: "Other machines", body: "othermachines", show: () => { drawMachines(); loadMachines(); }, again: () => loadMachines() },
  { key: "tracking", label: "Work tracking", body: "tracking", show: () => showTracking(), again: () => loadTracking() },
  { key: "import", label: "Import a repo", find: "Import a repo from a file", body: "repoimport", show: () => drawRepoImport(), left: () => repoImportLeft() },
  { key: "keys", label: "Keyboard shortcuts", hint: "?", body: "keysheet", show: () => drawKeySheet() },
];
const settingPage = key => SETTING_PAGES.find(p => p.key === key) || null;

// The nav's buttons and the pages' bodies, in the list's order; the first is the one shown until
// another is chosen.
(() => {
  const page = document.querySelector(".setpage");
  const nav = page && page.querySelector(".setnav");
  if (!page || !nav) return;
  SETTING_PAGES.forEach((p, i) => {
    const b = document.createElement("button");
    b.type = "button"; b.className = "navi"; b.dataset.setting = p.key;
    b.innerHTML = `<span class="t">${esc(p.label)}</span>`
      + (p.key === "update" ? `<span class="dim" id="updatenote" style="font-size:11px"></span>` : "");
    nav.appendChild(b);
    const body = document.createElement("div");
    body.className = "setbody"; body.id = p.body; body.hidden = i > 0;
    body.setAttribute("aria-label", p.label);
    page.appendChild(body);
  });
  // On a phone a page covers the list, with this over it (phone.css).
  const back = document.createElement("button");
  back.type = "button"; back.className = "btn quiet setback"; back.id = "setback"; back.textContent = "‹ Settings";
  back.addEventListener("click", () => { NX.settingOpen = false; showSetting(); });
  page.insertBefore(back, nav);
  nav.addEventListener("click", e => {
    const b = e.target.closest("[data-setting]");
    if (b) showSetting(b.dataset.setting);
  });
})();

// Tell every page of Settings but `shown` that it is not on screen; with none, all of them.
function settingsLeft(shown = null) {
  for (const p of SETTING_PAGES) if (p !== shown && p.left) p.left();
}
window.addEventListener("focus", () => {
  const p = settingPage(NX.setting);
  if (p && p.again && settingShown(p.key)) p.again();
});
const settingShown = key => NX.place === "settings" && NX.settingOpen && NX.setting === key;
// Which of Settings' pages is on screen, or on a phone the list of them. `go("settings")` comes here;
// a key the list does not name shows its first page.
function showSetting(which) {
  if (which) NX.setting = which;
  if (which || !phOn()) NX.settingOpen = true;
  const on = NX.settingOpen ? settingPage(NX.setting) || SETTING_PAGES[0] : null;
  document.querySelector(".setpage").classList.toggle("open", !!on);
  for (const b of document.querySelectorAll(".setnav [data-setting]")) {
    const it = !!on && b.dataset.setting === on.key;
    b.classList.toggle("on", it);
    if (it) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
  }
  for (const el of document.querySelectorAll(".setpage .setbody")) el.hidden = !on || el.id !== on.body;
  if (NX.place !== "settings") return;
  settingsLeft(on);
  if (on) on.show();
  saveView();
  phNote();
}
