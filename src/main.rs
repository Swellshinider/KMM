mod backend;
mod cancel;
#[cfg(windows)]
mod capture;
mod cli;
#[cfg(windows)]
mod desktop;
mod input;
mod motion;
#[cfg(windows)]
mod native;
mod output;
mod runner;
mod schema;
mod screenshots;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod system_mouse;
mod typing;
mod ui;
mod view;
mod window_ops;

#[cfg(test)]
mod test_support;

use std::{io::Read, process::ExitCode};

use clap::Parser;

use crate::{
    cancel::CancelFlag,
    cli::{Cli, Command, ConfigCommand, SessionCommand},
    input::{InputEngine, system_mouse},
    output::OutputMode,
    runner::{RunError, Runner, Target},
    schema::{ActionSpec, parse_and_validate},
    screenshots::{CleanMode, ConfigUpdate, RetentionPolicy},
};

const EXIT_OK: u8 = 0;
const EXIT_ERR: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_CANCELLED: u8 = 130;

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = if error.exit_code() == 0 {
                EXIT_OK
            } else {
                EXIT_USAGE
            };
            let _ = error.print();
            return ExitCode::from(code);
        }
    };

    let mode = OutputMode::from_flags(cli.verbose, cli.json);
    let cancel = CancelFlag::new();

    #[cfg(windows)]
    let _ctrl_guard = native::ConsoleCtrlGuard::install(cancel.clone());
    #[cfg(windows)]
    session::watch_helper(&cancel);

    #[cfg(windows)]
    match session::forward(&cli, &cancel) {
        Ok(Some(code)) => return ExitCode::from(code),
        Ok(None) => {}
        Err(message) => {
            eprintln!("ERR: {message}");
            return ExitCode::from(if cancel.is_cancelled() {
                EXIT_CANCELLED
            } else {
                EXIT_ERR
            });
        }
    }
    #[cfg(not(windows))]
    if cli.session.is_some() {
        eprintln!("ERR: Sessions require Windows");
        return ExitCode::from(EXIT_ERR);
    }

    match dispatch(cli.command, mode, &cancel) {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            ExitCode::from(EXIT_OK)
        }
        Err(err) => {
            if let Some(partial) = &err.partial
                && let Ok(text) = output::format_run(partial, mode)
                && !text.is_empty()
            {
                println!("{text}");
            }
            eprintln!("ERR: {}", err.message);
            ExitCode::from(if err.cancelled || cancel.is_cancelled() {
                EXIT_CANCELLED
            } else {
                EXIT_ERR
            })
        }
    }
}

fn plain_err(message: String, cancel: &CancelFlag) -> RunError {
    RunError {
        message,
        cancelled: cancel.is_cancelled(),
        partial: None,
    }
}

#[cfg(not(windows))]
use backend::UnsupportedBackend as NativeBackend;
#[cfg(windows)]
use backend::WindowsBackend as NativeBackend;

type DefaultRunner = Runner<input::SystemMouse, NativeBackend>;

fn make_runner(cancel: &CancelFlag) -> Result<DefaultRunner, RunError> {
    let mouse = system_mouse().map_err(|e| plain_err(e, cancel))?;
    Ok(Runner::new(InputEngine::new(mouse), NativeBackend))
}

#[cfg(windows)]
fn start_emergency_hotkey(cancel: &CancelFlag) -> Option<native::HotkeyGuard> {
    // Inside a session the helper owns the emergency stop and interrupts this process.
    if session::in_session() {
        return None;
    }
    match native::HotkeyGuard::start(cancel.clone()) {
        Ok(guard) => {
            if !guard.registered {
                eprintln!(
                    "WARN: Ctrl+Alt+F9 is held by another process (such as a kmm session); watching the keys instead, which fails while an administrator window has focus"
                );
            }
            Some(guard)
        }
        Err(err) => {
            // Do not fail a short CLI command, but warn on stderr so the user knows
            // Ctrl+Alt+F9 is unavailable.
            eprintln!("WARN: {err}");
            None
        }
    }
}

fn dispatch(command: Command, mode: OutputMode, cancel: &CancelFlag) -> Result<String, RunError> {
    let cli_exec_mode = command.cli_mode();
    let exec_mode = cli_exec_mode.unwrap_or_default();
    let map = command.cli_map();
    match command {
        Command::Monitors => {
            #[cfg(windows)]
            {
                let list = desktop::list_monitors().map_err(|e| plain_err(e, cancel))?;
                output::format_monitors(&list, mode).map_err(|e| plain_err(e, cancel))
            }
            #[cfg(not(windows))]
            {
                Err(plain_err(
                    "monitors currently requires Windows".into(),
                    cancel,
                ))
            }
        }

        Command::Apps { monitor_id, find } => {
            #[cfg(windows)]
            {
                let apps = desktop::list_apps(monitor_id, find.as_deref())
                    .map_err(|e| plain_err(e, cancel))?;
                output::format_apps(&apps, monitor_id, mode).map_err(|e| plain_err(e, cancel))
            }
            #[cfg(not(windows))]
            {
                let _ = (monitor_id, find);
                Err(plain_err("apps currently requires Windows".into(), cancel))
            }
        }

        Command::Focus { app_id } => {
            #[cfg(windows)]
            {
                let target = desktop::resolve_window(&app_id).map_err(|e| plain_err(e, cancel))?;
                let info =
                    desktop::focus_window(&target, cancel).map_err(|e| plain_err(e, cancel))?;
                match mode {
                    OutputMode::Json => {
                        serde_json::to_string(&info).map_err(|e| plain_err(e.to_string(), cancel))
                    }
                    OutputMode::Compact => Ok(format!("OK focused {}", info.id)),
                    OutputMode::Verbose => Ok(format!(
                        "OK focused {} ({} pid={} monitor={} bounds={},{} {}x{})",
                        info.id,
                        output::sanitize_cell(&info.name),
                        info.pid,
                        info.monitor_id,
                        info.bounds.x,
                        info.bounds.y,
                        info.bounds.width,
                        info.bounds.height
                    )),
                }
            }
            #[cfg(not(windows))]
            {
                let _ = app_id;
                Err(plain_err("focus currently requires Windows".into(), cancel))
            }
        }

        Command::Window { app_id, op } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let (op, size, slot) = op.parts();
            let action = ActionSpec::Window {
                value: app_id,
                op,
                size,
                slot,
            };
            let mut runner = make_runner(cancel)?;
            let trace = runner.run_action(&action, &Target::DefaultPrimary, exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Screenshot {
            app_id,
            monitor,
            output: output_path,
            crop,
            max_size,
            full,
            no_cleanup,
        } => {
            #[cfg(windows)]
            {
                let monitors = desktop::list_monitors().map_err(|e| plain_err(e, cancel))?;
                let (target_slug, app_target, mon_target) = match (app_id, monitor) {
                    (Some(id), None) => {
                        let target =
                            desktop::resolve_window(&id).map_err(|e| plain_err(e, cancel))?;
                        let slug = screenshots::app_slug(&target.id);
                        (slug, Some(target), None)
                    }
                    (None, Some(mon_id)) => {
                        let mon = monitors.by_id(mon_id).map_err(|e| plain_err(e, cancel))?;
                        let slug = screenshots::monitor_slug(mon.id);
                        (slug, None, Some(mon))
                    }
                    (None, None) => {
                        return Err(plain_err(
                            "Specify either <app_id> or --monitor <id> for screenshot".into(),
                            cancel,
                        ));
                    }
                    (Some(_), Some(_)) => {
                        return Err(plain_err(
                            "Specify either <app_id> or --monitor <id>, not both".into(),
                            cancel,
                        ));
                    }
                };

                let (resolved_path, managed_cfg) =
                    screenshots::prepare_output(output_path, &target_slug)
                        .map_err(|e| plain_err(e, cancel))?;

                let meta = if let Some(target) = app_target {
                    capture::capture_window_to_file(
                        &target,
                        &monitors,
                        &resolved_path,
                        crop.map(Into::into),
                        max_size,
                        full,
                        cancel,
                    )
                    .map_err(|e| plain_err(e, cancel))?
                } else {
                    let mon = mon_target.expect("monitor target validated above");
                    capture::capture_monitor_to_file(
                        mon,
                        &resolved_path,
                        crop.map(Into::into),
                        max_size,
                        full,
                        cancel,
                    )
                    .map_err(|e| plain_err(e, cancel))?
                };

                let pruned = if no_cleanup {
                    None
                } else {
                    screenshots::prune_after_capture(managed_cfg.as_ref(), &resolved_path, cancel)
                };

                output::format_screenshot(&meta, pruned, mode).map_err(|e| plain_err(e, cancel))
            }
            #[cfg(not(windows))]
            {
                let _ = (
                    app_id,
                    monitor,
                    output_path,
                    crop,
                    max_size,
                    full,
                    no_cleanup,
                );
                Err(plain_err(
                    "screenshot currently requires Windows".into(),
                    cancel,
                ))
            }
        }

        Command::Ui { app_id, find, all } => {
            let listing = ui::read(&NativeBackend, &app_id, find.as_deref(), all, cancel)
                .map_err(|e| plain_err(e, cancel))?;
            if mode != OutputMode::Json {
                return Ok(output::ui_table(&listing));
            }
            if listing.more > 0 {
                eprintln!("WARN: {} more, use --find", listing.more);
            }
            serde_json::to_string(&listing.items).map_err(|e| plain_err(e.to_string(), cancel))
        }

        Command::Session { action } => {
            #[cfg(windows)]
            {
                match action {
                    SessionCommand::Start { no_elevate } => {
                        let id = session::start(!no_elevate, cancel)
                            .map_err(|e| plain_err(e, cancel))?;
                        Ok(match mode {
                            OutputMode::Json => serde_json::json!({ "session": id }).to_string(),
                            _ => format!("OK session {id}"),
                        })
                    }
                    SessionCommand::Stop => Err(plain_err(
                        "No session id: pass --session <id> or set KMM_SESSION".into(),
                        cancel,
                    )),
                    SessionCommand::Serve {
                        tag,
                        client_pid,
                        sid,
                    } => {
                        session::serve(&tag, client_pid, &sid, cancel)
                            .map_err(|e| plain_err(e, cancel))?;
                        Ok(String::new())
                    }
                }
            }
            #[cfg(not(windows))]
            {
                match action {
                    SessionCommand::Start { no_elevate } => {
                        let _ = no_elevate;
                    }
                    SessionCommand::Serve {
                        tag,
                        client_pid,
                        sid,
                    } => {
                        let _ = (tag, client_pid, sid);
                    }
                    SessionCommand::Stop => {}
                }
                Err(plain_err("Sessions require Windows".into(), cancel))
            }
        }

        Command::Text { app_id, lines } => {
            let panes = ui::read_text(&NativeBackend, &app_id, lines, cancel)
                .map_err(|e| plain_err(e, cancel))?;
            Ok(match mode {
                OutputMode::Compact => output::text_block(&panes),
                OutputMode::Verbose => format!(
                    "text app:{app_id} (panes={})\n{}",
                    panes.len(),
                    output::text_block(&panes)
                ),
                OutputMode::Json => serde_json::json!({ "id": app_id, "panes": panes }).to_string(),
            })
        }

        Command::Clean {
            all,
            policy,
            older_than,
            keep,
            max_size,
            dry_run,
        } => {
            let cfg = screenshots::load_effective_config().map_err(|e| plain_err(e, cancel))?;
            let clean_mode = if policy {
                CleanMode::Policy(cfg.policy)
            } else if older_than.is_some() || keep.is_some() || max_size.is_some() {
                CleanMode::Policy(RetentionPolicy {
                    max_age_secs: older_than,
                    max_files: keep,
                    max_bytes: max_size,
                })
            } else {
                let _ = all;
                CleanMode::All
            };
            let report = screenshots::clean_managed_dir(&cfg.dir, clean_mode, dry_run, cancel)
                .map_err(|e| plain_err(e, cancel))?;
            output::format_clean(&report, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Config { action } => match action.unwrap_or(ConfigCommand::Show) {
            ConfigCommand::Show => {
                let cfg = screenshots::load_effective_config().map_err(|e| plain_err(e, cancel))?;
                let usage = screenshots::managed_dir_usage(&cfg.dir, cancel)
                    .map_err(|e| plain_err(e, cancel))?;
                output::format_config_show(&cfg, &usage, mode).map_err(|e| plain_err(e, cancel))
            }
            ConfigCommand::Set {
                max_age,
                max_files,
                max_size,
                dir,
            } => {
                let cfg = screenshots::update_config(&ConfigUpdate {
                    dir,
                    max_age_secs: max_age,
                    max_files,
                    max_bytes: max_size,
                })
                .map_err(|e| plain_err(e, cancel))?;
                output::format_config_updated(&cfg, mode).map_err(|e| plain_err(e, cancel))
            }
            ConfigCommand::Reset => {
                let cfg = screenshots::reset_config().map_err(|e| plain_err(e, cancel))?;
                output::format_config_reset(&cfg, mode).map_err(|e| plain_err(e, cancel))
            }
        },

        Command::Cursor { target } => {
            let runner = make_runner(cancel)?;
            let target = target.into_target();
            let (x, y, vx, vy, label) = runner
                .cursor_in_target(&target)
                .map_err(|e| plain_err(e, cancel))?;
            output::format_cursor(x, y, vx, vy, &label, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Wait { ms } => {
            let started = std::time::Instant::now();
            let (compact, verbose) =
                runner::wait_step(ms, cancel).map_err(|e| plain_err(e, cancel))?;
            let trace = runner::StepTrace {
                action: "wait".into(),
                compact,
                verbose,
                elapsed_ms: started.elapsed().as_millis() as u64,
            };
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Move {
            point,
            target,
            duration,
            ..
        } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::Move {
                value: point.as_array(),
                duration_ms: duration,
                mode: None,
                monitor: None,
                app: None,
                abs: None,
            };
            let mut runner = make_runner(cancel)?;
            runner.map = map;
            let trace = runner.run_action(&action, &target.into_target(), exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Click {
            point,
            target,
            button,
            ..
        } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::Click {
                value: point.map(|p| p.as_array()),
                button: Some(button.button()),
                mode: None,
                monitor: None,
                app: None,
                abs: None,
            };
            let mut runner = make_runner(cancel)?;
            runner.map = map;
            let trace = runner.run_action(&action, &target.into_target(), exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::DoubleClick {
            point,
            target,
            button,
            ..
        } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::DoubleClick {
                value: point.map(|p| p.as_array()),
                button: Some(button.button()),
                mode: None,
                monitor: None,
                app: None,
                abs: None,
            };
            let mut runner = make_runner(cancel)?;
            runner.map = map;
            let trace = runner.run_action(&action, &target.into_target(), exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::MoveClick {
            point,
            target,
            button,
            duration,
            delay,
            ..
        } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::MoveClick {
                value: point.as_array(),
                button: Some(button.button()),
                duration_ms: duration,
                delay_ms: delay,
                mode: None,
                monitor: None,
                app: None,
                abs: None,
            };
            let mut runner = make_runner(cancel)?;
            runner.map = map;
            let trace = runner.run_action(&action, &target.into_target(), exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Hold {
            ms,
            point,
            target,
            button,
            ..
        } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::Hold {
                value: ms,
                at: point.map(|p| p.as_array()),
                button: Some(button.button()),
                mode: None,
                monitor: None,
                app: None,
                abs: None,
            };
            let mut runner = make_runner(cancel)?;
            runner.map = map;
            let trace = runner.run_action(&action, &target.into_target(), exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Drag {
            from,
            to,
            target,
            button,
            duration,
            ..
        } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::Drag {
                from: from.as_array(),
                to: to.as_array(),
                button: Some(button.button()),
                duration_ms: duration,
                mode: None,
                monitor: None,
                app: None,
                abs: None,
            };
            let mut runner = make_runner(cancel)?;
            runner.map = map;
            let trace = runner.run_action(&action, &target.into_target(), exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::ScrollUp { steps } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::ScrollUp { value: steps };
            let mut runner = make_runner(cancel)?;
            let trace = runner.run_action(&action, &Target::DefaultPrimary, exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::ScrollDown { steps } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::ScrollDown { value: steps };
            let mut runner = make_runner(cancel)?;
            let trace = runner.run_action(&action, &Target::DefaultPrimary, exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Type { text, delay, .. } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::Type {
                value: text,
                delay_ms: delay,
                mode: None,
            };
            let mut runner = make_runner(cancel)?;
            let trace = runner.run_action(&action, &Target::DefaultPrimary, exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Key { combo } => {
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let action = ActionSpec::Key { value: combo };
            let mut runner = make_runner(cancel)?;
            let trace = runner.run_action(&action, &Target::DefaultPrimary, exec_mode, cancel)?;
            output::format_step(&trace, mode).map_err(|e| plain_err(e, cancel))
        }

        Command::Run {
            file,
            target,
            delay,
            ..
        } => {
            let raw = read_automation_input(&file, cancel).map_err(|e| plain_err(e, cancel))?;
            let parsed = parse_and_validate(&raw).map_err(|e| plain_err(e, cancel))?;
            #[cfg(windows)]
            let _hotkey = start_emergency_hotkey(cancel);
            let mut runner = make_runner(cancel)?;
            let summary = runner.run_automation(
                &parsed,
                &target.into_target(),
                delay,
                cli_exec_mode,
                cancel,
            )?;
            output::format_run(&summary, mode).map_err(|e| plain_err(e, cancel))
        }
    }
}

fn read_automation_input(source: &str, cancel: &CancelFlag) -> Result<String, String> {
    if source == "-" {
        // Read on a helper thread so Ctrl+C can interrupt a blocked interactive stdin;
        // the abandoned thread dies with the process.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = tx.send(std::io::stdin().read_to_string(&mut buf).map(|_| buf));
        });
        loop {
            if cancel.is_cancelled() {
                return Err("Operation cancelled".into());
            }
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(result) => {
                    return result
                        .map_err(|e| format!("Cannot read automation JSON from stdin: {e}"));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Cannot read automation JSON from stdin".into());
                }
            }
        }
    } else {
        std::fs::read_to_string(source)
            .map_err(|e| format!("Cannot read automation file '{source}': {e}"))
    }
}
