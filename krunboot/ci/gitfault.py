"""A git remote for the VM's first install that accepts and then says nothing, for a while.

    python3 krunboot/ci/gitfault.py ADDRESS PORT STALLS UPSTREAM

It listens on ADDRESS:PORT and speaks git's smart HTTP by passing each request on to UPSTREAM
(https://github.com) and the answer back. The first STALLS requests it accepts get nothing: the
connection stays open and not a byte comes back, the remote a first install must not wait on for
ever (SKEIN-2034). Each request is logged on stdout: `stalled N` or `passed METHOD PATH STATUS`.
"""

import http.server
import sys
import threading
import time
import urllib.error
import urllib.request

PASSED_ON = ("Content-Type", "Accept", "Git-Protocol", "Content-Encoding", "User-Agent")
RETURNED = ("Content-Type", "Content-Encoding", "Cache-Control", "Expires", "Pragma")


def serve(address, port, stalls, upstream):
    lock = threading.Lock()
    seen = [0]

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def handle_one(self, method):
            with lock:
                seen[0] += 1
                n = seen[0]
            if n <= stalls:
                print(f"stalled {n}", flush=True)
                time.sleep(24 * 3600)
                return
            body = None
            if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
                parts = []
                while True:
                    size = int(self.rfile.readline().split(b";")[0].strip(), 16)
                    if size == 0:
                        self.rfile.readline()
                        break
                    parts.append(self.rfile.read(size))
                    self.rfile.readline()
                body = b"".join(parts)
            elif self.headers.get("Content-Length"):
                body = self.rfile.read(int(self.headers["Content-Length"]))
            req = urllib.request.Request(upstream + self.path, data=body, method=method)
            for h in PASSED_ON:
                if self.headers.get(h):
                    req.add_header(h, self.headers[h])
            # Streamed back as it arrives, in chunks: a pack held until it had all come would be a
            # silence of this server's own making.
            try:
                r = urllib.request.urlopen(req, timeout=120)
            except urllib.error.HTTPError as e:
                r = e
            print(f"passed {method} {self.path} {r.status}", flush=True)
            self.send_response(r.status)
            for h in RETURNED:
                if r.headers.get(h):
                    self.send_header(h, r.headers[h])
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            while True:
                data = r.read1(65536)
                if not data:
                    break
                self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))
            self.wfile.write(b"0\r\n\r\n")
            r.close()

        def do_GET(self):
            self.handle_one("GET")

        def do_POST(self):
            self.handle_one("POST")

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer((address, port), Handler)
    server.daemon_threads = True
    server.serve_forever()


if __name__ == "__main__":
    if len(sys.argv) != 5:
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    serve(sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4].rstrip("/"))
