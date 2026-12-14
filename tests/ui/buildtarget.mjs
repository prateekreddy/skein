// Where a browser suite run by hand builds skein, in a linked worktree and out of one (SKEIN-1810).
//
// `serverBinary()` runs `cargo build` itself when `$SKEIN_SERVER_BIN` is absent, which is the
// by-hand loop (`node tests/ui/<suite>.mjs`). It used to build wherever `$CARGO_TARGET_DIR` said or,
// unset, in `<repo>/target`: so in a lane worktree whose shell had not exported the variable, a
// hand-run suite made a second multi-GB build folder inside the worktree. `lift.mjs` now asks
// `tools/gates.sh --build-env`, the one derivation (SKEIN-1808), and this suite holds it to that.
//
// **The fixture is a real pair of checkouts**, a main one and a `git worktree add`'d one beside
// it, because "linked" is decided by git (its own directory is not its common one), and a stand-in
// directory that merely looked like a worktree would test a reader that never runs for real. Nothing
// is built: only the answer is read.
//
// Named changes that break this, each planted and watched fail before this was committed:
//   * `targetDir` back to `process.env.CARGO_TARGET_DIR || join(repo, "target")` — the linked case
//     answers `<linked>/target`, and the two linked checks and the main-checkout one fail;
//   * `serverBinary` building with the inherited `process.env` instead of `buildEnv`'s — the
//     stand-in cargo below records an empty `$CARGO_TARGET_DIR`, and the spawn check fails;
//   * an explicit `$CARGO_TARGET_DIR` overridden by the derivation — the last check fails.
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { buildEnv, harness, serverBinary, targetDir } from "./lift.mjs";

const { check, done } = harness();

const git = (cwd, ...args) => {
  const r = spawnSync("git", args, { cwd, encoding: "utf8" });
  if (r.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${r.stderr}`);
  return r.stdout;
};

// What this suite changes in its own environment, put back however it ends.
const pinned = ["CARGO_TARGET_DIR", "CARGO_PROFILE_DEV_DEBUG", "SKEIN_SERVER_BIN", "PATH"];
const saved = Object.fromEntries(pinned.map(k => [k, process.env[k]]));
const restore = () => {
  for (const k of pinned) {
    if (saved[k] === undefined) delete process.env[k];
    else process.env[k] = saved[k];
  }
};

// Canonical, so the answers compare as strings: git reports the common directory resolved.
const scratch = realpathSync(mkdtempSync(path.join(os.tmpdir(), "skein-buildtarget-")));
try {
  const main = path.join(scratch, "main");
  const linked = path.join(main, ".worktrees", "lane");
  mkdirSync(main);
  git(main, "init", "-q");
  git(main, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "init");
  git(main, "worktree", "add", "-q", linked, "-b", "lane");

  delete process.env.CARGO_TARGET_DIR;
  delete process.env.CARGO_PROFILE_DEV_DEBUG;
  delete process.env.SKEIN_SERVER_BIN;

  // The defect itself: a linked worktree, nothing exported.
  check("a linked worktree with nothing exported builds into the main checkout's .target",
    targetDir(linked), path.join(main, ".target"));
  check("and never into the worktree's own target/",
    targetDir(linked).startsWith(linked), false);
  check("with the shared folder's debug profile, so it does not build a second copy there",
    buildEnv(linked).CARGO_PROFILE_DEV_DEBUG, "line-tables-only");
  check("the main checkout builds into its own .target",
    targetDir(main), path.join(main, ".target"));

  // What `cargo build` is actually handed, not only what the path helper says: a stand-in cargo on
  // `$PATH` that records its environment and builds nothing.
  const bin = path.join(scratch, "bin");
  mkdirSync(bin);
  const seen = path.join(scratch, "cargo-saw");
  writeFileSync(path.join(bin, "cargo"),
    `#!/bin/sh\nprintf '%s\\n' "\${CARGO_TARGET_DIR:-}" "\${CARGO_PROFILE_DEV_DEBUG:-}" > '${seen}'\n`);
  chmodSync(path.join(bin, "cargo"), 0o755);
  process.env.PATH = `${bin}${path.delimiter}${saved.PATH || ""}`;
  const returned = serverBinary(linked);
  check("serverBinary hands cargo the derived folder and profile",
    readFileSync(seen, "utf8").split("\n").slice(0, 2), [path.join(main, ".target"), "line-tables-only"]);
  check("and returns the binary from that same folder",
    returned, path.join(main, ".target", "debug", "skein-server"));
  process.env.PATH = saved.PATH;

  // An explicit setting still wins, in a linked worktree too.
  process.env.CARGO_TARGET_DIR = path.join(scratch, "chosen");
  check("an explicit $CARGO_TARGET_DIR wins over the derivation",
    targetDir(linked), path.join(scratch, "chosen"));
} finally {
  restore();
  rmSync(scratch, { recursive: true, force: true });
}

done();
