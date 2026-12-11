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
    found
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
