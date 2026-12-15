//! A test that pins one refusal, and the others the same action can legitimately give.
//!
//! One file for both test tiers, as `box_script.rs` beside it is: `src/testutil.rs` declares it as
//! a module of the library's tests, and `tests/common/mod.rs` `#[path]`-includes it into every
//! integration binary. `super::skip` is each tier's own `skip`, so a skip here is refused under
//! `$SKEIN_TESTS_NO_SKIP` exactly as a guard's is.

/// Assert that a refusal is the one this test pins, or SKIP naming the OTHER real refusal that
/// answered instead.
///
/// **The defect this exists for is a class** (SKEIN-433, the same shape as SKEIN-396 and
/// SKEIN-413). An assertion written as
///
/// ```ignore
/// assert!(err.contains("no registered repo"), "the refusal must say ...: {err}");
/// ```
///
/// says exactly one thing about every answer it did not expect: *this refusal is malformed*. When
/// the action it drives has more than one real refusal and a different one fires (correctly, about
/// something the test was not asking), the report sends the reader to the refusal's wording. The
/// launch suite once failed with "the refusal must say the sandbox was left alone: copying the
/// boxes out needs about 706 MiB and the host has 352 MiB free". Skein was right and the test was
/// right; only the report was wrong, and wrong in the expensive direction.
///
/// So a test that pins one refusal says which others it RECOGNISES, and an unrecognised one is
/// still a failure: that is the case the assertion was written for, and it keeps it.
///
/// * `wanted`: the refusal this test is about, as substrings that must ALL be present.
/// * `others`: `(marker, what it means)` for each other legitimate refusal of the same action that
///   depends on the machine rather than on the test's inputs. The meaning is what the skip says.
/// * `covering`: what is not being covered when this skips, in the reader's terms.
///
/// Which sites carry this, and why the rest do not, is `docs/refusal-pins.md`.
///
/// Returns `true` when the pinned refusal fired, `false` after skipping.
///
/// **An empty `wanted` is a panic rather than a match.** `iter().all()` over nothing is `true`, so
/// a pin with no markers would accept every answer including the wrong ones (SKEIN-647, one layer
/// in).
///
/// **A timeout is never an `other`.** A deadline refusal is also exactly what a hang regression
/// produces, so recognising one as legitimate would turn the regression into a skip.
#[track_caller]
pub fn pinned_refusal(err: &str, wanted: &[&str], others: &[(&str, &str)], covering: &str) -> bool {
    assert!(
        !wanted.is_empty(),
        "{covering}: pinned_refusal was given NO marker for the refusal it pins, and a pin that \
         matches everything would report this as covered whatever skein said. What skein said: \
         {err}"
    );
    if wanted.iter().all(|w| err.contains(w)) {
        return true;
    }
    if let Some((marker, meaning)) = others.iter().find(|(m, _)| err.contains(m)) {
        // One line, because `skip` writes one and `tools/noskip-check.py` reads them back per line:
        // the line that carries the marker, since a stderr refusal need not lead with it.
        let said = err.lines().find(|l| l.contains(marker)).unwrap_or(err);
        super::skip(&format!(
            "{covering}: skein refused for a different real reason, {meaning}. It said: {said} \
             (matched {marker:?}; this test pins {wanted:?})"
        ));
        return false;
    }
    panic!(
        "{covering}: the refusal is neither the one this test pins nor any this test recognises, \
         so it is the malformation this assertion exists for.\n  pinned: {wanted:?}\n  \
         recognised as other legitimate refusals: {:?}\n  what skein said: {err}",
        others.iter().map(|(m, _)| *m).collect::<Vec<_>>()
    );
}

/// The refusal `github::call_as` gives when there is no `curl` to read GitHub with. The library's
/// tests that drive a real `curl` against a local stand-in recognise it rather than blaming the
/// wording they pin.
pub const NO_CURL: (&str, &str) = (
    "curl is not installed",
    "this machine has no curl on PATH, and skein reads GitHub with it",
);

/// The refusal `gitgate::mint::sign_jwt` gives when there is no `openssl` to sign with: the spawn's
/// not-found error, which is English whatever the locale, since Rust never calls `setlocale`. Only
/// a test whose fixture makes its key without openssl can meet it: the ones that generate a key
/// with it fail at that `unwrap`, which already names the missing program.
pub const NO_OPENSSL: (&str, &str) = (
    "openssl: No such file or directory",
    "this machine has no openssl on PATH, and skein signs the App's JWT with it",
);
