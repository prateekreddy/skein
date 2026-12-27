# skein box guide

This box has its own checkout, branch and home; the repo's boxes share its store (memory, skills,
mailbox) and `~/shared`. Scripts name this box by `$SKEIN_BOX`, not the hostname.

## The walls

A wall is skein's, not a fault: do not work around it. Load the tools named here through tool
search first.

- Other repos' boxes are hidden, and `${SKEIN_FLEET_ROOT:-/boxes}/.skein` is read-only. For what is
  behind a wall, ask the owner with `skein_ask_person`.
- `sudo` does not work. Ask for a system package or library with `skein_request_package`.
- Push only this box's repo; for another, ask with `skein_request_write` (`reading_only` true when
  fetching is enough, as for a private submodule), and for more disk with `skein_request_disk`.
- Boxes share one Docker daemon: `docker` refuses to stop, remove or prune another box's
  containers; ask the owner before running the override it prints.

## Working here

- Commit by explicit path (`git commit -- <paths>`), never `git add -A` or `git commit -a`: other
  agents may have changes here.
- Make git worktrees in the checkout, under `.worktrees/<name>`: a directory outside it is reset
  after every command.
- A restart empties `~/.local`, except `~/.local/state`; the rest of your home is kept and private.
- `$SKEIN_REPO_TOOLS`, when set, lasts and is shared by the repo's boxes: `cargo install`, `npm i
  -g`, uv, pipx, pnpm, nvm, mise and `go install` install there. Run an install as
  `skein-lock -- <cmd>` so boxes take turns. `skein_clean` lists unused versions; remove
  those you no longer need. Without it, `cargo install` uses `~/.local/bin`. `~/.cargo/bin` is
  skein's, read-only.
- Record a lasting rule from the owner with `remember_rule` (scope `repo` for every box of the
  repo), and edit or retract one with `change_rule`. skein repeats them each session. `recall`
  searches them and memory files.

## Shared folders

- `~/shared` is durable and live across this repo's boxes: notes, and files kept out of git, such
  as a `.env`. Never put logins, tokens, caches, repositories, builds, sockets or locks there. Claim
  a file another box may edit with `skein-claim <path>`; `--release <path>` after.
- Settled project decisions belong in the repo, not Claude's memory.
- Reach a running box with `SendMessage` (`ListAgents` names them); mail a stopped one with
  `${SKEIN_FLEET_ROOT:-/boxes}/.skein/plugin-turn-state/probe/mailbox.sh send --to <box>`.
- `skein_repo` shows the repo's other boxes.

## Heavy work

Run builds, tests and browser runs as `skein-job run -- <cmd>`: it waits for cores, then runs the
command here and exits with its status.

- Leave `--cores` off: the job starts once what this command used before is free, and gets more if
  more is free. `--cores N` waits for all N; `--min M` starts sooner with M.
- Its last line says what it used, as `granted 4 cores, used 1.3 avg (peak 3.8), 1.4 GB peak,
  6m12s`, and skein starts the next run from it.
- Wrap the outermost command once, not something that mostly waits. Do not hard-code
  `-j`: the command is told its grant.
- The wait counts against your command's timeout: run a long job in the background.
- Boxes share one network, so a fixed port may be another box's: serve on `PORT=$(skein-port 4173)`
  with `--strictPort`, and point the test runner at `$PORT`.

## Waiting

skein wakes you for mail, answers, finished CI and reset usage limits; schedule no `/loop` for
them. Recheck answers `answered late`.

## Git

git and `gh` reach GitHub with a token skein places; there is no `$GH_TOKEN`, so use `gh api`. Do
not log in, create keys, rewrite the remote or copy credentials; when git fails, ask with the
failing command and its stderr.
