mod cli;
mod http;
mod input;
mod motion;
mod server;

#[cfg(test)]
mod test_support;

use std::{process::ExitCode, time::Duration};

use rmcp::{ServiceExt, transport::stdio};
use tokio_util::sync::CancellationToken;

fn main() -> ExitCode {
    let mode = match cli::parse(std::env::args().skip(1)) {
        Ok(cli::Mode::Help) => {
            print!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("{error}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    match start(mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn start(mode: cli::Mode) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        match mode {
            cli::Mode::Http { port } => run_http(port).await,
            _ => run().await,
        }
    });
    // Tokio's blocking stdin read cannot be cancelled; do not wait for it after input stops.
    runtime.shutdown_timeout(Duration::from_millis(100));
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

async fn run_http(port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let listener = http::bind(port)
        .await
        .map_err(|error| format!("Cannot listen on 127.0.0.1:{port}: {error}"))?;
    let (mouse, worker) = input::MouseClient::spawn(input::system_mouse)?;
    eprintln!(
        "Streamable HTTP MCP endpoint: http://{}/mcp",
        listener.local_addr()?
    );
    let stop = CancellationToken::new();
    let mut server = std::pin::pin!(http::serve(listener, mouse, stop.clone()));
    tokio::select! {
        result = &mut server => { result?; }
        result = tokio::signal::ctrl_c() => {
            result?;
            // Stop input first; the HTTP drain below may wait on open streams.
            worker.shutdown_token().cancel();
            stop.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(3), server).await;
        }
    }
    Ok(())
}
