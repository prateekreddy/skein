// ---------- a box's Transcript: the conversation from the box's own record (SKEIN-1593) ----------
//
// It reads `/api/boxes/<name>/transcript?bytes=`: the JSONL the runtime itself writes, so a box reboot
// costs the colours and nothing else. Tail-first, because the record is megabytes; "load older"
// reads four times as far back, and leaves the messages on screen where they were.
//
// Its search (SKEIN-1722) is the server's (`/transcript/search`), over the whole session or every
// session; what the answer says is cockpit/src/txfind.mjs. A result opens the record at that
// message (`&session=&at=`), marked, with the way back to the latest beside it. ⌘F / Ctrl+F opens
// the search from anywhere a box is open, its terminals included.
const txPane = document.getElementById("bp-transcript");
const TX_FIRST = 256 * 1024, TX_MOST = 8 * 1024 * 1024;
// box -> the window asked for: `bytes` of the tail, or `bytes` around the message at `at` in the
// record `session`, when it was opened from a search result.
const txWant = new Map();
const txFound = new Map();   // box -> { q, who, all, open, seq, data, error, timer }
const txFocus = new Set();   // boxes whose search field takes the focus when the pane draws
const txShown = name => NX.place === "box" && NX.box === name && paneOf(name) === "transcript";
const txTime = ts => { const d = ts ? new Date(ts) : null; return d && !isNaN(d) ? d.toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }) : ""; };
const txFindOf = name => {
  if (!txFound.has(name)) txFound.set(name, { q: "", who: "both", all: false, open: false, seq: 0, data: null, error: "", timer: 0 });
  return txFound.get(name);
};

let txDrawn = "";   // the box whose record, search row and all, the pane holds
// Says why there is no newer record. Over the one on screen when it is this box's, so a search
// being typed keeps its field; in the pane's place when there is none.
function txCannot(name, words) {
  const note = txDrawn === name && txPane.querySelector("#txnote");
  if (note) { note.textContent = words; note.hidden = false; return; }
  txDrawn = "";
  txPane.innerHTML = `<div class="note" id="txnote">${esc(words)}</div>`;
}

// The first message on screen and how far down the pane it is, so older ones can be put above it.
function txPlace() {
  const conv = txPane.querySelector("#txconv");
  if (!conv) return null;
  const top = conv.getBoundingClientRect().top;
  const all = [...conv.querySelectorAll(".txmsg")];
  const el = all.find(m => m.getBoundingClientRect().bottom > top);
  return el ? { at: el.dataset.at, down: el.getBoundingClientRect().top - top, first: all[0].dataset.at } : null;
}

// `place` is where the reader was when they asked for older messages (`txPlace`).
async function showTranscript(name, want, place = null) {
  const w = want || txWant.get(name) || { bytes: TX_FIRST };
  txWant.set(name, w);
  if (txDrawn !== name && !txPane.querySelector(".txmsg")) txPane.innerHTML = `<div class="note">reading the record…</div>`;
  const where = w.session ? `&session=${encodeURIComponent(w.session)}&at=${Number(w.at) || 0}` : "";
  let d;
  try { d = await boxAsk(`/api/boxes/${encodeURIComponent(name)}/transcript?bytes=${w.bytes}${where}`); }
  catch (e) {
    if (txShown(name)) txCannot(name, `could not read the record: ${e.message}`);
    return;
  }
  if (!txShown(name)) return;
  if (d.note && !(d.messages || []).length) { txCannot(name, d.note); return; }
  const kb = n => n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`;
  // Nothing older came, or the window is as large as the server reads: asking again shows the same.
  const first = (d.messages || [])[0];
  if (w.bytes >= TX_MOST || d.scanned >= d.size || (place && first && String(first.at) === place.first)) w.end = true;
  const older = d.complete
    ? `<div class="txend dim">the beginning of this record</div>`
    : w.end ? `<div class="txend dim">Nothing older is shown here. Search finds the messages before this, and opens the record at one.</div>`
    : `<button type="button" class="btn quiet" id="txolder">Load older (${kb(d.scanned)} of ${kb(d.size)} read)</button>`;
  const body = (d.messages || []).map(m => {
    const text = m.text ? `<div class="txtext">${m.role === "assistant" ? marked.parse(m.text) : esc(m.text)}</div>` : "";
    const tools = (m.tools || []).map(t => `<div class="txtool mono">${esc(t)}</div>`).join("");
    return `<div class="txmsg ${m.role === "user" ? "user" : m.role === "harness" ? "harness" : "assistant"}${m.sidechain ? " side" : ""}" data-at="${Number(m.at) || 0}">`
      + `<div class="txwho">${saidBy(m.role)}${m.sidechain ? " · subagent" : ""}<span class="dim">${esc(txTime(m.ts))}</span></div>`
      + text + tools + `</div>`;
  }).join("");
  const back = txFindBack(d);
  // What is being typed survives the redraw: a re-read must not take the field from under a person.
  const typing = document.activeElement && document.activeElement.id === "txq" ? document.activeElement.selectionStart : null;
  txDrawn = name;
  redraw(txPane, `<div class="txtop"><div class="note" id="txnote" role="status" hidden></div><div class="txhead"><span class="mono">${esc((d.path || "").split("/").pop() || "record")}</span>`
    + `<span class="dim" id="txmeta">${(d.messages || []).length} messages · ${kb(d.size || 0)} on disk${d.current === false ? " · an earlier session" : ""}</span>`
    + `<span class="grow"></span><button type="button" class="btn quiet" id="txagain" title="Read the record again">Read again</button></div>`
    + txFindRow(name) + `</div>`
    + `<div class="txresults" id="txresults" hidden></div>`
    + `<div class="txconv" id="txconv"><div class="txolder">${older}</div>${body}`
    + (back ? `<div class="txlatest"><button type="button" class="btn" id="txback">${esc(back)}</button></div>` : "") + `</div>`, name);
  for (const a of txPane.querySelectorAll(".txtext a")) { a.target = "_blank"; a.rel = "noopener"; }
  const q = txPane.querySelector("#txq");
  if (txFocus.delete(name)) { q.focus(); q.select(); }
  else if (typing !== null) { q.focus(); try { q.setSelectionRange(typing, typing); } catch { /* the caret is a convenience */ } }
  const conv = txPane.querySelector("#txconv");
  const found = w.session && txPane.querySelector(`.txmsg[data-at="${Number(w.at) || 0}"]`);
  const kept = place && conv.querySelector(`.txmsg[data-at="${CSS.escape(place.at)}"]`);
  if (kept) conv.scrollTop += kept.getBoundingClientRect().top - conv.getBoundingClientRect().top - place.down;
  if (found) {
    found.classList.add("txfound");
    txMark(found, txFindOf(name).q);
    if (!kept) found.scrollIntoView({ block: "center" });
  } else if (!kept) {
    conv.scrollTop = conv.scrollHeight;   // newest last, like the terminal it stands beside
  }
  if (txFindOf(name).open) txShowResults(name);
}

// The search row: the field, whose words, and every session or this one.
function txFindRow(name) {
  const f = txFindOf(name);
  const who = [["user", "you"], ["assistant", "agent"], ["both", "both"]]
    .map(([v, l]) => `<button type="button" data-who="${v}" aria-pressed="${f.who === v}">${l}</button>`).join("");
  return `<div class="txfind"><input id="txq" type="search" enterkeyhint="search" autocomplete="off" spellcheck="false"`
    + ` placeholder="Search this conversation" aria-label="Search this conversation" value="${esc(f.q)}">`
    + `<span class="txopts"><span class="seg" id="txwho" role="group" aria-label="Whose messages">${who}</span>`
    + `<label class="txall"><input type="checkbox" id="txall"${f.all ? " checked" : ""}> all sessions</label></span></div>`;
}

async function txSearch(name) {
  const f = txFindOf(name), seq = ++f.seq;
  f.open = true; f.data = null; f.error = "";
  txShowResults(name);
  try {
    const d = await boxAsk(`/api/boxes/${encodeURIComponent(name)}/transcript/search?${txFindQuery(f)}`);
    if (seq === f.seq) { f.data = d; txShowResults(name); }
  } catch (e) {
    if (seq === f.seq) { f.error = e.message; txShowResults(name); }
  }
}
function txShowResults(name) {
  const f = txFindOf(name), box = txPane.querySelector("#txresults"), conv = txPane.querySelector("#txconv");
  if (!box || !txShown(name)) return;
  const d = f.data;
  let head, note = "", list = "";
  if (f.error) head = `could not search: ${esc(f.error)}`;
  else if (!d) head = "searching…";
  else {
    head = esc(txFindHead(d, f.all));
    if (d.note) note = `<div class="txrnote dim">${esc(d.note)}</div>`;
    list = (d.hits || []).map((h, i) => {
      const where = txFindWhere(h, d, f.all);
      return `<button type="button" class="txhit" data-hit="${i}"><span class="txhitwho">`
        + `<span>${saidBy(h.role)}${h.sidechain ? " · subagent" : ""}</span>`
        + `<span class="dim">${esc(txTime(h.ts))}</span>${where ? `<span class="dim">${esc(where)}</span>` : ""}</span>`
        + `<span class="txsnip">${esc(h.before)}<mark>${esc(h.matched)}</mark>${esc(h.after)}</span></button>`;
    }).join("");
  }
  box.innerHTML = `<div class="txrhead"><span id="txcount">${head}</span><span class="grow"></span>`
    + `<button type="button" class="btn quiet" id="txclear" aria-label="Clear the search" title="Clear the search">Clear</button></div>${note}${list}`;
  box.hidden = false;
  if (conv) conv.hidden = true;
}
function txCloseResults(name) {
  const f = txFindOf(name);
  f.open = false; f.seq++; f.data = null; f.error = "";
  const box = txPane.querySelector("#txresults"), conv = txPane.querySelector("#txconv");
  if (box) { box.hidden = true; box.innerHTML = ""; }
  if (conv) conv.hidden = false;
}
function txClear(name) {
  const f = txFindOf(name);
  clearTimeout(f.timer);
  f.q = "";
  const q = txPane.querySelector("#txq");
  if (q) q.value = "";
  txCloseResults(name);
  for (const m of txPane.querySelectorAll("mark.txmark")) m.replaceWith(...m.childNodes);
  for (const m of txPane.querySelectorAll(".txmsg.txfound")) m.classList.remove("txfound");
}
// Mark the query in a message's text. Text nodes only, so markdown that split the words across
// elements leaves the message marked as a whole and nothing broken.
function txMark(msg, q) {
  const text = msg.querySelector(".txtext");
  if (!text || !String(q || "").trim()) return;
  const walk = document.createTreeWalker(text, NodeFilter.SHOW_TEXT);
  const nodes = [];
  while (walk.nextNode()) nodes.push(walk.currentNode);
  for (const node of nodes) {
    const s = node.nodeValue, ranges = txFindRanges(s, q);
    if (!ranges.length) continue;
    const frag = document.createDocumentFragment();
    let last = 0;
    for (const [a, b] of ranges) {
      frag.append(s.slice(last, a));
      const mark = document.createElement("mark");
      mark.className = "txmark"; mark.textContent = s.slice(a, b);
      frag.append(mark);
      last = b;
    }
    frag.append(s.slice(last));
    node.replaceWith(frag);
  }
}
// ⌘F / Ctrl+F: the open box's Transcript, the field focused and the last search selected, so typing
// replaces it and Enter runs it again.
function openTxSearch(name) {
  if (!name) return;
  const q = txShown(name) && txPane.querySelector("#txq");
  if (q) { q.focus(); q.select(); return; }
  txFocus.add(name);
  setPane(name, "transcript");
  showBox(name);
}

txPane.addEventListener("click", e => {
  const name = NX.box;
  if (e.target.closest("#txolder")) { const w = txWant.get(name) || { bytes: TX_FIRST }; showTranscript(name, { ...w, bytes: Math.min(w.bytes * 4, TX_MOST) }, txPlace()); return; }
  if (e.target.closest("#txagain")) { showTranscript(name); return; }
  if (e.target.closest("#txback")) { showTranscript(name, { bytes: TX_FIRST }); return; }
  if (e.target.closest("#txclear")) { txClear(name); return; }
  const who = e.target.closest("#txwho [data-who]");
  if (who) {
    const f = txFindOf(name);
    f.who = who.dataset.who;
    for (const b of txPane.querySelectorAll("#txwho [data-who]")) b.setAttribute("aria-pressed", String(b === who));
    if (f.q.trim()) txSearch(name);
    return;
  }
  const hit = e.target.closest(".txhit");
  if (hit) {
    const f = txFindOf(name), h = f.data && f.data.hits[Number(hit.dataset.hit)];
    if (!h) return;
    f.open = false;
    showTranscript(name, { bytes: TX_FIRST, session: h.session, at: h.at });
  }
});
txPane.addEventListener("change", e => {
  if (e.target.id !== "txall") return;
  const f = txFindOf(NX.box);
  f.all = e.target.checked;
  if (f.q.trim()) txSearch(NX.box);
});
txPane.addEventListener("input", e => {
  if (e.target.id !== "txq") return;
  const name = NX.box, f = txFindOf(name);
  f.q = e.target.value;
  clearTimeout(f.timer);
  if (!f.q.trim()) { txCloseResults(name); return; }
  f.timer = setTimeout(() => txSearch(name), 250);
});
txPane.addEventListener("keydown", e => {
  if (e.target.id !== "txq" || e.isComposing) return;
  const name = NX.box, f = txFindOf(name);
  if (e.key === "Enter") { e.preventDefault(); clearTimeout(f.timer); if (f.q.trim()) txSearch(name); }
  // Escape clears the search, and only when there is one to clear.
  else if (e.key === "Escape" && (f.q || f.open)) { e.preventDefault(); e.stopPropagation(); txClear(name); }
});
// Coming back to the field brings the list back.
txPane.addEventListener("focusin", e => {
  if (e.target.id !== "txq") return;
  const name = NX.box, f = txFindOf(name);
  if (f.q.trim() && !f.open) { f.open = true; if (f.data) txShowResults(name); else txSearch(name); }
});
// Taken in the capture phase, before a focused terminal sees the key and sends ^F to its PTY.
document.addEventListener("keydown", e => {
  const where = { boxOpen: NX.place === "box" && !!NX.box, dialogOpen: dlgOpen() };
  if (shortcutFor(e, where) !== "tx-search") return;
  e.preventDefault(); e.stopPropagation();
  openTxSearch(NX.box);
}, true);
