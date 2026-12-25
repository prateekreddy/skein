// ---------- Notices (SKEIN-1651) ----------
//
// Something the page has to say that outlives the view it happened in: a box deleted with
// something left for the person to do, said after the box's view is gone. A notice is drawn above
// whichever place is showing and stays until it is closed; it is never a browser alert, which
// blocks the page and leaves nothing to read afterwards. Lost on a reload, like the rest of what
// the page was told and did not store.
//
// The strip is made here rather than written into the shell, so a page with nothing to say has
// no element for it.
const notices = [];
let noticeSeq = 0;
// `act` is a button beside its words, `{ label, run }`. Answers the notice's id, for `closeNotice`.
function notice(text, tone, act = null) {
  if (!text) return 0;
  notices.push({ id: ++noticeSeq, text: String(text), tone: tone || "", act });
  renderNotices();
  return noticeSeq;
}
function closeNotice(id) {
  const i = notices.findIndex(n => n.id === id);
  if (i < 0) return;
  notices.splice(i, 1);
  renderNotices();
}
function renderNotices() {
  let el = document.getElementById("notices");
  if (!notices.length) { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("div");
    el.id = "notices";
    el.setAttribute("role", "status");
    el.setAttribute("aria-label", "Notices");
    el.addEventListener("click", e => {
      const act = e.target.closest("button[data-notice-act]");
      if (act) { notices.find(n => n.id === Number(act.dataset.noticeAct))?.act.run(); return; }
      const b = e.target.closest("button[data-notice]");
      if (b) closeNotice(Number(b.dataset.notice));
    });
    document.getElementById("main").insertBefore(el, document.getElementById("view"));
  }
  el.innerHTML = notices.map(n => `<div class="notice${n.tone ? ` ${n.tone}` : ""}" data-notice="${n.id}">`
    + `<span class="ntext">${esc(n.text)}</span>`
    + (n.act ? `<button type="button" class="btn" data-notice-act="${n.id}">${esc(n.act.label)}</button>` : "")
    + `<button type="button" class="btn quiet" data-notice="${n.id}" aria-label="Close this notice">Close</button></div>`).join("");
}
