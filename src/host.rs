//! Host module
//!
//! This module provides functionality for creating and managing hosts,
//! including path routing and request handling.
use crate::io::ReaderStream;
use cel::{Context, Env, RuntimeOptions};
use compact_str::{ToCompactString, format_compact};
use futures_util::TryStreamExt;
use http::StatusCode;
use http_body_util::StreamBody;
use hyper::body::Frame;
use hyper_body_utils::HttpBody;
use std::{path::PathBuf, sync::Arc};
use tokio::fs::{self, File};
use tracing::{debug, error, error_span};
use urlencoding::decode;
use vetis::{
    Request, Response, VetisCache, VetisFutureResult, VetisHook, VetisHooks, VetisResult,
    errors::{ConfigError, HostError, RuntimeError, VetisError},
    hook::HookPhase,
    host::HostConfig,
    security::{Tls, TlsConfig},
};
use vetis_matchers::expr::extensions;

/// Host type
pub struct Host {
    config: HostConfig,
    hooks: VetisHooks,
    cache: Option<Box<dyn VetisCache>>,
    tls: Option<Tls>,
    env: Arc<Env>,
}

unsafe impl Send for Host {}
unsafe impl Sync for Host {}

async fn build_tls(
    tls_config: &TlsConfig,
    root_directory: Option<&PathBuf>,
) -> VetisResult<Option<Tls>> {
    if let Some(root_dir) = root_directory {
        let cert_path = if tls_config
            .cert_file()
            .is_relative()
        {
            PathBuf::from_iter([root_dir, tls_config.cert_file()])
        } else {
            tls_config
                .cert_file()
                .to_path_buf()
        };

        if !cert_path.exists() {
            return Err(VetisError::config(ConfigError::tls("Certificate not found!")));
        }

        let cert = fs::read(cert_path)
            .await
            .map_err(|e| {
                VetisError::config(ConfigError::tls(format_compact!(
                    "Could not load certificate: {}",
                    e.to_string()
                )))
            })?;
        let key_path = if tls_config
            .key_file()
            .is_relative()
        {
            PathBuf::from_iter([root_dir, tls_config.key_file()])
        } else {
            tls_config
                .key_file()
                .to_path_buf()
        };

        if !key_path.exists() {
            return Err(VetisError::config(ConfigError::tls("Key not found!")));
        }

        let key = fs::read(&key_path)
            .await
            .map_err(|e| {
                VetisError::config(ConfigError::tls(format_compact!(
                    "Could not load key: {}",
                    e.to_string()
                )))
            })?;

        let mut tls = Tls::from_cert_and_key(&cert, &key);
        if let Some(ca_file) = tls_config.ca_file() {
            let ca_path = if ca_file.is_relative() {
                PathBuf::from_iter([root_dir, ca_file])
            } else {
                ca_file.to_path_buf()
            };

            if !ca_path.exists() {
                return Err(VetisError::config(ConfigError::tls("CA certificate not found!")));
            }

            let ca = fs::read(&ca_path)
                .await
                .map_err(|e| {
                    VetisError::config(ConfigError::tls(format_compact!(
                        "Could not load ca certificate: {}",
                        e.to_string()
                    )))
                })?;

            tls = tls.with_ca(&ca);
        }

        Ok(Some(tls))
    } else {
        if !tls_config
            .cert_file()
            .exists()
        {
            return Err(VetisError::config(ConfigError::tls("Certificate not found!")));
        }

        let cert = fs::read(tls_config.cert_file())
            .await
            .map_err(|e| {
                VetisError::config(ConfigError::tls(format_compact!(
                    "Could not load certificate: {}",
                    e.to_string()
                )))
            })?;

        if !tls_config
            .key_file()
            .exists()
        {
            return Err(VetisError::config(ConfigError::tls("Key not found!")));
        }

        let key = fs::read(tls_config.key_file())
            .await
            .map_err(|e| {
                VetisError::config(ConfigError::tls(format_compact!(
                    "Could not load key: {}",
                    e.to_string()
                )))
            })?;

        let mut tls = Tls::from_cert_and_key(&cert, &key);
        if let Some(ca_file) = tls_config.ca_file() {
            if !ca_file.exists() {
                return Err(VetisError::config(ConfigError::tls("Key not found!")));
            }

            let ca = fs::read(ca_file)
                .await
                .map_err(|e| {
                    VetisError::config(ConfigError::tls(format_compact!(
                        "Could not load key: {}",
                        e.to_string()
                    )))
                })?;

            tls = tls.with_ca(&ca);
        }

        Ok(Some(tls))
    }
}

impl Host {
    /// Create a new host
    ///
    /// # Arguments
    ///
    /// * `host_config` - A `HostConfig` instance containing the host configuration.
    ///
    /// # Returns
    ///
    /// * `VetisResult<Self>` - A new `Host` instance.
    pub fn new(config: HostConfig) -> VetisResult<Host> {
        let mut env = Env::stdlib();
        env.set_options(
            RuntimeOptions::default()
                .with_max_iterations(100)
                .with_interrupt_check_frequency(10),
        );
        env.add_library(extensions::request::Request::default())
            .map_err(|e| VetisError::matcher(e.to_compact_string()))?;

        let env = Arc::new(env);
        Ok(Self { config, hooks: Vec::new(), cache: None, tls: None, env })
    }

    /// Add a hook to the host
    ///
    /// # Arguments
    ///
    /// * `hook` - A `Hook` instance containing the path configuration.
    pub fn add_hook<H>(&mut self, mut hook: H)
    where
        H: VetisHook + 'static,
    {
        if let Some(matcher) = hook.matcher_mut() {
            matcher
                .compile(self.env.clone())
                .expect("Could not compile matcher!");
        }
        self.hooks
            .push(Box::new(hook));

        self.hooks
            .sort_by_key(|hook| hook.phase());
    }

    fn check_uri<'a>(&'a self, uri: &'a str) -> VetisResult<bool> {
        let uri = decode(uri).map_err(|e| VetisError::hook(e.to_compact_string()))?;
        #[cfg(target_os = "windows")]
        {
            Ok(uri.contains("\\.\\") || uri.contains("\\..\\") || uri.contains("..\\/"))
        }
        #[cfg(not(target_family = "windows"))]
        {
            Ok(uri.contains("/./") || uri.contains("/../") || uri.contains(".."))
        }
    }
}

impl vetis::host::Host for Host {
    fn init<'a>(&'a mut self) -> VetisFutureResult<'a, ()> {
        let future = async move {
            // Initialize TLS

            let tls = if let Some(tls_config) = self.config.tls() {
                build_tls(
                    tls_config,
                    self.config
                        .root_directory(),
                )
                .await?
            } else {
                None
            };

            self.tls = tls;

            // Initialize cache

            if let Some(cache) = self.config.cache() {
                let mut cache = cache.boxed_cache();
                cache.init().await?;
                self.cache = Some(cache);
            }

            // Initialize hooks

            if let Some(hooks_config) = self.config.hooks() {
                let hooks_to_init: Vec<_> = hooks_config
                    .iter()
                    .map(|hook_config| hook_config.boxed_hook())
                    .collect();

                for mut hook in hooks_to_init {
                    hook.init().await?;
                    if let Some(matcher) = hook.matcher_mut() {
                        matcher.compile(self.env.clone())?;
                    }
                    self.hooks
                        .push(hook);
                }
            }

            self.hooks
                .sort_by_key(|hook| hook.phase());

            Ok(())
        };

        Box::pin(future)
    }

    fn config(&self) -> &HostConfig {
        &self.config
    }

    fn config_mut(&mut self) -> &mut HostConfig {
        &mut self.config
    }

    fn tls(&self) -> Option<&Tls> {
        self.tls.as_ref()
    }

    fn tls_mut(&mut self) -> Option<&mut Tls> {
        self.tls.as_mut()
    }

    fn cache(&self) -> Option<&dyn VetisCache> {
        self.cache
            .as_ref()
            .map(|c| c.as_ref())
    }

    fn cache_mut(&mut self) -> Option<&mut dyn VetisCache> {
        self.cache
            .as_mut()
            .map(|c| c.as_mut() as _)
    }

    fn hooks(&self) -> &VetisHooks {
        &self.hooks
    }

    fn hooks_mut(&mut self) -> &mut VetisHooks {
        &mut self.hooks
    }

    fn serve_status_page<'a>(&'a self, error: RuntimeError) -> VetisFutureResult<'a, Response> {
        let future = async move {
            let mut response_builder = Response::builder().status(*error.status_code());

            if let Some(headers) = error.headers() {
                response_builder = response_builder.headers(headers.clone());
            }

            let static_status_response = response_builder.text(
                error
                    .status_code()
                    .canonical_reason()
                    .unwrap_or("Unknown status code"),
            );

            if let Some(status_pages) = &self
                .config
                .status_pages()
            {
                if let Some(page) = status_pages.get(
                    &error
                        .status_code()
                        .as_u16(),
                ) {
                    if let Some(dir) = self
                        .config
                        .root_directory()
                    {
                        let file = dir.join(page);
                        if file.exists() {
                            let result = File::open(file).await;
                            if let Ok(data) = result {
                                let content = ReaderStream::new(data).map_ok(Frame::data);
                                let body = StreamBody::new(content);
                                return Ok(Response::builder()
                                    .status(
                                        error
                                            .status_code()
                                            .into(),
                                    )
                                    .body(HttpBody::stream(body)));
                            }
                        } else {
                            error_span!("request", host = %self.config.hostname(), "Could not find status page!");
                        }
                    }
                }
            } else {
                error_span!("request", host = %self.config.hostname(), "No configured status pages!");
            }
            Ok(static_status_response)
        };
        Box::pin(future)
    }

    fn route<'a>(&'a self, mut request: Request) -> VetisFutureResult<'a, Response> {
        let uri_path: String = request
            .uri()
            .path()
            .into();

        let mut response = None;
        let future = async move {
            if self.check_uri(&uri_path)? {
                debug!("Invalid access!");
                return self
                    .serve_status_page(
                        RuntimeError::new("Invalid access!")
                            .with_status_code(StatusCode::FORBIDDEN),
                    )
                    .await;
            }

            let mut expr_context = Context::with_env(self.env.clone());
            let mut request_ref = request.as_ref();
            #[allow(unused)]
            let mut response_ref = None;
            expr_context
                .add_variable("request", request_ref)
                .map_err(|e| {
                    VetisError::host(HostError::Runtime(RuntimeError::new(&e.to_string())))
                })?;

            for hook in &self.hooks {
                if hook.has_matches(&expr_context) {
                    let result = match hook.phase() {
                        HookPhase::PostRead | HookPhase::Rewrite | HookPhase::Access
                            if response.is_none() =>
                        {
                            hook.handle(request, response)
                                .await
                        }
                        HookPhase::Content if response.is_none() => {
                            if let Some(cache) = &self.cache
                                && cache.has_matches(&expr_context)
                            {
                                if let Ok(Some(response)) = cache
                                    .lookup(&request)
                                    .await
                                {
                                    Ok((request, Some(response)))
                                } else {
                                    let (request, response) = hook
                                        .handle(request, response)
                                        .await?;

                                    if let Some(handler_response) = response {
                                        let response = cache
                                            .store(&request, handler_response)
                                            .await?;

                                        Ok((request, Some(response)))
                                    } else {
                                        Ok((request, response))
                                    }
                                }
                            } else {
                                hook.handle(request, response)
                                    .await
                            }
                        }
                        HookPhase::PostContent | HookPhase::Log => {
                            hook.handle(request, response)
                                .await
                        }
                        _ => {
                            continue;
                        }
                    };

                    if let Err(VetisError::Host(host_error)) = &result
                        && let HostError::Runtime(e) = &**host_error
                    {
                        error!("Error: {}", e.to_string());
                        error_span!("request", host = %self.config.hostname(), "Error: {}", e.to_string());
                        return self
                            .serve_status_page(e.clone())
                            .await;
                    }

                    (request, response) = result.unwrap();

                    request_ref = request.as_ref();
                    expr_context
                        .add_variable("request", request_ref)
                        .map_err(|e| {
                            VetisError::host(HostError::Runtime(RuntimeError::new(&e.to_string())))
                        })?;

                    if let Some(ref response) = response {
                        response_ref = Some(response.as_ref());
                        expr_context
                            .add_variable("response", response_ref)
                            .map_err(|e| {
                                VetisError::host(HostError::Runtime(RuntimeError::new(
                                    &e.to_string(),
                                )))
                            })?;
                    }
                }
            }

            let Some(response) = response.take() else {
                return self
                    .serve_status_page(
                        RuntimeError::new("Not found").with_status_code(StatusCode::NOT_FOUND),
                    )
                    .await;
            };

            Ok(response)
        };

        Box::pin(future)
    }
}
