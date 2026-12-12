//! What this warden can do, derived from what is linked (§8.3).
//!
//! **Not read from config, and not a runtime switch.** Each doer is its own module behind its own
//! Cargo feature, so a warden built without one does not contain it: a runtime check falls to a bug
//! in the check, and absent code falls to nothing. That is the whole of §8.3's argument and it only
//! holds if the list below is computed from `cfg!` rather than from anything a file could say.
//!
//! **The two reporting endpoints are not here**, and their absence is the point. The audit sink
//! and fleet observation have no feature and cannot be removed — §8.3 states this as the
//! deliberate exception to §12.10: a capability that *performs* something may be left unbuilt; one
//! that only *reports* may not, or the design loses the ability to see and to account for itself.
//!
//! **Every doer ships by default.** An earlier draft of the design shipped `create` only, and resize
//! is destroy + create (§7.3) — so a create-only warden cannot resize, which is the commonest
//! lifecycle operation after create, nor retire a tombstone (§2.6). Making `destroy` optional made
//! `resize` optional by accident. What compile-time removal is *for* is a machine that should never
//! destroy a fleet — a shared or long-lived host — which is a choice someone makes.
//!
//! And the rule that matters at the other end: **advertisement decides what skein OFFERS; it never
//! decides what skein BELIEVES.** A malicious endpoint advertises whatever makes skein show a
//! button. This list is a courtesy to the client's UI, not evidence about anything.

use serde::Serialize;

/// A thing this warden may be asked to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Capability {
    /// Make the fleet sandbox. Removable: `--no-default-features`.
    Create,
    /// Destroy it. Removable, and removing it removes resize with it.
    Destroy,
    /// Open a host port mapping — `sbx ports <sandbox> --publish HOST:SANDBOX/tcp`. Removable.
    ///
    /// **Publishing opens a host port into the network namespace every box shares, which is why it
    /// stays a prompted act (§9.4).** The warden performs it now, but only after the person types
    /// the operation id at its terminal — the same approval every doer waits for — so the person
    /// stays in the decision. Nothing makes it pre-approvable: there is no field on the wire that
    /// could say yes (`serve::Asked` refuses unknown fields), and a refusal is re-asked rather than
    /// replayed (SKEIN-1130).
    Publish,
    /// Withdraw a host port mapping — `sbx ports <sandbox> --unpublish HOST:SANDBOX`. Removable.
    ///
    /// The mirror of [`Capability::Publish`], and the two are separate doers on purpose: each
    /// refuses the other's flag by name (`doer::argv_publish`, `doer::argv_unpublish`), so a
    /// warden built with one cannot be talked into the other.
    Unpublish,
    /// Keep an SSH tunnel open to another of the person's machines — `ssh -N -L
    /// 127.0.0.1:LOCAL:127.0.0.1:REMOTE` — and reopen it when it drops (SKEIN-1752). Removable.
    ///
    /// **The one doer that keeps something running rather than running something once.** It uses
    /// the host's own SSH keys and `known_hosts`, which never enter the sandbox, and both ends of
    /// the forward are loopback: the opened port answers this host alone, and the far end is the
    /// other machine's own loopback, so the doer cannot be aimed at anything else on its network
    /// (`crate::tunnel`, and `doer::argv_tunnel` for the shape it accepts).
    Tunnel,
    /// End a tunnel this warden keeps, or one a warden before it left running (SKEIN-1794).
    /// Removable.
    ///
    /// The mirror of [`Capability::Tunnel`], as unpublish is of publish: closing and opening are
    /// not the same act, and a warden may be built with either alone. It takes the same line the
    /// tunnel was opened with and only ever ends an `ssh` running exactly that line
    /// (`crate::tunnel::close`); nothing it does starts one.
    Untunnel,
}

impl Capability {
    pub fn name(self) -> &'static str {
        match self {
            Capability::Create => "create",
            Capability::Destroy => "destroy",
            Capability::Publish => "publish",
            Capability::Unpublish => "unpublish",
            Capability::Tunnel => "tunnel",
            Capability::Untunnel => "untunnel",
        }
    }
}

/// The doers this binary was built with, in a stable order.
///
/// Computed from `cfg!`, which is the only way the claim "derived from what is linked" can be true.
/// A `Vec` rather than a const array because the length is a build-time fact and Rust cannot size an
/// array by `cfg!` without repeating the whole expression.
pub fn linked() -> Vec<Capability> {
    let mut all = Vec::new();
    if cfg!(feature = "create") {
        all.push(Capability::Create);
    }
    if cfg!(feature = "destroy") {
        all.push(Capability::Destroy);
    }
    if cfg!(feature = "publish") {
        all.push(Capability::Publish);
    }
    if cfg!(feature = "unpublish") {
        all.push(Capability::Unpublish);
    }
    if cfg!(feature = "tunnel") {
        all.push(Capability::Tunnel);
    }
    if cfg!(feature = "untunnel") {
        all.push(Capability::Untunnel);
    }
    all
}

/// Is this doer in this binary?
pub fn is_linked(capability: Capability) -> bool {
    linked().contains(&capability)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default build has both, and the reason is `resize`.
    ///
    /// Resize is destroy + create (§7.3). A default that shipped `create` alone would make the
    /// commonest lifecycle operation after create unavailable — by accident, which is how the
    /// earlier draft did it.
    ///
    /// Gated, because §13 requires this crate be built and tested **once per doer, plus the minimal
    /// build and the default**, and this assertion is about exactly one of those — the default.
    /// Compiled into every one of them it fails all but that one — which it did, unseen, because
    /// `cargo test` at the root runs the default build and nothing ran the rest.
    ///
    /// §13 says it that way, and not as a count, for the reason this comment used to demonstrate:
    /// it read "four ways" and was written when there were two doers, so `unpublish` made the
    /// number wrong while the rule it stood for stayed exactly right.
    /// `the_advertised_set_is_the_compiled_set` below is the one that has to hold in every build,
    /// and it does: it asks `cfg!` the same question the code asks.
    #[cfg(all(feature = "create", feature = "destroy"))]
    #[test]
    fn the_default_build_can_destroy_because_resize_is_destroy_and_create() {
        assert!(
            is_linked(Capability::Create) && is_linked(Capability::Destroy),
            "the default build must ship both doers, or a fleet cannot be resized: {:?}",
            linked()
        );
    }

    /// The list is what is linked, not a list of everything the type can name.
    ///
    /// If these two ever disagree in the default build, `linked()` has stopped being computed and
    /// started being written down — which is the failure §8.3 is about.
    #[test]
    fn the_advertised_set_is_the_compiled_set() {
        for capability in [
            Capability::Create,
            Capability::Destroy,
            Capability::Publish,
            Capability::Unpublish,
            Capability::Tunnel,
            Capability::Untunnel,
        ] {
            assert_eq!(
                is_linked(capability),
                match capability {
                    Capability::Create => cfg!(feature = "create"),
                    Capability::Destroy => cfg!(feature = "destroy"),
                    Capability::Publish => cfg!(feature = "publish"),
                    Capability::Unpublish => cfg!(feature = "unpublish"),
                    Capability::Tunnel => cfg!(feature = "tunnel"),
                    Capability::Untunnel => cfg!(feature = "untunnel"),
                },
                "{} is advertised on evidence other than being compiled",
                capability.name()
            );
        }
    }
}
