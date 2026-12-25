// ---------- a phone: one screen at a time (SKEIN-2086) ----------
//
// Up to 720px wide the page is one screen over a bar of three: Inbox, Boxes and Fleet. Boxes is the
// rail, as a place of its own (`boxes`), and an Inbox item and a page of Settings each cover their
// list. phone.css lays it out;
// this draws the bar, keeps the page inside what the keyboard leaves, sends the terminal's keys, and
// makes Back lead to the screen before. Which step the history takes is `phoneStep`
// (cockpit/src/phone.mjs). A wider window has none of it: no bar, no keys, no entries.
const PHONE = window.matchMedia("(max-width: 720px)");
const phOn = () => PHONE.matches;

const phBarEl = document.getElementById("phbar");
// Drawn with the rail (rail.js), whose two Inbox counts it carries.
function renderPhoneBar(needs, finished) {
  const on = phoneBar(NX.place);
  const b = (key, label, more = "") => `<button type="button" class="phb${on === key ? " on" : ""}" data-bar="${key}"${on === key ? ` aria-current="page"` : ""}>${label}${more}</button>`;
  redraw(phBarEl, b("inbox", "Inbox", (needs ? ` <span class="count" title="Needs you">${needs}</span>` : "")
      + (finished ? ` <span class="count more" title="Finished, waiting for you">${finished}</span>` : ""))
    + b("boxes", "Boxes") + b("fleet", "Fleet"));
}
phBarEl.addEventListener("click", e => {
  const b = e.target.closest("[data-bar]");
  if (!b) return;
  // From an item, Inbox is its list.
  if (b.dataset.bar === "inbox" && NX.place === "inbox") ibClose(null);
  else go(b.dataset.bar);
});
// The rail's filter, which a phone shows on the Boxes screen alone.
function focusFilter() {
  if (phOn() && NX.place !== "boxes") go("boxes");
  railFilter.focus();
  railFilter.select();
}

// ---------- Back ----------
//
// Each history entry holds its screen in `state.skein`, with `over` on one opened from its list.
// While the page itself steps through the history (`phMoving`), or shows what an entry holds
// (`phShowing`), nothing is noted: the arrival does it. Nor until the page has settled on its first
// screen (`phLoaded`, boot.js).
let phMoving = false, phShowing = false, phLoaded = false;
const phNow = () => phoneScreen({ place: NX.place, box: NX.box, repo: NX.repo, open: IB.open, item: IB.sel || IB.gone, setting: NX.setting, settingOpen: NX.settingOpen });
function phNote(settle = false) {
  if (!phLoaded || !phOn() || phMoving || phShowing) return;
  const was = (history.state && history.state.skein) || null, now = phNow();
  const step = phoneStep(was, now, settle);
  if (step === "back") { phMoving = true; history.back(); return; }
  if (step === "push") history.pushState({ skein: { ...now, over: phoneOver(was, now) } }, "");
  if (step === "replace") history.replaceState({ skein: { ...now, over: !!now.item && !!was && !!was.over } }, "");
}
function phBegin() { phLoaded = true; phNote(true); }
// What Back closes before it leaves the screen: a popup, or a box's settings. The agent's sign-in is
// closed by its own Close alone, as for Escape, and Back stays on it.
function phOverlay() {
  const ov = dlgTop();
  if (ov) return DLG_CLOSE.get(ov.id) || (() => {});
  return NX.place === "box" && boxSetOpen ? toggleBoxSettings : null;
}
function phShow(to) {
  phShowing = true;
  try {
    if (to.place === "box") {
      if (!NX.tabs.includes(to.of) && boxNamed(to.of)) NX.tabs.push(to.of);
      if (NX.tabs.includes(to.of)) go("box", to.of); else go("boxes");
    } else if (to.place === "repo") openRepo(to.of);
    else if (to.place === "memories") openMemories(to.of);
    else if (to.place === "inbox") {
      IB.open = false;
      go("inbox");
      if (to.item && ibListed(ibGroups()).some(i => i.key === to.item)) ibSelect(to.item, true); else renderInbox();
    } else if (to.place === "settings") {
      NX.settingOpen = false;
      go("settings", to.item);
    } else go(to.place);
  } finally { phShowing = false; }
  phNote(true);
}
window.addEventListener("popstate", e => {
  if (phMoving) { phMoving = false; phNote(); return; }
  const to = e.state && e.state.skein;
  if (!to) return;
  const close = phOn() ? phOverlay() : null;
  // The browser has already gone back an entry: forward again, to the screen still shown.
  if (close) { phMoving = true; close(); history.forward(); return; }
  phShow(to);
});
// Made wider, the page has no Boxes screen; made narrower, its present screen is noted.
PHONE.addEventListener("change", () => {
  if (!phOn() && NX.place === "boxes") go("inbox");
  if (NX.place === "settings") showSetting();   // a wide window always has a page beside the list
  phFit();
  phNote(true);
});

// ---------- the keyboard ----------
//
// A phone's keyboard covers the page and leaves its height as it was; `visualViewport` says what is
// left, and phone.css makes the page that tall. A pinch makes it smaller too, and is left alone.
function phFit() {
  const v = window.visualViewport, s = document.documentElement.style;
  if (!phOn() || !v) { s.removeProperty("--ph-h"); s.removeProperty("--ph-top"); document.body.classList.remove("typing"); return; }
  if (v.scale > 1.01) return;
  s.setProperty("--ph-h", `${v.height}px`);
  s.setProperty("--ph-top", `${v.offsetTop}px`);
  document.body.classList.toggle("typing", window.innerHeight - v.height > 120);
  const at = document.activeElement;
  if (at && at.closest?.("#inboxdetail")) at.scrollIntoView({ block: "nearest" });
}
if (window.visualViewport) {
  visualViewport.addEventListener("resize", phFit);
  visualViewport.addEventListener("scroll", phFit);
}
phFit();

// ---------- the terminal's keys ----------
const phKeysEl = document.getElementById("phkeys");
// A press leaves the focus where it is, so the keyboard stays up.
phKeysEl.addEventListener("mousedown", e => e.preventDefault());
phKeysEl.addEventListener("click", e => {
  const key = e.target.closest("[data-key]")?.dataset.key;
  const s = key && termOnScreen();
  if (!s) return;
  // As the key itself does in a terminal that ended (box.js).
  if (s.ended && key === "enter") { showBox(s.name, true); return; }
  if (s.ws.readyState === 1) s.ws.send(new TextEncoder().encode(phoneKeyBytes(key, s.term.modes.applicationCursorKeysMode)));
});
