use std::net::{Ipv4Addr, Ipv6Addr};

use oci_client::{Reference, secrets::RegistryAuth};

use crate::PluginIdentity;

/// A registry host with an optional port and separate authentication.
///
/// Accepts ASCII DNS names (including single-label names), IPv4 addresses, and
/// bracketed IPv6 addresses. Explicit ports must be in 1..=65535. Schemes, paths,
/// credentials, and trailing DNS dots are not accepted. The client's protocol
/// configuration determines whether connections use HTTP or HTTPS.
pub struct OciRegistry {
    address: String,
    auth: RegistryAuth,
}

impl OciRegistry {
    pub fn new(address: impl Into<String>, auth: RegistryAuth) -> Result<Self, InvalidRegistry> {
        let address = address.into();
        validate_address(&address)?;

        Ok(Self { address, auth })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn auth(&self) -> &RegistryAuth {
        &self.auth
    }

    pub(super) fn reference(&self, identity: &PluginIdentity) -> Reference {
        Reference::with_tag(
            self.address.clone(),
            identity.name.as_str().to_owned(),
            identity.version.as_str().to_owned(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid OCI registry: expected a hostname, IPv4 address, or bracketed IPv6 address, optionally followed by a port in 1..=65535"
)]
pub struct InvalidRegistry;

fn validate_address(address: &str) -> Result<(), InvalidRegistry> {
    if let Some(rest) = address.strip_prefix('[') {
        let (host, suffix) = rest.split_once(']').ok_or(InvalidRegistry)?;
        host.parse::<Ipv6Addr>().map_err(|_| InvalidRegistry)?;

        if suffix.is_empty() {
            return Ok(());
        }

        return validate_port(suffix.strip_prefix(':').ok_or(InvalidRegistry)?);
    }

    let (host, port) = match address.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (address, None),
    };

    if host.is_empty() || host.len() > 253 {
        return Err(InvalidRegistry);
    }

    // Dotted numeric addresses must be valid IPv4, not malformed IP literals
    // that a URL parser might reinterpret when making a request.
    if host.contains('.')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        host.parse::<Ipv4Addr>().map_err(|_| InvalidRegistry)?;
    } else if !host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.as_bytes()[0].is_ascii_alphanumeric()
            && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }) {
        return Err(InvalidRegistry);
    }

    if let Some(port) = port {
        validate_port(port)?;
    }

    Ok(())
}

fn validate_port(port: &str) -> Result<(), InvalidRegistry> {
    if port.is_empty()
        || !port.bytes().all(|byte| byte.is_ascii_digit())
        || !matches!(port.parse::<u16>(), Ok(1..=u16::MAX))
    {
        return Err(InvalidRegistry);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use oci_client::secrets::RegistryAuth;

    use super::{InvalidRegistry, OciRegistry};
    use crate::PluginIdentity;

    #[test]
    fn accepts_hosts_and_ports_without_changing_them() {
        for address in [
            "ghcr.io",
            "registry.example.com:443",
            "registry",
            "localhost",
            "localhost:5000",
            "Registry.Example.COM",
            "my-registry.internal:65535",
            "127.0.0.1:1",
            "192.168.1.2",
            "[::1]",
            "[::1]:5000",
            "[2001:db8::1]:443",
            "[::ffff:192.0.2.1]:5000",
        ] {
            let registry = OciRegistry::new(address, RegistryAuth::Anonymous).unwrap();

            assert_eq!(registry.address(), address);
            assert!(matches!(registry.auth(), RegistryAuth::Anonymous));
        }
    }

    #[test]
    fn rejects_invalid_addresses() {
        for address in [
            "",
            "https://ghcr.io",
            "http://localhost:5000",
            "ghcr.io/path",
            "ghcr.io/",
            "user:password@ghcr.io",
            "user@ghcr.io",
            "ghcr.io?query",
            "ghcr.io#fragment",
            "ghcr.io\\path",
            " ghcr.io",
            "ghcr.io ",
            "ghcr.io\n",
            "ghcr.io\0",
            "reg_istry",
            "-registry",
            "registry-",
            "registry..example",
            ".registry",
            "registry.",
            "régistry.example",
            "127.0.0.999",
            "127.1",
            "127.00.0.1",
            ":5000",
            "registry:",
            "registry:0",
            "registry:65536",
            "registry:-1",
            "registry:+80",
            "registry:http",
            "registry:80:90",
            "::1",
            "[::1",
            "[::1]suffix",
            "[::1]:",
            "[::1]:65536",
            "[not-ipv6]",
            "[127.0.0.1]",
            "[fe80::1%eth0]",
        ] {
            assert_eq!(
                OciRegistry::new(address, RegistryAuth::Anonymous).err(),
                Some(InvalidRegistry),
                "{address:?}"
            );
        }
    }

    #[test]
    fn enforces_dns_length_limits() {
        let label = "a".repeat(63);
        let maximum = format!("{label}.{label}.{label}.{}", "b".repeat(61));

        assert!(OciRegistry::new(&maximum, RegistryAuth::Anonymous).is_ok());

        for address in ["a".repeat(64), format!("{maximum}b")] {
            assert_eq!(
                OciRegistry::new(address, RegistryAuth::Anonymous).err(),
                Some(InvalidRegistry)
            );
        }
    }

    #[test]
    fn constructs_explicit_references_without_registry_inference() {
        let identity = PluginIdentity {
            name: "tomleavy/myplugin".parse().unwrap(),
            version: "1.0.0-rc.1".parse().unwrap(),
        };

        for address in ["registry", "ghcr.io", "localhost:5000", "[::1]:5000"] {
            let registry = OciRegistry::new(address, RegistryAuth::Anonymous).unwrap();
            let reference = registry.reference(&identity);

            assert_eq!(reference.registry(), address);
            assert_eq!(reference.repository(), identity.name.as_str());
            assert_eq!(reference.tag(), Some(identity.version.as_str()));
            assert_eq!(reference.digest(), None);

            assert_eq!(
                reference.whole(),
                format!("{address}/tomleavy/myplugin:1.0.0-rc.1")
            );
        }
    }
}
