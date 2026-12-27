//! TLS client config that trusts exactly one certificate: the gate's, pinned by the sha256 of
//! its DER. No system roots, no hostname check, no chain building.

use dist_format::{is_hex64, sha256_hex};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use std::sync::Arc;

#[derive(Debug)]
struct PinVerifier {
    /// Lowercase hex pin; `None` when the configured pin is malformed (then nothing is accepted).
    pin: Option<String>,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        match &self.pin {
            Some(pin) if sha256_hex(end_entity.as_ref()) == *pin => Ok(ServerCertVerified::assertion()),
            _ => Err(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// Trim + lowercase; `None` unless the result is 64 hex chars. Every pin goes through this.
pub fn normalize_pin(pin: &str) -> Option<String> {
    Some(pin.trim().to_ascii_lowercase()).filter(|p| is_hex64(p))
}

/// Client config accepting only an end-entity certificate whose sha256(DER) equals
/// `cert_sha256` (hex, case-insensitive). A pin that is not 64 hex chars rejects every server.
#[allow(deprecated)] // the replacement adds post-quantum groups this client does not need
pub fn client_config(cert_sha256: &str) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let pin = normalize_pin(cert_sha256);
    let verifier = Arc::new(PinVerifier { pin, algs: provider.signature_verification_algorithms });
    let cfg = ClientConfig::builder_with_provider(provider as Arc<CryptoProvider>)
        .with_safe_default_protocol_versions()
        .expect("ring provider supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Arc::new(cfg)
}
