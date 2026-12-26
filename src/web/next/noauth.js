// ---------- the wall a visitor without the fleet's token gets (SKEIN-1762) ----------
//
// Every /api route asks for the fleet's token, so a browser that has none gets a 401 from all of
// them. Left to `readJson` (boot.js) each 401 is a `null`, and the page would draw what is worse
// than no note: an empty rail and an empty Inbox, insisting there is nothing here. That is what a
// teammate handed the bare `127.0.0.1:7878/` would land on.
//
// Caught once, at `fetch`: a refusal is a property of
// what this browser holds, not of whichever request noticed first, and every caller's own error
// path stays as it was. A wall, not a notice: nothing behind it is real without the token.
//
// **It does not strand the visitor.** The token arrives by opening a `?t=` link —
// in another tab, usually, since that is where the host's `open` lands. So once the wall is up it
// asks again, every couple of seconds and whenever the tab comes back to the front, and the moment
// an answer is not a 401 it reloads: the page comes up as if it had been opened with the token.
//
// The token is not kept by this page: the line names the file it lives in. The browser is given two
// values made from it (`src/apiauth.rs`), and needs both: a cookie no script can read, and the
// page's key below.

// The page's key. The link's answer puts it in the address, after `#`, which no server is sent; it
// is taken from there at once and kept in this address's own storage, so a reload, another tab and
// a bookmark have it, and a server on another port does not.
//
// `fresh` is a key from the address that storage does not hold: nothing was kept before and storage
// refused it, or another key is there and this one has not opened anything yet. Any page can send
// this browser to an address with a made-up key, so it replaces a kept one only once it has worked.
const PAGE_KEY = "skein_page";
const NXKEY = { fresh: "", linked: false, said: false };
const keptKey = () => { try { return localStorage.getItem(PAGE_KEY) || ""; } catch { return ""; } };
const pageKey = () => NXKEY.fresh || keptKey();
function keepKey() {
  try { localStorage.setItem(PAGE_KEY, NXKEY.fresh); NXKEY.fresh = ""; return true; } catch { return false; }
}
{
  const from = /^#k=([0-9a-f]{64})$/.exec(location.hash);
  if (from) {
    NXKEY.fresh = from[1];
    NXKEY.linked = true;
    history.replaceState(null, "", location.pathname);
    if (!keptKey()) keepKey();
  }
}
// The token of a link opened while skein is still starting: the link is not taken then, so it is
// still in the address (`plain_page`, src/bin/skein-server/door.rs). Sent with the one read that is told
// what starts skein again (fence.js, whyLost); the reload once skein is ready trades it as always.
const linkToken = (/[?&]t=([\w-]+)/.exec(location.search) || [])[1] || "";
// The key on a request to skein, as a header.
function keyedInit(init, key) {
  const headers = new Headers((init && init.headers) || {});
  if (key) headers.set("x-skein-page", key);
  return { ...init, headers };
}
// The key in the address, for what the browser asks for by itself and no header can go on: the
// stream, a terminal's socket, a picture, a download. The server reads it on those routes only.
function keyed(url) {
  const key = pageKey();
  return key ? `${url}${url.includes("?") ? "&" : "?"}k=${key}` : url;
}
const nxFetch = window.fetch.bind(window);
const linkInit = (url, init) => (linkToken && url === "/api/fleet/owner" ? { ...init, headers: { authorization: `Bearer ${linkToken}` } } : init);
window.fetch = (url, init) => nxFetch(url, String(url).startsWith("/") ? keyedInit(linkInit(url, init), pageKey()) : init).then(res => {
  if (res.ok && NXKEY.fresh && !keepKey() && !NXKEY.said) {
    NXKEY.said = true;
    notice("This browser does not let skein keep anything for this address, so this tab works until it is reloaded, and then needs the link with the token again.", "warn");
  }
  if (res.status === 401) wallUnauthorised();
  if (res.status === 403 && res.headers.get("x-skein-refused") === "origin") res.clone().text().then(saysWrongAddress);
  return res;
});
// A change refused because this page is open at an address skein does not serve (`refuse_page`,
// `src/bin/skein-server/door.rs`). Every press would meet it, so it is said once, as a notice.
function saysWrongAddress(said) {
  if (!notices.some(n => n.text === said)) notice(said, "warn");
}
const NOAUTH = { up: false, timer: 0, asking: false };
// The same line `apiauth::OPEN_FROM_THE_HOST` gives; the "a visitor with no token" check in
// `tests/ui/next.mjs` holds this page to it.
function wallUnauthorised() {
  if (NOAUTH.up) return;
  NOAUTH.up = true;
  const el = document.createElement("div");
  el.id = "noauth";
  el.setAttribute("role", "alertdialog");
  el.setAttribute("aria-labelledby", "noauth-t");
  el.innerHTML = `<div class="noauth-card">`
    + `<div class="noauth-t" id="noauth-t">This cockpit needs the fleet's token</div>`
    + `<div class="noauth-b">Not a login — one shared secret that keeps the fleet off the network`
    + ` it is reachable on. The page loads without it; nothing behind it does.</div>`
    + `<div class="noauth-h">Open it from the host with the token in the URL, as the install's last`
    + ` words say (<code>xdg-open</code> on Linux). Your browser keeps what it is given`
    + ` afterwards, so this is a one-time step:</div>`
    + `<pre class="noauth-c">open "http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)"</pre>`
    + `<div class="noauth-h">Each address keeps its own, so open <code>${esc(location.origin)}/?t=…</code>, with that`
    + ` token, once at this one, and again if the browser has dropped it, as an iPhone does after a week`
    + ` without a visit.</div>`
    + (NXKEY.linked ? `<div class="noauth-h" id="noauth-linked">The link was opened here and did not take: the`
      + ` token in it is an old one, or this browser is set to keep no cookies for this address.</div>` : "")
    + `<div class="noauth-w" id="noauth-w">Waiting for the token — this page carries on by itself`
    + ` once this browser has it.</div>`
    + `<div class="noauth-b">Sharing a fleet with someone else means sharing that token — it is the`
    + ` whole of the access.</div>`
    + `</div>`;
  document.body.append(el);
  // On a clock: a page with no token has no event stream to be told on; asking is how it learns
  // the token arrived.
  NOAUTH.timer = setInterval(askAgain, 2000);
  window.addEventListener("focus", askAgain);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) askAgain(); });
}
// One cheap authenticated read, through the unwrapped `fetch` so a refusal here does not re-enter
// the wall. Anything but a 401 means this browser is let in now; a network failure means nothing.
async function askAgain() {
  if (!NOAUTH.up || NOAUTH.asking) return;
  NOAUTH.asking = true;
  try {
    // The kept key, which another tab may have replaced, before the one this page came with.
    const r = await nxFetch("/api/repos", keyedInit({ headers: { accept: "application/json" } }, keptKey() || NXKEY.fresh));
    if (r.status !== 401) {
      clearInterval(NOAUTH.timer);
      const w = document.getElementById("noauth-w");
      if (w) w.textContent = "The token is here — opening the cockpit…";
      location.reload();
      return;
    }
  } catch { /* the server is away; the next tick asks again */ }
  NOAUTH.asking = false;
}
