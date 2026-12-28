// ---------- what the page knows (SKEIN-1587) ----------
//
// One object rather than a dozen globals: this script shares its global scope with the bundle
// (`/vendor/cockpit.js`), and a `const` here with a name the bundle also declares is a SyntaxError
// that blanks the whole page. Everything else on the page reads and writes this.
const esc = s => String(s == null ? "" : s).replace(/[&<>"']/g, c =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;", "'": "&#39;" }[c]));

// The page's one Copy button, drawn right after the text it copies. "Copied" only once it is: a page
// with no clipboard (one served over plain http from another machine) selects that text instead, for
// the person's own copy.
const copyButton = (text, cls = "btn") => `<button type="button" class="${cls}" data-copy="${esc(text)}">Copy</button>`;
document.addEventListener("click", e => {
  const copy = e.target.closest?.("[data-copy]");
  if (!copy) return;
  const select = () => getSelection().selectAllChildren(copy.previousElementSibling);
  if (!navigator.clipboard?.writeText) { select(); return; }
  navigator.clipboard.writeText(copy.dataset.copy).then(() => { copy.textContent = "Copied"; }, select);
});

const NX = {
  boxes: [],          // /api/boxes
  repos: [],          // /api/repos ids, so a repo with no box still has its line
  archived: [],       // the archived ones among them, which the rail leaves out (SKEIN-1657)
  reposAt: 0,         // when /api/repos last answered, so "no repos yet" is said only once it has
  archivedNotes: {},  // what the rail says after each archived one's name: moved, moving, archived (SKEIN-1778)
  queue: [],          // /api/queue's `waiting` rows
  standing: null,     // and its `standing`, which the Inbox's headline and the tab title say
  queueAt: 0,         // when they arrived, so their ages keep advancing
  health: null,       // /api/health, for the logins the Inbox lists (inbox.js, cockpit/src/login.mjs)
  boxesAt: 0,
  unread: { boxes: "", queue: "" },   // why the first read of each failed, until one answers (boot.js)
  jobs: null,         // /api/fleet/jobs
  res: null,          // /api/fleet/resources
  limits: null,       // /api/fleet/claude-limits
  reconcilers: null,  // /api/reconcilers, each loop skein runs by itself and its last pass
  place: "inbox",     // inbox | fleet | settings | box | setup (firstrun.js) | boxes (phone.js)
  box: null,          // the box on screen when place is "box"
  setting: "cost",    // which of Settings' pages: a key of SETTING_PAGES (settings.js)
  settingOpen: true,  // whether that page is open; on a phone Settings is first the list of its pages
  repo: "",           // the repo on screen when place is "repo" (repo.js)
  repoSlugs: [],      // every registered repo's id with its GitHub slug ("" for none), for the add dialog
  tabs: [],           // box names open in a tab, in strip order
  folds: {},          // the person's own fold clicks, by repo id (and RAIL_STOPPED)
  filter: "",
  gaugesAll: false,   // whether the rail shows every gauge, not only the high ones (rail.js)
};
const MAC = /Mac|iP(hone|ad|od)/.test(navigator.platform || navigator.userAgent || "");
const glyph = k => platformKeys(k, MAC);
// The boxes, or null until their list has been read: none is said only of a list that was.
const boxesRead = () => (NX.boxesAt ? NX.boxes : null);
const boxNamed = name => NX.boxes.find(b => b.name === name) || null;

// What survives a reload: the tabs, where you were, and what you folded. A convenience only — a
// browser that refuses storage still gets a working page, just a fresh one.
const NX_SAVED = "skein.next.view";
function saveView() {
  try {
    localStorage.setItem(NX_SAVED, JSON.stringify({
      tabs: NX.tabs, place: NX.place, box: NX.box, repo: NX.repo, folds: NX.folds, setting: NX.setting, settingOpen: NX.settingOpen, gaugesAll: NX.gaugesAll,
    }));
  } catch { /* a convenience */ }
}
function loadView() {
  try {
    const v = JSON.parse(localStorage.getItem(NX_SAVED) || "null");
    if (!v) return;
    if (Array.isArray(v.tabs)) NX.tabs = v.tabs.filter(t => typeof t === "string");
    if (["inbox", "fleet", "settings", "box", "repo", "memories", "setup", "boxes"].includes(v.place)) NX.place = v.place;
    if (typeof v.repo === "string") NX.repo = v.repo;
    if (settingPage(v.setting)) NX.setting = v.setting;
    NX.settingOpen = v.settingOpen !== false;
    if (typeof v.box === "string") NX.box = v.box;
    NX.gaugesAll = v.gaugesAll === true;
    if (v.folds && typeof v.folds === "object") NX.folds = v.folds;
  } catch { /* a convenience */ }
}

// Go to a place. Every view change goes through here so the rail, the strip and the view agree.
// `asked` when the person chose this box (`showBox`), rather than the page coming to it. For Settings
// `box` is the page to open, by its key.
function go(place, box, asked = false) {
  if (place === "boxes" && !phOn()) place = "inbox";
  // A phone comes to the Inbox by its list (phone.js), and what the list said of an ask that went is
  // said once.
  if (place === "inbox" && NX.place !== "inbox" && (phOn() || IB.left)) { if (phOn()) IB.open = false; IB.left = ""; renderInbox(); }
  // And to Settings by its list, unless a page of it is named.
  if (place === "settings" && settingPage(box)) { NX.setting = box; NX.settingOpen = true; }
  else if (place === "settings" && NX.place !== "settings") NX.settingOpen = !phOn();
  NX.place = place;
  boxMovedTo = "";
  if (place === "box") NX.box = box;
  if (place === "repo" && box) NX.repo = box;
  document.body.classList.toggle("atboxes", place === "boxes");
  for (const el of document.querySelectorAll(".place")) el.classList.toggle("on", el.id === `place-${place}`);
  for (const el of document.querySelectorAll(".navi[data-place]")) el.classList.toggle("on", el.dataset.place === place);
  if (place === "box") showTerm(box, asked);
  if (place === "settings") showSetting(); else settingsLeft();
  if (place === "setup") openFirstRun();
  ibVisit();   // whether the Inbox is on screen (inbox.js)
  renderTabs();
  renderRail();
  saveView();
  phNote();
}
