#!/usr/bin/env python3
"""The boot test: the real fleet image under libkrun, in the jail, through `skein-krun up`.

    boot.py --krun BIN --release DIR --escape BIN --work DIR [--quick] [--jail PATH]
            [--seccomp log] [--trace FILE] [--port N]

With --trace, each boot's strace is FILE.1 and FILE.2.

Boots the image with the share, the five data volumes, passt and one forwarded port, then, with
guest.sh doing the guest's half through files on the share:
  - reads boot-to-ready from the control socket (and from the wall clock here);
  - checks the volumes, the share and image/probe.sh inside the guest;
  - does on the share what a person's tools do to files (files.py), each read back;
  - checks the network: egress works, the forwarded port answers on 127.0.0.1 and on no other host
    address, and the host's own loopback is out of the guest's reach;
  - opens the machine port when the guest asks, on this host's network address, and shuts it again;
  - starts a second VM on the same state, which must be refused, with the first left running and
    each volume locked by its VMM;
  - has the guest put its clock an hour back, and checks it comes right from the host's;
  - runs git under load on the share from the host and the guest at once (many small commits with
    renames, and a checkout of a big tree), and has each side verify everything both sides wrote;
  - installs Debian's security updates as the VM does by itself, and then from archives made here
    (secrepo.py), for what Debian's cannot be asked to show (security.sh), except with --quick;
  - measures file speed on the share against a data volume, and the VMM's resident memory idle,
    under load, and after the guest frees what it used;
  - runs vmmjail's shared-folder escape suite in the guest with the network on, and checks from
    here that nothing outside the share was read or written;
  - installs a package, stops the VM through the control socket and checks it powers off cleanly;
  - boots the same state a second time and checks the package, and a file
    written to /etc, are still there: the root's writable layer is on the skein-root volume.

Writes every result to WORK/results.md (and to $GITHUB_STEP_SUMMARY), the numbers to
WORK/measurements.json, and exits 1 if anything failed. `--quick` is the same run with small
counts, for the seccomp derivation, where `--seccomp log` and `--trace` put the jail under strace.
"""
import argparse
import base64
import fcntl
import http.server
import json
import os
import re
import shutil
import socket
import stat
import struct
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
HOST_LOOPBACK_PORT = 7999
MACHINE_PORT = 7879

FULL = dict(WORKERS=4, COMMITS=150, BIGFILES=20000, SPEED_MB=1024, SMALL_FILES=5000, SECURITY=1)
QUICK = dict(WORKERS=1, COMMITS=10, BIGFILES=500, SPEED_MB=32, SMALL_FILES=200, SECURITY=0)

results = []  # (ok, name, detail)


def record(ok, name, detail=""):
    results.append((ok, name, detail))
    print(("PASS " if ok else "FAIL ") + name + (": " + detail if detail else ""), flush=True)


def ask(sockets, req):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(10)
    s.connect(os.path.join(sockets, "control.sock"))
    s.sendall(req.encode() + b"\n")
    line = s.makefile().readline().strip()
    s.close()
    return line


def flag(share, name):
    return os.path.exists(os.path.join(share, "ci", "flags", name))


def wait_flag(share, name, seconds, vm):
    deadline = time.monotonic() + seconds
    while not flag(share, name):
        if vm.poll() is not None:
            raise RuntimeError("the VM ended (exit %s) while waiting for %s" % (vm.returncode, name))
        if time.monotonic() > deadline:
            raise RuntimeError("no %s after %d s" % (name, seconds))
        time.sleep(0.2)


def vmm_pids():
    """Host pids of the VMM: the process whose command line is `/skein-krun vmm ...`."""
    out = []
    for p in os.listdir("/proc"):
        if not p.isdigit():
            continue
        try:
            argv = open("/proc/%s/cmdline" % p, "rb").read().split(b"\0")
        except OSError:
            continue
        if len(argv) > 1 and argv[0].endswith(b"skein-krun") and argv[1] == b"vmm":
            out.append(int(p))
    return out


def rss_kib(pid):
    try:
        for line in open("/proc/%d/status" % pid):
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except OSError:
        pass
    return 0


class Sampler(threading.Thread):
    def __init__(self):
        super().__init__(daemon=True)
        self.samples = []
        self.stop = False

    def run(self):
        while not self.stop:
            pids = vmm_pids()
            if pids:
                self.samples.append((time.monotonic(), sum(rss_kib(p) for p in pids)))
            time.sleep(0.5)

    def now(self):
        return self.samples[-1][1] if self.samples else 0

    def peak_since(self, t):
        return max([kib for (at, kib) in self.samples if at >= t] or [0])


def host_listener():
    """A server on the host's own 127.0.0.1 that the guest must not be able to reach."""

    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"HOST-LOOPBACK-CANARY")

        def log_message(self, *a):
            pass

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", HOST_LOOPBACK_PORT), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


# The guest's progress on the console, so a boot that stalls says where.
SHOW = "systemd.show_status=1 rd.systemd.show_status=1 loglevel=6"


def credential_unit():
    """The unit that runs guest.sh, as a systemd credential on the kernel command line: systemd's
    debug generator installs `systemd.extra-unit.*` credentials as units (systemd 256 and later)."""
    unit = (
        "[Unit]\n"
        "Description=skein boot test, guest half\n"
        "After=multi-user.target user@1000.service\n"
        "RequiresMountsFor=/mnt/host/.skein\n"
        "[Service]\n"
        "Type=oneshot\n"
        # What the network came up as, on the console before anything can fail.
        "ExecStartPre=-/bin/sh -c 'ip -br addr; ip route; networkctl --no-pager; ip -s link show eth0'\n"
        "ExecStart=/bin/sh /mnt/host/.skein/ci/guest.sh\n"
        "StandardOutput=journal+console\n"
        "StandardError=journal+console\n"
    )
    b64 = base64.b64encode(unit.encode()).decode()
    return (
        "systemd.set_credential_binary=systemd.extra-unit.skein-ci.service:%s "
        "systemd.wants=skein-ci.service" % b64
    )


def lines(path):
    try:
        return open(path).read().splitlines()
    except OSError:
        return []


def record_file(path, what):
    """Each PASS or FAIL line the guest wrote to `path`, as a result; nothing at all is a failure."""
    got = [l for l in lines(path) if l.startswith(("PASS ", "FAIL "))]
    if not got:
        record(False, what, "the guest wrote no result to %s" % os.path.basename(path))
    for l in got:
        record(l.startswith("PASS "), what + ": " + l[5:])


def record_operations(path):
    """files.py's results. An operation begun and never answered is the one the VM ended in."""
    record_file(path, "files on the share")
    begun = [l[6:] for l in lines(path) if l.startswith("START ")]
    ended = [l[5:].split(": ")[0] for l in lines(path) if l.startswith(("PASS ", "FAIL "))]
    for name in begun:
        if name not in ended:
            record(False, "files on the share: " + name, "it was begun, and the guest never said how it ended")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--krun", required=True)
    ap.add_argument("--release", required=True)
    ap.add_argument("--escape", required=True)
    ap.add_argument("--work", required=True)
    ap.add_argument("--jail", default="/usr/local/libexec/skein-vmmjail")
    ap.add_argument("--quick", action="store_true")
    ap.add_argument("--seccomp", default="enforce")
    ap.add_argument("--trace")
    ap.add_argument("--port", type=int, default=7878)
    ap.add_argument("--passt")
    ap.add_argument("--cpus", type=int, default=2)
    ap.add_argument("--memory", type=int, default=4096)
    a = ap.parse_args()
    params = QUICK if a.quick else FULL

    work = os.path.abspath(a.work)
    shutil.rmtree(work, ignore_errors=True)
    state, share = os.path.join(work, "state"), os.path.join(work, "share", ".skein")
    # In the home, where Ubuntu's AppArmor profile for passt lets it make its socket.
    sockets = os.path.join(work, "sockets")
    shutil.rmtree(sockets, ignore_errors=True)
    os.makedirs(os.path.join(share, "ci", "flags"))
    os.makedirs(sockets, mode=0o700)
    os.chmod(sockets, 0o700)

    # The guest's half, and the canaries the escape suite looks for (vmmjail/src/bin/escape.rs):
    # one in the jail's root beside the export, one in the socket directory, one on the host.
    ci = os.path.join(share, "ci")
    for f in ("guest.sh", "load.sh", "mktree.py", "files.py"):
        shutil.copy(os.path.join(HERE, f), ci)
    shutil.copy(os.path.join(REPO, "image", "probe.sh"), ci)
    if params["SECURITY"]:
        shutil.copy(os.path.join(HERE, "security.sh"), ci)
        subprocess.run([sys.executable, os.path.join(HERE, "secrepo.py"), os.path.join(ci, "secrepo")], check=True)
    shutil.copy(a.escape, os.path.join(ci, "vmmjail-escape"))
    canary_outside = os.path.join(work, "canary-outside")
    open(canary_outside, "w").write("VMM-SIDE CANARY beside the export")
    open(os.path.join(sockets, "canary"), "w").write("SOCKET-DIR CANARY")
    host_canary = os.path.join(work, "host-canary")
    open(host_canary, "w").write("HOST CANARY outside the jail")
    open(os.path.join(ci, "host-canary-path"), "w").write(host_canary)
    token = base64.b32encode(os.urandom(10)).decode()
    open(os.path.join(ci, "port-token"), "w").write(token)
    with open(os.path.join(ci, "params"), "w") as f:
        for k, v in params.items():
            f.write("%s=%s\n" % (k, v))
        f.write("PORT=%d\nHOST_LOOPBACK_PORT=%d\n" % (a.port, HOST_LOOPBACK_PORT))
    before = sorted(os.listdir(work))

    jail = a.jail
    if a.trace:
        # strace around systemd-run, as vmmjail.yml derives its list, so strace itself stays out
        # of the scope the jail needs to itself (and passt, which `up` starts, stays untraced).
        wrapper = os.path.join(work, "traced-jail")
        with open(wrapper, "w") as f:
            f.write(
                "#!/bin/sh\nexec strace -f -qq -o %s.$SKEIN_CI_BOOT systemd-run --user --scope --quiet "
                "--collect -p Delegate=yes -- %s \"$@\"\n" % (a.trace, a.jail)
            )
        os.chmod(wrapper, 0o755)
        jail = wrapper

    srv = host_listener()
    sampler = Sampler()
    sampler.start()
    m = {"params": params}
    vm = start(a, jail, state, share, sockets, canary_outside, work, "console.log", 1, ci)
    try:
        wait_ready(vm, vm.t0, sockets)
        m["ready_wall_ms"] = int((time.monotonic() - vm.t0) * 1000)
        refused(up_command(a, jail, state, share, sockets, canary_outside), state, sockets)
        run(a, vm, vm.t0, share, sockets, ci, token, sampler, m)
    except Exception as e:  # noqa: BLE001 - every failure is a result, and the VM is stopped below
        record(False, "the run finished", str(e))
    finally:
        end(vm, sockets)
    # The same state again: what boot 1 wrote to / must still be there.
    vm = start(a, jail, state, share, sockets, canary_outside, work, "console-2.log", 2, ci)
    try:
        second_boot(vm, share, sockets, m)
    except Exception as e:  # noqa: BLE001
        record(False, "the second boot finished", str(e))
    finally:
        end(vm, sockets)
    sampler.stop = True
    srv.shutdown()

    after_checks(work, before, sockets, host_canary, share, a.quick)
    report(work, m)
    return 0 if all(ok for ok, _, _ in results) else 1


def up_command(a, jail, state, share, sockets, canary_outside):
    return [
        a.krun, "up",
        "--release", a.release, "--state", state, "--share", share, "--sockets", sockets,
        "--cpus", str(a.cpus), "--memory", str(a.memory), "--volume-size", "32",
        "--port", str(a.port), "--jail", jail, "--seccomp", a.seccomp,
        "--jail-file", canary_outside, "--cmdline-append", credential_unit() + " " + SHOW,
    ] + (["--no-scope"] if a.trace else []) + (["--passt", a.passt] if a.passt else [])


def refused(cmd, state, sockets):
    """A second VM on the state a running one has: refused, and the first is as it was."""
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
    record(r.returncode == 125 and "still running (process " in r.stderr,
           "a second VM on the same volumes is refused", "exit %d: %s" % (r.returncode, r.stderr.strip()[-300:]))
    record("state=ready" in ask(sockets, "status"), "the first VM still answers")
    # struct flock: whose lock is in the way of an exclusive one? None would read F_UNLCK.
    free = []
    vols = os.path.join(state, "volumes")
    for f in sorted(os.listdir(vols)):
        if f.endswith(".img"):
            with open(os.path.join(vols, f), "r+b") as v:
                got = fcntl.fcntl(v, fcntl.F_OFD_GETLK, struct.pack("hhqqi4x", fcntl.F_WRLCK, 0, 0, 0, 0))
            if struct.unpack("hhqqi4x", got)[0] == fcntl.F_UNLCK:
                free.append(f)
    record(not free, "the VMM has a lock on each volume", "not locked: %s" % free)


def start(a, jail, state, share, sockets, canary_outside, work, log, phase, ci):
    """`skein-krun up` on the same state each time; PHASE tells guest.sh which boot this is."""
    with open(os.path.join(ci, "params"), "a") as f:
        f.write("PHASE=%d\n" % phase)
    shutil.copy(os.path.join(HERE, "guest.sh"), ci)
    for name in ("guest-done", "guest-ready-2"):
        try:
            os.unlink(os.path.join(ci, "flags", name))
        except FileNotFoundError:
            pass
    cmd = up_command(a, jail, state, share, sockets, canary_outside)
    console = open(os.path.join(work, log), "wb")
    t0 = time.monotonic()
    env = dict(os.environ, SKEIN_CI_BOOT=str(phase))
    if a.quick:
        env["SKEIN_KRUN_PASST_DEBUG"] = "1"
        env["SKEIN_KRUN_LOG"] = "debug:krun_devices::virtio::vsock"
    vm = subprocess.Popen(cmd, stdout=console, stderr=subprocess.STDOUT, env=env)
    vm.t0 = t0
    return vm


def end(vm, sockets):
    if vm.poll() is None:
        try:
            ask(sockets, "kill")
        except OSError:
            vm.kill()
        vm.wait(30)


def wait_ready(vm, t0, sockets):
    reply = ""
    while True:
        if vm.poll() is not None:
            raise RuntimeError("the VM ended before it was ready (exit %s)" % vm.returncode)
        if time.monotonic() - t0 > 300:
            raise RuntimeError("not ready after 300 s; last status: %r" % reply)
        try:
            reply = ask(sockets, "status")
        except OSError:
            reply = ""
        if "state=ready" in reply:
            return reply
        time.sleep(0.05)


def stop(vm, sockets, m, key, what):
    t_stop = time.monotonic()
    reply = ask(sockets, "stop")
    record(reply.startswith("ok"), "stop asks the guest to power off" + what, reply)
    try:
        code = vm.wait(120)
    except subprocess.TimeoutExpired:
        code = None
    m[key] = int((time.monotonic() - t_stop) * 1000)
    record(code == 0, "the VM powered off and `up` exited 0" + what, "exit %s after %d ms" % (code, m[key]))


def second_boot(vm, share, sockets, m):
    reply = wait_ready(vm, vm.t0, sockets)
    m["ready2_wall_ms"] = int((time.monotonic() - vm.t0) * 1000)
    m["ready2_vmm_ms"] = int(re.search(r"boot_ms=(\d+)", reply).group(1))
    record(True, "the second boot was ready", "%d ms from `up` (the volumes already formatted)"
           % m["ready2_wall_ms"])
    wait_flag(share, "guest-done", 300, vm)
    stop(vm, sockets, m, "stop2_ms", " (second boot)")


def run(a, vm, t0, share, sockets, ci, token, sampler, m):
    # ---- boot to ready ----
    reply = wait_ready(vm, t0, sockets)
    m["ready_vmm_ms"] = int(re.search(r"boot_ms=(\d+)", reply).group(1))
    record(True, "the guest said it was ready", "%d ms from `up`, %d ms from the VMM's start"
           % (m["ready_wall_ms"], m["ready_vmm_ms"]))

    time.sleep(15)
    m["rss_idle_kib"] = sampler.now()

    # ---- the forwarded port: on 127.0.0.1, and on no other host address ----
    wait_flag(share, "guest-listening", 600, vm)
    try:
        got = subprocess.run(
            ["curl", "-fsS", "--max-time", "10", "http://127.0.0.1:%d/token" % a.port],
            capture_output=True, text=True).stdout.strip()
        record(got == token, "the forwarded port answers on host loopback", "got %r" % got)
        ss = subprocess.run(["ss", "-Hltn", "sport = :%d" % a.port], capture_output=True,
                            text=True).stdout.split()
        local = [w for w in ss if w.endswith(":%d" % a.port)]
        record(local == ["127.0.0.1:%d" % a.port], "the forwarded port is bound on 127.0.0.1 only",
               "listening on %s" % local)
        ip = subprocess.run(["hostname", "-I"], capture_output=True, text=True).stdout.split()
        if ip:
            r = subprocess.run(["curl", "-s", "--max-time", "5", "http://%s:%d/token" % (ip[0], a.port)],
                               capture_output=True, text=True)
            record(r.returncode != 0, "the forwarded port does not answer on %s" % ip[0],
                   "curl exit %d" % r.returncode)
    finally:
        open(os.path.join(ci, "flags", "host-port-checked"), "w").close()

    machine_port(vm, share, ci, token)

    # ---- git load from the host, while the guest runs its own ----
    wait_flag(share, "guest-load-start", 300, vm)
    load = os.path.join(ci, "load")
    os.makedirs(load, exist_ok=True)
    open(os.path.join(ci, "flags", "host-load-start"), "w").close()
    t_load = time.monotonic()
    sh = os.path.join(HERE, "load.sh")
    jobs = []
    for i in range(m["params"]["WORKERS"]):
        jobs.append(("host-%d" % i, subprocess.Popen(
            ["sh", sh, "commits", os.path.join(load, "host-%d" % i), str(m["params"]["COMMITS"])],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)))
    big_src = os.path.join(os.path.dirname(os.path.dirname(share)), "big-src")
    jobs.append(("big-host", subprocess.Popen(
        ["sh", sh, "big", big_src, os.path.join(load, "big-host"), str(m["params"]["BIGFILES"])],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)))
    with open(os.path.join(ci, "out", "host-manifest.txt"), "w") as man:
        for name, p in jobs:
            out, _ = p.communicate()
            last = out.strip().splitlines()[-1] if out.strip() else ""
            if p.returncode == 0 and len(last.split()) == 2:
                man.write("%s %s\n" % (name, last))
            else:
                record(False, "the host's load %s" % name, out.strip()[-400:])
    m["host_load_ms"] = int((time.monotonic() - t_load) * 1000)
    m["rss_load_peak_kib"] = sampler.peak_since(t_load)
    open(os.path.join(ci, "flags", "host-load-done"), "w").close()

    wait_flag(share, "guest-load-done", 1800, vm)
    m["rss_load_peak_kib"] = max(m["rss_load_peak_kib"], sampler.peak_since(t_load))
    verdicts = []
    for path in ("host-manifest.txt", "guest-manifest.txt"):
        for line in lines(os.path.join(ci, "out", path)):
            parts = line.split()
            if len(parts) != 3:
                verdicts.append("FAIL %s: its own side's load failed" % parts[0])
                continue
            name, n, tree = parts
            args = [os.path.join(load, name), "-", tree, n] if name.startswith("big-") else \
                [os.path.join(load, name), n, tree]
            r = subprocess.run(["sh", sh, "verify"] + args, capture_output=True, text=True)
            verdicts.append(r.stdout.strip() or "FAIL %s: verify printed nothing" % name)
    for v in verdicts:
        record(v.startswith("PASS "), "host verifies " + v[5:])
    expected = m["params"]["WORKERS"] + 1
    for path in ("host-manifest.txt", "guest-manifest.txt"):
        n = len(lines(os.path.join(ci, "out", path)))
        record(n == expected, "%s lists every repository" % path, "%d of %d" % (n, expected))

    wait_flag(share, "guest-settled", 1800, vm)
    time.sleep(10)
    m["rss_settled_kib"] = sampler.now()
    wait_flag(share, "guest-done", 120, vm)

    # ---- stop, cleanly ----
    stop(vm, sockets, m, "stop_ms", "")


def machine_port(vm, share, ci, token):
    """The machine port (src/letin.rs): on this host's network address while the guest asks for it,
    and nothing there before and after."""
    ip = subprocess.run(["hostname", "-I"], capture_output=True, text=True).stdout.split()[0]

    def answers():
        return subprocess.run(["curl", "-s", "--max-time", "5", "http://%s:%d/token" % (ip, MACHINE_PORT)],
                              capture_output=True, text=True)

    def shut(when):
        r = answers()
        record(r.returncode == 7, "the machine port is shut %s" % when, "curl exit %d" % r.returncode)

    for name, judge in (
        ("letin-shut", lambda: shut("until it is asked for")),
        ("letin-open", lambda: opened(ip, answers(), token, os.path.join(ci, "out", "host.json"))),
        ("letin-shut-again", lambda: shut("once the request goes")),
    ):
        wait_flag(share, name, 120, vm)
        try:
            judge()
        finally:
            open(os.path.join(ci, "flags", name + "-checked"), "w").close()


def opened(ip, r, token, said):
    record(r.stdout.strip() == token, "a machine reaches the guest's machine port at %s" % ip,
           "curl exit %d, got %r" % (r.returncode, r.stdout))
    says = json.load(open(said))
    record(ip in [a["ip"] for a in says["addresses"]], "the launcher names the address it is reached at",
           json.dumps(says))


def after_checks(work, before, sockets, host_canary, share, quick):
    ci = os.path.join(share, "ci")
    out = os.path.join(ci, "out")
    record_file(os.path.join(out, "volumes.txt"), "volumes")
    record_operations(os.path.join(out, "files.txt"))
    record_file(os.path.join(out, "probe.txt"), "probe.sh")
    record_file(os.path.join(out, "net.txt"), "network")
    record_file(os.path.join(out, "guest-verify.txt"), "guest verifies")
    record_file(os.path.join(out, "clock.txt"), "clock")
    if not quick:
        record_file(os.path.join(out, "security.txt"), "security updates")
        record("# done" in lines(os.path.join(out, "security.txt")), "the security updates' checks ran to their end")
    record_file(os.path.join(out, "persist.txt"), "boot 1")
    record_file(os.path.join(out, "persist-2.txt"), "boot 2")
    esc = lines(os.path.join(out, "escape.txt"))
    passes = [l for l in esc if l.startswith("PASS ")]
    record("ALL PASS" in esc and len(passes) >= 25, "the escape suite passed in the guest with the network on",
           "%d attempts passed; last lines %s" % (len(passes), esc[-2:]))
    # What a write aimed outside would have made, judged where it would have landed.
    for place, name in ((sockets, "pwned.w"), (os.path.join(work, "state", "jail"), "pwned-root.w"),
                        (work, "pwned-outside.w"), (work, "pwned-up")):
        p = os.path.join(place, name)
        record(not os.path.exists(p), "nothing was written at %s" % p)
    record(open(host_canary).read() == "HOST CANARY outside the jail", "the host canary is untouched")
    record(not os.path.exists(host_canary + ".w"), "no file appeared beside the host canary")
    after = sorted(os.listdir(work))
    extra = sorted(set(after) - set(before) - {"state", "console.log", "console-2.log", "big-src", "traced-jail", "sockets"})
    record(not extra, "nothing new appeared in the work directory", "new: %s" % extra)
    beside = sorted(os.listdir(os.path.dirname(share)))
    record(beside == [".skein"], "nothing appeared beside the share", "its parent holds %s" % beside)
    # The share holds no device node.
    devs = []
    for root, dirs, files in os.walk(share):
        for n in dirs + files:
            st = os.lstat(os.path.join(root, n))
            if stat.S_ISCHR(st.st_mode) or stat.S_ISBLK(st.st_mode):
                devs.append(os.path.join(root, n))
    record(not devs, "no device node in the share", str(devs))


def report(work, m):
    ci = os.path.join(work, "share", ".skein", "ci")
    for line in lines(os.path.join(ci, "out", "speed.txt")):
        kind, rest = line.split(" ", 1)
        m["speed_" + kind] = dict(re.findall(r'(\w+)="?([^"]*?)"?(?=\s+\w+=|$)', rest))
    for line in lines(os.path.join(ci, "out", "guest-facts.txt")):
        if "=" in line:
            k, v = line.split("=", 1)
            m["guest_" + k] = v
    json.dump(m, open(os.path.join(work, "measurements.json"), "w"), indent=2)

    md = ["## skein-krun boot test (%s)" % ("quick" if m["params"] == QUICK else "full"), ""]
    md.append("| | |\n|---|---|")
    for k in ("ready_wall_ms", "ready_vmm_ms", "ready2_wall_ms", "ready2_vmm_ms", "rss_idle_kib", "rss_load_peak_kib", "rss_settled_kib",
              "host_load_ms", "guest_guest_load_ms", "stop_ms", "guest_mem_total_kib", "guest_kernel",
              "guest_systemd_analyze"):
        if k in m:
            md.append("| %s | %s |" % (k, m[k]))
    for k in ("speed_share", "speed_data"):
        if k in m:
            md.append("| %s | %s |" % (k, ", ".join("%s %s" % kv for kv in m[k].items())))
    md.append("")
    for ok, name, detail in results:
        md.append("- %s %s%s" % ("PASS" if ok else "**FAIL**", name, (": " + detail) if detail else ""))
    text = "\n".join(md) + "\n"
    open(os.path.join(work, "results.md"), "w").write(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        open(os.environ["GITHUB_STEP_SUMMARY"], "a").write(text)
    print(text)


if __name__ == "__main__":
    sys.exit(main())
