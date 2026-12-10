// ---------- a box's Transcript: the conversation from the box's own record (SKEIN-1593) ----------
//
// The current cockpit's Transcript pane (src/web/app/box.js), on the same route
// (`/api/boxes/<name>/transcript?bytes=`): the JSONL the runtime itself writes, so a box reboot
// costs the colours and nothing else. Tail-first, because the record is megabytes; "load older"
// doubles the window. Its search (`/transcript/search`) is not carried yet.
const txPane = document.getElementById("bp-transcript");
const TX_FIRST = 256 * 1024, TX_MOST = 8 * 1024 * 1024;
const txBytes = new Map();   // box -> the window asked for
const txShown = name => NX.place === "box" && NX.box === name && paneOf(name) === "transcript";
const txTime = ts => { const d = ts ? new Date(ts) : null; return d && !isNaN(d) ? d.toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }) : ""; };

async function showTranscript(name, bytes) {
  const want = bytes || txBytes.get(name) || TX_FIRST;
  txBytes.set(name, want);
  if (!txPane.querySelector(".txmsg")) txPane.innerHTML = `<div class="note">reading the record…</div>`;
  let d;
  try { d = await boxAsk(`/api/boxes/${encodeURIComponent(name)}/transcript?bytes=${want}`); }
  catch (e) {
    if (txShown(name)) txPane.innerHTML = `<div class="note" id="txnote">could not read the record: ${esc(e.message)}</div>`;
    return;
  }
  if (!txShown(name)) return;
  if (d.note && !(d.messages || []).length) { txPane.innerHTML = `<div class="note" id="txnote">${esc(d.note)}</div>`; return; }
  const kb = n => n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`;
  const older = d.complete
    ? `<div class="txend dim">the beginning of this record</div>`
    : `<button type="button" class="btn quiet" id="txolder">Load older (${kb(d.scanned)} of ${kb(d.size)} read)</button>`;
  const body = (d.messages || []).map(m => {
    const text = m.text ? `<div class="txtext">${m.role === "assistant" ? marked.parse(m.text) : esc(m.text)}</div>` : "";
    const tools = (m.tools || []).map(t => `<div class="txtool mono">${esc(t)}</div>`).join("");
    return `<div class="txmsg ${m.role === "user" ? "user" : "assistant"}${m.sidechain ? " side" : ""}">`
      + `<div class="txwho">${m.role === "user" ? "you" : "agent"}${m.sidechain ? " · subagent" : ""}<span class="dim">${esc(txTime(m.ts))}</span></div>`
      + text + tools + `</div>`;
  }).join("");
  txPane.innerHTML = `<div class="txhead"><span class="mono">${esc((d.path || "").split("/").pop() || "record")}</span>`
    + `<span class="dim">${(d.messages || []).length} messages · ${kb(d.size || 0)} on disk${d.current === false ? " · an earlier session" : ""}</span>`
    + `<span class="grow"></span><button type="button" class="btn quiet" id="txagain" title="Read the record again">Read again</button></div>`
    + `<div class="txconv" id="txconv"><div class="txolder">${older}</div>${body}</div>`;
  for (const a of txPane.querySelectorAll(".txtext a")) { a.target = "_blank"; a.rel = "noopener"; }
  const conv = txPane.querySelector("#txconv");
  conv.scrollTop = conv.scrollHeight;   // newest last, like the terminal it stands beside
}
txPane.addEventListener("click", e => {
  const name = NX.box;
  if (e.target.closest("#txolder")) showTranscript(name, Math.min((txBytes.get(name) || TX_FIRST) * 4, TX_MOST));
  else if (e.target.closest("#txagain")) showTranscript(name);
});
