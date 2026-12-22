use std::net::Ipv4Addr;

use crate::tests::{CA_CERT, SERVER_CERT, SERVER_KEY, create_hello_hook, create_host};
use caramelo::{expect, matchers::truthy};
use rand::random_range;
use vetis::host::HostConfig;

#[tokio::test]
async fn test_add_host() -> Result<(), Box<dyn std::error::Error>> {
    let config = HostConfig::builder()
        .hostname("localhost")
        .root_directory("src/tests")
        .add_bind_address(Ipv4Addr::LOCALHOST, 8080)
        .add_hook(create_hello_hook())
        .build()
        .unwrap();

    assert_eq!(config.hostname(), "localhost");

    Ok(())
}

#[tokio::test]
async fn test_cert_not_exits() -> Result<(), Box<dyn std::error::Error>> {
    let port = random_range(9000..=20000);
    let host = create_host(
        create_hello_hook(),
        "localhost",
        port,
        CA_CERT,
        "/some/cert",
        SERVER_KEY,
    )
    .await;
    expect(host.is_err()).to_be(truthy());
    Ok(())
}

#[tokio::test]
async fn test_key_not_exits() -> Result<(), Box<dyn std::error::Error>> {
    let port = random_range(9000..=20000);
    let host = create_host(
        create_hello_hook(),
        "localhost",
        port,
        CA_CERT,
        SERVER_CERT,
        "/some/key",
    )
    .await;
    expect(host.is_err()).to_be(truthy());
    Ok(())
}
