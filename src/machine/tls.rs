//! The machine port's TLS (SKEIN-1766, `docs/designs/jobs-on-another-machine.md`, "Encryption"):
//! each machine's self-signed certificate, and the two verifiers that trust a certificate by its
//! fingerprint and by nothing else.
//!
//! # Trusting a fingerprint, not a name
//!
//! Neither side checks a name, a chain or a certificate authority. A certificate is trusted when
//! the SHA-256 of its DER is the one this machine pinned at pairing ([`Pin::Exactly`]), and during a
//! pairing, when nothing is pinned yet, any certificate is accepted and its fingerprint recorded
//! ([`Pin::Learn`]) so the pairing's proofs can bind it (`machine::pair`, "What the proofs bind").
//! What both modes still check is the handshake's signature against the presented certificate's
//! key, through the crypto provider's own [`rustls::crypto::verify_tls13_signature`]: a fingerprint
//! is public, so a certificate whose key the caller does not hold proves nothing, and the signature
//! is what proves the key.
//!
//! The machine port asks every caller for a certificate and refuses a handshake without one; which
//! callers it serves is decided per route, by the fingerprint the handshake carried
//! (`skein-server`'s `pairing.rs`).
//!
//! # The key
//!
//! Made at first need with rcgen (ECDSA P-256), kept as PKCS#8 DER at `private/machine/key` by the
//! one credential writer ([`crate::secret::write_bytes`]), and never printed: [`Identity`]'s `Debug`
//! shows the fingerprint only. The certificate beside it, `cert.der`, is public.
//!
//! TLS 1.3 only, on rustls's ring backend: both ends are skein, so nothing older has to be spoken.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The name a joining machine asks for in its handshake. Nothing checks it: a certificate is
/// trusted by its fingerprint (above), and this is only the field TLS requires to be filled.
const SERVER_NAME: &str = "skein-machine";

/// This machine's certificate and its key.
pub struct Identity {
    cert: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
    /// SHA-256 of the certificate's DER, lowercase hex: what a paired machine pins.
    pub fingerprint: String,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

fn cert_path(dir: &Path) -> std::path::PathBuf {
    dir.join("cert.der")
}

fn key_path(dir: &Path) -> std::path::PathBuf {
    dir.join("key")
}

/// The SHA-256 of a certificate's DER, as hex.
pub fn fingerprint(der: &[u8]) -> String {
    let mut h = crate::util::Sha256::new();
    h.update(der);
    h.finish().iter().map(|b| format!("{b:02x}")).collect()
}

/// rustls's ring backend. rustls 0.23.48 deprecates it for one reason, given in its note: ring has
/// no post-quantum key exchange (rustls offers X25519MLKEM768 only on aws-lc-rs). The owner chose
/// ring over aws-lc-rs, a C and cmake build, so the key exchange here is classical X25519: someone
/// who records the traffic today and has a large quantum computer later could read it. The
/// certificates' signatures and the pins are not affected by this.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// This machine's identity in `dir`, made there if it has none. The caller holds `dir`'s lock.
///
/// A certificate with no key beside it, or a key that does not load, is made again rather than
/// refused: the pins other machines hold for the old one then stop matching, and each of them is
/// told to pair again, which is the honest outcome for a machine that lost its key. A file that is
/// there and cannot be read is no lost key, so it is refused and left alone.
pub fn identity_in(dir: &Path) -> Result<Identity, String> {
    if let Some(id) = read_identity(dir)? {
        return Ok(id);
    }
    let key = rcgen::KeyPair::generate().map_err(|e| format!("making a machine key: {e}"))?;
    let mut params = rcgen::CertificateParams::new(vec![SERVER_NAME.to_string()])
        .map_err(|e| format!("making a machine certificate: {e}"))?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "skein machine");
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("making a machine certificate: {e}"))?;
    let key_der = key.serialize_der();
    // The key first: a certificate on disk with no key is one this machine cannot answer with, and
    // the next start would make both again anyway.
    crate::secret::write_bytes(&key_path(dir), &key_der)?;
    crate::util::write_atomic(&cert_path(dir), dir, cert.der())?;
    read_identity(dir)?.ok_or_else(|| {
        format!(
            "the machine certificate just written in {} does not read back",
            dir.display()
        )
    })
}

/// The identity in `dir`: `None` when either file is missing or they are not a pair, `Err` when one
/// is there and cannot be read.
fn read_identity(dir: &Path) -> Result<Option<Identity>, String> {
    let read = |path: std::path::PathBuf| {
        crate::util::read_bytes_or_why(&path)
            .map_err(|why| crate::state::locks::unreadable_refusal(&path, &why))
    };
    Ok(match (read(cert_path(dir))?, read(key_path(dir))?) {
        (Some(cert), Some(key)) => pair_of(cert, key),
        _ => None,
    })
}

/// The identity a certificate and a key make, when the key loads and is the certificate's.
fn pair_of(cert: Vec<u8>, key: Vec<u8>) -> Option<Identity> {
    let key = PrivatePkcs8KeyDer::from(key);
    // The key must load, and must be the certificate's: a server config refuses a pair that does
    // not match, which is the check this borrows.
    rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .ok()?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.clone())],
            PrivateKeyDer::Pkcs8(key.clone_key()),
        )
        .ok()?;
    Some(Identity {
        fingerprint: fingerprint(&cert),
        cert: CertificateDer::from(cert),
        key,
    })
}

/// What a client trusts the server's certificate by.
#[derive(Debug, Clone)]
pub enum Pin {
    /// Pairing: any certificate whose handshake signature holds, its fingerprint recorded for the
    /// proofs to bind.
    Learn,
    /// After pairing: this fingerprint and no other.
    Exactly(String),
}

/// The fingerprint a handshake presented, once it has. Kept by the verifier so a refused handshake
/// can still say what it was shown.
#[derive(Debug, Default)]
pub struct Seen(Mutex<Option<String>>);

impl Seen {
    pub fn get(&self) -> Option<String> {
        self.0.lock().ok().and_then(|s| s.clone())
    }

    fn set(&self, fp: String) {
        if let Ok(mut s) = self.0.lock() {
            *s = Some(fp);
        }
    }
}

#[derive(Debug)]
struct ServerPin {
    pin: Pin,
    seen: Arc<Seen>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ServerPin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = fingerprint(end_entity);
        self.seen.set(fp.clone());
        match &self.pin {
            Pin::Learn => Ok(ServerCertVerified::assertion()),
            Pin::Exactly(pinned) if *pinned == fp => Ok(ServerCertVerified::assertion()),
            Pin::Exactly(_) => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            )),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The machine port's side: every caller presents a certificate, and its key is proved by the
/// handshake. Which certificate it is decides what it is served, route by route, from the
/// fingerprint the server reads off the finished handshake.
#[derive(Debug)]
struct AnyClientCert {
    algorithms: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for AnyClientCert {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The machine port's TLS configuration: this machine's certificate, and a certificate required of
/// every caller.
pub fn server_config(id: &Identity) -> Result<Arc<rustls::ServerConfig>, String> {
    let provider = provider();
    let algorithms = provider.signature_verification_algorithms;
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("the machine port's TLS: {e}"))?
        .with_client_cert_verifier(Arc::new(AnyClientCert { algorithms }))
        .with_single_cert(
            vec![id.cert.clone()],
            PrivateKeyDer::Pkcs8(id.key.clone_key()),
        )
        .map_err(|e| format!("the machine port's TLS: {e}"))?;
    Ok(Arc::new(config))
}

/// A client connection to another machine's port, presenting `id` and trusting the server by `pin`.
/// The [`Seen`] says what the server presented, whether or not it was trusted.
pub fn client(id: &Identity, pin: Pin) -> Result<(rustls::ClientConnection, Arc<Seen>), String> {
    let provider = provider();
    let seen = Arc::new(Seen::default());
    let verifier = ServerPin {
        pin,
        seen: seen.clone(),
        algorithms: provider.signature_verification_algorithms,
    };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("TLS to another machine: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(
            vec![id.cert.clone()],
            PrivateKeyDer::Pkcs8(id.key.clone_key()),
        )
        .map_err(|e| format!("TLS to another machine: {e}"))?;
    let name = ServerName::try_from(SERVER_NAME).map_err(|e| e.to_string())?;
    let conn = rustls::ClientConnection::new(Arc::new(config), name)
        .map_err(|e| format!("TLS to another machine: {e}"))?;
    Ok((conn, seen))
}

/// The fingerprint of the certificate the other end presented, once a handshake has finished.
pub fn peer_fingerprint(conn: &rustls::CommonState) -> Option<String> {
    conn.peer_certificates()
        .and_then(|certs| certs.first())
        .map(|c| fingerprint(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use std::io::{Read, Write};

    /// **A machine's identity is made once and kept: the same fingerprint on every read, the key
    /// at the credential writer's mode, and a lost key makes a new certificate rather than a
    /// broken one.** What would make it fail: a new key made on every call (the fingerprint
    /// changes), the key written by hand at a readable mode, or a key with no certificate read as
    /// an identity.
    #[test]
    fn an_identity_is_made_once_kept_and_its_key_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempdir();
        // Where the machine's key is in production, `$SKEIN_HOME/private/machine`: the writer
        // refuses anywhere that is not under `private/`.
        let dir = crate::state::home::machine(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let first = identity_in(&dir).unwrap();
        assert_eq!(first.fingerprint.len(), 64);
        assert_eq!(
            fingerprint(&std::fs::read(cert_path(&dir)).unwrap()),
            first.fingerprint
        );
        let again = identity_in(&dir).unwrap();
        assert_eq!(
            again.fingerprint, first.fingerprint,
            "a second key was made"
        );
        let mode = std::fs::metadata(key_path(&dir))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o077,
            0,
            "the machine key is readable by others: {mode:o}"
        );
        assert!(
            !format!("{first:?}").contains("key:"),
            "Identity's Debug names its key"
        );

        std::fs::remove_file(key_path(&dir)).unwrap();
        let remade = identity_in(&dir).unwrap();
        assert_ne!(
            remade.fingerprint, first.fingerprint,
            "a certificate with no key was kept"
        );
    }

    /// **A key or certificate that is there and cannot be read is refused, naming the file, and
    /// neither is replaced.** Replaced, every machine this one is paired with would turn it away.
    ///
    /// What would make it fail: `read_identity` taking a failed read as no identity. The file that
    /// cannot be read here is a directory, which no user can read as a file, root included.
    #[test]
    fn an_identity_that_cannot_be_read_is_never_replaced() {
        for unreadable in [key_path as fn(&Path) -> _, cert_path] {
            let root = tempdir();
            let dir = crate::state::home::machine(&root);
            std::fs::create_dir_all(&dir).unwrap();
            identity_in(&dir).unwrap();
            let (bad, other) = match unreadable(&dir) == key_path(&dir) {
                true => (key_path(&dir), cert_path(&dir)),
                false => (cert_path(&dir), key_path(&dir)),
            };
            let before = std::fs::read(&other).unwrap();
            std::fs::remove_file(&bad).unwrap();
            std::fs::create_dir(&bad).unwrap();
            let said = identity_in(&dir).unwrap_err();
            assert!(said.contains(&bad.display().to_string()), "{said}");
            assert_eq!(std::fs::read(&other).unwrap(), before, "a new one was made");
        }
    }

    /// One TLS server on loopback answering `hello` once per connection, reporting the fingerprint
    /// each client presented.
    fn serve(
        id: &Identity,
        connections: usize,
    ) -> (u16, std::sync::mpsc::Receiver<Option<String>>) {
        let config = server_config(id).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(connections) {
                let mut sock = stream.unwrap();
                let mut conn = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut done = false;
                while conn.is_handshaking() {
                    if conn.complete_io(&mut sock).is_err() {
                        done = true;
                        break;
                    }
                }
                if done {
                    let _ = tx.send(None);
                    continue;
                }
                let _ = tx.send(peer_fingerprint(&conn));
                let mut tls = rustls::Stream::new(&mut conn, &mut sock);
                let _ = tls.write_all(b"hello");
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        });
        (port, rx)
    }

    fn call(port: u16, id: &Identity, pin: Pin) -> (Result<String, String>, Option<String>) {
        let (mut conn, seen) = client(id, pin).unwrap();
        let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        let mut got = String::new();
        let read = tls
            .read_to_string(&mut got)
            .map(|_| got)
            .map_err(|e| e.to_string());
        (read, seen.get())
    }

    /// **A pinned client talks only to the certificate it pinned; a learning one talks to any and
    /// says which; and the server is shown the client's own certificate.** What would make it
    /// fail: the fingerprint comparison in `verify_server_cert` removed (the wrong pin connects),
    /// `Seen` not recorded before the refusal (the refusal cannot say what it was shown), or the
    /// client presenting no certificate (the server reads none).
    #[test]
    fn a_pinned_client_talks_only_to_the_certificate_it_pinned() {
        let _g = env_lock();
        let (a, b, c) = (tempdir(), tempdir(), tempdir());
        let private = |root: &Path| {
            let dir = crate::state::home::machine(root);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        let server = identity_in(&private(&a)).unwrap();
        let joiner = identity_in(&private(&b)).unwrap();
        let other = identity_in(&private(&c)).unwrap();
        let (port, presented) = serve(&server, 3);

        let (read, seen) = call(port, &joiner, Pin::Learn);
        assert_eq!(read.as_deref(), Ok("hello"));
        assert_eq!(seen.as_deref(), Some(server.fingerprint.as_str()));
        assert_eq!(
            presented.recv().unwrap().as_deref(),
            Some(joiner.fingerprint.as_str()),
            "the server was not shown the client's certificate"
        );

        let (read, _) = call(port, &joiner, Pin::Exactly(server.fingerprint.clone()));
        assert_eq!(read.as_deref(), Ok("hello"), "the right pin was refused");
        let _ = presented.recv();

        let (read, seen) = call(port, &joiner, Pin::Exactly(other.fingerprint.clone()));
        assert!(
            read.is_err(),
            "a certificate that is not the pinned one was talked to"
        );
        assert_eq!(
            seen.as_deref(),
            Some(server.fingerprint.as_str()),
            "the refusal does not know what it was shown"
        );
    }
}
