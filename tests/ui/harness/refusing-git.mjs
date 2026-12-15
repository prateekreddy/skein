// A `git` for a suite's fixture bin that refuses to clone and writes down that it was asked
// (SKEIN-1855, SKEIN-1858).
//
// A clone from a fixture server is a repo's mirror being made from its record's `source`, which in
// these suites is an `https://github.com/acme/…` URL: the network, from suites that may ask GitHub
// nothing, by a process the server starts and the teardown then has to catch. Any read of the repo's
// tree makes the mirror first if there is none (`ensure_mirror`), so a page that opens a repo's page
// clones it unless the read is answered in the browser. popups.mjs met it through the Remove popup
// and next-move.mjs through the Move dialog; both stub the read and ask `clonesAsked` at the end.
//
// For everything that is not a clone this is the machine's own git, found on `$PATH` now, so the
// server's other git work is real.
import fs from "node:fs";
import path from "node:path";
import { writeExecutable } from "./executable.mjs";

/**
 * Write the refusing `git` into `bin`, and return the file each refused clone is written to. Put
 * `bin` first on the server's `PATH`.
 */
export function refuseClones(bin, root) {
  const git = (process.env.PATH || "").split(":").map(d => path.join(d, "git"))
    .find(p => { try { fs.accessSync(p, fs.constants.X_OK); return true; } catch { return false; } });
  if (!git) throw new Error("no git on PATH for the fixture's git to hand over to");
  const clones = path.join(root, "clones");
  writeExecutable(path.join(bin, "git"), `#!/bin/sh\nif [ "$1" = clone ]; then echo "$*" >> '${clones}'; exit 128; fi\nexec '${git}' "$@"\n`);
  return clones;
}

/** Throw, naming each one, if the server asked the fixture's `git` for any clone. */
export function noCloneAsked(clones) {
  const asked = fs.existsSync(clones) ? fs.readFileSync(clones, "utf8").trim() : "";
  if (asked) throw new Error(`the server ran git ${asked.split("\n").join(" | git ")}`);
}
