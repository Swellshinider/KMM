use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::cancel::CancelFlag;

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

impl EffectiveConfig {
    pub(crate) fn has_env_override(&self) -> bool {
        self.dir_source == ConfigSource::Env
            || self.max_age_source == ConfigSource::Env
            || self.max_files_source == ConfigSource::Env
            || self.max_bytes_source == ConfigSource::Env
    }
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

#[derive(Debug, Clone, Default)]
struct ParsedEnvOverrides {
    dir: Option<PathBuf>,
    max_age_secs: Option<Option<u64>>,
    max_files: Option<Option<usize>>,
    max_bytes: Option<Option<u64>>,
}

fn deserialize_double_opt<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn read_process_env(key: &str) -> Result<Option<String>, String> {
    match std::env::var_os(key) {
        None => Ok(None),
        Some(val) => val
            .into_string()
            .map(Some)
            .map_err(|_| format!("Environment variable {key} is not valid UTF-8")),
    }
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
    const KB: u64 = 1_000;
    const MB: u64 = 1_000_000;
    const GB: u64 = 1_000_000_000;

    if bytes == 0 {
        return "0B".into();
    }
    if bytes.is_multiple_of(GIB) {
        return format!("{}GiB", bytes / GIB);
    }
    if bytes.is_multiple_of(GB) {
        return format!("{}GB", bytes / GB);
    }
    if bytes.is_multiple_of(MIB) {
        return format!("{}MiB", bytes / MIB);
    }
    if bytes.is_multiple_of(MB) {
        return format!("{}MB", bytes / MB);
    }
    if bytes < MIB {
        if bytes.is_multiple_of(KIB) {
            return format!("{}KiB", bytes / KIB);
        }
        if bytes.is_multiple_of(KB) {
            return format!("{}KB", bytes / KB);
        }
    }

    if bytes < KIB {
        format!("{bytes}B")
    } else if bytes < MIB {
        format!("{:.1}KiB", bytes as f64 / KIB as f64)
    } else if bytes < GIB {
        format!("{:.1}MiB", bytes as f64 / MIB as f64)
    } else {
        format!("{:.1}GiB", bytes as f64 / GIB as f64)
    }
}

fn non_empty_env<F>(get_env: &F, key: &str) -> Result<Option<String>, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    Ok(get_env(key)?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

fn default_managed_dir_with<F>(get_env: &F) -> Result<PathBuf, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    #[cfg(target_os = "linux")]
    {
        if let Some(runtime) = non_empty_env(get_env, "XDG_RUNTIME_DIR")? {
            return Ok(PathBuf::from(runtime).join("kmm").join("screenshots"));
        }
        if let Some(cache) = non_empty_env(get_env, "XDG_CACHE_HOME")? {
            return Ok(PathBuf::from(cache).join("kmm").join("screenshots"));
        }
        if let Some(home) = non_empty_env(get_env, "HOME")? {
            return Ok(PathBuf::from(home)
                .join(".cache")
                .join("kmm")
                .join("screenshots"));
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = get_env;

    Ok(std::env::temp_dir().join("kmm").join("screenshots"))
}

fn resolve_config_path_with<F>(get_env: &F) -> Result<PathBuf, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    if let Some(raw) = get_env(ENV_CONFIG_PATH)? {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(format!("{ENV_CONFIG_PATH} must not be empty"));
        }
        return Ok(PathBuf::from(trimmed));
    }

    #[cfg(windows)]
    {
        if let Some(local) = non_empty_env(get_env, "LOCALAPPDATA")? {
            return Ok(PathBuf::from(local).join("kmm").join("config.json"));
        }
        if let Some(roaming) = non_empty_env(get_env, "APPDATA")? {
            return Ok(PathBuf::from(roaming).join("kmm").join("config.json"));
        }
        if let Some(profile) = non_empty_env(get_env, "USERPROFILE")? {
            return Ok(PathBuf::from(profile).join(".kmm").join("config.json"));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(xdg) = non_empty_env(get_env, "XDG_CONFIG_HOME")? {
            return Ok(PathBuf::from(xdg).join("kmm").join("config.json"));
        }
        if let Some(home) = non_empty_env(get_env, "HOME")? {
            return Ok(PathBuf::from(home)
                .join(".config")
                .join("kmm")
                .join("config.json"));
        }
    }

    Ok(std::env::temp_dir().join("kmm").join("config.json"))
}

fn parse_env_overrides<F>(get_env: &F) -> Result<ParsedEnvOverrides, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    let mut out = ParsedEnvOverrides::default();

    if let Some(env_dir) = get_env(ENV_SCREENSHOT_DIR)? {
        let trimmed = env_dir.trim();
        if trimmed.is_empty() {
            return Err(format!("{ENV_SCREENSHOT_DIR} must not be empty"));
        }
        out.dir = Some(PathBuf::from(trimmed));
    }
    if let Some(raw) = get_env(ENV_SCREENSHOT_MAX_AGE)? {
        let parsed = parse_max_age_setting(&raw)
            .map_err(|e| format!("Invalid {ENV_SCREENSHOT_MAX_AGE}: {e}"))?;
        out.max_age_secs = Some(parsed.into_option());
    }
    if let Some(raw) = get_env(ENV_SCREENSHOT_MAX_FILES)? {
        let parsed = parse_max_files_setting(&raw)
            .map_err(|e| format!("Invalid {ENV_SCREENSHOT_MAX_FILES}: {e}"))?;
        out.max_files = Some(parsed.into_option());
    }
    if let Some(raw) = get_env(ENV_SCREENSHOT_MAX_SIZE)? {
        let parsed = parse_max_size_setting(&raw)
            .map_err(|e| format!("Invalid {ENV_SCREENSHOT_MAX_SIZE}: {e}"))?;
        out.max_bytes = Some(parsed.into_option());
    }

    Ok(out)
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
    if let Some(dir) = &cfg.screenshots.dir {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err(format!(
                "Invalid config '{}': screenshots.dir must not be empty",
                path.display()
            ));
        }
        if !Path::new(trimmed).is_absolute() {
            return Err(format!(
                "Invalid config '{}': screenshots.dir must be an absolute path",
                path.display()
            ));
        }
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
    let mut payload = serde_json::to_string_pretty(cfg)
        .map_err(|err| format!("Cannot serialize config: {err}"))?;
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

    if let Err(err) = fs::write(&tmp_path, &payload) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Cannot write temporary config '{}': {err}",
            tmp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Cannot replace config file '{}': {err}",
            path.display()
        ));
    }
    Ok(())
}

fn build_effective_config(
    config_path: PathBuf,
    config_exists: bool,
    stored: &StoredConfig,
    default_dir: PathBuf,
    env: ParsedEnvOverrides,
) -> EffectiveConfig {
    let s = &stored.screenshots;

    let (mut dir, mut dir_source) = match &s.dir {
        Some(custom) => (PathBuf::from(custom.trim()), ConfigSource::Config),
        None => (default_dir, ConfigSource::Default),
    };
    if let Some(env_dir) = env.dir {
        dir = env_dir;
        dir_source = ConfigSource::Env;
    }

    let (mut max_age_secs, mut max_age_source) = match s.max_age_secs {
        Some(val) => (val, ConfigSource::Config),
        None => (Some(DEFAULT_MAX_AGE_SECS), ConfigSource::Default),
    };
    if let Some(env_age) = env.max_age_secs {
        max_age_secs = env_age;
        max_age_source = ConfigSource::Env;
    }

    let (mut max_files, mut max_files_source) = match s.max_files {
        Some(val) => (val, ConfigSource::Config),
        None => (Some(DEFAULT_MAX_FILES), ConfigSource::Default),
    };
    if let Some(env_files) = env.max_files {
        max_files = env_files;
        max_files_source = ConfigSource::Env;
    }

    let (mut max_bytes, mut max_bytes_source) = match s.max_bytes {
        Some(val) => (val, ConfigSource::Config),
        None => (Some(DEFAULT_MAX_BYTES), ConfigSource::Default),
    };
    if let Some(env_bytes) = env.max_bytes {
        max_bytes = env_bytes;
        max_bytes_source = ConfigSource::Env;
    }

    EffectiveConfig {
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
    }
}

fn load_effective_config_with<F>(get_env: &F) -> Result<EffectiveConfig, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    let config_path = resolve_config_path_with(get_env)?;
    let default_dir = default_managed_dir_with(get_env)?;
    let env = parse_env_overrides(get_env)?;
    let (stored, config_exists) = read_stored_config(&config_path)?;
    Ok(build_effective_config(
        config_path,
        config_exists,
        &stored,
        default_dir,
        env,
    ))
}

pub(crate) fn load_effective_config() -> Result<EffectiveConfig, String> {
    load_effective_config_with(&read_process_env)
}

fn absolutize_dir(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        let cwd = std::env::current_dir()
            .map_err(|err| format!("Cannot resolve current directory for '--dir': {err}"))?;
        Ok(cwd.join(path))
    }
}

fn update_config_with<F>(update: &ConfigUpdate, get_env: &F) -> Result<EffectiveConfig, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    let config_path = resolve_config_path_with(get_env)?;
    let default_dir = default_managed_dir_with(get_env)?;
    // Validate environment overrides upfront before mutating config.json.
    let env = parse_env_overrides(get_env)?;
    let (mut stored, _) = read_stored_config(&config_path)?;

    if let Some(dir) = &update.dir {
        stored.screenshots.dir = match dir {
            DirSetting::Default => None,
            DirSetting::Custom(p) => Some(absolutize_dir(p)?.display().to_string()),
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
    Ok(build_effective_config(
        config_path,
        true,
        &stored,
        default_dir,
        env,
    ))
}

pub(crate) fn update_config(update: &ConfigUpdate) -> Result<EffectiveConfig, String> {
    update_config_with(update, &read_process_env)
}

fn reset_config_with<F>(get_env: &F) -> Result<EffectiveConfig, String>
where
    F: Fn(&str) -> Result<Option<String>, String>,
{
    let config_path = resolve_config_path_with(get_env)?;
    let default_dir = default_managed_dir_with(get_env)?;
    // Validate environment overrides upfront before removing config.json.
    let env = parse_env_overrides(get_env)?;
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
    Ok(build_effective_config(
        config_path,
        false,
        &StoredConfig::default(),
        default_dir,
        env,
    ))
}

pub(crate) fn reset_config() -> Result<EffectiveConfig, String> {
    reset_config_with(&read_process_env)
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

fn ensure_dir_not_symlink(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Managed screenshot directory '{}' must not be a symlink",
                    dir.display()
                ));
            }
            if !meta.file_type().is_dir() {
                return Err(format!(
                    "Managed screenshot path '{}' is not a directory",
                    dir.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Cannot inspect managed screenshot directory '{}': {err}",
            dir.display()
        )),
    }
}

/// Creates the managed screenshot directory if needed and returns a collision-free `kmm-*.png` path.
pub(crate) fn allocate_managed_path(dir: &Path, target_slug: &str) -> Result<PathBuf, String> {
    ensure_dir_not_symlink(dir)?;
    fs::create_dir_all(dir).map_err(|err| {
        format!(
            "Cannot create managed screenshot directory '{}': {err}",
            dir.display()
        )
    })?;
    ensure_dir_not_symlink(dir)?;
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    let slug = sanitize_slug(target_slug);
    let pid = std::process::id();
    let seq = FILENAME_SEQ.fetch_add(1, Ordering::Relaxed);
    let filename = format!("{MANAGED_PREFIX}{unix_ms}-{slug}-{pid}-{seq:06}{MANAGED_SUFFIX}");
    Ok(dir.join(filename))
}

fn scan_managed_files(dir: &Path, cancel: &CancelFlag) -> Result<Vec<ManagedFile>, String> {
    if cancel.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    ensure_dir_not_symlink(dir)?;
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
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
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
            Err(err) => {
                return Err(format!(
                    "Cannot inspect managed screenshot '{}': {err}",
                    path.display()
                ));
            }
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

pub(crate) fn managed_dir_usage(dir: &Path, cancel: &CancelFlag) -> Result<DirUsage, String> {
    let files = scan_managed_files(dir, cancel)?;
    let bytes = files
        .iter()
        .fold(0u64, |acc, f| acc.saturating_add(f.bytes));
    Ok(DirUsage {
        files: files.len(),
        bytes,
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
                    .fold(0u64, |acc, (_, f)| acc.saturating_add(f.bytes));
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

/// Runs explicit cleanup (`kmm clean`). Respects `cancel` and fails if any candidate cannot be deleted (ignoring `NotFound`).
pub(crate) fn clean_managed_dir(
    dir: &Path,
    mode: CleanMode,
    dry_run: bool,
    cancel: &CancelFlag,
) -> Result<CleanReport, String> {
    clean_managed_dir_at(dir, mode, dry_run, SystemTime::now(), None, cancel)
}

fn clean_managed_dir_at(
    dir: &Path,
    mode: CleanMode,
    dry_run: bool,
    now: SystemTime,
    exclude: Option<&Path>,
    cancel: &CancelFlag,
) -> Result<CleanReport, String> {
    let files = scan_managed_files(dir, cancel)?;
    let exclude_name = exclude.and_then(|p| p.file_name());
    let marked = select_candidates(&files, mode, now, exclude_name);

    let mut removed = Vec::new();
    let mut removed_bytes = 0u64;
    let mut remaining_files = 0usize;
    let mut remaining_bytes = 0u64;
    let mut errors = Vec::new();

    for (file, should_remove) in files.into_iter().zip(marked) {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        if !should_remove {
            remaining_files += 1;
            remaining_bytes = remaining_bytes.saturating_add(file.bytes);
            continue;
        }
        let age_secs = now
            .duration_since(file.modified)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        if dry_run {
            removed_bytes = removed_bytes.saturating_add(file.bytes);
            removed.push(CleanFileEntry {
                path: file.path.display().to_string(),
                bytes: file.bytes,
                age_secs,
            });
            continue;
        }
        match fs::remove_file(&file.path) {
            Ok(()) => {
                removed_bytes = removed_bytes.saturating_add(file.bytes);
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
                errors.push(format!("'{}': {err}", file.path.display()));
            }
        }
    }

    if !errors.is_empty() {
        let prefix = if removed.is_empty() {
            format!("Failed to delete {} screenshot(s)", errors.len())
        } else {
            format!(
                "Deleted {} screenshot(s), but failed to delete {}",
                removed.len(),
                errors.len()
            )
        };
        return Err(format!("{prefix}: {}", errors.join("; ")));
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
/// Never deletes `exclude` (the newly captured file), stops immediately on `cancel`,
/// and never fails the capture itself; returns `(removed_files, warnings)`.
pub(crate) fn auto_prune_best_effort(
    dir: &Path,
    policy: RetentionPolicy,
    exclude: &Path,
    cancel: &CancelFlag,
) -> (usize, Vec<String>) {
    if cancel.is_cancelled()
        || (policy.max_age_secs.is_none()
            && policy.max_files.is_none()
            && policy.max_bytes.is_none())
    {
        return (0, Vec::new());
    }
    let files = match scan_managed_files(dir, cancel) {
        Ok(files) => files,
        Err(_) if cancel.is_cancelled() => return (0, Vec::new()),
        Err(err) => return (0, vec![format!("auto-prune skipped: {err}")]),
    };
    let now = SystemTime::now();
    let exclude_name = exclude.file_name();
    let marked = select_candidates(&files, CleanMode::Policy(policy), now, exclude_name);

    let mut removed_count = 0usize;
    let mut warnings = Vec::new();
    for (file, should_remove) in files.into_iter().zip(marked) {
        if cancel.is_cancelled() {
            break;
        }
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

    fn map_env(
        map: &HashMap<String, String>,
    ) -> impl Fn(&str) -> Result<Option<String>, String> + '_ {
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
}
