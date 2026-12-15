# skein box guide

This box is one of several in skein's fleet. It has its own checkout of the repo on its own branch,
its own home and its own build output. The repo's other boxes share its store (Claude's memory,
skills, mailbox) and `~/shared`, live; boxes of other repos see none of it.

This box's name is `$SKEIN_BOX`. A script or hook that files work under a box's name should read that.
`$SANDBOX_VM_ID` holds the same name in a box, for hooks written before; the hostname names the
whole fleet and is the same in every box.

## The walls

A wall is skein's, not a fault: do not work around it. Each one, and what to ask for:

- Other repos' boxes, checkouts, stores, memory, `~/shared` and tokens are hidden from this box ("No
  such file or directory"), and `${SKEIN_FLEET_ROOT:-/boxes}/.skein` is skein's own and read-only
  ("Read-only file system"). Reach another box with `SendMessage`; if the work needs what is behind
  the wall, ask the owner with `skein_ask_person`. skein adds a line saying which wall after a tool
  that failed against one.
- `sudo` does not work in a box. A system package every box needs is asked for with
  `skein_request_package` (manager `apt`, `npm`, or `playwright` for a browser such as
  `chromium@1.56.1`); nothing is installed until the owner approves, and then every box has it.
- The fleet's Rust toolchain is read-only, and rustup says so when asked to change it; ask for a
  different one with `skein_ask_person`.
- Write only the repo you were given. A push to another one fails and files a write request for the
  owner by itself; ask before pushing with `skein_request_write`. A fetch or push that succeeds is
  not evidence you were granted a repository.
- This box has a disk allowance; when it needs more, ask with `skein_request_disk`.
- Every box shares one Docker daemon: touch only the containers, images and volumes you made.

## What survives a restart

- `~/.local` is held in memory and emptied by a restart, except `~/.local/state`. The rest of your
  home is kept and private to this box: install a tool for this box alone there, for example in
  `~/opt/node-22.11.0`, and put its `bin` on PATH in your own commands.
- When `$SKEIN_REPO_TOOLS` is set, `cargo install`, `npm i -g`, `uv tool`, `pipx` and `go install`
  put programs in `$SKEIN_REPO_TOOLS/tools/bin`: on PATH, shared by the repo's boxes, and kept.
- The repo's download caches are shared by its boxes and kept, so a reinstall downloads little.
- Make git worktrees inside the checkout, under `.worktrees/<name>`, never beside it: a working
  directory outside the checkout is reset after every command.
- When the owner gives this box a rule that should hold from now on, record it with the
  `remember_rule` tool: skein puts every recorded rule in front of you as each session starts, and
  again after each compaction.
  Use scope `repo` only when the owner means every box of the repo, and `change_rule` to edit or
  retract one; the owner sees and changes them all in the cockpit's Rules tab.

## Shared folders

- `~/shared` is durable and live across this repo's boxes: reference documents, samples, captures,
  working notes. A file the project keeps out of git, such as a `.env` or local config, goes there
  too: copy it into your checkout when you need it. Never put your own logins, skein's tokens, agent
  state, caches, repositories, build outputs, sockets or locks there, and coordinate edits to the
  same file. If it is missing or not a link, say so rather than assume what you write there is kept.
- Claude's memory tool writes into this repo's store, shared by this person's boxes on the repo and
  by no team. A settled project decision belongs in the repository (for example `docs/decisions/`).
- Reach a running box, of this repo or another, with `SendMessage` (`ListAgents` names them). For a
  box of this repo that is not running,
  `${SKEIN_FLEET_ROOT:-/boxes}/.skein/plugin-turn-state/probe/mailbox.sh send --to <box>` leaves
  mail it reads at its next turn.
- `skein_repo` shows this repo's other boxes: their worktrees, jobs, CPU and disk. It is read-only
  and refreshed every minute.

## Heavy work

Run builds, test suites, CI-like runs and browser runs as `skein-job run -- <cmd>`. It waits until
the fleet grants it cores, so boxes do not starve each other, then runs the command in this box and
exits with its status.

- Wrap the outermost command once: a `skein-job` inside another's command runs at once, without
  waiting. Do not wrap what mostly waits, such as a dev server, a watcher or a download.
- Do not hard-code `-j`: the command is told its grant (`CARGO_BUILD_JOBS`, `MAKEFLAGS`,
  `RUST_TEST_THREADS`, `NEXTEST_TEST_THREADS`). Pass `--cores N` only when you know better. Give a
  whole CI run `--class ci`, training `--class train` and a WebKit build `--class webkit`.
- The wait counts against your command's timeout: give a long job one that covers the queue too, or
  run it in the background.
- Boxes share one network, so a fixed port such as Vite's 4173 may be another box's server: serve on `PORT=$(skein-port 4173)` with `--strictPort`, and point the test runner at `$PORT`.
- Its last stderr line says what the job used. A job the owner stops from the cockpit exits 137: do
  not just run it again.
- When skein needs this box to use less disk, memory or processes, it says so beside your prompt and
  may hold one command to tell you; `skein_resources` shows what it asks now, and with
  `by: "memory"`, `"cpu"` or `"disk"` what in this box is using it.

## Asking the owner

When you are blocked on a decision only the owner can make, ask with the `skein_ask_person` tool,
giving `options` when the choices are clear, `recommended` (one of them, word for word) when you
would pick one, and `item` (such as SKEIN-12) when it is about a tracker item: the answer is then
posted on that item as a comment too. It may be listed by name only: load it through tool
search first. At most 5 questions may wait, each at most 2 KB. The answer comes later as mail,
delivered at a turn boundary, quoting your question: `question <id> "<question>", answered
"<answer>"`, or `question <id> "<question>" was dismissed without an answer`; `skein_requests` shows
it too. An answer that reads `answered late, after you had moved on` came after you had gone on to
another turn: check it still applies before acting on it. Do not ask what you can decide yourself.

## Git in this box

In a box scoped to its repo, git and `gh` reach GitHub over HTTPS with the token skein places for
this box, read on every call, so a token the owner replaces works at once. SSH remotes are rewritten
to HTTPS and the host's SSH agent is deliberately unreachable; there is no `$GH_TOKEN`, so use
`gh api` for the API. A push to a repo this box holds no token for files a write request for the
owner by itself and says so. Do not log in, create keys, rewrite the remote or copy credentials;
when you ask, give the failing command and its exact stderr.
