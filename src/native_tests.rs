use super::*;

#[test]
fn console_ctrl_guard_installs_and_drops_cleanly() {
    let cancel = CancelFlag::new();
    let guard = ConsoleCtrlGuard::install(cancel.clone());
    assert!(guard.is_some());
    assert!(!cancel.is_cancelled());
    drop(guard);
}
