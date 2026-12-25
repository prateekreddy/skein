// ---------- attaching files to a box: paste, drop, the Attach button (SKEIN-1721) ----------
//
// The agent runs inside the box and cannot see this machine's clipboard or disk, so anything it is
// to look at (a screenshot, a PDF, a folder of samples) is uploaded into the box, `POST
// /api/boxes/<name>/upload` with the file as the body, which the server writes under
// `/tmp/skein-drop-<batch>/`. Then its in-box path is typed into the box's terminal for the agent
// to open (`attachHandover`, cockpit/src/attach.mjs). One drop is one batch, so a folder keeps its
// structure. A text paste is untouched: it goes to the terminal as before.
//
// Four rules hold it, from SKEIN-267 and SKEIN-269: the handover waits by terminal, not on the
// session object, so a terminal that dropped and reconnected still gets it; "attached →" is said
// only once the terminal has been sent it; every sentence that is not that one names where the file
// is in the box; and an upload that has not answered says so while it is still going.
// tests/ui/attach.mjs drives them from this page against a real server and a real PTY.
//
// What the page says goes on one line under the box's header (`#boxattach`), for the box it is
// about.
const ATTACH_MAX = 200;           // per drop: a stray Downloads folder should not upload for an hour
const ATTACH_SLOW_MS = 4000;      // how long an upload may go unanswered before the page says so
let attachSeq = 0;
// sid ("agent:<box>" or "shell:<box>") -> { bytes, text }, given to its socket the moment one opens.
const attachWaiting = new Map();
const attachSaid = new Map();     // box -> { text, tone }, the last thing said about its attaching
const attachSid = (box, kind) => `${kind === "shell" ? "shell" : "agent"}:${box}`;
function attachTermOf(sid) {
  const at = sid.indexOf(":");
  return (sid.slice(0, at) === "shell" ? shells : terms).get(sid.slice(at + 1));
}

function attachSay(box, text, tone) {
  attachSaid.set(box, { text: String(text), tone: tone || "" });
  renderAttachSaid();
}
function renderAttachSaid() {
  let el = document.getElementById("boxattach");
  if (!el) {
    el = document.createElement("div");
    el.id = "boxattach";
    el.setAttribute("aria-live", "polite");
    // The box's view is a column whose body takes the height; this line takes only its own.
    el.style.flex = "none";
    el.style.padding = "4px 16px";
    document.getElementById("boxtabs").before(el);
  }
  const said = NX.box ? attachSaid.get(NX.box) : null;
  el.className = `bdetail${said && said.tone === "bad" ? " bad" : ""}`;
  el.hidden = !said;
  el.textContent = said ? said.text : "";
}
function attachCopy(text) {
  try { navigator.clipboard?.writeText(text).catch(() => {}); } catch { /* a convenience */ }
}

// Hand `sid`'s waiting attachment to its socket, and only then say it was attached. `tail` is
// what the caller has to add about the journey (the wait, when there was one worth reporting).
function flushAttach(sid, lead = "", tail = "") {
  const waiting = attachWaiting.get(sid);
  if (!waiting) return false;
  const s = attachTermOf(sid);
  if (!s || s.dead || s.ws.readyState !== 1) return false;
  s.ws.send(waiting.bytes);
  attachWaiting.delete(sid);
  attachSay(sid.slice(sid.indexOf(":") + 1), lead + "attached → " + waiting.text + tail, "ok");
  return true;
}
// Append, never overwrite: two drops onto a still-connecting terminal must both survive to onopen.
function concatBytes(a, b) {
  if (!a) return b;
  const out = new Uint8Array(a.length + b.length); out.set(a); out.set(b, a.length); return out;
}

// The terminal an attach for `box` goes to, shown, and its sid. The Shell when that is the tab on
// screen, else the Agent, whose tab is opened, so a drop on the Files tab or on the box's row in
// the rail still ends up in the agent's prompt. A terminal that has dropped is reconnected, since
// nothing would ever flush a handover parked on a dead one.
function attachTerminal(box) {
  const onScreen = NX.place === "box" && NX.box === box;
  const kind = onScreen && paneOf(box) === "shell" ? "shell" : "agent";
  if (kind === "agent" && paneOf(box) !== "agent") setPane(box, "agent");
  if (!onScreen) openBox(box); else showBox(box);
  const s = (kind === "shell" ? shells : terms).get(box);
  if (s && (s.dead || s.ws.readyState > 1)) reconnectTerm(box, kind);
  return attachSid(box, kind);
}

// Type `words` into the agent of `box`, on its Agent tab, without sending them. Whether they were
// typed: a terminal that dropped is reconnected first, and one still connecting is typed into once
// it has shown something, since skein takes the socket before it can say the box refuses it.
async function typeToAgent(box, words) {
  setPane(box, "agent");
  attachTerminal(box);
  const s = terms.get(box);
  if (!s) return false;
  const type = () => { s.ws.send(new TextEncoder().encode(words)); return true; };
  if (s.live && s.ws.readyState === 1) return type();
  return new Promise(typed => {
    const shown = e => {
      if (typeof e.data === "string") return;
      s.ws.removeEventListener("message", shown);
      typed(type());
    };
    s.ws.addEventListener("message", shown);
    s.ws.addEventListener("close", () => typed(false), { once: true });
  });
}

// Turn a DataTransferItem list into [{rel, file}], expanding dropped folders (webkitGetAsEntry is
// the only way a browser exposes a folder's contents; `rel` keeps each file's path inside it).
async function collectEntries(items) {
  const out = [];
  const entries = [];
  for (const it of items) {
    if (it.kind !== "file") continue;
    // Both read now: an item is neutered the moment the event's handler returns.
    const entry = it.webkitGetAsEntry ? it.webkitGetAsEntry() : null;
    const file = it.getAsFile();
    // Only a folder needs the entry API; for a file, getAsFile() is the read that works everywhere.
    if (file && !(entry && entry.isDirectory)) out.push({ rel: file.name || (entry && entry.name) || "paste", file });
    else if (entry) entries.push(entry);
  }
  const walk = async (entry, prefix) => {
    if (out.length >= ATTACH_MAX) return;
    const rel = prefix ? prefix + "/" + entry.name : entry.name;
    if (entry.isFile) {
      // Timed: a callback that never fires would hang the whole attach silently.
      const file = await new Promise(res => {
        const t = setTimeout(() => res(null), 5000);
        const done = f => { clearTimeout(t); res(f); };
        entry.file(done, () => done(null));
      });
      if (file) out.push({ rel, file });
      return;
    }
    const reader = entry.createReader();
    // readEntries returns at most ~100 per call, so read until it comes back empty.
    for (;;) {
      const chunk = await new Promise(res => reader.readEntries(res, () => res([])));
      if (!chunk.length) break;
      for (const child of chunk) await walk(child, rel);
      if (out.length >= ATTACH_MAX) break;
    }
  };
  for (const entry of entries) await walk(entry, "");
  return out;
}

// One file, up the wire, with a clock on it, saying it is still going for as long as it is. It
// returns the server's answer with `waited`, this call's own clock, beside the server's `ms.total`.
async function uploadOne(box, batch, rel, file, say) {
  const began = Date.now();
  const watch = setInterval(() => say(
    `still uploading ${rel} — ${Math.round((Date.now() - began) / 1000)}s with no answer from ${box} yet; attaching it again will not make this one faster`
  ), ATTACH_SLOW_MS);
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(box)}/upload`, {
      method: "POST",
      headers: { "Content-Type": file.type || "application/octet-stream",
                 "X-Skein-Drop": batch, "X-Skein-Name": encodeURIComponent(rel) },
      body: file });
    const d = await r.json();
    d.waited = Date.now() - began;
    return d;
  } finally { clearInterval(watch); }
}

// Upload every file of one drop, then type the in-box path(s) into the box's terminal.
async function attachFiles(box, files, dropped) {
  const say = (text, tone) => attachSay(box, text, tone);
  if (!files.length) { say("nothing to attach", "bad"); return; }
  // Before the uploads, so the socket is connecting while the bytes move.
  const sid = attachTerminal(box);
  const batch = Date.now().toString(36) + "-" + (attachSeq++).toString(36);
  const many = files.length > 1;
  // A cap never looks like full coverage.
  const capped = dropped > files.length ? `attaching the first ${files.length} of ${dropped} files: ` : "";
  say(capped + (many ? `uploading ${files.length} files…` : `uploading ${files[0].rel}…`));
  const paths = [];
  let failed = 0, firstRefusal = "", waited = 0, served = 0;
  for (let i = 0; i < files.length; i++) {
    const { rel, file } = files[i];
    if (many && i && i % 10 === 0) say(`uploading ${i}/${files.length}…`);
    try {
      const d = await uploadOne(box, batch, rel, file, say);
      // Summed over the drop, both of them, so the comparison compares one journey.
      waited += d.waited || 0;
      served += (d.ms && d.ms.total) >= 0 ? d.ms.total : -Infinity;
      if (d.ok) paths.push(d.path);
      else {
        failed++;
        // A refusal names its own delay too: the same words after eight minutes and after eight
        // milliseconds are different bugs.
        if (failed === 1) {
          firstRefusal = "attach failed: " + (d.error || "").split("\n")[0]
            + attachWaitWord(d.waited || 0, (d.ms && d.ms.total) >= 0 ? d.ms.total : -1, ATTACH_SLOW_MS);
          say(firstRefusal, "bad");
        }
      }
    } catch (e) {
      failed++;
      if (failed === 1) { firstRefusal = `attach failed: ${e.message}`; say(firstRefusal, "bad"); }
    }
  }
  if (!paths.length) { say(firstRefusal || "attach failed", "bad"); return; }
  const slow = attachWaitWord(waited, served, ATTACH_SLOW_MS);
  const { text, paste } = attachHandover(paths);
  const bytes = new TextEncoder().encode(paste);
  const lead = failed ? `${paths.length} attached, ${failed} failed — ` : "";
  const s = attachTermOf(sid);
  // Every sentence below ends with where the file IS: when the handover does not happen, that path
  // is the whole remedy, since the reader can tell the agent to read it.
  if (!s) { attachCopy(text); say(lead + `no terminal for ${box} — copied; it is in the box at ${text}${slow}`, "bad"); return; }
  const had = attachWaiting.get(sid);
  attachWaiting.set(sid, { bytes: had ? concatBytes(had.bytes, bytes) : bytes, text: had ? had.text + " " + text : text });
  if (flushAttach(sid, lead, slow)) return;   // it says "attached → …" itself, once that is true
  say(lead + (s.ws.readyState === 0 && !s.dead
    ? `queued for ${box}'s terminal — it is in the box at ${text}`
    : `${box}'s terminal is not connected — it is in the box at ${text}`) + slow, "bad");
}

// The Attach button: a file picker, for where dragging is not possible. Shift-click picks a folder.
function pickAttachment(box, folder) {
  if (!box) return;
  const inp = document.createElement("input");
  inp.type = "file"; inp.multiple = true;
  if (folder) { inp.webkitdirectory = true; inp.directory = true; }
  inp.onchange = () => {
    const picked = [...inp.files];
    // webkitRelativePath is "<folder>/…" for a folder pick, so the box mirrors the same tree.
    const files = picked.slice(0, ATTACH_MAX).map(f => ({ rel: f.webkitRelativePath || f.name, file: f }));
    attachFiles(box, files, picked.length);
  };
  inp.click();
}

// Paste: a file on the clipboard, while a box is on screen, is attached to it. Taken in the capture
// phase so the terminal is never handed binary as text; text goes on to it untouched.
document.addEventListener("paste", e => {
  if (NX.place !== "box" || !NX.box) return;
  const items = e.clipboardData && e.clipboardData.items;
  if (!items) return;
  const fileItems = [...items].filter(it => it.kind === "file");
  if (!fileItems.length) return;
  e.preventDefault(); e.stopPropagation();
  const box = NX.box;
  // The same list by another road, taken while the event is live: if the item reads come back
  // empty, a pasted file is still attached rather than dropped.
  const direct = [...(e.clipboardData.files || [])].map(f => ({ rel: f.name || "paste", file: f }));
  collectEntries(fileItems).then(files => {
    const use = files.length ? files : direct;
    attachFiles(box, use.slice(0, ATTACH_MAX), use.length);
  });
}, true);

// Drop: anywhere on the page, so a drop that lands slightly off still attaches, and never left to
// the browser, which treats a file drop as navigation and would replace the cockpit with the file.
// A box's row in the rail takes the drop for that box; anywhere else, the box on screen.
(function () {
  let depth = 0, hot = null;
  const isFiles = e => [...(e.dataTransfer?.types || [])].includes("Files");
  const rowOf = e => e.target?.closest?.("#railbody [data-box]") || null;
  const target = e => rowOf(e)?.dataset.box || (NX.place === "box" ? NX.box : null);
  const mark = el => {
    if (hot === el) return;
    if (hot) { hot.classList.remove("dropping"); hot.style.outline = ""; hot.style.outlineOffset = ""; }
    hot = el;
    if (el) { el.classList.add("dropping"); el.style.outline = "2px dashed var(--accent)"; el.style.outlineOffset = "-2px"; }
  };
  const clear = () => { depth = 0; mark(null); };
  document.addEventListener("dragenter", e => {
    if (!isFiles(e)) return;
    e.preventDefault(); depth++;
    mark(rowOf(e) || (target(e) ? document.getElementById("place-box") : null));
  });
  document.addEventListener("dragover", e => {
    if (!isFiles(e)) return;
    e.preventDefault(); e.dataTransfer.dropEffect = target(e) ? "copy" : "none";
  });
  document.addEventListener("dragleave", e => { if (isFiles(e) && depth > 0 && --depth <= 0) clear(); });
  document.addEventListener("drop", e => {
    if (!isFiles(e)) return;
    e.preventDefault(); clear();
    const box = target(e);
    if (!box) { notice("Open a box first: a drop attaches to the box on screen, or to the box whose row it lands on."); return; }
    collectEntries([...(e.dataTransfer.items || [])]).then(files => attachFiles(box, files.slice(0, ATTACH_MAX), files.length));
  });
})();
