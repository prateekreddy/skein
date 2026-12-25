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

## 1. What `src/state/` reads and writes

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
| `starts/<name>.*` | `state::starts::Starting`, plain text for `.step` and `.err` | `state::starts` | `fleet::start` |
| `declared/<name>/<flag>` | plain text, one value a file | `state::declared::read`, `write`, `write_once`, `clear` | `fleet::declared` |
| `git-grants.json`, `git-pair-grants.json` | `state::access::Grant` | `state::access::read_grants`, `update_grants` | `gitgate` |

Before this change, `config::configured_field` read `config.json` as an untyped
`serde_json::Value`, the launch spec was written with `json!` and read as a `Value` in
`repos::boxes`, and `jobs` read a box's resource signal as a `Value` for its one memory ask. The
first two are now `state::settings::written_field` and `state::launch`. The memory ask is
`state::boxes::asked_to_free_memory`, which reads the part of the signal's type it needs. The
signal's full type and its writer are still `resource_signal`'s (§3).

## 2. What the module that uses it reads and writes

These files have one reader and one writer, and both are in the module named. The path is
`state::home`'s and the format is that module's. Most are written under `state::locks::update_json`,
which takes the lock beside the file.

| File | Type | Owner |
|---|---|---|
| `tracking-revocations` | lines of text, one token to revoke each | `tracking` |
| `pauses.json` | a list of `Pause` | `jobs::pulse`: skein-server writes it, and a command reads it |
| `ci.json` | `Watches` | `ci` |
| `browsers.json` | a map of browser to version | `fleet::browsers` |
| `substrate.json` | `Manifest` | `substrate` |
| `substrate-failed.json` | a list of `NotInstalled` | `fleet::substrate` |
| `queue-refs.json` | `Refs` | `reply` |
| `inbox-seen.json` | `Seen` | `seen` |
| `github-app-reads.json` | a map of repo to the paths the App read | `gitgate::mint` |
| `disk-announced.json` | `Said` | `announce` |
| `usage.json`, `usage-digests.json` | `Stored`, `Cache` | `usage` |
| `update.log`, `update.done`, `update.run` | text | `update` |
| `first-tasks/<name>` | text | `sandbox` |
| `server.log` | text | skein-server; `fleet::server` and the health page read it |
| `gitconfig` | git's own configuration | `gitgate::mint`, `repos`, `fleet::declared`, skein-server's settings |
| `VERSION`, `migrating`, `moved-to`, `written-at` | text | `volume` |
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
| `private/tokens/<id>` | a connection's token, a secret | `tracking` |
| `warden/secret` | the secret skein and the warden share | `warden_client` |
| `repos/<id>/moved-back.json` | `MovedBack` | `repos::backwards` |
| `repos/<id>/ci-builds.json` | `CiBuilds` | `fleet::cibuild` |
| `repos/<id>/runs/` | each box's journal and token counts, how far into each transcript those counts go, a line for each box destroyed, and the receipt of each shared-home import | `reports`, `sharedhome` |
| `repos/<id>/mirror/`, `master/`, `store/` | git repositories | `repos`, `volume` |

Every lock skein takes on a file is `state::locks`': it names each lock's path (`.config.lock`,
`.repos.lock`, `rules/.lock`, `locks/` with each box's inbox, outbox and start lock and each
install lease, the locks beside `identities.json`, `connections.json`, `versions.json` and
`tracking-revocations`, `repos/<id>/` with its mirror, mirror-fetch and master locks and
`runs/.lock`, `private/machine/` with the pairing lock and one beside each record in it, and
`memory-history/.lock`), and `hold`, `hold_within`, `take`, `take_within` and `update_json` are the
only ways to take one. `try_take` tests the lock on a file already open, for `volume::seal`'s partial files.
`clippy.toml` refuses `File`'s lock methods anywhere else, and `state-paths-check` fails if it
stops refusing them.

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
and `signals/usage.json` (`resource_signal`). The launcher writes `signals.state` and
`limits.state`, and the box keeps its conversations in `claude-projects/`.

## 3. Read in more than one module, and not moved yet

These are the next to move. Each is read outside the module that owns its type. Each stays where
it is for a reason another lane or item holds:

- **`jobs/queue.json`**, `jobs::Queue` of `jobs::Job`. The board, `resource_signal`,
  `fleet::clean`, `remotejob` and the tick read it through `jobs::read_queue`, which refuses while
  it cannot be read, and each says so. `Job` carries `jobs`' own
  `Usage` and `remote::Sent`, so moving the type moves them too. Only `jobs` writes it.
- **`boxes/<name>/signals/resources.json`**, `resource_signal::Signals`. `jobs` reads the memory
  ask through `state::boxes::asked_to_free_memory`. The full type depends on `jobs::pulse` and on
  the disk and clean lists, so moving it into `state` would make `state` depend on most of skein.
