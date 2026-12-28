# The files under skein's home, and who reads each

SKEIN-1516: one state module owns every path, lock and file format. This is the inventory the
item asks for. It lists each file skein keeps under its home (`$SKEIN_HOME`, `~/.skein`), the type
its contents are read as, and the module that reads and writes it. Written on `rebuild/state16`
on 2026-12-16.

The paths are done. Every name below is a function of `src/state/` given the home:
`state::home` for the files at the top, `state::boxes` for a box's own directory,
`state::access` for the grants files and a box's token files, and `state::places`,
`state::starts` and `state::declared` for their directories. `tools/state-paths-check.py` refuses
a join of any of these names elsewhere. Formats are not done yet: most files are still read and
written by the module that uses them, through a type kept beside that module.

## 1. Every path: what it moves with, and what deletes it

The table is `state::belongs`', drawn: its test compares the two, and prints this one when they
differ. A move of one repo, a move of the whole skein, the delete of a box and the delete of the copy
a move left read it from there. `home/` is skein's home and `fleet/` the fleet root. "Told" is written
again by the other machine in its own terms; a path that "stays" with no reason is this machine's own
or is made again. Under "when its box or repo is deleted", a repo's rows are what removing it from
skein does: deleting the copy a move left takes every row of the repo and of its boxes.

A credential does not travel whatever its row says: `volume::plan::never_packed` refuses it by its
path. A path with no row stays and the move's report names it.

| Path | With its repo | With the whole skein | When its box or repo is deleted | Lock |
|---|---|---|---|---|
| `home/declared/<box>` | goes | goes | goes, but not before a new box of the name: its settings can be set before it is made | - |
| `home/boxes/<box>/git-tokens` | stays: tokens and where they came from: they never travel | stays: tokens and where they came from: they never travel | goes | `locks/refresh/<box>.lock` |
| `home/private/ghbroker/boxes/<box>` | stays: tokens and where they came from: they never travel | stays: tokens and where they came from: they never travel | goes | `locks/refresh/<box>.lock` |
| `home/boxes/<box>/rules.jsonl` | goes | goes | goes | `rules/.lock` |
| `home/boxes/<box>/permission` | goes | goes | goes | - |
| `home/boxes/<box>/folder` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes | - |
| `home/boxes/<box>/tracking` | told | goes | goes | - |
| `home/boxes/<box>/inbox` | stays: skein fills it again from the answers that go | stays: skein fills it again from the answers that go | goes | `locks/inbox/<box>.lock` |
| `home/gitgate/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `home/substrate/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `home/asks/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `home/outbox/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | `locks/outbox/<box>.lock` |
| `fleet/.skein/outbox/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `fleet/.skein/substrate/requests/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `fleet/.skein/gitgate/requests/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `fleet/.skein/asks/requests/<box>` | stays: what it asked on this machine and was answered: it can ask again there | goes | goes | - |
| `fleet/.skein/jobs/requests/<box>` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes | - |
| `fleet/.skein/ports/requests/<box>` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes | - |
| `fleet/.skein/claims/requests/<box>` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes | - |
| `fleet/.skein/reports/<box>` | goes | goes | goes | - |
| `fleet/<box>` | goes | goes | goes by the teardown, first | - |
| `home/launch/<box>.json` | told | goes | goes, but not before a new box of the name: the branch and agent it was asked for with | - |
| `home/first-tasks/<box>` | told | goes | goes | - |
| `home/places/<box>.json` | stays: how it runs on this machine: its next start writes it | goes | goes by the teardown | - |
| `home/starts/<box>.starting` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes by the start records' own | `locks/start/<box>.lock` |
| `home/starts/<box>.step` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes by the start records' own | `locks/start/<box>.lock` |
| `home/starts/<box>.err` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes by the start records' own | `locks/start/<box>.lock` |
| `home/starts/<box>.stopped` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes by the start records' own | `locks/start/<box>.lock` |
| `home/starts/<box>.stop-asked` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | goes | - |
| `home/boxes/<box>/claude-projects` | goes | goes | kept: a box's conversations outlive it | - |
| `home/boxes/<box>/repo-id` | goes | goes | kept: which repo the conversations kept beside it were for | - |
| `home/boxes/<box>/repo-url` | stays: skein writes it when the copy a move left is deleted | goes | kept: the address of the repo the conversations kept beside it were for | - |
| `home/boxes/<box>/tracking-minted` | stays: tokens and where they came from: they never travel | stays: tokens and where they came from: they never travel | goes by the token's revocation | - |
| `home/boxes/<box>/signals` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | kept: the next start of the name writes it | - |
| `home/boxes/<box>/signals.state` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | kept: the next start of the name writes it | - |
| `home/boxes/<box>/limits.state` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | kept: the next start of the name writes it | - |
| `home/boxes/<box>/ghbroker.route` | stays: how it runs on this machine: its next start writes it | stays: how it runs on this machine: its next start writes it | kept: the next start of the name writes it | - |
| `home/repos/<repo>` | goes | goes | kept: removing a repo takes its registration and leaves its files | - |
| `home/rules/<repo>.jsonl` | goes | goes | kept: removing a repo takes its registration and leaves its files | `rules/.lock` |
| `home/memory-history/<repo>` | goes | goes | kept: removing a repo takes its registration and leaves its files | `memory-history/.lock` |
| `home/rules/.person.jsonl` | - | goes | - | `rules/.lock` |
| `home/locks` | - | stays | - | - |
| `home/fleet-owner` | - | stays | - | - |
| `home/fleet-owner.d` | - | stays | - | - |
| `home/fleet-owner.seen` | - | stays | - | - |
| `home/moving-out.json` | - | stays | - | - |
| `home/server-started.json` | - | stays | - | - |
| `home/config.json` | - | goes | - | `.config.lock` |
| `home/repos.json` | - | goes | - | `.repos.lock` |
| `home/identities.json` | - | goes | - | `.identities.json.lock` |
| `home/connections.json` | - | goes | - | `.connections.json.lock` |
| `home/tracking-revocations` | - | stays: work-tracking tokens still to be withdrawn, which are secrets | - | `.tracking-revocations.lock` |
| `home/tracking-names` | - | goes | - | `.tracking-names.lock` |
| `home/versions.json` | - | goes | - | `.versions.json.lock` |
| `home/restarts.json` | - | stays: restarts under way: every box starts afresh on the new fleet | - | `.restarts.json.lock` |
| `home/pauses.json` | - | stays | - | - |
| `home/ci.json` | - | stays | - | `.ci.json.lock` |
| `home/browsers.json` | - | stays | - | `.browsers.json.lock` |
| `home/substrate.json` | - | goes | - | `.substrate.json.lock` |
| `home/substrate-failed.json` | - | stays | - | - |
| `home/queue-refs.json` | - | stays | - | `.queue-refs.json.lock` |
| `home/inbox-seen.json` | - | stays | - | `.inbox-seen.json.lock` |
| `home/github-app-reads.json` | - | stays | - | `.github-app-reads.json.lock` |
| `home/disk-announced.json` | - | stays | - | - |
| `home/usage.json` | - | goes | - | - |
| `home/usage-digests.json` | - | goes | - | - |
| `home/update.log` | - | stays | - | - |
| `home/update.done` | - | stays | - | - |
| `home/update.run` | - | stays | - | - |
| `home/released.json` | - | stays | - | - |
| `home/fleet-kit` | - | stays | - | - |
| `home/moves` | - | stays | - | - |
| `home/.skein-unsealed` | - | stays | - | - |
| `home/.skein-import-files` | - | stays | - | - |
| `home/.skein-import` | - | stays | - | - |
| `home/private` | - | stays: tokens, logins and pairings, which never travel | - | - |
| `home/warden` | - | stays | - | - |
| `home/repo-folders` | - | stays | - | - |
| `home/gitconfig` | - | stays | - | - |
| `home/jobs` | - | stays: the queue of heavy work: nothing runs across a move | - | - |
| `home/server.log` | - | stays | - | - |
| `home/VERSION` | - | goes | - | - |
| `home/MIGRATING` | - | stays | - | - |
| `home/moved-to` | - | stays | - | - |
| `home/written-at` | - | stays | - | - |
| `home/git-grants.json` | - | goes | - | `.git-grants.json.lock` |
| `home/git-pair-grants.json` | - | goes | - | `.git-pair-grants.json.lock` |

## 2. What `src/state/` reads and writes

Each of these files has its type, its one read and its one write in `src/state/`. Code anywhere
else asks for the value and not the path. `state-paths-check` refuses a call of the file's path
function outside `src/state/`, except in a test module. A caller that needs the path and not the
contents says so with a `state-paths:` comment: to say whether the file is there, to remove it, or
to lock beside it.

| File | Type | Read and written by | Used by |
|---|---|---|---|
| `config.json` | `state::settings::Config` | `state::settings::read`, `write`, and `written_field` for a key someone actually wrote | `config`, which holds the settings lock and repairs an empty fleet name; through it, most of skein |
| `connections.json` | `state::connections::SyncConnection` | `state::connections::read`, `write` | `tracking`, which holds the lock around a change and refuses to write over a file it cannot read; `repos::add`, skein-server's settings |
| `repos.json` | `Vec<state::repos::Repo>` | `state::repos::read`, `write` | `repos`, which holds `.repos.lock` around a change and keeps a one-second cache; `volume`, which rewrites the store paths of a moved installation |
| `identities.json` | `state::identities::Identities` | `state::identities::read`, `write`, and `update` under its lock | `gitgate`, `repos::fleetgit` |
| `versions.json` | `state::versions::Rollouts` | `state::versions::read`, `write`, and `update` under its lock | `fleet::versions` |
| `server-started.json`, the start record | `state::server_start::StartRecord` | `state::server_start::read`, `write` | `health::repair`, which a server start calls and `skein doctor` reads through |
| `launch/<name>.json` | `state::launch::LaunchSpec` | `state::launch::read`, `write` | `repos::boxes`, and through it the board, `fleet::start` and `sandbox` |
| `places/<name>.json` | `state::places::PlaceRecord`, with the `BoxSpec` the box was started with | `state::places` | `place::record`, `fleet` |
| `starts/<name>.*` | `state::starts::Starting`, plain text for `.step`, `.err` and `.stop-asked`, empty for `.stopped` | `state::starts` | `fleet::start` |
| `declared/<name>/<flag>` | plain text, one value a file | `state::declared::read`, `write`, `write_once`, `clear` | `fleet::declared` |
| `git-grants.json`, `git-pair-grants.json` | `state::access::Grant` | `state::access::read_grants`, `update_grants` | `gitgate` |

Before this change, `config::configured_field` read `config.json` as an untyped
`serde_json::Value`, the launch spec was written with `json!` and read as a `Value` in
`repos::boxes`, and `jobs` read a box's resource signal as a `Value` for its one memory ask. The
first two are now `state::settings::written_field` and `state::launch`. The memory ask is
`state::boxes::asked_to_free_memory`, which reads the part of the signal's type it needs. The
signal's full type and its writer are still `resource_signal`'s (§4).

## 3. What the module that uses it reads and writes

These files have one reader and one writer, and both are in the module named. The path is
`state::home`'s and the format is that module's. Most are written under `state::locks::update_json`,
which takes the lock beside the file.

| File | Type | Owner |
|---|---|---|
| `tracking-revocations` | lines of text, one token to revoke each | `tracking` |
| `tracking-names` | this skein's part of its agents' names, then each box that may hold a token named by the box alone | `tracking` |
| `pauses.json` | a list of `Pause` | `jobs::pulse`: skein-server writes it, and a command reads it |
| `ci.json` | `Watches` | `ci` |
| `browsers.json` | a map of browser to version | `fleet::browsers` |
| `substrate.json` | `Manifest` | `substrate` |
| `substrate-failed.json` | a list of `NotInstalled` | `fleet::substrate` |
| `queue-refs.json` | `Refs` | `reply` |
| `inbox-seen.json` | `Seen` | `seen` |
| `github-app-reads.json` | a map of repo to the paths the App read | `gitgate::mint` |
| `disk-announced.json` | `Said` | `announce` |
| `usage.json`, `usage-digests.json` | `Stored`; a `DigestHeader`, then a `FileDigest` a line | `usage` |
| `update.log`, `update.done`, `update.run` | text | `update` |
| `released.json` | `Kept` | `update` |
| `first-tasks/<name>` | text | `sandbox` |
| `server.log` | text | skein-server; `fleet::server` and the health page read it |
| `gitconfig` | git's own configuration | `gitgate::mint`, `repos`, `fleet::declared`, skein-server's settings |
| `VERSION`, `MIGRATING`, `moved-to`, `written-at` | text | `volume` |
| `moves/` | each repo's sealed file for a move, and the bundle a move to a paired machine streams | `repos::moved`, which skein-server's repository move and `volume::carry` also use |
| `.skein-unsealed/` | the parts of a move being carried | `volume::carry` |
| `.skein-import-files/` | files being imported | skein-server's repository move |
| `fleet-kit/` | the kit's files | `fleet::kit` |
| `repo-folders/` | the files of a folder being handed over, as they arrive | `repos::staging` |
| `rules/<repo>.jsonl` | `box_rules::Record` | `box_rules` |
| `memory-history/<repo>/` | earlier copies of the repo's memory files | `memories`, `volume::carry`, `repos::moved` |
| `asks/<name>/<id>.json` | the owner's answer to one question | `asks` |
| `gitgate/<name>/<id>.json` | the owner's decision on one write request | `gitgate::decide` |
| `substrate/<name>/<id>.json` | the owner's decision on one package request | `substrate` |
| `outbox/` | each box's envelopes, as copied | `outbox`, which the queue reads |
| `private/machine/` | the pairing records (`Peer`, `OfferRecord`), and `visiting.json` as `Vec<Visiting>` | `machine::pair`, `repos::visiting`, `remotejob` |
| `private/github-names.json` | `Names`: GitHub's number for each repository name in use, and the names each had before; asked of GitHub again when it is gone | `state::github_names`, for `gitgate::names` and the broker |
| `private/tokens/<id>` | a connection's token, a secret | `tracking` |
| `warden/secret` | the secret skein and the warden share | `warden_client` |
| `repos/<id>/moved-back.json` | `MovedBack` | `repos::backwards` |
| `repos/<id>/ci-builds.json` | `CiBuilds` | `fleet::cibuild` |
| `repos/<id>/runs/` | each box's journal, a line for each box destroyed, and the receipt of each shared-home import | `reports`, `sharedhome` |
| `repos/<id>/mirror/`, `master/`, `store/` | git repositories | `repos`, `volume` |

Every lock skein takes on a file is `state::locks`', which names each one's path: a row's in §1, and
beside those `rules/.lock`, the ones in `repos/<id>/` and `private/machine/`, each install lease and
the stores' settings lock in `locks/`. `hold`, `hold_within`, `take`, `take_within` and
`update_json` are the only ways to take one. `try_take` tests the lock on a file already open, for
`volume::seal`'s partial files. `clippy.toml` refuses `File`'s lock methods anywhere else, and
`state-paths-check` fails if it stops refusing them.

A file that is read, changed and written back starts empty only when it is not there. One that is
there and cannot be read is refused, naming the file, and left as it is: `update_json` does it for
JSON, and `read_to_change` is its read alone, for a caller that must know before it does something it
cannot take back. A file that is not JSON (`tracking-revocations`, `VERSION`, a key or certificate)
refuses in the same words, `unreadable_refusal`. `update_json_lossy` is the named exception, for a
file whose contents are asked for again at the next pass.

A box's own directory, `boxes/<name>/`, is `state::boxes`'s path. Skein writes its `inbox/`
(`mailbox`), its `rules.jsonl` (`box_rules`), its `permission/` answers (`permask`), its
`tracking` and `tracking-minted` (`tracking`), its `repo-id` (`fleet::names`), its `git-tokens/`
(`state::access` names the files, `gitgate::decide` writes them), and its `signals/resources.json`
(`resource_signal`). The launcher writes `signals.state` and
`limits.state`, and the box keeps its conversations in `claude-projects/`.

## 4. Read in more than one module, and not moved yet

These are the next to move. Each is read outside the module that owns its type. Each stays where
it is for a reason another lane or item holds:

- **`jobs/queue.json`**, `jobs::Queue` of `jobs::Job`. The board, `resource_signal`,
  `fleet::clean`, `remotejob` and the tick read it through `jobs::read_queue`, which refuses while
  it cannot be read, and each says so. `Job` carries `jobs`' own
  `Usage` and `remote::Sent`, so moving the type moves them too. Only `jobs` writes it.
- **`boxes/<name>/signals/resources.json`**, `resource_signal::Signals`. `jobs` reads the memory
  ask through `state::boxes::asked_to_free_memory`. The full type depends on `jobs::pulse` and on
  the disk and clean lists, so moving it into `state` would make `state` depend on most of skein.
