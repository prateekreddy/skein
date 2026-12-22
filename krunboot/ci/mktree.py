#!/usr/bin/env python3
"""mktree.py DIR N: N files of 1 to 8 KiB in a tree of nested directories, the same bytes every run."""
import hashlib
import os
import sys

root, n = sys.argv[1], int(sys.argv[2])
for i in range(n):
    d = os.path.join(root, "d%02d" % (i % 37), "e%02d" % (i // 37 % 23))
    os.makedirs(d, exist_ok=True)
    seed = hashlib.sha256(b"%d" % i).digest()
    size = 1024 + (seed[0] << 5)
    data = (seed * (size // len(seed) + 1))[:size]
    with open(os.path.join(d, "f%06d.txt" % i), "wb") as f:
        f.write(data)
