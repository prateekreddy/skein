// The fake GitHub the suites point `SKEIN_GITHUB_API` at.
//
// It exists because the client changed, not because the tests wanted rewriting: skein used to shell
// out to `gh`, so the stub was a shell script on `$PATH`. It reads the API now, so the stub is an
// API — and the tests gained something in the move, because what they assert is the request that
// actually goes out. `github::api_base` (src/github.rs) reads `SKEIN_GITHUB_API` before it
// falls back to the real api.github.com, which is the seam every suite here stands one of these up
// on; a suite that does not is a suite that asks the real GitHub about the owner's own repository
// (UI-3).
//
// Four copies grew: `review.mjs`, `actfail.mjs`, `connections.mjs` — the last two byte-identical —
// and `updatepane.mjs`. What differed was the routes; the plumbing under them (collect the body,
// strip the query, JSON or text back, 404 with the path that had no stub, listen on :0 and report
// which port that turned out to be) was the same four times.
import http from "node:http";

/**
 * An HTTP server answering `route`, listening on a port the kernel chose.
 *
 * `route({url, body, req, send})` answers by calling `send(code, payload, type)` and returning
 * something truthy; anything else falls through to a 404 that names the path, so an unstubbed route
 * shows up as itself rather than as a hang or an empty answer.
 *
 * Awaited, because `listen` is asynchronous and `address()` is null until it has happened.
 */
export function stub(route) {
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", c => { body += c; });
    req.on("end", () => {
      // Returns `true` so a route can answer and say it answered in one `return send(...)`.
      const send = (code, payload, type = "application/json") => {
        res.writeHead(code, { "Content-Type": type });
        res.end(typeof payload === "string" ? payload : JSON.stringify(payload));
        return true;
      };
      const url = req.url.split("?")[0];
      if (route({ url, body, req, send })) return;
      send(404, { message: `no stub for ${url}` });
    });
  });
  return new Promise(resolve => {
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolve({ url: `http://127.0.0.1:${port}`, close: () => server.close() });
    });
  });
}
