//! Requests to the Internet trust what this computer trusts, as the engine's
//! do. An antivirus or a company's network that reads encrypted traffic answers
//! with a certificate of its own, which the system knows and the list built
//! into this program does not.
use rustls_platform_verifier::BuilderVerifierExt;
use std::sync::{Arc, OnceLock};

pub fn agent() -> ureq::AgentBuilder {
    static TRUST: OnceLock<Option<Arc<rustls::ClientConfig>>> = OnceLock::new();
    let agent = ureq::AgentBuilder::new().try_proxy_from_env(true);
    match TRUST.get_or_init(|| system().ok()) {
        Some(trust) => agent.tls_config(trust.clone()),
        // A Linux without any certificate: the built-in list.
        None => agent,
    }
}

fn system() -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_system_can_be_asked_what_it_trusts() {
        super::system().unwrap();
    }
}
