use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn kmm() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kmm"))
}

fn kmm_isolated(cfg_path: &std::path::Path, shots_dir: Option<&std::path::Path>) -> Command {
    let mut cmd = kmm();
    cmd.env("KMM_CONFIG_PATH", cfg_path)
        .env_remove("KMM_SCREENSHOT_DIR")
        .env_remove("KMM_SCREENSHOT_MAX_AGE")
        .env_remove("KMM_SCREENSHOT_MAX_FILES")
        .env_remove("KMM_SCREENSHOT_MAX_SIZE");
    if let Some(dir) = shots_dir {
        cmd.env("KMM_SCREENSHOT_DIR", dir);
    }
    cmd
}

fn temp_test_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kmm-cli-test-{label}-{}-{}",
        std::process::id(),
        TEST_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn help_prints_compact_output_and_succeed() {
    let help = kmm().arg("--help").output().unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("monitors"));
    assert!(stdout.contains("screenshot"));
    assert!(stdout.contains("clean"));
    assert!(stdout.contains("config"));
    assert!(stdout.contains("kmm run -"));
    assert!(stdout.contains("kmm ui <app_id> --find"));
    assert!(stdout.contains("kmm apps --find <text>"));
    assert!(stdout.contains("pixels of the target's default screenshot"));

    let run_help = kmm().args(["run", "--help"]).output().unwrap();
    assert!(run_help.status.success());
    let stdout = String::from_utf8_lossy(&run_help.stdout);
    assert!(stdout.contains("automations"));
    assert!(stdout.contains("move-click"));
    assert!(stdout.contains("mode"));
}

#[test]
fn invalid_cli_arguments_return_exit_code_2() {
    for args in [
        &["--unknown-flag"][..],
        &["actions"],
        &["type", "x", "--mode", "turbo"],
        &["wait", "10", "--mode", "instant"],
        &["focus", "not-a-hex-id"],
        &["click", "10,20", "--monitor", "1", "--app", "1a04f2"],
        &["click", "--right", "--middle"],
        &["scroll-up", "0"],
        &[
            "screenshot",
            "--monitor",
            "1",
            "-o",
            "a.png",
            "--no-cleanup",
        ],
        &[
            "screenshot",
            "--monitor",
            "1",
            "--full",
            "--max-size",
            "800",
        ],
        &["click", "1,1", "--map", "800x600"],
        &["clean", "--all", "--keep", "2"],
        &["clean", "--policy", "--older-than", "1h"],
        &["config", "set"],
        &["config", "set", "--max-files", "0"],
        &["config", "set", "--max-age", "0s"],
        &["config", "set", "--max-size", "0B"],
    ] {
        let out = kmm().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?} got {:?}", out.status);
    }
}

#[test]
fn wait_command_works_without_os_input_in_compact_and_verbose_modes() {
    let out = kmm().args(["wait", "10"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK waited 10ms"
    );

    let out = kmm().args(["wait", "10", "--verbose"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("wait 10ms"));

    let out = kmm().args(["wait", "10", "--json"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"action\":\"wait\""));
}

#[cfg(windows)] // creating the input backend needs a display on Linux/macOS
#[test]
fn failed_run_reports_completed_steps_on_stdout_before_the_error() {
    let root = temp_test_dir("partial-run");
    let file = root.join("batch.json");
    // No window has this id, so the second step fails without any desktop input.
    fs::write(
        &file,
        r#"{"delay_ms":0,"automations":[{"actions":[{"type":"wait","value":1},{"type":"focus","value":"deadbeef"}]}]}"#,
    )
    .unwrap();
    for (flag, expected) in [
        (None, ""),
        (Some("--verbose"), "step 1/2: wait 1ms"),
        (Some("--json"), "{\"completed\":1,\"total\":2,"),
    ] {
        let out = kmm().arg("run").arg(&file).args(flag).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.starts_with(expected), "{flag:?}: {stdout}");
        assert_eq!(stdout.is_empty(), flag.is_none(), "{flag:?}: {stdout}");
        assert!(!stdout.contains("OK 1/2"));
        assert!(String::from_utf8_lossy(&out.stderr).contains("ERR: step 2/2 (focus):"));
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)] // window management requires Windows
#[test]
fn closing_an_unknown_window_fails_with_an_error_only() {
    // No window has this id, so nothing on the desktop is asked to close.
    let out = kmm()
        .args(["window", "deadbeef", "close"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("ERR:"));
}

#[test]
fn run_rejects_invalid_json_from_stdin_and_missing_files_before_dispatch() {
    let missing = kmm()
        .args(["run", "definitely-missing-file.json"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).starts_with("ERR:"));

    let mut child = kmm()
        .args(["run", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"automations":[{"actions":[{"type":"scroll-down","value":0}]}]}"#)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("scroll steps must be between 1 and 100"));
}

#[test]
fn config_show_set_and_reset_persist_isolated_settings() {
    let root = temp_test_dir("config");
    let cfg_path = root.join("config.json");
    let shots_dir = root.join("shots");
    let custom_dir = root.join("custom-shots");

    // Defaults
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["config", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"config_exists\":false"));
    assert!(stdout.contains("\"max_age_secs\":86400"));
    assert!(stdout.contains("\"max_files\":50"));
    assert!(stdout.contains("\"dir_source\":\"env\""));

    // Set age, count, size, and custom dir (without KMM_SCREENSHOT_DIR env override)
    let out = kmm_isolated(&cfg_path, None)
        .args([
            "config",
            "set",
            "--max-age",
            "2h",
            "--max-files",
            "12",
            "--max-size",
            "50MB",
            "--dir",
            &custom_dir.display().to_string(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("max_age=2h, max_files=12, max_size=50MB"));
    assert!(stdout.contains(&custom_dir.display().to_string()));
    assert!(cfg_path.exists());

    // Reset dir back to default and disable only max-age; other values persist
    let out = kmm_isolated(&cfg_path, None)
        .args(["config", "set", "--max-age", "off", "--dir", "default"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK config updated (max_age=off, max_files=12, max_size=50MB)"
    );

    // Compact show table reflects config sources
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["config", "show"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Key|Value|Source"));
    assert!(stdout.contains("max_age|off|config"));
    assert!(stdout.contains("max_files|12|config"));
    assert!(stdout.contains("max_size|50MB|config"));

    // Reset removes config file and restores defaults
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["config", "reset"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK config reset to defaults"
    );
    assert!(!cfg_path.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn clean_respects_filters_dry_run_policy_and_never_deletes_unrelated_files() {
    let root = temp_test_dir("clean");
    let cfg_path = root.join("config.json");
    let shots_dir = root.join("shots");
    fs::create_dir_all(&shots_dir).unwrap();

    let f1 = shots_dir.join("kmm-1000-mon-1-1-000000.png");
    let f2 = shots_dir.join("kmm-2000-mon-1-1-000001.png");
    let f3 = shots_dir.join("kmm-3000-mon-1-1-000002.png");
    let f4 = shots_dir.join("kmm-4000-mon-1-1-000003.png");
    let keep_unrelated = shots_dir.join("my-custom.png");
    fs::write(&f1, vec![1u8; 1_024]).unwrap();
    fs::write(&f2, vec![2u8; 1_024]).unwrap();
    fs::write(&f3, vec![3u8; 1_024]).unwrap();
    fs::write(&f4, vec![4u8; 1_024]).unwrap();
    fs::write(&keep_unrelated, vec![9u8; 2_048]).unwrap();

    // Dry run with --keep 2 reports 2 files without deleting anything
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["clean", "--keep", "2", "--dry-run"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK would clean 2 files (2KiB)"
    );
    assert!(f1.exists() && f2.exists() && f3.exists() && f4.exists());

    // Apply configured policy (--policy) after configuring max_files=3
    let set = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args([
            "config",
            "set",
            "--max-files",
            "3",
            "--max-age",
            "off",
            "--max-size",
            "off",
        ])
        .output()
        .unwrap();
    assert!(set.status.success());

    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["clean", "--policy"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK cleaned 1 file (1KiB)"
    );

    // Clean by size cap (--max-size 1KiB keeps at most 1 of the remaining 3 files)
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["clean", "--max-size", "1KiB", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"removed_files\":2"));
    assert!(stdout.contains("\"remaining_files\":1"));

    // Default `kmm clean` removes remaining managed screenshots, keeps unrelated file
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["clean"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK cleaned 1 file (1KiB)"
    );
    assert!(keep_unrelated.exists());

    // Subsequent clean reports 0 files
    let out = kmm_isolated(&cfg_path, Some(&shots_dir))
        .args(["clean"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "OK cleaned 0 files"
    );

    let _ = fs::remove_dir_all(&root);
}

/// Ends the helper even when an assertion fails, so it never outlives the test.
#[cfg(windows)]
struct Session(String);

#[cfg(windows)]
impl Session {
    fn kmm(&self) -> Command {
        let mut command = kmm();
        command
            .env_remove("KMM_SESSION")
            .args(["--session", &self.0]);
        command
    }
}

#[cfg(windows)]
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.kmm().args(["session", "stop"]).output();
    }
}

#[cfg(windows)]
#[test]
fn session_runs_commands_in_its_helper_until_stopped() {
    use std::time::{Duration, Instant};

    let start = kmm()
        .args(["session", "start", "--no-elevate"])
        .env_remove("KMM_SESSION")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&start.stdout);
    let id = stdout.trim().strip_prefix("OK session ");
    let session = Session(
        id.unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&start.stderr)))
            .to_string(),
    );
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();

    let waited = session.kmm().args(["wait", "10"]).output().unwrap();
    assert!(waited.status.success());
    assert_eq!(text(&waited.stdout), "OK waited 10ms");

    // The variable works like the flag and does not make the helper's child call back.
    let by_env = kmm()
        .env("KMM_SESSION", &session.0)
        .args(["wait", "1"])
        .output()
        .unwrap();
    assert_eq!(text(&by_env.stdout), "OK waited 1ms");

    // Errors and exit codes of the child come back unchanged.
    let missing = session.kmm().args(["text", "fffffffe"]).output().unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing.stderr).starts_with("ERR: "));

    // Only `run -` reads stdin: any other command must not wait for it to close.
    let mut open_stdin = session
        .kmm()
        .args(["wait", "1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let held = open_stdin.stdin.take();
    let deadline = Instant::now() + Duration::from_secs(10);
    while open_stdin.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the command waited for stdin");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(held);

    let batch = r#"{"automations":[{"actions":[{"type":"wait","value":1}]}]}"#;
    let mut piped = session
        .kmm()
        .args(["run", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    piped
        .stdin
        .take()
        .unwrap()
        .write_all(batch.as_bytes())
        .unwrap();
    let piped = piped.wait_with_output().unwrap();
    assert_eq!(text(&piped.stdout), "OK 1/1 actions");

    // Relative paths and KMM_* settings are the caller's, not the helper's.
    let dir = temp_test_dir("session");
    fs::write(dir.join("batch.json"), batch).unwrap();
    let from_file = session
        .kmm()
        .current_dir(&dir)
        .args(["run", "batch.json"])
        .output()
        .unwrap();
    assert_eq!(text(&from_file.stdout), "OK 1/1 actions");
    let config = session
        .kmm()
        .env("KMM_SCREENSHOT_DIR", dir.join("mine"))
        .args(["config", "show"])
        .output()
        .unwrap();
    assert!(text(&config.stdout).contains("mine|env"), "{config:?}");

    // The executable the helper runs cannot be swapped while the session is open.
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_kmm"));
    let moved = exe.with_extension("moved");
    let renamed = fs::rename(&exe, &moved);
    if renamed.is_ok() {
        fs::rename(&moved, &exe).unwrap();
    }
    assert!(renamed.is_err(), "kmm.exe was renamed during a session");

    let (tag, rest) = session.0.split_once('.').unwrap();
    let (pid, _) = rest.split_once('.').unwrap();
    let empty = kmm().args(["--session", "", "wait", "1"]).output().unwrap();
    assert_eq!(empty.status.code(), Some(1));
    assert!(text(&empty.stderr).contains("--session needs an id"));
    let other_helper = format!("{tag}.1.0000");
    let stranger = kmm()
        .args(["--session", &other_helper, "wait", "1"])
        .output()
        .unwrap();
    assert!(
        text(&stranger.stderr).contains("No kmm session"),
        "{stranger:?}"
    );

    // A process without the secret that connects and stays silent delays others only briefly.
    let silent = loop {
        let opened = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\kmm-{tag}"));
        match opened {
            Ok(pipe) => break pipe,
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let started = Instant::now();
    let unblocked = session.kmm().args(["wait", "1"]).output().unwrap();
    assert_eq!(text(&unblocked.stdout), "OK waited 1ms");
    assert!(started.elapsed() < Duration::from_secs(20));
    drop(silent);

    let wrong = format!("{tag}.{pid}.0000");
    let refused = kmm()
        .args(["--session", &wrong, "wait", "1"])
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stderr).contains("Unknown session id"));

    // A client that goes away cancels its command and leaves the session usable.
    let mut abandoned = session.kmm().args(["wait", "60000"]).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    abandoned.kill().unwrap();
    abandoned.wait().unwrap();
    let started = Instant::now();
    let after = session.kmm().args(["wait", "1"]).output().unwrap();
    assert_eq!(text(&after.stdout), "OK waited 1ms");
    assert!(started.elapsed() < Duration::from_secs(20));

    let stopped = session.kmm().args(["session", "stop"]).output().unwrap();
    assert_eq!(text(&stopped.stdout), "OK session stopped");
    std::thread::sleep(Duration::from_millis(500));
    let gone = session.kmm().args(["wait", "1"]).output().unwrap();
    assert_eq!(gone.status.code(), Some(1));
    assert!(text(&gone.stderr).contains("No kmm session"), "{gone:?}");
    let _ = fs::remove_dir_all(dir);
}
