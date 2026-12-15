import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { hostLine, hostSays, HOST_ADDRESS } from "../src/hostfloor.mjs";

// What would make these fail: the credential spelt anywhere but the host's own file, a body quoted
// so a shell expands or splits it, the page's origin used in place of the Mac's address.
test("the line sends the request with the host's credential, read on the Mac", () => {
  const line = hostLine("DELETE", "/api/repos/web", { name: "web" });
  assert.equal(
    line,
    `curl -sS -X DELETE -H "Authorization: Bearer $(cat ~/.skein/private/host-token)" -H 'Content-Type: application/json' -d '{"name":"web"}' '${HOST_ADDRESS}/api/repos/web'`,
  );
  assert.equal(
    hostLine("DELETE", "/api/sync/connections/plane/token"),
    `curl -sS -X DELETE -H "Authorization: Bearer $(cat ~/.skein/private/host-token)" '${HOST_ADDRESS}/api/sync/connections/plane/token'`,
  );
});

test("a body is one shell word whatever it holds", () => {
  const body = { name: "it's $(rm -rf ~) `x` \"y\"" };
  const line = hostLine("POST", "/api/boxes/a/destroy", body);
  const quoted = line.slice(line.indexOf(" -d ") + 4, line.lastIndexOf(" '"));
  const said = execFileSync("sh", ["-c", `printf %s ${quoted}`], { encoding: "utf8" });
  assert.deepEqual(JSON.parse(said), body);
});

test("the page says where it is done", () => {
  assert.equal(
    hostSays("Removing a repo"),
    "Removing a repo is done from your Mac's terminal, not the cockpit. Run this there:",
  );
});
