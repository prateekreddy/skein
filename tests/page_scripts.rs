//! What the page builds as an `href`, read out of its source.
//!
//! This file held two more checks until the swap (SKEIN-1734): that no page declares at its top
//! level a name the shared bundle declares, and that no page declares one name twice. A page and
//! the bundle are classic scripts sharing one global scope, so the first is a blank page
//! (`c33fba3` gave the bundle a `slug` that the old page already had as a `const`) and the second a
//! caller silently rewired (SKEIN-225). `cockpit/build.mjs` refuses both shapes for the page it
//! builds (`clashes` in `cockpit/names.mjs`, SKEIN-1757), with a tokenizer and under each part's
//! own file name, and `cockpit::tests::the_cockpit_bundle_is_not_stale` runs that build. The two
//! checks here covered only `src/web/index.html` and `src/web/v2.html`, a column-0 copy of the same
//! rule, and went with those pages.

/// **Every `href` the page builds by hand goes through `safeHref`, not through `esc`** (SKEIN-602).
///
/// `esc` encodes `& < > " '` and nothing else, which is right for text and not enough for a URL:
/// `javascript:alert(1)` contains none of those characters and survives it byte for byte. The page
/// had **eight** anchors built that way, and every one of them renders a URL that arrived from the
/// GitHub API — a failing check's `detailsUrl`/`targetUrl` is written by whoever configured the
/// check, so "it came from GitHub" is not "we wrote it". The queue drew one of them for any PR with
/// a failing check, with no click needed.
///
/// Read out of the source rather than by rendering, for the reason the neighbouring scans are:
/// what is being asserted is that a *shape* is absent, and a shape that is absent cannot be
/// exercised. A behavioural test would have to guess which of the eight somebody reintroduces.
///
/// **What makes this fail**: writing `href="${esc(whatever)}"` anywhere in the page again. The one
/// permitted occurrence is inside `link()` itself, where the value has already been through
/// `safeHref` and `esc` is quoting an attribute rather than judging a scheme.
///
/// A hand-built href is permitted where the line that builds it, or the line above it, has judged
/// the address first (SKEIN-1731): `safeHref`, or `idnSsoUrl`
/// (cockpit/src/identities.mjs), which passes only a page on `https://github.com/`. That is the
/// shape `src/web/next/identities.js`'s `idsLink` is in: the arrow's condition on one line, the
/// anchor on the next.
#[test]
fn no_anchor_in_the_page_takes_its_href_straight_from_esc() {
    for path in ["src/web/next.html"] {
        let page =
            std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
                .expect("read the cockpit page");
        let offenders = unjudged_hrefs(&page);
        assert!(
            offenders.is_empty(),
            "these anchors in {path} take an href straight from `esc`, which passes \
             `javascript:` through untouched — use `link(url, inner)`, which asks `safeHref` \
             first and degrades to plain text when the scheme is not one this page will follow:\n{}",
            offenders
                .iter()
                .map(|(n, l)| format!("  {n}: {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// Every line of `page` that builds `href="${esc(` without a judge of the address on it or on the
/// line above, as `(1-based line, the line)`.
fn unjudged_hrefs(page: &str) -> Vec<(usize, String)> {
    let lines: Vec<&str> = page.lines().collect();
    let judged = |l: &str| l.contains("safeHref(") || l.contains("idnSsoUrl(");
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.contains("href=\"${esc("))
        // `link()`'s own line, which is the sanctioned one: `safeHref` has already judged the
        // string and `esc` is doing the job it is right for — quoting an attribute value.
        .filter(|(_, l)| !l.contains("safe === null ? inner"))
        .filter(|(i, l)| !judged(l) && !(*i > 0 && judged(lines[i - 1])))
        .map(|(i, l)| (i + 1, l.trim().to_string()))
        .collect()
}

/// The judge must be on the line or the one above: an address judged three lines up, or not at
/// all, is still an offender.
#[test]
fn an_href_is_excused_only_by_a_judge_next_to_it() {
    let judged = "const a = l => (idnSsoUrl(l.href)\n  ? `<a href=\"${esc(l.href)}\">` : \"\");\n";
    assert!(
        unjudged_hrefs(judged).is_empty(),
        "the idsLink shape is excused"
    );
    let far = "idnSsoUrl(u);\nconst x = 1;\nconst y = `<a href=\"${esc(u)}\">`;\n";
    assert_eq!(
        unjudged_hrefs(far).len(),
        1,
        "a judge two lines up excuses nothing"
    );
    assert_eq!(unjudged_hrefs("`<a href=\"${esc(u)}\">`").len(), 1);
}
