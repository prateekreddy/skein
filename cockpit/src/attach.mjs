// Attaching files to a box's agent at /next (SKEIN-1721): the words and the handover, as leaf
// functions. The uploading and the terminal are src/web/next/box-attach.js.

// Where a slow attach's time actually went, as a clause to hang off what the page says. Empty when
// it was quick (under `slowMs`), because a number nobody was waiting on is noise.
//
// `waited` is the browser's clock, from just before the request to the parsed reply, which counts
// time the request spent queued in the browser before it was sent; `served` is the server's own
// (`ms.total` on the upload's answer), which starts when its handler does. Only the gap between
// them says which end held it (SKEIN-269). `served < 0` means the server sent no clock at all, and
// then the honest thing is to report the wait and claim nothing about where it went.
export function attachWaitWord(waited, served, slowMs) {
  if (!(waited >= slowMs)) return "";
  const s = n => (n / 1000).toFixed(1) + "s";
  if (!(served >= 0)) return ` — ${s(waited)}, and this skein does not say where it went`;
  return served * 2 < waited
    ? ` — ${s(waited)}, of which the box took ${s(served)}: the rest went before the request left this browser`
    : ` — ${s(waited)}, and ${s(served)} of it was the box`;
}

// What is handed to the terminal for the in-box `paths` the server returned for one drop. Each
// attached folder collapses to its directory, since one path beats three hundred and the agent can
// list it itself; loose files are named one by one. Derived from the server's paths (it sanitises
// names), never the local ones, so what is handed over is exactly what exists in the box.
//
// `text` is the paths, space-separated; `paste` is what the terminal is sent: a bracketed paste,
// because Claude Code only recognises an image path that arrives as a paste (that is what makes it
// an inline [Image #N]) and Codex reads it as a file reference, then the separating space as a
// keystroke AFTER the closing marker, since inside the paste it would be part of the path. Never a
// newline: an attach does not decide the reader has finished typing.
export function attachHandover(paths) {
  const list = (paths || []).filter(Boolean);
  const dir = list.length ? list[0].split("/").slice(0, 3).join("/") : "";
  const dirs = new Set(), loose = [];
  for (const p of list) {
    const rest = dir && p.startsWith(dir + "/") ? p.slice(dir.length + 1) : "";
    if (rest.includes("/")) dirs.add(dir + "/" + rest.split("/")[0]); else loose.push(p);
  }
  const text = [...dirs, ...loose].join(" ");
  return { text, paste: text ? `\x1b[200~${text}\x1b[201~ ` : "" };
}
