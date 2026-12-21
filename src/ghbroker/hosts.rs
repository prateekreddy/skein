//! Which hosts the broker opens, and which repository a request to one of them is about.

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

/// The repository, `owner/name` in lower case, that a request to `host` for `path` acts on, when
/// the path says; `None` when it names no repository (GraphQL, `/user`, a search).
///
/// GitHub's names are case-insensitive, so the answer is lower-cased and compared that way.
pub fn repo_of(host: &str, path: &str) -> Option<String> {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut parts = path.trim_start_matches('/').split('/');
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let (owner, name) = match host.as_str() {
        // `/repos/{owner}/{repo}/…`, the REST shape.
        "api.github.com" | "uploads.github.com" => match parts.next() {
            Some("repos") => (parts.next()?, parts.next()?),
            _ => return None,
        },
        // `/{owner}/{repo}[.git]/…`: git's smart HTTP, LFS, archives and raw content.
        "github.com" | "codeload.github.com" | "raw.githubusercontent.com" => {
            (parts.next()?, parts.next()?)
        }
        _ => return None,
    };
    let name = name.strip_suffix(".git").unwrap_or(name);
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!("{owner}/{name}").to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_about_the_repository_its_path_names() {
        let cases = [
            (
                "github.com",
                "/o/r.git/info/refs?service=git-receive-pack",
                Some("o/r"),
            ),
            ("github.com", "/O/R/git-upload-pack", Some("o/r")),
            ("github.com", "/o/r.git/info/lfs/objects/batch", Some("o/r")),
            ("api.github.com", "/repos/o/r/pulls", Some("o/r")),
            (
                "uploads.github.com",
                "/repos/o/r/releases/1/assets?name=a",
                Some("o/r"),
            ),
            ("api.github.com", "/graphql", None),
            ("api.github.com", "/user", None),
            ("api.github.com", "/repos/o", None),
            ("codeload.github.com", "/o/r/tar.gz/main", Some("o/r")),
            (
                "raw.githubusercontent.com",
                "/o/r/main/README.md",
                Some("o/r"),
            ),
            ("example.com", "/o/r", None),
        ];
        for (host, path, want) in cases {
            assert_eq!(repo_of(host, path).as_deref(), want, "{host}{path}");
        }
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
