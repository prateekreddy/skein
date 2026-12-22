"""Take credentials out of the log files in a directory, in place, before CI keeps them.

    python3 krunboot/ci/scrub.py DIR

What a fleet's boot writes can name a credential: a URL carrying a token, an `Authorization:`
header, a login's JSON. Each match below is replaced with `[redacted]`, and so are the made-up
secrets the migrate fixture plants (`sbxmove.SECRETS`). It exits 1 if one of those is still in a
file afterwards, which would mean a pattern here missed a form the fixture writes.
"""

import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sbxmove import SECRETS  # noqa: E402

PATTERNS = [
    # GitHub's tokens, classic and fine-grained.
    rb"\bgh[opsur]_[A-Za-z0-9]{20,}",
    rb"\bgithub_pat_[A-Za-z0-9_]{20,}",
    # Anthropic's keys and Claude's OAuth tokens.
    rb"\bsk-ant-[A-Za-z0-9_-]{10,}",
    # A credential in a URL, as user:secret before the host.
    rb"(?<=://)[^/\s:@]+:[^/\s@]+(?=@)",
    # Headers and key = value forms that name what they hold.
    rb"(?i)(authorization|proxy-authorization)\s*:\s*\S+(\s+\S+)?",
    rb'(?i)"?(access_?token|refresh_?token|token|password|secret|api_?key)"?\s*[:=]\s*"?[^"\s,}]+',
    # AWS access keys.
    rb"\bAKIA[0-9A-Z]{16}\b",
]


def scrub(data: bytes) -> bytes:
    for secret in SECRETS:
        data = data.replace(secret, b"[redacted]")
    for pattern in PATTERNS:
        data = re.sub(pattern, b"[redacted]", data)
    return data


def main(argv):
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    left = []
    files = 0
    for top, _, names in os.walk(argv[1]):
        for name in names:
            path = os.path.join(top, name)
            with open(path, "rb") as f:
                data = f.read()
            clean = scrub(data)
            if clean != data:
                with open(path, "wb") as f:
                    f.write(clean)
            files += 1
            left += [path for s in SECRETS if s in clean]
    for path in left:
        print(f"scrub: a planted secret is still in {path}", file=sys.stderr)
    print(f"scrub: {files} file(s) in {argv[1]} scrubbed")
    return 1 if left else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
