// ---------- a box's Files: the whole box, from its own root (SKEIN-1593) ----------
//
// The current cockpit's Files pane (src/web/app/box.js), widened from the checkout to the box's
// `/`. `/files?scope=box` lists inside the box's own namespace, so this can never show more than
// the box itself can, and its root listing says where the box's checkout and HOME are; the pane
// opens at the checkout, with both as shortcuts. A box that is not running cannot be read whole —
// there is no host copy of a box's whole tree — and the server's words say so in the pane.
//
// Markdown is rendered with the vendored `marked` under the same two guards as the current
// cockpit: raw HTML escaped, and every link and image href through `safeHref`
// (cockpit/src/links.mjs), the security boundary `cockpit/test/links.test.mjs` tests.
marked.use({
  renderer: { html(t) { return esc(t.text ?? t.raw ?? ""); } },
  walkTokens(token) {
    if (token.type !== "link" && token.type !== "image") return;
    const safe = safeHref(token.href, document.baseURI);
    if (safe !== null) { token.href = safe; return; }
    token.href = "";
    token.title = `skein did not follow this ${token.type}: its address was not http, https or mailto`;
  },
});

// The server's own words when it refuses, trimmed to one line; a plain sentence when nothing
// answered at all.
async function boxAsk(url) {
  let r;
  try { r = await fetch(url, { headers: { accept: "application/json" } }); }
  catch { throw new Error("the host is not answering"); }
  if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0].slice(0, 200));
  return r.json();
}
const filesPane = document.getElementById("bp-files");
const filesAt = new Map();   // box -> { dir, file, places }
const fileUrl = (box, path) => `/api/boxes/${encodeURIComponent(box)}/file?scope=box&path=${encodeURIComponent(path)}`;
const fmtSize = n => n < 1024 ? `${n} B` : n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`;
const filesShown = name => NX.place === "box" && NX.box === name && paneOf(name) === "files";

async function showFiles(name) {
  let st = filesAt.get(name);
  if (!st) {
    // First visit: the root, for the places it names, then the checkout.
    st = { dir: "", file: null, places: [] };
    filesAt.set(name, st);
    filesPane.innerHTML = `<div class="note">asking the box…</div>`;
    try {
      const d = await boxAsk(`/api/boxes/${encodeURIComponent(name)}/files?scope=box&path=`);
      st.places = filesPlaces(d.places);
      if (st.places[0]) st.dir = st.places[0].path;
    } catch (e) {
      filesAt.delete(name);
      if (filesShown(name)) filesPane.innerHTML = `<div class="note" id="fnote">could not read the box's files: ${esc(e.message)}</div>`;
      return;
    }
  }
  listDir(name, st.dir);
}
async function listDir(name, dir) {
  const st = filesAt.get(name);
  let d;
  try { d = await boxAsk(`/api/boxes/${encodeURIComponent(name)}/files?scope=box&path=${encodeURIComponent(dir)}`); }
  catch (e) {
    if (!filesShown(name)) return;
    const note = `<div class="note" id="fnote">could not open /${esc(dir)}: ${esc(e.message)}</div>`;
    const view = filesPane.querySelector(".fview");
    if (view) view.innerHTML = note; else filesPane.innerHTML = note;
    return;
  }
  if (!filesShown(name)) return;
  st.dir = d.path || "";
  if (d.places) st.places = filesPlaces(d.places);
  const crumbs = filesCrumbs(st.dir).map(c => `<button type="button" class="fcr" data-dir="${esc(c.path)}">${esc(c.label)}</button>`).join(`<span class="dim">/</span>`);
  const places = st.places.map(p => `<button type="button" class="btn quiet fplace" data-dir="${esc(p.path)}" title="/${esc(p.path)}">${esc(p.label)}</button>`).join("");
  const rows = d.entries.map(e => {
    const p = filesJoin(st.dir, e.name);
    return e.dir
      ? `<button type="button" class="fent fdir" data-dir="${esc(p)}"><span class="fnm">${esc(e.name)}/</span></button>`
      : `<button type="button" class="fent${st.file === p ? " on" : ""}" data-file="${esc(p)}"><span class="fnm">${esc(e.name)}</span><span class="fsz">${fmtSize(e.size)}</span></button>`;
  }).join("") || `<div class="note">empty</div>`;
  filesPane.innerHTML = `<div class="flist"><div class="fbar"><div class="fcrumbs" id="fcrumbs">${crumbs}</div><span class="grow"></span>${places}</div>`
    + `<div class="fents" id="fents">${rows}</div></div>`
    + `<div class="fview" id="fview">${st.file && filesDir(st.file) === st.dir ? `<div class="note">loading…</div>` : `<div class="note">select a file</div>`}</div>`;
  if (st.file && filesDir(st.file) === st.dir) readFile(name, st.file);
}
filesPane.addEventListener("click", e => {
  const name = NX.box;
  const st = filesAt.get(name);
  if (!st) return;
  const dir = e.target.closest("[data-dir]");
  if (dir) { listDir(name, dir.dataset.dir); return; }
  const f = e.target.closest("[data-file]");
  if (f) openFile(name, f.dataset.file);
});
function openFile(name, path) {
  const st = filesAt.get(name);
  st.file = path;
  if (filesDir(path) !== st.dir) { listDir(name, filesDir(path)); return; }
  for (const el of filesPane.querySelectorAll(".fent[data-file]")) el.classList.toggle("on", el.dataset.file === path);
  readFile(name, path);
}
async function readFile(name, path) {
  const view = filesPane.querySelector("#fview");
  if (!view) return;
  const kind = fileKind(path);
  if (kind === "image") { view.innerHTML = `<img src="${esc(fileUrl(name, path))}" alt="${esc(path)}">`; return; }
  let text, cut;
  try {
    const r = await fetch(fileUrl(name, path));
    text = await r.text();
    if (!r.ok) throw new Error(text.trim().split("\n")[0] || r.statusText);
    cut = r.headers.get("x-truncated") === "1";
  } catch (e) {
    if (filesShown(name)) view.innerHTML = `<div class="note">could not read /${esc(path)}: ${esc(e.message)}</div>`;
    return;
  }
  if (!filesShown(name) || filesAt.get(name).file !== path) return;
  const note = cut ? `<div class="ftrunc">cut at 2 MB: this is the beginning</div>` : "";
  view.innerHTML = `<div class="fname mono">/${esc(path)}</div>` + note
    + (kind === "markdown" ? `<div class="fmd">${marked.parse(text)}</div>` : `<pre class="fraw">${esc(text)}</pre>`);
  if (kind !== "markdown") return;
  // Relative links walk the box's files; absolute ones open beside the cockpit; relative images
  // are read through the file route so they draw.
  const base = filesDir(path);
  for (const img of view.querySelectorAll(".fmd img")) {
    const src = img.getAttribute("src") || "";
    if (src && !/^(https?:|data:|\/)/i.test(src)) img.src = fileUrl(name, filesResolve(base, src));
  }
  for (const a of view.querySelectorAll(".fmd a")) {
    const href = a.getAttribute("href") || "";
    if (/^(https?:|mailto:)/i.test(href)) { a.target = "_blank"; a.rel = "noopener"; }
    else if (href && !href.startsWith("#")) a.addEventListener("click", e => { e.preventDefault(); openFile(name, filesResolve(base, href)); });
  }
}
