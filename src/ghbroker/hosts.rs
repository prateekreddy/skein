//! Which hosts the broker opens, and what a request to one of them is about: a repository, or one of
//! the few endpoints that name none.

/// The hosts on which GitHub reads a user's token from the `Authorization` header, and so the only
/// hosts on which the broker terminates TLS and swaps a placeholder for the token it stands for.
///
/// Taken from GitHub's own lists, not from memory: `github.com` (git over HTTPS, and the Git LFS
/// batch API, which git-lfs derives from the remote as `<remote>/info/lfs`), `api.github.com` (REST
/// and GraphQL), `uploads.github.com` (the release-asset upload endpoint in GitHub's REST
/// reference, "Upload a release asset"), and `codeload.github.com` and `raw.githubusercontent.com`,
/// which the meta API's `domains` list (`https://api.github.com/meta`) names for archive downloads
/// and raw file content, both of which accept a token for a private repository.
///
/// What is deliberately not here: the rest of `*.githubusercontent.com` (`objects`,
/// `release-assets`, the LFS media hosts) is reached through a signed URL GitHub hands out after an
/// authenticated request, so it never needs the token and is passed through as a plain tunnel;
/// `gist.github.com` is not a host the credential helper answers for, so no box holds a placeholder
/// for it.
pub const BROKERED: &[&str] = &[
    "github.com",
    "api.github.com",
    "uploads.github.com",
    "codeload.github.com",
    "raw.githubusercontent.com",
];

/// Whether `host` is one the broker opens. Exact names only: a subdomain this list does not name is
/// a tunnel like any other host.
pub fn brokered(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    BROKERED.iter().any(|h| *h == host)
}

/// What a request to one of [`BROKERED`]'s hosts is about, as far as its path says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum About {
    /// The repository `owner/name`, in lower case: GitHub's names are case-insensitive.
    Repo(String),
    /// A repository by GitHub's number for it, `/repositories/<id>/…`. GitHub's own `Link` headers
    /// name one this way, so every page after the first of `gh api --paginate` is one of these.
    RepoId(u64),
    /// An endpoint of [`NO_REPO`]: it names no repository.
    NoRepo,
    /// A path that is none of those, by its shape.
    Unlisted(String),
    /// A path whose segments do not say one plain thing: a dot segment, plain or encoded, an empty
    /// one, or an owner or name with an encoded character. By its shape.
    Unclear(String),
}

/// **Every endpoint of `api.github.com` that names no repository and gets a repository's token**: the
/// ones `gh` itself calls, read out of its source (cli/cli, `safeurl.JoinPath`, December 2026), and
/// `rate_limit`. git calls none, and Git LFS none on this host. `*` is any one segment.
///
/// What each answers is bounded by the token's own reach at GitHub. An endpoint that is not here is
/// refused, whoever may have a use for it: one that names a repository in another place in its path
/// (`/user/starred/<owner>/<name>`, `/orgs/<org>/teams/<team>/repos/<owner>/<name>`) would otherwise
/// pass for one that names none.
///
/// GitHub's `Link` headers write `/orgs/<name>` as `/organizations/<id>` and `/users/<name>` as
/// `/user/<id>`; [`about`] reads those as what they stand for.
pub const NO_REPO: &[&str] = &[
    // The root: `gh auth status` and `gh auth login` read the token's scopes off its headers.
    "",
    // Most of `gh`: `gh pr`, `gh issue`, `gh repo` and more.
    "graphql",
    // What `gh` asks before it uses a feature, and the domains `gh attestation` trusts.
    "meta",
    // Not in gh's own commands; GitHub's documented way to see what a token has left. No data.
    "rate_limit",
    // `gh api user`, `gh codespace`, `gh status`, `gh repo create`.
    "user",
    "user/repos",
    "orgs/*/repos",
    "orgs/*/teams/*",
    "users/*",
    "users/*/received_events",
    "notifications",
    "licenses",
    "licenses/*",
    "gitignore/templates",
    "gitignore/templates/*",
    // `gh ssh-key` and `gh gpg-key`.
    "user/keys",
    "user/keys/*",
    "user/ssh_signing_keys",
    "user/gpg_keys",
    "user/gpg_keys/*",
    "users/*/keys",
    "users/*/ssh_signing_keys",
    "users/*/gpg_keys",
    // `gh search`, and `gh skill search`.
    "search/code",
    "search/commits",
    "search/issues",
    "search/repositories",
    // `gh gist`.
    "gists",
    "gists/*",
    // `gh secret` and `gh variable` for an organization or the user, with the list of repositories
    // each is shared with, whose address comes from GitHub's answer.
    "orgs/*/actions/secrets",
    "orgs/*/actions/secrets/*",
    "orgs/*/actions/secrets/*/repositories",
    "orgs/*/agents/secrets",
    "orgs/*/agents/secrets/*",
    "orgs/*/agents/secrets/*/repositories",
    "orgs/*/codespaces/secrets",
    "orgs/*/codespaces/secrets/*",
    "orgs/*/codespaces/secrets/*/repositories",
    "orgs/*/dependabot/secrets",
    "orgs/*/dependabot/secrets/*",
    "orgs/*/dependabot/secrets/*/repositories",
    "orgs/*/actions/variables",
    "orgs/*/actions/variables/*",
    "orgs/*/actions/variables/*/repositories",
    "user/codespaces/secrets/*/repositories",
    // `gh codespace`; `user/codespaces/*/*` is a codespace's `start` and `stop`, and a secret.
    "user/codespaces",
    "user/codespaces/*",
    "user/codespaces/*/*",
    "orgs/*/codespaces",
    "orgs/*/members/*/codespaces",
    "orgs/*/members/*/codespaces/*",
    "orgs/*/members/*/codespaces/*/stop",
    // `gh ruleset view`, `gh attestation verify --owner`, `gh event`.
    "orgs/*/rulesets/*",
    "orgs/*/attestations/*",
    "event-subscriptions",
    "event-subscriptions/*",
    "event-subscriptions/*/events",
];

/// What a request to `host` for `path` is about. Pure, and never a guess: a path that could be read
/// two ways is [`About::Unclear`].
pub fn about(host: &str, path: &str) -> About {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let mut parts: Vec<&str> = path.strip_prefix('/').unwrap_or("//").split('/').collect();
    // One slash at the end says nothing: `gh api repos/o/r/contents/` lists the top directory.
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let shape = shape(&host, &parts);
    let empty = parts.len() > 1 && parts.iter().any(|p| p.is_empty());
    if empty || parts.iter().any(|p| climbs(p)) {
        return About::Unclear(shape);
    }
    let named = |owner: Option<&&str>, name: Option<&&str>| match (owner, name) {
        (Some(owner), Some(name)) => {
            let name = name.strip_suffix(".git").unwrap_or(name);
            match plain(owner) && plain(name) {
                true => About::Repo(format!("{owner}/{name}").to_ascii_lowercase()),
                false => About::Unclear(shape.clone()),
            }
        }
        _ => About::Unlisted(shape.clone()),
    };
    match host.as_str() {
        // `/repos/{owner}/{repo}/…`, the REST shape.
        "api.github.com" | "uploads.github.com" if parts[0].eq_ignore_ascii_case("repos") => {
            named(parts.get(1), parts.get(2))
        }
        "api.github.com" if parts[0].eq_ignore_ascii_case("repositories") => {
            match parts.get(1).filter(|id| digits(id)).map(|id| id.parse()) {
                Some(Ok(id)) => About::RepoId(id),
                _ => About::Unlisted(shape),
            }
        }
        "api.github.com" if names_none(&parts) => About::NoRepo,
        // `/{owner}/{repo}[.git]/…`: git's smart HTTP, LFS, archives and raw content.
        "github.com" | "codeload.github.com" | "raw.githubusercontent.com" => {
            named(parts.first(), parts.get(1))
        }
        _ => About::Unlisted(shape),
    }
}

/// Whether `parts` is an endpoint of [`NO_REPO`].
fn names_none(parts: &[&str]) -> bool {
    let mut parts = parts.to_vec();
    if parts[0] == "organizations" && parts.get(1).is_some_and(|id| digits(id)) {
        parts[0] = "orgs";
    }
    if parts[0] == "user" && parts.len() > 2 && digits(parts[1]) {
        parts[0] = "users";
    }
    let one_segment = |p: &str| !decoded(p).contains(['/', '\\']);
    NO_REPO.iter().any(|listed| {
        let listed: Vec<&str> = listed.split('/').collect();
        listed.len() == parts.len()
            && listed
                .iter()
                .zip(&parts)
                .all(|(want, got)| want == got || (*want == "*" && one_segment(got)))
    })
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `s` is an owner's or repository's name as it stands, nothing in it encoded.
pub(super) fn plain(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `segment` with its percent-encoding undone, however many times it was done.
fn decoded(segment: &str) -> String {
    let mut bytes = segment.as_bytes().to_vec();
    loop {
        let hex = |at: usize| {
            let two = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            two.bytes()
                .all(|b| b.is_ascii_hexdigit())
                .then(|| u8::from_str_radix(two, 16).ok())?
        };
        let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
        while at < bytes.len() {
            match (bytes[at] == b'%').then(|| hex(at)).flatten() {
                Some(b) => {
                    out.push(b);
                    at += 3;
                }
                None => {
                    out.push(bytes[at]);
                    at += 1;
                }
            }
        }
        if out.len() == bytes.len() {
            return String::from_utf8_lossy(&out).into_owned();
        }
        bytes = out;
    }
}

/// Whether `segment` is, or holds behind an encoded slash, a dot segment. An encoded slash alone is
/// ordinary: `gh` writes the branch `fix/x` as `fix%2Fx`.
fn climbs(segment: &str) -> bool {
    decoded(segment)
        .split(['/', '\\'])
        .any(|p| matches!(p, "." | ".."))
}

/// `host` and the path's shape, for a refusal: the first segment, and `*` for each after it, so
/// nothing a box put in a path is repeated back into a log.
fn shape(host: &str, parts: &[&str]) -> String {
    let first = match parts[0] {
        "" => "",
        p if plain(p) && p.len() <= 40 => p,
        _ => "*",
    };
    let rest = if parts.len() > 7 {
        "/…".into()
    } else {
        "/*".repeat(parts.len() - 1)
    };
    format!("{host}/{first}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(slug: &str) -> About {
        About::Repo(slug.into())
    }

    #[test]
    fn a_request_is_about_the_repository_its_path_names() {
        let cases = [
            (
                "github.com",
                "/o/r.git/info/refs?service=git-receive-pack",
                "o/r",
            ),
            ("github.com", "/O/R/git-upload-pack", "o/r"),
            ("github.com", "/o/r.git/info/lfs/objects/batch", "o/r"),
            ("api.github.com", "/repos/o/r", "o/r"),
            ("api.github.com", "/repos/o/r/contents/", "o/r"),
            ("api.github.com", "/repos/o/r/branches/fix%2Fx", "o/r"),
            ("api.github.com", "/repos/o/r/contents/a...b/.github", "o/r"),
            ("api.github.com", "/Repos/o/other/pulls", "o/other"),
            (
                "uploads.github.com",
                "/repos/o/r/releases/1/assets?name=a",
                "o/r",
            ),
            ("codeload.github.com", "/o/r/tar.gz/main", "o/r"),
            ("raw.githubusercontent.com", "/o/r/main/README.md", "o/r"),
        ];
        for (host, path, want) in cases {
            assert_eq!(about(host, path), repo(want), "{host}{path}");
        }
    }

    /// Every way of naming a repository that is not `/repos/<owner>/<name>` is something other than
    /// "names none". What fails it: `about` answering `NoRepo` for a path it could not read.
    #[test]
    fn a_path_that_is_not_plain_never_names_no_repository() {
        let api = "api.github.com";
        assert_eq!(about(api, "/repositories/12/issues"), About::RepoId(12));
        assert_eq!(about(api, "/Repositories/12"), About::RepoId(12));
        for path in [
            "/repos/o/r/../../o/other",
            "/repos/o/r/%2e%2E/x",
            "/repos/o/r/contents/%252e%252e/x",
            "/repos/o/r/contents/a%2F..%2Fb",
            "/user/../repos/o/other",
            "/./user",
            "//repos/o/other",
            "/repos//o/other",
            "/repos/o/r//x",
            "/repos/o%2Fother/pulls",
            "/repos/o/%6fther",
            "/repos/o/.git",
            "",
        ] {
            assert!(
                matches!(about(api, path), About::Unclear(_)),
                "{path}: {:?}",
                about(api, path)
            );
        }
        for path in [
            "/repos/o",
            "/repos%2Fo%2Fother",
            "/repositories",
            "/repositories/12%2Fissues",
            "/repositories/99999999999999999999",
            "/user/starred/o/other",
            "/orgs/o/teams/t/repos/o/other",
            "/orgs/o/actions/secrets/S/repositories/12",
            "/users/o%2Fother",
            "/organizations/o/repos",
        ] {
            assert!(
                matches!(about(api, path), About::Unlisted(_)),
                "{path}: {:?}",
                about(api, path)
            );
        }
        assert!(matches!(about("github.com", "/o"), About::Unlisted(_)));
        assert!(matches!(
            about("uploads.github.com", "/user"),
            About::Unlisted(_)
        ));
        assert!(matches!(about("example.com", "/o/r"), About::Unlisted(_)));
    }

    #[test]
    fn the_listed_endpoints_name_no_repository() {
        for path in [
            "/",
            "/graphql",
            "/user",
            "/user?x=1",
            "/user/repos?page=2",
            "/user/keys/5",
            "/users/someone",
            "/search/issues?q=repo:o/r",
            "/orgs/o/repos",
            // The second page of `/orgs/o/repos` and of `/users/someone/keys`, as GitHub links them.
            "/organizations/7/repos?page=2",
            "/user/7/keys?page=2",
            "/gitignore/templates/C++",
        ] {
            assert_eq!(about("api.github.com", path), About::NoRepo, "{path}");
        }
    }

    #[test]
    fn a_shape_repeats_nothing_but_the_first_segment() {
        assert_eq!(
            about("api.github.com", "/enterprises/acme/x?q=y"),
            About::Unlisted("api.github.com/enterprises/*/*".into())
        );
        assert_eq!(
            about("api.github.com", "/a%2Fb/../c"),
            About::Unclear("api.github.com/*/*/*".into())
        );
    }

    #[test]
    fn only_the_named_hosts_are_opened() {
        assert!(brokered("github.com"));
        assert!(brokered("API.github.com."));
        assert!(!brokered("objects.githubusercontent.com"));
        assert!(!brokered("github.com.example.org"));
        assert!(!brokered("example.com"));
    }
}
