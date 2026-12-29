//! Requests to the Internet trust what this computer trusts, as the engine's
//! do. An antivirus or a company's network that reads encrypted traffic answers
//! with a certificate of its own, which the system knows and the list built
//! into this program does not. They also go through the proxy this computer
//! uses: on some networks nothing else reaches the Internet.
use hyper_util::client::proxy::matcher::Matcher;
use rustls_platform_verifier::BuilderVerifierExt;
use std::sync::{Arc, OnceLock};

pub fn agent() -> ureq::AgentBuilder {
    static TRUST: OnceLock<Option<Arc<rustls::ClientConfig>>> = OnceLock::new();
    let agent = ureq::AgentBuilder::new();
    let agent = match proxy(&Matcher::from_system()) {
        Some(proxy) => agent.proxy(proxy),
        None => agent.try_proxy_from_env(true),
    };
    match TRUST.get_or_init(|| system().ok()) {
        Some(trust) => agent.tls_config(trust.clone()),
        // A Linux without any certificate: the built-in list.
        None => agent,
    }
}

/// The proxy set in Windows or macOS, or in the environment. One that wants a
/// password is left to `ureq`, which only finds it in the environment.
fn proxy(system: &Matcher) -> Option<ureq::Proxy> {
    let proxy = system.intercept(&"https://huggingface.co/".parse().ok()?)?;
    if proxy.basic_auth().is_some() || proxy.raw_auth().is_some() {
        return None;
    }
    ureq::Proxy::new(proxy.uri().to_string()).ok()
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
    use super::{proxy, Matcher};

    #[test]
    fn requests_go_through_the_proxy_of_this_computer() {
        let set = |address: &str| proxy(&Matcher::builder().https(address).build());
        // As Windows keeps it, and as the environment names it.
        let expected = ureq::Proxy::new("http://proxy.example:3128").unwrap();
        assert_eq!(set("proxy.example:3128"), Some(expected.clone()));
        assert_eq!(set("http://proxy.example:3128"), Some(expected));
        assert_eq!(set(""), None);
        assert_eq!(set("http://me:secret@proxy.example:3128"), None);
    }

    #[test]
    fn the_system_can_be_asked_what_it_trusts() {
        super::system().unwrap();
    }
}
