use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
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

pub(crate) mod managed;
pub(crate) use managed::{
    CleanMode, CleanReport, DirUsage, app_slug, clean_managed_dir, managed_dir_usage, monitor_slug,
    prepare_output, prune_after_capture,
};

#[cfg(test)]
#[path = "screenshots_tests.rs"]
mod tests;
