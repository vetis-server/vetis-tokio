use crate::host::Host;
use compact_str::ToCompactString;
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer},
    server::WebPkiClientVerifier,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use vetis::{
    Str, VetisHosts,
    errors::{StartupError, VetisError},
    host::Host as _,
    security::Alpn,
};

pub(crate) struct TlsConfigResolver {
    pub(crate) hosts_tls_config: HashMap<Str, Arc<ServerConfig>>,
}

impl TlsConfigResolver {
    pub(crate) fn create_tls_config(hosts: VetisHosts<Host>) -> Result<Self, VetisError> {
        let hosts = hosts.clone();
        let mut hosts_tls_config = HashMap::new();
        for (hostname, host) in hosts.pin_owned().iter() {
            if let Some(tls) = host.tls() {
                let mut alpns: HashSet<Vec<u8>> = HashSet::new();

                #[cfg(feature = "__rustls_awc_lc_rs")]
                let provider = rustls::crypto::aws_lc_rs::default_provider();
                #[cfg(feature = "__rustls_graviola")]
                let provider = rustls_graviola::default_provider();
                #[cfg(feature = "__rustls_symcrypt")]
                let provider = rustls_symcrypt::default_symcrypt_provider();

                let provider = Arc::new(provider);

                let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
                    .with_protocol_versions(rustls::ALL_VERSIONS)
                    .map_err(|e| VetisError::startup(StartupError::Tls(e.to_compact_string())))?;

                let cert = tls.cert();
                let key = tls.key();

                let cert = CertificateDer::from(cert.to_vec());
                let Some(ca_cert) = tls.ca() else {
                    return Err(VetisError::tls("Missing CA certificate!"));
                };

                let ca_cert = CertificateDer::from(ca_cert.to_vec());
                let chain = vec![cert, ca_cert.clone()];

                let key = PrivateKeyDer::try_from(key.to_vec())
                    .map_err(|_| VetisError::tls("Failed to parse private key"))?;

                let (hostname, _) = hostname
                    .rsplit_once(':')
                    .unwrap_or_else(|| (hostname, "443"));

                alpns.extend(tls.supported_alpns().iter().map(From::<&Alpn>::from));

                let mut tls_config = if tls.client_auth() {
                    let mut roots = RootCertStore::empty();
                    roots.add_parsable_certificates(vec![ca_cert]);
                    let client_verifier = WebPkiClientVerifier::builder_with_provider(
                        Arc::new(roots),
                        provider.clone(),
                    )
                    .build()
                    .map_err(|e| VetisError::Tls(e.to_compact_string()))?;

                    builder
                        .with_client_cert_verifier(client_verifier)
                        .with_single_cert(chain, key)
                        .map_err(|e| VetisError::Tls(e.to_compact_string()))?
                } else {
                    builder
                        .with_no_client_auth()
                        .with_single_cert(chain, key)
                        .map_err(|e| VetisError::Tls(e.to_compact_string()))?
                };

                tls_config.max_early_data_size = 0;
                tls_config.alpn_protocols = Vec::from_iter(alpns);

                hosts_tls_config.insert(hostname.to_compact_string(), tls_config.into());
            }
        }

        Ok(Self { hosts_tls_config })
    }
}
