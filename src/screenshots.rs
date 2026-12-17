use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_MAX_AGE_SECS: u64 = 24 * 60 * 60;
pub(crate) const DEFAULT_MAX_FILES: usize = 50;
pub(crate) const DEFAULT_MAX_BYTES: u64 = 200 * 1024 * 1024;

pub(crate) const ENV_CONFIG_PATH: &str = "KMM_CONFIG_PATH";
pub(crate) const ENV_SCREENSHOT_DIR: &str = "KMM_SCREENSHOT_DIR";
pub(crate) const ENV_SCREENSHOT_MAX_AGE: &str = "KMM_SCREENSHOT_MAX_AGE";
pub(crate) const ENV_SCREENSHOT_MAX_FILES: &str = "KMM_SCREENSHOT_MAX_FILES";
pub(crate) const ENV_SCREENSHOT_MAX_SIZE: &str = "KMM_SCREENSHOT_MAX_SIZE";

const MANAGED_PREFIX: &str = "kmm-";
const MANAGED_SUFFIX: &str = ".png";

static FILENAME_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LimitSetting<T> {
    Off,
    Value(T),
}

impl<T> LimitSetting<T> {
    pub(crate) fn into_option(self) -> Option<T> {
        match self {
            Self::Off => None,
            Self::Value(v) => Some(v),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DirSetting {
    Default,
    Custom(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConfigSource {
    Default,
    Config,
    Env,
}

impl ConfigSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Config => "config",
            Self::Env => "env",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct RetentionPolicy {
    pub max_age_secs: Option<u64>,
    pub max_files: Option<usize>,
    pub max_bytes: Option<u64>,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            max_age_secs: Some(DEFAULT_MAX_AGE_SECS),
            max_files: Some(DEFAULT_MAX_FILES),
            max_bytes: Some(DEFAULT_MAX_BYTES),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EffectiveConfig {
    pub config_path: PathBuf,
    pub config_exists: bool,
    pub dir: PathBuf,
    pub dir_source: ConfigSource,
    pub policy: RetentionPolicy,
    pub max_age_source: ConfigSource,
    pub max_files_source: ConfigSource,
    pub max_bytes_source: ConfigSource,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ConfigUpdate {
    pub dir: Option<DirSetting>,
    pub max_age_secs: Option<LimitSetting<u64>>,
    pub max_files: Option<LimitSetting<usize>>,
    pub max_bytes: Option<LimitSetting<u64>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct DirUsage {
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CleanMode {
    All,
    Policy(RetentionPolicy),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CleanFileEntry {
    pub path: String,
    pub bytes: u64,
    pub age_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CleanReport {
    pub dir: String,
    pub dry_run: bool,
    pub removed_files: usize,
    pub removed_bytes: u64,
    pub remaining_files: usize,
    pub remaining_bytes: u64,
    pub files: Vec<CleanFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedFile {
    path: PathBuf,
    file_name: OsString,
    bytes: u64,
    modified: SystemTime,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct StoredConfig {
    #[serde(default)]
    screenshots: StoredScreenshotsConfig,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct StoredScreenshotsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dir: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_opt",
        skip_serializing_if = "Option::is_none"
    )]
    max_age_secs: Option<Option<u64>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_opt",
        skip_serializing_if = "Option::is_none"
    )]
    max_files: Option<Option<usize>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_opt",
        skip_serializing_if = "Option::is_none"
    )]
    max_bytes: Option<Option<u64>>,
}

fn deserialize_double_opt<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn is_off_token(raw: &str) -> bool {
    let s = raw.trim();
    s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("none")
}

/// Parses a human-friendly duration string like `30s`, `15m`, `24h`, `7d`.
/// Allows `0s` for filter commands such as `kmm clean --older-than 0s`.
pub(crate) fn parse_duration_secs(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Duration must not be empty (expected e.g. 30m, 24h, 7d)".into());
    }
    let split = s
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("Invalid duration '{raw}': missing unit (s, m, h, d)"))?;
    if split == 0 {
        return Err(format!(
            "Invalid duration '{raw}': expected number followed by s, m, h, or d"
        ));
    }
    let num: u64 = s[..split]
        .parse()
        .map_err(|_| format!("Invalid duration '{raw}': number out of range"))?;
    let unit = s[split..].trim().to_ascii_lowercase();
    let mult: u64 = match unit.as_str() {
        "s" | "sec" | "secs" => 1,
        "m" | "min" | "mins" => 60,
        "h" | "hr" | "hrs" => 3_600,
        "d" | "day" | "days" => 86_400,
        _ => {
            return Err(format!(
                "Invalid duration unit in '{raw}': expected s, m, h, or d"
            ));
        }
    };
    num.checked_mul(mult)
        .ok_or_else(|| format!("Duration '{raw}' overflows supported range"))
}

/// Parses `--max-age` / `KMM_SCREENSHOT_MAX_AGE`: `<dur>` (>= 1s) or `off`/`none`.
pub(crate) fn parse_max_age_setting(raw: &str) -> Result<LimitSetting<u64>, String> {
    if is_off_token(raw) {
        return Ok(LimitSetting::Off);
    }
    let secs = parse_duration_secs(raw)?;
    if secs == 0 {
        return Err(
            "Use 'off' to disable max_age, or specify a duration >= 1s (e.g. 30m, 24h)".into(),
        );
    }
    Ok(LimitSetting::Value(secs))
}

/// Parses `--max-files` / `KMM_SCREENSHOT_MAX_FILES`: positive integer or `off`/`none`.
pub(crate) fn parse_max_files_setting(raw: &str) -> Result<LimitSetting<usize>, String> {
    if is_off_token(raw) {
        return Ok(LimitSetting::Off);
    }
    let value: usize = raw
        .trim()
        .parse()
        .map_err(|_| format!("Invalid max_files '{raw}': expected positive integer or 'off'"))?;
    if value == 0 {
        return Err("Use 'off' to disable max_files, or specify a count >= 1".into());
    }
    Ok(LimitSetting::Value(value))
}

/// Parses a human-friendly byte size like `512B`, `50MB`, `200MiB`, `1GB`, or plain bytes.
pub(crate) fn parse_size_bytes(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Size must not be empty (expected e.g. 50MB, 200MiB, 1GB)".into());
    }
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if split == 0 {
        return Err(format!(
            "Invalid size '{raw}': expected integer bytes or unit (B, KB, KiB, MB, MiB, GB, GiB)"
        ));
    }
    let num: u64 = s[..split]
        .parse()
        .map_err(|_| format!("Invalid size '{raw}': number out of range"))?;
    let unit = s[split..].trim().to_ascii_lowercase();
    let mult: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "kib" => 1_024,
        "m" | "mb" => 1_000_000,
        "mib" => 1_024 * 1_024,
        "g" | "gb" => 1_000_000_000,
        "gib" => 1_024 * 1_024 * 1_024,
        _ => {
            return Err(format!(
                "Invalid size unit in '{raw}': expected B, KB, KiB, MB, MiB, GB, or GiB"
            ));
        }
    };
    num.checked_mul(mult)
        .ok_or_else(|| format!("Size '{raw}' overflows supported range"))
}

/// Parses `--max-size` / `KMM_SCREENSHOT_MAX_SIZE`: `<size>` (>= 1B) or `off`/`none`.
pub(crate) fn parse_max_size_setting(raw: &str) -> Result<LimitSetting<u64>, String> {
    if is_off_token(raw) {
        return Ok(LimitSetting::Off);
    }
    let bytes = parse_size_bytes(raw)?;
    if bytes == 0 {
        return Err(
            "Use 'off' to disable max_size, or specify a size >= 1B (e.g. 50MB, 200MiB)".into(),
        );
    }
    Ok(LimitSetting::Value(bytes))
}

/// Parses `--dir`: `default` or a non-empty path.
pub(crate) fn parse_dir_setting(raw: &str) -> Result<DirSetting, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Directory path must not be empty".into());
    }
    if trimmed.eq_ignore_ascii_case("default") {
        Ok(DirSetting::Default)
    } else {
        Ok(DirSetting::Custom(PathBuf::from(trimmed)))
    }
}

pub(crate) fn format_duration(secs: u64) -> String {
    if secs == 0 {
        "0s".into()
    } else if secs.is_multiple_of(86_400) {
        format!("{}d", secs / 86_400)
    } else if secs.is_multiple_of(3_600) {
        format!("{}h", secs / 3_600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1_024;
    const MIB: u64 = 1_024 * 1_024;
    const GIB: u64 = 1_024 * 1_024 * 1_024;

    if bytes < KIB {
        format!("{bytes}B")
    } else if bytes < MIB {
        if bytes.is_multiple_of(KIB) {
            format!("{}KiB", bytes / KIB)
        } else {
            format!("{:.1}KiB", bytes as f64 / KIB as f64)
        }
    } else if bytes < GIB {
        if bytes.is_multiple_of(MIB) {
            format!("{}MiB", bytes / MIB)
        } else {
            format!("{:.1}MiB", bytes as f64 / MIB as f64)
        }
    } else if bytes.is_multiple_of(GIB) {
        format!("{}GiB", bytes / GIB)
    } else {
        format!("{:.1}GiB", bytes as f64 / GIB as f64)
    }
}

pub(crate) fn default_managed_dir() -> PathBuf {
    std::env::temp_dir().join("kmm").join("screenshots")
}

fn resolve_config_path_with<F>(get_env: &F) -> Result<PathBuf, String>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(raw) = get_env(ENV_CONFIG_PATH) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(format!("{ENV_CONFIG_PATH} must not be empty"));
        }
        return Ok(PathBuf::from(trimmed));
    }

    #[cfg(windows)]
    {
        if let Some(local) = get_env("LOCALAPPDATA").filter(|s| !s.trim().is_empty()) {
            return Ok(PathBuf::from(local).join("kmm").join("config.json"));
        }
        if let Some(roaming) = get_env("APPDATA").filter(|s| !s.trim().is_empty()) {
            return Ok(PathBuf::from(roaming).join("kmm").join("config.json"));
        }
        if let Some(profile) = get_env("USERPROFILE").filter(|s| !s.trim().is_empty()) {
            return Ok(PathBuf::from(profile).join(".kmm").join("config.json"));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(xdg) = get_env("XDG_CONFIG_HOME").filter(|s| !s.trim().is_empty()) {
            return Ok(PathBuf::from(xdg).join("kmm").join("config.json"));
        }
        if let Some(home) = get_env("HOME").filter(|s| !s.trim().is_empty()) {
            return Ok(PathBuf::from(home)
                .join(".config")
                .join("kmm")
                .join("config.json"));
        }
    }

    Ok(std::env::temp_dir().join("kmm").join("config.json"))
}

fn read_stored_config(path: &Path) -> Result<(StoredConfig, bool), String> {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok((StoredConfig::default(), false));
        }
        Err(err) => {
            return Err(format!(
                "Cannot read config file '{}': {err}",
                path.display()
            ));
        }
    };
    let parsed: StoredConfig = serde_json::from_str(&raw)
        .map_err(|err| format!("Invalid config JSON in '{}': {err}", path.display()))?;
    validate_stored_config(&parsed, path)?;
    Ok((parsed, true))
}

fn validate_stored_config(cfg: &StoredConfig, path: &Path) -> Result<(), String> {
    if let Some(dir) = &cfg.screenshots.dir
        && dir.trim().is_empty()
    {
        return Err(format!(
            "Invalid config '{}': screenshots.dir must not be empty",
            path.display()
        ));
    }
    if cfg.screenshots.max_age_secs == Some(Some(0)) {
        return Err(format!(
            "Invalid config '{}': screenshots.max_age_secs must be >= 1 or null",
            path.display()
        ));
    }
    if cfg.screenshots.max_files == Some(Some(0)) {
        return Err(format!(
            "Invalid config '{}': screenshots.max_files must be >= 1 or null",
            path.display()
        ));
    }
    if cfg.screenshots.max_bytes == Some(Some(0)) {
        return Err(format!(
            "Invalid config '{}': screenshots.max_bytes must be >= 1 or null",
            path.display()
        ));
    }
    Ok(())
}

fn write_stored_config(path: &Path, cfg: &StoredConfig) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "Cannot create config directory '{}': {err}",
                parent.display()
            )
        })?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|err| format!("Cannot serialize config: {err}"))?;
    let mut payload = json;
    payload.push('\n');

    let tmp_name = format!(
        ".kmm-config-{}-{}.tmp",
        std::process::id(),
        FILENAME_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let tmp_path = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| PathBuf::from(&tmp_name));

    fs::write(&tmp_path, &payload).map_err(|err| {
        format!(
            "Cannot write temporary config '{}': {err}",
            tmp_path.display()
        )
    })?;

    if fs::rename(&tmp_path, path).is_err() {
        // On Windows, rename fails when the destination file already exists.
        let write_res = fs::write(path, &payload);
        let _ = fs::remove_file(&tmp_path);
        write_res.map_err(|err| format!("Cannot write config file '{}': {err}", path.display()))?;
    }
    Ok(())
}

fn load_effective_config_with<F>(get_env: &F) -> Result<EffectiveConfig, String>
where
    F: Fn(&str) -> Option<String>,
{
    let config_path = resolve_config_path_with(get_env)?;
    let (stored, config_exists) = read_stored_config(&config_path)?;
    let s = &stored.screenshots;

    let (mut dir, mut dir_source) = match &s.dir {
        Some(custom) => (PathBuf::from(custom.trim()), ConfigSource::Config),
        None => (default_managed_dir(), ConfigSource::Default),
    };
    if let Some(env_dir) = get_env(ENV_SCREENSHOT_DIR) {
        let trimmed = env_dir.trim();
        if trimmed.is_empty() {
            return Err(format!("{ENV_SCREENSHOT_DIR} must not be empty"));
        }
        dir = PathBuf::from(trimmed);
        dir_source = ConfigSource::Env;
    }

    let (mut max_age_secs, mut max_age_source) = match s.max_age_secs {
        Some(val) => (val, ConfigSource::Config),
        None => (Some(DEFAULT_MAX_AGE_SECS), ConfigSource::Default),
    };
    if let Some(raw) = get_env(ENV_SCREENSHOT_MAX_AGE) {
        let parsed = parse_max_age_setting(&raw)
            .map_err(|e| format!("Invalid {ENV_SCREENSHOT_MAX_AGE}: {e}"))?;
        max_age_secs = parsed.into_option();
        max_age_source = ConfigSource::Env;
    }

    let (mut max_files, mut max_files_source) = match s.max_files {
        Some(val) => (val, ConfigSource::Config),
        None => (Some(DEFAULT_MAX_FILES), ConfigSource::Default),
    };
    if let Some(raw) = get_env(ENV_SCREENSHOT_MAX_FILES) {
        let parsed = parse_max_files_setting(&raw)
            .map_err(|e| format!("Invalid {ENV_SCREENSHOT_MAX_FILES}: {e}"))?;
        max_files = parsed.into_option();
        max_files_source = ConfigSource::Env;
    }

    let (mut max_bytes, mut max_bytes_source) = match s.max_bytes {
        Some(val) => (val, ConfigSource::Config),
        None => (Some(DEFAULT_MAX_BYTES), ConfigSource::Default),
    };
    if let Some(raw) = get_env(ENV_SCREENSHOT_MAX_SIZE) {
        let parsed = parse_max_size_setting(&raw)
            .map_err(|e| format!("Invalid {ENV_SCREENSHOT_MAX_SIZE}: {e}"))?;
        max_bytes = parsed.into_option();
        max_bytes_source = ConfigSource::Env;
    }

    Ok(EffectiveConfig {
        config_path,
        config_exists,
        dir,
        dir_source,
        policy: RetentionPolicy {
            max_age_secs,
            max_files,
            max_bytes,
        },
        max_age_source,
        max_files_source,
        max_bytes_source,
    })
}

pub(crate) fn load_effective_config() -> Result<EffectiveConfig, String> {
    let get_env = |key: &str| std::env::var(key).ok();
    load_effective_config_with(&get_env)
}

fn update_config_with<F>(update: &ConfigUpdate, get_env: &F) -> Result<EffectiveConfig, String>
where
    F: Fn(&str) -> Option<String>,
{
    let config_path = resolve_config_path_with(get_env)?;
    let (mut stored, _) = read_stored_config(&config_path)?;

    if let Some(dir) = &update.dir {
        stored.screenshots.dir = match dir {
            DirSetting::Default => None,
            DirSetting::Custom(p) => Some(p.display().to_string()),
        };
    }
    if let Some(max_age) = update.max_age_secs {
        stored.screenshots.max_age_secs = Some(max_age.into_option());
    }
    if let Some(max_files) = update.max_files {
        stored.screenshots.max_files = Some(max_files.into_option());
    }
    if let Some(max_bytes) = update.max_bytes {
        stored.screenshots.max_bytes = Some(max_bytes.into_option());
    }

    write_stored_config(&config_path, &stored)?;
    load_effective_config_with(get_env)
}

pub(crate) fn update_config(update: &ConfigUpdate) -> Result<EffectiveConfig, String> {
    let get_env = |key: &str| std::env::var(key).ok();
    update_config_with(update, &get_env)
}

fn reset_config_with<F>(get_env: &F) -> Result<EffectiveConfig, String>
where
    F: Fn(&str) -> Option<String>,
{
    let config_path = resolve_config_path_with(get_env)?;
    match fs::remove_file(&config_path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "Cannot remove config file '{}': {err}",
                config_path.display()
            ));
        }
    }
    load_effective_config_with(get_env)
}

pub(crate) fn reset_config() -> Result<EffectiveConfig, String> {
    let get_env = |key: &str| std::env::var(key).ok();
    reset_config_with(&get_env)
}

/// Checks that a filename belongs to KMM's managed screenshot naming convention (`kmm-*.png`).
pub(crate) fn is_managed_filename(name: &str) -> bool {
    name.starts_with(MANAGED_PREFIX)
        && name.ends_with(MANAGED_SUFFIX)
        && name.len() > MANAGED_PREFIX.len() + MANAGED_SUFFIX.len()
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if slug.is_empty() {
        slug.push_str("shot");
    }
    slug
}

/// Creates the managed screenshot directory if needed and returns a collision-free `kmm-*.png` path.
pub(crate) fn allocate_managed_path(dir: &Path, target_slug: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|err| {
        format!(
            "Cannot create managed screenshot directory '{}': {err}",
            dir.display()
        )
    })?;
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    let slug = sanitize_slug(target_slug);
    let pid = std::process::id();
    let seq = FILENAME_SEQ.fetch_add(1, Ordering::Relaxed);
    let filename = format!("{MANAGED_PREFIX}{unix_ms}-{slug}-{pid}-{seq}{MANAGED_SUFFIX}");
    Ok(dir.join(filename))
}

fn scan_managed_files(dir: &Path) -> Result<Vec<ManagedFile>, String> {
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(format!(
                "Cannot read managed screenshot directory '{}': {err}",
                dir.display()
            ));
        }
    };

    let mut files = Vec::new();
    for entry_res in read_dir {
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(format!(
                    "Cannot read entry in managed screenshot directory '{}': {err}",
                    dir.display()
                ));
            }
        };
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if !is_managed_filename(name_str) {
            continue;
        }
        let path = entry.path();
        // Use symlink_metadata so we never follow symlinks outside the managed dir.
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(_) => continue,
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        files.push(ManagedFile {
            path,
            file_name,
            bytes: meta.len(),
            modified,
        });
    }

    // Oldest first, with deterministic filename tie-breaker.
    files.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    Ok(files)
}

pub(crate) fn managed_dir_usage(dir: &Path) -> Result<DirUsage, String> {
    let files = scan_managed_files(dir)?;
    Ok(DirUsage {
        files: files.len(),
        bytes: files.iter().map(|f| f.bytes).sum(),
    })
}

fn select_candidates(
    files: &[ManagedFile],
    mode: CleanMode,
    now: SystemTime,
    exclude_file_name: Option<&std::ffi::OsStr>,
) -> Vec<bool> {
    let mut marked = vec![false; files.len()];
    let is_excluded = |f: &ManagedFile| exclude_file_name.is_some_and(|ex| f.file_name == ex);

    match mode {
        CleanMode::All => {
            for (idx, file) in files.iter().enumerate() {
                if !is_excluded(file) {
                    marked[idx] = true;
                }
            }
        }
        CleanMode::Policy(policy) => {
            // Pass 1: age limit (strictly older than max_age_secs).
            if let Some(max_age_secs) = policy.max_age_secs {
                let max_age = Duration::from_secs(max_age_secs);
                for (idx, file) in files.iter().enumerate() {
                    if !is_excluded(file)
                        && now.duration_since(file.modified).unwrap_or(Duration::ZERO) > max_age
                    {
                        marked[idx] = true;
                    }
                }
            }

            // Pass 2: file count limit (oldest non-excluded remaining files removed first).
            if let Some(max_files) = policy.max_files {
                let mut remaining_count = marked.iter().filter(|m| !**m).count();
                for (idx, file) in files.iter().enumerate() {
                    if remaining_count <= max_files {
                        break;
                    }
                    if !marked[idx] && !is_excluded(file) {
                        marked[idx] = true;
                        remaining_count -= 1;
                    }
                }
            }

            // Pass 3: total size limit (oldest non-excluded remaining files removed first).
            if let Some(max_bytes) = policy.max_bytes {
                let mut remaining_bytes: u64 = files
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| !marked[*idx])
                    .map(|(_, f)| f.bytes)
                    .sum();
                for (idx, file) in files.iter().enumerate() {
                    if remaining_bytes <= max_bytes {
                        break;
                    }
                    if !marked[idx] && !is_excluded(file) {
                        marked[idx] = true;
                        remaining_bytes = remaining_bytes.saturating_sub(file.bytes);
                    }
                }
            }
        }
    }

    marked
}

/// Runs explicit cleanup (`kmm clean`). Fails if any candidate cannot be deleted (ignoring `NotFound`).
pub(crate) fn clean_managed_dir(
    dir: &Path,
    mode: CleanMode,
    dry_run: bool,
) -> Result<CleanReport, String> {
    clean_managed_dir_at(dir, mode, dry_run, SystemTime::now(), None)
}

fn clean_managed_dir_at(
    dir: &Path,
    mode: CleanMode,
    dry_run: bool,
    now: SystemTime,
    exclude: Option<&Path>,
) -> Result<CleanReport, String> {
    let files = scan_managed_files(dir)?;
    let exclude_name = exclude.and_then(|p| p.file_name());
    let marked = select_candidates(&files, mode, now, exclude_name);

    let mut removed = Vec::new();
    let mut removed_bytes = 0u64;
    let mut remaining_files = 0usize;
    let mut remaining_bytes = 0u64;
    let mut errors = Vec::new();

    for (file, should_remove) in files.into_iter().zip(marked) {
        if !should_remove {
            remaining_files += 1;
            remaining_bytes += file.bytes;
            continue;
        }
        let age_secs = now
            .duration_since(file.modified)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        if dry_run {
            removed_bytes += file.bytes;
            removed.push(CleanFileEntry {
                path: file.path.display().to_string(),
                bytes: file.bytes,
                age_secs,
            });
            continue;
        }
        match fs::remove_file(&file.path) {
            Ok(()) => {
                removed_bytes += file.bytes;
                removed.push(CleanFileEntry {
                    path: file.path.display().to_string(),
                    bytes: file.bytes,
                    age_secs,
                });
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                // Concurrent cleanup already removed this file.
            }
            Err(err) => {
                remaining_files += 1;
                remaining_bytes += file.bytes;
                errors.push(format!("'{}': {err}", file.path.display()));
            }
        }
    }

    if !errors.is_empty() {
        return Err(format!(
            "Failed to delete {} screenshot(s): {}",
            errors.len(),
            errors.join("; ")
        ));
    }

    Ok(CleanReport {
        dir: dir.display().to_string(),
        dry_run,
        removed_files: removed.len(),
        removed_bytes,
        remaining_files,
        remaining_bytes,
        files: removed,
    })
}

/// Opportunistic best-effort auto-prune run after saving a managed screenshot.
/// Never deletes `exclude` (the newly captured file) and never fails the capture itself;
/// returns `(removed_files, warnings)`.
pub(crate) fn auto_prune_best_effort(
    dir: &Path,
    policy: RetentionPolicy,
    exclude: &Path,
) -> (usize, Vec<String>) {
    if policy.max_age_secs.is_none() && policy.max_files.is_none() && policy.max_bytes.is_none() {
        return (0, Vec::new());
    }
    let files = match scan_managed_files(dir) {
        Ok(files) => files,
        Err(err) => return (0, vec![format!("auto-prune skipped: {err}")]),
    };
    let now = SystemTime::now();
    let exclude_name = exclude.file_name();
    let marked = select_candidates(&files, CleanMode::Policy(policy), now, exclude_name);

    let mut removed_count = 0usize;
    let mut warnings = Vec::new();
    for (file, should_remove) in files.into_iter().zip(marked) {
        if !should_remove {
            continue;
        }
        match fs::remove_file(&file.path) {
            Ok(()) => removed_count += 1,
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => warnings.push(format!(
                "auto-prune could not remove '{}': {err}",
                file.path.display()
            )),
        }
    }
    (removed_count, warnings)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kmm-test-{label}-{}-{}",
            std::process::id(),
            FILENAME_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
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
    fn formats_durations_and_bytes_compactly() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(900), "15m");
        assert_eq!(format_duration(86_400), "1d");
        assert_eq!(format_duration(3_600), "1h");
        assert_eq!(format_duration(90), "90s");

        assert_eq!(format_bytes(512), "512B");
        assert_eq!(format_bytes(2_048), "2KiB");
        assert_eq!(format_bytes(200 * 1024 * 1024), "200MiB");
        assert_eq!(format_bytes(1_536 * 1024), "1.5MiB");
    }

    #[test]
    fn managed_filename_guard_matches_only_kmm_pngs() {
        assert!(is_managed_filename("kmm-1700000000-app-1a04f2-123-0.png"));
        assert!(!is_managed_filename("kmm-.png"));
        assert!(!is_managed_filename("window.png"));
        assert!(!is_managed_filename("kmm-123.jpg"));
        assert!(!is_managed_filename("other-kmm-123.png"));
    }

    #[test]
    fn config_precedence_and_null_vs_unset_persistence() {
        let root = unique_temp_dir("cfg");
        let cfg_path = root.join("config.json");
        let custom_dir = root.join("custom-shots");

        let mut env_map = HashMap::new();
        env_map.insert(ENV_CONFIG_PATH.to_string(), cfg_path.display().to_string());
        let get_env = |k: &str| env_map.get(k).cloned();

        // 1. Built-in defaults when config file does not exist.
        let eff = load_effective_config_with(&get_env).unwrap();
        assert!(!eff.config_exists);
        assert_eq!(eff.dir_source, ConfigSource::Default);
        assert_eq!(eff.policy.max_age_secs, Some(DEFAULT_MAX_AGE_SECS));
        assert_eq!(eff.policy.max_files, Some(DEFAULT_MAX_FILES));
        assert_eq!(eff.policy.max_bytes, Some(DEFAULT_MAX_BYTES));

        // 2. Partial update persists only modified fields; unset fields remain Default.
        let eff = update_config_with(
            &ConfigUpdate {
                dir: Some(DirSetting::Custom(custom_dir.clone())),
                max_age_secs: Some(LimitSetting::Off),
                max_files: Some(LimitSetting::Value(15)),
                max_bytes: None,
            },
            &get_env,
        )
        .unwrap();
        assert!(eff.config_exists);
        assert_eq!(eff.dir, custom_dir);
        assert_eq!(eff.dir_source, ConfigSource::Config);
        assert_eq!(eff.policy.max_age_secs, None);
        assert_eq!(eff.max_age_source, ConfigSource::Config);
        assert_eq!(eff.policy.max_files, Some(15));
        assert_eq!(eff.max_files_source, ConfigSource::Config);
        assert_eq!(eff.policy.max_bytes, Some(DEFAULT_MAX_BYTES));
        assert_eq!(eff.max_bytes_source, ConfigSource::Default);

        // 3. Environment overrides config values cleanly.
        env_map.insert(ENV_SCREENSHOT_MAX_AGE.to_string(), "30m".to_string());
        env_map.insert(ENV_SCREENSHOT_MAX_SIZE.to_string(), "10MiB".to_string());
        let get_env_override = |k: &str| env_map.get(k).cloned();
        let eff = load_effective_config_with(&get_env_override).unwrap();
        assert_eq!(eff.policy.max_age_secs, Some(1_800));
        assert_eq!(eff.max_age_source, ConfigSource::Env);
        assert_eq!(eff.policy.max_bytes, Some(10 * 1024 * 1024));
        assert_eq!(eff.max_bytes_source, ConfigSource::Env);
        assert_eq!(eff.policy.max_files, Some(15));
        assert_eq!(eff.max_files_source, ConfigSource::Config);

        // 4. Reset removes config file and restores defaults (non-env fields).
        let mut clean_env = HashMap::new();
        clean_env.insert(ENV_CONFIG_PATH.to_string(), cfg_path.display().to_string());
        let get_clean_env = |k: &str| clean_env.get(k).cloned();
        let eff = reset_config_with(&get_clean_env).unwrap();
        assert!(!eff.config_exists);
        assert_eq!(eff.policy, RetentionPolicy::default());
        assert_eq!(eff.max_age_source, ConfigSource::Default);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn retention_selection_combines_age_count_size_and_protects_excluded_file() {
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let mk = |name: &str, age_secs: u64, bytes: u64| ManagedFile {
            path: PathBuf::from(name),
            file_name: OsString::from(name),
            bytes,
            modified: now - Duration::from_secs(age_secs),
        };

        // Sorted oldest -> newest.
        let files = vec![
            mk("kmm-1.png", 5_000, 100), // older than 3600s -> removed by age
            mk("kmm-2.png", 1_000, 400), // removed by count/size
            mk("kmm-3.png", 500, 400),   // removed by size
            mk("kmm-4.png", 100, 400),   // kept
            mk("kmm-5.png", 10, 900),    // excluded (newly captured, exceeds max_bytes alone)
        ];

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
        // kmm-1 removed by age; kmm-2 removed by count (4->3); remaining bytes = 400+400+900 = 1700 > 800,
        // so kmm-3 (1300) and kmm-4 (900) are removed, while excluded kmm-5 is never deleted!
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
    fn clean_managed_dir_ignores_unrelated_files_and_supports_dry_run() {
        let dir = unique_temp_dir("clean");
        let p1 = dir.join("kmm-1000-app-1-1-0.png");
        let p2 = dir.join("kmm-2000-app-1-1-1.png");
        let p3 = dir.join("kmm-3000-app-1-1-2.png");
        let unrelated = dir.join("user-important.png");
        let subdir = dir.join("kmm-fake.png");

        fs::write(&p1, vec![1u8; 100]).unwrap();
        fs::write(&p2, vec![2u8; 200]).unwrap();
        fs::write(&p3, vec![3u8; 300]).unwrap();
        fs::write(&unrelated, vec![9u8; 500]).unwrap();
        fs::create_dir(&subdir).unwrap();

        // Dry run keeps 1 newest managed file -> would delete 2 files.
        let dry = clean_managed_dir(
            &dir,
            CleanMode::Policy(RetentionPolicy {
                max_age_secs: None,
                max_files: Some(1),
                max_bytes: None,
            }),
            true,
        )
        .unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.removed_files, 2);
        assert_eq!(dry.remaining_files, 1);
        assert!(p1.exists() && p2.exists() && p3.exists());

        // Real run with All deletes all 3 kmm-*.png, preserves unrelated file and subdir.
        let report = clean_managed_dir(&dir, CleanMode::All, false).unwrap();
        assert_eq!(report.removed_files, 3);
        assert_eq!(report.removed_bytes, 600);
        assert_eq!(report.remaining_files, 0);
        assert!(!p1.exists() && !p2.exists() && !p3.exists());
        assert!(unrelated.exists());
        assert!(subdir.is_dir());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_prune_best_effort_preserves_excluded_file() {
        let dir = unique_temp_dir("prune");
        let old1 = allocate_managed_path(&dir, "mon-1").unwrap();
        fs::write(&old1, vec![0u8; 100]).unwrap();
        let old2 = allocate_managed_path(&dir, "mon-1").unwrap();
        fs::write(&old2, vec![0u8; 100]).unwrap();
        let newest = allocate_managed_path(&dir, "mon-1").unwrap();
        fs::write(&newest, vec![0u8; 100]).unwrap();

        let (removed, warnings) = auto_prune_best_effort(
            &dir,
            RetentionPolicy {
                max_age_secs: None,
                max_files: Some(1),
                max_bytes: None,
            },
            &newest,
        );
        assert_eq!(removed, 2);
        assert!(warnings.is_empty());
        assert!(newest.exists());
        assert!(!old1.exists() && !old2.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
