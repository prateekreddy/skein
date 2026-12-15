//! Every command skein tells somebody to run is a command skein has.
//!
//! `skein doctor` and the cockpit's diagnostics panel answer a fault with one line: what to type.
//! For three faults that line was `` `skein restart <box>` ``, and `skein restart` was not a verb —
//! the CLI answered `unknown command "restart" (try: skein help)`. A fix line that does not run is
//! worse than none: it reads as skein being broken in a second, unrelated way, and the next line it
//! prints is not believed either.
//!
//! Checked against the source rather than by running anything. A verb is added to the dispatch in
//! `src/bin/skein.rs` and a fix line is written in `src/health/` or beside it, and the two drift
//! silently because nothing joins them. This is the join.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every verb the CLI's dispatch answers to, read out of the `match` that answers them.
///
/// The arms are `"start" => …` and `"remove" | "rm" => …`, so what is looked for is a quoted word
/// on a line that also has a `=>`. Crude on purpose: a stricter parse of Rust syntax would be a
/// second thing to keep in step with the first.
fn verbs() -> BTreeSet<String> {
    let cli = std::fs::read_to_string(root().join("src/bin/skein.rs")).expect("read the CLI");
    let mut found = BTreeSet::new();
    for line in cli.lines() {
        if !line.contains("=>") {
            continue;
        }
        let before = line.split("=>").next().unwrap_or("");
        let mut rest = before;
        while let Some(open) = rest.find('"') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('"') else { break };
            let word = &after[..close];
            if !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                found.insert(word.to_string());
            }
            rest = &after[close + 1..];
        }
    }
    found.extend(early_verb(&cli));
    found
}

/// The one verb `main` answers before its dispatch `match`: `skein scope-signals`, which the
/// launcher and every crossing run to wall a box's signals in (SKEIN-1898), and which has to run
/// before anything else `main` does. `main` compares the first argument with `skein::scope::VERB`,
/// so the word is read from that constant's own line in `src/scope.rs`, and only while `main`
/// still compares with it: take the comparison out and the verb is not the CLI's any more.
fn early_verb(cli: &str) -> Option<String> {
    if !cli.contains("== Some(skein::scope::VERB)") {
        return None;
    }
    let scope = std::fs::read_to_string(root().join("src/scope.rs")).expect("read src/scope.rs");
    scope.lines().find_map(|l| {
        let word = l
            .trim()
            .strip_prefix("pub const VERB: &str = \"")?
            .strip_suffix("\";")?;
        Some(word.to_string())
    })
}

/// Every `` `skein <verb>` `` skein can print, with the file and line it is printed from.
fn told_to_run(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            told_to_run(&path, out);
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let body = std::fs::read_to_string(&path).unwrap_or_default();
        for (n, line) in body.lines().enumerate() {
            // The backtick is what makes it an instruction rather than prose. `skein doctor says`
            // in a sentence is not something anybody is being told to type.
            let mut rest = line;
            while let Some(at) = rest.find("`skein ") {
                let after = &rest[at + "`skein ".len()..];
                let verb: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                    .collect();
                if !verb.is_empty() {
                    out.push((
                        verb,
                        format!("{}:{}", path.strip_prefix(root()).unwrap().display(), n + 1),
                    ));
                }
                rest = after;
            }
        }
    }
}

#[test]
fn every_fix_line_names_a_command_the_cli_has() {
    let verbs = verbs();
    // The parse is the thing most likely to break silently: a `verbs()` that found nothing would
    // make this test pass by having nothing to compare against.
    for expected in ["start", "attach", "doctor", "ls", "restart", "stop"] {
        assert!(
            verbs.contains(expected),
            "the dispatch parse missed `{expected}`, so this test proves nothing: {verbs:?}"
        );
    }

    let mut told = Vec::new();
    told_to_run(&root().join("src"), &mut told);
    assert!(
        told.len() >= 3,
        "no fix lines were found at all, so this test proves nothing"
    );

    let unrunnable: Vec<String> = told
        .iter()
        .filter(|(verb, _)| !verbs.contains(verb))
        .map(|(verb, at)| format!("{at} tells somebody to run `skein {verb}`"))
        .collect();
    assert!(
        unrunnable.is_empty(),
        "skein prints instructions it cannot carry out — add the verb to the CLI's dispatch, or \
         say something a person can actually type:\n  {}",
        unrunnable.join("\n  ")
    );
}

/// **A fix line names a repo's write token by its one name** (SKEIN-1319). SKEIN-1269 settled the
/// cockpit on "write token", ticked for its repos under Settings → GitHub identities; the health
/// line and `skein doctor` went on saying "per-repo token", a name the cockpit no longer shows
/// anywhere, so a person following them looked for a thing that is not there. Comments may keep
/// the old phrase (it describes the mechanism), and so may a file's tests; a string a person is
/// shown may not.
///
/// What would make it fail: `skein doctor`'s line in `src/bin/skein.rs`, or either line in
/// `src/health/sandbox.rs`, saying "per-repo token" again.
/// **`skein resize` always refuses, so nothing skein prints may promise that it rebuilds**
/// (SKEIN-1501). `cmd_resize` returns the refusal on every path, and `help` and two `doctor` fix
/// lines said it carried every box across, which sends a person to a command that does not do it.
///
/// Comments are dropped and string continuations joined, so a promise split across two source lines
/// is still one sentence. **What would make this fail**: putting either old wording back.
#[test]
fn nothing_skein_prints_promises_that_resize_rebuilds() {
    for file in ["src/bin/skein.rs", "src/health/report.rs"] {
        let body = std::fs::read_to_string(root().join(file)).expect("read the source");
        let printed = body
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .map(|line| match line.strip_suffix('\\') {
                Some(joined) => joined.trim_start().to_string(),
                None => format!("{}\n", line.trim_start()),
            })
            .collect::<String>();
        for promise in [
            "carrying every box",
            "carries every box",
            "rebuilds it with the create line",
            "rebuilds the sandbox and carries",
        ] {
            assert!(
                !printed.contains(promise),
                "{file} tells a person `skein resize` does what it refuses to do: {promise:?}"
            );
        }
    }
}

#[test]
fn no_line_skein_prints_calls_a_write_token_a_per_repo_token() {
    fn walk(dir: &Path, out: &mut Vec<String>, scanned: &mut usize) {
        for entry in std::fs::read_dir(dir).expect("read src") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                walk(&path, out, scanned);
            } else if path.extension().is_some_and(|e| e == "rs") {
                *scanned += 1;
                let text = std::fs::read_to_string(&path).expect("read a source file");
                // A file's tests come after its code, and nobody is shown what a test asserts.
                let lines = text.lines().take_while(|l| l.trim() != "#[cfg(test)]");
                for (n, line) in lines.enumerate() {
                    if line.contains("per-repo token") && !line.trim_start().starts_with("//") {
                        out.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    let (mut found, mut scanned) = (Vec::new(), 0);
    walk(&root().join("src"), &mut found, &mut scanned);
    assert!(
        scanned > 50,
        "scanned {scanned} files, so this proves nothing"
    );
    assert!(
        found.is_empty(),
        "say \"write token\", and where it goes (ticked for its repo under Settings → GitHub identities):\n  {}",
        found.join("\n  ")
    );
}

/// The arguments of the call whose `(` is at `open` in `text`, as source text, split at the
/// top-level commas. Strings, chars and `//` comments are stepped over, so a comma or a bracket
/// inside a sentence is not read as syntax. `None` when the call never closes.
fn call_args(text: &str, open: usize) -> Option<Vec<String>> {
    let bytes = text.as_bytes();
    let (mut depth, mut i, mut start) = (0usize, open, open + 1);
    let mut args = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'\'' if bytes.get(i + 2) == Some(&b'\'') || bytes.get(i + 1) == Some(&b'\\') => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    args.push(text[start..i].trim().to_string());
                    args.retain(|a| !a.is_empty());
                    return Some(args);
                }
            }
            b',' if depth == 1 => {
                args.push(text[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The sentences written into one argument: each string literal that stands as a value of its own
/// — the whole argument, a `match` arm, `format!`'s template, or one of its values — with `\`
/// line continuations joined. A literal handed to a method (`.join("; and ")`) is a separator, not
/// a sentence, and is left out.
fn sentences(arg: &str) -> Vec<String> {
    let bytes = arg.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let begin = i + 1;
        i += 1;
        while i < bytes.len() && bytes[i] != b'"' {
            if bytes[i] == b'\\' {
                i += 1;
            }
            i += 1;
        }
        let before = arg[..begin - 1].trim_end();
        let handed_to_a_method = before.ends_with('(')
            && before[..before.len() - 1]
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !handed_to_a_method {
            let literal = &arg[begin..i.min(arg.len())];
            let joined = literal
                .split("\\\n")
                .map(str::trim_start)
                .collect::<String>();
            out.push(joined);
        }
        i += 1;
    }
    out
}

/// **Every fault says what leaving it costs** (SKEIN-452, SKEIN-1839).
///
/// The owner's rule: every command skein proposes carries three parts — the command, why it is
/// wanted, and what happens if the person declines. A check's fault is the why, its `fix` the
/// command, and `if_declined` the third part, which is the one that gets skipped:
/// `HealthCheck::unsatisfied` and `HealthCheck::fails_also` take it as an argument so it cannot be
/// left out by omission, and this reads every production call for the two ways it can still be
/// left out on purpose — an empty value, or a sentence that says nothing ("the fault stays").
///
/// Read from the source because the faults are: most of them need a fleet, a credential or a
/// full disk to arise, and `every_fault_says_what_would_fix_it` in `src/health/report.rs` sees
/// only the ones the test machine has. A cost computed elsewhere (a variable, a join of parts) is
/// that function's to test; the sentences written at the call are this test's.
///
/// **What would make it fail:** any production call passing `""` or `String::new()` as the last
/// argument, a cost sentence under 40 characters, a cost that is the fix said again, or a fault
/// built as a struct literal around the constructor.
#[test]
fn every_fault_says_what_leaving_it_costs() {
    fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).expect("read src") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("read a source file");
                // A file's tests come after its code; a test may build a fault with any words.
                let code = text
                    .lines()
                    .take_while(|l| l.trim() != "#[cfg(test)]")
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push((
                    path.strip_prefix(root()).unwrap().display().to_string(),
                    code,
                ));
            }
        }
    }
    let mut files = Vec::new();
    walk(&root().join("src"), &mut files);

    let mut calls = 0;
    let mut wrong = Vec::new();
    for (file, code) in &files {
        for (callee, arity) in [("HealthCheck::unsatisfied(", 3), (".fails_also(", 4)] {
            for (at, _) in code.match_indices(callee) {
                let line = code[..at].lines().count();
                let open = at + callee.len() - 1;
                let Some(args) = call_args(code, open) else {
                    wrong.push(format!("{file}:{line}: the call never closes"));
                    continue;
                };
                calls += 1;
                if args.len() != arity {
                    wrong.push(format!("{file}:{line}: {} arguments", args.len()));
                    continue;
                }
                let (fix, cost) = (&args[arity - 2], &args[arity - 1]);
                if ["\"\"", "String::new()", "Default::default()"].contains(&cost.as_str()) {
                    wrong.push(format!("{file}:{line}: says nothing about leaving it"));
                    continue;
                }
                if cost == fix {
                    wrong.push(format!("{file}:{line}: the cost is the fix said again"));
                }
                for said in sentences(cost) {
                    if said.trim().chars().count() < 40 {
                        wrong.push(format!(
                            "{file}:{line}: {said:?} does not say what stops working, for whom, \
                             or for how long"
                        ));
                    }
                }
            }
        }
        if file != "src/health/check.rs" && code.contains("level: Level::Unsatisfied") {
            wrong.push(format!(
                "{file}: builds a fault as a struct literal, around the constructor that asks \
                 for its cost"
            ));
        }
    }
    // The parse is the thing most likely to break silently: a scan that found no calls would pass
    // by having nothing to look at. 26 when this was written.
    assert!(
        calls >= 20,
        "found {calls} production calls that make a fault, so this proves nothing"
    );
    assert!(
        wrong.is_empty(),
        "a fault that does not say what leaving it costs — say what concretely stops working or \
         gets worse, for whom, and until when:\n  {}",
        wrong.join("\n  ")
    );
}
