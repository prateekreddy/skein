// The names each part of a page puts in the one global scope, and the check that no two put the same
// one there (SKEIN-1757).
//
// **Why the build needs this.** A page is `/vendor/cockpit.js` (the `cockpit/src` modules, joined)
// followed by one inline script that is every part its shell names, joined. Both are classic
// scripts, so every top-level declaration in all of them lands in one global scope, and what the
// engine does with a name declared twice depends on the kinds:
//
//   - `function` and `function`, or `var` and either: nothing at all. The later one silently
//     replaces the earlier, and every caller written for the earlier now gets the later. That is how
//     a first-run lane's `loadMachine` replaced boot.js's gauge loader with no error anywhere.
//   - `const`, `let` or `class` and anything: `SyntaxError: Identifier 'x' has already been
//     declared`, which abandons the whole script, so the page is blank.
//
// Neither is visible reading one part, and the node suites import modules one at a time, so the
// build is the one place that sees every part together. It refuses both.
//
// **A deliberate override is listed, not marked.** A part may wrap another part's function on
// purpose — `src/web/next/fleetset.js` replaces identities.js's `showSetting` with one that knows its
// own page and calls the original for the rest. That is written as a top-level assignment to a name another part
// declared, and it is allowed only when `OVERRIDES` below names the file and the name, with a
// reason. The list rather than a comment beside the assignment, because the list is in the one file
// a reviewer of the build reads, an override is a claim about two files and not one, and an entry
// nothing matches any more is refused too — so the list cannot outlive the code it excuses. A
// redeclaration of a `const`, `let` or `class` cannot be listed: the engine refuses it whatever
// anyone meant.
//
// **What it reads, and how.** A tokenizer that knows comments, strings, template literals (with
// their `${}` nesting) and regular-expression literals, so a `function x` inside any of them, or
// inside a function body, is not a declaration. Then only depth 0 — outside every bracket — is
// looked at: `function`/`async function`/`class` in statement position, every name a
// `const`/`let`/`var` binds (destructuring included), and `NAME = …` or `window.NAME = …` as a
// statement. An assignment made inside a function body is not seen; that is the one blind spot, and
// it is why a wrap is written at the top level, where this can see it.
//
// No dependency, for the reason build.mjs gives: the build has no package tree, and this is small
// enough not to need one.

// Every deliberate override in the pages: [file, name, why]. The file is the one doing the
// overriding — the later one — as a path from the repository root.
export const OVERRIDES = [
  [
    "src/web/next/fleetset.js",
    "showSetting",
    "adds the Fleet settings page and calls identities.js's showSetting for every other page",
  ],
  [
    "src/web/next/fleetset.js",
    "loadView",
    "brings a reload back to the Fleet settings page, then calls state.js's loadView",
  ],
  [
    "src/web/next/keys.js",
    "showSetting",
    "adds the Keyboard shortcuts settings page and calls the showSetting before it for every other page",
  ],
  [
    "src/web/next/keys.js",
    "loadView",
    "brings a reload back to the Keyboard shortcuts page, then calls the loadView before it",
  ],
];

const KEYWORDS_BEFORE_REGEX = new Set([
  "return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do",
  "else", "yield", "await",
]);

// Tokens that end an expression: after one of these a `/` divides, and a line break may end the
// statement.
function endsExpression(tok) {
  if (!tok) return false;
  if (tok.type === "name") return !KEYWORDS_BEFORE_REGEX.has(tok.value);
  if (tok.type === "punct") return tok.value === ")" || tok.value === "]" || tok.value === "}";
  if (tok.type === "template") return tok.value === "`";
  return true; // a number, string, template or regex
}

const PUNCT = [
  ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=",
  "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=",
  "&=", "|=", "^=", "**", "<<", ">>",
];

// The tokens of a script, each `{ type, value, line, nl }`, where `nl` says a line break came
// before it. Template literals are one `template` token per run of text, with the `${…}` code
// between them tokenized as code — opened by a `${` punct and closed by its `}` — so bracket depth
// stays right through them.
export function tokenize(text) {
  const toks = [];
  let i = 0;
  let line = 1;
  let nl = false;
  // One entry per open `{` or `${`: true when it is a template's, so its `}` resumes the template.
  const braces = [];
  const push = (type, value, at) => {
    toks.push({ type, value, line: at, nl });
    nl = false;
  };
  // Scan template text from i (just past a backtick or a `${`'s `}`) to the closing backtick or the
  // next `${`.
  const templateText = () => {
    const at = line;
    while (i < text.length) {
      const c = text[i];
      if (c === "\\") { i += 2; continue; }
      if (c === "\n") line++;
      if (c === "`") { i++; push("template", "`", at); return; }
      if (c === "$" && text[i + 1] === "{") {
        i += 2;
        push("template", "${", at);
        braces.push(true);
        return;
      }
      i++;
    }
    throw new Error(`an unterminated template literal starting on line ${at}`);
  };
  while (i < text.length) {
    const c = text[i];
    if (c === "\n") { line++; nl = true; i++; continue; }
    if (c === " " || c === "\t" || c === "\r" || c === "\f" || c === "\v" || c === " " || c === "﻿") {
      i++;
      continue;
    }
    if (c === "/" && text[i + 1] === "/") {
      while (i < text.length && text[i] !== "\n") i++;
      continue;
    }
    if (c === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      if (end < 0) throw new Error(`an unterminated comment starting on line ${line}`);
      for (let k = i; k < end; k++) if (text[k] === "\n") { line++; nl = true; }
      i = end + 2;
      continue;
    }
    if (c === '"' || c === "'") {
      const at = line;
      let k = i + 1;
      while (k < text.length && text[k] !== c) {
        if (text[k] === "\\") k++;
        if (text[k] === "\n") line++;
        k++;
      }
      if (k >= text.length) throw new Error(`an unterminated string starting on line ${at}`);
      push("string", text.slice(i, k + 1), at);
      i = k + 1;
      continue;
    }
    if (c === "`") {
      i++;
      templateText();
      continue;
    }
    if (/[A-Za-z_$\u0080-￿]/.test(c)) {
      let k = i + 1;
      while (k < text.length && /[A-Za-z0-9_$\u0080-￿]/.test(text[k])) k++;
      push("name", text.slice(i, k), line);
      i = k;
      continue;
    }
    if (/[0-9]/.test(c) || (c === "." && /[0-9]/.test(text[i + 1] ?? ""))) {
      let k = i + 1;
      while (k < text.length && /[0-9A-Za-z_.]/.test(text[k])) k++;
      push("number", text.slice(i, k), line);
      i = k;
      continue;
    }
    if (c === "/" && !endsExpression(toks[toks.length - 1])) {
      const at = line;
      let k = i + 1;
      let inClass = false;
      while (k < text.length) {
        const d = text[k];
        if (d === "\n") throw new Error(`an unterminated regular expression on line ${at}`);
        if (d === "\\") { k += 2; continue; }
        if (d === "[") inClass = true;
        else if (d === "]") inClass = false;
        else if (d === "/" && !inClass) break;
        k++;
      }
      k++;
      while (k < text.length && /[a-z]/.test(text[k])) k++;
      push("regex", text.slice(i, k), at);
      i = k;
      continue;
    }
    if (c === "{") { braces.push(false); push("punct", "{", line); i++; continue; }
    if (c === "}") {
      if (braces.pop()) {
        // The end of a template's `${…}`: the `}` closes it as a punct, then the text resumes.
        push("punct", "}", line);
        i++;
        templateText();
        continue;
      }
      push("punct", "}", line);
      i++;
      continue;
    }
    const p = PUNCT.find(s => text.startsWith(s, i)) ?? c;
    push("punct", p, line);
    i += p.length;
  }
  return toks;
}

const OPEN = new Set(["(", "[", "{", "${"]);
const CLOSE = new Set([")", "]", "}"]);
const isOpen = t => (t.type === "punct" && OPEN.has(t.value)) || (t.type === "template" && t.value === "${");
const isClose = t => t.type === "punct" && CLOSE.has(t.value);
const is = (t, value) => t && t.type === "punct" && t.value === value;
const isName = (t, value) => t && t.type === "name" && (value === undefined || t.value === value);

// Words that cannot be a binding, so `NAME =` with one of them is not an assignment to a global.
const RESERVED = new Set([
  "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do",
  "else", "export", "extends", "finally", "for", "function", "if", "import", "in", "instanceof",
  "let", "new", "return", "super", "switch", "this", "throw", "try", "typeof", "var", "void",
  "while", "with", "yield", "await", "async", "of", "null", "true", "false",
]);

// Every name a script puts in the global scope, in source order, as `{ name, kind, line }` where
// kind is `function`, `class`, `const`, `let`, `var`, or `assign` for a top-level `NAME = …`.
export function topLevelNames(text) {
  const toks = tokenize(text);
  const out = [];
  let depth = 0;
  // A statement starts at depth 0 after nothing, after `;`, after a `}` that closed back to depth 0,
  // or on a new line after a token that can end one.
  const startsStatement = k => {
    const prev = toks[k - 1];
    if (!prev) return true;
    if (is(prev, ";") || is(prev, "}")) return true;
    return toks[k].nl && endsExpression(prev);
  };
  // Skip from k to the end of an expression at the current depth: a `,` or `;` at its own depth,
  // a close of the bracket it sits in, or a line break that ends a statement. Returns the index of
  // the token that ended it.
  const skipExpression = k => {
    let d = 0;
    for (; k < toks.length; k++) {
      const t = toks[k];
      if (d === 0) {
        if (is(t, ",") || is(t, ";") || isClose(t)) return k;
        if (t.nl && endsExpression(toks[k - 1]) && !is(t, ".") && !is(t, "?.") && t.type === "name" &&
            !["in", "of", "instanceof"].includes(t.value)) return k;
      }
      if (isOpen(t)) d++;
      else if (isClose(t)) d--;
    }
    return k;
  };
  // The names a binding pattern binds, from k (a name, `{` or `[`); returns the index after it.
  const pattern = (k, kind) => {
    const t = toks[k];
    if (isName(t)) {
      out.push({ name: t.value, kind, line: t.line });
      return k + 1;
    }
    if (!is(t, "{") && !is(t, "[")) return k + 1;
    const close = t.value === "{" ? "}" : "]";
    const object = t.value === "{";
    k++;
    while (k < toks.length && !is(toks[k], close)) {
      if (is(toks[k], ",")) { k++; continue; }
      if (is(toks[k], "...")) k++;
      if (object && (isName(toks[k]) || toks[k].type === "string" || toks[k].type === "number") && is(toks[k + 1], ":")) {
        k = pattern(k + 2, kind); // `key: binding`
      } else if (object && is(toks[k], "[")) {
        // A computed key: `[expr]: binding`.
        k = skipExpression(k + 1) + 1;
        if (is(toks[k], ":")) k = pattern(k + 1, kind);
      } else {
        k = pattern(k, kind);
      }
      if (is(toks[k], "=")) k = skipExpression(k + 1); // a default value
    }
    return k + 1;
  };
  for (let k = 0; k < toks.length; k++) {
    const t = toks[k];
    if (isClose(t)) { depth--; continue; }
    if (isOpen(t)) { depth++; continue; }
    if (depth !== 0 || !startsStatement(k)) continue;
    let s = k;
    if (isName(toks[s], "export")) s++; // a `cockpit/src` module, before the build drops the word
    if (isName(toks[s], "async") && isName(toks[s + 1], "function")) s++;
    const head = toks[s];
    if (isName(head, "function")) {
      const n = is(toks[s + 1], "*") ? toks[s + 2] : toks[s + 1];
      if (isName(n)) out.push({ name: n.value, kind: "function", line: n.line });
    } else if (isName(head, "class")) {
      if (isName(toks[s + 1]) && toks[s + 1].value !== "extends") out.push({ name: toks[s + 1].value, kind: "class", line: toks[s + 1].line });
    } else if (isName(head, "const") || isName(head, "let") || isName(head, "var")) {
      // Every declarator: `const a = 1, { b, c: d } = e, [f] = g;`
      let j = s + 1;
      for (;;) {
        j = pattern(j, head.value);
        if (is(toks[j], "=")) j = skipExpression(j + 1);
        if (!is(toks[j], ",")) break;
        j++;
      }
      // Resume the walk at the end of the statement, so a bracket inside an initializer is counted
      // by the loop and a name inside it is never read as top level.
      k = j - 1;
      continue;
    } else if (isName(head) && !RESERVED.has(head.value) && is(toks[s + 1], "=")) {
      out.push({ name: head.value, kind: "assign", line: head.line });
    } else if ((isName(head, "window") || isName(head, "globalThis")) && is(toks[s + 1], ".") &&
               isName(toks[s + 2]) && is(toks[s + 3], "=")) {
      out.push({ name: toks[s + 2].value, kind: "assign", line: toks[s + 2].line });
    }
  }
  return out;
}

const LEXICAL = new Set(["const", "let", "class"]);

// Every clash among the parts of one page, given in the order the browser runs them as
// `[{ file, text }]`, as a list of messages; empty when there is none. `overrides` is the allow
// list, `[file, name, why]` — every entry of it that applies to these parts must be used, or that
// is a clash too.
//
// Declarations are compared in order, the later one being the one that wins. Assignments are
// compared against a declaration anywhere in the page, before or after: the page's parts are one
// script, so a `function` in a part included after the wrap is hoisted to the top of that script and
// the wrap still replaces it — fleetset.js wraps identities.js's `showSetting` from above it.
export function clashes(parts, overrides = OVERRIDES) {
  const problems = [];
  const first = new Map(); // name -> the first declaration of it: { file, kind, line }
  const assignments = []; // { file, name, line }
  const allowed = new Set(overrides.map(([file, name]) => `${file}\0${name}`));
  const used = new Set();
  const at = (file, kind, name, line) => `${file}:${line} (\`${kind === "assign" ? `${name} = …` : `${kind} ${name}`}\`)`;
  for (const { file, text } of parts) {
    let names;
    try {
      names = topLevelNames(text);
    } catch (e) {
      problems.push(`${file}: cannot be read for its top-level names: ${e.message}`);
      continue;
    }
    for (const site of names) {
      if (site.kind === "assign") {
        assignments.push({ file, name: site.name, line: site.line });
        continue;
      }
      const earlier = first.get(site.name);
      if (!earlier) {
        first.set(site.name, { file, kind: site.kind, line: site.line });
        continue;
      }
      const where = at(file, site.kind, site.name, site.line);
      const from = at(earlier.file, earlier.kind, site.name, earlier.line);
      if (LEXICAL.has(site.kind) || LEXICAL.has(earlier.kind)) {
        problems.push(
          `\`${site.name}\` is declared at ${from} and again at ${where}. One of them is a ` +
            `${LEXICAL.has(site.kind) ? site.kind : earlier.kind}, so the browser raises "Identifier '${site.name}' has ` +
            `already been declared" and runs none of the script: a blank page. Rename one`
        );
        continue;
      }
      const key = `${file}\0${site.name}`;
      if (earlier.file !== file && allowed.has(key)) {
        used.add(key);
        continue;
      }
      problems.push(
        `\`${site.name}\` is declared at ${from} and again at ${where}. The browser raises nothing: ` +
          `the later one silently replaces the earlier for every caller, including the ones written for ` +
          `the earlier. Rename one`
      );
    }
  }
  for (const { file, name, line } of assignments) {
    const declared = first.get(name);
    // An assignment in the file that declared the name is that file's own business, and one to a
    // name no part declares is an implicit global nothing else claims.
    if (!declared || declared.file === file) continue;
    const where = at(file, "assign", name, line);
    const from = at(declared.file, declared.kind, name, declared.line);
    const key = `${file}\0${name}`;
    if (declared.kind === "const" || declared.kind === "class") {
      problems.push(`\`${name}\` is assigned at ${where}, and it is a ${declared.kind} at ${from}: that assignment throws a TypeError`);
    } else if (allowed.has(key)) {
      used.add(key);
    } else {
      problems.push(
        `\`${name}\` is replaced at ${where}, and it is declared at ${from}. If that is a ` +
          `deliberate wrap, list it in OVERRIDES in cockpit/names.mjs with the reason; if not, rename one`
      );
    }
  }
  const files = new Set(parts.map(p => p.file));
  for (const [file, name, why] of overrides) {
    const key = `${file}\0${name}`;
    if (files.has(file) && !used.has(key)) {
      problems.push(
        `OVERRIDES in cockpit/names.mjs lists ${file} replacing \`${name}\` (${why}), and ${file} ` +
          `no longer replaces a \`${name}\` another part declares. Remove the entry`
      );
    }
  }
  return problems;
}
