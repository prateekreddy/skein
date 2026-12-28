//! What `skein help` prints.
//!
//! In the library rather than beside the CLI's dispatch so that what skein tells a person to run
//! can be checked against the verbs it lists: a fault's fix is built here, in `health`, and a test
//! there reads this to know which commands exist.

/// The help `skein help` prints, laid out in the source exactly as it prints. A description that
/// wraps carries its own padding to the description column: written with a trailing `\` instead,
/// the literal eats the newline AND the next line's leading whitespace, so the indent in the source
/// never printed (SKEIN-733). `help_continuations_start_in_the_description_column` holds it there.
pub const HELP: &str = "\
skein — see and steer your fleet of agent sandboxes

usage:
  skein [ls]            show the fleet (default)
  skein add <git-url> [--id <name>]
                        register a repo by its git URL (skein clones a mirror), under its own
                        name or the one given
  skein add --local <name> [--copy <git-url>]
                        add a repo that lives only on this machine, empty or copied once
  skein repos           list registered repos
  skein remove <id> --confirm <id>
                        remove a repo and delete its boxes (its mirror and store are
                        left on disk)
  skein archive <id> [--now]
                        stop a repo's boxes and keep everything; none starts until
                        skein unarchive <id>. Names the boxes with work running and stops
                        nothing, unless --now
  skein start <box>     bring a box up inside the shared sandbox (see fleet_sandbox)
  skein stop <box>      end every process in the box; its checkout and branch stay
  skein restart <box>   stop then start — rebuilds the box's isolation from this skein
  skein login <runtime> authenticate once in the shared sandbox; every box inherits it
  skein save [<box>…]   copy every box's work out of the sandbox onto the host, and say where
                        each one went (nothing is stopped or destroyed; name boxes for just those)
  skein resize <mem>    show what a rebuild at a new size costs and the host lines to run
                        (changes nothing; `skein save` first. --disk <size> for the 20G disk)
  skein attach <box>    reconnect; optional: --agent <runtime>
  skein cockpit-stop    stop the cockpit; its port stays held and every box keeps running
  skein shared import <box> [--include <name> ...] [--apply]
                        inspect/import durable files from a box's private home
  skein doctor          check registry, tools, and the shared sandbox if one is on
  skein usage --rereads [--dir <claude-projects>] [--t7-within <requests>] [--json]
                        what four token-saving techniques (T5-T8) would have saved, replayed
                        from transcripts on disk (calls no model; prints counts, never text)
  skein announce        tell the fleet if its disk has just crossed the line (nothing is
                        deleted; silent while the figure has not moved across it)
  skein migrate plan    report what moving this whole skein would involve (changes nothing)
  skein migrate send <file> [--leave-out-build-output] [--skip-unreadable] [--stop [--now]]
                        back up this whole skein to one new file (only reads the fleet);
                        for a move, --stop first stops its boxes once idle (--now: without
                        waiting) and holds their starts until the new fleet takes over
  skein migrate receive <file> --into <empty-dir>
                        restore a backup into an empty directory; rerun to resume
  skein migrate rollback <fleet-id> [--now]
                        on the fleet a move arrived at: stop its boxes once idle (--now: without
                        waiting), set aside the work done here since, as a backup on the volume,
                        and give the volume back to that fleet
  skein send-repo <repo-id> <file> [--with-caches] [--leave-out-build-output] [--skip-unreadable]
                  [--now] [--seal [--passphrase-fd <n>] | --for-machine <name>]
                        stop one repo for a move and pack it, with its boxes, rules and
                        memories, into one new file. Names the boxes with work running and
                        stops nothing, unless --now; --seal seals it with a passphrase;
                        --for-machine records the move as to that paired machine (the cockpit
                        streams the file there)
  skein receive-repo <file> [--passphrase-fd <n>]
                        import a packed repo into this skein, archived and checked; rerun to resume.
                        A sealed file asks for its passphrase
  skein repo-arrived <repo-id> <code>
                        on the machine a repo left: record that it arrived, with the code its
                        import ended with, and answer the code that starts it there
  skein unarchive <repo-id> --arrived <code>
                        start a repo moved here, with the code the machine it left answered
  skein bring-back <repo-id> [--confirm <repo-id>]
                        run the copy a move left here again (both machines may then work on it)
  skein delete-copy <repo-id> [--confirm <repo-id>]
                        list, then delete, the copy a move left here
  skein migrate seal <bundle> <sealed-file> [--passphrase-fd <n> | --passphrase-file <path>]
                        encrypt a finished backup under a passphrase (keeps the plain file)
  skein migrate unseal <sealed-file> <bundle> [--passphrase-fd <n> | --passphrase-file <path>]
                        decrypt a sealed backup to a new file for `migrate receive`
  skein fleet-owner [claim <owner-id> [--source-gone]]
                        show which fleet owns this volume, or take it from one that is gone;
                        a move's cutover needs the backup `send --stop` wrote, unless
                        --source-gone says that fleet will never run again
  skein repoint         after moving a volume by hand: point what it records at where it now is
  skein version
  skein help

the web cockpit lives in `skein-server` (run it, open http://127.0.0.1:7878).
";

/// Every verb [`HELP`] lists: the word after `skein ` on each of its usage lines, `[ls]` read as
/// `ls`.
#[cfg(test)]
pub(crate) fn verbs() -> std::collections::BTreeSet<&'static str> {
    HELP.lines()
        .filter_map(|line| line.strip_prefix("  skein "))
        .filter_map(|rest| rest.split_whitespace().next())
        .map(|word| word.trim_start_matches('[').trim_end_matches(']'))
        .collect()
}
