use rmcp::ServiceExt;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::Handler;

/// The same line-framed transport supports real stdio and in-memory fixtures.
pub async fn serve<R, W>(handler: Handler, reader: R, writer: W) -> std::io::Result<()>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    serve_with_startup(handler, reader, writer, || ()).await
}

pub async fn serve_with_startup<R, W>(
    handler: Handler,
    reader: R,
    writer: W,
    ready: impl FnOnce() + Send,
) -> std::io::Result<()>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let running = handler
        .serve((reader, writer))
        .await
        .map_err(|_| std::io::Error::other("MCP initialization failed"))?;
    ready();
    running
        .waiting()
        .await
        .map_err(|_| std::io::Error::other("MCP transport failed"))?;
    Ok(())
}
