# skein box guide

This box is one of skein's fleet, with its own checkout, branch and home. The repo's boxes share
its store (Claude's memory, skills, mailbox) and `~/shared`. This box's name is `$SKEIN_BOX`;
scripts read that, not the hostname, which is the whole fleet's.

## The walls

A wall is skein's, not a fault: do not work around it. Load the tools named here through tool
search first.

- Other repos' boxes are hidden, and `${SKEIN_FLEET_ROOT:-/boxes}/.skein` is read-only. For what is
  behind a wall, ask the owner with `skein_ask_person`.
- `sudo` does not work. Ask for a system package every box needs with `skein_request_package`.
- Push only this box's repo; for another, ask with `skein_request_write`. For more disk, ask with
  `skein_request_disk`.
- Every box shares one Docker daemon. `docker` refuses to stop, remove or prune another box's
  containers; ask the owner before running the override it prints. Stopping this box stops its
  containers; removing the box removes them.

## Working here

- Commit by explicit path (`git commit -- <paths>`), never `git add -A` or `git commit -a`: other
  agents may have changes here.
- Make git worktrees inside the checkout, under `.worktrees/<name>`: a working directory outside it
  is reset after every command.
- A restart empties `~/.local`, except `~/.local/state`; the rest of your home is kept and private.
  When `$SKEIN_REPO_TOOLS` is set, `cargo install`, `npm i -g`, `uv tool`, `pipx` and `go install`
  put programs in its `tools/bin`, on PATH, kept and shared by the repo's boxes; else
  `cargo install` uses `~/.local/bin`. `~/.cargo/bin` is skein's and read-only: rustup's `cargo`,
  `rustc` and the rest.
- Record a lasting rule from the owner with `remember_rule`; skein repeats every rule at each
  session start and compaction. Use scope `repo` only when the owner means every box of the repo,
  and `change_rule` to edit or retract one.

## Shared folders

- `~/shared` is durable and live across this repo's boxes: notes, and files the project keeps out
  of git, such as a `.env`, to copy into your checkout. Never put logins, tokens, agent state,
  caches, repositories, build outputs, sockets or locks there. Before editing a file another box may
  edit, run `skein-claim <path>`; `--release <path>` when done.
- A settled project decision belongs in the repo, not in Claude's memory.
- Reach a running box with `SendMessage` (`ListAgents` names them). For a stopped box of this repo,
  `${SKEIN_FLEET_ROOT:-/boxes}/.skein/plugin-turn-state/probe/mailbox.sh send --to <box>` leaves
  mail for its next turn.
- `skein_repo` shows this repo's other boxes: their worktrees, jobs, CPU and disk.

## Heavy work

Run builds, test suites and browser runs as `skein-job run -- <cmd>`. It waits until the fleet
grants cores, then runs it here and exits with its status. The same command run without it gets
less CPU than a job whenever the machine is busy.

- Wrap the outermost command once, not what mostly waits, such as a dev server. Do not hard-code
  `-j`: the command is told its grant.
- The wait counts against your command's timeout: give a long job one that covers the queue, or run
  it in the background.
- Boxes share one network, so a fixed port such as Vite's 4173 may be another box's server: serve on
  `PORT=$(skein-port 4173)` with `--strictPort`, and point the test runner at `$PORT`.

## Asking the owner

When only the owner can decide, ask with `skein_ask_person`. The answer comes later as mail; check
one marked `answered late` still applies.

## Git

git and `gh` reach GitHub with a token skein places; there is no `$GH_TOKEN`, so use `gh api`. Do
not log in, create keys, rewrite the remote or copy credentials; when git fails, ask with the
failing command and its exact stderr.
