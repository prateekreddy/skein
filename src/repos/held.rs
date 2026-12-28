//! Whose a repo id is: a registered repo's, or that of one removed from skein, whose files stay.

use super::*;
use crate::state::belongs;

/// Whose the files under a repo id are.
#[derive(Debug, PartialEq, Eq)]
enum Whose {
    /// The repository at this address.
    Of(String),
    /// A repo that lived only on this machine.
    ThisMachine,
    /// Nothing kept says it. Where some of the files are.
    Unsaid(Vec<PathBuf>),
}

/// Who has repo id `id`, and whether they are registered now; `None` when it is free.
///
/// Removing a repo leaves its files (`state::belongs`), so that adding it again finds them. Its
/// mirror's `origin` says whose they are: skein writes it at each add, and no box can. Once the copy
/// a move left is deleted, only conversations are, with whose they are beside them ([`said_beside`]).
///
/// A registered entry whose address cannot be read, such as a path from before skein took only
/// remotes, holds its id against nobody: adding it again by URL is the way forward (SKEIN-812).
fn holder(repos: &[Repo], id: &str) -> Option<(Whose, bool)> {
    if let Some(held) = repos.iter().find(|r| r.id == id) {
        let whose = match held.machine_only {
            true => Whose::ThisMachine,
            false => Whose::Of(repo_origin_url(held).filter(|url| is_remote(url))?),
        };
        return Some((whose, true));
    }
    let mirror = mirror_path(id);
    let whose = if mirror_is_made(&mirror) {
        match origin_as_configured(&mirror) {
            Some(url) if is_remote(&url) => Whose::Of(url_without_userinfo(&url)),
            // Its master copy, by whatever path the home had when it was written.
            Some(path) if Path::new(&path).ends_with(format!("repos/{id}/master")) => {
                Whose::ThisMachine
            }
            _ => Whose::Unsaid(vec![mirror]),
        }
    } else if mirror_is_made(&master_path(id)) {
        Whose::ThisMachine
    } else {
        match kept(id) {
            files if files.is_empty() => return None,
            files => match said_beside(id, &files) {
                Some(url) => Whose::Of(url),
                None => Whose::Unsaid(files),
            },
        }
    };
    Some((whose, false))
}

fn is_remote(url: &str) -> bool {
    is_ssh_url(url) || registrable_source(url).is_ok()
}

/// What is kept of repo `id` that an add would hand to its boxes. Not what an add that failed
/// leaves, which is the same whoever adds: skein's own files in a store, its locks, and a clone
/// that never finished.
fn kept(id: &str) -> Vec<PathBuf> {
    let fleet = PathBuf::from(fleet_root());
    let own = crate::state::home::repo(&skein_home(), id);
    let store = crate::state::home::repo_store(&skein_home(), id);
    let mut found: Vec<PathBuf> = Vec::new();
    for part in belongs::of(belongs::Whose::Repo) {
        let at = crate::state::belongs::at(&skein_home(), &fleet, part, id);
        if at != own {
            found.extend(fs::symlink_metadata(&at).is_ok().then_some(at));
            continue;
        }
        for entry in fs::read_dir(&own).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let name = name.to_string_lossy();
            let nothing = name.starts_with('.')
                || ["mirror", "mirror.new", "mirror.old"].contains(&&*name)
                || (path == store && !crate::kit::store_is_used(&store));
            if !nothing {
                found.push(path);
            }
        }
    }
    // The conversations of its boxes, which a box of the same name opens again.
    let talked = boxes_with_conversations(id).into_iter();
    found.extend(talked.map(|name| crate::state::boxes::projects(&skein_home(), &name)));
    found.sort();
    found
}

/// The boxes of repo `id`, live or deleted, whose conversations are kept here, by name.
pub(crate) fn boxes_with_conversations(id: &str) -> Vec<String> {
    let boxes = fs::read_dir(crate::state::boxes::root(&skein_home()));
    let mut names: Vec<String> = (boxes.into_iter().flatten().flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            let of = fs::read_to_string(crate::state::boxes::repo_id(&skein_home(), name));
            of.is_ok_and(|of| of.trim() == id)
                && crate::state::boxes::projects(&skein_home(), name).is_dir()
        })
        .collect();
    names.sort();
    names
}

/// Write beside each conversation kept of `repo`, but those of `boxes`, which repository it was of
/// ([`crate::state::boxes::repo_url`]): its files are about to go, its mirror with them, and nothing
/// else would say it when the repo is added here again. None for a repo that lived only here.
pub(super) fn say_whose_conversations(repo: &Repo, boxes: &[String]) -> Result<(), String> {
    let Some(url) = repo_origin_url(repo).filter(|url| is_remote(url)) else {
        return Ok(());
    };
    let url = url_without_userinfo(&url);
    for name in boxes_with_conversations(&repo.id) {
        if boxes.contains(&name) {
            continue;
        }
        let dir = crate::state::boxes::of_box(&skein_home(), &name);
        let at = crate::state::boxes::repo_url(&skein_home(), &name);
        write_atomic(&at, &dir, url.as_bytes()).map_err(|why| {
            format!("which repository {name}'s conversations are of could not be written: {why}")
        })?;
    }
    Ok(())
}

/// Whose `files`, all that is kept of repo `id`, are, by what [`say_whose_conversations`] wrote:
/// `None` when any is not a conversation it was written beside, or they do not agree.
fn said_beside(id: &str, files: &[PathBuf]) -> Option<String> {
    let names = boxes_with_conversations(id);
    let said: Vec<String> = (names.iter())
        .map(|name| crate::state::boxes::repo_url(&skein_home(), name))
        .map_while(|at| fs::read_to_string(at).ok())
        .map(|url| url.trim().to_string())
        .collect();
    let first = said.first().filter(|url| is_remote(url))?;
    let all = said.len() == files.len() && said.iter().all(|url| same_remote(url, first));
    all.then(|| first.clone())
}

/// Why the repository at `source` cannot be added under `id`: the id is another's, registered now
/// (SKEIN-1505) or removed with its files kept (SKEIN-2137), or it cannot be told whose those files
/// are. `None` when it is free, or this same repository's, however its address is spelled.
pub(super) fn id_collision(repos: &[Repo], id: &str, source: &str) -> Option<String> {
    let (whose, registered) = holder(repos, id)?;
    let named = url_without_userinfo(source.trim());
    let why = match (&whose, registered) {
        (Whose::Of(theirs), _) if same_remote(theirs, source) => return None,
        (Whose::Of(theirs), true) => format!(
            "the repo id {id:?} is already {}, so adding {named} under it would replace that repo \
             and leave its store, memory and boxes pointing at the wrong one. Nothing was changed.",
            url_without_userinfo(theirs)
        ),
        (Whose::Of(theirs), false) => format!(
            "skein keeps the files of {theirs} under the repo id {id:?}, from when it was here \
             before, so adding {named} under it would start it with that repo's history, memory, \
             rules and shared files. Nothing was changed."
        ),
        // Its master copy is the one place its history is kept: an add that took its id would use
        // that copy's mirror as the new repo's and fetch into it (SKEIN-1660).
        (Whose::ThisMachine, _) => format!(
            "the repo id {id:?} is {} a repo that lives only on this machine, so adding {named} \
             under it would fetch into its master copy, the only copy of its history. Nothing was \
             changed.",
            match registered {
                true => "already",
                false => "kept for",
            }
        ),
        (Whose::Unsaid(files), _) => format!(
            "there are files here from a repo that had the id {id:?} before, and nothing says \
             which repository it was: {}. Adding {named} under it could start it with another \
             repo's memory and rules. Nothing was changed.\n  If they are of {named}, `{}` on the \
             fleet says so, and it can then be added.",
            shown(files),
            says_whose(id, &named)
        ),
    };
    Some(format!("{why}\n{}", under_another(repos, id, source)))
}

/// Why a repo that lives only on this machine cannot be added as `id`. Nothing registered can be
/// added again, so any registered repo's id is taken. One removed is judged by its files: a master
/// copy kept from before is this repo, added again (`add_machine_only_repo`).
pub(super) fn name_collision(repos: &[Repo], id: &str) -> Option<String> {
    let (whose, registered) = match repos.iter().any(|r| r.id == id) {
        true => holder(repos, id).unwrap_or((Whose::Unsaid(Vec::new()), true)),
        false => holder(repos, id)?,
    };
    let why = match (whose, registered) {
        (Whose::ThisMachine, false) => return None,
        (Whose::ThisMachine, true) => {
            format!("the name {id:?} is already a repo that lives only on this machine.")
        }
        (Whose::Of(theirs), true) => {
            format!(
                "the name {id:?} is already {}.",
                url_without_userinfo(&theirs)
            )
        }
        (Whose::Unsaid(_), true) => format!("the name {id:?} is already a repo skein has."),
        (Whose::Of(theirs), false) => format!(
            "skein keeps the files of {theirs} under the name {id:?}, from when it was here before, \
             and a repo that lives only on this machine would hand them to its boxes."
        ),
        (Whose::Unsaid(files), false) => format!(
            "there are files here from a repo called {id:?} before, and nothing says which it was: \
             {}. A repo that lives only on this machine would hand them to its boxes.",
            shown(&files)
        ),
    };
    let free = numbered(repos, id);
    Some(format!(
        "{why} Nothing was changed. Choose another name for the new repo, such as {free}."
    ))
}

/// Whose files are under repo id `id`, which is not registered, as a sentence for the import that
/// found some: empty when nothing of the repo itself is here.
pub(crate) fn whose_files(id: &str) -> String {
    match holder(&[], id) {
        Some((Whose::Of(url), _)) => {
            format!(" They are of {url}, which was here before: removing a repo keeps its files.")
        }
        Some((Whose::ThisMachine, _)) => {
            " They are of a repo that lived only on this machine: removing it kept its files."
                .to_string()
        }
        _ => String::new(),
    }
}

/// How `source` is added under an id that is free. The page's dialog takes no id, so what is given
/// is the whole command, on a line of its own that the dialog draws with a Copy.
fn under_another(repos: &[Repo], id: &str, source: &str) -> String {
    let free = free_id(repos, id, source);
    let source = paste_word(&url_without_userinfo(source.trim()));
    let command = format!("skein add {source} --id {free}");
    match crate::fleet::on_the_host(&command) {
        Some(command) => format!(
            "  It needs another id, such as {free}, which this gives it, typed on the computer \
             skein's sandbox runs on:\n    {command}"
        ),
        None => format!(
            "  It needs another id, such as {free}, which this gives it inside skein's VM. There \
             is no way yet to type a skein command there from your computer, and the add dialog \
             names a repo after its address:\n    {command}"
        ),
    }
}

/// An id `source` can be added under: `owner-name`, or `id` with a number.
fn free_id(repos: &[Repo], id: &str, source: &str) -> String {
    let by_owner = crate::gitgate::slug_from_url(source).map(|slug| slug.replace('/', "-"));
    by_owner
        .filter(|name| valid_name(name) && !name.starts_with(VISITING_PREFIX))
        .filter(|name| match holder(repos, name) {
            None => true,
            Some((Whose::Of(theirs), _)) => same_remote(&theirs, source),
            Some(_) => false,
        })
        .unwrap_or_else(|| numbered(repos, id))
}

fn numbered(repos: &[Repo], id: &str) -> String {
    let mut names = (2..).map(|n| format!("{id}-{n}"));
    names.find(|name| holder(repos, name).is_none()).unwrap()
}

fn shown(files: &[PathBuf]) -> String {
    let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    match names.len() {
        0..=3 => names.join(", "),
        n => format!("{} and {} more", names[..3].join(", "), n - 3),
    }
}

/// The command that says the files under `id` are of `source`: a mirror with that `origin`, which
/// the next fetch fills.
fn says_whose(id: &str, source: &str) -> String {
    let mirror = paste_word(&mirror_path(id).to_string_lossy());
    let origin = paste_word(source);
    format!(
        "git init -q --bare {mirror} && git -C {mirror} config remote.origin.url {origin} && \
         git -C {mirror} config remote.origin.fetch '+refs/*:refs/*'"
    )
}

/// Do these two URLs reach the same repository? By `owner/name` on GitHub, which ignores case, and
/// by host and path elsewhere, where a path's case is the host's to interpret.
fn same_remote(a: &str, b: &str) -> bool {
    use crate::gitgate::{same_repo, slug_from_url};
    if let (Some(a), Some(b)) = (slug_from_url(a), slug_from_url(b)) {
        return same_repo(&a, &b);
    }
    let place = |url: &str| {
        let url = url.trim().trim_end_matches('/');
        let url = url.strip_suffix(".git").unwrap_or(url);
        let scheme = url.split_once("://");
        let rest = scheme.map_or(url, |(_, rest)| rest);
        // Without a scheme it is `git@host:path`; with one, a colon is before a port.
        let (host, path) = match scheme {
            Some(_) => rest.split_once('/'),
            None => rest.split_once(':'),
        }
        .unwrap_or((rest, ""));
        let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        let host = host.strip_suffix(":443").unwrap_or(host);
        (host.to_ascii_lowercase(), path.to_string())
    };
    place(a) == place(b)
}
