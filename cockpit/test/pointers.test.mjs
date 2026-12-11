// Every "Settings → X" a person can read names a place the cockpit actually has (SKEIN-1188), and
// the cockpit is the new one, /next (SKEIN-1733).
//
// A pointer is only worth anything if following it arrives somewhere. They are written in Rust
// error strings, shell scripts and the page, far from where the pages are declared, so they
// drifted: "Settings → Repos" on a button whose pane reads "Repositories", "Settings → GitHub App
// ID" with the pane between them left out, and "Settings → scope each box's access to its own
// repo" for a switch that was spelled differently. None of those failed anything. When /next
// became the only cockpit, every pointer into the old page's panes named a place that was gone.
//
// The rule, read out of the markup rather than kept here: the words after "Settings → " (or
// "Settings, under ") start with the name of one of /next's Settings pages, each a `setbody`
// named by its aria-label, whether written into src/web/next/shell.html or added by the page part
// that draws it (src/web/next/fleetset.js adds Fleet that way). A further "→ X" whose X starts with
// a capital is the name of a place too, and has to be something that page draws: a heading, a
// label, a field or a button, read out of its page part (src/web/next/<id>.js) and its module
// (cockpit/src/<id>.mjs). A lower-case one is an instruction ("→ add a GitHub App…") and is not a
// place.
//
// Only what a person reads is checked: comments are skipped, since they are written for the next
// programmer and are allowed to say how a pointer used to read. The old page (src/web/app, and the
// built pages) is not read: it goes with the swap, and its pointers name its own panes.
//
// Fails on: writing "Settings → Repositories" or "Settings → GitHub & keys" back into
// src/gitgate/mint.rs; writing "in Settings, under GitHub & keys" back into src/plugin/bin/skein-mcp;
// "Settings → Fleet → Memory" with the Memory row renamed in cockpit/src/fleetset.mjs; the old
// page's words ("the current cockpit") put back into a /next note.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const ROOT = new URL("../../", import.meta.url).pathname;
const read = rel => readFileSync(join(ROOT, rel), "utf8");

const decode = s => s.replace(/&amp;/g, "&").replace(/&rarr;/g, "→").replace(/&#39;/g, "'");
const text = html => decode(html.replace(/<svg[\s\S]*?<\/svg>/g, "").replace(/<[^>]+>/g, "")).trim();

// What a page draws that a pointer could name: headings, labels, fields, buttons and the rows its
// module describes. Read loosely on purpose, since the page is drawn by script: a place is any of
// these spelled out in the page part or its module.
function drawn(id) {
  const files = [`src/web/next/${id}.js`, `cockpit/src/${id}.mjs`].filter(f => existsSync(join(ROOT, f)));
  const out = new Set();
  for (const f of files) {
    const body = read(f);
    for (const re of [
      /<h1>([^<$]+)<\/h1>/g,
      /class="lab">([^<$]+)</g,
      /<label>([^<$]+)</g,
      />([A-Z][^<>$]{1,60})<\/button>/g,
      /\b(?:label|title|offer|button): "([^"]+)"/g,
    ]) for (const m of body.matchAll(re)) out.add(decode(m[1]).trim());
  }
  return [...out].filter(Boolean);
}

// /next's Settings pages, by the name a pointer uses, each with what it draws.
function pages() {
  const found = new Map();
  const shell = read("src/web/next/shell.html").replace(/<!--[\s\S]*?-->/g, "");
  for (const m of shell.matchAll(/<div class="setbody" id="([a-z]+)" aria-label="([^"]+)"/g))
    found.set(m[2], drawn(m[1]));
  // A page part that adds its own page: it makes a `setbody`, gives it an id and names it.
  for (const name of readdirSync(join(ROOT, "src/web/next"))) {
    if (!name.endsWith(".js")) continue;
    const body = read(`src/web/next/${name}`);
    if (!/className = "setbody"/.test(body)) continue;
    const label = body.match(/setAttribute\("aria-label", "([^"]+)"\)/);
    if (label) found.set(label[1], drawn(name.replace(/\.js$/, "")));
  }
  return found;
}

// Every file a person-facing string can come from, less the old page and the built pages (they
// are these parts, or go with the swap).
const SKIP = ["src/web/app/", "src/web/vendor/", "src/web/index.html", "src/web/v2.html", "src/web/next.html"];
function sources() {
  const out = [];
  const walk = dir => {
    for (const name of readdirSync(join(ROOT, dir))) {
      const rel = join(dir, name);
      if (SKIP.some(s => rel.startsWith(s))) continue;
      if (statSync(join(ROOT, rel)).isDirectory()) { walk(rel); continue; }
      // A script with no extension under a bin folder (src/plugin/bin/skein-mcp) speaks too.
      const script = !name.includes(".") && /\/bin$/.test(dir) && /^#!.*\b(python3?|sh|bash)\b/.test(read(rel).split("\n")[0]);
      if (/\.(rs|js|mjs|sh|html)$/.test(name) || script) out.push(rel);
    }
  };
  walk("src");
  walk("cockpit/src");
  out.push("bootstrap.sh");
  return out;
}

// A file's text with its comments (and a Rust file's tests) gone and its Rust `\` continuations joined, so a pointer broken
// across two source lines is read as the one sentence it prints as.
function readable(rel) {
  let body = read(rel);
  if (rel.endsWith(".html")) body = body.replace(/<!--[\s\S]*?-->/g, "");
  const hashed = rel.endsWith(".sh") || !rel.split("/").pop().includes(".");
  const comment = hashed ? /^\s*#/ : /^\s*(\/\/|\*|\/\*)/;
  let lines = body.split("\n");
  // A Rust file's tests come after its code, and nobody is shown what a test asserts.
  if (rel.endsWith(".rs")) { const t = lines.findIndex(l => l.trim() === "#[cfg(test)]"); if (t >= 0) lines = lines.slice(0, t); }
  lines = lines.filter(l => !comment.test(l));
  return rel.endsWith(".rs") ? lines.join("\n").replace(/\\\n\s*/g, "") : lines.join("\n");
}

// Pointers into OTHER products' settings, which are not the cockpit's to have. Named, each with
// where it is, so this list cannot quietly become a way to excuse the cockpit's own.
const ELSEWHERE = [
  "Developer settings",      // github.com's, in src/health/token.rs and cockpit/src/identities.mjs
  "Personal access tokens",  // Plane's, in src/web/next/tracking.js
];

// Wrong pointers in files another lane owns while this was written. Each is theirs to fix; the
// entry is deleted when they do, and this test fails until it is.
const PENDING = [];

const POINTER = /Settings(?: →| ->|, under) ([^"`<\n]{1,120})/g;

test("every Settings pointer names a page of the new cockpit, and a named place in it exists", () => {
  const known = pages();
  // The markup was read, not assumed: every page /next declares today, each with what it draws.
  for (const want of ["Cost", "Fleet", "GitHub identities"]) assert.ok(known.has(want), `no ${want} page was read: ${[...known.keys()]}`);
  assert.ok(known.get("GitHub identities").includes("Replace token"), "the identities page's buttons were not read");
  assert.ok(known.get("Fleet").includes("Memory"), "the Fleet page's rows were not read");

  const wrong = [];
  let seen = 0;
  for (const rel of sources()) {
    for (const m of readable(rel).matchAll(POINTER)) {
      const said = decode(m[1]);
      if (ELSEWHERE.some(e => said.startsWith(e))) continue;
      seen++;
      const page = [...known.keys()].find(p => said.startsWith(p) && !/^[\w]/.test(said.slice(p.length)));
      if (!page) {
        if (!PENDING.some(p => said.startsWith(p))) wrong.push(`${rel}: "Settings → ${said.slice(0, 50)}" — the new cockpit has no Settings page called that`);
        continue;
      }
      const deeper = said.slice(page.length).match(/^ (?:→|->) (.*)$/);
      if (deeper && /^[A-Z]/.test(deeper[1])) {
        const places = known.get(page);
        if (!places.some(p => deeper[1].toLowerCase().startsWith(p.toLowerCase())))
          wrong.push(`${rel}: "Settings → ${page} → ${deeper[1].slice(0, 50)}" — ${page} draws nothing called that`);
      }
    }
  }
  // Non-vacuity: a scan that matched nothing would pass everything.
  assert.ok(seen > 20, `only ${seen} pointers were found, so this read the wrong files`);
  assert.deepEqual(wrong, []);
});

// The old page's own words for where things were, which no place on /next is called. A string
// that says one sends a person to a page that is gone, whether or not it says "Settings →" first.
const OLD_PLACES = ["GitHub & keys", "Your GitHub identity", "Write tokens", "the current cockpit"];

test("no person-facing string names a place only the old cockpit had", () => {
  const found = [];
  for (const rel of sources()) {
    const body = readable(rel);
    for (const old of OLD_PLACES) if (body.includes(old)) found.push(`${rel}: "${old}"`);
  }
  assert.deepEqual(found, []);
});

test("every pending exception is still pending", () => {
  // An exception that no longer matches anything is one somebody fixed; it goes, so the list is
  // never a place a new wrong pointer can hide behind an old entry.
  const all = sources().map(readable).join("\n");
  for (const p of PENDING) assert.ok(all.includes(`Settings → ${p}`), `"${p}" was fixed — delete it from PENDING`);
});
