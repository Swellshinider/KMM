use std::{
    collections::HashMap,
    ffi::OsString,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::{
    managed::{
        ManagedFile, allocate_managed_path, auto_prune_best_effort, is_managed_filename,
        select_candidates,
    },
    *,
};
use crate::cancel::CancelFlag;

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kmm-test-{label}-{}-{}",
        std::process::id(),
        FILENAME_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn map_env(map: &HashMap<String, String>) -> impl Fn(&str) -> Result<Option<String>, String> + '_ {
    move |k: &str| Ok(map.get(k).cloned())
}

#[test]
fn parses_durations_sizes_and_settings() {
    assert_eq!(parse_duration_secs("0s").unwrap(), 0);
    assert_eq!(parse_duration_secs("30s").unwrap(), 30);
    assert_eq!(parse_duration_secs("15m").unwrap(), 900);
    assert_eq!(parse_duration_secs("24H").unwrap(), 86_400);
    assert_eq!(parse_duration_secs("7d").unwrap(), 604_800);
    assert!(parse_duration_secs("").is_err());
    assert!(parse_duration_secs("10").is_err());
    assert!(parse_duration_secs("10w").is_err());
    assert!(parse_duration_secs("-5m").is_err());

    assert_eq!(parse_max_age_setting("off").unwrap(), LimitSetting::Off);
    assert_eq!(parse_max_age_setting("NONE").unwrap(), LimitSetting::Off);
    assert_eq!(
        parse_max_age_setting("1h").unwrap(),
        LimitSetting::Value(3_600)
    );
    assert!(parse_max_age_setting("0s").is_err());

    assert_eq!(parse_max_files_setting("off").unwrap(), LimitSetting::Off);
    assert_eq!(
        parse_max_files_setting("25").unwrap(),
        LimitSetting::Value(25)
    );
    assert!(parse_max_files_setting("0").is_err());
    assert!(parse_max_files_setting("-1").is_err());

    assert_eq!(parse_size_bytes("0").unwrap(), 0);
    assert_eq!(parse_size_bytes("512B").unwrap(), 512);
    assert_eq!(parse_size_bytes("10KB").unwrap(), 10_000);
    assert_eq!(parse_size_bytes("10KiB").unwrap(), 10_240);
    assert_eq!(parse_size_bytes("50MB").unwrap(), 50_000_000);
    assert_eq!(parse_size_bytes("200MiB").unwrap(), 200 * 1024 * 1024);
    assert_eq!(parse_size_bytes("1GB").unwrap(), 1_000_000_000);
    assert_eq!(parse_size_bytes("2GiB").unwrap(), 2 * 1024 * 1024 * 1024);
    assert!(parse_size_bytes("50TB").is_err());
    assert!(parse_size_bytes("MB").is_err());

    assert_eq!(parse_max_size_setting("off").unwrap(), LimitSetting::Off);
    assert!(parse_max_size_setting("0B").is_err());
    assert_eq!(
        parse_max_size_setting("100MiB").unwrap(),
        LimitSetting::Value(100 * 1024 * 1024)
    );
}

#[test]
fn formats_durations_and_bytes_with_exact_unit_round_trip() {
    assert_eq!(format_duration(0), "0s");
    assert_eq!(format_duration(45), "45s");
    assert_eq!(format_duration(900), "15m");
    assert_eq!(format_duration(86_400), "1d");
    assert_eq!(format_duration(3_600), "1h");
    assert_eq!(format_duration(90), "90s");

    assert_eq!(format_bytes(0), "0B");
    assert_eq!(format_bytes(512), "512B");
    assert_eq!(format_bytes(2_048), "2KiB");
    assert_eq!(format_bytes(10_000), "10KB");
    assert_eq!(format_bytes(50_000_000), "50MB");
    assert_eq!(format_bytes(1_000_000_000), "1GB");
    assert_eq!(format_bytes(200 * 1024 * 1024), "200MiB");
    assert_eq!(format_bytes(1_536 * 1024), "1.5MiB");

    // Exact SI and IEC units round-trip cleanly through parse_size_bytes.
    for raw in ["512B", "10KB", "2KiB", "50MB", "200MiB", "1GB", "2GiB"] {
        let parsed = parse_size_bytes(raw).unwrap();
        assert_eq!(parse_size_bytes(&format_bytes(parsed)).unwrap(), parsed);
    }
}

#[test]
fn managed_filename_guard_matches_only_kmm_pngs() {
    assert!(is_managed_filename(
        "kmm-1700000000-app-1a04f2-123-000000.png"
    ));
    assert!(!is_managed_filename("kmm-.png"));
    assert!(!is_managed_filename("window.png"));
    assert!(!is_managed_filename("kmm-123.jpg"));
    assert!(!is_managed_filename("other-kmm-123.png"));
}

#[test]
fn config_precedence_absolutizes_dir_validates_env_before_writing_and_recovers_on_reset() {
    let root = unique_temp_dir("cfg");
    let cfg_path = root.join("config.json");
    let custom_dir = root.join("custom-shots");

    let mut env_map = HashMap::new();
    env_map.insert(ENV_CONFIG_PATH.to_string(), cfg_path.display().to_string());

    // 1. Built-in defaults when config file does not exist.
    let eff = load_effective_config_with(&map_env(&env_map)).unwrap();
    assert!(!eff.config_exists);
    assert_eq!(eff.dir_source, ConfigSource::Default);
    assert_eq!(eff.policy.max_age_secs, Some(DEFAULT_MAX_AGE_SECS));
    assert_eq!(eff.policy.max_files, Some(DEFAULT_MAX_FILES));
    assert_eq!(eff.policy.max_bytes, Some(DEFAULT_MAX_BYTES));

    // 2. Partial update persists only modified fields; relative dir is absolutized.
    let eff = update_config_with(
        &ConfigUpdate {
            dir: Some(DirSetting::Custom(PathBuf::from("rel-shots"))),
            max_age_secs: Some(LimitSetting::Off),
            max_files: Some(LimitSetting::Value(15)),
            max_bytes: None,
        },
        &map_env(&env_map),
    )
    .unwrap();
    assert!(eff.config_exists);
    assert!(eff.dir.is_absolute());
    assert!(eff.dir.ends_with("rel-shots"));
    assert_eq!(eff.dir_source, ConfigSource::Config);
    assert_eq!(eff.policy.max_age_secs, None);
    assert_eq!(eff.max_age_source, ConfigSource::Config);
    assert_eq!(eff.policy.max_files, Some(15));
    assert_eq!(eff.max_files_source, ConfigSource::Config);
    assert_eq!(eff.policy.max_bytes, Some(DEFAULT_MAX_BYTES));
    assert_eq!(eff.max_bytes_source, ConfigSource::Default);

    // 3. Updating dir to Custom(abs) and back to Default works cleanly.
    let eff = update_config_with(
        &ConfigUpdate {
            dir: Some(DirSetting::Custom(custom_dir.clone())),
            ..Default::default()
        },
        &map_env(&env_map),
    )
    .unwrap();
    assert_eq!(eff.dir, custom_dir);
    let eff = update_config_with(
        &ConfigUpdate {
            dir: Some(DirSetting::Default),
            ..Default::default()
        },
        &map_env(&env_map),
    )
    .unwrap();
    assert_eq!(eff.dir_source, ConfigSource::Default);

    // 4. Invalid env override fails BEFORE mutating or deleting config.json.
    let before_raw = fs::read_to_string(&cfg_path).unwrap();
    let mut bad_env = env_map.clone();
    bad_env.insert(ENV_SCREENSHOT_MAX_AGE.to_string(), "invalid".to_string());
    assert!(
        update_config_with(
            &ConfigUpdate {
                max_files: Some(LimitSetting::Value(99)),
                ..Default::default()
            },
            &map_env(&bad_env)
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_raw);
    assert!(reset_config_with(&map_env(&bad_env)).is_err());
    assert!(cfg_path.exists());

    // 5. Valid environment overrides config values cleanly.
    let mut valid_env = env_map.clone();
    valid_env.insert(ENV_SCREENSHOT_MAX_AGE.to_string(), "30m".to_string());
    valid_env.insert(ENV_SCREENSHOT_MAX_SIZE.to_string(), "10MiB".to_string());
    let eff = load_effective_config_with(&map_env(&valid_env)).unwrap();
    assert!(eff.has_env_override());
    assert_eq!(eff.policy.max_age_secs, Some(1_800));
    assert_eq!(eff.max_age_source, ConfigSource::Env);
    assert_eq!(eff.policy.max_bytes, Some(10 * 1024 * 1024));
    assert_eq!(eff.max_bytes_source, ConfigSource::Env);
    assert_eq!(eff.policy.max_files, Some(15));
    assert_eq!(eff.max_files_source, ConfigSource::Config);

    // 6. Corrupt / invalid stored configs fail fast on load, and reset recovers cleanly.
    for bad_json in [
        "{not json",
        r#"{"screenshots":{"unknown":1}}"#,
        r#"{"screenshots":{"max_files":0}}"#,
        r#"{"screenshots":{"max_age_secs":0}}"#,
        r#"{"screenshots":{"max_bytes":0}}"#,
        r#"{"screenshots":{"dir":"relative/path"}}"#,
    ] {
        fs::write(&cfg_path, bad_json).unwrap();
        assert!(
            load_effective_config_with(&map_env(&env_map)).is_err(),
            "{bad_json} should fail"
        );
    }
    let eff = reset_config_with(&map_env(&env_map)).unwrap();
    assert!(!eff.config_exists);
    assert_eq!(eff.policy, RetentionPolicy::default());
    assert_eq!(eff.max_age_source, ConfigSource::Default);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn retention_selection_combines_age_count_size_and_handles_boundaries_and_clock_skew() {
    let now = UNIX_EPOCH + Duration::from_secs(10_000);
    let mk = |name: &str, modified: SystemTime, bytes: u64| ManagedFile {
        path: PathBuf::from(name),
        file_name: OsString::from(name),
        bytes,
        modified,
    };

    // Sorted oldest -> newest, including exact boundary (age == 3600) and future mtime.
    let files = vec![
        mk("kmm-1.png", now - Duration::from_secs(3_601), 100), // > 3600s -> removed by age
        mk("kmm-2.png", now - Duration::from_secs(3_600), 400), // == 3600s -> NOT removed by age
        mk("kmm-3.png", now - Duration::from_secs(500), 400),
        mk("kmm-4.png", now + Duration::from_secs(60), 400), // future mtime -> age clamped to 0
        mk("kmm-5.png", now - Duration::from_secs(10), 900), // excluded newly captured
    ];

    // Pure age check: only strictly older than 3600s is removed; exact boundary & future mtime survive.
    let age_only = select_candidates(
        &files,
        CleanMode::Policy(RetentionPolicy {
            max_age_secs: Some(3_600),
            max_files: None,
            max_bytes: None,
        }),
        now,
        None,
    );
    assert_eq!(age_only, vec![true, false, false, false, false]);

    // Combined age + count + size, with excluded kmm-5 exceeding max_bytes alone.
    let policy = RetentionPolicy {
        max_age_secs: Some(3_600),
        max_files: Some(3),
        max_bytes: Some(800),
    };
    let marked = select_candidates(
        &files,
        CleanMode::Policy(policy),
        now,
        Some(std::ffi::OsStr::new("kmm-5.png")),
    );
    assert_eq!(marked, vec![true, true, true, true, false]);

    // With higher byte cap (1300), kmm-4 + kmm-5 fit (400 + 900 = 1300).
    let policy2 = RetentionPolicy {
        max_age_secs: Some(3_600),
        max_files: Some(3),
        max_bytes: Some(1_300),
    };
    let marked2 = select_candidates(
        &files,
        CleanMode::Policy(policy2),
        now,
        Some(std::ffi::OsStr::new("kmm-5.png")),
    );
    assert_eq!(marked2, vec![true, true, true, false, false]);
}

#[test]
fn clean_managed_dir_ignores_unrelated_files_supports_dry_run_and_honors_cancel() {
    let dir = unique_temp_dir("clean");
    let p1 = dir.join("kmm-1000-app-1-1-000000.png");
    let p2 = dir.join("kmm-2000-app-1-1-000001.png");
    let p3 = dir.join("kmm-3000-app-1-1-000002.png");
    let unrelated = dir.join("user-important.png");
    let subdir = dir.join("kmm-fake.png");

    fs::write(&p1, vec![1u8; 100]).unwrap();
    fs::write(&p2, vec![2u8; 200]).unwrap();
    fs::write(&p3, vec![3u8; 300]).unwrap();
    fs::write(&unrelated, vec![9u8; 500]).unwrap();
    fs::create_dir(&subdir).unwrap();

    // Pre-cancelled flag aborts without deleting anything.
    let cancelled = CancelFlag::new();
    cancelled.cancel();
    let err = clean_managed_dir(&dir, CleanMode::All, false, &cancelled).unwrap_err();
    assert!(err.contains("cancelled"));
    assert!(p1.exists() && p2.exists() && p3.exists());

    let cancel = CancelFlag::new();

    // Dry run keeps 1 newest managed file -> would delete 2 files.
    let dry = clean_managed_dir(
        &dir,
        CleanMode::Policy(RetentionPolicy {
            max_age_secs: None,
            max_files: Some(1),
            max_bytes: None,
        }),
        true,
        &cancel,
    )
    .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.removed_files, 2);
    assert_eq!(dry.remaining_files, 1);
    assert!(p1.exists() && p2.exists() && p3.exists());

    // Real run with All deletes all 3 kmm-*.png, preserves unrelated file and subdir.
    let report = clean_managed_dir(&dir, CleanMode::All, false, &cancel).unwrap();
    assert_eq!(report.removed_files, 3);
    assert_eq!(report.removed_bytes, 600);
    assert_eq!(report.remaining_files, 0);
    assert!(!p1.exists() && !p2.exists() && !p3.exists());
    assert!(unrelated.exists());
    assert!(subdir.is_dir());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn auto_prune_best_effort_preserves_excluded_file_and_stops_on_cancel() {
    let dir = unique_temp_dir("prune");
    let old1 = allocate_managed_path(&dir, "mon-1").unwrap();
    fs::write(&old1, vec![0u8; 100]).unwrap();
    let old2 = allocate_managed_path(&dir, "mon-1").unwrap();
    fs::write(&old2, vec![0u8; 100]).unwrap();
    let newest = allocate_managed_path(&dir, "mon-1").unwrap();
    fs::write(&newest, vec![0u8; 100]).unwrap();

    // Cancelled auto-prune deletes nothing.
    let cancelled = CancelFlag::new();
    cancelled.cancel();
    let (removed, warnings) = auto_prune_best_effort(
        &dir,
        RetentionPolicy {
            max_age_secs: None,
            max_files: Some(1),
            max_bytes: None,
        },
        &newest,
        &cancelled,
    );
    assert_eq!(removed, 0);
    assert!(warnings.is_empty());
    assert!(old1.exists() && old2.exists() && newest.exists());

    let cancel = CancelFlag::new();
    let (removed, warnings) = auto_prune_best_effort(
        &dir,
        RetentionPolicy {
            max_age_secs: None,
            max_files: Some(1),
            max_bytes: None,
        },
        &newest,
        &cancel,
    );
    assert_eq!(removed, 2);
    assert!(warnings.is_empty());
    assert!(newest.exists());
    assert!(!old1.exists() && !old2.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn refuses_symlink_managed_dir_and_skips_symlink_files() {
    use std::os::unix::fs::symlink;

    let root = unique_temp_dir("symlink");
    let real_dir = root.join("real");
    let outside = root.join("outside.png");
    fs::create_dir_all(&real_dir).unwrap();
    fs::write(&outside, vec![7u8; 64]).unwrap();

    let link_file = real_dir.join("kmm-9999-link.png");
    symlink(&outside, &link_file).unwrap();

    let cancel = CancelFlag::new();
    let report = clean_managed_dir(&real_dir, CleanMode::All, false, &cancel).unwrap();
    assert_eq!(report.removed_files, 0);
    assert!(outside.exists());
    assert!(fs::symlink_metadata(&link_file).is_ok());

    let link_dir = root.join("link-dir");
    symlink(&real_dir, &link_dir).unwrap();
    assert!(clean_managed_dir(&link_dir, CleanMode::All, false, &cancel).is_err());
    assert!(allocate_managed_path(&link_dir, "mon-1").is_err());

    let _ = fs::remove_dir_all(&root);
}
