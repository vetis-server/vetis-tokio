use std::net::Ipv4Addr;

use crate::{
    hook::{HandlerHookConfig, handler_fn},
    host::Host,
    tests::{CA_CERT, SERVER_CERT, SERVER_KEY},
};
use vetis::{
    VetisHosts, VetisTestResult,
    host::{Host as _, HostConfig},
    security::TlsConfig,
};

async fn create_test_host(with_ca: bool) -> VetisTestResult<Host> {
    let mut tls_config_builder = TlsConfig::builder()
        .cert_file(SERVER_CERT)
        .key_file(SERVER_KEY);

    if with_ca {
        tls_config_builder = tls_config_builder.ca_file(CA_CERT);
    }

    let tls_config = tls_config_builder.build()?;

    let host_config = HostConfig::builder()
        .hostname("localhost")
        .tls(tls_config)
        .add_bind_address(Ipv4Addr::LOCALHOST, 8080)
        .add_hook(
            HandlerHookConfig::builder()
                .handler(handler_fn(|_request| async move {
                    let response = vetis::Response::builder()
                        .status(http::StatusCode::OK)
                        .text("Test response");
                    Ok(response)
                }))
                .build()
                .unwrap(),
        )
        .build()
        .expect("Failed to create host config");

    let mut host = Host::new(host_config)?;
    host.init().await?;

    Ok(host)
}

async fn create_test_hosts() -> VetisTestResult<VetisHosts<Host>> {
    let mut host = create_test_host(true).await?;
    host.init().await?;

    let hosts = papaya::HashMap::new();
    hosts
        .pin_owned()
        .insert("localhost".into(), host.into());

    Ok(VetisHosts::new(hosts))
}

async fn create_test_hosts_no_security() -> VetisTestResult<VetisHosts<Host>> {
    let host_config = HostConfig::builder()
        .hostname("localhost")
        .add_hook(
            HandlerHookConfig::builder()
                .handler(handler_fn(|_request| async move {
                    let response = vetis::Response::builder()
                        .status(http::StatusCode::OK)
                        .text("Test response");
                    Ok(response)
                }))
                .build()
                .unwrap(),
        )
        .build()
        .expect("Failed to create host config");

    let mut host = Host::new(host_config)?;
    host.init().await?;

    let hosts = papaya::HashMap::new();
    hosts
        .pin_owned()
        .insert("localhost".into(), host.into());
    Ok(VetisHosts::new(hosts))
}

async fn create_test_hosts_invalid_key() -> VetisTestResult<VetisHosts<Host>> {
    let mut host = create_test_host(false).await?;
    host.init().await?;

    let hosts = papaya::HashMap::new();
    hosts
        .pin()
        .insert("localhost".into(), host.into());
    Ok(VetisHosts::new(hosts))
}

#[tokio::test]
async fn test_tls_config_rejects_invalid_private_key() -> VetisTestResult<()> {
    let hosts = create_test_hosts_invalid_key().await?;

    assert!(crate::tls::TlsConfigResolver::create_tls_config(hosts).is_err());
    Ok(())
}

#[tokio::test]
async fn create_test_hosts_missing_ca_on_host() -> VetisTestResult<()> {
    let mut host = create_test_host(false).await?;
    host.init().await?;
    assert!(
        host.tls()
            .unwrap()
            .ca()
            .is_none()
    );

    Ok(())
}

#[tokio::test]
async fn create_test_hosts_has_ca_on_host() -> VetisTestResult<()> {
    let mut host = create_test_host(true).await?;
    host.init().await?;
    assert!(
        !host
            .tls()
            .unwrap()
            .ca()
            .as_ref()
            .unwrap()
            .is_empty()
    );

    Ok(())
}
