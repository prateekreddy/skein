// ---------- the mailbox, read only (SKEIN-1726) ----------
//
// The messages boxes hand each other, and the ones skein delivered, as `GET /api/mailbox` lists
// them: newest first, across every repo's store and every box's own inbox (src/mailbox.rs). Off the
// main path: a dialog opened from the palette, read while it is open and every five seconds after,
// since nothing pushes mail to the page: boxes write their messages, and the "seen by" marks, into
// the store themselves, so no write of skein's could name `/api/mailbox` on the event stream, and
// noticing them would take a watcher on every repo's store kept for one dialog (SKEIN-1938). Nothing is sent from here — the current cockpit's send and
// broadcast are not carried over (docs/designs/cockpit-swap.md, step 1 item 7).
//
// What each row says is cockpit/src/mailbox.mjs's; this draws it. `sender` is the server's: "you"
// for what skein delivered, and a box's own claim, said to be unchecked, for the rest.
const MB = { open: false, rows: undefined, err: "" };
let mbPoll = null, mbTicket = 0;
const mbEl = document.createElement("div");
mbEl.id = "mailbox";
mbEl.className = "rpover";
mbEl.hidden = true;
document.body.appendChild(mbEl);

function mailboxCommands() {
  return [{ sec: "Actions", label: "Read the mailbox", meta: "what boxes sent each other", run: () => openMailboxReader() }];
}
function openMailboxReader() {
  MB.open = true;
  mbEl.hidden = false;
  renderMailbox();
  loadMailboxReader();
  if (!mbPoll) mbPoll = setInterval(loadMailboxReader, 5000);
}
function closeMailboxReader() {
  MB.open = false;
  mbEl.hidden = true;
  mbEl.innerHTML = "";
  if (mbPoll) { clearInterval(mbPoll); mbPoll = null; }
  // An answer still on its way is for a dialog that is gone.
  mbTicket++;
}
async function loadMailboxReader() {
  const ticket = ++mbTicket;
  let rows = null, err = "";
  try {
    const r = await fetch("/api/mailbox");
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    rows = mailboxRows(await r.json());
    if (!rows) err = "skein's answer was not a list of messages.";
  } catch (e) { err = e.message || String(e); }
  if (ticket !== mbTicket || !MB.open) return;
  // A failed read keeps what was last shown, and says the read failed above it.
  if (rows) MB.rows = rows;
  MB.err = err;
  renderMailbox();
}
function renderMailbox() {
  if (!MB.open) return;
  const rows = MB.rows;
  let body;
  if (rows === undefined && !MB.err) body = `<div class="note">reading the mailbox…</div>`;
  else if (!rows || !rows.length) body = rows ? `<div class="note">No messages. Boxes post here when they hand work to each other.</div>` : "";
  else {
    body = rows.map(m => `<div class="mbmsg" style="padding:10px 0;border-bottom:1px solid var(--line);display:flex;flex-direction:column;gap:4px">`
      + `<div class="mbhead" style="display:flex;flex-wrap:wrap;gap:8px;align-items:baseline">`
      + `<b class="mbfrom"${m.fromYou ? "" : ` style="color:var(--waiting)"`}>${esc(m.from)}</b><span class="dim">→</span>`
      + `<span class="mbto">${esc(m.to)}</span><span class="tag mbkind">${esc(m.kind)}</span>`
      + (m.branch ? `<span class="mono dim mbbranch">${esc(m.branch)}</span>` : "")
      + `<span class="grow" style="flex:1"></span><span class="dim mbat">${esc(localStamp(m.at))}</span></div>`
      + `<div class="mbbody" style="white-space:pre-wrap;color:var(--text)">${esc(m.body)}</div>`
      + (m.gone ? `<div class="tag bad mbgone">to a box that no longer exists</div>` : "")
      + (m.seenBy.length ? `<div class="dim mbseen">seen by ${m.seenBy.map(esc).join(", ")}</div>` : "")
      + `</div>`).join("");
  }
  const err = MB.err ? `<div class="note mberr" style="color:var(--attn)">Could not read the mailbox: ${esc(MB.err)}</div>` : "";
  mbEl.innerHTML = `<div class="rpcard" role="dialog" aria-label="Mailbox">`
    + `<div class="rpchead"><h2>Mailbox</h2><span class="dim" id="mbcount">${esc(mailboxCount(rows))}</span><span class="grow" style="flex:1"></span>`
    + `<span class="dim">read only</span><button type="button" class="btn quiet" data-mb="close" aria-label="Close">×</button></div>`
    + `<div class="rpcbody" id="mblist" style="gap:0">${err}${body}</div></div>`;
}
// A click on the backdrop, and Escape, are the dialog layer's (dialog.js).
mbEl.addEventListener("click", e => {
  if (e.target.closest("[data-mb=close]")) closeMailboxReader();
});
