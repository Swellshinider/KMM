use std::{
    io::Write,
    process::{Command, Stdio},
};

fn kmm() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kmm"))
}

#[test]
fn help_and_actions_print_compact_output_and_succeed() {
    let help = kmm().arg("--help").output().unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("monitors"));
    assert!(stdout.contains("screenshot"));
    assert!(stdout.contains("run"));

    let actions = kmm().arg("actions").output().unwrap();
    assert!(actions.status.success());
    let stdout = String::from_utf8_lossy(&actions.stdout);
    assert!(stdout.contains("move-click x,y"));
    assert!(stdout.contains("scroll-down steps"));
    assert!(stdout.contains("--abs"));
    assert!(stdout.contains("--mode human|instant"));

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
        &["type", "x", "--mode", "turbo"],
        &["wait", "10", "--mode", "instant"],
        &["focus", "not-a-hex-id"],
        &["click", "10,20", "--monitor", "1", "--app", "1a04f2"],
        &["click", "--right", "--middle"],
        &["scroll-up", "0"],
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
