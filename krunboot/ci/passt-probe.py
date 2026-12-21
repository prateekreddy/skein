#!/usr/bin/env python3
"""Does passt answer a guest? Connects to passt's socket as a VMM would and sends one DHCP
discover in qemu's stream framing (a 4-byte big-endian length, then the Ethernet frame), then
prints whatever comes back within a few seconds.

    passt-probe.py SOCKET
"""
import socket
import struct
import sys
import time

MAC = bytes([0x5A, 0x94, 0xEF, 0xE4, 0x0C, 0xEE])


def csum(b):
    if len(b) % 2:
        b += b"\0"
    s = sum(struct.unpack("!%dH" % (len(b) // 2), b))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return ~s & 0xFFFF


bootp = struct.pack("!BBBBIHH4s4s4s4s16s64s128s", 1, 1, 6, 0, 0x1234ABCD, 0, 0x8000,
                    b"\0" * 4, b"\0" * 4, b"\0" * 4, b"\0" * 4, MAC + b"\0" * 10, b"", b"")
bootp += bytes([0x63, 0x82, 0x53, 0x63, 53, 1, 1, 255])
udp = struct.pack("!HHHH", 68, 67, 8 + len(bootp), 0) + bootp
ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(udp), 0, 0, 64, 17, 0, b"\0" * 4, b"\xff" * 4)
ip = ip[:10] + struct.pack("!H", csum(ip)) + ip[12:]
frame = b"\xff" * 6 + MAC + b"\x08\x00" + ip + udp

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(sys.argv[1])
s.sendall(struct.pack("!I", len(frame)) + frame)
print("passt-probe: sent a DHCP discover of %d bytes" % len(frame))
s.settimeout(1)
got = b""
end = time.monotonic() + 5
while time.monotonic() < end:
    try:
        b = s.recv(65536)
    except socket.timeout:
        continue
    if not b:
        print("passt-probe: passt closed the connection")
        break
    got += b
print("passt-probe: %d bytes back%s" % (len(got), (": " + got[:64].hex()) if got else ""))
sys.exit(0 if got else 1)
