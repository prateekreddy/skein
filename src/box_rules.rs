//! A box's own standing rules, as the cockpit's box view lists them (SKEIN-1593).
//!
//! The rules are a file the box owns, `~/.local/state/skein/standing-rules.md`, one `- rule` per
//! line: `/skein-rule` and the keeper's rule-recording tool add to it, and the keeper re-reads it
//! into the conversation after every compaction (`src/plugin/hooks/keeper.ts`). The HOME in that
//! path is the
//! box's private one, which nothing on the host can name, so the file is read **inside the box**,
//! through the same crossing the Files tab uses. A box that cannot be asked is said to be one,
//! never shown as a box with no rules.

use crate::place::located;
use crate::sbx::{box_liveness, Liveness};
use crate::util::valid_name;
use serde::Serialize;
use std::time::Duration;

/// The most of the file read. The keeper re-reads at most 6,000 characters of it, so anything
/// past this is a file no compaction would carry either.
const RULES_READ_CAP: usize = 64 * 1024;

/// The rules as the box holds them.
#[derive(Debug, Serialize, PartialEq)]
pub struct BoxRules {
    /// One per recorded line, without its `- `.
    pub rules: Vec<String>,
    /// Where the box keeps them, as the box spells it.
    pub path: String,
    /// What a person should know about the list, empty when it speaks for itself.
    pub note: String,
}

/// The guest script: the path first, on a status line, then the file when there is one.
pub(crate) const RULES_SCRIPT: &str = "f=\"$HOME/.local/state/skein/standing-rules.md\"; \
     if [ -f \"$f\" ]; then printf 'SKEIN_RULES OK %s\\n' \"$f\"; head -c 65536 \"$f\"; \
     else printf 'SKEIN_RULES NONE %s\\n' \"$f\"; fi";

/// What the box answered, as rules. `Err` when the answer is not one the script gives.
pub(crate) fn parse_rules(raw: &str) -> Result<BoxRules, String> {
    let (head, body) = raw.split_once('\n').unwrap_or((raw, ""));
    let rest = head
        .trim()
        .strip_prefix("SKEIN_RULES ")
        .ok_or("the box did not answer with its rules")?;
    let (word, path) = rest.split_once(' ').unwrap_or((rest, ""));
    let rules: Vec<String> = match word {
        "OK" => body
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|l| l.strip_prefix("- ").unwrap_or(l).trim().to_string())
            .collect(),
        "NONE" => Vec::new(),
        other => return Err(format!("the box could not read its rules ({other})")),
    };
    let note = if rules.is_empty() {
        "No standing rules are recorded for this box. The owner gives one by asking the box to \
         remember it, or with /skein-rule in its terminal."
            .to_string()
    } else if body.len() >= RULES_READ_CAP {
        format!(
            "Only the first {} KB of the file was read.",
            RULES_READ_CAP / 1024
        )
    } else {
        String::new()
    };
    Ok(BoxRules {
        rules,
        path: path.to_string(),
        note,
    })
}

/// Read one box's standing rules from inside it.
pub fn read_box_rules(name: &str) -> Result<BoxRules, String> {
    if !valid_name(name) {
        return Err("invalid box name".into());
    }
    if box_liveness(name) != Some(Liveness::Running) {
        return Err(
            "this box is not running, and its rules are read from inside it — start it to see them"
                .into(),
        );
    }
    let raw = located(name)?.exec(RULES_SCRIPT, Duration::from_secs(15))?;
    parse_rules(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The script, run by a real shell with a HOME of its own, is read back as the rules the
    /// keeper wrote — the `- ` the keeper prefixes taken off, blank lines dropped — and a box with
    /// no file is a box with no rules, said so, rather than an error. Fails on the script reading
    /// any other path than the keeper's (keeper.ts `rulesPath`), or on the parse keeping the `- `.
    #[test]
    fn the_rules_are_the_keepers_file_read_by_the_boxs_own_shell() {
        let home = crate::testutil::tempdir();
        let run = || {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(RULES_SCRIPT)
                .env("HOME", &*home)
                .output()
                .expect("sh");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let none = parse_rules(&run()).unwrap();
        assert!(none.rules.is_empty());
        assert!(none.note.contains("No standing rules"), "{}", none.note);
        let dir = home.join(".local/state/skein");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("standing-rules.md"),
            "- never push to main\n\n- run the gates before every push\n",
        )
        .unwrap();
        let some = parse_rules(&run()).unwrap();
        assert_eq!(
            some.rules,
            vec!["never push to main", "run the gates before every push"]
        );
        assert!(some.note.is_empty());
        assert_eq!(
            some.path,
            dir.join("standing-rules.md").to_string_lossy(),
            "the path is the box's own spelling of it"
        );
        assert!(parse_rules("bash: sbx: not found").is_err());
    }
}
