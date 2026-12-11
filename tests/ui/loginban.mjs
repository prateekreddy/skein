// The login terminal at /next (SKEIN-212, SKEIN-1725): the one-click repair of the fleet's login.
//
// The owner's ask, verbatim: "there should be a popup that this happened and ask me to login.
// There should be an easy way to do it. I just click something, a session opens I login there and
// then it closes and everything else starts working."
//
// On /next the "popup" is an Inbox item (`loginItems`, cockpit/src/login.mjs, and its browser half
// is in next-inbox.mjs), and the "something" opens login.js's terminal. These are that terminal's
// contracts, against its real functions lifted out of next.html and the real module behind them:
//   * a press opens a socket onto exactly GET /api/login/:runtime/terminal, and a second press while
//     one is open opens nothing;
//   * the server's text frames are its voice: the coaching line is shown and never reported as an
//     outcome, and the last other sentence is;
//   * the socket CLOSING is the end of the flow: the surface goes, and whoever opened it is told
//     once, with what the server last said, to read health again;
//   * Close ends it even when the socket never says it closed.
//
// The updateVerdict half at the end is the old page's (index.html) until Settings → Update moves.
//
//   node tests/ui/loginban.mjs
import { grab, harness, nextPage, pure, stubDom } from "./lift.mjs";

const t = harness();

// The page's world, stubbed down to what login.js touches. `quiet` is a socket whose close() says
// nothing, as one that never opened may not.
function world({ quiet = false } = {}) {
  const { reg, document } = stubDom(["loginterm", "loginterm-host", "loginterm-close"]);
  reg.get("loginterm").hidden = true;
  const sockets = [];
  class WebSocket {
    constructor(url) { this.url = url; this.readyState = 1; this.sent = []; sockets.push(this); }
    send(d) { this.sent.push(d); }
    close() { this.readyState = 3; if (!quiet && this.onclose) this.onclose(); }
  }
  const terms = [];
  class Terminal {
    constructor() { this.cols = 80; this.rows = 24; this.written = []; this.disposed = false; terms.push(this); }
    loadAddon() {} open() {} write(d) { this.written.push(d); } dispose() { this.disposed = true; } focus() {}
    onData() {} onResize() {}
  }
  const FitAddon = { FitAddon: class { fit() {} } };
  const location = { protocol: "http:", host: "cockpit.test" };
  const requestAnimationFrame = f => f();
  reg.get("loginterm-close").addEventListener = () => {};
  const src = `
    ${pure("login")}
    ${grab("LG", nextPage)}
    ${grab("lgShell", nextPage)}
    ${grab("lgHost", nextPage)}
    ${grab("openLogin", nextPage)}
    ${grab("closeLogin", nextPage)}
    return { openLogin, closeLogin, LG };
  `;
  const made = new Function("document", "Terminal", "FitAddon", "WebSocket", "location", "requestAnimationFrame", src)(
    document, Terminal, FitAddon, WebSocket, location, requestAnimationFrame);
  return { ...made, reg, sockets, terms };
}

// --- the press targets exactly the server's login route, once -----------------------------------
{
  const w = world();
  w.openLogin("claude", () => {});
  t.check("the socket the press opens goes to the login route",
    w.sockets.map(s => s.url), ["ws://cockpit.test/api/login/claude/terminal"]);
  t.check("opening shows the terminal", w.reg.get("loginterm").hidden, false);
  w.openLogin("claude", () => {});
  t.check("a second press while one is open opens nothing", w.sockets.length, 1);
}
{
  const w = world();
  w.openLogin("code x", () => {});
  t.check("the runtime is encoded into the path", w.sockets[0].url, "ws://cockpit.test/api/login/code%20x/terminal");
}

// --- the close ends the flow, and the caller hears the server's last sentence --------------------
{
  const w = world();
  const told = [];
  w.openLogin("claude", said => told.push(said));
  const ws = w.sockets[0];
  ws.onmessage({ data: "skein: type /login once it starts, then /exit — `setup-token` returns a token\r\n" });
  ws.onmessage({ data: new Uint8Array([104, 105]).buffer });
  ws.onmessage({ data: "skein: every new box inherits this claude login, and 3 existing box(es) now hold it: a, b, c\r\n" });
  t.check("every frame is written to the terminal, the server's voice included", w.terms[0].written.length, 3);
  ws.onclose();
  t.check("closing the socket closes the surface", w.reg.get("loginterm").hidden, true);
  t.check("the terminal is let go", w.terms[0].disposed, true);
  t.check("the caller is told once, with the server's last sentence",
    told, ["every new box inherits this claude login, and 3 existing box(es) now hold it: a, b, c"]);
  ws.onclose();
  t.check("a second close tells nobody again", told.length, 1);
  w.openLogin("claude", () => {});
  t.check("and a new press opens a new terminal", w.sockets.length, 2);
}
{
  const w = world();
  const told = [];
  w.openLogin("claude", said => told.push(said));
  w.sockets[0].onmessage({ data: "skein: type /login once it starts, then /exit\r\n" });
  w.closeLogin();
  t.check("a login abandoned after the coaching reports no outcome, not the instruction", told, [""]);
}

// --- Close ends it even when the socket never says so -------------------------------------------
{
  const w = world({ quiet: true });
  const told = [];
  w.openLogin("claude", said => told.push(said));
  w.closeLogin();
  t.check("Close takes the terminal down without the socket's word", w.reg.get("loginterm").hidden, true);
  t.check("and the caller is told", told, [""]);
  t.check("and the next press opens again", (w.openLogin("claude", () => {}), w.sockets.length), 2);
}

// --- and NOT KNOWING is not BEING BEHIND (the old page's Settings → Update) -----------------------
//
// The one way this pane could lie, and the cheapest to get wrong: the remote is empty whenever
// GitHub has not been asked yet, could not be reached, or refused. A verdict that read those as an
// update would light the button on a fleet that is current, and somebody who pressed it would
// rebuild for nothing and learn to ignore the light.
{
  const updateVerdict = new Function(`${grab("updateVerdict")}; return updateVerdict;`)();
  const said = u => updateVerdict(u)[1];
  t.check("an unanswered check says so rather than claiming an update",
    /could not ask GitHub/.test(said({ running: "abc", source: "abc", remote: "", why: "timed out" })), true);
  t.check("a fleet with no checkout says THAT, rather than comparing against nothing",
    /no checkout/.test(said({ running: "abc", source: "", remote: "def" })), true);
  t.check("current is stated plainly",
    said({ running: "abc1234", source: "abc1234", remote: "abc1234" }), "this is the newest skein");
  t.check("and a real difference is an update",
    /newer skein is on GitHub/.test(said({ running: "abc", source: "abc", remote: "def", behind: true })), true);
  // The rarer one, and it must not be phrased as the common one: the binary is not the checkout.
  t.check("a binary that is not its checkout is a DIFFERENT sentence from being behind",
    /not the checkout/.test(said({ running: "abc", source: "def", remote: "def", unbuilt: true })), true);
}

t.done();
