// The host terminal's floor, as the cockpit shows it (SKEIN-1944, owner answer Q6a).
//
// Deleting and removing a stored key are the host terminal's: the server refuses them to the
// cockpit's credential (`apiauth::host_floor`) and takes them from the host's own, which lives in
// `~/.skein/private/host-token` on the Mac and is never given to the page. So where the page used to
// press the button it now shows the request to send from the Mac instead, whole and copyable, the
// way it shows every other line the person runs on the host. Nothing here sends anything.
//
// The address is the one the cockpit's own way in uses from the host (`apiauth::OPEN_FROM_THE_HOST`),
// not the page's origin: a page opened over a tailnet has an origin the Mac's own terminal may not
// reach, and 127.0.0.1:7878 is what the install publishes on the Mac.

/** Where the Mac reaches skein's server. */
export const HOST_ADDRESS = "http://127.0.0.1:7878";

/** The credential, read from the Mac's disk by the shell that runs the line. */
export const HOST_CREDENTIAL = "Authorization: Bearer $(cat ~/.skein/private/host-token)";

/** One word or string, single-quoted for a POSIX shell, so nothing in it is expanded. */
function shQuote(s) {
  return `'${String(s).replace(/'/g, `'\\''`)}'`;
}

/**
 * The `curl` line that sends `method path` with `body` (any JSON value, or undefined for none) from
 * the Mac with the host's credential. `path` is sent as given, so its segments are encoded by the
 * caller, as they are for the page's own `fetch`.
 */
export function hostLine(method, path, body) {
  const parts = ["curl -sS -X", method, `-H "${HOST_CREDENTIAL}"`];
  if (body !== undefined) {
    parts.push("-H 'Content-Type: application/json'", "-d", shQuote(JSON.stringify(body)));
  }
  parts.push(shQuote(HOST_ADDRESS + path));
  return parts.join(" ");
}

/** What the page says above the line: `what` is the act, as a sentence's subject. */
export function hostSays(what) {
  return `${what} is done from your Mac's terminal, not the cockpit. Run this there:`;
}
