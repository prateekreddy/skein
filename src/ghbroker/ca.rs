//! The fleet's broker CA: the certificate only boxes trust, and the leaf certificates it signs.
//!
//! Made once per fleet with rcgen (ECDSA P-256) and kept under `private/ghbroker/`, which no box
//! reads: the key as PKCS#8 DER (`ca.key`, 0600, through [`crate::secret::write_bytes`]), the
//! certificate as PEM (`ca.pem`), which `skein box-start` copies into each box's state.
//!
//! **Name-constrained to GitHub.** The CA carries an X.509 name constraint permitting only
//! `github.com` and `githubusercontent.com` and their subdomains. A key that leaked could then sign
//! for nothing but GitHub's own names, and git (OpenSSL), gh (Go), curl, node and python all refuse
//! a certificate outside a constraint. It is what keeps "a CA every box trusts" from meaning "a CA
//! that can impersonate every site to every box".
//!
//! **Reloading.** rcgen 0.13 without its `x509-parser` feature cannot read a certificate back, and
//! signing a leaf needs the issuer's name and key, not its certificate's bytes. So the issuer is
//! rebuilt from the same parameters and the stored key: the name and the key identifier are the
//! same, which is all a leaf records of its issuer, and clients check the leaf against the copy
//! they were given.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The distinguished name every fleet's broker CA has.
const CA_NAME: &str = "skein GitHub broker CA";

/// The names a broker certificate may ever be for: see the module note.
const PERMITTED: &[&str] = &["github.com", "githubusercontent.com"];

/// The CA, loaded: the key it signs with and the issuer rebuilt around it.
pub struct Ca {
    key: rcgen::KeyPair,
    issuer: rcgen::Certificate,
    /// The certificate boxes trust, PEM, as it was written.
    pem: String,
    /// One key for every leaf, made at load: a leaf key lives in memory only and dies with the
    /// broker, so there is nothing to gain from one per host.
    leaf_key: rcgen::KeyPair,
}

impl std::fmt::Debug for Ca {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ca { <key> }")
    }
}

fn key_path(dir: &Path) -> PathBuf {
    dir.join("ca.key")
}

/// Where the CA's certificate is kept, PEM: the file a box's start copies.
pub fn cert_path(dir: &Path) -> PathBuf {
    dir.join("ca.pem")
}

fn ca_params() -> Result<rcgen::CertificateParams, String> {
    let mut params =
        rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, CA_NAME);
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    params.name_constraints = Some(rcgen::NameConstraints {
        permitted_subtrees: PERMITTED
            .iter()
            .map(|n| rcgen::GeneralSubtree::DnsName(n.to_string()))
            .collect(),
        excluded_subtrees: Vec::new(),
    });
    params.not_before = rcgen::date_time_ymd(2026, 1, 1);
    params.not_after = rcgen::date_time_ymd(2046, 1, 1);
    Ok(params)
}

/// PEM around DER, for the one certificate this module writes as text.
pub fn pem(label: &str, der: &[u8]) -> String {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

impl Ca {
    /// The CA in `dir`, made there if it has none. `dir` must be under `private/`: the key is
    /// written through [`crate::secret::write_bytes`], which refuses anywhere else.
    pub fn in_dir(dir: &Path) -> Result<Ca, String> {
        if let Some(ca) = Ca::read(dir)? {
            return Ok(ca);
        }
        crate::secret::make_dir(dir)?;
        let key = rcgen::KeyPair::generate().map_err(|e| format!("making the broker CA: {e}"))?;
        let cert = ca_params()?
            .self_signed(&key)
            .map_err(|e| format!("making the broker CA: {e}"))?;
        // The key first: a certificate on disk whose key is not is one boxes would trust and no
        // broker could sign under.
        crate::secret::write_bytes(&key_path(dir), &key.serialize_der())?;
        crate::util::write_atomic(
            &cert_path(dir),
            dir,
            pem("CERTIFICATE", cert.der()).as_bytes(),
        )?;
        Ca::read(dir)?.ok_or_else(|| {
            format!(
                "the broker CA just written in {} does not read back",
                dir.display()
            )
        })
    }

    /// The CA in `dir`: `None` when either file is missing or empty, `Err` when one is there and
    /// cannot be read. A new CA in its place would be one no running box trusts.
    fn read(dir: &Path) -> Result<Option<Ca>, String> {
        let read = |path: PathBuf| {
            crate::util::read_bytes_or_why(&path)
                .map_err(|why| crate::state::locks::unreadable_refusal(&path, &why))
        };
        let (Some(key), Some(pem)) = (read(key_path(dir))?, read(cert_path(dir))?) else {
            return Ok(None);
        };
        let pem =
            String::from_utf8(pem).map_err(|e| format!("{}: {e}", cert_path(dir).display()))?;
        if pem.trim().is_empty() {
            return Ok(None);
        }
        let key = rcgen::KeyPair::try_from(key.as_slice())
            .map_err(|e| format!("{}: {e}", key_path(dir).display()))?;
        let issuer = ca_params()?
            .self_signed(&key)
            .map_err(|e| format!("loading the broker CA: {e}"))?;
        let leaf_key =
            rcgen::KeyPair::generate().map_err(|e| format!("making a broker leaf key: {e}"))?;
        Ok(Some(Ca {
            key,
            issuer,
            pem,
            leaf_key,
        }))
    }

    /// The certificate boxes are given to trust, PEM.
    pub fn cert_pem(&self) -> &str {
        &self.pem
    }

    /// A server configuration presenting a certificate for `host`, signed by this CA: HTTP/1.1
    /// only, by ALPN, since that is what the broker serves inside the tunnel. The certificate is good
    /// from the day before `now` until thirty days after it, so whoever keeps one must ask again
    /// before then.
    pub fn server_config(
        &self,
        host: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Arc<rustls::ServerConfig>, String> {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        let mut params = rcgen::CertificateParams::new(vec![host.to_string()])
            .map_err(|e| format!("a certificate for {host}: {e}"))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, host);
        params.use_authority_key_identifier_extension = true;
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let today = now.date_naive();
        let start = today - chrono::Duration::days(1);
        let end = today + chrono::Duration::days(30);
        use chrono::Datelike as _;
        params.not_before =
            rcgen::date_time_ymd(start.year(), start.month() as u8, start.day() as u8);
        params.not_after = rcgen::date_time_ymd(end.year(), end.month() as u8, end.day() as u8);
        let leaf = params
            .signed_by(&self.leaf_key, &self.issuer, &self.key)
            .map_err(|e| format!("signing a certificate for {host}: {e}"))?;
        let mut config = rustls::ServerConfig::builder_with_provider(super::provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| format!("the broker's TLS: {e}"))?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key.serialize_der())),
            )
            .map_err(|e| format!("the broker's TLS for {host}: {e}"))?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ca_is_made_once_and_its_key_is_private() {
        let tmp = crate::testutil::tempdir();
        let dir = crate::state::home::ghbroker(&tmp);
        let first = Ca::in_dir(&dir).unwrap();
        let again = Ca::in_dir(&dir).unwrap();
        assert_eq!(
            first.cert_pem(),
            again.cert_pem(),
            "a second load made a new CA"
        );
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(key_path(&dir))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o077,
            0,
            "the CA key is readable beyond its owner: {mode:o}"
        );
        assert!(first
            .server_config("github.com", chrono::Utc::now())
            .is_ok());
    }

    /// **A CA key that is there and cannot be read is refused, naming the file, and no new CA is
    /// made over the certificate running boxes trust.** What would make it fail: `Ca::read` taking
    /// a failed read as no CA. The unreadable key is a directory, which not even root reads.
    #[test]
    fn a_ca_that_cannot_be_read_is_never_replaced() {
        let tmp = crate::testutil::tempdir();
        let dir = crate::state::home::ghbroker(&tmp);
        Ca::in_dir(&dir).unwrap();
        let cert = std::fs::read(cert_path(&dir)).unwrap();
        std::fs::remove_file(key_path(&dir)).unwrap();
        std::fs::create_dir(key_path(&dir)).unwrap();
        let said = Ca::in_dir(&dir).map(drop).unwrap_err();
        assert!(
            said.contains(&key_path(&dir).display().to_string()),
            "{said}"
        );
        assert_eq!(std::fs::read(cert_path(&dir)).unwrap(), cert);
    }

    #[test]
    fn the_ca_key_is_refused_outside_private() {
        let tmp = crate::testutil::tempdir();
        assert!(Ca::in_dir(&std::path::Path::new(&tmp).join("ghbroker")).is_err());
    }
}
