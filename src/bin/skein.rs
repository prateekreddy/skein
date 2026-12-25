//! skein — CLI surface over the fleet (status table + attach).
//! The terminal-native client; `skein-server` is the web client. Both share `skein` (lib).

use std::env;
use std::io::ErrorKind;
use std::process::Command;

// ANSI styling (the only thing we hand-roll; the web UI uses CSS).
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const CYAN: &str = "\x1b[36m";

fn main() {
    // **The signal wall, before anything else this binary does** (SKEIN-1898). The launcher and
    // every crossing run `skein scope-signals -- <program>` to put a box in its Landlock domain and
    // become the program; nothing below — a signal handler, a `.env`, a volume check — belongs in
    // the process that becomes a box's session. `skein::scope` says what it restricts and why.
    if std::env::args().nth(1).as_deref() == Some(skein::scope::VERB) {
        let rest: Vec<String> = std::env::args().skip(2).collect();
        skein::scope::run(&rest);
    }
    // The launcher's preparation of a box's own directories (SKEIN-1518, slice 9): run at fleet
    // scope while a box starts, before anything below, for the reason the signal wall is.
    // Read as the OS gave them: a path that is not UTF-8 is refused in a sentence by the verb, not
    // a panic here.
    if std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        == Some(skein::fleet::boxstart::VERB)
    {
        let rest: Vec<std::ffi::OsString> = std::env::args_os().skip(2).collect();
        skein::fleet::boxstart::run_os(&rest);
    }
    // A box's cgroup and the fleet's shared ceilings (SKEIN-1518): from the launcher while a box
    // starts, and from skein for `--ceilings`, at fleet scope, before anything below.
    if std::env::args().nth(1).as_deref() == Some(skein::fleet::boxcgroup::VERB) {
        let rest: Vec<String> = std::env::args().skip(2).collect();
        skein::fleet::boxcgroup::run(&rest);
    }
    // What a box asks for, filed from inside it by its shims and its tools: before anything below,
    // because it runs in the box, where skein's home and the fleet are not.
    if std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        == Some(skein::fleet::boxrequest::VERB)
    {
        let rest: Vec<String> = std::env::args_os()
            .skip(2)
            .map(|word| word.to_string_lossy().into_owned())
            .collect();
        skein::fleet::boxrequest::run(&rest);
    }
    // **Ctrl-C has to reach the command, and this is the only `main` where that is true.**
    // `util::run_bounded` puts every child it spawns in a process group of its own so that a
    // deadline ends the work and not the shell in front of it (SKEIN-912) — which also takes that
    // child out of the terminal's foreground group, so the terminal stops delivering Ctrl-C to it.
    // This installs the handler that forwards it. It is here, at the top of the one binary a
    // person types at, and NOT inside the library: a signal disposition belongs to a process, and
    // `skein-server` links the same code and must not acquire one it never asked for.
    // `skein::util::forward_interrupts` carries the argument in full.
    //
    // First, before `ensure_volume` or anything else can spawn: a handler installed after the
    // spawn it is for is a handler that was not installed.
    skein::util::forward_interrupts();
    // **This is a real skein, whatever `$SKEIN_TEST` says.** A `skein` started by a test harness
    // inherits the marker from cargo's `[env]` table, and it should: `config::skein_home` and
    // `util::fleet_root` still have to refuse it an unpinned path (SKEIN-685). What it cannot do is
    // install a stand-in for its own crossings — a stand-in is a Rust closure, and the test that
    // would write one is in another process — so it says which side of `Place::spawning`'s guard it
    // is on instead (SKEIN-530). Held for the whole run.
    let _real = skein::place::seam::real_crossings();
    // Pick up a local .env so $SKEIN_ADDR etc. needn't be typed each run (real env vars still
    // win; a malformed file is reported, not silently half-applied). See skein::util::load_dotenv.
    skein::util::load_dotenv();
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("ls");
    let rest: &[String] = if args.len() > 1 { &args[1..] } else { &[] };
    // Before the volume is opened, let alone changed: a mistyped flag was once dropped without a
    // word, so `--brnch fix` started a box without its branch (SKEIN-2080).
    let rest = match in_order(cmd, rest) {
        Ok(rest) => rest,
        Err(why) => {
            eprintln!("{DIM}skein:{RESET} {why}");
            std::process::exit(1);
        }
    };
    let rest = rest.as_slice();

    // Before anything reads or writes the volume. A volume this binary does not understand, or one
    // that was moved and left an environment variable behind, is a refusal naming the fix — never a
    // half-read, and never a second empty installation filling up beside the real one.
    //
    // Except for the two verbs that exist to *answer* a refusal. `repoint` is named by the one about
    // a volume opened where it was not written, and `migrate` is the way off a volume whatever is
    // wrong with it — so gating both behind the check would make the fix line unrunnable, which is
    // the failure `tools/verb-check.py` exists to stop one layer down. `migrate` reads the source's
    // real path rather than what it records, so it is correct on a volume that records the wrong one.
    //
    // `fleet-owner` answers a fence the same way. `doctor` and `stop` keep the other checks: one
    // reports a fence and the other only takes a fenced fleet further from running anything.
    if !matches!(cmd, "repoint" | "migrate" | "fleet-owner") {
        let checked = match cmd {
            "doctor" | "stop" => skein::volume::ensure_volume_unfenced(),
            _ => skein::volume::ensure_volume(),
        };
        if let Err(e) = checked {
            eprintln!("{DIM}skein:{RESET} {e}");
            std::process::exit(1);
        }
    }

    let result = match cmd {
        "ls" | "status" => cmd_ls(),
        // A repo that lives only on this machine (SKEIN-1674): an arm of its own, ahead of the
        // add of a remote, so `--local` is never read as a source.
        "add" if rest.first().is_some_and(|a| a == "--local") => cmd_add_local(&rest[1..]),
        "add" => match rest.first() {
            Some(src) => cmd_add(src, &rest[1..]),
            None => Err(usage(cmd)),
        },
        "repos" => cmd_repos(),
        "remove" | "rm" => match rest.first() {
            Some(id) => cmd_remove(id, flag(rest, "--confirm").as_deref()),
            None => Err(usage(cmd)),
        },
        "archive" => match rest.first() {
            Some(id) => cmd_archive(id, rest.iter().any(|a| *a == "--now")),
            None => Err(usage(cmd)),
        },
        "unarchive" => match rest {
            [id] => cmd_unarchive(id),
            [id, f, code] if f == "--arrived" => cmd_finish_arrival(id, code),
            _ => Err("usage: skein unarchive <repo-id> [--arrived <code>]".into()),
        },
        "send-repo" => cmd_send_repo(rest),
        "receive-repo" => cmd_receive_repo(rest),
        "repo-arrived" => match rest {
            [id, code] => cmd_repo_arrived(id, code),
            _ => Err("usage: skein repo-arrived <repo-id> <code>".into()),
        },
        "bring-back" => match rest.first() {
            Some(id) => cmd_bring_back(id, flag(rest, "--confirm").as_deref()),
            None => Err(usage(cmd)),
        },
        "delete-copy" => match rest.first() {
            Some(id) => cmd_delete_copy(id, flag(rest, "--confirm").as_deref()),
            None => Err(usage(cmd)),
        },
        "doctor" => cmd_doctor(),
        "usage" => cmd_usage(rest),
        "announce" => cmd_announce(),
        "migrate" => {
            match rest.first().map(String::as_str) {
                Some("plan") if rest.len() == 1 => {
                    skein::volume::migrate_plan().map(|report| println!("{report}"))
                }
                Some("plan") => Err("usage: skein migrate plan   (takes no arguments)".into()),
                Some("send") => cmd_migrate_send(&rest[1..]),
                Some("receive") => cmd_migrate_receive(&rest[1..]),
                Some("rollback") => cmd_migrate_rollback(&rest[1..]),
                Some("seal") => skein::volume::migrate_seal_command(&rest[1..])
                    .map(|report| println!("{report}")),
                Some("unseal") => skein::volume::migrate_unseal_command(&rest[1..])
                    .map(|report| println!("{report}")),
                _ => Err(
                    "usage: skein migrate plan | send | receive | rollback | seal | unseal   \
                     (skein --help says what each one does)"
                        .into(),
                ),
            }
        }
        "fleet-owner" => cmd_fleet_owner(rest),
        "shared" => cmd_shared(rest),
        "start" => match rest.first() {
            Some(name) => box_named(name).and_then(|name| cmd_start(&name, &rest[1..])),
            None => Err(usage(cmd)),
        },
        "stop" => match rest.first() {
            Some(name) => box_named(name).and_then(|name| cmd_stop(&name)),
            None => Err(usage(cmd)),
        },
        "restart" => match rest.first() {
            Some(name) => box_named(name).and_then(|name| cmd_restart(&name, &rest[1..])),
            None => Err(usage(cmd)),
        },
        "repoint" => skein::volume::repoint_here().map(|report| println!("{report}")),
        "login" => cmd_login(rest.first().map(String::as_str)),
        // Every argument is a box name, and there are deliberately no flags: the one choice this
        // verb offers is *which* boxes, and a `--something` in that position is a typo worth
        // refusing rather than a switch worth inventing. `save_boxes` refuses anything that is not
        // a box, by name and against the disk.
        "save" => cmd_save(rest),
        "resize" => {
            // `--disk` rather than a third positional: disk is the one of the three that is usually
            // changed alone, and `skein resize 26g "" 60g` is a trap worth not building.
            let disk = flag(rest, "--disk").unwrap_or_default();
            let positional: Vec<&String> = rest
                .iter()
                .take_while(|a| !a.starts_with("--"))
                .collect::<Vec<_>>();
            match (positional.first(), disk.is_empty()) {
                (Some(memory), _) => cmd_resize(
                    memory,
                    positional.get(1).map(|s| s.as_str()).unwrap_or(""),
                    &disk,
                ),
                // Disk alone still needs a memory size to rebuild at, and the configured one is the
                // right answer — nobody asking for a bigger disk is also asking to be re-sized.
                (None, false) => cmd_resize(&skein::config::load_config().fleet_memory, "", &disk),
                (None, true) => Err(usage(cmd)),
            }
        }
        "attach" => match rest.first() {
            Some(name) => box_named(name).and_then(|name| cmd_attach(&name, &rest[1..])),
            None => Err(usage(cmd)),
        },
        "cockpit-stop" => cmd_cockpit_stop(&skein::place::fleet_sandbox()),
        "version" | "--version" | "-v" => {
            // Package version from the manifest (a hardcoded copy here had already drifted once),
            // revision from the build stamp — the package version alone is 0.1.0 forever and
            // cannot answer "which build is this".
            println!(
                "skein {} ({})",
                env!("CARGO_PKG_VERSION"),
                skein::health::BUILD_REVISION
            );
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        // Gone (SKEIN-1655, SKEIN-1382): it npm-installed the agent CLI in place. Said rather than
        // "unknown", for whoever still has it in their fingers or their notes.
        "update-agents" => Err(UPDATE_AGENTS_GONE.into()),
        other => Err(format!("unknown command {other:?} (try: skein help)")),
    };

    if let Err(e) = result {
        eprintln!("{DIM}skein:{RESET} {e}");
        std::process::exit(1);
    }
}

/// What `skein update-agents` says now that there is one way to change the CLI a box runs.
const UPDATE_AGENTS_GONE: &str = "skein update-agents is gone: no box runs an agent CLI installed \
     in place any more. skein fetches each Claude Code version, tests its mod against it and rolls \
     it out by itself, and each box moves onto it when it is idle. Settings → Update in the cockpit \
     shows which version boxes start on and which boxes are still to move.";

/// What a verb takes: how many words, which flags are followed by a value, and which stand alone.
struct Takes {
    verbs: &'static [&'static str],
    words: usize,
    valued: &'static [&'static str],
    alone: &'static [&'static str],
    usage: &'static str,
}

/// Every verb whose arguments are read by name, and would leave out one it does not know. Not here:
/// `save`, whose words are all box names and are checked as that, and the verbs that match their
/// arguments whole (`migrate`, `send-repo`, `receive-repo`, `repo-arrived`, `unarchive`,
/// `fleet-owner`, `usage`, `add --local`).
const TAKES: &[Takes] = &[
    Takes {
        verbs: &["ls", "status"],
        words: 0,
        valued: &[],
        alone: &[],
        usage: "skein ls",
    },
    Takes {
        verbs: &["add"],
        words: 1,
        // The last two are gone, and `cmd_add` says what replaced each.
        valued: &["--id", "--agent", "--store"],
        alone: &[],
        usage: "skein add <git-url> [--id <id>]",
    },
    Takes {
        verbs: &["repos"],
        words: 0,
        valued: &[],
        alone: &[],
        usage: "skein repos",
    },
    Takes {
        verbs: &["remove", "rm"],
        words: 1,
        valued: &["--confirm"],
        alone: &[],
        usage: "skein remove <repo-id> [--confirm <repo-id>]",
    },
    Takes {
        verbs: &["archive"],
        words: 1,
        valued: &[],
        alone: &["--now"],
        usage: "skein archive <repo-id> [--now]",
    },
    Takes {
        verbs: &["bring-back"],
        words: 1,
        valued: &["--confirm"],
        alone: &[],
        usage: "skein bring-back <repo-id> [--confirm <repo-id>]",
    },
    Takes {
        verbs: &["delete-copy"],
        words: 1,
        valued: &["--confirm"],
        alone: &[],
        usage: "skein delete-copy <repo-id> [--confirm <repo-id>]",
    },
    Takes {
        verbs: &["doctor"],
        words: 0,
        valued: &[],
        alone: &[],
        usage: "skein doctor",
    },
    Takes {
        verbs: &["announce"],
        words: 0,
        valued: &[],
        alone: &[],
        usage: "skein announce",
    },
    Takes {
        verbs: &["shared"],
        words: 2,
        valued: &["--include"],
        alone: &["--apply"],
        usage: "skein shared import <box> [--include <name> ...] [--apply]",
    },
    Takes {
        verbs: &["start"],
        words: 1,
        valued: &["--branch", "--agent"],
        alone: &["--attach", "--uncovered"],
        usage: "skein start <box> [--branch <branch>] [--agent <runtime>] [--attach] [--uncovered]",
    },
    Takes {
        verbs: &["stop"],
        words: 1,
        valued: &[],
        alone: &[],
        usage: "skein stop <box>   (the box's work stays on disk)",
    },
    Takes {
        verbs: &["restart"],
        words: 1,
        valued: &["--branch", "--agent"],
        alone: &["--attach", "--uncovered"],
        usage: "skein restart <box> [--branch <branch>] [--agent <runtime>] [--attach] \
                [--uncovered]",
    },
    Takes {
        verbs: &["repoint"],
        words: 0,
        valued: &[],
        alone: &[],
        usage: "skein repoint",
    },
    Takes {
        verbs: &["login"],
        words: 1,
        valued: &[],
        alone: &[],
        usage: "skein login <runtime>",
    },
    Takes {
        verbs: &["resize"],
        words: 2,
        valued: &["--disk"],
        alone: &[],
        usage: "skein resize <memory> [cpus] [--disk <size>]   e.g. skein resize 26g   |   skein \
                resize --disk 60g",
    },
    Takes {
        verbs: &["attach"],
        words: 1,
        valued: &["--agent"],
        alone: &["--uncovered"],
        usage: "skein attach <box> [--agent <runtime>] [--uncovered]",
    },
    Takes {
        verbs: &["cockpit-stop"],
        words: 0,
        valued: &[],
        alone: &[],
        usage: "skein cockpit-stop",
    },
];

fn takes(cmd: &str) -> Option<&'static Takes> {
    TAKES.iter().find(|t| t.verbs.contains(&cmd))
}

/// How `cmd` is typed, for a refusal.
fn usage(cmd: &str) -> String {
    format!("usage: {}", takes(cmd).map_or("skein help", |t| t.usage))
}

/// `rest`, the arguments of `cmd`, with its words ahead of its flags, or why one of them is not
/// something `cmd` takes: a flag it does not know, one with its value missing, or a word too many.
/// A verb that is not in [`TAKES`] is handed its arguments as they came.
fn in_order(cmd: &str, rest: &[String]) -> Result<Vec<String>, String> {
    let local = cmd == "add" && rest.first().is_some_and(|a| a == "--local");
    let Some(takes) = takes(cmd).filter(|_| !local) else {
        return Ok(rest.to_vec());
    };
    let refused = |why: String| Err(format!("{why} Nothing was done.\n  {}", usage(cmd)));
    let (mut words, mut flags) = (Vec::new(), Vec::new());
    let mut args = rest.iter();
    while let Some(arg) = args.next() {
        if takes.valued.contains(&arg.as_str()) {
            let Some(value) = args.next().filter(|v| !v.starts_with('-')) else {
                return refused(format!("{arg} needs a value after it."));
            };
            flags.extend([arg.clone(), value.clone()]);
        } else if takes.alone.contains(&arg.as_str()) {
            flags.push(arg.clone());
        } else if arg.starts_with('-') || words.len() == takes.words {
            return refused(format!("skein {cmd} does not take {arg:?}."));
        } else {
            words.push(arg.clone());
        }
    }
    words.extend(flags);
    Ok(words)
}

fn print_help() {
    print!("{}", skein::help::HELP);
}

/// What `POST /api/repos` answers that `skein add` reads: the repo it registered. The rest of the
/// answer is the cockpit's (the slug and the token note for its dialog).
#[derive(serde::Deserialize)]
struct AddedRepo {
    repo: skein::repos::Repo,
}

/// What `POST /api/repos/:id/record-arrival` answers: the code that starts the repo where it went.
#[derive(serde::Deserialize)]
struct Answered {
    answer: String,
}

/// `skein add <git-url> [--id <id>]` — register a repo so skein can launch + observe boxes for it
/// with zero repo-side setup. skein makes and manages the repo's store, under its own home.
fn cmd_add(source: &str, opts: &[String]) -> Result<(), String> {
    let id = flag(opts, "--id");
    // Refused rather than ignored: a flag that is accepted and then does nothing tells the person
    // their choice was kept when it was not.
    if flag(opts, "--agent").is_some() {
        return Err(
            "a repo has no runtime of its own any more: a box runs the fleet's default agent, \
                    or the one you pick for it — `skein start <box> --agent <runtime>`"
                .into(),
        );
    }
    // `--store` pointed a new repo at a store kept elsewhere, and went with the owner's product
    // review (SKEIN-1607). Refused for `--agent`'s reason: ignored, the person would believe their
    // store was adopted.
    if opts.iter().any(|a| a == "--store") {
        return Err(
            "a repo's store is always skein's own now, under its home: leave out --store and \
             skein makes one. A repo added with --store before keeps the store it has."
                .into(),
        );
    }
    let repo = match skein::fleet::server_for("add")? {
        Some(server) => {
            let added: AddedRepo = server.call(
                "POST",
                "/api/repos",
                serde_json::json!({ "source": source, "id": id.unwrap_or_default() }),
            )?;
            added.repo
        }
        None => skein::repos::add_repo(source, id.as_deref())?,
    };
    println!("{BOLD}added{RESET} {CYAN}{}{RESET}", repo.id);
    println!("  {DIM}source{RESET}  {}", repo.source);
    println!(
        "  {DIM}mirror{RESET}  {}",
        skein::repos::mirror_path(&repo.id).display()
    );
    println!("  {DIM}store {RESET}  {}", repo.store);
    println!(
        "\n{DIM}launch a box:{RESET} open the cockpit and create {CYAN}{}-<branch>{RESET}",
        repo.id
    );
    Ok(())
}

/// Read a `--flag value` pair out of the remaining args (returns the value if present).
fn flag(opts: &[String], name: &str) -> Option<String> {
    opts.iter()
        .position(|a| a == name)
        .and_then(|i| opts.get(i + 1))
        .cloned()
}

fn flags(opts: &[String], name: &str) -> Vec<String> {
    opts.iter()
        .enumerate()
        .filter_map(|(index, value)| (value == name).then_some(opts.get(index + 1)).flatten())
        .cloned()
        .collect()
}

/// `skein add --local <name> [--copy <git-url>]` — add a repo that lives only on this machine,
/// empty or as a one-time copy of a remote, through the one function the cockpit's add dialog
/// calls (`repos::add_machine_only_repo`, behind `POST /api/repos` with `local`).
///
/// Every other flag is refused, as the route refuses every field beside `local`: each is
/// something this repo will not have, and accepting one to drop it would say it was kept. A
/// folder is not offered here: skein starts a repo only from a folder it was handed, which is
/// the cockpit's upload.
fn cmd_add_local(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "usage: skein add --local <name> [--copy <git-url>]";
    let Some(name) = args.first().filter(|a| !a.starts_with('-')) else {
        return Err(format!("{USAGE}   (name the repo)"));
    };
    let opts = &args[1..];
    let copy = flag(opts, "--copy");
    let mut i = 0;
    while i < opts.len() {
        match opts[i].as_str() {
            "--copy" if copy.is_some() => i += 2,
            "--copy" => return Err(format!("--copy takes the git URL to copy once.\n  {USAGE}")),
            other => {
                return Err(format!(
                    "a repo that lives only on this machine takes no {other:?}: it has no \
                     remote, no GitHub identity and a store skein makes for it. Nothing was \
                     added. To start it from a folder, use the cockpit's add dialog, which \
                     uploads one.\n  {USAGE}"
                ))
            }
        }
    }
    let added: skein::repos::MachineOnlyAdded = match skein::fleet::server_for("add")? {
        Some(server) => server.call(
            "POST",
            "/api/repos",
            serde_json::json!({ "local": {
                "name": name,
                "start": if copy.is_some() { "copy" } else { "empty" },
                "from": copy.as_deref().unwrap_or_default(),
            } }),
        )?,
        None => {
            let start = match copy.as_deref() {
                Some(from) => skein::repos::LocalStart::Copy(from),
                None => skein::repos::LocalStart::Empty,
            };
            skein::repos::add_machine_only_repo(name, start)?
        }
    };
    let repo = &added.repo;
    println!(
        "{BOLD}added{RESET} {CYAN}{}{RESET}, which lives only on this machine",
        repo.id
    );
    println!(
        "  {DIM}master{RESET}  {}",
        skein::repos::master_path(&repo.id).display()
    );
    println!(
        "  {DIM}mirror{RESET}  {}",
        skein::repos::mirror_path(&repo.id).display()
    );
    println!("  {DIM}store {RESET}  {}", repo.store);
    if let Some(kept) = &added.kept {
        println!("\n{kept}");
    }
    println!(
        "\n{DIM}launch a box:{RESET} open the cockpit and create {CYAN}{}-<branch>{RESET}",
        repo.id
    );
    Ok(())
}

fn cmd_shared(args: &[String]) -> Result<(), String> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err("usage: skein shared import <box> [--include <name> ...] [--apply]".into());
    };
    if action != "import" {
        return Err(format!(
            "unknown shared action {action:?}; usage: skein shared import <box>"
        ));
    }
    let Some(box_name) = args.get(1) else {
        return Err("usage: skein shared import <box> [--include <name> ...] [--apply]".into());
    };
    let box_name = &box_named(box_name)?;
    let opts = &args[2..];
    let selected = flags(opts, "--include");
    let apply = opts.iter().any(|arg| arg == "--apply");
    if apply {
        if selected.is_empty() {
            return Err("--apply requires at least one explicit --include <top-level-name>".into());
        }
        let result = skein::sharedhome::import_shared_home(box_name, &selected)?;
        print!("{result}");
        return Ok(());
    }

    let inventory = skein::sharedhome::shared_home_inventory(box_name)?;
    println!("{BOLD}shared-home import inventory{RESET}  {CYAN}{box_name}{RESET}");
    println!("{DIM}read-only: nothing has been copied{RESET}\n");
    for item in inventory {
        if item.eligible {
            println!(
                "  {BOLD}✓{RESET} {:<36} {:<9} {}",
                item.name,
                item.kind,
                human_bytes(item.bytes)
            );
        } else {
            println!(
                "  {DIM}— {:<36} {:<9} excluded: {}{RESET}",
                item.name, item.kind, item.reason
            );
        }
    }
    println!(
        "\n{DIM}Apply only after reviewing the list:{RESET}\n  skein shared import {box_name} --include <name> [--include <name> ...] --apply\n\n{DIM}Nested hidden files, credentials, dependencies, and build outputs remain excluded. Existing destinations are never overwritten.{RESET}"
    );
    Ok(())
}

fn human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes / MIB)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes / KIB)
    } else {
        format!("{bytes:.0} B")
    }
}

/// `skein remove <repo> [--confirm <repo>]` — the removal `DELETE /api/repos/:id` runs
/// ([`skein::repos::remove_repo_and_boxes`], SKEIN-1659): a repo is removed only when its id is
/// named again (SKEIN-1944), and its boxes are deleted first, each as `sandbox::destroy_box` deletes
/// one, so no box is left running with no repo, to lose its token at the next refresh. The boxes are the ones the cockpit's page would list.
fn cmd_remove(id: &str, confirm: Option<&str>) -> Result<(), String> {
    let removed: skein::repos::RemovedRepo = match skein::fleet::server_for("remove")? {
        Some(server) => server.call(
            "DELETE",
            &format!("/api/repos/{}", skein::fleet::path_segment(id)),
            serde_json::json!({ "name": confirm.unwrap_or_default(), "confirm": "flag" }),
        )?,
        None => {
            let boxes: Vec<String> = skein::board::load_views()
                .into_iter()
                .filter(|v| v.repo == id)
                .map(|v| v.name)
                .collect();
            skein::repos::remove_repo_and_boxes(
                id,
                &boxes,
                confirm,
                skein::repos::Confirm::Flag,
                |name| {
                    eprintln!("{DIM}skein:{RESET} deleting {name}…");
                    skein::sandbox::destroy_box(&skein::util::Name::checked(name)?)
                },
            )
            .map_err(|refused| refused.why().to_string())?
        }
    };
    let repo = removed.repo;
    let gone = match removed.deleted.len() {
        0 => String::new(),
        n => format!(" and {n} box{}", if n == 1 { "" } else { "es" }),
    };
    println!("{BOLD}removed{RESET} {CYAN}{}{RESET}{gone}", repo.id);
    for warning in &removed.warnings {
        eprintln!("{DIM}skein:{RESET} {warning}");
    }
    // The mirror and the store are skein's; a source tree, if there is one, is the user's own
    // checkout and was never skein's to make or to delete.
    println!(
        "  {DIM}files left on disk — delete if you're sure:{RESET}\n    {}\n    {}",
        skein::repos::mirror_path(&repo.id).display(),
        repo.store
    );
    Ok(())
}

/// `skein archive <repo>` — what the cockpit's Archive does (SKEIN-1657): the flag first, then
/// every running box of the repo stopped, then the GitHub tokens taken out of every box of it
/// (SKEIN-1667). Nothing else is deleted.
///
/// A box with work running is not stopped unless `now` says so: the command names each one and what
/// it runs, and the line that goes ahead.
fn cmd_archive(id: &str, now: bool) -> Result<(), String> {
    if !now {
        refuse_over_work(id, &format!("skein archive {id} --now"))?;
    }
    let archived: skein::repos::ArchivedRepo = match skein::fleet::server_for("archive")? {
        Some(server) => server.call(
            "POST",
            &format!("/api/repos/{}/archive", skein::fleet::path_segment(id)),
            serde_json::json!({ "archived": true }),
        )?,
        None => archive_here(id)?,
    };
    let stopped = match archived.stopped.len() {
        0 => String::new(),
        n => format!(", {n} box{} stopped", if n == 1 { "" } else { "es" }),
    };
    println!("{BOLD}archived{RESET} {CYAN}{id}{RESET}{stopped}");
    for warning in &archived.warnings {
        eprintln!("{DIM}skein:{RESET} {warning}");
    }
    println!(
        "  {DIM}its boxes keep their checkouts, branches and conversations; none starts until \
         `skein unarchive {id}`{RESET}"
    );
    Ok(())
}

/// `Err` naming the running boxes of repo `id` that have work running, each with what it runs, and
/// `go`, the line that stops them anyway; `Ok` when none has any.
fn refuse_over_work(id: &str, go: &str) -> Result<(), String> {
    let boxes = skein::fleet::may_be_running(skein::volume::repo_boxes(id));
    let working: Vec<(String, Vec<String>)> = boxes
        .into_iter()
        .map(|name| (name.clone(), skein::board::work_now(&name)))
        .collect();
    match over_work(&working, go) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

fn over_work(boxes: &[(String, Vec<String>)], go: &str) -> Option<String> {
    let lines: Vec<String> = boxes
        .iter()
        .filter(|(_, work)| !work.is_empty())
        .map(|(name, work)| format!("  {name}: {}", work.join(", ")))
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "this stops boxes that have work running, and what runs is lost:\n{}\nNothing was \
             stopped. To stop them and go on: {go}",
            lines.join("\n")
        )
    })
}

/// [`cmd_archive`] with no server to ask: what `POST /api/repos/:id/archive` does, in this process.
fn archive_here(id: &str) -> Result<skein::repos::ArchivedRepo, String> {
    let boxes: Vec<String> = skein::board::load_views()
        .into_iter()
        .filter(|v| v.repo == id)
        .map(|v| v.name)
        .collect();
    let running = skein::fleet::may_be_running(boxes.iter().cloned());
    skein::repos::archive_repo(id, &boxes, &running, |name| {
        eprintln!("{DIM}skein:{RESET} stopping {name}…");
        skein::sandbox::stop_box(
            &skein::util::Name::checked(name)?,
            skein::reports::StopReason::Archive,
        )
    })
}

/// `skein unarchive <repo>` — its boxes may start again. None is started here.
fn cmd_unarchive(id: &str) -> Result<(), String> {
    match skein::fleet::server_for("unarchive")? {
        Some(server) => {
            server.call::<skein::repos::ArchivedRepo>(
                "POST",
                &format!("/api/repos/{}/archive", skein::fleet::path_segment(id)),
                serde_json::json!({ "archived": false }),
            )?;
        }
        None => {
            skein::repos::set_archived(id, false)?;
        }
    }
    println!(
        "{BOLD}unarchived{RESET} {CYAN}{id}{RESET} {DIM}(its boxes start again when started){RESET}"
    );
    Ok(())
}

/// `skein repo-arrived <repo> <code>`, on the machine a repo was moved from: record the arrival,
/// given the code the import there ended with, and say the code that starts it there
/// (`docs/designs/move-a-repo.md` §6).
fn cmd_repo_arrived(id: &str, code: &str) -> Result<(), String> {
    let answer = match skein::fleet::server_for("repo-arrived")? {
        Some(server) => {
            let said: Answered = server.call(
                "POST",
                &format!(
                    "/api/repos/{}/record-arrival",
                    skein::fleet::path_segment(id)
                ),
                serde_json::json!({ "code": code }),
            )?;
            said.answer
        }
        None => skein::repos::confirm_arrival(id, code)?,
    };
    println!(
        "{BOLD}recorded{RESET} {CYAN}{id}{RESET} as moved: it is not unarchived here from now on.\n\
         On the machine it went to, run:\n  skein unarchive {id} --arrived {answer}"
    );
    Ok(())
}

/// `skein unarchive <repo> --arrived <code>`: start a repo moved here once the machine it left has
/// recorded it, and the boxes that were running there.
fn cmd_finish_arrival(id: &str, code: &str) -> Result<(), String> {
    let arrived: skein::repos::Arrived = match skein::fleet::server_for("unarchive")? {
        Some(server) => server.call(
            "POST",
            &format!(
                "/api/repos/{}/finish-arrival",
                skein::fleet::path_segment(id)
            ),
            serde_json::json!({ "code": code }),
        )?,
        None => skein::sandbox::start_arrived_repo(id, code)?,
    };
    let started = match arrived.started.len() {
        0 => String::new(),
        n => format!(", {n} box{} started", if n == 1 { "" } else { "es" }),
    };
    println!("{BOLD}unarchived{RESET} {CYAN}{id}{RESET}{started}");
    for warning in &arrived.warnings {
        eprintln!("{DIM}skein:{RESET} {warning}");
    }
    Ok(())
}

/// `skein bring-back <repo> [--confirm <repo>]`: run the copy a move left here again.
fn cmd_bring_back(id: &str, confirm: Option<&str>) -> Result<(), String> {
    match skein::fleet::server_for("bring-back")? {
        Some(server) => {
            server.call::<skein::repos::Repo>(
                "POST",
                &format!("/api/repos/{}/bring-back", skein::fleet::path_segment(id)),
                serde_json::json!({ "name": confirm.unwrap_or_default() }),
            )?;
        }
        None => {
            skein::repos::bring_back(id, confirm)?;
        }
    }
    println!(
        "{BOLD}brought back{RESET} {CYAN}{id}{RESET} {DIM}(its boxes start again when started){RESET}"
    );
    Ok(())
}

/// `skein delete-copy <repo> [--confirm <repo>]`: list what the copy a move left here holds, and
/// delete it when the repo's name is given again.
fn cmd_delete_copy(id: &str, confirm: Option<&str>) -> Result<(), String> {
    let deleted: skein::repos::DeletedCopy = match skein::fleet::server_for("delete-copy")? {
        Some(server) => server.call(
            "POST",
            &format!("/api/repos/{}/delete-copy", skein::fleet::path_segment(id)),
            serde_json::json!({ "name": confirm.unwrap_or_default() }),
        )?,
        None => {
            let boxes = skein::volume::repo_boxes(id);
            skein::sandbox::delete_copy_left_behind(id, &boxes, confirm)?
        }
    };
    println!(
        "{BOLD}deleted{RESET} the copy of {CYAN}{id}{RESET} left here: {} path(s)",
        deleted.removed.len()
    );
    for warning in &deleted.warnings {
        eprintln!("{DIM}skein:{RESET} {warning}");
    }
    Ok(())
}

fn cmd_repos() -> Result<(), String> {
    let repos = skein::repos::load_repos();
    if repos.is_empty() {
        println!("{DIM}no repos yet — add one with: skein add <git-url>{RESET}");
        return Ok(());
    }
    for r in &repos {
        // A repo says where it came from, and that is now always a remote.
        let note = if r.archived {
            format!(" {DIM}(archived){RESET}")
        } else {
            String::new()
        };
        println!("{BOLD}{CYAN}{}{RESET}{note}\n  {}", r.id, r.source);
    }
    println!("\n{DIM}{} repos{RESET}", repos.len());
    Ok(())
}

/// `--stop` is the source's half of a move's cutover: stop this fleet's boxes once idle, or with
/// `--now` without waiting, and hold their starts, before the backup (SKEIN-1946).
fn cmd_migrate_send(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "usage: skein migrate send <file> [--leave-out-build-output] \
                         [--skip-unreadable] [--stop [--now]]   (to move the volume into a \
                         directory named send, write ./send)";
    let mut file = None;
    let mut options = skein::volume::SendOptions::default();
    let (mut stop, mut now) = (false, false);
    for arg in args {
        match arg.as_str() {
            "--leave-out-build-output" => options.leave_out_build_output = true,
            "--skip-unreadable" => options.skip_unreadable = true,
            "--stop" => stop = true,
            "--now" => now = true,
            flag if flag.starts_with("--") => return Err(USAGE.into()),
            path if file.is_none() => file = Some(path),
            _ => return Err(USAGE.into()),
        }
    }
    let file = file.ok_or(USAGE)?;
    if now && !stop {
        return Err(USAGE.into());
    }
    if stop {
        let boxes = FleetBoxes { for_move: true };
        return skein::volume::migrate_send_for_move(file, &options, &boxes, now)
            .map(|report| println!("{report}"));
    }
    skein::volume::migrate_send(file, &options).map(|report| println!("{report}"))
}

/// `skein migrate rollback <fleet-id> [--now]`: `--now` is the owner's Stop now, the boxes stopped
/// without waiting for their turns to end.
fn cmd_migrate_rollback(args: &[String]) -> Result<(), String> {
    let now = args.iter().any(|a| a == "--now");
    match args.iter().filter(|a| *a != "--now").collect::<Vec<_>>()[..] {
        [fleet] if args.len() == 1 + usize::from(now) => {
            skein::volume::migrate_rollback(fleet, &FleetBoxes { for_move: false }, now)
                .map(|report| println!("{report}"))
        }
        _ => Err(
            "usage: skein migrate rollback <fleet-id> [--now]   (run on the fleet a move \
             arrived at; to move the volume into a directory named rollback, write \
             ./rollback)"
                .into(),
        ),
    }
}

/// This fleet's boxes, as a rollback or a move's source stops them: running, or not known to be
/// stopped, by the fleet's liveness (`fleet::may_be_running`), idle by `fleet::idle`, and stopped by `sandbox::stop_box`, the stop `send-repo` stops
/// a repo's boxes with. Starts are held by the rollback's VM-local marker, or for a move by the
/// record on the volume the new fleet's cutover reads (`fence::hold_for_move`).
struct FleetBoxes {
    for_move: bool,
}

impl skein::volume::RollbackBoxes for FleetBoxes {
    fn running(&self) -> Vec<String> {
        let mut names: std::collections::BTreeSet<String> =
            skein::fleet::fleet_liveness().into_keys().collect();
        let placed = skein::place::placed_boxes(&skein::place::fleet_sandbox());
        names.extend(
            placed
                .unwrap_or_default()
                .boxes
                .into_iter()
                .map(|(name, _)| name.to_string()),
        );
        skein::fleet::may_be_running(names)
    }
    fn idle(&self, name: &str) -> skein::fleet::idle::Idle {
        let (state, exact, _) = skein::board::engine_now(name);
        skein::fleet::idle::idle(exact.as_ref(), &state)
    }
    fn stop(&self, name: &str) -> Result<(), String> {
        eprintln!("{DIM}skein:{RESET} stopping {name}…");
        skein::sandbox::stop_box(
            &skein::util::Name::checked(name)?,
            skein::reports::StopReason::Move,
        )
    }
    fn hold_starts(&self, to: &str) -> Result<(), String> {
        if self.for_move {
            skein::fence::hold_for_move(&skein::config::skein_home())
        } else {
            skein::fence::hold_starts(to)
        }
    }
    fn pause(&self) {
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    fn say(&self, line: &str) {
        eprintln!("{DIM}skein:{RESET} {line}");
    }
}

/// `skein send-repo <repo> <file>`: archive the repo with its move recorded, stop its boxes, then
/// pack it (`docs/designs/move-a-repo.md` §2 and §3). Asked again after a failed pack, it goes on.
///
/// Each stage is written to the move's record as it begins, and how it ended: the server that ran
/// this, or one started since, goes on from there.
fn cmd_send_repo(args: &[String]) -> Result<(), String> {
    use skein::repos::Stage;
    const USAGE: &str = "usage: skein send-repo <repo-id> <file> [--with-caches] \
                         [--leave-out-build-output] [--skip-unreadable] [--now] [--seal \
                         [--passphrase-fd <n>] | --for-machine <name>]";
    let mut words = Vec::new();
    let mut options = skein::volume::RepoSendOptions::default();
    let mut seal = false;
    // Stop the boxes that have work running too. The cockpit passes it: its dialog has named them.
    let mut now = false;
    // The cockpit's, for a move straight to a paired machine (SKEIN-1805): the move is recorded as
    // going to that machine, and the server streams the bundle there once it is packed.
    let mut machine = None;
    let mut from = skein::volume::PassphraseFrom::Prompt;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--with-caches" => options.with_caches = true,
            "--leave-out-build-output" => options.leave_out_build_output = true,
            "--skip-unreadable" => options.skip_unreadable = true,
            "--seal" => seal = true,
            "--now" => now = true,
            "--passphrase-fd" => from = passphrase_fd(rest.next(), USAGE)?,
            "--for-machine" => machine = Some(rest.next().ok_or(USAGE)?.clone()),
            flag if flag.starts_with("--") => return Err(USAGE.into()),
            word => words.push(word),
        }
    }
    if (from != skein::volume::PassphraseFrom::Prompt && !seal) || (seal && machine.is_some()) {
        return Err(USAGE.into());
    }
    let [id, file] = words[..] else {
        return Err(USAGE.into());
    };
    if !now {
        refuse_over_work(id, &format!("skein send-repo {} --now", args.join(" ")))?;
    }
    let boxes = skein::volume::repo_boxes(id);
    let running = skein::fleet::may_be_running(boxes.iter().cloned());
    let to = match machine {
        Some(name) => skein::repos::MoveTo::Machine(name),
        None => skein::repos::MoveTo::File(file.to_string()),
    };
    let archived = skein::repos::archive_for_move(id, to, &boxes, &running, |name| {
        eprintln!("{DIM}skein:{RESET} stopping {name}…");
        skein::sandbox::stop_box(
            &skein::util::Name::checked(name)?,
            skein::reports::StopReason::Move,
        )
    })?;
    for warning in &archived.warnings {
        eprintln!("{DIM}skein:{RESET} {warning}");
    }
    let on = archived.repo.moving.unwrap_or_default();
    let at = |stage| skein::repos::update_move(id, &on.at, |on| on.stage = Some(stage));
    let sent = if !archived.warnings.is_empty() && archived.stopped.len() < running.len() {
        Err(format!(
            "{}\nNot every box of {id} stopped, so it was not packed.",
            archived.warnings.join("\n")
        ))
    } else if seal {
        skein::volume::send_repo_sealed(id, std::path::Path::new(file), &options, &from, |stage| {
            match stage {
                Stage::Pack => eprintln!("{DIM}skein:{RESET} packing {id}…"),
                _ => eprintln!("{DIM}skein:{RESET} sealing it with the passphrase…"),
            }
            at(stage)
        })
    } else {
        at(Stage::Pack).and_then(|()| skein::volume::send_repo(id, file, &options))
    };
    let next = match on.to {
        skein::repos::MoveTo::Machine(_) => Stage::Send,
        skein::repos::MoveTo::File(_) => Stage::Done,
    };
    match sent.and_then(|report| at(next).map(|()| report)) {
        Ok(report) => {
            println!("{report}");
            Ok(())
        }
        Err(why) => {
            let _ = skein::repos::update_move(id, &on.at, |on| on.not_packed(id, &why));
            Err(format!("{why}\n{id} stays archived for the move: run this again, or `skein unarchive {id}` to call it off."))
        }
    }
}

/// The passphrase's descriptor, from the word after `--passphrase-fd`.
fn passphrase_fd(
    word: Option<&String>,
    usage: &str,
) -> Result<skein::volume::PassphraseFrom, String> {
    word.and_then(|n| n.parse::<i32>().ok())
        .filter(|n| *n >= 0)
        .map(skein::volume::PassphraseFrom::Fd)
        .ok_or_else(|| usage.to_string())
}

/// `skein receive-repo <file> [--passphrase-fd <n>]`: import a packed repo, opening a sealed file
/// with its passphrase first (`docs/designs/move-a-repo.md`, "By file").
fn cmd_receive_repo(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "usage: skein receive-repo <file> [--passphrase-fd <n>]";
    let from = match args {
        [file] if !file.starts_with("--") => skein::volume::PassphraseFrom::Prompt,
        [file, flag, n] if !file.starts_with("--") && flag == "--passphrase-fd" => {
            passphrase_fd(Some(n), USAGE)?
        }
        _ => return Err(USAGE.into()),
    };
    skein::volume::receive_repo_file(&args[0], &from).map(|report| println!("{report}"))
}

fn cmd_migrate_receive(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "usage: skein migrate receive <file> (--into <empty-dir> | --here)   \
                         (to move the volume into a directory named receive, write ./receive)";
    match args {
        [file, flag, into] if flag == "--into" && !file.starts_with("--") => {
            skein::volume::migrate_receive(file, into).map(|report| println!("{report}"))
        }
        // A move landing on this fleet's root and volume (SKEIN-2003).
        [file, flag] if flag == "--here" && !file.starts_with("--") => {
            skein::volume::migrate_receive_here(file).map(|report| println!("{report}"))
        }
        _ => Err(USAGE.into()),
    }
}

fn cmd_ls() -> Result<(), String> {
    // Read-only. It once relayed mail between repos on the way; no mail crosses a repo (SKEIN-1618).
    // Same sbx-sourced, "who-needs-me-first"-sorted fleet the web cockpit shows (sbx ∪ registry).
    let views = skein::board::load_views();
    if views.is_empty() {
        println!(
            "{DIM}the skein is empty — add a repo (skein add <git-url>) then launch a box{RESET}"
        );
        return Ok(());
    }

    let w_name = views
        .iter()
        .map(|v| v.name.len())
        .fold("BOX".len(), usize::max);
    let w_st = views
        .iter()
        .map(|v| shown_state(&v.state).len())
        .fold("STATE".len(), usize::max);
    let w_br = views
        .iter()
        .map(|v| v.branch.len())
        .fold("BRANCH".len(), usize::max);
    let w_age = views
        .iter()
        .map(|v| v.age.len())
        .fold("SEEN".len(), usize::max);

    println!(
        "{BOLD}  {}  {}  {}  {}  DIR{RESET}",
        pad("BOX", w_name),
        pad("STATE", w_st),
        pad("BRANCH", w_br),
        pad("SEEN", w_age),
    );

    for v in &views {
        let name_cell = if v.tier >= 4 {
            format!("{DIM}{}{RESET}", v.name)
        } else {
            format!("{BOLD}{}{RESET}", v.name)
        };
        println!(
            "{} {}  {}  {}  {}  {DIM}{}{RESET}",
            dot(v.tier),
            pad_colored(&name_cell, v.name.len(), w_name),
            pad(shown_state(&v.state), w_st),
            pad_colored(&format!("{CYAN}{}{RESET}", v.branch), v.branch.len(), w_br),
            pad(&v.age, w_age),
            v.dir,
        );
    }

    println!("\n{DIM}{} boxes{RESET}", views.len());
    Ok(())
}

/// A box's state in the word the cockpit uses for it (SKEIN-1189).
///
/// The registry's `live` (the sandbox is up and no agent has said otherwise) is drawn as `active` on
/// the board (`cockpit/src/groups.mjs`), so `skein ls` printing `live` gave one box two names
/// depending on where somebody looked. The wire keeps `live`; only what a person reads changes.
fn shown_state(state: &str) -> &str {
    if state == "live" {
        "active"
    } else {
        state
    }
}

fn dot(tier: u8) -> &'static str {
    match tier {
        0 => "\x1b[31m●\x1b[0m", // needs-input — red (decision/permission blocking)
        1 => "\x1b[33m●\x1b[0m", // waiting — amber (your move)
        2 => "\x1b[32m●\x1b[0m", // done — green (finished; green = done everywhere)
        3 => "\x1b[34m●\x1b[0m", // working / live — blue (in progress)
        4 => "\x1b[2m●\x1b[0m",  // idle — dim filled
        _ => "\x1b[2m○\x1b[0m",  // stale / unknown — dim hollow
    }
}

fn pad(s: &str, w: usize) -> String {
    if s.len() >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - s.len()))
    }
}

fn pad_colored(s: &str, visible: usize, w: usize) -> String {
    if visible >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - visible))
    }
}

/// Preflight: is the registry resolvable and are the external tools skein drives present?
/// Always returns Ok — it's a report, not a gate. Failures print, they don't abort.
/// `skein usage --rereads [--dir <claude-projects>] [--t7-within <requests>] [--json]` — the
/// offline counterfactual for T5 to T8 (SKEIN-1072, SKEIN-1081): what each technique would have
/// saved across the fleet's transcripts, and how many cases show it failing. It calls no model.
/// `--dir` replays one transcript directory instead of every box's; `--t7-within` sets T7's window.
fn cmd_usage(opts: &[String]) -> Result<(), String> {
    const USAGE: &str =
        "usage: skein usage --rereads [--dir <claude-projects>] [--t7-within <requests>] [--json]";
    if !opts.iter().any(|a| a == "--rereads") {
        return Err(USAGE.into());
    }
    let dir = flag(opts, "--dir");
    for (i, a) in opts.iter().enumerate() {
        let a_value = i > 0 && matches!(opts[i - 1].as_str(), "--dir" | "--t7-within");
        if !a_value && !matches!(a.as_str(), "--rereads" | "--dir" | "--t7-within" | "--json") {
            return Err(format!("unknown argument {a:?}; {USAGE}"));
        }
    }
    let mut params = skein::usage::counterfactual::Params::default();
    if let Some(n) = flag(opts, "--t7-within") {
        params.t7_within = n
            .parse()
            .map_err(|_| format!("--t7-within takes a number of requests, not {n:?}; {USAGE}"))?;
    }
    let report = match &dir {
        Some(d) => {
            let path = std::path::PathBuf::from(d);
            if !path.is_dir() {
                return Err(format!("{d} is not a directory; {USAGE}"));
            }
            skein::usage::counterfactual::replay(&[path], params)
        }
        None => skein::usage::counterfactual::replay_fleet(params),
    };
    if opts.iter().any(|a| a == "--json") {
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        println!("{json}");
        return Ok(());
    }
    let money = |c: f64| format!("${c:.2}");
    let pct = |part: u64, whole: u64| {
        if whole == 0 {
            "-".to_string()
        } else {
            format!("{:.1}%", part as f64 * 100.0 / whole as f64)
        }
    };
    println!(
        "{BOLD}offline counterfactual{RESET} {DIM}(no model was called){RESET}\n  \
         {} transcripts, {} requests after the (message id, request id) dedupe",
        report.transcripts, report.requests
    );
    match report.tokens_per_char {
        Some(k) => println!(
            "  {k:.3} tokens per character, {DIM}APPROXIMATE: measured from {} gaps between \
             consecutive requests{RESET}",
            report.ratio_gaps
        ),
        None => println!(
            "  {DIM}no gap between requests held only tool results, so no token figure \
             below can be measured and each reads 0{RESET}"
        ),
    }
    println!(
        "  every tool result: {} results, ~{} tokens, ~{}",
        report.tool_results.results,
        report.tool_results.tokens,
        money(report.tool_results.cost)
    );
    for t in &report.techniques {
        println!("\n{BOLD}{}{RESET}  {}", t.id, t.name);
        let row = |label: &str, m: &skein::usage::counterfactual::Measure| {
            println!(
                "  {label:<10} {:>8} results  ~{:>12} tokens  ~{:>10}  {:>6} of baseline tokens",
                m.results,
                m.tokens,
                money(m.cost),
                pct(m.tokens, t.baseline.tokens)
            );
        };
        row("baseline", &t.baseline);
        row("saving", &t.saving);
        row("UNSAFE", &t.unsafe_cases);
        println!("  {DIM}unsafe: {}{RESET}", t.unsafe_rule);
        if t.id == "T7" && report.t7_whole_cap > 0 {
            println!(
                "  {DIM}no whole file counted above {} characters, the most a whole-file Read \
                 returned{RESET}",
                report.t7_whole_cap
            );
        }
        if !t.unsafe_by.is_empty() {
            let by: Vec<String> = t
                .unsafe_by
                .iter()
                .map(|(k, n)| format!("{k} {n}"))
                .collect();
            println!("  {DIM}unsafe, by kind: {}{RESET}", by.join(", "));
        }
    }
    println!(
        "\n{DIM}tokens are approximate; dollars are priced at the rates of {}, a result carried \
         as one cache write and then a cache read per later request until a compaction{RESET}",
        report.prices_as_of
    );
    if report.unpriced_tokens > 0 {
        println!(
            "{DIM}~{} tool-result tokens ran on a model the price table does not know and are \
             not in any dollar figure{RESET}",
            report.unpriced_tokens
        );
    }
    // Named here, not only counted in `--json`: a transcript left out is the one figure above
    // that cannot show its own absence (SKEIN-1846).
    if !report.skipped.is_empty() {
        println!(
            "\n{BOLD}not counted in full{RESET} {DIM}({} transcripts){RESET}",
            report.skipped.len()
        );
        for s in &report.skipped {
            println!(
                "  {}  {DIM}{}: {}{RESET}",
                s.path,
                skein::repos::sized(s.bytes),
                s.what
            );
        }
    }
    Ok(())
}

fn cmd_doctor() -> Result<(), String> {
    const OK: &str = "\x1b[32m✓\x1b[0m";
    const BAD: &str = "\x1b[31m✗\x1b[0m";
    const WARN: &str = "\x1b[33m!\x1b[0m";
    // The build first: half of doctor's use is "did the restart pick up the fix", and every line
    // below is a claim made BY some build — unattributed, they were twice pinned on the wrong one.
    println!(
        "{BOLD}skein doctor{RESET} {DIM}build {}{RESET}\n",
        skein::health::BUILD_REVISION
    );

    let owner = skein::fence::describe(&skein::config::skein_home());
    let mark = match owner.starts_with("FENCED") || owner.starts_with("unreadable") {
        true => BAD,
        false => OK,
    };
    println!("{mark} fleet owner   {DIM}{owner}{RESET}");
    // Second, because it is about every line below: what stands between this fleet and the host.
    let way = skein::place::Way::here();
    if let Some(warning) = way.weaker_wall {
        println!("{WARN} boundary      {warning}");
    }
    if let Some(rules) = way.bridge.and_then(skein::health::bridge_rules) {
        println!("{DIM}·{RESET} firewall      {rules}");
    }
    let addr = env::var("SKEIN_ADDR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1:7878".into());
    println!("{DIM}·{RESET} bind          http://{addr}  {DIM}($SKEIN_ADDR){RESET}");
    // The *openable* URL, not just the address it binds. The address alone is the one thing that
    // does not work: the API needs the fleet's token, so a bare `http://127.0.0.1:7878` loads a page
    // whose every request is refused. A diagnostic that prints the address and stops is handing over
    // the broken half of the answer.
    //
    // **The URL carries the token even when `$SKEIN_NO_API_AUTH` is set** (SKEIN-962). Until then
    // this branched on `apiauth::disabled` and printed a bare address under the switch — which is
    // now the one URL that cannot work either way. The fleet's cockpit refuses the switch
    // (`apiauth::off_switch_refused`, architecture §7): a server the doorway started with it set
    // serves nothing but the refusal, and one started without it wants the token. Neither of them
    // opens on an address alone, so the switch does not change what to print — it adds a line
    // saying it will not do what its name says.
    match skein::apiauth::stored() {
        Some(t) => println!("{OK} cockpit       http://{addr}/?t={t}"),
        None => println!(
            "{DIM}·{RESET} cockpit       http://{addr}/?t=…  {DIM}(the token is minted at the \
             server's first start){RESET}"
        ),
    }
    // Read rather than obeyed: this is `skein`, not the cockpit, so what it can report is that the
    // switch is set in an environment the fleet's server is started from — not that any particular
    // server took it. `apiauth::switch_set` is the reading and `apiauth::disabled` is the decision,
    // and the two exist separately because of exactly this line. The sentence says what a server
    // started under it will do.
    if skein::apiauth::switch_set() {
        println!(
            "{WARN} api auth      $SKEIN_NO_API_AUTH is set, and the fleet's cockpit refuses it \
             — a server started with it serves that refusal and nothing else. Unset it where the \
             server is started, then restart the server."
        );
    }

    // **No host tools on this list** (SKEIN-576). `sbx`, say, is host-only and absent in the fleet
    // by design, and a doctor that reported it
    // missing would be handing somebody a fault they cannot clear — which is worse than silence,
    // because the next real fault on the list gets read the same way.
    for (prog, why) in [
        ("git", "mirroring repos"),
        // curl, not gh: skein asks GitHub's API itself, with a token it already holds. The `gh` CLI
        // is never needed; a host `gh` login is only the last credential tried
        // (`gitgate::credential_for_repo`), read with `gh auth token`.
        ("curl", "asking GitHub (CI results, tokens, updates)"),
    ] {
        if have(prog) {
            println!("{OK} {prog:<13} on PATH  {DIM}{why}{RESET}");
        } else {
            println!("{BAD} {prog:<13} {}", not_on_path(prog, why));
        }
    }
    // The warden, which is not a tool on PATH and is checked here beside the ones that are — because
    // to somebody reading this list the question is the same: is the thing skein needs present.
    //
    // Information, not a verdict (SKEIN-1184): without a warden skein shows the command instead.
    {
        let w = skein::health::warden_report();
        let mark = match w.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!(
            "{mark} {:<13} {DIM}{}{RESET}",
            skein::health::label("warden"),
            w.detail
        );
        check_way_out(&w);
    }

    {
        // The host's own GitHub token, the one no repository's call runs on. It feeds reports only
        // (the token-expiry check, which the identities page shows), so having none is a fact to
        // state, not a fault: boxes push with their identity's App or tokens either way.
        use skein::gitgate::GhToken;
        let (mark, line) = host_token_line(skein::gitgate::host_token_source());
        let mark = match mark {
            DoctorMark::Ok => OK,
            DoctorMark::Info => INFO,
        };
        println!("{mark} github token  {line}");
        // Per repository, which credential skein's own calls about it read with — its CI and update
        // checks and its mirror (SKEIN-953) — and which a write would run on, from the one resolver.
        for repo in skein::repos::load_repos() {
            let Some(slug) = skein::gitgate::repo_slug(&repo) else {
                continue;
            };
            let reads = skein::gitgate::repo_token_source(&slug, skein::gitgate::Need::Read);
            let writes = skein::gitgate::repo_token_source(&slug, skein::gitgate::Need::Write);
            let named = |source: GhToken| match source {
                GhToken::WritePat => "its own stored token",
                GhToken::None => "nothing",
                other => other.label(),
            };
            let mark = if writes == GhToken::None { WARN } else { OK };
            println!(
                "{mark}   {slug}  {DIM}reads with {}, writes with {}{RESET}",
                named(reads),
                named(writes),
            );
        }
        // Which of them skein cannot read CI for, counted (SKEIN-1920): CI is optional, so this is
        // a quiet line, and each repository's page carries its reason.
        if let Some(line) = skein::ci::not_watched_line() {
            println!("{DIM}·{RESET} ci            {DIM}{line}{RESET}");
        }
    }

    // Which agent logins the fleet holds, per runtime: a dead one is a failure, a stale one or none
    // a warning (`health::fleet_login_health` says why each is what it is).
    {
        let check = skein::health::fleet_login_health(
            &skein::fleet::runtime_logins(),
            chrono::Utc::now().timestamp_millis(),
        );
        match check.level {
            skein::health::Level::Satisfied => {
                println!("{OK} logins        {DIM}{}{RESET}", check.detail)
            }
            skein::health::Level::Unsatisfied => println!("{BAD} logins        {}", check.detail),
            skein::health::Level::Unknown => println!("{WARN} logins        {}", check.detail),
        }
        check_way_out(&check);
    }

    // Which GitHub credential a box actually gets. Worth a line of its own because when this is
    // wrong there is no symptom until a push comes back 403 inside a box, minutes later — and the
    // reason it is wrong (an App ID GitHub rejects, a key for a different App, an App installed on
    // none of these repos) is known here, and otherwise reaches only a detached server's stderr.
    {
        let g = skein::health::health_report_gitgate();
        let mark = match g.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!(
            "{mark} {:<13} {}",
            skein::health::label("gitgate"),
            g.detail
        );
        // The way out, on its own line and indented under the fault it clears. A diagnostic that
        // names a problem and not its remedy has handed over the half nobody can act on.
        check_way_out(&g);
    }

    // How long that credential has left (SKEIN-928). Directly under the scope line, because the two
    // are the same credential asked two questions — what it can reach, and whether it will still
    // reach it next month — and because this is the one a person runs `skein doctor` to find out
    // when a push has just started failing for no reason they can see.
    //
    // A command rather than the report, for the reason every line in this function is: it costs a
    // request to GitHub per credential, and a person typing `doctor` is asking for it. The cockpit
    // gets the same check through `health_report`, where a gate stops the poll paying for it.
    {
        let t = skein::health::token_expiry_health();
        let mark = match t.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!(
            "{mark} {:<13} {}",
            skein::health::label("token_expiry"),
            t.detail
        );
        check_way_out(&t);
    }

    // Which boxes nothing bounds. Beside the fleet cgroups above and not folded into them, because
    // they answer different questions: those say what the sandbox as a whole is held to, this says
    // whether a given box is inside it. A box that never joined a cgroup is outside every number
    // printed above, and it is the box whose runaway build ends the sandbox.
    //
    // Free: the answer is in each box's placement record, which the board already reads, copied
    // there by the start from the `limits.state` the launcher leaves in the box's host state
    // directory (`fleet::ceiling_said`).
    {
        let uncapped = skein::health::uncapped_boxes();
        if uncapped.is_empty() {
            println!("{OK} box ceilings  {DIM}every running box is inside the fleet's{RESET}");
        } else {
            println!(
                "{BAD} box ceilings  {} running outside the fleet's ceiling: {}",
                match uncapped.len() {
                    1 => "one box is".to_string(),
                    n => format!("{n} boxes are"),
                },
                uncapped.join(", ")
            );
            way_out(
                "`skein restart <box>` puts it under the current plan",
                "a runaway build in any of these can use all the memory the boxes share and get \
                 processes in every other box killed, until each is restarted",
            );
        }
    }

    // Which boxes can signal skein and every other box (SKEIN-1901). Beside the ceilings because
    // it is the same question in another resource: whether one box can take the others down. The
    // answer is in each box's placement record, as the ceiling's is, because the launcher's own
    // sentence about it goes to a stderr a successful start drops (SKEIN-846). The workshop box is
    // outside the wall by design, and is named as that rather than as a fault. A box whose record
    // does not say is not known to be behind it, and is a warning rather than counted as behind it
    // (SKEIN-1915).
    {
        let s = skein::health::signals_health(&skein::health::unscoped_boxes());
        let mark = match s.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!("{mark} {:<13} {}", "signals", s.detail);
        check_way_out(&s);
    }

    // Which running boxes' last start stopped part-way, at provisioning or after (SKEIN-1923): up,
    // so nothing else here names them, but possibly without their kit or hooks. The board's own
    // condition, from its rows, so the two cannot disagree about which boxes these are.
    {
        let s = skein::health::starts_health(&skein::health::unfinished_starts());
        let mark = match s.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!("{mark} {:<13} {}", "starts", s.detail);
        check_way_out(&s);
    }

    // How full the fleet's filesystems are. Beside the ceilings above because it is the same
    // question about the other resource — except that nothing enforces this one: one filesystem
    // serves every box, so this is the only warning before a build dies half way through it.
    {
        let d = skein::health::disk_health();
        let mark = match d.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!("{mark} {:<13} {}", skein::health::label("disk"), d.detail);
        check_way_out(&d);
    }

    // Space boxes that are gone left behind (SKEIN-1242): their records, a resize's copies, and
    // Docker's volumes nothing uses. Beside the disk line because it is the same question asked of
    // what no box owns any more. Here and not in the health report, because the walk is of whole
    // records and the Docker question spawns a process — a person typing `doctor` is asking for
    // both, a polled report is not. Every offer is a command for the reader; nothing is removed.
    {
        let (line, offers) = skein::fleet::reclaimable_report(
            skein::fleet::departed_box_records(),
            skein::fleet::resize_backups(),
            skein::fleet::read_docker_volumes(),
        );
        let mark = match line.contains("not read") || !offers.is_empty() {
            true => WARN,
            false => OK,
        };
        println!("{mark} reclaimable   {DIM}{line}{RESET}");
        for offer in offers {
            for said in offer.lines() {
                println!("{DIM}              {said}{RESET}");
            }
        }
    }

    // Which boxes are running under an older isolation. Its own line because there is no other way
    // to learn it: `box-session.sh` in the sandbox is refreshed at every start, so the copy on disk
    // describes the NEXT box and says nothing about the ones already up — and a box keeps the mount
    // namespace it was born with for as long as it lives. Found by looking at a box that reported
    // itself ordinary while listing every other box in the fleet.
    {
        let uncovered = skein::health::uncovered_boxes();
        let c = skein::health::cover_health(&uncovered);
        let mark = match c.level {
            skein::health::Level::Satisfied => OK,
            skein::health::Level::Unsatisfied => BAD,
            skein::health::Level::Unknown => WARN,
        };
        println!("{mark} {:<13} {}", skein::health::label("cover"), c.detail);
        check_way_out(&c);
    }

    // skein-managed repos. No kit line: the fleet kit is the one kit now (SKEIN-1513), and
    // `create_line` below writes it through `ensure_fleet_kit` on every run and says so when it
    // cannot, so a line asking whether it exists would only repeat that (SKEIN-1929).
    let repos = skein::repos::load_repos();
    println!(
        "{} repos         {DIM}{} managed{RESET}",
        if repos.is_empty() { WARN } else { OK },
        repos.len()
    );
    let cfg = skein::config::load_config();
    // Before the settings line, because it invalidates everything on it. A config skein cannot
    // parse is thrown away whole, so every value below is a default it fell back to rather than
    // anything anyone chose — and a default is indistinguishable from a choice on sight.
    if let Some(why) = skein::config::config_error() {
        println!("{BAD} settings      unreadable — {why}");
        println!("{DIM}                {SETTINGS_UNREADABLE}{RESET}");
    }
    println!(
        "{DIM}·{RESET} settings      {DIM}{}{RESET}",
        // A file that is not there is not a fault: skein writes one the first time something is
        // saved, and every setting is at this build's default until then. Naming a path that does
        // not exist reads as "go and look at it", which sends someone after a file to explain
        // behaviour the file has no part in.
        match skein::config::config_path_if_written() {
            Some(path) => path,
            None => "no config.json yet — every setting is this build's default".into(),
        }
    );
    // What a box holds. First, because "what does a box hold" is the question every other GitHub
    // line here is a detail of — and because both credential paths are opt-in, so "none" is a
    // state a fresh fleet really sits in rather than a fault to hunt.
    //
    // Holds, not reaches: "boxes read public repos and cannot push" would be false — the sandbox
    // proxy answers a request carrying no credential as the account
    // (SKEIN-548, open; `gitgate`'s module note has the measurement).
    match skein::gitgate::box_credential() {
        // Its file and what to do are the GitHub scope line's, further down.
        _ if skein::gitgate::identities_unread().is_some() => {
            println!("{WARN} boxes push    not known — skein cannot read your GitHub identities");
        }
        skein::gitgate::BoxCredential::None => {
            println!(
                "{WARN} boxes push    nothing chosen — no GitHub credential is placed in a box"
            );
            println!("              {DIM}Add a GitHub App, or a write token ticked for each repo, to an identity under Settings → GitHub identities.{RESET}");
        }
        other => println!("{OK} boxes push    with {}", other.label()),
    }
    // The shared sandbox, checked against the sandbox itself rather than against config.
    //
    // Every one of these fails *quietly* if it is wrong: a box with no bwrap silently shares another
    // box's /tmp and $HOME, a box with no cgroup delegation runs with no ceiling, and a repo the
    // sandbox cannot see produces a box with no store, no hooks and no probe — all of which look
    // like a healthy box that simply never reports. So they are asked, not assumed.
    let fleet = cfg.fleet_sandbox.trim().to_string();
    if fleet.is_empty() {
        // **Unreachable, and kept for that reason.** `load_config` repairs a blank `fleet_sandbox`
        // to the default (SKEIN-484), so a fleet always has a name and `board::load_views` builds
        // the board from the placements unconditionally. If this ever prints, that repair has been
        // removed or bypassed and the board is showing an empty fleet as a fact — which is why the
        // line names the invariant rather than telling somebody to set a value they did not unset.
        println!(
            "\n{BAD} fleet         no sandbox named, which load_config is supposed to make \
             impossible — the board will show this fleet as empty"
        );
    } else {
        println!("\n{BOLD}fleet{RESET} {DIM}({fleet}){RESET}");
        // Two arms, because `fleet_exists` is a `bool` (SKEIN-787, SKEIN-777).
        //
        // `false` is `fleet_exists` asked about a name that is not the one the settings give NOW,
        // so the only way here is the name changing while this ran — `cfg` was read above. It used
        // to print `sbx`'s last failure, which this question never asks.
        if skein::fleet::fleet_exists(&fleet) {
            println!("{OK} sandbox       up");
        } else {
            println!(
                "{WARN} sandbox       {}",
                renamed_while_asking(&fleet, &skein::place::fleet_sandbox())
            );
        }
        // The exact `sbx create` line for THIS installation, printed whether or not the sandbox
        // exists — because the moment it is wanted is the moment there is no cockpit to ask.
        //
        // **Mounts are fixed at create**, and no verb adds one to a sandbox that already exists
        // (`sbx --help`). So a fleet made with a shorter line than this
        // cannot be repaired, and a repo whose store is outside `~/.skein` is invisible to every
        // box until the sandbox is destroyed and remade. That failure reads as a broken box rather than a missing mount, which is why the line is
        // printed rather than described (SKEIN-462).
        //
        // Rendered by `Act::Create::command`, the same function the warden prompt uses, so what is
        // printed here and what skein would ask a person to approve cannot drift apart.
        //
        // The SERVING mount set, not [`fleet_mounts`]: a fleet skein runs inside needs the volume
        // root itself, and `fleet_serve_mounts` is that set — the volume plus every repo that
        // lives outside it. Printing the other one would leave out `~/.skein` and reproduce the
        // exact bug this line exists to prevent.
        //
        // Always printed: `create_line` is a `String` (SKEIN-787), since its only fallible call,
        // `ensure_fleet_kit`, is said rather than propagated.
        //
        // Only where a create is what gives the machine its mounts: elsewhere what shows it a
        // directory is printed instead.
        if let Some(show) = way.show_dir {
            println!(
                "{DIM}·{RESET} mounts        a repo whose store is outside ~/.skein: {}",
                show("<dir>")
            );
        } else {
            println!(
                "{DIM}·{RESET} create line   {}",
                skein::fleet::create_line(&fleet)
            );
            println!(
                "{DIM}              {} fixes mounts at create, so a repo registered later \
                 from outside ~/.skein needs this line run again{RESET}",
                way.key
            );
        }

        // Where the machine's size can be changed, what it has is what matters, with the command
        // that changes it. In an sbx sandbox memory and CPUs are fixed at create, so there this is
        // the one setting a person cannot fix once they notice it — which makes "did anybody choose
        // this?" worth answering out loud rather than only at the next install. Omitted flags are not an error:
        // sbx takes half the host's memory and all of its cores, and says nothing.
        //
        // In-fleet only. `/proc/meminfo` and `nproc` are the SANDBOX's here, which is exactly the
        // comparison wanted; on a host they describe the wrong machine and the line would be a
        // confident lie.
        {
            let cpus = std::thread::available_parallelism()
                .map(|n| n.get().to_string())
                .unwrap_or_else(|_| "?".into());
            match skein::fleet::recorded_fleet_size() {
                _ if way.resize.is_some() => {
                    println!(
                        "{DIM}·{RESET} fleet size    {}",
                        size_can_change(
                            way,
                            &cpus,
                            &skein::fleet::resize_line("", "", "").unwrap_or_default()
                        )
                    );
                }
                Some((memory, stated_cpus)) => {
                    println!("{DIM}·{RESET} fleet size    {memory}, {stated_cpus} CPUs — stated at install");
                    if stated_cpus != cpus {
                        println!(
                            "{WARN}              {}",
                            cpus_changed(&fleet, &memory, &stated_cpus, &cpus)
                        );
                    }
                }
                None => {
                    println!(
                        "{WARN} fleet size    nobody stated this fleet's memory or CPUs; it has {cpus} CPUs"
                    );
                    println!(
                        "{DIM}              {} fixes both at create and has no resize, so changing them \
                         means rebuilding the {}{RESET}",
                        way.key, way.machine
                    );
                }
            }
        }

        let place = skein::place::sandbox_itself(&fleet);
        let probe = |script: &str| {
            place
                .exec(script, std::time::Duration::from_secs(20))
                .map(|o| o.trim().to_string())
                .unwrap_or_default()
        };
        for (tool, why) in [
            (
                "bwrap",
                "without it a box shares another box's /tmp and $HOME",
            ),
            (
                "tmux",
                "the session IS the box; it cannot start without one",
            ),
            ("git", "boxes clone their own checkout"),
        ] {
            if probe(&format!("command -v {tool} >/dev/null && echo yes")) == "yes" {
                println!("{OK} {tool:<13} in the sandbox");
            } else {
                println!("{BAD} {tool:<13} {}", missing_in_the_sandbox(tool, why));
            }
        }

        // **The Claude Code the boxes run** (SKEIN-1926): the depot entry `versions.json` rolls out,
        // which every box binds since SKEIN-1372 and gets no other way since SKEIN-1382. Read from
        // the record, the depot and each box's placement record, so it crosses into nothing; the
        // sandbox's own npm prefix holds a copy no box runs.
        {
            let placed = match skein::place::placed_boxes(&fleet) {
                Ok(placed) => placed,
                Err(why) => {
                    println!(
                        "{WARN} box agent     could not list the boxes ({why}), so which of them \
                         are still to move onto the rollout is not known"
                    );
                    Default::default()
                }
            };
            for unreadable in &placed.unreadable {
                println!(
                    "{WARN} box agent     {}'s placement record could not be read ({}), so which \
                     Claude Code it runs is not known here",
                    unreadable.name, unreadable.why
                );
            }
            let a = skein::health::box_agent(&placed.boxes);
            let mark = match a.level {
                skein::health::Level::Satisfied => OK,
                skein::health::Level::Unsatisfied => BAD,
                skein::health::Level::Unknown => WARN,
            };
            println!("{mark} box agent     {}", a.detail);
            check_way_out(&a);
        }
        // The ceiling is the whole reason one runaway box does not take the others down.
        // The cgroup root through its guard, which a test must pin (SKEIN-1840): this probe makes
        // a directory, and `doctor` is run by tests.
        let cgroups = skein::util::cgroup_root();
        // Where the boxes are is `fleet::boxes_tree`'s answer, and a rootless fleet that keeps them
        // in root's `skein` says why (SKEIN-2020).
        skein::fleet::boxes_kept_warning().inspect(|w| println!("{WARN} ceilings      {w}"));
        let delegating = skein::fleet::boxes_mkdir_probe() + " 2>/dev/null && echo yes";
        if probe(&delegating) == "yes" {
            println!(
                "{OK} ceilings      cgroup delegation works {DIM}(per box: {}){RESET}",
                skein::fleet::box_limits()
            );
        } else {
            println!("{BAD} ceilings      {NO_DELEGATION}");
        }
        // What actually bounds the sandbox, and read back from the kernel rather than reported from
        // config: a per-box cap can never bound their sum, and it does not reach inside the Docker
        // daemon they share, where a box's `docker build` really runs. A ceiling skein computed and
        // failed to write looks identical from the host until the sandbox stops answering.
        for (cgroup, what, capped_is_the_goal) in skein::fleet::CEILINGS {
            let live = probe(&format!(
                "cat {}/memory.max 2>/dev/null",
                skein::util::sh_quote(&skein::fleet::cgroup_path_in(&cgroups, cgroup))
            ));
            // The judgement is `fleet`'s, beside the code that WRITES these values, so the two cannot
            // disagree: `docker=max/max` is written on purpose and is no ✗.
            match skein::fleet::ceiling_reading(what, *capped_is_the_goal, &live) {
                skein::fleet::Ceiling::Good(said) => println!("{OK} {cgroup:<13} {said}"),
                skein::fleet::Ceiling::Bad(said) => println!("{BAD} {cgroup:<13} {said}"),
                skein::fleet::Ceiling::Absent(said) => {
                    println!("{DIM}·{RESET} {cgroup:<13} {said}")
                }
            }
        }

        // A mount that is missing produces a box with no store, which looks entirely healthy.
        //
        // Each mount of the set the sandbox is created from, judged against this namespace's
        // mountinfo (`fleet::mount_rows`, where why each judgement is made is said).
        let mountinfo = probe("awk '{print $5}' /proc/self/mountinfo 2>/dev/null");
        let rows = skein::fleet::mount_rows(&mountinfo, |path| {
            probe(&format!("test -d '{path}' && echo yes")) == "yes"
        });
        let rebuild = format!(
            "Run `skein save` to copy every box's work out, then `skein resize {}` for the destroy \
             and create lines to run on the host; it rebuilds nothing itself",
            match cfg.fleet_memory.trim() {
                "" => "26g",
                size => size,
            }
        );
        for (path, seen) in rows {
            let rebuild = match way.show_dir {
                Some(show) => show(&path),
                None => rebuild.clone(),
            };
            let (mark, note) = if seen == skein::fleet::MountSeen::Mounted {
                (OK, String::new())
            } else if seen == skein::fleet::MountSeen::Absent {
                (
                    BAD,
                    format!(
                        " — not visible in the sandbox; boxes for it would come up with no store. \
                         {rebuild}"
                    ),
                )
            } else if seen == skein::fleet::MountSeen::Hollow {
                (
                    BAD,
                    format!(
                        " — NOT MOUNTED, though directories under it are: this is the empty shell \
                         those binds created, and it is what the create line was short of. \
                         bootstrap.sh looks for exactly this mount and refuses to install when it \
                         finds none. {rebuild}"
                    ),
                )
            } else {
                (
                    WARN,
                    " — the directory is there, but nothing in this namespace is mounted at it. \
                     Run this at fleet scope rather than inside a box, where the sandbox's mounts \
                     are not the ones on show"
                        .to_string(),
                )
            };
            println!("{mark} mount         {DIM}{path}{RESET}{note}");
        }
    }

    // The sbx-dependent facts skein can't verify itself — surface them so they're not silent.
    let runtimes = skein::runtime::supported_runtimes()
        .iter()
        .map(|runtime| runtime.id)
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        "\n{DIM}host notes:{RESET}\n  {DIM}· runtimes: {runtimes}; each uses its native resume command and its own tmux session.\n  · jq and tmux are required managed-box dependencies; creation fails if either cannot be installed.\n  · a box reaches GitHub over HTTPS with its repository's identity's token, and none when the\n    repository has no identity. skein speaks only HTTPS to git hosts: it uses no key and no\n    ssh-agent, and sets none up for a box.{RESET}"
    );
    Ok(())
}

/// The way out under a doctor line, and what leaving it costs (SKEIN-452, SKEIN-1839): every
/// command skein proposes says what happens if the person does not run it. Both are arguments, so
/// a line cannot offer the first without saying the second.
fn way_out(fix: &str, if_declined: &str) {
    println!("{DIM}              → {fix}{RESET}");
    println!("{DIM}                if you don't: {if_declined}{RESET}");
}

/// [`way_out`] for a check from the health report, which carries both, and only when it is a
/// fault: a satisfied or unknown check proposes nothing.
fn check_way_out(check: &skein::health::HealthCheck) {
    if !check.fix.is_empty() {
        way_out(&check.fix, &check.if_declined);
    }
}

/// Is `prog` runnable on PATH? (NotFound = absent; any other outcome means it exists.)
/// `skein doctor`'s line for `git` or `curl` missing, with the step the health report's own `git`
/// line gives (SKEIN-752). The doctor is the poll: it asks again each time it runs.
fn not_on_path(prog: &str, why: &str) -> String {
    format!(
        "not on PATH — {why} unavailable. Install {prog}, or run skein from a shell whose PATH has \
         it"
    )
}

/// The informational mark: a fact `skein doctor` states that asks nothing of anybody.
const INFO: &str = "\x1b[2m·\x1b[0m";

/// Which mark one of `skein doctor`'s lines carries, where the line is built outside `cmd_doctor`.
#[derive(Debug, PartialEq)]
enum DoctorMark {
    Ok,
    Info,
}

/// `skein doctor`'s `github token` line, after its label: which credential the host's own,
/// repository-less calls run on. None is informational (owner, 2026-12-21): that token only feeds
/// reports, the token-expiry check the identities page shows, and boxes push with their identity's
/// App or tokens whether it exists or not.
fn host_token_line(source: skein::gitgate::GhToken) -> (DoctorMark, String) {
    use skein::gitgate::GhToken;
    let line = match source {
        GhToken::Environment => "$GH_TOKEN — nothing is read, nothing prompts",
        GhToken::WritePat => {
            "a repository token you stored says who you are; each repository below uses its own \
             token first"
        }
        GhToken::ReadToken => "the read-only token under Settings → GitHub identities",
        GhToken::GhCli => {
            "the host's `gh` login — asked once when skein starts, so a new login needs a restart"
        }
        GhToken::None => {
            return (
                DoctorMark::Info,
                format!(
                    "none on this host {DIM}— it only feeds reports (the token-expiry check the \
                     identities page shows); boxes push with their identity's App or tokens \
                     either way{RESET}"
                ),
            )
        }
    };
    (DoctorMark::Ok, format!("{DIM}{line}{RESET}"))
}

/// Under `skein doctor`'s unreadable-settings line. "Fix or move the file" is what a save already
/// says when it refuses to write over the same file (`config::update_config`), and moving it aside
/// is safe because skein writes no `config.json` until something is saved (SKEIN-752).
const SETTINGS_UNREADABLE: &str = "every setting below is a fallback default, not your choice; \
     skein has not overwritten the file. Fix what it names, or move the file aside to run on \
     defaults; `skein doctor` reads it again each time it runs";

/// The fleet's name changing between the doctor's read of the settings and its question about the
/// sandbox: the only way `fleet_exists` answers `None` here (SKEIN-752).
fn renamed_while_asking(asked: &str, now: &str) -> String {
    format!(
        "{asked} is not the name the settings give now ({now}): they changed while this ran, so \
         run `skein doctor` again to ask about the one they name"
    )
}

/// The doctor's size line where a host command changes the size: what the machine has, and that
/// command (`line`).
fn size_can_change(way: &skein::place::Way, cpus: &str, line: &str) -> String {
    format!(
        "the {} has {cpus} CPUs; `{line}` on the host changes its size",
        way.machine
    )
}

/// A sandbox whose CPU count is not the one `bootstrap.sh` checked and recorded at install
/// (SKEIN-752). The next update re-runs that gate with the recorded size and stops on this, so the
/// step is the gate's own refusal: state the size it has, or rebuild it at the one recorded. The
/// memory is the recorded one; if that is wrong too, the gate says so with its own number.
fn cpus_changed(fleet: &str, memory: &str, stated: &str, cpus: &str) -> String {
    format!(
        "this sandbox now reports {cpus} CPUs, so it is not the one that was approved ({stated}), \
         and the next update will stop on it. If {cpus} is what you want, state it on the host: \
         `sbx exec -i {fleet} env SKEIN_FLEET_MEMORY={memory} SKEIN_FLEET_CPUS={cpus} bash < \
         bootstrap.sh`. If not, `skein resize` prints the host lines that rebuild the sandbox"
    )
}

/// One of the three tools a box cannot start without, missing from the fleet sandbox (SKEIN-752).
/// The sandbox is Debian's `apt`, as `bootstrap.sh` and the launch's substrate both assume, and
/// `bwrap`'s package is `bubblewrap`. The README's `shell` image carries all three; a box start
/// installs `tmux` itself and refuses without `bwrap`.
fn missing_in_the_sandbox(tool: &str, why: &str) -> String {
    let package = match tool {
        "bwrap" => "bubblewrap",
        other => other,
    };
    format!(
        "missing in the sandbox — {why}. Installing the `{package}` \
         package in the fleet sandbox puts it there (`apt-get install -y {package}`, as root); \
         `skein doctor` asks again each time it runs"
    )
}

/// `skein doctor`'s line when the sandbox will not let skein make its cgroup (SKEIN-752). There is
/// no step skein can offer: `docs/architecture.md` calls this the sandbox's answer, which no
/// setting changes, so the line says that rather than inventing one.
const NO_DELEGATION: &str = "no cgroup delegation — boxes run UNCAPPED, so one runaway build can \
     kill every other box. No setting in skein changes this: it is the sandbox's answer, and \
     ceilings come back only in a sandbox where `sudo -n mkdir -p /sys/fs/cgroup/skein` succeeds, \
     which `skein doctor` tries each time it runs";

fn have(prog: &str) -> bool {
    !matches!(
        Command::new(prog).arg("--version").output(),
        Err(e) if e.kind() == ErrorKind::NotFound
    )
}

/// `skein announce` — one tick of [`skein::announce`], and say what it did.
///
/// The verb exists because the delivery has to be drivable from somewhere before it can be trusted
/// from anywhere. `doctor` next to it is the pull — a person asking how full the disk is — and this
/// is the push: it says nothing at all unless the fleet has *crossed* the threshold since skein
/// last spoke, so running it twice in a row is silent the second time, on purpose.
///
/// It is deliberately not folded into `doctor`. A diagnostic that also interrupts eleven agents is
/// a diagnostic people stop running, and the two answer different questions to different people.
///
/// **The cadence is not here.** `skein-server` runs [`skein::announce::watch_fleet_disk`] on its
/// registry (SKEIN-734), and that loop drives the delivery unattended, with no browser tab open.
///
/// The verb is kept for the case the loop cannot serve: a
/// fleet whose server is not running, which is exactly the fleet somebody is debugging. Both call
/// the same entry point, so neither can drift from the other's behaviour.
fn cmd_announce() -> Result<(), String> {
    use skein::announce::{Quiet, Step};
    let policy = skein::announce::Policy::default();
    let outcome = skein::announce::announce_fleet_disk(&policy)?;
    match outcome.step {
        // One note per box and each printed whole, because what each box is asked to free is its
        // own figure — printing the first and the list of names would show a number that is right
        // for one reader and wrong for the other.
        Step::Announce => {
            for note in &outcome.told {
                println!("{BOLD}told {}{RESET}", note.to);
                println!("{DIM}{}{RESET}", note.body);
            }
        }
        Step::Cleared => println!(
            "{DIM}the fleet is back under the line; nobody was interrupted to be told so, and the \
             next crossing will be announced again{RESET}"
        ),
        Step::Quiet(Quiet::RoomLeft) => println!("{DIM}there is room; nothing to say{RESET}"),
        Step::Quiet(Quiet::AlreadySaid) => {
            println!("{DIM}over the line, and already said — `skein doctor` has the figures{RESET}")
        }
        Step::Quiet(Quiet::NotMeasured) => println!(
            "{DIM}the fleet's disk could not be measured, so nothing is claimed about it{RESET}"
        ),
    }
    Ok(())
}

/// `skein stop <box>` — end the box, keep its work.
///
/// A verb rather than a cockpit-only button, because the place people are told to stop a box is
/// `skein doctor`, and doctor is what somebody runs when the cockpit is the thing that is not
/// answering. Three of doctor's own fix lines named `skein restart <box>` while neither verb
/// existed, so the only thing said to a person looking at a fault was a command that printed
/// `unknown command`.
/// `skein fleet-owner`: which fleet may run this volume's boxes, and the way past a fence.
fn cmd_fleet_owner(rest: &[String]) -> Result<(), String> {
    use skein::fence;
    let home = skein::config::skein_home();
    match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => println!("{}", fence::describe(&home)),
        ["check"] => {
            if let Err(why) = fence::ensure_owner(&home, true) {
                eprintln!("{why}");
                std::process::exit(fence::FENCED_EXIT);
            }
        }
        ["claim", from] => println!("{}", claimed(fence::claim(&home, from, false)?)?),
        ["claim", from, "--source-gone"] => {
            println!("{}", claimed(fence::claim(&home, from, true)?)?)
        }
        _ => return Err("usage: skein fleet-owner [claim <owner-id> [--source-gone]]".into()),
    }
    Ok(())
}

/// A claim's report, after the volume's recorded paths are pointed where this fleet sees it
/// (`volume::settle_here`). The claim stands either way: a path that could not be pointed is said,
/// with the command that points it.
fn claimed((report, offer): (String, Option<String>)) -> Result<String, String> {
    let mut said = match skein::volume::settle_here() {
        Ok(None) => report,
        Ok(Some(settled)) => format!("{report}\n{settled}"),
        Err(why) => format!(
            "{report}\nThe volume's recorded paths could not be pointed at this fleet ({why}). Run \
             `skein repoint` once that is fixed."
        ),
    };
    if let Some(offer) = offer {
        said.push_str(&format!("\n\n{offer}"));
    }
    Ok(said)
}

fn cmd_stop(name: &skein::util::Name) -> Result<(), String> {
    eprintln!("{DIM}skein:{RESET} stopping {name}…");
    match skein::fleet::server_for("stop")? {
        Some(server) => {
            server.call::<serde_json::Value>(
                "POST",
                &format!("/api/boxes/{}/stop", skein::fleet::path_segment(name)),
                // Who asked, for the box's row (SKEIN-2008).
                serde_json::json!({ "by": "command" }),
            )?;
        }
        None => skein::sandbox::stop_box(name, skein::reports::StopReason::Command)?,
    }
    eprintln!(
        "{DIM}skein:{RESET} {name} is stopped — its checkout, branch and conversation are untouched"
    );
    Ok(())
}

/// `skein restart <box>` — stop it and start it again.
///
/// **Stop, not "restart the agent".** Those are different acts and this is the bigger one: it ends
/// every process in the box, rebuilds its mount namespace from the launcher this skein installs,
/// and re-applies the ceilings. That is what makes it the answer to a box running under an older
/// cover, and it is why the fix lines say what it costs — whatever the agent was part-way through
/// does not survive. Restarting only the agent's session is a different thing and stays where it
/// is, on the cockpit's row.
///
/// The stop and the start are [`skein::sandbox::restart_box`], which the cockpit's Restart runs
/// too for a box that started under an older launcher (SKEIN-1326) — one path, so the button and
/// this command cannot come to mean different things. This adds only what a terminal has: the
/// flags, and the attach afterwards.
///
/// **Through the cockpit's server when one answers** (SKEIN-1932), its restart route, which takes
/// the server's one hold on the box's restart: a terminal's restart and a cockpit's press of the
/// same box cannot both stop it while the other is bringing it up, because the second is refused.
/// The route keeps a failed start's reason and step, as `restart_box` does here when there is no
/// server to ask. The attach is this terminal's, so it stays here, after the route has answered.
/// `--agent` names only what that attach runs, so it is checked before anything is asked.
fn cmd_restart(name: &skein::util::Name, opts: &[String]) -> Result<(), String> {
    let agent = flag(opts, "--agent").unwrap_or_else(|| skein::repos::agent_for_box(name));
    if !skein::runtime::valid_runtime(&agent) {
        return Err(skein::runtime::runtime_refusal(&agent));
    }
    let uncovered = opts.iter().any(|o| o == "--uncovered");
    let branch = flag(opts, "--branch");
    let restarted = match skein::fleet::server_for("restart")? {
        Some(server) => {
            let at = format!("/api/boxes/{}", skein::fleet::path_segment(name));
            if uncovered {
                server.call::<serde_json::Value>(
                    "POST",
                    &format!("{at}/settings"),
                    serde_json::json!({ "setting": "uncovered", "value": true }),
                )?;
            }
            eprintln!(
                "{DIM}skein:{RESET} restarting {name} through skein's server; the cockpit shows \
                 each step on its row…"
            );
            let body = match &branch {
                Some(branch) => serde_json::json!({ "branch": branch }),
                None => serde_json::json!({}),
            };
            let answer: serde_json::Value = server.call("POST", &format!("{at}/restart"), body)?;
            restarted_from(&answer)
        }
        None => {
            if uncovered {
                skein::fleet::allow_uncovered(name, true)?;
            }
            eprintln!("{DIM}skein:{RESET} starting {name} in the shared sandbox…");
            skein::sandbox::restart_box(
                name,
                branch.as_deref(),
                skein::reports::StopReason::Restart,
            )?
        }
    };
    say_up(name, &restarted.branch);
    // After the line that says the box is up, so the warning is the last thing read before the
    // attach: through the server it was never printed anywhere this terminal sees (SKEIN-1937).
    for warning in &restarted.warnings {
        eprintln!("{warning}");
    }
    if opts.iter().any(|o| o == "--attach") {
        return run_attach(&skein::sandbox::initial_attach_argv_as(name, &agent))
            .map_err(|why| up_but_not_attached(name, &why));
    }
    Ok(())
}

/// What the restart route's answer says was started: its branch, and the warnings the start
/// handed back for the person rather than printing to the server's log (SKEIN-1937).
fn restarted_from(answer: &serde_json::Value) -> skein::sandbox::Restarted {
    skein::sandbox::Restarted {
        branch: answer["branch"].as_str().unwrap_or_default().to_string(),
        warnings: answer["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w.as_str().map(str::to_string))
            .collect(),
    }
}

/// The line a box brought up ends on, naming the branch it is on.
fn say_up(name: &skein::util::Name, branch: &str) {
    if branch.is_empty() {
        eprintln!("{DIM}skein:{RESET} {name} is up on its repo's base branch");
    } else {
        eprintln!("{DIM}skein:{RESET} {name} is up on {branch}");
    }
}

/// The refusal for an attach that failed after the box came up, which is not a failed start
/// (SKEIN-1311): the box is up, and this says how to attach again.
fn up_but_not_attached(name: &skein::util::Name, why: &str) -> String {
    format!(
        "{name} is up, but this terminal could not attach to it: {why}. \
         `skein attach {name}` attaches again."
    )
}

/// Bring a box up inside the shared sandbox — the fleet's stand-in for `sbx create`.
///
/// A subcommand rather than a shell line in the launch command because starting a box is a sequence
/// of round-trips into the sandbox, each consuming the previous one's side effects: the anchor pid
/// does not exist until the session runs, and provisioning has to go through the placement that pid
/// produces. `skein attach` then behaves exactly as it always has.
fn cmd_start(name: &skein::util::Name, opts: &[String]) -> Result<(), String> {
    settle_start(name, start_the_box(name, opts))
}

/// Why `skein start` did not finish: the box never came up, or it came up and only the terminal
/// attach that `--attach` asks for afterwards failed.
#[derive(Debug)]
enum StartFailed {
    Start(String),
    Attach(String),
}

/// What a finished `skein start` leaves behind for the terminal that asks later.
///
/// The cockpit runs this in a PTY that closes when it returns, and the browser then reconnects
/// into a fresh terminal holding none of the output. So a start that failed keeps its reason where
/// that reconnect will read it — including the failures that happen before `start_box` is reached
/// at all, which is where "no registered repo for box X" lives.
///
/// **An attach that failed after the box came up is not a failed start** (SKEIN-1311). `start_box`
/// has already succeeded and dropped any earlier reason by then, and the box is up, placed and
/// listed; recording the attach's error as the start's would have the reconnect present a working
/// box as "its last start failed", which `fleet::start`'s own contract calls worse than no reason
/// at all. It still fails the command, saying the box is up and how to attach again.
fn settle_start(name: &skein::util::Name, out: Result<(), StartFailed>) -> Result<(), String> {
    match out {
        Ok(()) => Ok(()),
        Err(StartFailed::Start(why)) => {
            // Not a failed start: kept as one, it would put the deleted box back on the board.
            if why != skein::fleet::deleted_meanwhile(name) {
                skein::fleet::remember_start_failure(name, &why);
            }
            Err(why)
        }
        Err(StartFailed::Attach(why)) => Err(up_but_not_attached(name, &why)),
    }
}

fn start_the_box(name: &skein::util::Name, opts: &[String]) -> Result<(), StartFailed> {
    let agent = bring_up(name, opts).map_err(StartFailed::Start)?;
    // The attach names the box's placement, which does not exist until the box is up, so it is
    // resolved here, after the box is real.
    if opts.iter().any(|o| o == "--attach") {
        return run_attach(&skein::sandbox::initial_attach_argv_as(name, &agent))
            .map_err(StartFailed::Attach);
    }
    Ok(())
}

/// Everything `skein start` does before the attach: the box brought up, and the runtime it runs.
fn bring_up(name: &skein::util::Name, opts: &[String]) -> Result<String, String> {
    let branch = flag(opts, "--branch");
    // A box that cannot be started is refused before anything is written for it or waited for.
    // `bring_box_up` asks again once no other start has the box.
    skein::sandbox::start_target(name, branch.as_deref())?;
    let agent = flag(opts, "--agent").unwrap_or_else(|| skein::repos::agent_for_box(name));
    if !skein::runtime::valid_runtime(&agent) {
        return Err(skein::runtime::runtime_refusal(&agent));
    }
    eprintln!("{DIM}skein:{RESET} starting {name} in the shared sandbox…");
    // The box's own persistent shell, not its agent. `skein attach` starts the runtime — with the
    // full setup it does for every box — into this same tmux server, so the fleet path does not get
    // its own second way of launching an agent to keep in step with the first.
    // The deliberate act `fleet::refuse_if_uncovered` asks for. Written before the start rather
    // than passed into it, because it has to outlive this command: the same box is restarted by
    // `ensure_box_session` from inside the server, where there is no one to type a flag, and a
    // permission that lasted one launch would refuse every attach after it (SKEIN-846).
    if opts.iter().any(|o| o == "--uncovered") {
        skein::fleet::allow_uncovered(name, true)?;
    }
    let (branch, warnings) = skein::sandbox::bring_box_up(name, branch.as_deref())?;
    say_up(name, &branch);
    for warning in warnings {
        eprintln!("{warning}");
    }
    Ok(agent)
}

/// Run an already-built attach argv, reporting the one failure worth naming.
///
/// The program is `argv[0]` rather than a literal `sbx`, because in-fleet it is not `sbx` — skein is
/// already in the sandbox and the crossing is the `nsenter` alone. Spelling the program here would
/// be this function deciding a thing the placement already decided.
fn run_attach(argv: &[String]) -> Result<(), String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("nothing to run".into());
    };
    match Command::new(program).args(args).status() {
        Ok(s) if s.success() => Ok(()),
        // The status, not just "non-zero": what the child said went to this terminal, which the
        // cockpit's reconnect does not keep, so its exit code is the part of the reason left.
        Ok(s) => Err(format!(
            "{program} exited non-zero ({s}) — what it printed is above this line"
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(match program.as_str() {
            "sbx" => "sbx not found on PATH — attaching from the host needs the sbx CLI".into(),
            other => format!("{other} not found on PATH"),
        }),
        Err(e) => Err(format!(
            "running {program}: {e} — it did not start, so nothing reached the box"
        )),
    }
}

/// `skein cockpit-stop` — stop serving, and keep the door.
///
/// **A verb of its own**: starting the server is `bootstrap.sh`'s job (SKEIN-576), and stopping it
/// is not the installer's. Not a bare `stop`, which already means "stop a box" — a second top-level stop meaning something else
/// is the ambiguity, not the fix.
///
/// The rejected name is described rather than written, and that is not fastidiousness:
/// `tools/verb-check.py` fails the gates on a backticked `skein <verb>` the dispatch does not have,
/// wherever it appears, comments included: a reader who types what they see gets an error either
/// way.
///
/// The two lines it prints are the two things a person is about to get wrong. **The port is still
/// held** — [`skein::fleet::stop_serving`] leaves the doorway standing on purpose, so this is not
/// a way to free :7878 in the sandbox, and it is why stopping is safe to do casually. **Boxes keep
/// running** — the cockpit is how you watch a fleet, not what runs it, and somebody who stops the
/// server expecting their agents to stop with it has stopped watching instead.
fn cmd_cockpit_stop(sandbox: &str) -> Result<(), String> {
    let was = skein::fleet::stop_serving(sandbox)?;
    println!(
        "{}",
        match was.as_str() {
            "running" => format!("skein-server in {sandbox} has been stopped"),
            _ => format!("skein-server was not running in {sandbox} — nothing to stop"),
        }
    );
    println!(
        "{DIM}the doorway still holds the cockpit's port, so nothing else in the fleet can take \
         it. To start the cockpit again, run {} — the sandbox's next start does it too{RESET}",
        skein::fleet::start_door_path()
    );
    println!("{DIM}every box keeps running — this stops watching the fleet, not the fleet{RESET}");
    Ok(())
}

/// `skein save [<box>…]` — copy every box's work out of the sandbox and onto the host.
///
/// **The terminal half of one act with two front doors** (SKEIN-680). The cockpit has a button for
/// this; `skein resize` refuses in a terminal, and a button is no use to somebody reading that
/// refusal, so the offer it makes has to name something typeable. Both doors call
/// [`skein::fleet::save_boxes`] — there is no second implementation here, and the message that
/// offers it (`fleet::destroy_costs`, reached through `fleet_lifecycle_refusal`) names this verb,
/// which is why `tools/verb-check.py` would fail the gates if the two ever landed apart.
///
/// **Per box, and the failures are the point.** Every box gets its own line whether it made it out
/// or not, because a partial save is the case that matters: the box that failed is exactly the one
/// whose work is still only inside the sandbox. So a run with any failure exits non-zero *after*
/// printing the whole report — the boxes that did make it are still worth reading.
///
/// The restore line is printed beside each archive rather than described, and it is
/// `fleet::restore_script`'s own text: a copy on the host is half of "your work is safe" only if
/// something can put it back, and a paraphrase of the command would drift from the command.
fn cmd_save(names: &[String]) -> Result<(), String> {
    let sandbox = skein::place::fleet_sandbox();
    let saved = skein::fleet::save_boxes(names)?;
    for one in &saved {
        match one.error.is_empty() {
            true => {
                println!("{BOLD}{}{RESET}  {}", one.name, one.archive);
                println!(
                    "{DIM}  put it back, inside the fleet sandbox:{RESET} {}",
                    one.restore
                );
                if !one.warning.is_empty() {
                    println!("  {}", one.warning);
                }
            }
            // Not styled as a note. This line is the reason the report is per box.
            false => println!("{BOLD}{}{RESET}  NOT SAVED — {}", one.name, one.error),
        }
    }
    let failed: Vec<&str> = saved
        .iter()
        .filter(|one| !one.error.is_empty())
        .map(|one| one.name.as_str())
        .collect();
    if failed.is_empty() {
        eprintln!(
            "{DIM}skein:{RESET} {} box{} copied out of {sandbox} to the host — nothing was stopped \
             and nothing was destroyed",
            saved.len(),
            if saved.len() == 1 { "" } else { "es" },
        );
        return Ok(());
    }
    Err(save_failed(&failed, saved.len(), &sandbox))
}

/// `skein save`'s refusal when some boxes did not make it out (SKEIN-752). Each one's own reason is
/// its `NOT SAVED` line above, and `save_boxes` takes names, so the step is the same command for
/// just those boxes, once what their lines say is dealt with.
fn save_failed(failed: &[&str], total: usize, sandbox: &str) -> String {
    format!(
        "{} of {total} box{} could not be copied out ({}) — that work is still only inside \
         {sandbox}, and a destroy would take it. Each one's NOT SAVED line above says why; `skein \
         save {}` tries just those again",
        failed.len(),
        if total == 1 { "" } else { "es" },
        failed.join(", "),
        failed.join(" "),
    )
}

/// `skein resize <memory> [cpus]` — refuse, and say what rebuilding the sandbox would cost.
///
/// **Why it refuses**: a resize destroys the sandbox, and there is no host skein (SKEIN-576). The
/// only place a person running this can sit is *inside the sandbox being destroyed*, so the terminal that would
/// answer the confirmation dies at the destroy, along with the process that was going to run the
/// create. That is not a place from which to drive the riskiest path; it is the reason there is no
/// such place (SKEIN-679).
///
/// So it refuses, through [`skein::fleet::fleet_lifecycle_refusal`] — the cockpit's own refusal
/// rather than the same thing said again here. **Two surfaces, one wall, one message.** The person
/// typing this and the person reading the fleet page have hit the same limit and need the same four
/// things: what is refused, what a destroy costs in boxes, the save to take first, and the two
/// lines to run on the host. A second copy in the CLI's own voice is two messages that drift apart
/// the first time either is edited, and drift is the whole failure this item is about.
///
/// What is NOT done here is anything else. The numbers are not written to the settings: a command
/// that refused must not quietly change what the next create does, so they are said back instead
/// and the person edits the flags in the line they are given.
fn cmd_resize(memory: &str, cpus: &str, disk: &str) -> Result<(), String> {
    let way = skein::place::Way::here();
    let why = skein::fleet::fleet_lifecycle_refusal("resize", true);
    let asked = [("memory", memory), ("cpus", cpus), ("disk", disk)]
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(what, v)| format!("{what} {}", v.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(line) = skein::fleet::resize_line(memory, cpus, disk) {
        // Resized in place, so the size asked for can be the line itself.
        let disk = way
            .disk_apart
            .filter(|_| !disk.trim().is_empty())
            .map(|said| format!(" {said}"))
            .unwrap_or_default();
        return Err(format!(
            "{why}\n\nFor the size you asked for ({asked}), on the host: `{line}`.{disk}"
        ));
    }
    let note = format!(
        "\n\nThe size you asked for ({asked}) is not in that create line — it renders the size \
         this installation is configured for, and {} fixes all three at create. Edit the flags in \
         the line to the size you want.",
        way.key
    );
    Err(format!("{why}{note}"))
}

/// `skein login <runtime>` — authenticate once, in the sandbox HOME every box seeds from.
///
/// The credential then flows to every box: new ones seed from it at first start, and running ones
/// reconcile by recency at their next session start. The sandbox is not on the board (it is not a
/// box), so without this there is no way to reach the HOME that seeds all the others.
fn cmd_login(runtime: Option<&str>) -> Result<(), String> {
    let runtime = runtime.unwrap_or("claude");
    if !skein::runtime::valid_runtime(runtime) {
        return Err(skein::runtime::runtime_refusal(runtime));
    }
    if runtime == "claude" {
        eprintln!("{DIM}skein:{RESET} type {CYAN}/login{RESET} once it starts, then {CYAN}/exit{RESET} — `setup-token` returns a token to export and leaves no credential to seed boxes with");
    }
    skein::fleet::fleet_login(runtime)?;
    // The tail — hand the credential to running boxes — lives in `fleet::after_login` so the
    // server's login route runs the SAME tail.
    for line in skein::fleet::after_login(runtime) {
        eprintln!("{DIM}skein:{RESET} {line}");
    }
    Ok(())
}

fn cmd_attach(name: &skein::util::Name, opts: &[String]) -> Result<(), String> {
    // Reconnect to the box's existing agent session (same command the web cockpit uses).
    let agent = flag(opts, "--agent").unwrap_or_else(|| skein::repos::agent_for_box(name));
    if !skein::runtime::valid_runtime(&agent) {
        return Err(skein::runtime::runtime_refusal(&agent));
    }
    // A fleet box loses its tmux server whenever its sandbox cycles; the tree, the private HOME and
    // the cgroup survive. Restart the session before addressing its namespace, or the first thing
    // the user sees is `nsenter: cannot open /proc/<pid>/ns/user`.
    // Attaching is a start for a box whose sandbox has cycled, so it meets the same wall — and it
    // is the wall's likeliest meeting place, because this is the path a box whose repository was
    // unregistered since it came up comes back through.
    if opts.iter().any(|o| o == "--uncovered") {
        skein::fleet::allow_uncovered(name, true)?;
    }
    if skein::fleet::ensure_box_session(name)? == skein::fleet::Opened::Again {
        // Beside the attach, which is what the person is waiting for: GitHub can take seconds. What
        // goes wrong is the server's to say, at its next refresh; said here it would land in the
        // attached terminal.
        let name = name.clone();
        std::thread::spawn(move || skein::gitgate::refresh_tokens(&name));
    }
    let dir = skein::sbx::lookup_dir(name).unwrap_or_default();
    run_attach(&skein::sandbox::attach_argv_as(name, &dir, &agent))
        .map_err(|why| attach_failed(name, &why))
}

/// `skein attach`'s refusal when the attach itself fails, after `ensure_box_session` has already
/// brought the session up (SKEIN-752). The box is not changed by a failed attach, so the step is
/// the attach again, and `skein ls` is where a box that stopped in between shows it.
fn attach_failed(name: &str, why: &str) -> String {
    format!(
        "{why}. `skein attach {name}` attaches again, and `skein ls` shows whether {name} is still \
         running"
    )
}

/// The box a verb names, refused in `box_name_refusal`'s words unless `valid_name` takes it: where
/// a name typed on the command line becomes one the box's paths and socket accept (SKEIN-1841).
fn box_named(name: &str) -> Result<skein::util::Name, String> {
    skein::util::Name::checked(name)
}

#[cfg(test)]
mod tests {
    /// **An argument a verb does not take is refused, with what it does take** (SKEIN-2080).
    ///
    /// What would make it fail: `in_order` passing on a flag it does not know, so `skein start x
    /// --brnch fix` starts without the branch; a flag taken as another's value; or a flag it does
    /// know refused.
    #[test]
    fn an_argument_a_verb_does_not_take_is_refused_with_what_it_takes() {
        let asked = |line: &str| {
            let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            super::in_order(&words[0], &words[1..]).map(|args| args.join(" "))
        };
        for (line, named) in [
            ("start web-x --brnch fix", "does not take \"--brnch\""),
            ("start web-x --branch --attach", "--branch needs a value"),
            ("start web-x --branch", "--branch needs a value"),
            ("start web-x web-y", "does not take \"web-y\""),
            ("archive web --nwo", "does not take \"--nwo\""),
            ("stop web-x --now", "does not take \"--now\""),
            ("rm web --confrm web", "does not take \"--confrm\""),
            ("ls --all", "does not take \"--all\""),
            ("resize 26g --dsk 60g", "does not take \"--dsk\""),
        ] {
            let why = asked(line).expect_err(line);
            assert!(why.contains(named), "{line}: {why}");
            let takes = super::usage(line.split(' ').next().unwrap());
            assert!(
                why.contains("Nothing was done.") && why.ends_with(&takes),
                "{line} does not say what is taken: {why}"
            );
        }
        for (line, read) in [
            (
                "start web-x --branch fix --agent claude --attach --uncovered",
                "web-x --branch fix --agent claude --attach --uncovered",
            ),
            ("archive --now web", "web --now"),
            ("resize --disk 60g 26g 8", "26g 8 --disk 60g"),
            (
                "shared import web-x --include a --include b --apply",
                "import web-x --include a --include b --apply",
            ),
            ("add --local notes --anything", "--local notes --anything"),
            ("save web-x --odd", "web-x --odd"),
        ] {
            assert_eq!(asked(line).as_deref(), Ok(read), "{line}");
        }
    }

    /// **A verb that stops a repo's boxes names each one with work running, and the line that goes
    /// ahead; with none it asks nothing.**
    ///
    /// What would make it fail: an idle box named, what a box runs left out, or a refusal when
    /// nothing runs.
    #[test]
    fn a_verb_that_stops_boxes_names_the_ones_with_work_running() {
        let idle = ("web".to_string(), vec![]);
        let busy = ("api".to_string(), vec!["a turn".to_string()]);
        let go = "skein archive acme --now";
        assert_eq!(super::over_work(std::slice::from_ref(&idle), go), None);
        let said = super::over_work(&[idle, busy], go).unwrap();
        assert!(
            said.contains("\n  api: a turn\n") && !said.contains("web"),
            "{said}"
        );
        assert!(said.ends_with(go), "{said}");
    }

    /// One lock for every test in this binary that touches the environment: they are threads of
    /// one process. Poisoning is recovered from, so one failed test does not fail the rest.
    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// **`skein restart` through the server takes the start's warnings from the route's answer**
    /// (SKEIN-1937), so an uncapped box's warning reaches the terminal that asked and not only the
    /// server's log; an answer from a server older than the field has none.
    ///
    /// What would make it fail: the answer's `warnings` not read, or read under another name.
    #[test]
    fn a_restart_through_the_server_keeps_the_warnings_its_answer_carries() {
        let warning = "skein: thing-x is running WITHOUT a memory ceiling (no-limit-computed)";
        let read = super::restarted_from(&serde_json::json!({
            "branch": "feat/x", "warnings": [warning]
        }));
        assert_eq!(
            (read.branch.as_str(), read.warnings),
            ("feat/x", vec![warning.to_string()])
        );
        let older = super::restarted_from(&serde_json::json!({ "branch": "" }));
        assert!(older.warnings.is_empty(), "{:?}", older.warnings);
    }

    /// **Every wrapped line of `skein help` starts in the description column** (SKEIN-733), and a
    /// command's arguments that wrap start under its first argument.
    ///
    /// What would make it fail: a description line ending in a trailing `\` with its padding only in
    /// the source, which the literal eats, so the
    /// wrapped line prints two columns in.
    #[test]
    fn help_continuations_start_in_the_description_column() {
        let usage: Vec<&str> = skein::help::HELP
            .lines()
            .skip_while(|l| *l != "usage:")
            .skip(1)
            .take_while(|l| !l.is_empty())
            .collect();
        let first = usage[0];
        let column = first
            .find("show the fleet")
            .expect("the first entry is `skein [ls]`");
        let indent = |l: &str| l.len() - l.trim_start().len();
        let mut command = first;
        let mut checked = 0;
        for line in &usage {
            if line.starts_with("  skein ") {
                command = line;
                continue;
            }
            checked += 1;
            let wanted = match line.trim_start().starts_with('[') {
                // Under the first argument: past `  skein <verb> `.
                true => command.match_indices(' ').nth(3).map_or(0, |(i, _)| i + 1),
                false => column,
            };
            assert_eq!(
                indent(line),
                wanted,
                "wrapped line of {command:?}:\n{line:?}"
            );
        }
        assert!(
            checked >= 20,
            "only {checked} wrapped lines found: {usage:?}"
        );
    }

    /// **A running box is `active` in `skein ls`, as it is on the board** (SKEIN-1189).
    ///
    /// What would make it fail: `skein ls` printing the registry's own `live` again, or the mapping
    /// reaching past it and renaming a state the board shows under its own word.
    #[test]
    fn skein_ls_calls_a_running_box_active_as_the_board_does() {
        assert_eq!(super::shown_state("live"), "active");
        for kept in ["working", "waiting", "idle", "stale", "needs-input"] {
            assert_eq!(super::shown_state(kept), kept);
        }
    }

    /// **`skein add --agent` is refused, and says where the runtime is chosen now** (the owner,
    /// 2026-09-27: one fleet default plus a per-box pick). Refused before anything is cloned or
    /// written, so this touches no home.
    ///
    /// What would make it fail: the flag read and dropped, so the add goes ahead and the person
    /// believes their repo runs the runtime they named.
    #[test]
    fn add_refuses_a_runtime_for_the_repo_and_names_where_it_lives() {
        // Pinned, so a regression that lets the add go ahead writes into this directory and not
        // into whatever store the machine running the test has. Planting exactly that regression
        // once, unpinned, scaffolded a store in the owner's live `~/.skein`.
        let _env = env_lock();
        let home = std::env::temp_dir().join(format!("skein-test-cli-{}-add", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // Put back from `Drop`, so a failing assertion restores them as well as a passing one.
        // `testutil::EnvPins` does this for the library; `testutil` is `#[cfg(test)]` inside the
        // library and out of reach of this `[[bin]]`.
        struct PutBack(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for PutBack {
            fn drop(&mut self) {
                for (name, was) in self.0.drain(..) {
                    match was {
                        Some(v) => std::env::set_var(name, v),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let _put_back = PutBack(
            ["SKEIN_HOME", "SKEIN_FLEET_ROOT"]
                .map(|name| (name, std::env::var_os(name)))
                .into(),
        );
        std::env::set_var("SKEIN_HOME", &home);
        std::env::set_var("SKEIN_FLEET_ROOT", &home);
        let why = super::cmd_add(
            "https://example.com/thing.git",
            &["--agent".to_string(), "claude".to_string()],
        )
        .expect_err("a repo has no runtime of its own to set");
        assert!(
            why.contains("default agent") && why.contains("--agent <runtime>"),
            "{why}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A box that came up and only failed to attach is not recorded as a failed start**
    /// (SKEIN-1311). The record under `starts/` is what the cockpit's reconnect reads to tell a
    /// person "its last start failed"; an attach failure written there presented a working box that
    /// way, after `start_box` had already cleared the record for succeeding.
    ///
    /// What would make it fail: `settle_start` recording the attach arm too (the record appears),
    /// or no longer recording the start arm (the record is missing), or the attach error no
    /// longer saying the box is up and how to attach again.
    #[test]
    fn an_attach_that_fails_after_the_box_started_is_not_recorded_as_a_failed_start() {
        let _env = env_lock();
        let home =
            std::env::temp_dir().join(format!("skein-test-cli-{}-start", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        struct PutBack(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for PutBack {
            fn drop(&mut self) {
                for (name, was) in self.0.drain(..) {
                    match was {
                        Some(v) => std::env::set_var(name, v),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let _put_back = PutBack(
            ["SKEIN_HOME", "SKEIN_FLEET_ROOT"]
                .map(|name| (name, std::env::var_os(name)))
                .into(),
        );
        std::env::set_var("SKEIN_HOME", &home);
        std::env::set_var("SKEIN_FLEET_ROOT", &home);
        let record = skein::state::starts::failure(&home, "web-main");

        let said = super::settle_start(
            &skein::util::Name::new("web-main").unwrap(),
            Err(super::StartFailed::Attach(
                "env exited non-zero (exit status: 1)".into(),
            )),
        )
        .expect_err("a failed attach still fails the command");
        assert!(
            !record.exists(),
            "an attach failure was recorded as the start's: {:?}",
            std::fs::read_to_string(&record)
        );
        assert!(
            said.contains("web-main is up") && said.contains("skein attach web-main"),
            "{said}"
        );

        let said = super::settle_start(
            &skein::util::Name::new("web-main").unwrap(),
            Err(super::StartFailed::Start(
                "no branch for box web-main".into(),
            )),
        )
        .expect_err("a failed start fails the command");
        assert_eq!(said, "no branch for box web-main");
        assert_eq!(
            std::fs::read_to_string(&record).ok().as_deref(),
            Some("no branch for box web-main"),
            "a failed start must leave its reason for the reconnect to read"
        );

        // A start that waited out its box's delete is not one: recorded, it would put the box back
        // on the board (SKEIN-2065).
        std::fs::remove_file(&record).unwrap();
        let name = skein::util::Name::new("web-main").unwrap();
        let why = skein::fleet::deleted_meanwhile(&name);
        let said = super::settle_start(&name, Err(super::StartFailed::Start(why.clone())))
            .expect_err("a box that was not started fails the command");
        assert_eq!(said, why);
        assert!(!record.exists(), "a deleted box was kept as a failed start");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **`skein start` waits for whoever is starting or restarting its box, then looks again**
    /// (SKEIN-2063). The cockpit's create runs this command too. The repo is archived while it
    /// waits, so what it answers says when it looked.
    ///
    /// What would make it fail: `bring_up` starting the box without the hold (it ends, or goes into
    /// the sandbox, while the box is held).
    #[test]
    fn a_start_waits_for_the_box_to_be_let_go() {
        let _env = env_lock();
        let home = std::env::temp_dir().join(format!("skein-test-cli-{}-held", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        struct PutBack(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for PutBack {
            fn drop(&mut self) {
                for (name, was) in self.0.drain(..) {
                    match was {
                        Some(v) => std::env::set_var(name, v),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let _put_back = PutBack(
            ["SKEIN_HOME", "SKEIN_FLEET_ROOT", "SKEIN_WARDEN"]
                .map(|name| (name, std::env::var_os(name)))
                .into(),
        );
        std::env::set_var("SKEIN_HOME", &home);
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::env::set_var("SKEIN_WARDEN", "127.0.0.1:1");
        let repo = skein::repos::Repo {
            id: "thing".into(),
            source: home.join("no-such-remote").to_string_lossy().into(),
            store: home.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        };
        skein::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
        let crossed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = crossed.clone();
        let _stood_in = skein::place::seam::install(Box::new(move |argv: &[String]| {
            seen.lock().unwrap().push(argv.join(" "));
            None
        }));

        let held = skein::state::locks::take(&skein::state::locks::box_start(&home, "thing-x"))
            .expect("the hold");
        let start = std::thread::spawn(|| {
            super::bring_up(&skein::util::Name::new("thing-x").unwrap(), &[])
        });
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(
            !start.is_finished() && crossed.lock().unwrap().is_empty(),
            "the start went on while the box was held: {:?}",
            crossed.lock().unwrap()
        );
        skein::repos::save_repos(&[skein::repos::Repo {
            archived: true,
            ..repo
        }])
        .unwrap();
        drop(held);
        let why = start.join().unwrap().expect_err("an archived repo's box");
        assert!(why.contains("archived"), "{why}");
        assert!(crossed.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Each of `skein doctor`'s own fault lines says what to do next** (SKEIN-752), read whole.
    ///
    /// What would make each fail: its step dropped or reworded; `missing_in_the_sandbox` naming
    /// `bwrap` as the package, which apt does not have; `cpus_changed` putting the stated count
    /// where the one the sandbox has belongs, which would state the old size back.
    #[test]
    fn the_doctors_own_lines_each_say_what_to_do_next() {
        assert_eq!(
            super::not_on_path("curl", "asking GitHub (CI results, tokens, updates)"),
            "not on PATH — asking GitHub (CI results, tokens, updates) unavailable. Install curl, or run \
             skein from a shell whose PATH has it"
        );
    }

    /// Continues `the_doctors_own_lines_each_say_what_to_do_next` (SKEIN-752), split so each test
    /// holds at most two assertions and every one can be watched failing on its own.
    #[test]
    fn the_doctor_says_to_ask_again_or_to_state_the_size() {
        assert_eq!(
            super::renamed_while_asking("skein-fleet", "other-fleet"),
            "skein-fleet is not the name the settings give now (other-fleet): they changed while \
             this ran, so run `skein doctor` again to ask about the one they name"
        );
        assert_eq!(
            super::cpus_changed("skein-fleet", "26g", "7", "4"),
            "this sandbox now reports 4 CPUs, so it is not the one that was approved (7), and the \
             next update will stop on it. If 4 is what you want, state it on the host: `sbx exec \
             -i skein-fleet env SKEIN_FLEET_MEMORY=26g SKEIN_FLEET_CPUS=4 bash < bootstrap.sh`. \
             If not, `skein resize` prints the host lines that rebuild the sandbox"
        );
    }

    /// Continues `the_doctors_own_lines_each_say_what_to_do_next` (SKEIN-752), split so each test
    /// holds at most two assertions and every one can be watched failing on its own.
    #[test]
    fn a_tool_missing_in_the_sandbox_names_its_package() {
        assert_eq!(
            super::missing_in_the_sandbox("bwrap", "without it a box shares another box's /tmp"),
            "missing in the sandbox — without it a box shares another box's /tmp. Installing the \
             `bubblewrap` package in the fleet sandbox puts it there (`apt-get install -y \
             bubblewrap`, as root); `skein doctor` asks again each time it runs"
        );
        assert!(
            super::missing_in_the_sandbox("tmux", "x").contains("(`apt-get install -y tmux`, as"),
            "{}",
            super::missing_in_the_sandbox("tmux", "x")
        );
    }

    /// **A failed attach and a partial save each say what to do next** (SKEIN-752), read whole.
    ///
    /// What would make it fail: either step dropped; `save_failed` naming every box, rather than
    /// the ones that failed, in the command it gives.
    #[test]
    fn a_failed_attach_and_a_partial_save_each_say_what_to_do_next() {
        assert_eq!(
            super::attach_failed(
                "web-main",
                "nsenter exited non-zero (exit status: 1) — what it printed is above this line"
            ),
            "nsenter exited non-zero (exit status: 1) — what it printed is above this line. \
             `skein attach web-main` attaches again, and `skein ls` shows whether web-main is \
             still running"
        );
        assert_eq!(
            super::save_failed(&["web-main", "api-fix"], 5, "skein-fleet"),
            "2 of 5 boxes could not be copied out (web-main, api-fix) — that work is still only \
             inside skein-fleet, and a destroy would take it. Each one's NOT SAVED line above says \
             why; `skein save web-main api-fix` tries just those again"
        );
    }

    /// **`run_attach` says where the child's own words went, and when nothing ran** (SKEIN-752).
    ///
    /// What would make it fail: the exit arm losing "what it printed is above", or the spawn arm
    /// losing "nothing reached the box".
    #[test]
    fn a_failed_attach_says_where_its_words_are_or_that_nothing_ran() {
        let failed = super::run_attach(&["false".to_string()]).expect_err("false exits 1");
        assert_eq!(
            failed,
            "false exited non-zero (exit status: 1) — what it printed is above this line"
        );
        let dir = std::env::temp_dir();
        let unrunnable = super::run_attach(&[dir.to_string_lossy().into_owned()])
            .expect_err("a directory cannot be run");
        assert!(
            unrunnable.starts_with(&format!("running {}: ", dir.display()))
                && unrunnable.ends_with(" — it did not start, so nothing reached the box"),
            "{unrunnable}"
        );
    }
}
