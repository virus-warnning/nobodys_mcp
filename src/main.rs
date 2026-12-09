mod config;
mod server;
mod tools;

use config::Config;
use server::NobodyMcpServer;
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Initialize tracing
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("nobodys_mcp=info".parse()?),
        )
        .init();

    // Load configuration
    let config = Config::load_or_default()?;

    info!(
        "Starting {} v{} on {}:{}{}",
        config.server_name, config.version, config.host, config.port, config.endpoint
    );

    // Build the MCP server
    let endpoint = config.endpoint.clone();
    let addr: SocketAddr = format!("{}:{}", config.host, config.port).parse()?;
    let server = NobodyMcpServer::new(config.clone());

    // ─── Streamable HTTP transport config ──────────────────────────────────────
    //
    // `sse_keep_alive` (default 15s) sends an SSE comment (`: ping`) on open
    // event-stream connections. This prevents reverse proxies (Nginx
    // `proxy_read_timeout` = 60s, cloud LBs = 30-60s) from killing idle SSE
    // streams. Without it, agents see the connection drop and mark the MCP
    // server as dead, removing all tools.
    //
    // We explicitly set it to 15s to document intent and ensure it's active.
    let http_config = StreamableHttpServerConfig::default()
        .with_allowed_hosts(config.allowed_hosts.clone());

    // ─── Session manager config ────────────────────────────────────────────────
    //
    // `LocalSessionManager` keeps all session state in process memory.
    //
    // CRITICAL FIX: The default `keep_alive` is 300s (5 minutes). After that
    // idle period the session worker self-terminates and the `Mcp-Session-Id`
    // becomes invalid. When the agent later sends a request with that old ID,
    // the server returns 404 → the agent considers the MCP server unreachable
    // and drops all tools.
    //
    // We extend it to 24 hours so long-running agents (e.g., Claude Desktop
    // left open overnight) retain their session. The session is still cleaned
    // up on process restart, at which point the agent re-initializes normally.
    let mut session_manager = LocalSessionManager::default();
    session_manager.session_config.keep_alive = Some(Duration::from_secs(86400));
    session_manager.session_config.init_timeout = Some(Duration::from_secs(60));

    let service: StreamableHttpService<NobodyMcpServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || Ok(server.clone()),
            Arc::new(session_manager),
            http_config,
        );

    // Build axum router
    let router = axum::Router::new().nest_service(&endpoint, service);

    // Start server
    info!("Server listening at http://{addr}{endpoint}");

    axum::serve(tokio::net::TcpListener::bind(addr).await?, router).await?;

    Ok(())
}
