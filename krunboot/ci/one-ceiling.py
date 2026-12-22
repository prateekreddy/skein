#!/usr/bin/env python3
"""A box the booted VM's own cockpit starts shares one ceiling with its containers (SKEIN-2020).

    python3 krunboot/ci/one-ceiling.py

From the host, through the cockpit's API on 127.0.0.1:7878 and nothing else: it adds a repo that
lives only on the fleet, makes a box of it, starts a container from the box's own shell (the
terminal's WebSocket, as the cockpit's page does), and then reads Health's memory line. That line is
`fleet::boxes_tree` and the cgroup tree, read in the VM: it says one ceiling on agent's skein.slice
only when skein-server runs under agent's user manager, names the boxes it finds under
skein-boxes.service, and names those with a container in their own slice of
skein-containers.slice. The image's Docker is rootless, so a server outside the manager is said
there as a fault instead, and this fails on it.

The token is the cockpit's own, on the volume the host shares with the VM. Standard library only.
"""

import base64
import json
import os
import re
import socket
import sys
import time
import urllib.request

HOST, PORT = "127.0.0.1", 7878
REPO, BOX = "ceiling", "ceiling-one"
TOKEN = open(os.path.expanduser("~/.skein/private/api-token")).read().strip()


def api(method, path, body=None):
    req = urllib.request.Request(
        "http://%s:%d%s" % (HOST, PORT, path),
        data=None if body is None else json.dumps(body).encode(),
        method=method,
        headers={"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def memory_line():
    code, body = api("GET", "/api/health")
    if code != 200:
        sys.exit("GET /api/health answered %d: %s" % (code, body[:400]))
    return json.loads(body)["memory"]["detail"]


def frame(payload, opcode=2):
    """One masked client frame, as RFC 6455 asks of a client."""
    head = bytes([0x80 | opcode])
    n = len(payload)
    if n < 126:
        head += bytes([0x80 | n])
    elif n < 65536:
        head += bytes([0x80 | 126]) + n.to_bytes(2, "big")
    else:
        head += bytes([0x80 | 127]) + n.to_bytes(8, "big")
    mask = os.urandom(4)
    return head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload))


def in_the_box_shell(command, until, seconds):
    """Type `command` into the box's shell and return what the terminal said once `until` matches."""
    s = socket.create_connection((HOST, PORT), timeout=10)
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall(
        (
            "GET /api/boxes/%s/terminal?shell=1 HTTP/1.1\r\nHost: %s:%d\r\nUpgrade: websocket\r\n"
            "Connection: Upgrade\r\nSec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n"
            "Authorization: Bearer %s\r\n\r\n" % (BOX, HOST, PORT, key, TOKEN)
        ).encode()
    )
    buf = b""
    while b"\r\n\r\n" not in buf:
        got = s.recv(4096)
        if not got:
            sys.exit("the terminal closed before it answered: %r" % buf)
        buf += got
    head, buf = buf.split(b"\r\n\r\n", 1)
    if b" 101 " not in head.split(b"\r\n")[0]:
        sys.exit("the terminal refused: %s" % head.decode(errors="replace"))
    said, typed, end = "", False, time.time() + seconds
    s.settimeout(2)
    while time.time() < end:
        while len(buf) >= 2:
            op, n, at = buf[0] & 0x0F, buf[1] & 0x7F, 2
            if n == 126:
                if len(buf) < 4:
                    break
                n, at = int.from_bytes(buf[2:4], "big"), 4
            elif n == 127:
                if len(buf) < 10:
                    break
                n, at = int.from_bytes(buf[2:10], "big"), 10
            if len(buf) < at + n:
                break
            payload, buf = buf[at : at + n], buf[at + n :]
            if op == 8:
                sys.exit("the terminal closed: %r\n%s" % (payload, said[-2000:]))
            if op == 9:
                s.sendall(frame(payload, 10))
            if op in (1, 2):
                said += payload.decode(errors="replace")
        if re.search(until, said):
            s.close()
            return said
        # Once the shell has said something, so the keys reach a shell rather than the attach.
        if not typed and said.strip() and time.time() > end - seconds + 5:
            s.sendall(frame((command + "\r").encode()))
            typed = True
        try:
            got = s.recv(65536)
        except socket.timeout:
            continue
        if not got:
            break
        buf += got
    sys.exit("the box's shell did not say %r in %d s:\n%s" % (until, seconds, said[-3000:]))


said = memory_line()
print("the memory line, before any box: %s" % said)
if "share one ceiling, on agent's skein.slice" not in said:
    sys.exit("skein does not put this VM's boxes under one ceiling with their containers")

code, body = api("POST", "/api/repos", {"local": {"name": REPO, "start": "empty"}})
print("POST /api/repos: %d %s" % (code, body[:300]))
if code != 200:
    sys.exit("the repo could not be added")
code, body = api("POST", "/api/boxes/%s/create" % BOX, {"repo": REPO})
print("POST /api/boxes/%s/create: %d %s" % (BOX, code, body[:300]))
if code != 202:
    sys.exit("the box could not be made")
act, end = json.loads(body)["id"], time.time() + 1200
while True:
    code, body = api("GET", "/api/acts/%s" % act)
    look = json.loads(body) if code == 200 else {}
    if look.get("state") == "ended":
        print("the box's start ended with %s:\n%s" % (look.get("code"), look.get("output", "")[-3000:]))
        if look.get("code") != 0:
            sys.exit("the box did not start")
        break
    if time.time() > end:
        sys.exit("the box's start had not ended in 1200 s: %s" % body[-2000:])
    time.sleep(5)

shell = in_the_box_shell(
    "docker run -d --name ceiling-hold alpine sleep 900 >/dev/null; echo \"hold=$?\"",
    r"hold=\d+",
    600,
)
held = re.search(r"hold=(\d+)", shell).group(1)
print("the box's docker run: hold=%s" % held)
if held != "0":
    sys.exit("the box's container did not start:\n%s" % shell[-3000:])

end = time.time() + 120
while True:
    said = memory_line()
    if re.search(r"where these run: [^;]*\b%s\b" % BOX, said) and re.search(
        r"with containers beside them: .*\b%s\b" % BOX, said
    ):
        print("the memory line, with the box: %s" % said)
        break
    if time.time() > end:
        sys.exit("skein does not find %s and its container under skein.slice: %s" % (BOX, said))
    time.sleep(5)
