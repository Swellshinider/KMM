mod input;
mod motion;
mod server;

#[cfg(test)]
mod test_support;

use rmcp::{ServiceExt, transport::stdio};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    // Tokio's blocking stdin read cannot be cancelled; do not wait for it after input stops.
    runtime.shutdown_timeout(std::time::Duration::from_millis(100));
    result
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (mouse, worker) = input::MouseClient::spawn(input::system_mouse)?;
    let (stdin, stdout) = stdio();
    let stdin = server::DisconnectReader {
        inner: stdin,
        shutdown: worker.shutdown_token(),
    };
    let service = server::MouseServer::new(mouse)
        .serve((stdin, stdout))
        .await?;
    tokio::select! {
        result = service.waiting() => { result?; }
        result = tokio::signal::ctrl_c() => { result?; }
    }
    Ok(())
}
