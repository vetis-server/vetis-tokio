use std::net::Ipv4Addr;

use crate::{
    hook::{HandlerHookConfig, handler_fn},
    host::Host,
    tests::{
        CA_CERT, SERVER_CERT, SERVER_KEY, create_hello_hook, create_host, default_protocol_version,
    },
};
use caramelo::{expect, matchers::eq};
use deboa::{
    cert::{CertificateExt, ContentEncoding},
    request,
};
use deboa_tokio::{Client, HttpBody, cert::DeboaCertificate};
use http::{Request, StatusCode};
use http_body_util::BodyExt;
use rand::random_range;
use vetis::{
    VetisServer as _,
    errors::{HostError, RuntimeError, VetisError},
    host::{Host as _, HostConfig},
};
use vetis_matchers::request::PathMatcherConfig;

#[tokio::test]
async fn test_handler() -> Result<(), Box<dyn std::error::Error>> {
    let port = random_range(9000..=20000);

    let mut server = crate::Vetis::builder()
        .add_host(
            create_host(
                create_hello_hook(),
                "localhost",
                port,
                CA_CERT,
                SERVER_CERT,
                SERVER_KEY,
            )
            .await?,
        )
        .build();

    server.start().await?;

    let cert = tokio::fs::read(CA_CERT).await?;
    let client = Client::builder()
        .protos(vec![default_protocol_version()])
        .certificate(DeboaCertificate::from_slice(&cert, ContentEncoding::DER))
        .prior_knowledge(true)
        .build();

    let request = request::get(format!("https://localhost:{}{}", port, "/hello"))?
        .version(default_protocol_version())
        .send_with(&client)
        .await?;

    assert_eq!(request.status(), StatusCode::OK);

    server.stop().await?;

    Ok(())
}

#[tokio::test]
async fn test_missing_path() -> Result<(), Box<dyn std::error::Error>> {
    let port = random_range(9000..=20000);
    let host_config = create_host(
        create_hello_hook(),
        "localhost",
        port,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request =
        Request::get(format!("https://localhost:{}/not-found", port)).body(HttpBody::empty())?;
    let request = vetis::Request::new(original_request);
    let response = host.route(request).await?;
    let inner_response = response.into_inner();
    expect(inner_response.status()).to_be(eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[tokio::test]
async fn test_handler_path_matches_descendants() -> Result<(), Box<dyn std::error::Error>> {
    let host_config = create_host(
        create_hello_hook(),
        "localhost",
        0,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request =
        Request::get("https://localhost:0/hello/child").body(HttpBody::empty())?;
    let response = host
        .route(vetis::Request::new(original_request))
        .await?
        .into_inner();

    assert_eq!(response.status(), StatusCode::OK);
    Ok(())
}

#[tokio::test]
async fn test_forbidden_traversal() -> Result<(), Box<dyn std::error::Error>> {
    let port = random_range(9000..=20000);
    let host_config = create_host(
        create_hello_hook(),
        "localhost",
        port,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request =
        Request::get(format!("https://localhost:{}/../hello", port)).body(HttpBody::empty())?;
    let request = vetis::Request::new(original_request);
    let response = host.route(request).await?;
    let inner_response = response.into_inner();
    expect(inner_response.status()).to_be(eq(StatusCode::FORBIDDEN));
    Ok(())
}

#[tokio::test]
async fn test_auth_error() -> Result<(), Box<dyn std::error::Error>> {
    let handler = handler_fn(|_request| async move {
        Err(VetisError::host(HostError::Runtime(
            RuntimeError::new("Unauthorized").with_status_code(StatusCode::UNAUTHORIZED),
        )))
    });

    let port = random_range(9000..=20000);
    let host_config = create_host(
        HandlerHookConfig::builder()
            .matcher(
                PathMatcherConfig::builder()
                    .add_path("/hello*")
                    .build()
                    .unwrap(),
            )
            .handler(handler)
            .build()
            .unwrap(),
        "localhost",
        port,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request =
        Request::get(format!("https://localhost:{}/hello", port)).body(HttpBody::empty())?;
    let request = vetis::Request::new(original_request);
    let response = host.route(request).await?;
    let inner_response = response.into_inner();
    expect(inner_response.status()).to_be(eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[tokio::test]
async fn test_proxy_error() -> Result<(), Box<dyn std::error::Error>> {
    let handler = handler_fn(|_request| async move {
        Err(VetisError::host(HostError::Runtime(
            RuntimeError::new("Nothing").with_status_code(StatusCode::BAD_GATEWAY),
        )))
    });

    let port = random_range(9000..=20000);
    let host_config = create_host(
        HandlerHookConfig::builder()
            .matcher(
                PathMatcherConfig::builder()
                    .add_path("/hello*")
                    .build()
                    .unwrap(),
            )
            .handler(handler)
            .build()
            .unwrap(),
        "localhost",
        port,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request =
        Request::get(format!("https://localhost:{}/hello", port)).body(HttpBody::empty())?;
    let request = vetis::Request::new(original_request);
    let response = host.route(request).await?;
    let inner_response = response.into_inner();
    expect(inner_response.status()).to_be(eq(StatusCode::BAD_GATEWAY));
    Ok(())
}

#[tokio::test]
async fn test_content_error() -> Result<(), Box<dyn std::error::Error>> {
    let handler = handler_fn(|_request| async move {
        Err(VetisError::host(HostError::Runtime(
            RuntimeError::new("some message").with_status_code(StatusCode::FORBIDDEN),
        )))
    });

    let port = random_range(9000..=20000);
    let host_config = create_host(
        HandlerHookConfig::builder()
            .matcher(
                PathMatcherConfig::builder()
                    .add_path("/hello*")
                    .build()
                    .unwrap(),
            )
            .handler(handler)
            .build()
            .unwrap(),
        "localhost",
        port,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request =
        Request::get(format!("https://localhost:{}/hello", port)).body(HttpBody::empty())?;
    let request = vetis::Request::new(original_request);
    let response = host.route(request).await?;
    let inner_response = response.into_inner();
    expect(inner_response.status()).to_be(eq(StatusCode::FORBIDDEN));
    Ok(())
}

async fn assert_content_error_status(
    error: RuntimeError,
    expected_status: StatusCode,
) -> Result<(), Box<dyn std::error::Error>> {
    let handler = handler_fn(move |_request| {
        let error = error.clone();
        async move { Err(VetisError::host(HostError::Runtime(error))) }
    });

    let host_config = create_host(
        HandlerHookConfig::builder()
            .matcher(
                PathMatcherConfig::builder()
                    .add_path("/hello*")
                    .build()
                    .unwrap(),
            )
            .handler(handler)
            .build()
            .unwrap(),
        "localhost",
        0,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let original_request = Request::get("https://localhost:0/hello").body(HttpBody::empty())?;
    let response = host
        .route(vetis::Request::new(original_request))
        .await?
        .into_inner();

    assert_eq!(response.status(), expected_status);
    Ok(())
}

#[tokio::test]
async fn test_content_error_status_mappings() -> Result<(), Box<dyn std::error::Error>> {
    for (error, expected_status) in [(
        RuntimeError::new("some message"),
        StatusCode::INTERNAL_SERVER_ERROR,
    )] {
        assert_content_error_status(error, expected_status).await?;
    }

    Ok(())
}

#[tokio::test]
async fn test_status_page_uses_configured_file() -> Result<(), Box<dyn std::error::Error>> {
    let host_config = create_host(
        create_hello_hook(),
        "localhost",
        0,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let response = host
        .serve_status_page(
            RuntimeError::new("some message").with_status_code(StatusCode::NOT_FOUND),
        )
        .await?
        .into_inner();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(!response.into_body().collect().await?.to_bytes().is_empty());
    Ok(())
}

#[tokio::test]
async fn test_status_page_falls_back_to_reason() -> Result<(), Box<dyn std::error::Error>> {
    let host_config = create_host(
        create_hello_hook(),
        "localhost",
        0,
        CA_CERT,
        SERVER_CERT,
        SERVER_KEY,
    )
    .await?;
    let mut host = Host::new(host_config)?;
    host.init().await?;
    let response = host
        .serve_status_page(RuntimeError::new("some message"))
        .await?
        .into_inner();

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        response.into_body().collect().await?.to_bytes(),
        "Internal Server Error"
    );
    Ok(())
}

#[tokio::test]
async fn test_status_page_without_configuration() -> Result<(), Box<dyn std::error::Error>> {
    let mut host = crate::host::Host::new(
        HostConfig::builder()
            .hostname("localhost")
            .add_bind_address(Ipv4Addr::LOCALHOST, 9001)
            .build()?,
    )?;
    host.init().await?;
    let response = host
        .serve_status_page(
            RuntimeError::new("some message").with_status_code(StatusCode::NOT_FOUND),
        )
        .await?
        .into_inner();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    Ok(())
}
