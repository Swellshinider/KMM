#[cfg(windows)]
mod browser;
#[cfg(windows)]
mod browser_action;
#[cfg(windows)]
mod capture;
mod cli;
#[cfg(windows)]
mod desktop;
mod http;
mod input;
mod motion;
#[cfg(windows)]
mod native;
mod server;
#[cfg(windows)]
mod system_mouse;

#[cfg(test)]
mod test_support;

use std::{process::ExitCode, time::Duration};

use rmcp::{ServiceExt, transport::stdio};
use tokio_util::sync::CancellationToken;

fn main() -> ExitCode {
    let config = match cli::parse(std::env::args().skip(1)) {
        Ok(cli::Config {
            mode: cli::Mode::Help,
            ..
        }) => {
            print!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("{error}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    match start(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn start(config: cli::Config) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run(config));
    // Tokio's blocking stdin read cannot be cancelled; do not wait for it after input stops.
    runtime.shutdown_timeout(Duration::from_millis(100));
    result
}

async fn run(config: cli::Config) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(not(windows))]
    debug_assert!(config.browser_cdp_port.is_none() && !config.desktop);
    let listener = match config.mode {
        cli::Mode::Http { port } => Some(
            http::bind(port)
                .await
                .map_err(|error| format!("Cannot listen on 127.0.0.1:{port}: {error}"))?,
        ),
        _ => None,
    };
    let (mouse, worker) = input::MouseClient::spawn(input::system_mouse)?;
    #[cfg(windows)]
    let (_hotkey, desktop, browser) = {
        let hotkey = config
            .desktop
            .then(|| native::HotkeyGuard::start(worker.shutdown_token()))
            .transpose()?;
        let desktop = config
            .desktop
            .then(desktop::DesktopService::new)
            .transpose()?;
        let browser = match config.browser_cdp_port {
            Some(port) => Some(browser_action::BrowserService::new(
                browser::BrowserClient::connect(port).await?,
                desktop
                    .clone()
                    .ok_or("Desktop service is required for browser tools")?,
            )),
            None => None,
        };
        if config.desktop {
            eprintln!("Desktop tools enabled. Ctrl+Alt+F9 stops all input until restart.");
        }
        (hotkey, desktop, browser)
    };
    if let Some(listener) = listener {
        eprintln!(
            "Streamable HTTP MCP endpoint: http://{}/mcp",
            listener.local_addr()?
        );
        let stop = CancellationToken::new();
        #[cfg(windows)]
        let serve = async {
            if desktop.is_some() {
                http::serve_with_desktop(listener, mouse, stop.clone(), desktop, browser).await
            } else {
                http::serve(listener, mouse, stop.clone()).await
            }
        };
        #[cfg(not(windows))]
        let serve = http::serve(listener, mouse, stop.clone());
        let mut server = std::pin::pin!(serve);
        tokio::select! {
            result = &mut server => { result?; }
            result = tokio::signal::ctrl_c() => {
                result?;
                worker.shutdown_token().cancel();
                stop.cancel();
                let _ = tokio::time::timeout(Duration::from_secs(3), server).await;
            }
        }
        return Ok(());
    }
    let (stdin, stdout) = stdio();
    let stdin = server::DisconnectReader {
        inner: stdin,
        shutdown: worker.shutdown_token(),
    };
    let server = server::MouseServer::new(mouse);
    #[cfg(windows)]
    let server = server.with_desktop(desktop).with_browser(browser);
    let service = server.serve((stdin, stdout)).await?;
    tokio::select! {
        result = service.waiting() => { result?; }
        result = tokio::signal::ctrl_c() => { result?; }
    }
    Ok(())
}
