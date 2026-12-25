// The one reader of a refusal (SKEIN-2111). `ask` (src/web/next/boot.js) throws an Error carrying
// what this gives.
//
// A handler refuses with `{ error, code?, … }` and a status that is true of it
// (src/bin/skein-server/answer.rs): `error` is why, for a person. What stands in front of the
// handlers, the check on who may call and a body that is not the JSON a route takes, refuses in
// plain words, which are the reason as they are. A proxy's error page is no reason.

// `{ status, error, answer, message }` of a refusal whose body was `text`: `error` the reason, or ""
// when none was given; `answer` the whole object, for what comes beside it; and `message` what to
// say, which is never empty. `line` cuts it to its first line: `true`, or the most characters of it.
export function refusalOf(status, statusText, text, line) {
  const said = String(text || "").trim();
  let answer = null;
  try { answer = JSON.parse(said); } catch { /* a refusal in words */ }
  if (!answer || typeof answer !== "object") answer = null;
  let error = answer ? String(answer.error || "").trim() : said.startsWith("<") ? "" : said;
  if (line) error = error.split("\n")[0].slice(0, line === true ? undefined : line);
  return { status, error, answer: answer || {}, message: error || statusText || `the server answered ${status}` };
}
