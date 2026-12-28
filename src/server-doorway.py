#!/usr/bin/env python3
"""Open the cockpit's socket, then run skein-server behind it — in that order, always.

This is the in-fleet start's half of the handover `src/doorway.rs` is skein-server's half of.
One network namespace plus a port mapping skein cannot withdraw (architecture §3) means a box
that binds the cockpit's port before skein does *becomes* the cockpit, and the browser hands it
the fleet token on the first request. The only thing that closes that race is a socket opened
before any box exists and never given up — so this process binds first, holds the listener for
as long as it lives, and every skein-server it starts inherits the same descriptor. A server
crash or upgrade restarts the *server*; the door stays open throughout.

The convention is systemd's socket-activation spelling, because it is the one every process
manager already knows and the one `doorway.rs` validates: the listener at descriptor 3,
LISTEN_FDS=1, LISTEN_PID naming the process the descriptor is for. Nothing systemd is required.

Bound on the wildcard address in an sbx sandbox, not loopback: the port is published to the host
with `sbx ports --publish`, and a published port reaches the sandbox's *address* — a loopback bind
there is a mapping that connects and then refuses, which is the bug the fleet agent already met.
In an Incus container (README, "Linux without virtualisation") it is bound on loopback: the
container's proxy device connects to its loopback, and the wildcard would put the cockpit on
`incusbr0`, where the host and every other container on the bridge could reach it.

## Surviving this process's own restart

The door being open across a *server* restart was never the hard half; the hard half is what
happens to the socket when the doorway itself has to go. Four things answer it, and each closes
a way the port becomes free with boxes already running:

  * **A reload is an exec, not a re-bind.** `SIGUSR1` stops the server and re-execs *this* script
    across the same descriptor, using the same convention it hands downwards — so the doorway is
    both halves of the protocol, and an upgrade against a live fleet replaces the binary
    with the listening socket never once closed. `exec` keeps the pid, so `LISTEN_PID` is still
    this process and the successor's own validation passes.
  * **The server dies with the doorway.** The child inherits the listener, so a doorway killed on
    its own would leave an orphan still holding the port — and the replacement doorway could then
    never bind, which is a wedge rather than a window. `PR_SET_PDEATHSIG` makes the server's death
    part of the doorway's.
  * **A bind that loses to the outgoing doorway waits for it.** `EADDRINUSE` in the first seconds
    of a restart is the predecessor still exiting, not a squatter; past that window it is treated
    as the squat and named as one.
  * **The supervisor restarts it at once.** The `while` loop around this script sleeps only when
    the doorway died in its first seconds — a crash-loop backs off, and a doorway that had been up
    is replaced in the time it takes python to start, because that gap is the port standing empty.

## The GitHub broker's listener

The doorway opens the GitHub broker's listener too (SKEIN-2002), on a loopback port of its own,
once, beside the cockpit's, and hands it to every server at descriptor 4 with
`SKEIN_GH_BROKER_FD=4` (`doorway.rs::gh_broker_listener`). Every box set to go through the broker
is started with that port in its `HTTPS_PROXY`, so the reasons above hold for it twice over: a server
that crashes or is updated leaves it open, and a box's connection waits in its queue for the next
server rather than being refused; and a box that bound it while it stood empty would be handed every
other box's broker key. A reload carries it across the exec as it carries the cockpit's.

## The fallback

An install keeps each build in a directory of its own, with `current` and `previous` links beside
the binaries (bootstrap.sh, "the release"); the server path this is given is a link through
`current`. A build that has never answered gets one chance: started, and asked `/api/health` until
it gives any HTTP answer at all — a 401 is an answer, since it proves the server is accepting —
except one that says it is still starting (`STARTING`). That one is waited for as long as it gets
on: a server answers from the first of its repairs on, and on a busy machine they take minutes. Its
answer says when one of them has taken too long (`slow`, src/bin/skein-server/starting.rs), and one
that is not past that repair `STEP_SECONDS` later does not work. Neither does one that exits, or
that says nothing for `ANSWER_SECONDS`. Then the doorway swaps the two links and starts `previous`
instead, and writes what happened to `release-state` beside them, where the install's closing check
and the cockpit read it. `previous` is waited for by the same rule, except that one that has
answered before may say nothing for `STEP_SECONDS`: a build from before a server said that it is
starting says nothing until it has. If it does not answer either, or there is
none, the links are put back as the install left them and the doorway itself answers every request:
that skein is stopped, and to its owner alone both errors and the command that makes it try again
(`stopped_answer`). It tries both again by itself every `TRY_AGAIN_SECONDS`, and a reload does so at
once; when a build then answers, the `stopped` record goes too. What is written is the event
alone, which build failed and why: which build serves is the `current` link.

A build that has answered once is marked so (`answered` in its directory), and the fallback is not
for it: going back from a build that worked is the owner's to choose. An install with no `current`
link — a fleet from before releases, or a test that writes a server straight to the path — has
nothing to fall back to.

## A server that keeps crashing

A server that exits is started again, two seconds later and with nothing said to anybody. One that
exits `CRASHES` times within `CRASH_WINDOW_SECONDS` is not mended by that (`Crashes`): the doorway
says so with the same answers as above, and starts it again every `TRY_AGAIN_SECONDS`. The answers
stop while it does, since the server accepts on the same socket. So a cause that passes ends the
page by itself, and a reload ends it at once.

The build before may not have the fault, so the owner's page offers it (`other_build`), with the
button Settings has. The press is Settings' request too: `skein` holds it to the fleet's token and
moves the links (`roll_for_owner`, src/bin/skein.rs), and the doorway then reloads as for any other roll.

## A server that has stopped answering

A server can hang with its process alive, and then nothing ends it and a browser waits for ever. So
the wait for the server's end also asks it something (`watch`), and one that is hung is ended, which
is then a crash like any other: started again, and said to its owner when it keeps happening. A
healthy server that is ended is worse than a hung one found late, so all of this is needed:

  * **It had answered since this start**, and not that it is starting. A start has no limit here.
  * **The question needs nothing but the server's own loop**: a line that is no HTTP, which is refused
    before any route, token or file is looked at (`QUESTION`). A connection the server closes is an
    answer too. So the number of boxes and a slow disk do not make it late.
  * **`SILENT_ANSWERS` questions in a row, `ASK_SECONDS` each, with not one byte**: five minutes.
  * **It was doing nothing all that time.** While it is silent its threads are looked at (`threads`).
    One that runs or waits for a processor is a server that is busy, or a machine that is; one that
    waits for a disk, or for a folder of the computer skein runs on, would wait there again after a
    restart; one that is stopped is in somebody's debugger. Seen in half of the looks at one question,
    any of these starts the count again.
  * **No update is under way** (`updating`), and **this process ran on time**: a question that took half
    as long again as it may was asked on a machine that slept, or that gives nobody a turn.

What its threads stood in goes to the log before it is ended, since the next server has none of it.

## The stamp

After acquiring the socket — bound or inherited — the doorway writes `<pid> <port>` to the stamp
path it was given. It is how skein tells "the doorway holds the port" from "*something* answers on
the port", and those are different facts: a squatter answers too, and publishing the cockpit's
mapping to one is how the browser is handed to it. Read the way `places/` records are read — the
pid must be alive *and* be this doorway — because a pid on its own is a number that gets reused.

Arguments: <port> <path-to-skein-server> <path-to-stamp>. Run by the tmux session
`fleet::start_server` makes; started at fleet *create* by `fleet::ensure_fleet_door`, before the
first box exists, which is the moment that actually closes the race.
"""

import errno
import os
import signal
import socket
import sys
import time

FIRST = 3  # doorway.rs::FIRST — descriptor 0..2 are the process's own streams

# doorway.rs::GH_BROKER_AT and GH_BROKER_FD: where the GitHub broker's listener is handed, and the
# variable that says it was. See "The GitHub broker's listener" above.
GH_BROKER_AT = 4
GH_BROKER_FD = "SKEIN_GH_BROKER_FD"

# The broker's listener once `main` has it, or None when the fleet runs no broker.
BROKER = None

# How long `EADDRINUSE` is read as "the doorway being replaced has not finished exiting" rather
# than as a squat. Generous against a slow sandbox and still far shorter than the window a
# `sleep` in the supervisor would open, because nothing here is *waiting* on it in the good case.
BIND_RETRY_SECONDS = 10.0

# **What "keeps crashing" is: this many exits within this many seconds.** One exit is an accident, and
# the next can be what that one left behind; a third says that starting it again does not mend it. The
# window holds three starts of a minute and a half each, and
# three tries at the pace below, so a server that fails its next try is said again after that one exit.
CRASHES = 3
CRASH_WINDOW_SECONDS = float(os.environ.get("SKEIN_DOORWAY_CRASH_WINDOW_SECONDS") or 300)

# How long the page is up between two tries, of a server that keeps crashing and of builds that do not
# answer.
TRY_AGAIN_SECONDS = float(os.environ.get("SKEIN_DOORWAY_TRY_AGAIN_SECONDS") or 60)

# How many callers the stopped page waits on at once for the rest of their request, and for how many
# seconds each. A browser opens about six; past the limit the one that has waited longest is closed.
CALLERS = 32
CALLER_SECONDS = 2

# The header on every answer of a server that is still starting (src/bin/skein-server/starting.rs).
STARTING = "X-Skein-Starting"

# "A server that has stopped answering" above: how long each question waits, how many in a row must
# have no answer, and how often a server that answers is asked. The seam is for tests.
ASK_SECONDS = float(os.environ.get("SKEIN_DOORWAY_ASK_SECONDS") or 30)
SILENT_ANSWERS = 10

# What is asked until the server has started, for what the answer says of that, and from then on.
FIRST_QUESTION = b"HEAD / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
QUESTION = b"?\r\n\r\n"

# An update's log is written to as it goes, and one that has said nothing for this long is over,
# whatever became of its end (`updating`).
UPDATE_QUIET_SECONDS = 30 * 60

# doorway.rs::KNOWS_STARTING: said to every server started here, which answers while it starts only
# to a doorway that reads `STARTING`.
KNOWS_STARTING = "SKEIN_DOORWAY_KNOWS_STARTING"

# "The fallback" above: how long a build that has never answered may say nothing at all, and how long
# a start may stay at a step it says has taken too long. The second is far more than a step takes on a
# slow machine: ending a server that would have been ready costs the whole start again. The install's
# own wait (bootstrap.sh `answer_wait`) goes on for as long as either, so it is the doorway that
# decides. The variables are seams for tests.
ANSWER_SECONDS = float(os.environ.get("SKEIN_DOORWAY_ANSWER_SECONDS") or 45)
STEP_SECONDS = float(os.environ.get("SKEIN_DOORWAY_STEP_SECONDS") or 600)

PR_SET_PDEATHSIG = 1  # linux/prctl.h; the sandbox is Linux whichever host made it


def refuse(port: int, why: OSError) -> None:
    """The named failure, because it is the exact race this file exists to close."""
    sys.stderr.write(
        f"server-doorway: cannot bind :{port} ({why}) — something inside the sandbox holds "
        f"the cockpit's port. If that is a previous doorway, stop it first; if it is not, "
        f"a box has taken the port, which is architecture §3's squat.\n"
    )
    sys.exit(1)


def handed_over(port: int):
    """The listener a predecessor doorway passed across `exec`, or None if nobody passed one.

    The same three questions `doorway.rs::descriptor` asks, for the same reason: the variables
    survive `exec`, so acting on somebody else's would be taking over their socket. A descriptor
    that is not the cockpit's port is a handover mistake and is refused rather than served on —
    the whole point of inheriting is that the port never changed.
    """
    if os.environ.get("LISTEN_FDS") != "1":
        return None
    owner = os.environ.get("LISTEN_PID")
    if owner and owner != str(os.getpid()):
        return None
    try:
        door = socket.socket(fileno=FIRST)
        bound = door.getsockname()[1]
    except OSError as e:
        sys.stderr.write(f"server-doorway: LISTEN_FDS=1 but descriptor {FIRST} is not a socket ({e})\n")
        return None
    if bound != port:
        sys.stderr.write(
            f"server-doorway: the descriptor handed over is bound to :{bound}, not the cockpit's "
            f":{port} — serving on it would move the cockpit and leave :{port} free\n"
        )
        sys.exit(1)
    return door


def bind_address() -> str:
    """Loopback in an LXC (Incus) container, the wildcard everywhere else. See the module note.

    Read from what LXC shows the container itself, as bootstrap.sh and `place::Way::is` read it:
    systemd's `run/systemd/container` says `lxc`, or LXC's own `dev/.lxc` exists.
    `$SKEIN_LXC_PROBE_ROOT` is the test seam, as in bootstrap.sh.
    """
    root = os.environ.get("SKEIN_LXC_PROBE_ROOT", "") or "/"
    return "127.0.0.1" if in_lxc(root) else "0.0.0.0"


def in_lxc(root: str) -> bool:
    try:
        with open(os.path.join(root, "run/systemd/container")) as f:
            if f.read().strip() == "lxc":
                return True
    except OSError:
        pass
    return os.path.isdir(os.path.join(root, "dev/.lxc"))


def acquire(port: int) -> socket.socket:
    """The listening socket: taken from a predecessor if there is one, bound if there is not."""
    door = handed_over(port)
    if door is not None:
        # Already listening — `listen` again would only reset the backlog, and the queue that
        # accumulated during the exec is exactly what must not be thrown away.
        return door
    door = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    door.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    deadline = time.monotonic() + BIND_RETRY_SECONDS
    address = bind_address()
    while True:
        try:
            door.bind((address, port))
            break
        except OSError as e:
            if e.errno == errno.EADDRINUSE and time.monotonic() < deadline:
                time.sleep(0.02)
                continue
            refuse(port, e)
    door.listen(128)
    return door


def broker_listener():
    """The GitHub broker's listener: a predecessor's, across a reload, else a new one on loopback.

    A handed-over one is taken only with `LISTEN_PID` naming this process, as `handed_over` takes
    the cockpit's, and only if it is a loopback socket.
    """
    if os.environ.get(GH_BROKER_FD) == str(GH_BROKER_AT) and os.environ.get("LISTEN_PID") == str(
        os.getpid()
    ):
        try:
            held = socket.socket(fileno=GH_BROKER_AT)
            if held.getsockname()[0] == "127.0.0.1":
                return held
            held.detach()
        except OSError as e:
            sys.stderr.write(f"server-doorway: descriptor {GH_BROKER_AT} is not the broker's ({e})\n")
    broker = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    broker.bind(("127.0.0.1", 0))
    broker.listen(128)
    return broker


def stamp(path: str, port: int) -> None:
    """Record that *this* process holds the port, once it does. See "The stamp" above."""
    try:
        with open(path, "w") as f:
            f.write(f"{os.getpid()} {port}\n")
    except OSError as e:
        # Not fatal: the door is open, which is the property that matters. What is lost is
        # skein's ability to *prove* it is the doorway answering, so it is said out loud.
        sys.stderr.write(f"server-doorway: cannot write the stamp {path} ({e})\n")


def pass_down(door: socket.socket) -> None:
    """Put the listener at descriptor 3, and the broker's (if any) at 4, inheritable, ready for the
    exec that follows.

    Each is copied above both numbers first, so putting one in place never closes the other: the
    broker's may sit at 3 when the cockpit's does not. `fcntl` is imported here, after the sockets
    exist, for the reason `die_with_parent` gives about `ctypes`.
    """
    import fcntl

    wanted = [(door, FIRST)] + ([(BROKER, GH_BROKER_AT)] if BROKER is not None else [])
    copies = [(fcntl.fcntl(s.fileno(), fcntl.F_DUPFD_CLOEXEC, 10), at) for s, at in wanted]
    for copy, at in copies:
        os.dup2(copy, at)  # dup2 makes the copy inheritable
    for copy, _ in copies:
        os.close(copy)


def hand_down(env: dict) -> None:
    """Say in `env` whether the broker's listener is at descriptor 4."""
    if BROKER is not None:
        env[GH_BROKER_FD] = str(GH_BROKER_AT)
    else:
        env.pop(GH_BROKER_FD, None)


def die_with_parent(parent: int) -> None:
    """Ask the kernel to kill this child when the doorway dies.

    Without it a doorway killed on its own leaves the server behind, still holding the inherited
    listener — so the port is not free (which is fine) and the replacement doorway can never bind
    it (which is not). Best-effort: on a libc without `prctl` the loss is that wedge, not the
    door, so it is not worth refusing to start a server over.

    Imported here rather than at the top of the file, and it is not a style choice: loading a
    shared library opens a descriptor, and doing that before the socket exists is how the listener
    ends up at 4 instead of 3 in the doorway that owns it. In the child it is harmless — this runs
    after the fork and the exec is a line away.
    """
    try:
        import ctypes

        ctypes.CDLL(None, use_errno=True).prctl(PR_SET_PDEATHSIG, signal.SIGTERM, 0, 0, 0)
    except Exception:
        return
    # The signal is delivered on the parent's death, so a parent that died between the fork and
    # the line above delivered nothing and this child would outlive it anyway.
    if os.getppid() != parent:
        os._exit(0)


def reexec(door: socket.socket, stamp_path: str) -> None:
    """Replace this image with the doorway on disk, across the same listening socket.

    This is the whole answer to "the doorway survives its own restart": there is no re-bind, so
    there is no window. The script at `sys.argv[0]` is whatever the last install renamed into
    place, which is why a reload picks up a new doorway as well as a new server.
    """
    pass_down(door)
    env = dict(os.environ)
    env["LISTEN_FDS"] = "1"
    hand_down(env)
    # exec replaces the image, not the pid, so this is still the process the descriptor is for.
    env["LISTEN_PID"] = str(os.getpid())
    python = sys.executable or "python3"
    # The doorway's own path rides as an argument, absolute, because that is how skein knows this
    # process: src/door.sh's `skein_stamped_door` and `skein_supervised_door` take a pid as the
    # doorway only when one of its arguments IS this path. argv[0] is the interpreter's basename, as
    # the supervisor started it, so a process list reads the same before and after a reload.
    argv = [os.path.basename(python), os.path.abspath(sys.argv[0])] + sys.argv[1:]
    try:
        os.execve(python, argv, env)
    except OSError as e:
        # The door is still open in this process, so carrying on serving the old image is
        # strictly better than exiting and freeing the port to say so.
        sys.stderr.write(f"server-doorway: cannot re-exec {argv[1]}: {e}; keeping the old image\n")
        stamp(stamp_path, int(sys.argv[1]))


def spawn(door: socket.socket, server: str) -> int:
    """Fork and exec skein-server behind the open door. Returns the child's pid."""
    parent = os.getpid()
    pid = os.fork()
    if pid != 0:
        return pid
    die_with_parent(parent)
    pass_down(door)
    env = dict(os.environ)
    env["LISTEN_FDS"] = "1"
    hand_down(env)
    # exec replaces the image, not the pid, so this child's pid is the server's.
    env["LISTEN_PID"] = str(os.getpid())
    # Binding here would be the race run by the process meant to close it: doorway.rs
    # turns a start that lost its descriptor into a refusal instead of a bind.
    env["SKEIN_LISTEN_INHERITED_ONLY"] = "1"
    env[KNOWS_STARTING] = "1"
    try:
        os.execve(server, [server], env)
    except OSError as e:
        sys.stderr.write(f"server-doorway: cannot exec {server}: {e}\n")
    os._exit(127)


def releases_of(server: str):
    """The `.skein` directory when `server` is run through a `current` link, else None."""
    skein_dir = os.path.dirname(os.path.abspath(server))
    current = os.path.join(skein_dir, "current")
    if not os.path.islink(current):
        return None
    if not os.path.realpath(server).startswith(os.path.realpath(current) + os.sep):
        return None
    return skein_dir


def release(skein_dir: str, link: str):
    """(name, build, answered) of the release `link` names, or None when there is none."""
    path = os.path.join(skein_dir, link)
    if not os.path.islink(path) or not os.path.isdir(path):
        return None
    real = os.path.realpath(path)
    try:
        with open(os.path.join(real, "build")) as f:
            build = f.read().strip()
    except OSError:
        build = ""
    return os.path.basename(real), build or os.path.basename(real), os.path.exists(os.path.join(real, "answered"))


# The release bootstrap.sh makes of an install from before releases were kept. Its build has no
# revision, so a sentence that names the build before in a slot names this one in words instead.
BEFORE_RELEASES = "before-releases"


def the_build_before(old) -> str:
    """How a log line names the build `previous` holds: its revision, or what it is when it has none."""
    if old[0] == BEFORE_RELEASES:
        return "the build that was installed before it"
    return f"the previous build, {old[1]},"


def relink(skein_dir: str, link: str, target: str) -> None:
    """Point `link` at `target` in one rename, the way bootstrap.sh's `relink` does."""
    path = os.path.join(skein_dir, link)
    staged = path + ".new"
    try:
        os.unlink(staged)
    except FileNotFoundError:
        pass
    os.symlink(target, staged)
    os.replace(staged, path)


def swap(skein_dir: str) -> None:
    """`current` and `previous` change places."""
    current = os.readlink(os.path.join(skein_dir, "current"))
    previous = os.readlink(os.path.join(skein_dir, "previous"))
    relink(skein_dir, "previous", current)
    relink(skein_dir, "current", previous)


def mark_answered(skein_dir: str) -> None:
    try:
        open(os.path.join(os.path.realpath(os.path.join(skein_dir, "current")), "answered"), "w").close()
    except OSError:
        pass


def record(skein_dir: str, fields: dict) -> None:
    """Write `release-state`: one `key=value` per line, so shell and Rust read it without a parser."""
    path = os.path.join(skein_dir, "release-state")
    lines = "".join(f"{k}={' '.join(str(v).split())}\n" for k, v in fields.items())
    try:
        with open(path + ".new", "w") as f:
            f.write(lines)
        os.replace(path + ".new", path)
    except OSError as e:
        sys.stderr.write(f"server-doorway: cannot write {path} ({e})\n")


def clear_stopped(skein_dir: str) -> None:
    """Remove a `stopped` record once a build answers: it said nothing serves, and now one does.

    The retry `stopped` names (a reload, `start-door.sh`) starts the new build again, and when it
    answers nothing else would remove the record before the next install (SKEIN-1516). A record of
    any other state is about a build that serves, and stays."""
    path = os.path.join(skein_dir, "release-state")
    try:
        with open(path) as f:
            stopped = "state=stopped" in f.read().splitlines()
    except OSError:
        return
    if stopped:
        try:
            os.unlink(path)
        except OSError as e:
            sys.stderr.write(f"server-doorway: cannot remove {path} ({e})\n")


def ended(status: int) -> str:
    if os.WIFEXITED(status):
        return f"it exited with status {os.WEXITSTATUS(status)}"
    if os.WIFSIGNALED(status):
        return f"it was ended by signal {os.WTERMSIG(status)}"
    return f"it stopped (wait status {status})"


class Crashes:
    """The server's last exits that no reload asked for, and whether it keeps crashing. A reload
    starts the count again, as it replaces this process.

    The time a server said nothing before it was ended is left out of when: three that each hang soon
    after they start are as far apart as the time each worked."""

    def __init__(self) -> None:
        self.exits = []  # (when, why), the last `CRASHES` of them
        self.silent = 0.0

    def add(self, why: str, silent: float) -> None:
        self.silent += silent
        self.exits = (self.exits + [(time.monotonic() - self.silent, why)])[-CRASHES:]

    def keep_on(self) -> bool:
        return len(self.exits) == CRASHES and (
            self.exits[-1][0] - self.exits[0][0] <= CRASH_WINDOW_SECONDS
        )


def stop_child(pid: int) -> None:
    """SIGTERM, a few seconds, then SIGKILL — and reaped, so it is not left a zombie."""
    try:
        os.kill(pid, signal.SIGTERM)
    except OSError:
        return
    for _ in range(30):
        try:
            done, _ = os.waitpid(pid, os.WNOHANG)
        except ChildProcessError:
            return
        if done:
            return
        time.sleep(0.1)
    try:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    except OSError:
        pass


def threads(pid: int) -> list:
    """(name, state, where in the kernel, system call) of each thread of `pid`."""
    seen = []
    try:
        tids = os.listdir(f"/proc/{pid}/task")
    except OSError:
        return seen
    for tid in tids:
        said = {}
        for file in ("stat", "wchan", "syscall"):
            try:
                with open(f"/proc/{pid}/task/{tid}/{file}", errors="replace") as f:
                    said[file] = f.read().strip()
            except OSError:
                said[file] = ""
        name, _, rest = said["stat"].partition("(")[2].rpartition(")")
        if rest:
            seen.append((name, rest.split()[0], said["wchan"], (said["syscall"].split() or ["?"])[0]))
    return seen


def at_work(seen: list) -> bool:
    """Whether a server with these threads is more than waiting: see "A server that has stopped
    answering". Where the kernel does not say what its threads wait in, nobody can tell, so it is.

    Linux waits for a folder shared from the computer (virtiofs is FUSE) in a sleep that can be
    interrupted, so that wait is known by its name and not by its state."""
    asleep = [where for _, state, where, _ in seen if state == "S"]
    return (
        not seen
        or any(state in "RDTt" for _, state, _, _ in seen)
        or any("fuse" in where or where == "request_wait_answer" for where in asleep)
        or (bool(asleep) and all(where in ("", "0") for where in asleep))
    )


def updating() -> bool:
    """Whether an update is under way, by its log and the file that says it has ended (`update::running`)."""
    home = os.environ.get("SKEIN_HOME", "")
    try:
        written = os.stat(os.path.join(home, "update.log")).st_mtime
    except OSError:
        return False
    if os.path.exists(os.path.join(home, "update.done")):
        return False
    return time.time() - written < UPDATE_QUIET_SECONDS


def ask(gone: int, child: int, port: int, question: bytes):
    """What came of one question: "answered", "starting", "silent", or "gone" when the server ended
    (`gone` is its pidfd). With it, its threads at each look while it said nothing."""
    import select

    seen, got, asked = [], b"", False
    until = time.monotonic() + ASK_SECONDS
    try:
        with socket.socket() as line:
            line.setblocking(False)
            line.connect_ex(("127.0.0.1", port))
            while time.monotonic() < until:
                ready, takes, _ = select.select([gone, line], [] if asked else [line], [], ASK_SECONDS / 10)
                if gone in ready:
                    return "gone", seen
                if takes:
                    line.sendall(question)
                    asked = True
                elif ready:
                    more = line.recv(4096)
                    got += more
                    if not more or b"\r\n\r\n" in got:
                        return ("starting" if STARTING.lower().encode() in got.lower() else "answered"), seen
                else:
                    seen.append(threads(child))
    except OSError:
        # Closed on us, by a server that is there to do it; or no question could be put, which says
        # nothing against the server.
        return "answered", seen
    return ("answered" if got and question == QUESTION else "silent"), seen


def watch(state: dict, port: int):
    """Wait for the server to end, and end it if it has hung. (why it ended, how long it was silent)"""
    import select

    child = state["child"]
    try:
        gone = os.pidfd_open(child)
    except (AttributeError, OSError):
        return ended(os.waitpid(child, 0)[1]), 0.0
    try:
        started, silent, since, said = False, 0, None, False
        while True:
            # Sooner while it starts, so that one that hangs soon after is not taken for a start.
            pause = ASK_SECONDS if started else ASK_SECONDS / 10
            if since is None and select.select([gone], [], [], pause)[0]:
                break
            began, wall = time.monotonic(), time.time()
            answer, seen = ask(gone, child, port, QUESTION if started else FIRST_QUESTION)
            if answer == "gone":
                break
            if answer != "silent" or not started:
                started = started or answer == "answered"
                silent, since, said = 0, None, False
                continue
            since = since or began
            # Both clocks: which of them stands still while a machine sleeps is not the same on all.
            late = max(time.monotonic() - began, time.time() - wall) > ASK_SECONDS * 1.5
            busy = sum(at_work(look) for look in seen) * 2 >= len(seen)
            silent = 0 if late or busy or updating() else silent + 1
            minutes = f"{(time.monotonic() - since) / 60:.0f} minutes"
            if silent >= SILENT_ANSWERS and not state["reload"]:
                sys.stderr.write(
                    f"server-doorway: skein-server has not answered for {minutes} and was doing nothing, "
                    "so it is ended and started again. Your boxes go on running. Its threads, by name, "
                    "state, where in the kernel and system call:\n"
                )
                for thread in sorted(set(seen[-1])):
                    sys.stderr.write(f"server-doorway:   {seen[-1].count(thread)} x {' '.join(thread)}\n")
                stop_child(child)
                return "it stopped answering, and skein ended it", time.monotonic() - since
            if not said and time.monotonic() - since > ASK_SECONDS * SILENT_ANSWERS:
                said = True
                sys.stderr.write(
                    f"server-doorway: skein-server has not answered for {minutes}. It is left running: it is "
                    "busy, or waits for the disk, or an update is under way, or the machine was asleep\n"
                )
        return ended(os.waitpid(child, 0)[1]), 0.0
    finally:
        os.close(gone)


def why_starting(said: bytes):
    """What a server that is still starting says it is doing (its `error`, with no full stop), and
    whether it says that this step has taken too long."""
    import json

    try:
        answer = json.loads(said)
        return str(answer["error"]).rstrip("."), answer.get("slow") is True
    except (ValueError, KeyError, TypeError, AttributeError):
        return "it is starting", False


def start(state: dict, door: socket.socket, server: str) -> None:
    """`spawn`, as `state["child"]`. A reload that arrived before the child was there to signal signals
    it here: nothing else would, and a server that nobody ends is one the reload waits for for ever."""
    state["child"] = spawn(door, server)
    if state["reload"]:
        os.kill(state["child"], signal.SIGTERM)


def answers(state: dict, port: int, quiet: float):
    """Wait for the child to answer HTTP on the cockpit's port, other than that it is starting, for as
    long as its start gets on ("The fallback" above). `quiet` is how long it may say nothing.

    None when it did. "reload" when a reload arrived meanwhile (the handler has already ended the
    child; it is reaped here). Otherwise why it did not answer, and the child is stopped and reaped.
    """
    # Imported here, not at the top: see `die_with_parent` on what loading modules before the
    # socket exists can do to which descriptor the listener gets.
    import http.client

    child = state["child"]
    # The last moment it was known to get on, and what it said last, if it said anything.
    moved, starting = time.monotonic(), ""
    while True:
        try:
            done, status = os.waitpid(child, os.WNOHANG)
        except ChildProcessError:
            done, status = child, 0
        if done:
            state["child"] = 0
            return "reload" if state["reload"] else f"{ended(status)} before answering"
        if state["reload"]:
            time.sleep(0.05)  # the handler has signalled the child; wait for it to go
            continue
        try:
            ask = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
            ask.request("GET", "/api/health")
            answer = ask.getresponse()
            said = answer.read()
            ask.close()
            if not answer.getheader(STARTING):
                return None
            starting, slow = why_starting(said)
            if not slow:
                moved = time.monotonic()
        except (OSError, http.client.HTTPException):
            pass
        # Once it has said that it is starting, one that says nothing is as slow as one that says so.
        limit = STEP_SECONDS if starting else quiet
        if time.monotonic() - moved >= limit:
            stop_child(child)
            state["child"] = 0
            if state["reload"]:
                return "reload"
            if starting:
                return f"its start did not get on for {limit:g} seconds, and it last said: {starting}"
            return f"it did not answer within {limit:g} seconds"
        time.sleep(0.5)


def fleet_sandbox() -> str:
    """The fleet sandbox's name, from the config the server reads, for the command on the page."""
    try:
        import json

        with open(os.path.join(os.environ.get("SKEIN_HOME", ""), "config.json")) as f:
            return json.load(f).get("fleet_sandbox") or "<fleet>"
    except (OSError, ValueError, AttributeError):
        return "<fleet>"


def retry_command(start_door: str):
    """The host's command that runs `start_door`, by how the fleet runs, and what else that command
    ends ("" for nothing), as `place::Way::start_server` tells both.

    skein's own VM has no way in from the host, and runs it each time it starts.
    """
    root = os.environ.get("SKEIN_LXC_PROBE_ROOT", "") or "/"
    if in_lxc(root):
        return f"incus exec {socket.gethostname()} -- su - agent -c {start_door}", ""
    if os.path.isfile(os.path.join(root, "usr/lib/skein/skein-cockpit")):
        return "skein-fleet stop && skein-fleet start", (
            "It restarts the whole VM, so everything running in your boxes ends; their files and "
            "chats are kept."
        )
    return f"sbx exec {fleet_sandbox()} {start_door}", ""


# What whoever asks is told while no build answers. `skein_home` is mounted from `~/.skein` whichever
# way the fleet runs, and `start_with_fallback` ends the log with the command.
STOPPED = (
    "skein is stopped. If it is yours, the end of ~/.skein/server.log, on the computer it runs on, "
    "says how to start it."
)


def other_build(skein_dir: str):
    """The build kept beside one that keeps crashing, as the page offers it, or None.

    `forward` when it is the newer of the two, by when each was installed (`fleet::roll_releases`):
    `previous` is that after a roll back. A newer one that has never answered is the build this one
    replaced because it did not start, and is not offered.
    """
    old = release(skein_dir, "previous")
    try:
        now, then = (
            os.stat(os.path.join(skein_dir, link, "skein-server")).st_mtime_ns
            for link in ("current", "previous")
        )
    except OSError:
        return None
    if old is None or (then > now and not old[2]):
        return None
    build = "the build that was installed before this one" if old[0] == BEFORE_RELEASES else old[1]
    return {"to": old[0], "build": build, "forward": then > now}


def stopped_for_owner(skein_dir: str, failures: list, crashes: bool = False) -> dict:
    """What the owner is told: each build and why it does not run, the log, and the command."""
    if crashes:
        lead, back = "it keeps stopping soon after it starts", "it stays up"
    elif len(failures) > 1:
        lead, back = "neither the new build nor the one before it answered", "one answers"
    else:
        lead, back = "the new build did not answer, and there is no earlier build to go back to", "it answers"
    command, ends = retry_command(os.path.join(skein_dir, "start-door.sh"))
    return {
        "error": f"The cockpit is not running: {lead}. skein tries again every {TRY_AGAIN_SECONDS:g} "
        f"seconds, and the cockpit is back by itself once {back}.",
        "stopped": True,
        "builds": [{"build": build, "why": why} for build, why in failures],
        "log": os.path.join(os.environ.get("SKEIN_HOME", "") or "$SKEIN_HOME", "server.log"),
        "command": command,
        "ends": ends,
        # Only a crash asks: a start that failed has tried the build before, or said there is none.
        **({"roll": other_build(skein_dir)} if crashes else {}),
    }


# The page every address that is no API route gets, the same to everybody: it asks with what the
# browser holds (`src/web/next/noauth.js`), or with the link's token, and draws what it is told. It
# goes by itself once a server that has started answers: one that is still starting may be a try that
# crashes, and a browser sent to it then is left on an error of its own.
STOPPED_PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>skein is not running</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>body{font:16px/1.5 system-ui,sans-serif;max-width:44rem;margin:3rem auto;padding:0 1rem;overflow-wrap:anywhere}
pre{background:#eee;padding:.75rem;white-space:pre-wrap;user-select:all}@media (prefers-color-scheme:dark)
{body{background:#111;color:#ddd}pre{background:#222}}button{font:inherit;padding:.4rem .9rem}</style></head><body>
<h1>skein is not running</h1><p id="said">""" + STOPPED + """</p><div id="how"></div>
<script>
const link = (/[?&]t=([\\w-]+)/.exec(location.search) || [])[1];
const headers = link ? { authorization: `Bearer ${link}` } : {};
try { const key = localStorage.getItem("skein_page"); if (key) headers["x-skein-page"] = key; } catch {}
const el = (tag, ...inside) => { const e = document.createElement(tag); e.append(...inside); return e; };
let drawn = "";
function rollOffer(roll) {
  if (!roll) return [el("p", "There is no earlier build to go back to.")];
  const name = roll.forward ? "Roll forward" : "Roll back";
  const press = el("button", name), came = el("p");
  came.setAttribute("aria-live", "polite");
  press.onclick = async () => {
    press.disabled = true;
    came.textContent = "Restarting…";
    let why = "skein did not answer";
    try {
      const r = await fetch("/api/update/rollback", { method: "POST", body: JSON.stringify({ to: roll.to }),
        headers: { ...headers, "content-type": "application/json" } });
      if (r.ok) return;
      why = (await r.json()).error || why;
    } catch {}
    press.disabled = false;
    came.textContent = why;
  };
  return [el("p", roll.forward ? "The newer build is kept: " : "The build before this one is kept: ", el("b", roll.build),
    `. ${name} starts it in this one's place, and keeps this one.`), press, came];
}
async function look() {
  let answer;
  try { answer = await fetch("/api/fleet/owner", { headers }); } catch { return; }
  const said = await answer.json().catch(() => null);
  if (!said?.stopped && !said?.starting) return location.reload();
  const how = document.getElementById("how");
  document.getElementById("said").textContent = said.error;
  how.hidden = !!said.starting;
  const now = JSON.stringify([said.builds, said.roll]);
  if (!said.command || said.starting || drawn === now) return;
  drawn = now;
  how.replaceChildren(
    el("ul", ...said.builds.map(b => el("li", el("b", b.build), `: ${b.why}.`))),
    ...("roll" in said ? rollOffer(said.roll) : []),
    el("p", "What each one printed is in ", el("code", said.log),
      ". When you have dealt with it, run this on your host to start skein again" + (said.ends ? `. ${said.ends}` : ":")),
    el("pre", said.command));
}
look();
setInterval(look, 5000);
</script></body></html>
"""


def is_owners(skein_dir: str, head: bytes) -> bool:
    """Whether a request is the owner's, which `skein` decides by the rules the server has
    (`apiauth::asked_by_owner`). This process neither reads the token nor keeps what it was sent.

    The build before is asked when the new one's `skein` gives neither answer, as one that cannot
    run does not. When neither can say, nobody is the owner, and `STOPPED` says where to look.
    """
    import subprocess

    # Without a credential nobody is, and a stranger costs no process.
    names = {line.split(b":", 1)[0].strip().lower() for line in head.split(b"\r\n")[1:]}
    if not names & {b"authorization", b"cookie"}:
        return False
    # As `spawn` sets it: the switch that turns the token off is refused here too.
    env = dict(os.environ, SKEIN_LISTEN_INHERITED_ONLY="1")
    for link in ("current", "previous"):
        try:
            said = subprocess.run(
                [os.path.join(skein_dir, link, "skein"), "asked-by-owner"],
                input=head, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, timeout=5,
            ).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            continue
        if said in (b"yes", b"no"):
            return said == b"yes"
    return False


def whole(got: bytes) -> bool:
    """Whether a request is all here: its headers, and the body they say it has."""
    head, end, body = got.partition(b"\r\n\r\n")
    for line in head.split(b"\r\n")[1:]:
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length" and value.strip().isdigit():
            return bool(end) and len(body) >= int(value)
    return bool(end)


def roll(skein_dir: str, got: bytes):
    """A press of the page's Roll back: (status, answer), or None when it is not the owner's.

    `skein` decides whose it is and moves the links, in one process (`roll_for_owner`, src/bin/skein.rs). The
    build before is asked when this one's `skein` cannot run, or is from before it could do this.
    """
    import json
    import subprocess

    head, _, body = got.partition(b"\r\n\r\n")
    try:
        to = json.loads(body)["to"]
        assert isinstance(to, str) and "\0" not in to
    except (ValueError, KeyError, TypeError, AssertionError):
        to = ""
    env = dict(os.environ, SKEIN_LISTEN_INHERITED_ONLY="1")
    for link in ("current", "previous"):
        try:
            said = subprocess.run(
                [os.path.join(skein_dir, link, "skein"), "roll-for-owner", to],
                input=head, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, timeout=5,
            ).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            continue
        if said == b"no":
            return None
        if said in (b"back", b"forward"):
            return "200 OK", {"rolled": said.decode()}
        if said == b"nothing":
            return "409 Conflict", {"error": "Not rolled: there is no other build to go to."}
        if said == b"moved":
            return "409 Conflict", {
                "error": "Not rolled: the builds changed after this page read them, so nothing was done."
            }
    return "500 Internal Server Error", {"error": "Not rolled: the skein command of neither build could do it."}


def stopped_answer(skein_dir: str, got: bytes, owners: dict, state: dict) -> bytes:
    """The whole answer to one request while no build answers: `owners` to the owner's. A roll that was
    made is a reload."""
    import json

    head = got.split(b"\r\n\r\n", 1)[0]
    method, target = (head.split(b" ", 2) + [b"", b""])[:2]
    status = "503 Service Unavailable"
    if method == b"POST" and target == b"/api/update/rollback" and owners.get("roll"):
        kind = "application/json"
        status, said = roll(skein_dir, got) or (status, {"error": STOPPED, "stopped": True})
        state["reload"] = state["reload"] or "rolled" in said
        body = json.dumps(said).encode()
    elif target.startswith(b"/api/"):
        kind = "application/json"
        said = owners if is_owners(skein_dir, head) else {"error": STOPPED, "stopped": True}
        body = json.dumps(said).encode()
    else:
        kind, body = "text/html; charset=utf-8", STOPPED_PAGE.encode()
    return (
        f"HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n"
        f"Content-Length: {len(body)}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"
        "X-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; "
        "style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; "
        "frame-ancestors 'none'\r\nConnection: close\r\n\r\n"
    ).encode() + body


def serve_stopped(door: socket.socket, skein_dir: str, owners: dict, state: dict) -> None:
    """Answer every request with `stopped_answer` for `TRY_AGAIN_SECONDS`, or until a reload. The
    doorway's only HTTP, and only here.

    A caller is answered when its request is whole, so one that says nothing keeps no other waiting:
    `CALLERS` and `CALLER_SECONDS` are how many are held, and for how long. One taken before the time is
    up is answered after it: it may be a press.
    """
    import select

    # The last thing in the log while it is stopped, which is where `STOPPED` sends an owner.
    sys.stderr.write(
        f"server-doorway: skein is stopped, and is tried again in {TRY_AGAIN_SECONDS:g} seconds. When "
        "you have dealt with it, run this on your host to start skein again."
        f"{' ' + owners['ends'] if owners['ends'] else ''} The command: {owners['command']}\n"
    )
    ends = time.monotonic() + TRY_AGAIN_SECONDS
    held = {}  # each caller's connection: when it is given up, and what it has sent; oldest first
    door.settimeout(0)
    try:
        while not state["reload"] and (held or time.monotonic() < ends):
            ready, _, _ = select.select([door, *held] if time.monotonic() < ends else [*held], [], [], 0.2)
            for conn in [c for c in ready if c is not door]:
                until, got = held.pop(conn)
                try:
                    more = conn.recv(4096)
                    got += more
                    if more and not whole(got) and len(got) < 65536:
                        held[conn] = (until, got)
                        continue
                    # Smaller than a socket's send buffer, so this does not wait for the caller.
                    conn.sendall(stopped_answer(skein_dir, got, owners, state))
                except OSError:
                    pass
                conn.close()
            if door in ready:
                try:
                    conn, _ = door.accept()
                    conn.settimeout(0)
                    held[conn] = (time.monotonic() + CALLER_SECONDS, b"")
                except OSError:
                    pass  # it has gone again
            late = [c for c, (until, _) in held.items() if until <= time.monotonic()]
            for conn in late or list(held)[: max(0, len(held) - CALLERS)]:
                del held[conn]
                conn.close()
    finally:
        for conn in held:
            conn.close()
        # The timeout made the shared file description non-blocking; the next server is handed it.
        door.settimeout(None)


def say_crashes(door: socket.socket, server: str, crashes: Crashes, state: dict) -> None:
    """The stopped page for a server that keeps crashing, until its next try or a reload."""
    skein_dir = os.path.dirname(os.path.abspath(server))
    now = release(skein_dir, "current")
    failures = [(now[1] if now else os.path.basename(server), crashes.exits[-1][1])]
    owners = stopped_for_owner(skein_dir, failures, crashes=True)
    serve_stopped(door, skein_dir, owners, state)


def start_with_fallback(door: socket.socket, server: str, port: int, state: dict) -> bool:
    """Start the server; when it is a build that has never answered, see that it does.

    True when a server is running and the caller should wait on it; False when the caller should
    go round again (a reload arrived, or the stopped page was up until the next try).
    """
    start(state, door, server)
    skein_dir = releases_of(server)
    if skein_dir is None:
        return True
    new = release(skein_dir, "current")
    if new is None or new[2]:
        return True
    why = answers(state, port, ANSWER_SECONDS)
    if why is None:
        mark_answered(skein_dir)
        clear_stopped(skein_dir)
        return True
    if why == "reload":
        return False
    sys.stderr.write(f"server-doorway: build {new[1]} did not answer: {why}\n")
    failures = [(new[1], why)]
    old = release(skein_dir, "previous")
    if old is not None and old[0] != new[0]:
        swap(skein_dir)
        sys.stderr.write(f"server-doorway: starting {the_build_before(old)} in its place\n")
        start(state, door, server)
        why_old = answers(state, port, STEP_SECONDS if old[2] else ANSWER_SECONDS)
        if why_old is None:
            mark_answered(skein_dir)
            # The event only: which build serves now is the `current` link (SKEIN-1516).
            record(skein_dir, {
                "state": "rolled-back",
                "failed": new[0], "failed_build": new[1], "failed_why": why,
            })
            return True
        # Put back as the install left them, so the next try is the new build first again; not when
        # they are another install's by now.
        if (release(skein_dir, "current"), release(skein_dir, "previous")) == (old, new):
            swap(skein_dir)
        if why_old == "reload":
            return False
        sys.stderr.write(f"server-doorway: {the_build_before(old)} did not answer either: {why_old}\n")
        failures.append((old[1], why_old))
    fields = {"state": "stopped", "failed": new[0], "failed_build": new[1], "failed_why": why}
    if len(failures) > 1:
        # Which build is the one before is the `previous` link, which the swap above put back.
        fields["previous_why"] = failures[1][1]
    record(skein_dir, fields)
    serve_stopped(door, skein_dir, stopped_for_owner(skein_dir, failures), state)
    return False


def main() -> None:
    if len(sys.argv) != 4:
        sys.stderr.write("usage: server-doorway.py <port> <skein-server> <stamp>\n")
        sys.exit(2)
    port, server, stamp_path = int(sys.argv[1]), sys.argv[2], sys.argv[3]

    door = acquire(port)
    global BROKER
    BROKER = broker_listener()
    stamp(stamp_path, port)

    # A handler rather than a flag alone, because the doorway spends its life in `watch`: the
    # signal has to end the wait, and the only thing that ends it is the child going away.
    state = {"child": 0, "reload": False}

    def on_reload(_signum, _frame):
        state["reload"] = True
        if state["child"]:
            try:
                os.kill(state["child"], signal.SIGTERM)
            except OSError:
                pass

    signal.signal(signal.SIGUSR1, on_reload)

    # The supervisor IS the socket holder. A `while true` around this whole script would reopen
    # the socket per server crash, and the gap between close and bind is the squat window again.
    said_missing = False
    crashes = Crashes()
    while True:
        if state["reload"]:
            state["reload"] = False
            reexec(door, stamp_path)
        if not os.access(server, os.X_OK):
            # The create-time state, and the reason the door can open before there is anything to
            # put behind it: `ensure_fleet_door` starts this the moment the sandbox exists, and
            # the binary arrives later, when bootstrap.sh builds it. Said once — the door is open, and a
            # line every half-second would bury the pane that says so.
            if not said_missing:
                sys.stderr.write(
                    f"server-doorway: holding :{port} with no server at {server} yet — the door is "
                    f"open and waiting for a server to be installed behind it\n"
                )
                said_missing = True
            time.sleep(0.5)
            continue
        said_missing = False
        if not start_with_fallback(door, server, port, state):
            continue  # a reload, at the top; or the stopped page, and the next try
        why, silent = watch(state, port)
        state["child"] = 0
        if state["reload"]:
            continue  # straight to the re-exec at the top, with no restart delay in between
        crashes.add(why, silent)
        if crashes.keep_on():
            sys.stderr.write(
                f"server-doorway: skein-server keeps crashing: {why}; trying it again in "
                f"{TRY_AGAIN_SECONDS:g} seconds\n"
            )
            say_crashes(door, server, crashes, state)
            continue
        sys.stderr.write(
            f"server-doorway: skein-server exited: {why}; restarting behind the same socket\n"
        )
        time.sleep(2)


if __name__ == "__main__":
    main()
