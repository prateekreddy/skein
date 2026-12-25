#!/usr/bin/env python3
"""What a person's tools do to files, done on the share from inside the guest, each checked by
reading back what it should have left.

    files.py DIR OUT

DIR is a new directory on the share. OUT gets `START name` before each operation, and `PASS name` or
`FAIL name: why` after it: one that ends the VM leaves a START alone, which boot.py reports by name.

Every request the guest's kernel makes of the share is a system call of the VMM's on the host, so
under `--seccomp log` this is also what shows `vmmjail/ci/derive-seccomp.py` the calls to look for. A
new kind of file operation goes here.
"""
import ctypes
import errno
import fcntl
import hashlib
import mmap
import os
import random
import shutil
import socket
import sqlite3
import stat
import subprocess
import sys

libc = ctypes.CDLL(None, use_errno=True)
OPS = []
# Several requests' worth, and no multiple of a page, so a copy that stops early or late shows.
BYTES = random.Random(1).randbytes((3 << 20) + 123)


def op(name):
    return lambda f: OPS.append((name, f))


def run(*cmd, **kw):
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **kw)
    if r.returncode != 0:
        raise AssertionError("%s exited %d: %s" % (cmd[0], r.returncode, r.stdout.decode(errors="replace")[-300:]))
    return r.stdout


def put(path, data=BYTES):
    with open(path, "wb") as f:
        f.write(data)


def same(path, data=BYTES):
    with open(path, "rb") as f:
        got = f.read()
    assert got == data, "%s: %d bytes, sha256 %s; wanted %d, %s" % (
        path, len(got), hashlib.sha256(got).hexdigest()[:12], len(data), hashlib.sha256(data).hexdigest()[:12])


def refused(codes, f, *a):
    """`f` is refused with one of `codes`: an answer, which a tool goes on from."""
    try:
        f(*a)
    except OSError as e:
        assert e.errno in codes, "refused with %s" % e
        return
    raise AssertionError("it was not refused")


@op("cp")
def _():
    put("cp-a")
    run("cp", "cp-a", "cp-b")
    same("cp-b")
    # Over a file that is there, and longer.
    put("cp-c", BYTES + b"tail")
    run("cp", "cp-a", "cp-c")
    same("cp-c")


@op("cat from one file to another")
def _():
    put("cat-a")
    run("sh", "-c", "cat cat-a > cat-b")
    same("cat-b")
    run("sh", "-c", "cat cat-a >> cat-b")
    same("cat-b", BYTES * 2)


@op("copy_file_range")
def _():
    put("cfr-a")
    put("cfr-b", b"." * len(BYTES))
    a, b = os.open("cfr-a", os.O_RDONLY), os.open("cfr-b", os.O_RDWR)
    # The middle of one into the middle of the other, at offsets of its own.
    at, to, left = 5001, 70003, 1 << 20
    while left:
        n = os.copy_file_range(a, b, left, at, to)
        assert n > 0, "copied nothing with %d left" % left
        at, to, left = at + n, to + n, left - n
    os.close(a)
    os.close(b)
    want = bytearray(b"." * len(BYTES))
    want[70003:70003 + (1 << 20)] = BYTES[5001:5001 + (1 << 20)]
    same("cfr-b", bytes(want))


@op("cp -a of a tree")
def _():
    os.makedirs("tree/sub")
    put("tree/sub/f")
    os.symlink("sub/f", "tree/link")
    os.link("tree/sub/f", "tree/hard")
    os.chmod("tree/sub/f", 0o750)
    os.utime("tree/sub/f", (1000000000, 1100000000))
    run("cp", "-a", "tree", "tree-2")
    same("tree-2/sub/f")
    st = os.stat("tree-2/sub/f")
    assert (stat.S_IMODE(st.st_mode), int(st.st_mtime), st.st_nlink) == (0o750, 1100000000, 2), str(st)
    assert os.readlink("tree-2/link") == "sub/f"


@op("tar")
def _():
    run("tar", "-cf", "tree.tar", "tree")
    os.mkdir("untar")
    run("tar", "-xpf", "tree.tar", "-C", "untar")
    same("untar/tree/sub/f")
    assert os.stat("untar/tree/hard").st_nlink == 2


@op("truncate, by name and through an open file")
def _():
    put("tr")
    os.truncate("tr", 5000)
    same("tr", BYTES[:5000])
    with open("tr", "r+b") as f:
        f.truncate(100)
    same("tr", BYTES[:100])
    run("truncate", "-s", "200", "tr")
    same("tr", BYTES[:100] + bytes(100))
    run("sh", "-c", ": > tr")
    same("tr", b"")


@op("fsync and fdatasync")
def _():
    with open("sync", "wb") as f:
        f.write(BYTES)
        f.flush()
        os.fdatasync(f.fileno())
        os.fsync(f.fileno())
    d = os.open(".", os.O_RDONLY | os.O_DIRECTORY)
    os.fsync(d)
    os.fdatasync(d)
    os.close(d)
    run("sync", "-f", "sync")
    same("sync")


@op("sqlite")
def _():
    # With a rollback journal, sqlite's default, then with a write-ahead log, whose index is a shared
    # memory map. Bytes 18 and 19 of the file say which, in sqlite's documented file format.
    want = []
    for version in (1, 2):
        if version == 2:
            with open("db", "r+b") as f:
                f.seek(18)
                f.write(bytes([2, 2]))
        db = sqlite3.connect("db")
        db.execute("create table if not exists t (n integer primary key, b blob)")
        for i in range(20):
            with db:
                rows = [(len(want) + k, BYTES[i * k:i * k + 5000]) for k in range(20)]
                db.executemany("insert into t values (?, ?)", rows)
                want += rows
        assert os.path.exists("db-wal") == (version == 2), "sqlite is not in the mode asked for"
        with db:
            db.execute("delete from t where n % 2")
        want = [r for r in want if r[0] % 2 == 0]
        want = [(n, b) for n, (_, b) in enumerate(want)]
        db.execute("delete from t")
        db.executemany("insert into t values (?, ?)", want)
        db.commit()
        db.execute("vacuum")
        db.close()
        db = sqlite3.connect("db")
        assert db.execute("select n, b from t order by n").fetchall() == want, "the rows differ"
        db.close()


@op("git clone and gc")
def _():
    env = dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_AUTHOR_NAME="ci", GIT_AUTHOR_EMAIL="ci@skein.invalid",
               GIT_COMMITTER_NAME="ci", GIT_COMMITTER_EMAIL="ci@skein.invalid")
    run("git", "init", "-q", "-b", "main", "repo", env=env)
    for i in range(5):
        put("repo/f%d" % i, BYTES[i:200000])
        run("git", "-C", "repo", "add", "-A", env=env)
        run("git", "-C", "repo", "commit", "-q", "-m", "c%d" % i, env=env)
    run("git", "clone", "-q", "repo", "clone", env=env)
    run("git", "clone", "-q", "--no-local", "repo", "clone-2", env=env)
    for r in ("repo", "clone", "clone-2"):
        run("git", "-C", r, "gc", "-q", "--aggressive", "--prune=now", env=env)
        run("git", "-C", r, "fsck", "--full", "--strict", env=env)
        same(r + "/f4", BYTES[4:200000])


@op("rename")
def _():
    put("rn-a", b"a")
    put("rn-b", b"b")
    here = -100  # AT_FDCWD

    def renameat2(a, b, flags):
        if libc.renameat2(here, a.encode(), here, b.encode(), flags) != 0:
            raise OSError(ctypes.get_errno(), "renameat2")

    refused([errno.EEXIST], renameat2, "rn-a", "rn-b", 1)  # RENAME_NOREPLACE
    renameat2("rn-a", "rn-b", 2)  # RENAME_EXCHANGE
    same("rn-a", b"b")
    os.rename("rn-a", "rn-b")
    same("rn-b", b"b")
    assert not os.path.exists("rn-a")
    os.mkdir("rn-d")
    os.rename("rn-d", "rn-e")
    os.rmdir("rn-e")


@op("hard and symbolic links, a fifo and a socket")
def _():
    put("ln-a", b"a")
    os.link("ln-a", "ln-b")
    os.unlink("ln-a")
    same("ln-b", b"a")
    os.symlink("ln-b", "ln-c")
    os.link("ln-c", "ln-d", follow_symlinks=False)
    assert os.readlink("ln-d") == "ln-b"
    os.mkfifo("fifo")
    s = socket.socket(socket.AF_UNIX)
    s.bind("sock")
    s.close()
    assert stat.S_ISFIFO(os.lstat("fifo").st_mode) and stat.S_ISSOCK(os.lstat("sock").st_mode)


@op("extended attributes")
def _():
    # The share has none, and says so with an error `cp -a` and tar go on from.
    put("xa", b"x")
    os.symlink("xa", "xa-link")
    for p, follow in (("xa", True), ("xa-link", False)):
        refused([errno.EOPNOTSUPP, errno.EPERM], lambda: os.setxattr(p, "user.a", b"v", follow_symlinks=follow))
        refused([errno.EOPNOTSUPP, errno.ENODATA], lambda: os.getxattr(p, "user.a", follow_symlinks=follow))
        refused([errno.EOPNOTSUPP], lambda: os.listxattr(p, follow_symlinks=follow))
        refused([errno.EOPNOTSUPP, errno.EPERM], lambda: os.removexattr(p, "user.a", follow_symlinks=follow))


@op("locks")
def _():
    for lock in (fcntl.flock, fcntl.lockf):
        with open("lock", "w") as f:
            lock(f, fcntl.LOCK_EX)
            pid = os.fork()
            if pid == 0:
                with open("lock", "w") as g:
                    try:
                        lock(g, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        os._exit(0)
                os._exit(1)
            assert os.waitpid(pid, 0)[1] == 0, "%s was given twice" % lock.__name__


@op("fallocate")
def _():
    put("fa")
    run("fallocate", "--punch-hole", "--offset", "4096", "--length", "8192", "fa")
    want = BYTES[:4096] + bytes(8192) + BYTES[12288:]
    same("fa", want)
    run("fallocate", "--length", str(len(BYTES) + 5000), "fa")
    same("fa", want + bytes(5000))
    fd = os.open("fa", os.O_RDWR)
    os.posix_fallocate(fd, 0, len(BYTES) + 9000)
    os.close(fd)
    same("fa", want + bytes(9000))


@op("sparse files")
def _():
    with open("sp", "wb") as f:
        f.seek(8 << 20)
        f.write(b"end")
    fd = os.open("sp", os.O_RDONLY)
    data = os.lseek(fd, 0, os.SEEK_DATA)
    assert data <= 8 << 20, "SEEK_DATA says %d" % data
    assert os.lseek(fd, data, os.SEEK_HOLE) == (8 << 20) + 3
    os.close(fd)
    run("cp", "--sparse=always", "sp", "sp-2")
    same("sp-2", bytes(8 << 20) + b"end")


@op("writes through a memory map")
def _():
    put("mm")
    with open("mm", "r+b") as f:
        m = mmap.mmap(f.fileno(), 0)
        m[10000:10005] = b"HELLO"
        m[-3:] = b"END"
        m.flush()
        m.close()
    same("mm", BYTES[:10000] + b"HELLO" + BYTES[10005:-3] + b"END")


@op("append, and writes at an offset")
def _():
    put("ap", b"one")
    with open("ap", "ab") as f:
        f.write(b"two")
    fd = os.open("ap", os.O_RDWR)
    assert os.pwrite(fd, b"X", 1) == 1 and os.pread(fd, 3, 0) == b"oXe"
    assert os.pwritev(fd, [b"three", b"four"], 6) == 9
    os.close(fd)
    same("ap", b"oXetwothreefour")


@op("O_TMPFILE")
def _():
    # The share has none, and says so with an error programs go on from.
    refused([errno.EOPNOTSUPP], os.open, ".", os.O_TMPFILE | os.O_RDWR, 0o600)


@op("a big directory")
def _():
    os.mkdir("big")
    want = {"a-name-of-some-length-%05d" % i for i in range(3000)}
    for n in want:
        put("big/" + n, b"")
    assert set(os.listdir("big")) == want
    assert {e.name for e in os.scandir("big") if e.stat().st_size == 0} == want
    shutil.rmtree("big")
    assert not os.path.exists("big")


@op("statfs")
def _():
    assert os.statvfs(".").f_blocks > 0
    run("df", ".")


@op("times, modes and owners")
def _():
    put("md")
    os.utime("md", ns=(1000000000123456789, 1100000000123456789))
    assert os.stat("md").st_mtime_ns // 1000 == 1100000000123456
    run("touch", "md")
    assert os.stat("md").st_mtime > 1100000001
    fd = os.open("md", os.O_RDWR)
    os.utime(fd, (5, 5))
    os.fchmod(fd, 0o4755)
    os.fchown(fd, os.getuid(), os.getgid())
    # A set-uid file cut and written by one who may not keep the bit.
    os.ftruncate(fd, 10)
    os.write(fd, b"y")
    os.close(fd)
    os.chmod("md", 0o640)
    run("chown", "%d:%d" % (os.getuid(), os.getgid()), "md")
    os.symlink("md", "md-link")
    os.utime("md-link", (7, 7), follow_symlinks=False)
    assert stat.S_IMODE(os.stat("md").st_mode) == 0o640
    same("md", b"y" + BYTES[1:10])


def main():
    where, out = sys.argv[1:]
    os.makedirs(where)
    os.chdir(where)
    with open(out, "a", buffering=1) as o:
        for name, f in OPS:
            print("files: %s" % name, flush=True)
            o.write("START %s\n" % name)
            try:
                f()
            except Exception as e:  # noqa: BLE001 - every failure is a result
                o.write("FAIL %s: %s\n" % (name, " ".join(("%s: %s" % (type(e).__name__, e)).split())))
            else:
                o.write("PASS %s\n" % name)
    os.chdir("/")
    shutil.rmtree(where)


if __name__ == "__main__":
    main()
