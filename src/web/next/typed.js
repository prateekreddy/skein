// ---------- words being typed, kept over a reload of this tab (SKEIN-2186) ----------
//
// Kept in `sessionStorage`, so per tab, and gone with it. The Inbox's answers (`IB.typed`) and the
// forms of Set up, Settings, GitHub identities, the rules and Add a repo (`FORM_WORDS`) use this one
// way; each forgets its words once they are sent, or its form is closed on purpose.
//
// **Only what is named is kept, so a field added later is not until somebody names it.** A form whose
// words the page holds in its own state names each one as it stores it (`arKeep`, `rulesKeep`). A
// form whose words are only in its fields names each field with `data-keep` in its markup; the
// listener below keeps those, and `redraw` puts them back (`twBack`). A token, a key, a password or a
// pairing line is never named, a password field is refused even if it is, and an address is kept only
// where it can hold no credential (`keptAddress`, `data-keep-address` on a field).
class TypedWords extends Map {
  constructor(at) {
    super();
    this.at = at;
    try { for (const [k, words] of JSON.parse(sessionStorage.getItem(at) || "[]")) super.set(k, words); } catch { /* a convenience */ }
  }
  set(k, words) { super.set(k, words); this.save(); return this; }
  delete(k) { const had = super.delete(k); if (had) this.save(); return had; }
  save() { try { sessionStorage.setItem(this.at, JSON.stringify([...this])); } catch { /* a convenience */ } }
}
const FORM_WORDS = new TypedWords("skein.forms.typed");
// Said beside a field that saves on change and holds words from before a reload.
const NOT_SAVED_YET = "What you typed here is not saved yet. Press Enter in the field to save it.";

// The key a field's words are kept under: its name, and what the region it is in shows
// (`data-subject`), so words typed for one identity or connection are never put in another's field.
function twKey(f) {
  const region = f.closest("[data-subject]");
  return region && region.dataset.subject ? `${f.dataset.keep}/${region.dataset.subject}` : f.dataset.keep;
}
function twKeep(f) {
  if (f.type === "password") return;
  const words = f.dataset.keepAddress === undefined ? f.value : keptAddress(f.value);
  if (f.value === f.defaultValue || (f.value && !words)) FORM_WORDS.delete(twKey(f));
  else FORM_WORDS.set(twKey(f), words);
}
window.addEventListener("input", e => { if (e.target.dataset && e.target.dataset.keep) twKeep(e.target); }, true);

// Fields holding words put back, which the person has not been in since. A browser says `change` only
// for what was typed since the field got the focus, so leaving one of these, or Enter in it, says it
// here: a field that saves on change then saves it.
const TW_BACK = new WeakSet();
window.addEventListener("change", e => { TW_BACK.delete(e.target); }, true);
const twSaysChange = e => {
  if (!TW_BACK.delete(e.target) || !e.target.isConnected || e.target.value === e.target.defaultValue) return;
  e.target.dispatchEvent(new Event("change", { bubbles: true }));
};
window.addEventListener("focusout", twSaysChange, true);
window.addEventListener("keydown", e => { if (e.key === "Enter" && !e.isComposing) twSaysChange(e); }, true);

// The kept words put back in the fields of `part`, as `redraw` ends. A field with kept words is the
// person's until they are sent, whatever the page has read since; words the page now says itself are
// kept no longer.
function twBack(part) {
  for (const f of part.querySelectorAll("[data-keep]")) {
    const words = f.type === "password" ? undefined : FORM_WORDS.get(twKey(f));
    if (words === undefined) continue;
    if (words === f.defaultValue) { FORM_WORDS.delete(twKey(f)); continue; }
    if (f.value === words) continue;
    f.value = words;
    TW_BACK.add(f);
  }
}
// Whether the words kept under `key` are not what the page has (`drawn`), and their field is not the
// one being typed in.
function twUnsaved(key, drawn) {
  const words = FORM_WORDS.get(key), at = document.activeElement;
  return words !== undefined && words !== drawn && !(at && at.dataset.keep && twKey(at) === key);
}
// Forget the kept words whose key `which` picks.
function twForget(which) {
  for (const k of [...FORM_WORDS.keys()]) if (which(k)) FORM_WORDS.delete(k);
}
