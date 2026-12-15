import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  fleetForgetTunnel, fleetForgetTunnelWatched, fleetJoinTunnel, fleetJoinTunnelSaid, fleetTunnelOpened, fleetTunnelPrompt,
  fleetTunnelRow, fleetTunnelWaiting,
} from "../src/fleetset.mjs";

const line = "ssh '-N' '-L' '127.0.0.1:41900:127.0.0.1:7879' '-p' '22' '--' 'agent@mini-01.example.net'";
const tunnel = { command: line, why: "mini-01 is reached through SSH", if_declined: "nothing is sent there", warden_said: "the host warden is not answering" };

test("a join that needs a tunnel first carries the line exactly as the server built it", () => {
  // Fails if the command is rebuilt or trimmed on the page, if any 409 is read as a tunnel, or if
  // a refusal that is not one (a 502 from the other machine) is.
  const p = fleetJoinTunnel(409, JSON.stringify({ error: "not open yet", tunnel }));
  assert.equal(p.command, line);
  assert.equal(p.why, tunnel.why);
  assert.equal(p.ifDeclined, tunnel.if_declined);
  assert.equal(p.wardenSaid, tunnel.warden_said);
  assert.equal(fleetJoinTunnel(409, JSON.stringify({ error: "x" })), null);
  assert.equal(fleetJoinTunnel(502, JSON.stringify({ error: "x", tunnel })), null);
  assert.equal(fleetJoinTunnel(409, "not json"), null);
  assert.equal(fleetTunnelPrompt({ command: "" }), null);
});

test("the page waits for the tunnel until the server says it answers", () => {
  // Fails if anything but `up: true` ends the wait, which would send the join into a tunnel that
  // is not there.
  assert.equal(fleetTunnelWaiting({ up: true }).done, true);
  assert.equal(fleetTunnelWaiting({ up: false, said: "nothing answered" }).done, false);
  assert.equal(fleetTunnelWaiting({ up: "true" }).done, false);
  assert.match(fleetTunnelWaiting({}).said, /terminal on this Mac/);
});

test("a paired machine's tunnel says up or down, and down offers the line", () => {
  // Fails if a down tunnel offers no line, an up one offers one, or the name is lost.
  const down = fleetTunnelRow({ name: "mini-01", address: "ssh://agent@mini-01.example.net", up: false, tunnel });
  assert.notEqual(down.tone, "bad", "a tunnel nobody opened is shown as a fault (SKEIN-452)");
  assert.match(down.text, /mini-01: the SSH tunnel \(ssh:\/\/agent@mini-01\.example\.net\) is not up/);
  assert.equal(down.prompt.command, line);
  const up = fleetTunnelRow({ name: "mini-01", up: true, tunnel });
  assert.equal(up.tone, "ok");
  assert.equal(up.prompt, null);
});

test("opening a tunnel says up, yours to run with what the warden said, or the refusal", () => {
  // Fails if a prompt is read as success, the warden's reason is dropped, or a refusal loses its
  // sentence.
  assert.equal(fleetTunnelOpened(200, JSON.stringify({ up: true })).tone, "ok");
  const yours = fleetTunnelOpened(200, JSON.stringify({ up: false, tunnel }));
  assert.equal(yours.prompt.command, line);
  assert.match(yours.said, /yours to run\. The warden said: the host warden is not answering/);
  const no = fleetTunnelOpened(502, JSON.stringify({ error: "nothing answered through it" }));
  assert.equal(no.said, "Not opened: nothing answered through it");
  assert.equal(no.prompt, null);
});

test("a declined tunnel line is an offer, not a fault (SKEIN-452)", () => {
  // Fails if any surface that hands the person the ssh line, or shows what declining it left, says
  // so in red: the down row, the warden handing the line over, the join's lead, and the forget's
  // still-running ssh. A tunnel whose fate is not known stays red, because that is not a decline.
  assert.notEqual(fleetTunnelRow({ name: "mini-01", up: false, tunnel }).tone, "bad", "the down row");
  assert.notEqual(fleetTunnelOpened(200, JSON.stringify({ up: false, tunnel })).tone, "bad", "the warden handing over the line");
  assert.notEqual(fleetJoinTunnelSaid().tone, "bad", "the join's lead");
  assert.match(fleetJoinTunnelSaid().said, /Run this in a terminal on this Mac:$/);
  const forgot = fleetForgetTunnel({ tunnel: { ended: false, prompt: tunnel } });
  assert.equal(forgot.prompt.command, line);
  assert.notEqual(forgot.tone, "bad", "the forget's still-running ssh");
  assert.equal(fleetForgetTunnel({ tunnel: {} }).tone, "bad", "not knowing is still not a decline");
  assert.equal(fleetForgetTunnel({}), null);
});

test("a forgotten machine's ssh is watched until nothing answers through it (SKEIN-1515)", () => {
  // Fails if the line is offered with nowhere to look, if anything but `held: false` ends the wait
  // (an ssh that cannot reach the machine still holds the port, so `up: false` alone would say an
  // ssh ended that is still running), or if an ending the server saw loses what it saw.
  const forgot = fleetForgetTunnel({ tunnel: { ended: false, prompt: tunnel, address: "ssh://agent@mini-01.example.net", local_port: 41900 } });
  assert.deepEqual(forgot.watch, { address: "ssh://agent@mini-01.example.net", local_port: 41900 });
  assert.match(forgot.said, /this page notices when it has ended:$/);
  assert.equal(fleetForgetTunnelWatched({ up: true, held: true }).done, false);
  assert.equal(fleetForgetTunnelWatched({ up: false, held: true }).done, false, "an ssh to an impostor still runs");
  assert.equal(fleetForgetTunnelWatched({}).done, false);
  assert.equal(fleetForgetTunnelWatched(null).done, false);
  const gone = fleetForgetTunnelWatched({ up: false, held: false, said: "refused" });
  assert.equal(gone.done, true);
  assert.equal(gone.tone, "ok");
  const ended = fleetForgetTunnel({ tunnel: { ended: true, said: "nothing holds 127.0.0.1:41900 for the tunnel to mini-01 any more" } });
  assert.equal(ended.said, "Its tunnel is closed: nothing holds 127.0.0.1:41900 for the tunnel to mini-01 any more.");
});
