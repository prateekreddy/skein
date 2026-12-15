//! **What a health fault tells a person to do is something they can do** (SKEIN-1939).
//!
//! There is no `skein` on the host or in a box's shell: the CLI lives inside the fleet sandbox,
//! where nobody reading the Inbox, a box's row or a box's agent is. This renders the faults whose
//! fixes said `skein restart <box>`, `skein login`, `skein add` or `skein stop`, through the
//! functions that make them, and refuses any `skein <verb>` the CLI answers to. Its own file, so
//! that how the faults are built stays where it is.

use crate::health::check::{HealthCheck, Level};

/// Every verb the CLI's dispatch answers to (`src/bin/skein.rs`), read the way
/// `tests/fix_lines.rs` reads them: a quoted lowercase word before a `=>`. Read rather than
/// listed, so a verb added to the CLI is one this test looks for without anyone adding it here.
fn cli_verbs() -> Vec<String> {
    let cli = include_str!("../bin/skein.rs");
    let mut found: Vec<String> = Vec::new();
    for line in cli.lines().filter(|l| l.contains("=>")) {
        let mut rest = line.split("=>").next().unwrap_or("");
        while let Some(open) = rest.find('"') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('"') else { break };
            let word = &after[..close];
            if word.len() > 1 && word.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                found.push(word.to_string());
            }
            rest = &after[close + 1..];
        }
    }
    found.sort();
    found.dedup();
    found
}

/// **No health fault tells the person to run a `skein` command** (SKEIN-1939). There is no
/// `skein` on the host or in a box's shell: the CLI lives inside the fleet sandbox, where
/// nobody reading the Inbox, a box's row or a box's agent is. So a fault's fix, and what
/// declining it costs, name the control on the page that does it, or say it in words.
///
/// Rendered through the functions that make each line, not grepped: the sentence a person
/// reads is assembled from `format!` pieces and helpers like `place::stop_and_reopen`, so a
/// grep of the source sees neither the whole sentence nor a helper that says `skein restart`.
///
/// **What would make this fail:** any of these fixes going back to `` `skein restart <box>` ``,
/// `skein login`, `skein add`, `skein ls`, `skein stop`, `skein save` or any other verb the
/// CLI answers; or `place::stop_and_reopen` naming one.
#[test]
fn no_health_fault_tells_the_person_to_run_a_skein_command() {
    use crate::health::prompts::{login_health, trust_health, LoginPrompt, TrustPrompt};
    use crate::health::sandbox::{
        cover_health, signals_health, signals_of, starts_health, unfinished_of,
    };
    let verbs = cli_verbs();
    assert!(
        ["restart", "start", "login", "add", "stop", "save", "doctor"]
            .iter()
            .all(|v| verbs.iter().any(|f| f == v)),
        "the CLI's dispatch was not read, so this would pass on anything: {verbs:?}"
    );
    let row = |name: &str| crate::board::BoxView {
        name: name.into(),
        ..Default::default()
    };
    let mut faults: Vec<(&str, HealthCheck)> = Vec::new();

    let (mut probes, mut memory) = (
        HealthCheck::satisfied("installed for 1 managed repos"),
        HealthCheck::satisfied("3.0 GiB across all boxes"),
    );
    let views = vec![
        crate::board::BoxView {
            hook_health: "never".into(),
            ..row("dark")
        },
        crate::board::BoxView {
            ceiling: "uncapped no-limit-computed".into(),
            ..row("early")
        },
    ];
    crate::health::report::box_faults(views, &mut probes, &mut memory);
    faults.push(("probes, with a dark box", probes));
    faults.push(("memory, with an uncapped box", memory));
    faults.push(("cover", cover_health(&["web-main".into()])));
    for signals in [
        crate::fleet::SIGNALS_UNRECORDED,
        "unscoped no-skein",
        "unscoped landlock-abi-5",
    ] {
        let wall = signals_of(&[crate::board::BoxView {
            state: "working".into(),
            signals: signals.into(),
            ..row("web-main")
        }]);
        faults.push(("signal wall", signals_health(&wall)));
    }
    let half = crate::board::BoxView {
        state: "idle".into(),
        failure: Some("the kit could not be installed".into()),
        start: Some(crate::fleet::StartStep::Provision.view(true)),
        ..row("half")
    };
    faults.push(("starts", starts_health(&unfinished_of(&[half]))));
    faults.push((
        "trust",
        trust_health(&[("web-main".into(), TrustPrompt::Untrusted)]),
    ));
    faults.push((
        "trust ignored",
        trust_health(&[("web-main".into(), TrustPrompt::IgnoresTrust)]),
    ));
    for live in [true, false] {
        faults.push((
            "login",
            login_health(&[("web-main".into(), LoginPrompt::Expired)], live),
        ));
    }
    let ssh = Ok(vec![crate::repos::SshLeft {
        id: "tools".into(),
        source: "git@gitlab.example:acme/tools.git".into(),
        url: "git@gitlab.example:acme/tools.git".into(),
    }]);
    faults.push((
        "repairs",
        crate::health::repair::repairs_from(None, None, Some(&ssh), &serde_json::Value::Null),
    ));
    for (disk, images) in [(57_000, 0), (0, 48_000)] {
        let full = crate::fleet::FleetResources {
            disk_total: 60_000,
            disk_used: disk,
            images_total: 50_000,
            images_used: images,
            ..Default::default()
        };
        for biggest in [Vec::new(), vec![("web-main".to_string(), 14_336_u64)]] {
            faults.push((
                "disk",
                crate::health::disk::disk_verdict(
                    &full,
                    |_: ()| biggest,
                    || Ok(Vec::new()),
                    || Ok(Vec::new()),
                    || Ok(Vec::new()),
                    5,
                ),
            ));
        }
    }
    for source in [
        crate::gitgate::GhToken::Environment,
        crate::gitgate::GhToken::ReadToken,
        crate::gitgate::GhToken::WritePat,
        crate::gitgate::GhToken::GhCli,
    ] {
        faults.push((
            "token renewal",
            HealthCheck::unsatisfied(
                "a token expires soon",
                crate::health::token::renew_recipe(source, "skein-fleet"),
                "every push and pull through that token is refused once it expires",
            ),
        ));
    }
    // The `box agent` line, with the depot missing the rolled-out entry and a box still on an
    // older one: its fix names a start, and its detail how a box moves now.
    let mut rolled = crate::fleet::versions::Rollouts::default();
    rolled.current.insert(
        "claude".into(),
        crate::fleet::versions::Rolled {
            entry: "claude@2.1.314".into(),
            previous: None,
            at: 0,
        },
    );
    faults.push((
        "box agent",
        crate::health::agent::box_agent_verdict(&rolled, &|_| false, &["web-main".into()]),
    ));

    for (what, check) in &faults {
        assert!(
            check.is_fault() || check.level == Level::Unknown,
            "{what}: the fixture made no fault, so its fix was never rendered: {check:?}"
        );
        assert!(!check.fix.is_empty(), "{what}: a fault with no fix");
        for said in [&check.fix, &check.if_declined, &check.detail] {
            for verb in &verbs {
                // A whole word: "skein starts the session" is prose, "skein start" a command.
                let named = said.match_indices(&format!("skein {verb}")).any(|(at, m)| {
                    !said[at + m.len()..]
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
                });
                assert!(
                    !named,
                    "{what} tells the person to run `skein {verb}`, which no shell they have \
                     holds: {said}"
                );
            }
        }
    }
}
