//! The TLS setup for mail servers. HTTP uses the same one through `reqwest`.

use std::sync::Arc;

use rustls::{
    ClientConfig, Error,
    crypto::aws_lc_rs::default_provider,
    pki_types::{CertificateDer, pem::PemObject},
};
use rustls_platform_verifier::{BuilderVerifierExt, Verifier};

/// Verifies certificates with the operating system, so that authorities that the user or their
/// company installed there work.
pub(crate) fn client_config() -> Result<ClientConfig, Error> {
    Ok(
        ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()?
            .with_no_client_auth(),
    )
}

/// Trusts additional authorities, given as PEM.
pub(crate) fn client_config_with_authority(authority: &str) -> Result<ClientConfig, Error> {
    let authorities: Result<Vec<_>, _> =
        CertificateDer::pem_slice_iter(authority.as_bytes()).collect();
    let authorities = authorities
        .ok()
        .filter(|all| !all.is_empty())
        .ok_or_else(|| Error::General("the authority is not a PEM certificate".to_owned()))?;
    let provider = Arc::new(default_provider());
    let verifier = Verifier::new_with_extra_roots(authorities, Arc::clone(&provider))?;
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}
