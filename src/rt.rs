use crate::{
    host::Host,
    listener::{Listener, tcp::TcpListener},
};
use http::Version;
use papaya::HashMap;
use std::{collections::HashSet, sync::Arc};
use tokio::{sync::watch, task::JoinSet};
use tracing::{error, info};
use vetis::{
    VetisCache, VetisResult,
    cache::Cache,
    errors::{HostError, VetisError},
    host::{Host as _, HostConfig},
    listener::{Listener as _, ListenerConfig},
    server::ServerConfig,
};

/// Builder for a vetis instance
pub struct VetisBuilder {
    pub(crate) config: ServerConfig,
    pub(crate) cache: Option<Box<dyn Cache>>,
}

impl VetisBuilder {
    /// Allow set server config
    ///
    /// You can either add a complete server configuration.
    ///
    /// This method is useful to add extra config settings to server.
    ///
    /// # Arguments
    ///
    /// * `config` - Server configuration
    pub fn config(mut self, config: ServerConfig) -> Self {
        self.config = config;
        self
    }

    /// Adds cache to the server.
    ///
    /// # Arguments
    ///
    /// * `cache` - A type implementing cache trait
    pub fn cache<C>(mut self, cache: C) -> Self
    where
        C: Cache + 'static,
    {
        self.cache = Some(Box::new(cache));
        self
    }

    /// Adds a host to the server.
    ///
    /// Hosts allow you to handle multiple domains on a single server instance.
    /// Each host is identified by its domain name.
    ///
    /// # Arguments
    ///
    /// * `host` - A type implementing the `HostConfig` trait
    pub fn add_host(mut self, host: HostConfig) -> Self {
        self.config
            .hosts_mut()
            .push(host);
        self
    }

    /// Build a new vetis instance
    pub fn build(self) -> Vetis {
        Vetis { config: self.config, listeners: JoinSet::new(), cache: None, signal: None }
    }
}

#[derive(Default)]
/// Main server instance that manages hosts and listeners.
///
/// The `Vetis` struct is the core of the VeTiS server. It handles:
/// - Managing multiple hosts
/// - Coordinating server listeners
/// - Starting and stopping the server
/// - Signal handling for graceful shutdown
///
/// # Examples
///
/// ```rust,no_run
/// use vetis::{server::ServerConfig};
/// use vetis_tokio::{Vetis, VetisServer as _};
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let config = ServerConfig::builder().build()?;
///     let mut server = Vetis::from_config(config).await?;
///
///     // Add hosts...
///
///     server.run().await?;
///     Ok(())
/// }
/// ```
pub struct Vetis {
    config: ServerConfig,
    listeners: JoinSet<VetisResult<()>>,
    cache: Option<Box<dyn VetisCache>>,
    signal: Option<watch::Sender<bool>>,
}

impl Vetis {
    /// Creates a new `Vetis` server instance with the given configuration.
    ///
    /// # Arguments
    ///
    /// * `config` - Server configuration containing listeners and global settings
    pub fn from_config(config: ServerConfig) -> Vetis {
        Vetis { config, listeners: JoinSet::new(), cache: None, signal: None }
    }

    /// Return all listeners managed by server
    pub fn listeners(&self) -> &JoinSet<VetisResult<()>> {
        &self.listeners
    }

    /// Return an optional cache
    pub fn cache(&self) -> Option<&dyn VetisCache> {
        self.cache
            .as_ref()
            .map(|c| c.as_ref())
    }

    /// Return an optional mutable cache
    pub fn cache_mut(&mut self) -> Option<&mut dyn VetisCache> {
        self.cache
            .as_mut()
            .map(|c| c.as_mut() as _)
    }

    /// Create a new vetis instance builder
    pub fn builder() -> VetisBuilder {
        VetisBuilder { config: ServerConfig::default(), cache: None }
    }

    async fn start_cache(&mut self) -> VetisResult<()> {
        info!(target: "vetis", "Starting cache...");

        if let Some(cache) = self.config.cache() {
            let mut cache = cache.boxed_cache();
            cache.init().await?;
        }

        Ok(())
    }

    async fn start_listeners(&mut self) -> VetisResult<()> {
        info!(target: "vetis", "Starting listeners...");

        // Build and start listeners based on hosts configuration
        // Each host can bind to one of most listeners.
        // Here we build a registry of hosts and pass this registry
        // to all listeners available.

        let server_cache_config = self.config.cache();

        #[allow(clippy::mutable_key_type)]
        let mut listeners = HashSet::new();
        let hosts = HashMap::new();
        for host_config in self.config.hosts() {
            // Check if HTTP/1.1 or HTTP/2 are enabled for this server
            let has_tcp_listener = host_config
                .protos()
                .contains(&Version::HTTP_11)
                || host_config
                    .protos()
                    .contains(&Version::HTTP_2);

            // Check if HTTP/2 is enabled for this server
            #[cfg(feature = "http3")]
            let has_udp_listener = host_config
                .protos()
                .contains(&Version::HTTP_3);

            // If the server has a cache configuration and the host does not have its own cache configuration,
            // we will use the server's cache configuration for this host.
            // This allows for a default cache configuration to be applied to hosts that do not have their own specific cache settings.
            if let Some(server_cache_config) = server_cache_config {
                if host_config
                    .cache()
                    .is_none()
                {
                    host_config
                        .cache()
                        .replace(server_cache_config);
                }
            }

            let mut host = Host::new(host_config.clone())?;
            host.init().await?;
            let host = Arc::new(host);

            // Bind hosts to listeners
            for (ip, port) in host_config
                .bind_addresses()
                .iter()
            {
                let listener_config = ListenerConfig::builder()
                    .interface(*ip)
                    .port(*port)
                    .build()?;

                #[cfg(feature = "http3")]
                // That will allow to "borrow" port from TCP
                let mut port = 0;

                if has_tcp_listener {
                    let mut listener = Listener::Tcp(TcpListener::new(listener_config.clone()));
                    if listener
                        .config()
                        .port()
                        == 0
                    {
                        // If port is set to 0 on config, that means we should ask OS for a port
                        listener
                            .reserve_port()
                            .await?;
                        #[cfg(feature = "http3")]
                        {
                            port = listener
                                .config()
                                .port();
                        }
                    }
                    listeners.insert(listener);
                }

                #[cfg(feature = "http3")]
                if has_udp_listener {
                    use crate::listener::udp::UdpListener;

                    let mut listener = Listener::Udp(UdpListener::new(listener_config.clone()));
                    // UDP is asking for reserve port and not for port which has been assigned to TCP
                    if port == 0
                        && listener
                            .config()
                            .port()
                            == 0
                    {
                        // If port is set to 0 on config, that means we should ask OS for a port
                        listener
                            .reserve_port()
                            .await?;
                    // Got an port assigned to TCP listener, use same on UDP listener
                    } else if port > 0 {
                        listener.reassign_port(port);
                    }

                    listeners.insert(listener);
                }

                // Normalize hostname based on default ports
                let hostname = match port {
                    80 | 443 => host_config
                        .hostname()
                        .to_string(),
                    _ => format!("{}:{}", host_config.hostname(), port),
                };

                hosts
                    .pin()
                    .insert(hostname, host.clone());
            }
        }

        let (shut_sender, shut_recv) = watch::channel(false);
        let hosts = Arc::new(hosts);
        let mut tcp_addresses = Vec::new();
        #[cfg(feature = "http3")]
        let mut udp_addresses = Vec::new();
        for mut listener in listeners {
            let mut shut_signal = shut_recv.clone();

            let addr = format!(
                "{}:{}",
                listener
                    .config()
                    .interface(),
                listener
                    .config()
                    .port()
            );
            match &listener {
                Listener::Tcp(_) => {
                    tcp_addresses.push(addr);
                }
                #[cfg(feature = "http3")]
                Listener::Udp(_) => {
                    udp_addresses.push(addr);
                }
            }

            let hosts = hosts.clone();
            let listener_future = async move {
                // Ctrl + C or similar handling logic
                tokio::select! {
                    _ = shut_signal.changed() => {
                        // Perform a graceful shutdown
                        listener.stop().await
                    },
                    res = listener.listen(hosts) => res
                }
            };

            // Start a listener and keep an handle for graceful shutdown
            self.listeners
                .spawn(listener_future);
        }

        let mut addresses = String::new();
        if !tcp_addresses.is_empty() {
            addresses.push_str("[TCP] ");
            addresses.push_str(&tcp_addresses.join(", "));
        }

        #[cfg(feature = "http3")]
        {
            if udp_addresses.is_empty() {
                addresses.push_str("[UDP] ");
                addresses.push_str(&udp_addresses.join(", "));
            }
        }

        info!(target: "vetis", "Server listening on {}", addresses);

        self.signal = Some(shut_sender);

        Ok(())
    }
}

impl vetis::VetisServer for Vetis {
    /// Listener type
    type RuntimeListener = Listener;
    /// Host type
    type RuntimeHost = Host;

    /// Returns a reference to the server configuration.
    ///
    /// This method provides access to the listeners and global settings
    /// configured when the server was created.
    fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// Starts the server without blocking.
    ///
    /// This method starts the server and returns immediately, allowing
    /// you to perform additional init or handle shutdown manually.
    ///
    /// Listeners and workers will be started here.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - No hosts have been added
    /// - Server fails to bind to configured addresses
    /// - TLS configuration fails
    async fn start(&mut self) -> VetisResult<()> {
        if self
            .config
            .hosts()
            .is_empty()
        {
            return Err(VetisError::host(HostError::NoHosts));
        }

        self.start_cache()
            .await?;

        self.start_listeners()
            .await?;

        Ok(())
    }

    /// Stops the server gracefully.
    ///
    /// This method shuts down all listeners and waits for ongoing
    /// requests to complete before returning.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - No listeners available
    /// - Server fails to stop properly
    async fn stop(mut self) -> VetisResult<()> {
        if self
            .listeners
            .is_empty()
        {
            return Err(VetisError::Stop("Vetis is not running".into()));
        }

        if let Some(signal) = self.signal.take() {
            let _ = signal.send(true);
        }

        while let Some(handle) = self
            .listeners
            .join_next()
            .await
        {
            match handle {
                Ok(_) => {
                    info!(target: "vetis", "Listener stopped successfully!");
                }
                Err(e) => {
                    error!(target: "vetis", "Internal error: {:?}", e);
                }
            }
        }

        Ok(())
    }
}
