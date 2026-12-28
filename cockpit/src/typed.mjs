// What of an address being typed may be kept over a reload (src/web/next/typed.js).

// `text` where it is an address that can hold no credential, else "": a git, web or SSH address whose
// host is plain, with a user's name before it for SSH alone, and no query. `https://<token>@host` is
// how a git URL carries a token, and one still being typed reads as a host with no dot, so a host is
// taken only with a dot in it, or as `localhost`.
export function keptAddress(text) {
  const t = String(text || "").trim();
  const host = "(?:localhost|[A-Za-z0-9-]+(?:\\.[A-Za-z0-9-]+)+)";
  const plain = new RegExp(`^(?:https?|git)://${host}(?::\\d{0,5})?(?:/[^\\s?#]*)?$`, "i");
  const ssh = new RegExp(`^(?:ssh://(?:[\\w.-]+@)?${host}(?::\\d{0,5})?(?:/[^\\s?#]*)?|git@${host}:[^\\s?#]*)$`, "i");
  return plain.test(t) || ssh.test(t) ? String(text) : "";
}
