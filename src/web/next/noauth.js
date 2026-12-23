// ---------- the wall a visitor without the fleet's token gets (SKEIN-1762) ----------
//
// Every /api route asks for the fleet's token, so a browser that has none gets a 401 from all of
// them. Left to `readJson` (boot.js) each 401 is a `null`, and the page would draw what is worse
// than no note: an empty rail and an empty Inbox, insisting there is nothing here. That is what a
// teammate handed the bare `127.0.0.1:7878/` would land on.
//
// Caught once, at `fetch`: a refusal is a property of
// the page's credentials, not of whichever request noticed first, and every caller's own error
// path stays as it was. A wall, not a notice: nothing behind it is real without the token.
//
// **It does not strand the visitor.** The token arrives as a cookie, set by opening a `?t=` link —
// in another tab, usually, since that is where the host's `open` lands. So once the wall is up it
// asks again, every couple of seconds and whenever the tab comes back to the front, and the moment
// an answer is not a 401 it reloads: the page comes up as if it had been opened with the token.
//
// The token is never in this page: the line names the file it lives in, and the cookie that
// carries it is `HttpOnly`, so no script here could read it back if it tried.
const nxFetch = window.fetch.bind(window);
window.fetch = (...args) => nxFetch(...args).then(res => {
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
    + ` words say (<code>xdg-open</code> on Linux). Your browser keeps it in a cookie`
    + ` afterwards, so this is a one-time step:</div>`
    + `<pre class="noauth-c">open "http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)"</pre>`
    + `<div class="noauth-w" id="noauth-w">Waiting for the token — this page carries on by itself`
    + ` once this browser has it.</div>`
    + `<div class="noauth-b">Sharing a fleet with someone else means sharing that token — it is the`
    + ` whole of the access.</div>`
    + `</div>`;
  document.body.append(el);
  // poll-check: a page with no token has no event stream to be told on; asking is how it learns
  // the token arrived.
  NOAUTH.timer = setInterval(askAgain, 2000);
  window.addEventListener("focus", askAgain);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) askAgain(); });
}
// One cheap authenticated read, through the unwrapped `fetch` so a refusal here does not re-enter
// the wall. Anything but a 401 means the cookie is there now; a network failure means nothing.
async function askAgain() {
  if (!NOAUTH.up || NOAUTH.asking) return;
  NOAUTH.asking = true;
  try {
    const r = await nxFetch("/api/repos", { headers: { accept: "application/json" } });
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
