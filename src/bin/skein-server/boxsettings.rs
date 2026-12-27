//! **The settings of a box**, one record each, [`Setting`], in the order the page draws them. The
//! two routes here, one that reads them all and one that changes one, and the page know no setting
//! by name but work tracking, which has Wire up under it, so a setting is added by its record.
//!
//! Where a setting is kept, and what is made of a value that is missing or does not read, is its
//! own reader's and writer's, which the record names and the rest of skein calls: `fleet::declared`,
//! `tracking` and `ghbroker`. Who may change one is the router's `gate`: the cockpit and the
//! command line, which hold the fleet's token. No box has that token, and a chat's reaches neither
//! route (`apiauth::chat_may_reach`). A box that could change these would hand itself every other
//! repository's files.

use super::*;
use serde_json::{json, Value};
use skein::config::skein_home;
use skein::fleet::Exposure;
use skein::util::Name;

/// What a change came to: what the person has to know besides, or why nothing was changed.
type Saved = Result<Option<String>, Refused>;

struct Setting {
    /// Its name in the request that changes it, and its row's on the page.
    key: &'static str,
    label: &'static str,
    /// When a change takes effect, which is when the code that reads it does.
    when: &'static str,
    /// What the page draws of it for this box: its `kind` (`text`, `pair`, `select`, `switch` or
    /// `fact`), the `value` in it, and what it says beside. `None` where it means nothing for the
    /// box. A blank is inheritance, and what is inherited today is the `placeholder` or the option
    /// that stands for it.
    row: fn(&Name) -> Option<Value>,
    /// Change it to what its control holds. `None` for a fact, which follows from something else.
    write: Option<fn(&Name, &Value) -> Saved>,
}

const NEXT_START: &str = "From this box's next start.";

static SETTINGS: &[Setting] = &[
    // Written into the box's HOME at every start (`fleet::start`'s `identity_script`).
    Setting {
        key: "identity",
        label: "Commit as",
        when: NEXT_START,
        row: |name| {
            let (own, own_email) = skein::fleet::box_identity_override(name).unwrap_or_default();
            let (now, now_email) = skein::fleet::box_identity(name);
            let or = |said: String, blank: &str| if said.is_empty() { blank.into() } else { said };
            Some(json!({
                "kind": "pair",
                "value": [own, own_email],
                "placeholder": [or(now, "name"), or(now_email, "email")],
                "hint": "Blank uses the fleet's committer.",
            }))
        },
        write: Some(|name, value| {
            let (who, email) = (typed(&value[0])?, typed(&value[1])?);
            let who = (!who.is_empty() || !email.is_empty()).then_some((who, email));
            skein::fleet::set_box_identity(name, who).map_err(failed)?;
            Ok(None)
        }),
    },
    // Measured against at every look (`fleet::box_disk_limit`): a number skein counts to, not a
    // wall the box hits, since every box is on the fleet's one filesystem.
    Setting {
        key: "disk",
        label: "Disk share",
        when: "Applies at once.",
        row: |name| {
            let now = match skein::fleet::box_disk_limit(name) {
                None => "unlimited".to_string(),
                Some(mb) if mb < 1024 => format!("{mb} MB"),
                Some(mb) => format!("{} GB", (mb as f64 / 102.4).round() / 10.0),
            };
            let hint = "A size such as 10g or 512m; none for unlimited; blank for the fleet \
                        default. Measured, not enforced.";
            let hint = match skein::fleet::box_disk_problem(name) {
                Some(why) => format!("{why} {hint}"),
                None => hint.to_string(),
            };
            Some(json!({
                "kind": "text",
                "value": skein::fleet::declared_read(name, "disk").unwrap_or_default().trim(),
                "placeholder": now,
                "hint": hint,
            }))
        },
        write: Some(|name, value| {
            let size = Some(typed(value)?).filter(|size| !size.is_empty());
            skein::fleet::set_box_disk_limit(name, size).map_err(bad)?;
            Ok(None)
        }),
    },
    // Read when the box's token is minted (`tracking::sync_provision_box`). `none` is this box
    // claiming no work, which is kept as an empty file; no file is its repo's choice.
    Setting {
        key: "tracking",
        label: "Work tracking",
        when: "When its token is next minted. Changing it revokes the old token at once.",
        row: |name| {
            let repos = skein::repos::repo_for_box(name).and_then(|repo| match repo {
                Some(repo) => skein::tracking::connection_for_repo(&repo),
                None => Ok(None),
            });
            let repos = match repos {
                Err(_) => "cannot be read".into(),
                Ok(connection) => connection.map_or("not tracked".into(), |c| c.label),
            };
            let mut options = vec![
                json!({ "value": "", "label": format!("Repo default: {repos}") }),
                json!({ "value": "none", "label": "Not tracked" }),
            ];
            for c in skein::tracking::sync_status().connections {
                let ready = if c.ready { "" } else { " (not ready)" };
                options.push(json!({ "value": c.id, "label": format!("{}{ready}", c.label) }));
            }
            let own = match skein::tracking::box_tracking(name) {
                Ok(own) => own,
                Err(why) => {
                    return Some(json!({ "kind": "fact", "value": "cannot be read", "hint": why }))
                }
            };
            let value = own.map_or(
                "".into(),
                |id| if id.is_empty() { "none".into() } else { id },
            );
            Some(json!({ "kind": "select", "value": value, "options": options }))
        },
        write: Some(|name, value| {
            let choice = match typed(value)? {
                "" => None,
                "none" => Some(""),
                id => Some(id),
            };
            choice
                .map_or(Ok(()), skein::tracking::check_box_tracking_choice)
                .map_err(bad)?;
            // Changed, though the old token could not be revoked yet, is a warning (SKEIN-1333).
            skein::tracking::set_box_tracking(name, choice).map_err(failed)
        }),
    },
    // A namespace is built as a box comes up, for this one and the cover's two below.
    Setting {
        key: "privileged",
        label: "skein developer box",
        when: NEXT_START,
        row: |name| {
            let on = skein::fleet::box_is_privileged(name);
            // On, it names every grant (SKEIN-1763): the mount cover is one a person cannot
            // discover by using the box. Off, only what the switch itself controls: whether the box
            // has its cover is the next row's to say.
            Some(switch(
                on,
                match on {
                    true => {
                        "For developing and debugging skein itself: it reads every other box's \
                         credentials and conversations, acts at fleet scope, and the mount cover is \
                         off for it, so nothing hides the other boxes' files from it. Keep it to the \
                         one box you develop skein in."
                    }
                    false => "Off: this box is not the skein developer box.",
                },
            ))
        },
        write: Some(|name, value| turned(value, |on| skein::fleet::set_box_privileged(name, on))),
    },
    // What the box's next start would give it, from the switch above and whether its name matches a
    // repository, so there is nothing to set.
    Setting {
        key: "exposure",
        label: "Mount cover",
        when: NEXT_START,
        row: |name| {
            let (value, hint) = match skein::fleet::box_exposure(name) {
                Err(why) => {
                    let hint = format!("{why}, so this box is not started until it can.");
                    return Some(json!({ "kind": "fact", "value": "not known", "hint": hint }));
                }
                Ok(Exposure::Covered) => ("on", "This box sees only its own repo's folders."),
                Ok(Exposure::Workshop) => (
                    "off",
                    "This is the skein developer box, and it sees every repo.",
                ),
                Ok(Exposure::Uncovered) => {
                    ("off", "This box matches no repo, so it sees every repo.")
                }
            };
            Some(json!({ "kind": "fact", "value": value, "hint": hint }))
        },
        write: None,
    },
    // Whether skein may start the box with no cover, which it otherwise refuses, naming this row
    // (`fleet::refuse_if_uncovered`). Only for a box that matches no repo, or one already allowed,
    // so that it can be taken back. The repo is the fix and is said first.
    Setting {
        key: "uncovered",
        label: skein::fleet::START_UNCOVERED,
        when: NEXT_START,
        row: |name| {
            let on = skein::fleet::uncovered_is_allowed(name);
            let hint = match (skein::fleet::box_exposure(name), on) {
                (Ok(Exposure::Uncovered), true) => {
                    "On: skein starts this box with no mount cover, so it reads and writes every \
                     repo's files. Adding the repo it is for gives it its cover, and then this no \
                     longer matters."
                }
                (Ok(Exposure::Uncovered), false) => {
                    "Off: skein will not start this box. The fix is its repo: add the repo it is \
                     for, or name the box after one. On starts it anyway, reading and writing every \
                     repo's files."
                }
                (Err(_), true) => {
                    "On. Whether it matters is not known while skein cannot read your repo list."
                }
                (_, true) => {
                    "On, but it no longer matters: this box matches a repo now, so it starts with \
                     its cover."
                }
                (_, false) => return None,
            };
            Some(switch(on, hint))
        },
        write: Some(|name, value| turned(value, |on| skein::fleet::allow_uncovered(name, on))),
    },
    // Read as the box comes up (`fleet::BoxSpec::for_box`) and as its tokens are placed
    // (`gitgate::refresh_tokens`), which that start runs (SKEIN-2002).
    Setting {
        key: "gh_broker",
        label: "GitHub through the broker",
        when: NEXT_START,
        row: |name| {
            let on = skein::ghbroker::on_for(&skein_home(), name);
            Some(switch(
                on,
                match on {
                    true => {
                        "On: this box holds placeholders, not its GitHub tokens. Its git and gh go \
                         through skein, which puts the token in on the way to GitHub. If that stops, \
                         its GitHub requests fail; the tokens do not come back."
                    }
                    false => "Off: this box holds its GitHub tokens itself.",
                },
            ))
        },
        write: Some(|name, value| {
            turned(value, |on| {
                skein::ghbroker::set_for(&skein_home(), name, on)
            })
        }),
    },
    Setting {
        key: "agent",
        label: "Agent",
        when: "From the agent's next start.",
        row: |name| Some(json!({ "kind": "fact", "value": skein::repos::agent_for_box(name) })),
        write: None,
    },
    #[cfg(test)]
    tests::NAP,
];

fn switch(on: bool, hint: &str) -> Value {
    json!({ "kind": "switch", "value": on, "hint": hint })
}

/// What a switch was turned to, given to its writer.
fn turned(value: &Value, set: impl FnOnce(bool) -> Result<(), String>) -> Saved {
    let on = value
        .as_bool()
        .ok_or_else(|| bad("a switch is turned to true or to false"))?;
    set(on).map_err(failed)?;
    Ok(None)
}

/// What a text control or a choice holds.
fn typed(value: &Value) -> Result<&str, Refused> {
    let text = value
        .as_str()
        .ok_or_else(|| bad("this setting's value is text"))?;
    Ok(text.trim())
}

/// `GET /api/boxes/:name/settings`: every setting of the box as its row, and what Wire up reads.
pub(super) async fn api_box_settings(BoxName(name): BoxName) -> Answer<Value> {
    // Blocking: it runs a command in the box, and a box that does not answer holds it for 15 s.
    blocking(move || box_settings(&name)).await.map(Json)
}

fn box_settings(name: &Name) -> Value {
    let rows = SETTINGS.iter().filter_map(|s| {
        let mut row = (s.row)(name)?;
        row["key"] = s.key.into();
        row["label"] = s.label.into();
        row["when"] = s.when.into();
        Some(row)
    });
    json!({
        "name": name.as_str(),
        "settings": rows.collect::<Vec<_>>(),
        "agent": skein::repos::agent_for_box(name),
        "effective_connection": skein::tracking::connection_for_box(name).ok().flatten().map(|c| c.label).unwrap_or_default(),
        // Asked of the box, because nothing host-side records it: the token lands in the box's own
        // `~/.config/sync/env`. One round trip, and only when someone opens this panel.
        "wired": skein::place::located(name)
            .and_then(|p| p.exec(
                "test -s \"$HOME/.config/sync/env\" && echo wired",
                Duration::from_secs(15),
            ))
            .unwrap_or_default()
            .contains("wired"),
    })
}

#[derive(Deserialize)]
pub(super) struct Change {
    setting: String,
    value: Value,
}

/// `POST /api/boxes/:name/settings` `{"setting": <key>, "value": <what its control holds>}`: change
/// one setting and no other. A new box's are set before it launches, so its first start has them.
pub(super) async fn api_set_box_setting(
    BoxName(name): BoxName,
    Json(change): Json<Change>,
) -> Result<Response, Refused> {
    let setting = SETTINGS.iter().find(|s| s.key == change.setting);
    let Some(write) = setting.and_then(|s| s.write) else {
        let why = format!(
            "a box has no setting {:?} that can be changed",
            change.setting
        );
        return Err(bad(why));
    };
    // Blocking: a change of work tracking revokes the box's old token at its gateway.
    Ok(
        match blocking(move || write(&name, &change.value)).await?? {
            None => StatusCode::NO_CONTENT.into_response(),
            Some(warning) => Json(json!({ "warning": warning })).into_response(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tower::Service;

    /// A setting no box has, to show that its record is all a setting needs. A test build alone
    /// has it.
    pub(super) const NAP: Setting = Setting {
        key: "nap",
        label: "Nap",
        when: "After lunch.",
        row: |name| {
            let on = skein::state::declared::is_on(&skein_home(), name, "nap");
            Some(switch(on, "A made-up setting."))
        },
        write: Some(|name, value| {
            turned(value, |on| {
                skein::state::declared::turn(&skein_home(), name, "nap", on)
            })
        }),
    };

    /// A home with a repo `web`, and nobody's git identity.
    fn a_home(of: &str) -> (PathBuf, impl Drop) {
        let home = crate::scratch_dir(of);
        let mut env = crate::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_WARDEN", "127.0.0.1:1")
            .set("GIT_CONFIG_GLOBAL", "/dev/null")
            .set("GIT_CONFIG_SYSTEM", "/dev/null");
        let repos =
            json!([{ "id": "web", "source": "https://github.com/acme/web.git", "store": "" }]);
        std::fs::write(skein::state::home::repos(&home), repos.to_string()).unwrap();
        // The list is kept for a second, so another test's could be answered here.
        skein::repos::reread_repos().unwrap();
        (home, env)
    }

    /// The router's answer to one request of a box's settings, as its status and what it says.
    fn asked(name: &str, post: Option<Value>) -> (StatusCode, Value) {
        let request = axum::http::Request::builder()
            .method(if post.is_some() { "POST" } else { "GET" })
            .uri(format!("/api/boxes/{name}/settings"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(post.unwrap_or_default().to_string()))
            .unwrap();
        let mut app = crate::routes();
        let (status, said) = answer_of(async { app.call(request).await.unwrap() });
        (status, serde_json::from_str(&said).unwrap_or_default())
    }

    /// Setting `key` changed to `value`: the status, and the refusal's words.
    fn sets(name: &str, key: &str, value: Value) -> (StatusCode, String) {
        let (status, said) = asked(name, Some(json!({ "setting": key, "value": value })));
        (status, said["error"].as_str().unwrap_or_default().into())
    }

    /// The box's rows as the page is given them, by key.
    fn rows(name: &str) -> HashMap<String, Value> {
        let (status, said) = asked(name, None);
        assert_eq!(status, StatusCode::OK, "{said}");
        let rows = said["settings"].as_array().unwrap().iter();
        rows.map(|r| (r["key"].as_str().unwrap().into(), r.clone()))
            .collect()
    }

    /// **A new setting needs its record and nothing else** (SKEIN-2114): one that no other line of
    /// skein names is changed through the route, kept, and answered as its row, and the box beside
    /// it has it as it was. What would make it fail: the route or the answer keeping a list of the
    /// settings beside [`SETTINGS`].
    #[test]
    fn a_setting_goes_through_route_storage_and_answer_by_its_record_alone() {
        let _env = crate::env_lock();
        let (home, env) = a_home("2114-nap");
        let row = |on: bool| {
            json!({
                "key": "nap", "label": "Nap", "when": "After lunch.",
                "kind": "switch", "value": on, "hint": "A made-up setting.",
            })
        };
        assert_eq!(rows("web-main")["nap"], row(false));
        assert_eq!(
            sets("web-main", "nap", json!(true)).0,
            StatusCode::NO_CONTENT
        );
        let kept = skein::state::declared::of_box(&home, "web-main").join("nap");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "1");
        assert_eq!(rows("web-main")["nap"], row(true));
        assert_eq!(rows("web-other")["nap"], row(false));
        assert_eq!(
            sets("web-main", "nap", json!(false)).0,
            StatusCode::NO_CONTENT
        );
        assert!(!kept.exists());
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A wall is where it was for whatever its file holds**: each switch that decides what a box
    /// reaches is on for a `1` in its own file and off for anything else there, one that cannot be
    /// read included, to the code that builds the box as to the page.
    ///
    /// What would make it fail: a switch on by default, one on for a value nobody wrote, or one read
    /// from another's file.
    #[test]
    fn a_wall_is_off_unless_its_file_says_exactly_1() {
        let _env = crate::env_lock();
        let (home, env) = a_home("2114-walls");
        type Reader = fn(&Name) -> bool;
        let walls: [(&str, &str, Reader); 3] = [
            ("privileged", "privileged", skein::fleet::box_is_privileged),
            ("uncovered", "uncovered", skein::fleet::uncovered_is_allowed),
            ("gh_broker", "gh-broker", |name| {
                skein::ghbroker::on_for(&skein_home(), name)
            }),
        ];
        // It matches no repo, so Start uncovered has a row whatever it holds.
        let name = Name::new("adrift-main").unwrap();
        let declared = skein::state::declared::of_box(&home, "adrift-main");
        std::fs::create_dir_all(&declared).unwrap();
        for (key, file, reads) in walls {
            let file = declared.join(file);
            let is = |on: bool, held: &str| {
                assert_eq!(reads(&name), on, "{key}, its file holding {held}");
                assert_eq!(
                    rows(&name)[key]["value"],
                    on,
                    "{key}'s row, its file holding {held}"
                );
            };
            is(false, "nothing: there is none");
            for held in ["", "0", "true", "on", "yes", "11", "1 1", "-1", "\u{feff}1"] {
                std::fs::write(&file, held).unwrap();
                is(false, held);
            }
            std::fs::write(&file, b"1\xff").unwrap();
            is(false, "what is not text");
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            is(false, "nothing that reads: it is a directory");
            std::fs::remove_dir(&file).unwrap();
            for held in ["1", "1\n"] {
                std::fs::write(&file, held).unwrap();
                is(true, held);
            }
            std::fs::remove_file(&file).unwrap();
        }
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Each setting is kept where and as it was before there was a table**, and one change writes
    /// one file: the grammar of what a control holds, blank for what is inherited, and what is
    /// refused, with nothing written. What would make it fail: a record writing another's file, a
    /// blank kept as a choice, or a value of the wrong kind taken for one.
    #[test]
    fn a_change_writes_its_own_file_and_a_refusal_writes_none() {
        let _env = crate::env_lock();
        let (home, env) = a_home("2114-files");
        let kept = || -> Vec<(String, String)> {
            let mut all = Vec::new();
            for of in ["declared/web-main", "boxes/web-main"] {
                for f in std::fs::read_dir(home.join(of))
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    let name = f.file_name().to_string_lossy().into_owned();
                    all.push((
                        format!("{of}/{name}"),
                        std::fs::read_to_string(f.path()).unwrap(),
                    ));
                }
            }
            all
        };
        let person = json!([" A Dev ", "a@example.com"]);
        for (key, value, file, holds) in [
            (
                "identity",
                person,
                "declared/web-main/identity",
                "A Dev\na@example.com\n",
            ),
            ("disk", json!(" 10g "), "declared/web-main/disk", "10g"),
            ("disk", json!("none"), "declared/web-main/disk", ""),
            ("tracking", json!("none"), "boxes/web-main/tracking", ""),
            (
                "privileged",
                json!(true),
                "declared/web-main/privileged",
                "1",
            ),
            ("uncovered", json!(true), "declared/web-main/uncovered", "1"),
            ("gh_broker", json!(true), "declared/web-main/gh-broker", "1"),
        ] {
            let was = sets("web-main", key, value);
            assert_eq!(was, (StatusCode::NO_CONTENT, String::new()), "{key}");
            assert_eq!(kept(), [(file.into(), holds.into())], "{key}");
            let blank = match key {
                "identity" => json!(["", " "]),
                "disk" | "tracking" => json!(""),
                _ => json!(false),
            };
            assert_eq!(
                sets("web-main", key, blank).0,
                StatusCode::NO_CONTENT,
                "{key}"
            );
            assert_eq!(kept(), [], "{key} cleared");
        }
        for (key, value, why) in [
            (
                "disk",
                json!("lots"),
                "\"lots\" is not a size — try 10g, 512m, or `none` for unlimited",
            ),
            (
                "disk",
                json!("0"),
                "\"0\" is not a size — try 10g, 512m, or `none` for unlimited",
            ),
            ("disk", json!(10), "this setting's value is text"),
            ("identity", json!("A Dev"), "this setting's value is text"),
            (
                "privileged",
                json!("true"),
                "a switch is turned to true or to false",
            ),
            (
                "uncovered",
                json!(1),
                "a switch is turned to true or to false",
            ),
            (
                "gh_broker",
                Value::Null,
                "a switch is turned to true or to false",
            ),
            (
                "exposure",
                json!("off"),
                "a box has no setting \"exposure\" that can be changed",
            ),
            (
                "git-scope",
                json!("fleet"),
                "a box has no setting \"git-scope\" that can be changed",
            ),
        ] {
            let said = sets("web-main", key, value);
            assert_eq!(said, (StatusCode::BAD_REQUEST, why.into()), "{key}");
            assert_eq!(kept(), [], "{key}, refused");
        }
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The rows are the ones the page drew from its own table, in that order, and what each says
    /// follows the box: what is inherited is named, the developer box's switch names every grant
    /// (SKEIN-1763), and Start uncovered is under the cover, for a box that matches no repo or one
    /// already allowed (SKEIN-863), with the repo as the fix said first.
    #[test]
    fn a_boxs_rows_say_what_it_has_and_when_a_change_takes_effect() {
        let _env = crate::env_lock();
        let (home, env) = a_home("2114-rows");
        std::fs::write(
            skein::state::home::connections(&home),
            r#"[{"id":"c1","label":"Plane","gateway_url":"https://plane.example"}]"#,
        )
        .unwrap();
        let drawn = |name: &str| -> Vec<(String, String)> {
            let (_, said) = asked(name, None);
            let of = |v: &Value| v.as_str().unwrap().to_string();
            let rows = said["settings"].as_array().unwrap().iter();
            rows.map(|r| (of(&r["label"]), of(&r["when"]))).collect()
        };
        let next = "From this box's next start.";
        let mut want = vec![
            ("Commit as", next),
            ("Disk share", "Applies at once."),
            (
                "Work tracking",
                "When its token is next minted. Changing it revokes the old token at once.",
            ),
            ("skein developer box", next),
            ("Mount cover", next),
            ("GitHub through the broker", next),
            ("Agent", "From the agent's next start."),
            ("Nap", "After lunch."),
        ];
        let owned = |want: &[(&str, &str)]| -> Vec<(String, String)> {
            want.iter()
                .map(|(l, w)| (l.to_string(), w.to_string()))
                .collect()
        };
        assert_eq!(drawn("web-main"), owned(&want));
        want.insert(5, ("Start uncovered", next));
        assert_eq!(drawn("adrift-main"), owned(&want));

        let web = rows("web-main");
        assert_eq!(web["identity"]["placeholder"], json!(["name", "email"]));
        assert_eq!(web["disk"]["placeholder"], "10 GB");
        assert_eq!(web["exposure"]["value"], "on");
        assert_eq!(web["agent"]["value"], "claude");
        assert_eq!(web["tracking"]["value"], "");
        assert_eq!(
            web["tracking"]["options"],
            json!([
                { "value": "", "label": "Repo default: not tracked" },
                { "value": "none", "label": "Not tracked" },
                { "value": "c1", "label": "Plane (not ready)" },
            ])
        );
        for (size, shown) in [
            ("512m", "512 MB"),
            ("1536m", "1.5 GB"),
            ("none", "unlimited"),
        ] {
            sets("web-main", "disk", json!(size));
            assert_eq!(rows("web-main")["disk"]["placeholder"], shown);
        }
        // One that is not a size is shown, with what is used instead.
        let web_main = skein::util::Name::new("web-main").unwrap();
        let stored = skein::fleet::box_declared(&web_main).join("disk");
        std::fs::write(stored, "plenty").unwrap();
        let disk = rows("web-main")["disk"].clone();
        assert_eq!(
            (&disk["value"], &disk["placeholder"]),
            (&json!("plenty"), &json!("10 GB"))
        );
        let hint = disk["hint"].as_str().unwrap();
        assert!(
            hint.starts_with("web-main's own disk share is \"plenty\""),
            "{hint}"
        );
        sets("web-main", "tracking", json!("none"));
        assert_eq!(rows("web-main")["tracking"]["value"], "none");

        let says = |name: &str, key: &str| rows(name)[key]["hint"].as_str().unwrap().to_string();
        let off = says("adrift-main", "uncovered");
        assert!(
            off.find("repo it is for") < off.find("On starts it anyway"),
            "{off}"
        );
        sets("web-main", "uncovered", json!(true));
        assert!(says("web-main", "uncovered").contains("no longer matters"));
        sets("web-main", "privileged", json!(true));
        let on = says("web-main", "privileged");
        for grant in [
            "credentials and conversations",
            "fleet scope",
            "the mount cover is off",
        ] {
            assert!(on.contains(grant), "{on}");
        }
        assert_eq!(rows("web-main")["exposure"]["value"], "off");
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Opening a box's settings does not hold up the thread every terminal is on** (SKEIN-2080):
    /// they are read by a command in the box, which a box in trouble takes 15 s not to answer.
    ///
    /// One thread carries both here, as a few carry everything in the server. What would make it
    /// fail: `api_box_settings` crossing into the box on it, so nothing else runs until it is back.
    #[test]
    fn reading_a_boxs_settings_leaves_the_other_connections_running() {
        let _env = crate::env_lock();
        let home = crate::scratch_dir("2080-worker");
        let mut env = crate::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        let record = skein::place::PlaceRecord {
            sandbox: "skein-fleet".into(),
            ns_pid: 1,
            home: "/boxes/thing-x/home".into(),
            tree: "/boxes/thing-x/tree".into(),
            sock: "/boxes/thing-x/session.sock".into(),
            generation: "test-boot".into(),
            ns_start: 1,
            ..Default::default()
        };
        skein::place::record_place("thing-x", &record).unwrap();
        let _stood_in = skein::place::seam::install(Box::new(|_: &[String]| {
            let slow = "sleep 1; echo wired";
            Some(vec!["sh".into(), "-c".into(), slow.into()])
        }));
        let mut turns = 0;
        let settings = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body")
            .block_on(async {
                let asked = api_box_settings(boxed("thing-x"));
                tokio::pin!(asked);
                let answer = loop {
                    tokio::select! {
                        biased;
                        answer = &mut asked => break answer,
                        _ = tokio::time::sleep(Duration::from_millis(20)) => turns += 1,
                    }
                };
                answer.map(|Json(settings)| settings).ok().unwrap()
            });
        assert_eq!(settings["wired"], true, "the box was not asked: {settings}");
        assert!(
            turns >= 5,
            "nothing else ran while the box was asked: {turns} turns in a second"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A box's tracking choice that is not a connection id, or names none that is configured, is
    /// refused with the value in the answer, and `none` still means no work** (SKEIN-538,
    /// SKEIN-1134).
    ///
    /// Driven through the handler rather than the library, because the status is half of what is
    /// asserted: a 500 would mean the write was attempted.
    #[test]
    fn a_tracking_choice_that_is_no_connection_id_is_refused_and_an_empty_one_still_clears() {
        let _env = crate::env_lock();
        let home = crate::scratch_dir("538");
        // The server's own `EnvPins`, which restores from `Drop`: this binary cannot reach the
        // library's, for the reason its doc gives, and a third copy is how copies drift.
        let mut env = crate::env_pins();
        env.set("SKEIN_HOME", &home);
        let file = skein::state::boxes::tracking(&home, "probe-a");

        let post = |connection: &str| sets("probe-a", "tracking", json!(connection));

        let (status, why) = post("Not A Connection");
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a choice that is no connection id was not refused as a bad request: {why}"
        );
        assert!(
            why.contains("\"Not A Connection\""),
            "the refusal does not name the value it refused: {why}"
        );
        assert!(!file.exists(), "a refused choice was written anyway");

        // Well-formed but naming no configured connection: refused too, and the answer lists the
        // ones that exist (SKEIN-1134). Measured against a configured one that IS saved, so the
        // refusal cannot be passing because nothing is ever saved.
        std::fs::write(
            skein::state::home::connections(&home),
            br#"[{"id":"plane","label":"plane","gateway_url":"https://plane.example"}]"#,
        )
        .unwrap();
        let (status, why) = post("plane2");
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a choice naming no configured connection was not refused as a bad request: {why}"
        );
        assert!(
            why.contains("\"plane2\"") && why.contains("(plane)"),
            "the refusal does not name the value and the connections that exist: {why}"
        );
        assert!(
            !file.exists(),
            "a choice naming no connection was written anyway"
        );
        let (status, why) = post("plane");
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a configured connection was refused: {why}"
        );
        assert_eq!(
            skein::tracking::box_tracking(&skein::util::Name::new("probe-a").unwrap())
                .unwrap()
                .as_deref(),
            Some("plane"),
            "a configured connection was not recorded as the box's choice"
        );

        let (status, why) = post("none");
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a box set to claim no work was refused: {why}"
        );
        assert_eq!(
            skein::tracking::box_tracking(&skein::util::Name::new("probe-a").unwrap())
                .unwrap()
                .as_deref(),
            Some(""),
            "`none` did not record \"this box claims no work\""
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// No security-deciding setting is read out of the directory a box writes (docs/decisions/a-box-is-covered-not-enumerated.md, R8).
    ///
    /// A box writes its own `box_state` directory, so a disk allowance, a workshop flag or an
    /// identity planted there must not be what the settings panel says the box has: the next thing
    /// a person does with that panel is press Save. What skein decided is under `declared/`, read
    /// through `declared_read`. So a box's own directory holds one of each, `declared/` holds only
    /// a disk allowance, and the panel is asked.
    ///
    /// The identity in force with none of the box's own is the host's git config, so the test pins
    /// that config to a fixture and reads the fixture's committer back: a test must never read the
    /// person's own name and email.
    ///
    /// What would make this fail: any of the three read out of `box_state` again, or the committer
    /// in force taken from anything but the host's git config.
    #[test]
    fn a_boxs_own_directory_is_not_where_its_settings_are_read_from() {
        let _env = crate::env_lock();
        let home = crate::scratch_dir("r8");
        let gitconfig = skein::state::home::gitconfig(&home);
        std::fs::write(
            &gitconfig,
            "[user]\n\tname = Fixture Host\n\temail = host@example.invalid\n",
        )
        .unwrap();
        let mut env = crate::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_WARDEN", "127.0.0.1:1")
            .set("HOME", home.join("person"))
            .set("GIT_CONFIG_GLOBAL", &gitconfig)
            .set("GIT_CONFIG_SYSTEM", "/dev/null")
            .set("GIT_CONFIG_NOSYSTEM", "1");
        let name = skein::util::Name::new("web-main").unwrap();
        let own = skein::state::boxes::of_box(&skein_home(), name.as_str());
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("disk"), "999g\n").unwrap();
        std::fs::write(own.join("privileged"), "1\n").unwrap();
        std::fs::write(own.join("identity"), "Mallory\nmallory@example.invalid\n").unwrap();
        skein::fleet::set_box_disk_limit(&name, Some("5g")).unwrap();

        let rows = rows("web-main");
        assert_eq!(rows["disk"]["value"], "5g");
        assert_eq!(rows["privileged"]["value"], false);
        assert_eq!(rows["identity"]["value"], json!(["", ""]));
        let host = json!(["Fixture Host", "host@example.invalid"]);
        assert_eq!(rows["identity"]["placeholder"], host);
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }
}
