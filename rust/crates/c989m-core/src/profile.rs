//! Declarative TOML/JSON profile engine, diff-only planner, exporter, and local library.
//!
//! 100% schema-compatible with Python `c989mctl` (`c989m/profile.py`).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;

use crate::codec::{
    Brightness, CodecError, KeyBinding, KeySlot, LedSlot, LightMode, LightRecord, Rgb, Speed,
    WheelFunc, WheelSlot, WheelSlotIndex,
};
use crate::keymap::{self, KEYMAP_SLOTS, LED_SLOTS};
use crate::protocol::{
    ApplyOptions, DeviceTables, ProtocolError, TAIL_MAGIC, TableDevice, TableId,
};
use crate::validation;

const TOP_LEVEL_KEYS: &[&str] = &["meta", "lighting", "wheel", "keymap", "settings"];
const META_KEYS: &[&str] = &["name", "description"];
const LIGHTING_KEYS: &[&str] = &["mode", "color", "brightness", "speed", "rainbow", "per_key"];
const PER_KEY_KEYS: &[&str] = &["base", "activate", "brightness", "keys"];
const WHEEL_SLOT_KEYS: &[&str] = &["func", "color"];
const KEYMAP_KEYS: &[&str] = &["top", "fn"];
const LAYER_STRUCT_KEYS: &[&str] = &["base", "bindings"];
const SETTINGS_KEYS: &[&str] = &["raw_hex", "bytes"];

static ATOMIC_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically write `data` to `path` via a sibling temporary file and atomic rename.
pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = loop {
        let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.{pid}.{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    };

    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(data)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    drop(tmp_file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

/// Errors produced when loading, validating, planning, exporting, or managing profiles.
#[derive(Debug, Error)]
pub enum ProfileError {
    /// Failed to parse TOML profile syntax or schema.
    #[error("TOML profile error: {0}")]
    Toml(String),
    /// Failed to parse JSON profile syntax or schema.
    #[error("JSON profile error: {0}")]
    Json(String),
    /// Semantic validation error in profile fields.
    #[error("Profile schema error: {0}")]
    Schema(String),
    /// Unrecognized profile file extension or format.
    #[error("Unsupported profile format: {0}")]
    UnsupportedFormat(String),
    /// Codec error while parsing keys, colors, modes, or slots.
    #[error(transparent)]
    Codec(#[from] CodecError),
    /// Underlying device protocol error during planning or apply.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Supported profile serialization formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileFormat {
    /// TOML (`.toml`).
    Toml,
    /// JSON (`.json`).
    Json,
}

impl ProfileFormat {
    /// Canonical file extension without leading dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Toml => "toml",
            Self::Json => "json",
        }
    }

    /// Infer format from a filesystem path extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("toml") => Some(Self::Toml),
            Some("json") => Some(Self::Json),
            _ => None,
        }
    }
}

/// Optional `[meta]` profile metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileMeta {
    /// Human-readable profile name.
    pub name: Option<String>,
    /// Optional profile description.
    pub description: Option<String>,
}

/// Base policy for `[lighting.per_key]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PerKeyBase {
    /// Keep existing per-key LED colors for unlisted slots.
    #[default]
    Keep,
    /// Clear all 144 LEDs to off (`#000000`) before applying overrides.
    Clear,
    /// Fill all 144 LEDs with a uniform color before applying overrides.
    Fill(Rgb),
}

/// `[lighting.per_key]` declarative section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PerKeySpec {
    /// Base policy (`keep`, `clear`, or `#RRGGBB`).
    pub base: PerKeyBase,
    /// Whether to activate `UserDefine` (`0x80`) mode.
    pub activate: Option<bool>,
    /// Optional brightness override for `UserDefine` mode.
    pub brightness: Option<Brightness>,
    /// Individual LED slot overrides.
    pub keys: BTreeMap<LedSlot, Rgb>,
}

/// `[lighting]` declarative section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LightingSpec {
    /// Active mode override.
    pub mode: Option<LightMode>,
    /// Primary RGB color override.
    pub color: Option<Rgb>,
    /// Brightness (`0..=6`) override.
    pub brightness: Option<Brightness>,
    /// Speed (`0..=9`) override.
    pub speed: Option<Speed>,
    /// Rainbow / full-spectrum flag override.
    pub rainbow: Option<bool>,
    /// Optional per-key LED configuration.
    pub per_key: Option<PerKeySpec>,
}

/// `[wheel.<1..=4>]` slot override.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WheelSlotSpec {
    /// Dial function override.
    pub func: Option<WheelFunc>,
    /// Indicator ring RGB color override.
    pub color: Option<Rgb>,
}

/// Base policy for `[keymap.top]` / `[keymap.fn]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayerBase {
    /// Preserve current bindings on unlisted slots.
    #[default]
    Keep,
    /// Reset all 159 slots to firmware default (`00000000`) before applying overrides.
    Default,
}

/// Declarative keymap layer section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerSpec {
    /// Base policy (`keep` or `default`).
    pub base: LayerBase,
    /// Per-slot key bindings.
    pub bindings: BTreeMap<KeySlot, KeyBinding>,
}

/// `[keymap]` declarative section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeymapSpec {
    /// Top layer (`0x10`/`0x11`).
    pub top: Option<LayerSpec>,
    /// Fn layer (`0x26`/`0x27`).
    pub fn_layer: Option<LayerSpec>,
}

/// `[settings]` declarative section (`0x16`/`0x17`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsSpec {
    /// Full 62 mutable bytes (`0..62`), if specified via `raw_hex`.
    pub raw_bytes: Option<[u8; 62]>,
    /// Individual byte overrides (`0..=61`).
    pub byte_overrides: BTreeMap<u8, u8>,
}

/// Parsed, validated declarative C989M profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    /// Optional metadata.
    pub meta: Option<ProfileMeta>,
    /// Optional lighting configuration.
    pub lighting: Option<LightingSpec>,
    /// Optional Smart Wheel configuration (`1..=4`).
    pub wheel: Option<BTreeMap<WheelSlotIndex, WheelSlotSpec>>,
    /// Optional Top/Fn keymap overrides.
    pub keymap: Option<KeymapSpec>,
    /// Optional system settings overrides.
    pub settings: Option<SettingsSpec>,
}

impl Profile {
    /// Return the list of onboard tables referenced by this profile.
    pub fn referenced_tables(&self) -> Vec<TableId> {
        let mut tables = Vec::new();
        if self.lighting.is_some() {
            tables.push(TableId::Lighting);
        }
        if self.wheel.is_some() {
            tables.push(TableId::Wheel);
        }
        if let Some(km) = &self.keymap {
            if km.top.is_some() {
                tables.push(TableId::Top);
            }
            if km.fn_layer.is_some() {
                tables.push(TableId::Fn);
            }
        }
        if self.settings.is_some() {
            tables.push(TableId::Settings);
        }
        tables
    }
}

/// Planned diff for a single flash table referenced by a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableChange {
    /// Table identifier.
    pub table: TableId,
    /// Whether bytes differ from current state.
    pub changed: bool,
    /// Number of differing bytes.
    pub changed_bytes: usize,
    /// Human-readable change lines.
    pub summary: Vec<String>,
    /// Current raw table bytes.
    pub current: Vec<u8>,
    /// Planned target raw table bytes.
    pub target: Vec<u8>,
}

/// Complete diff-only plan computed from a [`Profile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePlan {
    /// Source profile.
    pub profile: Profile,
    /// Planned per-table changes.
    pub changes: Vec<TableChange>,
}

impl ProfilePlan {
    /// Returns `true` if at least one referenced table would change.
    pub fn has_changes(&self) -> bool {
        self.changes.iter().any(|c| c.changed)
    }

    /// Return references to tables that differ and require flashing.
    pub fn tables_to_write(&self) -> Vec<&TableChange> {
        self.changes.iter().filter(|c| c.changed).collect()
    }

    /// Return references to tables already matching the profile.
    pub fn tables_unchanged(&self) -> Vec<&TableChange> {
        self.changes.iter().filter(|c| !c.changed).collect()
    }
}

/// Summary entry for a saved profile file in [`ProfileLibrary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileEntry {
    /// Display name (from `[meta].name` or filename stem).
    pub name: String,
    /// Full path to the `.toml` or `.json` file.
    pub path: PathBuf,
    /// File format.
    pub format: ProfileFormat,
    /// Optional profile description.
    pub description: Option<String>,
}

/// Local profile library stored under `${XDG_CONFIG_HOME:-~/.config}/c989m/profiles/`.
#[derive(Debug, Clone)]
pub struct ProfileLibrary {
    root: PathBuf,
}

impl ProfileLibrary {
    /// Open the default XDG profile library directory (`~/.config/c989m/profiles`).
    pub fn default_location() -> Result<Self, ProfileError> {
        let base = directories::BaseDirs::new().ok_or_else(|| {
            ProfileError::Schema("Unable to resolve XDG config directory".to_owned())
        })?;
        Ok(Self {
            root: base.config_dir().join("c989m").join("profiles"),
        })
    }

    /// Create a profile library rooted at an explicit directory (useful for tests).
    pub const fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Borrow the library root directory path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// List saved `.toml` and `.json` profiles in sorted order.
    pub fn list(&self) -> Result<Vec<ProfileEntry>, ProfileError> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }

        let mut entries = Vec::new();
        for dir_entry in fs::read_dir(&self.root)? {
            let dir_entry = dir_entry?;
            let path = dir_entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(format) = ProfileFormat::from_path(&path) else {
                continue;
            };
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("profile")
                .to_owned();

            let (name, description) = match load_profile(&path, Some(format)) {
                Ok(prof) => {
                    let meta_name = prof
                        .meta
                        .as_ref()
                        .and_then(|m| m.name.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);
                    let meta_desc = prof.meta.and_then(|m| m.description);
                    (meta_name.unwrap_or(stem), meta_desc)
                }
                Err(_) => (stem, None),
            };

            entries.push(ProfileEntry {
                name,
                path,
                format,
                description,
            });
        }

        entries.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        });

        Ok(entries)
    }

    fn ensure_within_root(&self, path: &Path) -> Result<(PathBuf, PathBuf), ProfileError> {
        let canonical_root = fs::canonicalize(&self.root)?;
        let canonical_path = fs::canonicalize(path)?;
        if !canonical_path.starts_with(&canonical_root) || canonical_path == canonical_root {
            return Err(ProfileError::Schema(format!(
                "Profile path '{}' escapes library root '{}'",
                path.display(),
                self.root.display()
            )));
        }
        if !canonical_path.is_file() {
            return Err(ProfileError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Profile file not found: {}", path.display()),
            )));
        }
        Ok((canonical_root, canonical_path))
    }

    /// Atomically save a new profile under `name` in the requested format.
    ///
    /// Fails if a profile already exists at the sanitized target filename.
    pub fn save(
        &self,
        name: &str,
        profile: &Profile,
        fmt: ProfileFormat,
    ) -> Result<PathBuf, ProfileError> {
        let stem = sanitize_profile_stem(name)?;
        let path = self.root.join(format!("{stem}.{}", fmt.extension()));
        if path.exists() {
            return Err(ProfileError::Schema(format!(
                "Profile already exists at {}",
                path.display()
            )));
        }
        save_profile(&path, profile, Some(fmt))?;
        Ok(path)
    }

    /// Atomically overwrite an existing saved profile file inside the library.
    ///
    /// Rejects paths outside the library root and preserves the target file's format (`.toml`/`.json`).
    pub fn save_overwrite(&self, path: &Path, profile: &Profile) -> Result<PathBuf, ProfileError> {
        let (_, canonical_path) = self.ensure_within_root(path)?;
        let fmt = ProfileFormat::from_path(&canonical_path)
            .ok_or_else(|| ProfileError::UnsupportedFormat(path.display().to_string()))?;
        save_profile(&canonical_path, profile, Some(fmt))?;
        Ok(canonical_path)
    }

    /// Atomically save a profile into the library, auto-suffixing (`-2`, `-3`, …) if the filename collides.
    pub fn save_unique(
        &self,
        name: &str,
        profile: &Profile,
        fmt: ProfileFormat,
    ) -> Result<PathBuf, ProfileError> {
        let stem = sanitize_profile_stem(name).unwrap_or_else(|_| "imported-profile".to_owned());
        let ext = fmt.extension();
        let first = self.root.join(format!("{stem}.{ext}"));
        if !first.exists() {
            save_profile(&first, profile, Some(fmt))?;
            return Ok(first);
        }
        for idx in 2..=9999u32 {
            let candidate = self.root.join(format!("{stem}-{idx}.{ext}"));
            if !candidate.exists() {
                save_profile(&candidate, profile, Some(fmt))?;
                return Ok(candidate);
            }
        }
        Err(ProfileError::Schema(format!(
            "Unable to find an unused filename for '{stem}.{ext}'"
        )))
    }

    /// Returns `true` if `path` resolves to an existing file inside this library's root directory.
    pub fn contains_path(&self, path: &Path) -> bool {
        self.ensure_within_root(path).is_ok()
    }

    /// Load a profile from a path within the library.
    pub fn load(&self, path: &Path) -> Result<Profile, ProfileError> {
        let (_, canonical_path) = self.ensure_within_root(path)?;
        load_profile(&canonical_path, None)
    }

    /// Duplicate an existing profile to a new name.
    pub fn duplicate(&self, source: &Path, new_name: &str) -> Result<PathBuf, ProfileError> {
        let (_, canonical_source) = self.ensure_within_root(source)?;
        let fmt = ProfileFormat::from_path(&canonical_source)
            .ok_or_else(|| ProfileError::UnsupportedFormat(source.display().to_string()))?;
        let trimmed = new_name.trim();
        let stem = sanitize_profile_stem(trimmed)?;
        let target = self.root.join(format!("{stem}.{}", fmt.extension()));
        if target.exists() {
            return Err(ProfileError::Schema(format!(
                "Profile already exists at {}",
                target.display()
            )));
        }

        let mut profile = load_profile(&canonical_source, Some(fmt))?;
        let meta = profile.meta.get_or_insert_with(ProfileMeta::default);
        meta.name = Some(trimmed.to_owned());

        save_profile(&target, &profile, Some(fmt))?;
        Ok(target)
    }

    /// Rename an existing profile file and update its `[meta].name`.
    pub fn rename(&self, source: &Path, new_name: &str) -> Result<PathBuf, ProfileError> {
        let (canonical_root, canonical_source) = self.ensure_within_root(source)?;
        let fmt = ProfileFormat::from_path(&canonical_source)
            .ok_or_else(|| ProfileError::UnsupportedFormat(source.display().to_string()))?;
        let trimmed = new_name.trim();
        let stem = sanitize_profile_stem(trimmed)?;
        let filename = format!("{stem}.{}", fmt.extension());
        let target = self.root.join(&filename);
        let canonical_target_expected = canonical_root.join(&filename);
        let target_canonical_existing = fs::canonicalize(&target).ok();
        let is_same_file = canonical_target_expected == canonical_source
            || target_canonical_existing.as_deref() == Some(canonical_source.as_path());
        if !is_same_file && target.exists() {
            return Err(ProfileError::Schema(format!(
                "Target profile already exists at {}",
                target.display()
            )));
        }

        let mut profile = load_profile(&canonical_source, Some(fmt))?;
        let meta = profile.meta.get_or_insert_with(ProfileMeta::default);
        meta.name = Some(trimmed.to_owned());

        save_profile(&target, &profile, Some(fmt))?;
        if !is_same_file {
            fs::remove_file(&canonical_source)?;
        }
        Ok(target)
    }

    /// Delete a saved profile file.
    pub fn delete(&self, path: &Path) -> Result<(), ProfileError> {
        let (_, canonical_path) = self.ensure_within_root(path)?;
        fs::remove_file(&canonical_path)?;
        Ok(())
    }
}

fn sanitize_profile_stem(name: &str) -> Result<String, ProfileError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ProfileError::Schema(
            "Profile name cannot be empty".to_owned(),
        ));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err(ProfileError::Schema(format!(
            "Profile name '{trimmed}' contains forbidden path characters"
        )));
    }

    let mut stem = String::with_capacity(trimmed.len());
    let mut last_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            stem.push(ch);
            last_dash = false;
        } else if !last_dash {
            stem.push('-');
            last_dash = true;
        }
    }
    let stem = stem.trim_matches('-').to_owned();
    if stem.is_empty() {
        return Err(ProfileError::Schema(format!(
            "Profile name '{trimmed}' has no valid filename characters"
        )));
    }
    Ok(stem)
}

// ---------------------------------------------------------------------------
// Unified TOML / JSON Raw Value Parser (100% parity with c989m/profile.py)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum RawValue {
    Null,
    Bool(bool),
    Int(i64),
    Float,
    Datetime,
    Str(String),
    Array,
    Table(BTreeMap<String, Self>),
}

impl RawValue {
    const fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float => "float",
            Self::Datetime => "datetime",
            Self::Str(_) => "str",
            Self::Array => "list",
            Self::Table(_) => "table",
        }
    }

    fn from_toml(val: toml::Value) -> Self {
        match val {
            toml::Value::String(s) => Self::Str(s),
            toml::Value::Integer(i) => Self::Int(i),
            toml::Value::Float(_) => Self::Float,
            toml::Value::Boolean(b) => Self::Bool(b),
            toml::Value::Datetime(_) => Self::Datetime,
            toml::Value::Array(_) => Self::Array,
            toml::Value::Table(map) => Self::Table(
                map.into_iter()
                    .map(|(k, v)| (k, Self::from_toml(v)))
                    .collect(),
            ),
        }
    }

    fn from_json(val: serde_json::Value) -> Self {
        match val {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(b) => Self::Bool(b),
            serde_json::Value::Number(n) => n.as_i64().map_or(Self::Float, Self::Int),
            serde_json::Value::String(s) => Self::Str(s),
            serde_json::Value::Array(_) => Self::Array,
            serde_json::Value::Object(map) => Self::Table(
                map.into_iter()
                    .map(|(k, v)| (k, Self::from_json(v)))
                    .collect(),
            ),
        }
    }
}

fn require_table<'a>(
    val: &'a RawValue,
    ctx: &str,
) -> Result<&'a BTreeMap<String, RawValue>, ProfileError> {
    match val {
        RawValue::Table(map) => Ok(map),
        other => Err(ProfileError::Schema(format!(
            "{ctx} must be a mapping/table, got {}",
            other.type_name()
        ))),
    }
}

fn check_unknown_keys(
    map: &BTreeMap<String, RawValue>,
    allowed: &[&str],
    ctx: &str,
) -> Result<(), ProfileError> {
    let unknown: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|k| !allowed.contains(k))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let mut sorted_allowed = allowed.to_vec();
    sorted_allowed.sort_unstable();
    Err(ProfileError::Schema(format!(
        "Unknown key(s) in {ctx}: {} (allowed: {})",
        unknown.join(", "),
        sorted_allowed.join(", ")
    )))
}

fn require_str<'a>(val: &'a RawValue, ctx: &str) -> Result<&'a str, ProfileError> {
    match val {
        RawValue::Str(s) => Ok(s.as_str()),
        other => Err(ProfileError::Schema(format!(
            "{ctx} must be a string, got {}",
            other.type_name()
        ))),
    }
}

fn require_bool(val: &RawValue, ctx: &str) -> Result<bool, ProfileError> {
    match val {
        RawValue::Bool(b) => Ok(*b),
        other => Err(ProfileError::Schema(format!(
            "{ctx} must be a boolean, got {}",
            other.type_name()
        ))),
    }
}

fn require_int_range(val: &RawValue, ctx: &str, lo: i64, hi: i64) -> Result<u8, ProfileError> {
    let RawValue::Int(n) = val else {
        return Err(ProfileError::Schema(format!(
            "{ctx} must be an integer in {lo}..{hi}, got {}",
            val.type_name()
        )));
    };
    if *n < lo || *n > hi {
        return Err(ProfileError::Schema(format!(
            "{ctx} must be in {lo}..{hi}, got {n}"
        )));
    }
    u8::try_from(*n).map_err(|_| ProfileError::Schema(format!("{ctx} out of u8 range: {n}")))
}

fn parse_rainbow(val: &RawValue, ctx: &str) -> Result<bool, ProfileError> {
    match val {
        RawValue::Bool(b) => Ok(*b),
        RawValue::Int(0) => Ok(false),
        RawValue::Int(1) => Ok(true),
        RawValue::Int(n) => Err(ProfileError::Schema(format!(
            "{ctx} must be boolean or 0/1, got {n}"
        ))),
        other => Err(ProfileError::Schema(format!(
            "{ctx} must be boolean or 0/1, got {}",
            other.type_name()
        ))),
    }
}

fn parse_strict_rgb(s: &str, ctx: &str) -> Result<Rgb, ProfileError> {
    if s.trim().eq_ignore_ascii_case("off") {
        return Err(ProfileError::Schema(format!(
            "{ctx}: expected #RRGGBB hex color, got '{s}'"
        )));
    }
    Rgb::parse_hex(s).map_err(|err| ProfileError::Schema(format!("{ctx}: {err}")))
}

fn parse_led_color(val: &RawValue, ctx: &str) -> Result<Rgb, ProfileError> {
    let s = require_str(val, ctx)?;
    if s.trim().eq_ignore_ascii_case("off") {
        return Ok(Rgb::OFF);
    }
    Rgb::parse_hex(s).map_err(|err| ProfileError::Schema(format!("{ctx}: {err}")))
}

fn parse_profile_mode(val: &RawValue, ctx: &str) -> Result<LightMode, ProfileError> {
    match val {
        RawValue::Int(n) => {
            let id = u8::try_from(*n).map_err(|_| {
                ProfileError::Schema(format!("{ctx}: invalid lighting mode id {n}"))
            })?;
            LightMode::from_id(id).map_err(|err| ProfileError::Schema(format!("{ctx}: {err}")))
        }
        RawValue::Str(s) => {
            let trimmed = s.trim();
            if let Ok(parsed_num) = parse_int_auto_radix(trimmed)
                && let Ok(id) = u8::try_from(parsed_num)
                && let Ok(mode) = LightMode::from_id(id)
            {
                return Ok(mode);
            }
            LightMode::parse(trimmed).map_err(|err| ProfileError::Schema(format!("{ctx}: {err}")))
        }
        other => Err(ProfileError::Schema(format!(
            "{ctx} must be a mode name or integer, got {}",
            other.type_name()
        ))),
    }
}

fn parse_profile_wheel_func(val: &RawValue, ctx: &str) -> Result<WheelFunc, ProfileError> {
    match val {
        RawValue::Int(n) => {
            let id = u8::try_from(*n).map_err(|_| {
                ProfileError::Schema(format!("{ctx}: wheel function {n} out of range 0..5"))
            })?;
            WheelFunc::from_id(id).map_err(|err| ProfileError::Schema(format!("{ctx}: {err}")))
        }
        RawValue::Str(s) => {
            WheelFunc::parse(s).map_err(|err| ProfileError::Schema(format!("{ctx}: {err}")))
        }
        other => Err(ProfileError::Schema(format!(
            "{ctx} must be a wheel function name or integer 0..5, got {}",
            other.type_name()
        ))),
    }
}

fn parse_int_auto_radix(s: &str) -> Result<i64, ProfileError> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(ProfileError::Schema("empty integer string".to_owned()));
    }
    let (neg, rest) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let (radix, digits) = if rest.starts_with("0x") || rest.starts_with("0X") {
        (16, &rest[2..])
    } else if rest.starts_with("0o") || rest.starts_with("0O") {
        (8, &rest[2..])
    } else if rest.starts_with("0b") || rest.starts_with("0B") {
        (2, &rest[2..])
    } else {
        (10, rest)
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return Err(ProfileError::Schema(format!("invalid integer '{s}'")));
    }
    let mag = i64::from_str_radix(digits, radix)
        .map_err(|_| ProfileError::Schema(format!("invalid integer '{s}'")))?;
    Ok(if neg { -mag } else { mag })
}

fn parse_meta(val: &RawValue) -> Result<ProfileMeta, ProfileError> {
    let map = require_table(val, "meta")?;
    check_unknown_keys(map, META_KEYS, "meta")?;
    let name = match map.get("name") {
        Some(v) => Some(require_str(v, "meta.name")?.to_owned()),
        None => None,
    };
    let description = match map.get("description") {
        Some(v) => Some(require_str(v, "meta.description")?.to_owned()),
        None => None,
    };
    Ok(ProfileMeta { name, description })
}

fn parse_per_key(val: &RawValue) -> Result<PerKeySpec, ProfileError> {
    let map = require_table(val, "lighting.per_key")?;
    check_unknown_keys(map, PER_KEY_KEYS, "lighting.per_key")?;

    let base = match map.get("base") {
        Some(v) => {
            let raw_base = require_str(v, "lighting.per_key.base")?.trim();
            match raw_base.to_ascii_lowercase().as_str() {
                "keep" => PerKeyBase::Keep,
                "clear" => PerKeyBase::Clear,
                _ => {
                    let rgb = parse_strict_rgb(raw_base, "lighting.per_key.base").map_err(|_| {
                        ProfileError::Schema(format!(
                            "lighting.per_key.base must be 'keep', 'clear', or '#RRGGBB', got '{raw_base}'"
                        ))
                    })?;
                    PerKeyBase::Fill(rgb)
                }
            }
        }
        None => PerKeyBase::Keep,
    };

    let activate = match map.get("activate") {
        Some(v) => Some(require_bool(v, "lighting.per_key.activate")?),
        None => None,
    };

    let brightness = match map.get("brightness") {
        Some(v) => {
            let n = require_int_range(v, "lighting.per_key.brightness", 0, 6)?;
            Some(Brightness::new(n)?)
        }
        None => None,
    };

    let mut keys = BTreeMap::new();
    if let Some(raw_keys) = map.get("keys") {
        let key_map = require_table(raw_keys, "lighting.per_key.keys")?;
        for (k, v) in key_map {
            let slot = keymap::resolve_led_slot(k).map_err(|err| {
                ProfileError::Schema(format!("lighting.per_key.keys['{k}']: {err}"))
            })?;
            if keys.contains_key(&slot) {
                return Err(ProfileError::Schema(format!(
                    "lighting.per_key.keys has duplicate entry for LED slot {} ('{k}')",
                    slot.get()
                )));
            }
            let color = parse_led_color(v, &format!("lighting.per_key.keys['{k}']"))?;
            keys.insert(slot, color);
        }
    }

    Ok(PerKeySpec {
        base,
        activate,
        brightness,
        keys,
    })
}

fn parse_lighting(val: &RawValue) -> Result<LightingSpec, ProfileError> {
    let map = require_table(val, "lighting")?;
    check_unknown_keys(map, LIGHTING_KEYS, "lighting")?;

    let mode = match map.get("mode") {
        Some(v) => Some(parse_profile_mode(v, "lighting.mode")?),
        None => None,
    };
    let color = match map.get("color") {
        Some(v) => {
            let s = require_str(v, "lighting.color")?;
            Some(parse_strict_rgb(s, "lighting.color")?)
        }
        None => None,
    };
    let brightness = match map.get("brightness") {
        Some(v) => {
            let n = require_int_range(v, "lighting.brightness", 0, 6)?;
            Some(Brightness::new(n)?)
        }
        None => None,
    };
    let speed = match map.get("speed") {
        Some(v) => {
            let n = require_int_range(v, "lighting.speed", 0, 9)?;
            Some(Speed::new(n)?)
        }
        None => None,
    };
    let rainbow = match map.get("rainbow") {
        Some(v) => Some(parse_rainbow(v, "lighting.rainbow")?),
        None => None,
    };
    let per_key = match map.get("per_key") {
        Some(v) => Some(parse_per_key(v)?),
        None => None,
    };

    Ok(LightingSpec {
        mode,
        color,
        brightness,
        speed,
        rainbow,
        per_key,
    })
}

fn parse_wheel(val: &RawValue) -> Result<BTreeMap<WheelSlotIndex, WheelSlotSpec>, ProfileError> {
    let map = require_table(val, "wheel")?;
    let mut slots = BTreeMap::new();

    for (k, v) in map {
        let slot_num = k.trim().parse::<u8>().map_err(|_| {
            ProfileError::Schema(format!("Invalid wheel slot '{k}' (expected '1'..'4')"))
        })?;
        let slot_idx = WheelSlotIndex::from_one_based(slot_num).map_err(|_| {
            ProfileError::Schema(format!(
                "Wheel slot {slot_num} out of range (expected 1..4)"
            ))
        })?;
        if slots.contains_key(&slot_idx) {
            return Err(ProfileError::Schema(format!(
                "Duplicate wheel slot {slot_num}"
            )));
        }

        let ctx = format!("wheel.{slot_num}");
        let sd = require_table(v, &ctx)?;
        check_unknown_keys(sd, WHEEL_SLOT_KEYS, &ctx)?;

        let func = match sd.get("func") {
            Some(fv) => Some(parse_profile_wheel_func(fv, &format!("{ctx}.func"))?),
            None => None,
        };
        let color = match sd.get("color") {
            Some(cv) => {
                let s = require_str(cv, &format!("{ctx}.color"))?;
                Some(parse_strict_rgb(s, &format!("{ctx}.color"))?)
            }
            None => None,
        };
        slots.insert(slot_idx, WheelSlotSpec { func, color });
    }

    Ok(slots)
}

fn parse_layer(val: &RawValue, ctx: &str) -> Result<LayerSpec, ProfileError> {
    let map = require_table(val, ctx)?;

    let (base, raw_bindings, bind_ctx) = if map.contains_key("base") || map.contains_key("bindings")
    {
        check_unknown_keys(map, LAYER_STRUCT_KEYS, ctx)?;
        let base = match map.get("base") {
            Some(bv) => {
                let s = require_str(bv, &format!("{ctx}.base"))?.trim();
                match s.to_ascii_lowercase().as_str() {
                    "keep" => LayerBase::Keep,
                    "default" => LayerBase::Default,
                    _ => {
                        return Err(ProfileError::Schema(format!(
                            "{ctx}.base must be 'keep' or 'default', got '{s}'"
                        )));
                    }
                }
            }
            None => LayerBase::Keep,
        };
        let bindings_map = match map.get("bindings") {
            Some(bm) => Some(require_table(bm, &format!("{ctx}.bindings"))?),
            None => None,
        };
        (base, bindings_map, format!("{ctx}.bindings"))
    } else {
        (LayerBase::Keep, Some(map), ctx.to_owned())
    };

    let mut bindings = BTreeMap::new();
    if let Some(raw_map) = raw_bindings {
        for (k, v) in raw_map {
            let slot = keymap::resolve_key_slot(k)
                .map_err(|err| ProfileError::Schema(format!("{bind_ctx}['{k}']: {err}")))?;
            if bindings.contains_key(&slot) {
                return Err(ProfileError::Schema(format!(
                    "{bind_ctx} has duplicate entry for keymap slot {} ('{k}')",
                    slot.get()
                )));
            }
            let spec_str = require_str(v, &format!("{bind_ctx}['{k}']"))?;
            let binding = KeyBinding::parse(spec_str)
                .map_err(|err| ProfileError::Schema(format!("{bind_ctx}['{k}']: {err}")))?;
            bindings.insert(slot, binding);
        }
    }

    Ok(LayerSpec { base, bindings })
}

fn parse_keymap(val: &RawValue) -> Result<KeymapSpec, ProfileError> {
    let map = require_table(val, "keymap")?;
    check_unknown_keys(map, KEYMAP_KEYS, "keymap")?;
    let top = match map.get("top") {
        Some(v) => Some(parse_layer(v, "keymap.top")?),
        None => None,
    };
    let fn_layer = match map.get("fn") {
        Some(v) => Some(parse_layer(v, "keymap.fn")?),
        None => None,
    };
    Ok(KeymapSpec { top, fn_layer })
}

fn decode_hex_bytes(hex: &str, ctx: &str) -> Result<Vec<u8>, ProfileError> {
    if !hex.len().is_multiple_of(2) {
        return Err(ProfileError::Schema(format!(
            "{ctx} contains odd-length hex string"
        )));
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let (chunks, _) = hex.as_bytes().as_chunks::<2>();
    for chunk in chunks {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| ProfileError::Schema(format!("{ctx} contains non-UTF-8 hex bytes")))?;
        let byte = u8::from_str_radix(pair, 16)
            .map_err(|_| ProfileError::Schema(format!("{ctx} contains invalid hex '{pair}'")))?;
        out.push(byte);
    }
    Ok(out)
}

fn parse_settings(val: &RawValue) -> Result<SettingsSpec, ProfileError> {
    let map = require_table(val, "settings")?;
    check_unknown_keys(map, SETTINGS_KEYS, "settings")?;

    let raw_bytes = match map.get("raw_hex") {
        Some(v) => {
            let s = require_str(v, "settings.raw_hex")?;
            let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            if cleaned.len() != 124 && cleaned.len() != 128 {
                return Err(ProfileError::Schema(format!(
                    "settings.raw_hex must be 124 or 128 hex chars (62 or 64 bytes), got {}",
                    cleaned.len()
                )));
            }
            let decoded = decode_hex_bytes(&cleaned, "settings.raw_hex")?;
            let mut arr = [0u8; 62];
            arr.copy_from_slice(&decoded[..62]);
            Some(arr)
        }
        None => None,
    };

    let mut byte_overrides = BTreeMap::new();
    if let Some(raw_map) = map.get("bytes") {
        let bytes_map = require_table(raw_map, "settings.bytes")?;
        for (k, v) in bytes_map {
            let idx_i64 = parse_int_auto_radix(k).map_err(|_| {
                ProfileError::Schema(format!(
                    "settings.bytes index '{k}' must be an integer 0..61"
                ))
            })?;
            if !(0..=61).contains(&idx_i64) {
                return Err(ProfileError::Schema(format!(
                    "settings.bytes index {idx_i64} out of range (0..61)"
                )));
            }
            let idx = u8::try_from(idx_i64).map_err(|_| {
                ProfileError::Schema(format!("settings.bytes index {idx_i64} invalid"))
            })?;
            if byte_overrides.contains_key(&idx) {
                return Err(ProfileError::Schema(format!(
                    "settings.bytes has duplicate entry for index {idx}"
                )));
            }
            let byte_val = require_int_range(v, &format!("settings.bytes['{k}']"), 0, 255)?;
            byte_overrides.insert(idx, byte_val);
        }
    }

    Ok(SettingsSpec {
        raw_bytes,
        byte_overrides,
    })
}

fn parse_raw_profile(root: &RawValue) -> Result<Profile, ProfileError> {
    let map = require_table(root, "profile")?;
    check_unknown_keys(map, TOP_LEVEL_KEYS, "profile")?;

    let meta = match map.get("meta") {
        Some(v) => Some(parse_meta(v)?),
        None => None,
    };
    let lighting = match map.get("lighting") {
        Some(v) => Some(parse_lighting(v)?),
        None => None,
    };
    let wheel = match map.get("wheel") {
        Some(v) => Some(parse_wheel(v)?),
        None => None,
    };
    let keymap = match map.get("keymap") {
        Some(v) => Some(parse_keymap(v)?),
        None => None,
    };
    let settings = match map.get("settings") {
        Some(v) => Some(parse_settings(v)?),
        None => None,
    };

    Ok(Profile {
        meta,
        lighting,
        wheel,
        keymap,
        settings,
    })
}

/// Parse and validate a declarative profile string (`toml` or `json`).
pub fn parse_profile_str(text: &str, fmt: ProfileFormat) -> Result<Profile, ProfileError> {
    let raw = match fmt {
        ProfileFormat::Toml => {
            let parsed: toml::Value =
                toml::from_str(text).map_err(|err| ProfileError::Toml(err.to_string()))?;
            RawValue::from_toml(parsed)
        }
        ProfileFormat::Json => {
            let parsed: serde_json::Value =
                serde_json::from_str(text).map_err(|err| ProfileError::Json(err.to_string()))?;
            RawValue::from_json(parsed)
        }
    };
    parse_raw_profile(&raw)
}

/// Load and validate a declarative profile from disk.
pub fn load_profile(
    path: impl AsRef<Path>,
    fmt: Option<ProfileFormat>,
) -> Result<Profile, ProfileError> {
    let p = path.as_ref();
    let resolved = fmt
        .or_else(|| ProfileFormat::from_path(p))
        .ok_or_else(|| ProfileError::UnsupportedFormat(p.display().to_string()))?;
    let text = fs::read_to_string(p)?;
    parse_profile_str(&text, resolved)
}

// ---------------------------------------------------------------------------
// Idempotent TOML & JSON Serialization + Device Export
// ---------------------------------------------------------------------------

fn export_key_slot_name(slot: KeySlot) -> String {
    let label = keymap::key_slot_label(slot);
    if keymap::resolve_key_slot(&label).ok() == Some(slot) {
        label
    } else {
        format!("slot{}", slot.get())
    }
}

fn export_led_slot_name(slot: LedSlot) -> String {
    let label = keymap::led_slot_label(slot);
    if keymap::resolve_led_slot(&label).ok() == Some(slot) {
        label
    } else {
        format!("slot{}", slot.get())
    }
}

fn is_toml_bare_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn toml_escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        let code = ch as u32;
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            _ if code < 0x20 || code == 0x7F => {
                let _ = write!(out, "\\u{code:04x}");
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn toml_key(key: &str) -> String {
    if is_toml_bare_key(key) {
        key.to_owned()
    } else {
        toml_escape_str(key)
    }
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn append_lighting_toml(lighting: &LightingSpec, blocks: &mut Vec<String>) {
    let mut lines = vec!["[lighting]".to_owned()];
    if let Some(mode) = lighting.mode {
        lines.push(format!("mode = {}", toml_escape_str(mode.name())));
    }
    if let Some(color) = lighting.color {
        lines.push(format!("color = {}", toml_escape_str(&color.to_hex())));
    }
    if let Some(brightness) = lighting.brightness {
        lines.push(format!("brightness = {}", brightness.get()));
    }
    if let Some(speed) = lighting.speed {
        lines.push(format!("speed = {}", speed.get()));
    }
    if let Some(rainbow) = lighting.rainbow {
        lines.push(format!("rainbow = {rainbow}"));
    }
    if lines.len() > 1 || lighting.per_key.is_none() {
        blocks.push(lines.join("\n"));
    }

    if let Some(per_key) = &lighting.per_key {
        let mut pk_lines = vec!["[lighting.per_key]".to_owned()];
        let base_str = match per_key.base {
            PerKeyBase::Keep => "keep".to_owned(),
            PerKeyBase::Clear => "clear".to_owned(),
            PerKeyBase::Fill(rgb) => rgb.to_hex(),
        };
        pk_lines.push(format!("base = {}", toml_escape_str(&base_str)));
        if let Some(activate) = per_key.activate {
            pk_lines.push(format!("activate = {activate}"));
        }
        if let Some(brightness) = per_key.brightness {
            pk_lines.push(format!("brightness = {}", brightness.get()));
        }
        blocks.push(pk_lines.join("\n"));

        let mut key_lines = vec!["[lighting.per_key.keys]".to_owned()];
        for (&slot, &rgb) in &per_key.keys {
            let k = toml_key(&export_led_slot_name(slot));
            key_lines.push(format!("{k} = {}", toml_escape_str(&rgb.to_hex())));
        }
        blocks.push(key_lines.join("\n"));
    }
}

fn serialize_profile_toml(profile: &Profile) -> String {
    let mut blocks: Vec<String> = Vec::new();

    if let Some(meta) = &profile.meta {
        let mut lines = vec!["[meta]".to_owned()];
        if let Some(name) = &meta.name {
            lines.push(format!("name = {}", toml_escape_str(name)));
        }
        if let Some(desc) = &meta.description {
            lines.push(format!("description = {}", toml_escape_str(desc)));
        }
        blocks.push(lines.join("\n"));
    }

    if let Some(lighting) = &profile.lighting {
        append_lighting_toml(lighting, &mut blocks);
    }

    if let Some(wheel) = &profile.wheel {
        if wheel.is_empty() {
            blocks.push("[wheel]".to_owned());
        } else {
            for (&slot, spec) in wheel {
                let mut lines = vec![format!("[wheel.{}]", slot.one_based())];
                if let Some(func) = spec.func {
                    let canonical = match func {
                        WheelFunc::Volume
                        | WheelFunc::TaskSwitcher
                        | WheelFunc::VerticalScroll
                        | WheelFunc::Brightness
                        | WheelFunc::HorizontalScroll
                        | WheelFunc::KeyboardBacklight => func.name(),
                    };
                    lines.push(format!("func = {}", toml_escape_str(canonical)));
                }
                if let Some(color) = spec.color {
                    lines.push(format!("color = {}", toml_escape_str(&color.to_hex())));
                }
                blocks.push(lines.join("\n"));
            }
        }
    }

    if let Some(km) = &profile.keymap {
        if km.top.is_none() && km.fn_layer.is_none() {
            blocks.push("[keymap]".to_owned());
        }
        for (layer_name, layer_opt) in [("top", &km.top), ("fn", &km.fn_layer)] {
            if let Some(layer) = layer_opt {
                let base_str = match layer.base {
                    LayerBase::Keep => "keep",
                    LayerBase::Default => "default",
                };
                blocks.push(format!(
                    "[keymap.{layer_name}]\nbase = {}",
                    toml_escape_str(base_str)
                ));
                let mut bind_lines = vec![format!("[keymap.{layer_name}.bindings]")];
                for (&slot, &binding) in &layer.bindings {
                    let k = toml_key(&export_key_slot_name(slot));
                    bind_lines.push(format!("{k} = {}", toml_escape_str(&binding.format_spec())));
                }
                blocks.push(bind_lines.join("\n"));
            }
        }
    }

    if let Some(settings) = &profile.settings {
        let mut lines = vec!["[settings]".to_owned()];
        if let Some(raw_bytes) = &settings.raw_bytes {
            lines.push(format!(
                "raw_hex = {}",
                toml_escape_str(&encode_hex_lower(raw_bytes))
            ));
        }
        if lines.len() > 1 || settings.byte_overrides.is_empty() {
            blocks.push(lines.join("\n"));
        }
        if !settings.byte_overrides.is_empty() {
            let mut b_lines = vec!["[settings.bytes]".to_owned()];
            for (&idx, &val) in &settings.byte_overrides {
                b_lines.push(format!("{idx} = {val}"));
            }
            blocks.push(b_lines.join("\n"));
        }
    }

    if blocks.is_empty() {
        String::new()
    } else {
        let mut out = blocks.join("\n\n");
        out.push('\n');
        out
    }
}

fn lighting_to_json(lighting: &LightingSpec) -> serde_json::Value {
    use serde_json::{Map, Value};

    let mut l = Map::new();
    if let Some(mode) = lighting.mode {
        l.insert("mode".to_owned(), Value::String(mode.name().to_owned()));
    }
    if let Some(color) = lighting.color {
        l.insert("color".to_owned(), Value::String(color.to_hex()));
    }
    if let Some(brightness) = lighting.brightness {
        l.insert("brightness".to_owned(), Value::from(brightness.get()));
    }
    if let Some(speed) = lighting.speed {
        l.insert("speed".to_owned(), Value::from(speed.get()));
    }
    if let Some(rainbow) = lighting.rainbow {
        l.insert("rainbow".to_owned(), Value::Bool(rainbow));
    }
    if let Some(per_key) = &lighting.per_key {
        let mut pk = Map::new();
        let base_str = match per_key.base {
            PerKeyBase::Keep => "keep".to_owned(),
            PerKeyBase::Clear => "clear".to_owned(),
            PerKeyBase::Fill(rgb) => rgb.to_hex(),
        };
        pk.insert("base".to_owned(), Value::String(base_str));
        if let Some(activate) = per_key.activate {
            pk.insert("activate".to_owned(), Value::Bool(activate));
        }
        if let Some(brightness) = per_key.brightness {
            pk.insert("brightness".to_owned(), Value::from(brightness.get()));
        }
        let mut keys_map = Map::new();
        for (&slot, &rgb) in &per_key.keys {
            keys_map.insert(export_led_slot_name(slot), Value::String(rgb.to_hex()));
        }
        pk.insert("keys".to_owned(), Value::Object(keys_map));
        l.insert("per_key".to_owned(), Value::Object(pk));
    }
    Value::Object(l)
}

fn serialize_profile_json(profile: &Profile) -> Result<String, ProfileError> {
    use serde_json::{Map, Value};

    let mut root = Map::new();

    if let Some(meta) = &profile.meta {
        let mut m = Map::new();
        if let Some(name) = &meta.name {
            m.insert("name".to_owned(), Value::String(name.clone()));
        }
        if let Some(desc) = &meta.description {
            m.insert("description".to_owned(), Value::String(desc.clone()));
        }
        root.insert("meta".to_owned(), Value::Object(m));
    }

    if let Some(lighting) = &profile.lighting {
        root.insert("lighting".to_owned(), lighting_to_json(lighting));
    }

    if let Some(wheel) = &profile.wheel {
        let mut w = Map::new();
        for (&slot, spec) in wheel {
            let mut sm = Map::new();
            if let Some(func) = spec.func {
                let canonical = match func {
                    WheelFunc::Volume
                    | WheelFunc::TaskSwitcher
                    | WheelFunc::VerticalScroll
                    | WheelFunc::Brightness
                    | WheelFunc::HorizontalScroll
                    | WheelFunc::KeyboardBacklight => func.name(),
                };
                sm.insert("func".to_owned(), Value::String(canonical.to_owned()));
            }
            if let Some(color) = spec.color {
                sm.insert("color".to_owned(), Value::String(color.to_hex()));
            }
            w.insert(slot.one_based().to_string(), Value::Object(sm));
        }
        root.insert("wheel".to_owned(), Value::Object(w));
    }

    if let Some(km) = &profile.keymap {
        let mut k = Map::new();
        for (layer_name, layer_opt) in [("top", &km.top), ("fn", &km.fn_layer)] {
            if let Some(layer) = layer_opt {
                let mut lm = Map::new();
                let base_str = match layer.base {
                    LayerBase::Keep => "keep",
                    LayerBase::Default => "default",
                };
                lm.insert("base".to_owned(), Value::String(base_str.to_owned()));
                let mut bm = Map::new();
                for (&slot, &binding) in &layer.bindings {
                    bm.insert(
                        export_key_slot_name(slot),
                        Value::String(binding.format_spec()),
                    );
                }
                lm.insert("bindings".to_owned(), Value::Object(bm));
                k.insert(layer_name.to_owned(), Value::Object(lm));
            }
        }
        root.insert("keymap".to_owned(), Value::Object(k));
    }

    if let Some(settings) = &profile.settings {
        let mut sm = Map::new();
        if let Some(raw_bytes) = &settings.raw_bytes {
            sm.insert(
                "raw_hex".to_owned(),
                Value::String(encode_hex_lower(raw_bytes)),
            );
        }
        if !settings.byte_overrides.is_empty() {
            let mut bm = Map::new();
            for (&idx, &val) in &settings.byte_overrides {
                bm.insert(idx.to_string(), Value::from(val));
            }
            sm.insert("bytes".to_owned(), Value::Object(bm));
        }
        root.insert("settings".to_owned(), Value::Object(sm));
    }

    let mut text = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|err| ProfileError::Json(err.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Serialize a [`Profile`] into clean, `c989mctl`-compatible TOML or JSON text.
pub fn serialize_profile(profile: &Profile, fmt: ProfileFormat) -> Result<String, ProfileError> {
    match fmt {
        ProfileFormat::Toml => Ok(serialize_profile_toml(profile)),
        ProfileFormat::Json => serialize_profile_json(profile),
    }
}

/// Export a [`DeviceTables`] snapshot into a declarative [`Profile`].
pub fn export_profile(
    tables: &DeviceTables,
    meta: Option<ProfileMeta>,
    include_tables: Option<&[TableId]>,
) -> Result<Profile, ProfileError> {
    let explicit = include_tables.is_some();
    let wants = |id: TableId| include_tables.is_none_or(|list| list.contains(&id));

    let lighting = if wants(TableId::Lighting) {
        let raw = tables.lighting();
        let mut act_buf = [0u8; 16];
        act_buf.copy_from_slice(&raw[1088..1104]);
        let active = LightRecord::decode(&act_buf)?;

        let mut lit_keys = BTreeMap::new();
        for idx in 0..LED_SLOTS {
            let off = 512 + idx * 4;
            let (r, g, b) = (raw[off + 1], raw[off + 2], raw[off + 3]);
            if r != 0 || g != 0 || b != 0 {
                let slot = LedSlot::new(idx as u8)?;
                lit_keys.insert(slot, Rgb::new(r, g, b));
            }
        }

        let per_key = if active.mode == LightMode::UserDefine || !lit_keys.is_empty() {
            Some(PerKeySpec {
                base: PerKeyBase::Clear,
                activate: Some(active.mode == LightMode::UserDefine),
                brightness: None,
                keys: lit_keys,
            })
        } else {
            None
        };

        Some(LightingSpec {
            mode: Some(active.mode),
            color: Some(active.color),
            brightness: Some(active.brightness),
            speed: Some(active.speed),
            rainbow: Some(active.rainbow),
            per_key,
        })
    } else {
        None
    };

    let wheel = if wants(TableId::Wheel) {
        let raw = tables.wheel();
        let mut slots = BTreeMap::new();
        for idx in WheelSlotIndex::ALL {
            let off = idx.zero_based() * 4;
            let decoded = WheelSlot::decode([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]])?;
            slots.insert(
                idx,
                WheelSlotSpec {
                    func: Some(decoded.func),
                    color: Some(decoded.color),
                },
            );
        }
        Some(slots)
    } else {
        None
    };

    let top = if wants(TableId::Top) {
        Some(export_layer(tables.top())?)
    } else {
        None
    };
    let fn_layer = if wants(TableId::Fn) {
        Some(export_layer(tables.fn_layer())?)
    } else {
        None
    };
    let keymap = if top.is_some() || fn_layer.is_some() {
        Some(KeymapSpec { top, fn_layer })
    } else {
        None
    };

    let settings = if wants(TableId::Settings) {
        let mut body = [0u8; 62];
        body.copy_from_slice(&tables.settings()[..62]);
        if explicit || body.iter().any(|&b| b != 0) {
            Some(SettingsSpec {
                raw_bytes: Some(body),
                byte_overrides: BTreeMap::new(),
            })
        } else {
            None
        }
    } else {
        None
    };

    Ok(Profile {
        meta,
        lighting,
        wheel,
        keymap,
        settings,
    })
}

fn export_layer(table: &[u8; 640]) -> Result<LayerSpec, ProfileError> {
    let mut bindings = BTreeMap::new();
    for idx in 0..KEYMAP_SLOTS {
        let off = idx * 4;
        let bytes = [table[off], table[off + 1], table[off + 2], table[off + 3]];
        if bytes != [0, 0, 0, 0] {
            let slot = KeySlot::new(idx as u8)?;
            bindings.insert(slot, KeyBinding::decode(bytes));
        }
    }
    Ok(LayerSpec {
        base: LayerBase::Default,
        bindings,
    })
}

/// Atomically save a [`Profile`] to disk in TOML or JSON format.
pub fn save_profile(
    path: impl AsRef<Path>,
    profile: &Profile,
    fmt: Option<ProfileFormat>,
) -> Result<(), ProfileError> {
    let p = path.as_ref();
    let resolved = fmt
        .or_else(|| ProfileFormat::from_path(p))
        .ok_or_else(|| ProfileError::UnsupportedFormat(p.display().to_string()))?;
    let content = serialize_profile(profile, resolved)?;
    atomic_write(p, content.as_bytes())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Diff-Only Planner & Table Target Builders (1:1 parity with c989m/profile.py)
// ---------------------------------------------------------------------------

fn apply_lighting_record_fields(
    rec: &mut [u8; 16],
    mode: LightMode,
    color: Option<Rgb>,
    rainbow: Option<bool>,
    brightness: Option<Brightness>,
    speed: Option<Speed>,
) {
    rec[0] = mode.id();
    if let Some(rgb) = color {
        rec[1] = rgb.r;
        rec[2] = rgb.g;
        rec[3] = rgb.b;
        if rainbow.is_none() {
            rec[8] = 0;
        }
    }
    if let Some(rb) = rainbow {
        rec[8] = u8::from(rb);
    }
    if let Some(bri) = brightness {
        rec[9] = bri.get();
    }
    if let Some(spd) = speed {
        rec[10] = spd.get();
    }
    rec[14..16].copy_from_slice(&TAIL_MAGIC);
}

fn apply_per_key_spec(
    target: &mut [u8],
    spec: &LightingSpec,
    pk: &PerKeySpec,
    will_activate_user: bool,
) {
    match pk.base {
        PerKeyBase::Keep => {}
        PerKeyBase::Clear => {
            for slot in 0..LED_SLOTS {
                let off = 512 + slot * 4;
                target[off..off + 4].copy_from_slice(&[0x80, 0x00, 0x00, 0x00]);
            }
        }
        PerKeyBase::Fill(rgb) => {
            let entry = [0x80, rgb.r, rgb.g, rgb.b];
            for slot in 0..LED_SLOTS {
                let off = 512 + slot * 4;
                target[off..off + 4].copy_from_slice(&entry);
            }
        }
    }

    for (&slot, &rgb) in &pk.keys {
        let off = 512 + slot.as_usize() * 4;
        target[off..off + 4].copy_from_slice(&[0x80, rgb.r, rgb.g, rgb.b]);
    }

    if will_activate_user {
        let mut rec = [0u8; 16];
        rec.copy_from_slice(&target[304..320]);
        let user_brightness = pk.brightness.or(spec.brightness);
        if spec.mode.is_none() {
            apply_lighting_record_fields(
                &mut rec,
                LightMode::UserDefine,
                spec.color,
                spec.rainbow,
                user_brightness,
                spec.speed,
            );
        } else {
            apply_lighting_record_fields(
                &mut rec,
                LightMode::UserDefine,
                None,
                None,
                user_brightness,
                None,
            );
        }
        target[304..320].copy_from_slice(&rec);
        target[1088..1104].copy_from_slice(&rec);
    } else if let Some(pk_bri) = pk.brightness {
        let mut rec = [0u8; 16];
        rec.copy_from_slice(&target[304..320]);
        apply_lighting_record_fields(
            &mut rec,
            LightMode::UserDefine,
            None,
            None,
            Some(pk_bri),
            None,
        );
        target[304..320].copy_from_slice(&rec);
        if target[1088] == LightMode::UserDefine.id() {
            target[1088..1104].copy_from_slice(&rec);
        }
    }
}

fn build_lighting_target(
    current: &[u8],
    spec: &LightingSpec,
) -> Result<(Vec<u8>, Vec<String>), ProfileError> {
    if current.len() != TableId::Lighting.size() {
        return Err(ProtocolError::InvalidPayloadSize {
            table: TableId::Lighting,
            expected: TableId::Lighting.size(),
            actual: current.len(),
        }
        .into());
    }

    let mut target = current.to_vec();
    let per_key = spec.per_key.as_ref();
    let has_mode_fields = spec.mode.is_some()
        || spec.color.is_some()
        || spec.brightness.is_some()
        || spec.speed.is_some()
        || spec.rainbow.is_some();
    let will_activate_user = per_key.is_some_and(|pk| {
        pk.activate == Some(true) || (spec.mode.is_none() && pk.activate != Some(false))
    });

    if let Some(mode) = spec.mode {
        let off = mode.preset_index() * 16;
        let mut rec = [0u8; 16];
        rec.copy_from_slice(&target[off..off + 16]);
        apply_lighting_record_fields(
            &mut rec,
            mode,
            spec.color,
            spec.rainbow,
            spec.brightness,
            spec.speed,
        );
        target[off..off + 16].copy_from_slice(&rec);
        target[1088..1104].copy_from_slice(&rec);
    } else if has_mode_fields && !will_activate_user {
        let active_mode = wire_light_mode(target[1088])?;
        let off = active_mode.preset_index() * 16;
        let mut rec = [0u8; 16];
        rec.copy_from_slice(&target[off..off + 16]);
        apply_lighting_record_fields(
            &mut rec,
            active_mode,
            spec.color,
            spec.rainbow,
            spec.brightness,
            spec.speed,
        );
        target[off..off + 16].copy_from_slice(&rec);
        target[1088..1104].copy_from_slice(&rec);
    }

    if let Some(pk) = per_key {
        apply_per_key_spec(&mut target, spec, pk, will_activate_user);
    }

    let summary = diff_lighting_summary(current, &target);
    Ok((target, summary))
}

fn wire_light_mode(mode_id: u8) -> Result<LightMode, CodecError> {
    if matches!(mode_id, 0x01..=0x13 | 0x80) {
        LightMode::from_id(mode_id)
    } else {
        Err(CodecError::UnknownLightMode(format!("0x{mode_id:02x}")))
    }
}

fn format_mode_label(mode_id: u8) -> String {
    wire_light_mode(mode_id).map_or_else(|_| format!("0x{mode_id:02x}"), |m| m.name().to_owned())
}

fn diff_per_key_summary(current: &[u8], target: &[u8], summary: &mut Vec<String>) {
    let mut changed_leds = Vec::new();
    for slot_idx in 0..LED_SLOTS {
        let off = 512 + slot_idx * 4;
        let old_e = &current[off..off + 4];
        let new_e = &target[off..off + 4];
        if old_e != new_e {
            changed_leds.push((
                slot_idx as u8,
                Rgb::new(old_e[1], old_e[2], old_e[3]),
                Rgb::new(new_e[1], new_e[2], new_e[3]),
            ));
        }
    }

    if changed_leds.is_empty() {
        return;
    }

    if changed_leds.len() <= 24 {
        for (slot_idx, old_c, new_c) in changed_leds {
            let label = LedSlot::new(slot_idx)
                .map_or_else(|_| format!("slot{slot_idx}"), keymap::led_slot_label);
            summary.push(format!("per_key[{label}]: {old_c} -> {new_c}"));
        }
    } else {
        let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
        for &(_, _, new_c) in &changed_leds {
            *by_target.entry(new_c.to_hex()).or_insert(0) += 1;
        }
        let mut counts: Vec<(String, usize)> = by_target.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let parts: Vec<String> = counts
            .into_iter()
            .map(|(col, cnt)| format!("{cnt} -> {col}"))
            .collect();
        summary.push(format!(
            "per_key: {} LED(s) changed ({})",
            changed_leds.len(),
            parts.join(", ")
        ));
    }
}

fn diff_lighting_summary(current: &[u8], target: &[u8]) -> Vec<String> {
    let mut summary = Vec::new();
    let old_act = &current[1088..1104];
    let new_act = &target[1088..1104];

    if old_act != new_act {
        if old_act[0] != new_act[0] {
            summary.push(format!(
                "active.mode: {} -> {}",
                format_mode_label(old_act[0]),
                format_mode_label(new_act[0])
            ));
        }
        if old_act[1..4] != new_act[1..4] {
            let old_c = Rgb::new(old_act[1], old_act[2], old_act[3]);
            let new_c = Rgb::new(new_act[1], new_act[2], new_act[3]);
            summary.push(format!("active.color: {old_c} -> {new_c}"));
        }
        if old_act[8] != new_act[8] {
            summary.push(format!(
                "active.rainbow: {} -> {}",
                old_act[8] != 0,
                new_act[8] != 0
            ));
        }
        if old_act[9] != new_act[9] {
            summary.push(format!(
                "active.brightness: {} -> {}",
                old_act[9], new_act[9]
            ));
        }
        if old_act[10] != new_act[10] {
            summary.push(format!("active.speed: {} -> {}", old_act[10], new_act[10]));
        }
        if old_act[14..16] != new_act[14..16] {
            summary.push(format!(
                "active.tail: {:02x}{:02x} -> {:02x}{:02x}",
                old_act[14], old_act[15], new_act[14], new_act[15]
            ));
        }
    }

    let active_idx = if new_act[0] == 0x80 {
        Some(19usize)
    } else {
        usize::from(new_act[0]).checked_sub(1)
    };
    for idx in 0..20usize {
        let off = idx * 16;
        let old_rec = &current[off..off + 16];
        let new_rec = &target[off..off + 16];
        if old_rec != new_rec {
            if Some(idx) == active_idx && old_act != new_act {
                continue;
            }
            let mname = format_mode_label(new_rec[0]);
            let c = Rgb::new(new_rec[1], new_rec[2], new_rec[3]);
            summary.push(format!(
                "preset[{mname}]: color={c} rainbow={} brightness={} speed={}",
                new_rec[8] != 0,
                new_rec[9],
                new_rec[10]
            ));
        }
    }

    diff_per_key_summary(current, target, &mut summary);
    summary
}

fn build_wheel_target(
    current: &[u8],
    slots: &BTreeMap<WheelSlotIndex, WheelSlotSpec>,
) -> Result<(Vec<u8>, Vec<String>), ProfileError> {
    if current.len() != TableId::Wheel.size() {
        return Err(ProtocolError::InvalidPayloadSize {
            table: TableId::Wheel,
            expected: TableId::Wheel.size(),
            actual: current.len(),
        }
        .into());
    }

    let mut target = current.to_vec();
    for (&slot, spec) in slots {
        let off = slot.zero_based() * 4;
        if let Some(func) = spec.func {
            target[off] = func.id();
        }
        if let Some(color) = spec.color {
            target[off + 1..off + 4].copy_from_slice(&color.to_bytes());
        }
    }
    target[62..64].copy_from_slice(&TAIL_MAGIC);

    let mut summary = Vec::new();
    for slot in WheelSlotIndex::ALL {
        let off = slot.zero_based() * 4;
        let old_e = &current[off..off + 4];
        let new_e = &target[off..off + 4];
        if old_e != new_e {
            let old_f = WheelFunc::from_id(old_e[0])
                .map_or_else(|_| old_e[0].to_string(), |f| f.name().to_owned());
            let new_f = WheelFunc::from_id(new_e[0])
                .map_or_else(|_| new_e[0].to_string(), |f| f.name().to_owned());
            let old_c = Rgb::new(old_e[1], old_e[2], old_e[3]);
            let new_c = Rgb::new(new_e[1], new_e[2], new_e[3]);
            summary.push(format!(
                "slot {}: {old_f}({old_c}) -> {new_f}({new_c})",
                slot.one_based()
            ));
        }
    }
    if current[62..64] != target[62..64] {
        summary.push(format!(
            "tail: {:02x}{:02x} -> {:02x}{:02x}",
            current[62], current[63], target[62], target[63]
        ));
    }

    Ok((target, summary))
}

fn build_keymap_target(
    table: TableId,
    current: &[u8],
    layer: &LayerSpec,
) -> Result<(Vec<u8>, Vec<String>), ProfileError> {
    if current.len() != table.size() {
        return Err(ProtocolError::InvalidPayloadSize {
            table,
            expected: table.size(),
            actual: current.len(),
        }
        .into());
    }

    let mut target = current.to_vec();
    if layer.base == LayerBase::Default {
        target[..KEYMAP_SLOTS * 4].fill(0);
    }
    for (&slot, &binding) in &layer.bindings {
        let off = slot.as_usize() * 4;
        target[off..off + 4].copy_from_slice(&binding.encode());
    }
    target[638..640].copy_from_slice(&TAIL_MAGIC);

    let mut summary = Vec::new();
    for idx in 0..KEYMAP_SLOTS {
        let off = idx * 4;
        let old_e = [
            current[off],
            current[off + 1],
            current[off + 2],
            current[off + 3],
        ];
        let new_e = [
            target[off],
            target[off + 1],
            target[off + 2],
            target[off + 3],
        ];
        if old_e != new_e {
            let fallback = format!("slot{idx}");
            let label =
                KeySlot::new(idx as u8).map_or_else(|_| fallback.clone(), keymap::key_slot_label);
            let slot_desc = if label == fallback {
                label
            } else {
                format!("{label} (slot {idx})")
            };
            summary.push(format!(
                "{slot_desc}: {} -> {}",
                KeyBinding::decode(old_e).format_spec(),
                KeyBinding::decode(new_e).format_spec()
            ));
        }
    }
    if current[638..640] != target[638..640] {
        summary.push(format!(
            "tail: {:02x}{:02x} -> {:02x}{:02x}",
            current[638], current[639], target[638], target[639]
        ));
    }

    Ok((target, summary))
}

fn build_settings_target(
    current: &[u8],
    spec: &SettingsSpec,
) -> Result<(Vec<u8>, Vec<String>), ProfileError> {
    if current.len() != TableId::Settings.size() {
        return Err(ProtocolError::InvalidPayloadSize {
            table: TableId::Settings,
            expected: TableId::Settings.size(),
            actual: current.len(),
        }
        .into());
    }

    let mut target = current.to_vec();
    if let Some(raw_bytes) = &spec.raw_bytes {
        target[..62].copy_from_slice(raw_bytes);
    }
    for (&idx, &val) in &spec.byte_overrides {
        let i = usize::from(idx);
        if i >= 62 {
            return Err(ProfileError::Schema(format!(
                "settings.bytes index {idx} out of range (0..61)"
            )));
        }
        target[i] = val;
    }
    target[62..64].copy_from_slice(&TAIL_MAGIC);

    let mut summary = Vec::new();
    for idx in 0..62usize {
        if current[idx] != target[idx] {
            summary.push(format!(
                "byte[{idx}]: 0x{:02x} -> 0x{:02x}",
                current[idx], target[idx]
            ));
        }
    }
    if current[62..64] != target[62..64] {
        summary.push(format!(
            "tail: {:02x}{:02x} -> {:02x}{:02x}",
            current[62], current[63], target[62], target[63]
        ));
    }

    Ok((target, summary))
}

fn make_table_change(
    table: TableId,
    current: Vec<u8>,
    target: Vec<u8>,
    summary: Vec<String>,
) -> TableChange {
    let changed_bytes = current
        .iter()
        .zip(target.iter())
        .filter(|(a, b)| a != b)
        .count();
    TableChange {
        table,
        changed: changed_bytes > 0,
        changed_bytes,
        summary,
        current,
        target,
    }
}

/// Apply a [`Profile`] to an in-memory [`DeviceTables`] buffer and return the updated tables + diff plan.
pub fn apply_profile_to_tables(
    current: &DeviceTables,
    profile: &Profile,
) -> Result<(DeviceTables, ProfilePlan), ProfileError> {
    let mut updated = current.clone();
    let mut changes = Vec::new();

    if let Some(lighting) = &profile.lighting {
        let cur = current.lighting().to_vec();
        let (target, summary) = build_lighting_target(&cur, lighting)?;
        updated.set_table(TableId::Lighting, &target)?;
        changes.push(make_table_change(TableId::Lighting, cur, target, summary));
    }

    if let Some(wheel) = &profile.wheel {
        let cur = current.wheel().to_vec();
        let (target, summary) = build_wheel_target(&cur, wheel)?;
        updated.set_table(TableId::Wheel, &target)?;
        changes.push(make_table_change(TableId::Wheel, cur, target, summary));
    }

    if let Some(km) = &profile.keymap {
        if let Some(top) = &km.top {
            let cur = current.top().to_vec();
            let (target, summary) = build_keymap_target(TableId::Top, &cur, top)?;
            updated.set_table(TableId::Top, &target)?;
            changes.push(make_table_change(TableId::Top, cur, target, summary));
        }
        if let Some(fn_layer) = &km.fn_layer {
            let cur = current.fn_layer().to_vec();
            let (target, summary) = build_keymap_target(TableId::Fn, &cur, fn_layer)?;
            updated.set_table(TableId::Fn, &target)?;
            changes.push(make_table_change(TableId::Fn, cur, target, summary));
        }
    }

    if let Some(settings) = &profile.settings {
        let cur = current.settings().to_vec();
        let (target, summary) = build_settings_target(&cur, settings)?;
        updated.set_table(TableId::Settings, &target)?;
        changes.push(make_table_change(TableId::Settings, cur, target, summary));
    }

    Ok((
        updated,
        ProfilePlan {
            profile: profile.clone(),
            changes,
        },
    ))
}

/// Read only referenced tables from `dev` and build a diff-only [`ProfilePlan`].
pub fn plan_profile<D: TableDevice>(
    dev: &mut D,
    profile: &Profile,
) -> Result<ProfilePlan, ProfileError> {
    let mut changes = Vec::new();

    if let Some(lighting) = &profile.lighting {
        let cur = dev.read_table(TableId::Lighting)?;
        let (target, summary) = build_lighting_target(&cur, lighting)?;
        changes.push(make_table_change(TableId::Lighting, cur, target, summary));
    }

    if let Some(wheel) = &profile.wheel {
        let cur = dev.read_table(TableId::Wheel)?;
        let (target, summary) = build_wheel_target(&cur, wheel)?;
        changes.push(make_table_change(TableId::Wheel, cur, target, summary));
    }

    if let Some(km) = &profile.keymap {
        if let Some(top) = &km.top {
            let cur = dev.read_table(TableId::Top)?;
            let (target, summary) = build_keymap_target(TableId::Top, &cur, top)?;
            changes.push(make_table_change(TableId::Top, cur, target, summary));
        }
        if let Some(fn_layer) = &km.fn_layer {
            let cur = dev.read_table(TableId::Fn)?;
            let (target, summary) = build_keymap_target(TableId::Fn, &cur, fn_layer)?;
            changes.push(make_table_change(TableId::Fn, cur, target, summary));
        }
    }

    if let Some(settings) = &profile.settings {
        let cur = dev.read_table(TableId::Settings)?;
        let (target, summary) = build_settings_target(&cur, settings)?;
        changes.push(make_table_change(TableId::Settings, cur, target, summary));
    }

    Ok(ProfilePlan {
        profile: profile.clone(),
        changes,
    })
}

/// Plan and apply a [`Profile`] to `dev`, writing only tables whose bytes changed.
pub fn apply_profile<D: TableDevice>(
    dev: &mut D,
    profile: &Profile,
    opts: ApplyOptions,
) -> Result<(ProfilePlan, Vec<TableId>, Vec<TableId>), ProfileError> {
    let plan = plan_profile(dev, profile)?;
    let mut written = Vec::new();
    let mut skipped = Vec::new();

    // Pre-flight validate all target payloads that would be written before any device write.
    for change in &plan.changes {
        if change.changed || opts.force_all {
            let res = validation::validate_table(change.table, &change.target);
            if !res.valid {
                return Err(ProtocolError::ValidationFailed {
                    table: change.table,
                    errors: res.errors,
                }
                .into());
            }
        }
    }

    for change in &plan.changes {
        if !change.changed && !opts.force_all {
            skipped.push(change.table);
            continue;
        }
        if opts.dry_run {
            continue;
        }
        dev.write_table(change.table, &change.target, opts.verify_readback)?;
        written.push(change.table);
    }

    Ok((plan, written, skipped))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::protocol::MemoryDevice;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "c989m-core-profile-{tag}-{}-{}",
            std::process::id(),
            ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_example_profile_zero_changes_zero_writes() {
        let root = repo_root();
        let prof_path = root.join("examples").join("profile.toml");
        let backup_dir = root.join("backups");

        let profile = load_profile(&prof_path, None).unwrap();
        assert_eq!(
            profile.meta.as_ref().and_then(|m| m.name.as_deref()),
            Some("hyprland-f13-f20")
        );
        assert_eq!(
            profile.referenced_tables(),
            vec![TableId::Lighting, TableId::Wheel, TableId::Top]
        );

        let mut dev = MemoryDevice::from_backup_dir(&backup_dir).unwrap();
        let plan = plan_profile(&mut dev, &profile).unwrap();
        assert_eq!(
            dev.reads(),
            &[TableId::Lighting, TableId::Wheel, TableId::Top]
        );
        assert!(!plan.has_changes(), "unexpected diff: {:?}", plan.changes);
        assert_eq!(plan.tables_to_write().len(), 0);

        dev.clear_log();
        let (apply_plan, written, skipped) =
            apply_profile(&mut dev, &profile, ApplyOptions::default()).unwrap();
        assert!(!apply_plan.has_changes());
        assert_eq!(written, Vec::<TableId>::new());
        assert_eq!(
            skipped,
            vec![TableId::Lighting, TableId::Wheel, TableId::Top]
        );
        assert_eq!(dev.writes(), []);
    }

    #[test]
    fn export_reparse_replan_idempotent_toml_and_json() {
        let backup_dir = repo_root().join("backups");
        let mut dev = MemoryDevice::from_backup_dir(&backup_dir).unwrap();
        let tables = dev.tables().clone();

        let exported = export_profile(
            &tables,
            Some(ProfileMeta {
                name: Some("roundtrip-test".to_owned()),
                description: Some("Idempotency check".to_owned()),
            }),
            None,
        )
        .unwrap();
        // Settings in baseline backup are all zeros -> omitted by default
        assert!(exported.settings.is_none());

        for fmt in [ProfileFormat::Toml, ProfileFormat::Json] {
            let text = serialize_profile(&exported, fmt).unwrap();
            let reparsed = parse_profile_str(&text, fmt).unwrap();
            assert_eq!(reparsed, exported);

            dev.clear_log();
            let plan = plan_profile(&mut dev, &reparsed).unwrap();
            assert!(
                !plan.has_changes(),
                "expected 0 changes for {fmt:?}, got: {:?}",
                plan.changes
            );
            let (_, written, _) =
                apply_profile(&mut dev, &reparsed, ApplyOptions::default()).unwrap();
            assert_eq!(written, Vec::<TableId>::new());
            assert_eq!(dev.writes(), []);
        }
    }

    #[test]
    fn flat_shorthand_and_structured_keymap_and_rainbow_int_and_off() {
        let toml_text = r##"
[lighting]
mode = "volcano"
color = "#00ffcc"
brightness = 4
speed = 7
rainbow = 1

[lighting.per_key]
base = "#112233"
activate = false
keys = { slot39 = "off", slot58 = "#ff0000" }

[wheel.1]
func = 4
color = "#abcdef"

[keymap.top]
slot17 = "default"
slot35 = "blank"
"##;
        let prof = parse_profile_str(toml_text, ProfileFormat::Toml).unwrap();
        let lighting = prof.lighting.as_ref().unwrap();
        assert_eq!(lighting.mode, Some(LightMode::Volcano));
        assert_eq!(lighting.rainbow, Some(true));
        let pk = lighting.per_key.as_ref().unwrap();
        assert_eq!(pk.base, PerKeyBase::Fill(Rgb::new(0x11, 0x22, 0x33)));
        assert_eq!(pk.keys.get(&LedSlot::new(39).unwrap()), Some(&Rgb::OFF));
        assert_eq!(
            pk.keys.get(&LedSlot::new(58).unwrap()),
            Some(&Rgb::new(0xFF, 0x00, 0x00))
        );
        let wheel1 = prof
            .wheel
            .as_ref()
            .unwrap()
            .get(&WheelSlotIndex::from_one_based(1).unwrap())
            .unwrap();
        assert_eq!(wheel1.func, Some(WheelFunc::HorizontalScroll));

        let top = prof.keymap.as_ref().unwrap().top.as_ref().unwrap();
        assert_eq!(top.base, LayerBase::Keep);
        assert_eq!(
            top.bindings.get(&KeySlot::new(17).unwrap()),
            Some(&KeyBinding::Default)
        );
        assert_eq!(
            top.bindings.get(&KeySlot::new(35).unwrap()),
            Some(&KeyBinding::Blank)
        );
    }

    #[test]
    fn invalid_profiles_rejected_strictly() {
        let bad_json_cases = [
            r#"{"unknown_section": {}}"#,
            r#"{"meta": {"unknown": "x"}}"#,
            r#"{"meta": {"name": 123}}"#,
            r#"{"lighting": {"unknown": 1}}"#,
            r#"{"lighting": {"mode": "not_a_mode"}}"#,
            r#"{"lighting": {"mode": true}}"#,
            r##"{"lighting": {"color": "#12345"}}"##,
            r#"{"lighting": {"brightness": 7}}"#,
            r#"{"lighting": {"brightness": -1}}"#,
            r#"{"lighting": {"brightness": true}}"#,
            r#"{"lighting": {"speed": 10}}"#,
            r#"{"lighting": {"speed": false}}"#,
            r#"{"lighting": {"rainbow": 2}}"#,
            r#"{"lighting": {"rainbow": "yes"}}"#,
            r#"{"lighting": {"per_key": {"base": "invalid"}}}"#,
            r#"{"lighting": {"per_key": {"activate": "true"}}}"#,
            r#"{"lighting": {"per_key": {"brightness": 9}}}"#,
            r##"{"lighting": {"per_key": {"keys": {"slot999": "#ffffff"}}}}"##,
            r#"{"lighting": {"per_key": {"keys": {"slot39": "notacolor"}}}}"#,
            r#"{"wheel": {"0": {"func": "volume"}}}"#,
            r#"{"wheel": {"5": {"func": "volume"}}}"#,
            r#"{"wheel": {"1": {"func": 6}}}"#,
            r#"{"wheel": {"1": {"func": true}}}"#,
            r#"{"wheel": {"1": {"color": "xyz"}}}"#,
            r#"{"wheel": {"1": {"extra": 1}}}"#,
            r#"{"keymap": {"bottom": {}}}"#,
            r#"{"keymap": {"top": {"base": "clear"}}}"#,
            r#"{"keymap": {"top": {"base": "default", "slot17": "blank"}}}"#,
            r#"{"keymap": {"top": {"slot159": "blank"}}}"#,
            r#"{"settings": {"raw_hex": "001122"}}"#,
            r#"{"settings": {"bytes": {"62": 1}}}"#,
            r#"{"settings": {"bytes": {"-1": 1}}}"#,
            r#"{"settings": {"bytes": {"0": 256}}}"#,
            r#"{"settings": {"bytes": {"0": true}}}"#,
            r#"{"settings": {"extra": 1}}"#,
        ];

        for bad in bad_json_cases {
            assert!(
                parse_profile_str(bad, ProfileFormat::Json).is_err(),
                "expected invalid profile to be rejected: {bad}"
            );
        }
    }

    #[test]
    fn lighting_color_clears_rainbow_and_per_key_auto_activates() {
        let mut dev = MemoryDevice::demo();

        // Volcano preset 6 in backup has rainbow=1; setting color without rainbow clears it.
        let prof1 = parse_profile_str(
            r##"[lighting]
mode = "volcano"
color = "#00ffcc"
"##,
            ProfileFormat::Toml,
        )
        .unwrap();
        let (_, written, _) = apply_profile(&mut dev, &prof1, ApplyOptions::default()).unwrap();
        assert_eq!(written, vec![TableId::Lighting]);
        let data = dev.tables().lighting();
        assert_eq!(data[6 * 16], 0x07);
        assert_eq!(&data[6 * 16 + 1..6 * 16 + 4], &[0x00, 0xFF, 0xCC]);
        assert_eq!(data[6 * 16 + 8], 0);
        assert_eq!(&data[1088..1104], &data[6 * 16..7 * 16]);

        // Omitting mode with per_key auto-activates UserDefine (0x80) and preserves Static preset
        let static_before = dev.tables().lighting()[0..16].to_vec();
        let prof2 = parse_profile_str(
            r##"[lighting]
brightness = 4
[lighting.per_key]
base = "keep"
[lighting.per_key.keys]
slot0 = "#123456"
"##,
            ProfileFormat::Toml,
        )
        .unwrap();
        apply_profile(&mut dev, &prof2, ApplyOptions::default()).unwrap();
        let data = dev.tables().lighting();
        assert_eq!(data[1088], 0x80);
        assert_eq!(data[1088 + 9], 4);
        assert_eq!(&data[304..320], &data[1088..1104]);
        assert_eq!(&data[0..16], static_before.as_slice());
        assert_eq!(&data[512..516], &[0x80, 0x12, 0x34, 0x56]);
        assert_eq!(
            &data[512 + 39 * 4..512 + 39 * 4 + 4],
            &[0x80, 0xFF, 0xFF, 0xFF]
        );
    }

    #[test]
    fn settings_raw_hex_and_overrides_preserve_tail_magic() {
        let mut dev = MemoryDevice::demo();
        let hex = format!("{}0000", "01".repeat(62));
        let json =
            format!(r#"{{"settings": {{"raw_hex": "{hex}", "bytes": {{"0": 66, "0x3d": 153}}}}}}"#);
        let prof = parse_profile_str(&json, ProfileFormat::Json).unwrap();
        apply_profile(&mut dev, &prof, ApplyOptions::default()).unwrap();
        let st = dev.tables().settings();
        assert_eq!(st[0], 0x42);
        assert_eq!(st[1], 0x01);
        assert_eq!(st[61], 0x99);
        assert_eq!(&st[62..64], &TAIL_MAGIC);
    }

    #[test]
    fn profile_library_crud_and_atomic_save() {
        let dir = temp_dir("lib");
        let lib = ProfileLibrary::new(dir.clone());
        assert_eq!(lib.list().unwrap(), Vec::<ProfileEntry>::new());

        let prof = parse_profile_str(
            r##"[meta]
name = "My Work Profile"
description = "Clean setup"

[wheel.1]
func = "volume"
color = "#22d3ee"
"##,
            ProfileFormat::Toml,
        )
        .unwrap();

        let saved = lib
            .save("My Work Profile", &prof, ProfileFormat::Toml)
            .unwrap();
        assert!(saved.is_file());
        // No lingering temp files
        let file_count = fs::read_dir(&dir).unwrap().count();
        assert_eq!(file_count, 1);

        let entries = lib.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "My Work Profile");
        assert_eq!(entries[0].description.as_deref(), Some("Clean setup"));

        let loaded = lib.load(&saved).unwrap();
        assert_eq!(loaded, prof);

        let dup = lib.duplicate(&saved, "Gaming Copy").unwrap();
        assert!(dup.is_file());
        let dup_loaded = lib.load(&dup).unwrap();
        assert_eq!(
            dup_loaded.meta.as_ref().and_then(|m| m.name.as_deref()),
            Some("Gaming Copy")
        );

        let renamed = lib.rename(&dup, "Renamed Gaming").unwrap();
        assert!(renamed.is_file());
        assert!(!dup.exists());
        let ren_loaded = lib.load(&renamed).unwrap();
        assert_eq!(
            ren_loaded.meta.as_ref().and_then(|m| m.name.as_deref()),
            Some("Renamed Gaming")
        );

        // Path traversal rejected
        assert!(lib.save("../escape", &prof, ProfileFormat::Toml).is_err());

        lib.delete(&renamed).unwrap();
        assert!(!renamed.exists());
        assert_eq!(lib.list().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_resolved_slots_and_user_mode_export_roundtrip() {
        for dup_json in [
            r##"{"lighting": {"per_key": {"keys": {"W": "#ff0000", "39": "#00ff00"}}}}"##,
            r#"{"keymap": {"top": {"M1": "f13", "17": "f14"}}}"#,
            r#"{"wheel": {"1": {"func": "volume"}, "01": {"func": "task"}}}"#,
            r#"{"settings": {"bytes": {"0": 1, "0x0": 2}}}"#,
        ] {
            assert!(
                parse_profile_str(dup_json, ProfileFormat::Json).is_err(),
                "expected duplicate slot error for {dup_json}"
            );
        }

        let mut dev = MemoryDevice::demo();
        let setup = parse_profile_str(
            r##"[lighting]
brightness = 3
[lighting.per_key]
base = "clear"
[lighting.per_key.keys]
W = "#ff00aa"
10 = "#00ff11"

[wheel.4]
func = 4
color = "#abcdef"

[settings.bytes]
5 = 171
"##,
            ProfileFormat::Toml,
        )
        .unwrap();
        let (_, written, _) = apply_profile(&mut dev, &setup, ApplyOptions::default()).unwrap();
        assert_eq!(
            written,
            vec![TableId::Lighting, TableId::Wheel, TableId::Settings]
        );

        let exported = export_profile(dev.tables(), None, None).unwrap();
        assert!(exported.settings.is_some());
        assert_eq!(
            exported.lighting.as_ref().and_then(|l| l.mode),
            Some(LightMode::UserDefine)
        );
        assert_eq!(
            exported
                .lighting
                .as_ref()
                .and_then(|l| l.per_key.as_ref())
                .and_then(|pk| pk.activate),
            Some(true)
        );

        for fmt in [ProfileFormat::Toml, ProfileFormat::Json] {
            let text = serialize_profile(&exported, fmt).unwrap();
            let reparsed = parse_profile_str(&text, fmt).unwrap();
            dev.clear_log();
            let plan = plan_profile(&mut dev, &reparsed).unwrap();
            assert!(
                !plan.has_changes(),
                "unexpected diff for {fmt:?}: {:?}",
                plan.changes
            );
            let (_, written2, _) =
                apply_profile(&mut dev, &reparsed, ApplyOptions::default()).unwrap();
            assert_eq!(written2, Vec::<TableId>::new());
            assert_eq!(dev.writes(), []);
        }
    }

    #[test]
    fn exported_toml_and_json_validate_in_python_c989mctl() {
        let root = repo_root();
        let c989mctl = root.join("c989mctl");
        if !c989mctl.is_file() {
            return;
        }

        let dir = temp_dir("py-validate");
        let tables = DeviceTables::from_backup_dir(root.join("backups")).unwrap();
        let exported = export_profile(
            &tables,
            Some(ProfileMeta {
                name: Some("rust-exported-parity".to_owned()),
                description: Some("Cross-language parity check".to_owned()),
            }),
            None,
        )
        .unwrap();

        for (filename, fmt) in [
            ("exported.toml", ProfileFormat::Toml),
            ("exported.json", ProfileFormat::Json),
        ] {
            let out_path = dir.join(filename);
            save_profile(&out_path, &exported, Some(fmt)).unwrap();

            let output = std::process::Command::new(&c989mctl)
                .arg("profile")
                .arg("validate")
                .arg(&out_path)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "c989mctl profile validate failed for {filename}: stdout={stdout} stderr={stderr}"
            );
            assert!(
                stdout.contains("Valid profile 'rust-exported-parity'"),
                "unexpected stdout for {filename}: {stdout}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wire_mode_id_0x14_is_rejected_and_formatted_as_hex() {
        assert_eq!(format_mode_label(0x14), "0x14");
        assert_eq!(format_mode_label(0x80), "user");

        let mut corrupt_tables = DeviceTables::demo_baseline();
        corrupt_tables.lighting_mut()[1088] = 0x14;
        let prof = parse_profile_str("[lighting]\nbrightness = 4\n", ProfileFormat::Toml).unwrap();
        assert!(apply_profile_to_tables(&corrupt_tables, &prof).is_err());
    }

    #[test]
    fn wheel_modes_4_and_5_aliases_and_canonical_profile_roundtrip() {
        let toml_text = r##"
[wheel.1]
func = "horizontal-scroll"
color = "#11aa22"

[wheel.2]
func = "kb-brightness"
color = "#ff8800"

[wheel.3]
func = "func4"
color = "#00ccff"

[wheel.4]
func = "keyboard-backlight"
color = "#aa00ff"
"##;
        let prof = parse_profile_str(toml_text, ProfileFormat::Toml).unwrap();
        let wheel = prof.wheel.as_ref().unwrap();
        assert_eq!(
            wheel
                .get(&WheelSlotIndex::from_one_based(1).unwrap())
                .and_then(|s| s.func),
            Some(WheelFunc::HorizontalScroll)
        );
        assert_eq!(
            wheel
                .get(&WheelSlotIndex::from_one_based(2).unwrap())
                .and_then(|s| s.func),
            Some(WheelFunc::KeyboardBacklight)
        );
        assert_eq!(
            wheel
                .get(&WheelSlotIndex::from_one_based(3).unwrap())
                .and_then(|s| s.func),
            Some(WheelFunc::HorizontalScroll)
        );
        assert_eq!(
            wheel
                .get(&WheelSlotIndex::from_one_based(4).unwrap())
                .and_then(|s| s.func),
            Some(WheelFunc::KeyboardBacklight)
        );

        let mut dev = MemoryDevice::demo();
        let (_, written, _) = apply_profile(&mut dev, &prof, ApplyOptions::default()).unwrap();
        assert_eq!(written, vec![TableId::Wheel]);

        let exported = export_profile(dev.tables(), None, Some(&[TableId::Wheel])).unwrap();
        for fmt in [ProfileFormat::Toml, ProfileFormat::Json] {
            let text = serialize_profile(&exported, fmt).unwrap();
            assert!(
                text.contains("hscroll"),
                "missing hscroll in {fmt:?}: {text}"
            );
            assert!(
                text.contains("backlight"),
                "missing backlight in {fmt:?}: {text}"
            );
            let reparsed = parse_profile_str(&text, fmt).unwrap();
            assert_eq!(reparsed, exported);
            dev.clear_log();
            let plan = plan_profile(&mut dev, &reparsed).unwrap();
            assert!(!plan.has_changes(), "unexpected diff for {fmt:?}: {plan:?}");
        }
    }

    #[test]
    fn profile_library_enforces_root_containment_save_collision_and_canonical_rename() {
        let dir = temp_dir("lib-containment");
        let outside_dir = temp_dir("lib-outside");
        let lib = ProfileLibrary::new(dir.clone());

        let prof = parse_profile_str(
            r##"[meta]
name = "Work"
[wheel.1]
func = "volume"
color = "#22d3ee"
"##,
            ProfileFormat::Toml,
        )
        .unwrap();

        let saved = lib.save("Work", &prof, ProfileFormat::Toml).unwrap();
        assert!(saved.is_file());

        // Stem collision ("Work" vs "Work!") must error rather than silently clobbering
        assert!(lib.save("Work!", &prof, ProfileFormat::Toml).is_err());

        // Canonical rename via non-canonical path ("./Work.toml") to same stem succeeds without deleting
        let non_canonical_src = dir.join(".").join("Work.toml");
        let renamed_same = lib.rename(&non_canonical_src, "Work!").unwrap();
        assert!(renamed_same.is_file());
        let loaded = lib.load(&renamed_same).unwrap();
        assert_eq!(
            loaded.meta.as_ref().and_then(|m| m.name.as_deref()),
            Some("Work!")
        );

        // Outside file cannot be loaded, overwritten, duplicated, renamed, or deleted via ProfileLibrary
        let outside_file = outside_dir.join("victim.toml");
        save_profile(&outside_file, &prof, Some(ProfileFormat::Toml)).unwrap();

        assert!(!lib.contains_path(&outside_file));
        assert!(lib.contains_path(&renamed_same));
        assert!(lib.load(&outside_file).is_err());
        assert!(lib.save_overwrite(&outside_file, &prof).is_err());
        assert!(lib.duplicate(&outside_file, "stolen").is_err());
        assert!(lib.rename(&outside_file, "moved").is_err());
        assert!(lib.delete(&outside_file).is_err());
        assert!(outside_file.is_file(), "outside file must not be deleted");

        // save_overwrite updates an existing library file in place; save_unique auto-suffixes collisions
        let updated_prof = parse_profile_str(
            r##"[meta]
name = "Work!"
description = "Updated description"
[wheel.1]
func = "brightness"
color = "#e040fb"
"##,
            ProfileFormat::Toml,
        )
        .unwrap();
        let overwritten = lib.save_overwrite(&renamed_same, &updated_prof).unwrap();
        assert_eq!(overwritten, fs::canonicalize(&renamed_same).unwrap());
        let reloaded = lib.load(&overwritten).unwrap();
        assert_eq!(
            reloaded
                .meta
                .as_ref()
                .and_then(|m| m.description.as_deref()),
            Some("Updated description")
        );

        let copy1 = lib
            .save_unique("Work", &updated_prof, ProfileFormat::Toml)
            .unwrap();
        assert_eq!(
            copy1.file_name().and_then(|n| n.to_str()),
            Some("Work-2.toml")
        );
        let copy2 = lib
            .save_unique("Work", &updated_prof, ProfileFormat::Toml)
            .unwrap();
        assert_eq!(
            copy2.file_name().and_then(|n| n.to_str()),
            Some("Work-3.toml")
        );

        // Symlink inside root pointing outside root must also be rejected
        #[cfg(unix)]
        {
            let escape_link = dir.join("escape.toml");
            std::os::unix::fs::symlink(&outside_file, &escape_link).unwrap();
            assert!(lib.load(&escape_link).is_err());
            assert!(lib.duplicate(&escape_link, "copied").is_err());
            assert!(lib.rename(&escape_link, "renamed").is_err());
            assert!(lib.delete(&escape_link).is_err());
            assert!(outside_file.is_file());
        }

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn toml_datetime_and_double_sign_integers_are_rejected() {
        // TOML unquoted date must fail with typed schema error (not coerced to Str)
        let err =
            parse_profile_str("[meta]\nname = 2026-12-18\n", ProfileFormat::Toml).unwrap_err();
        assert!(
            err.to_string().contains("datetime"),
            "expected datetime type error, got: {err}"
        );

        // Double-sign and malformed prefixed integers rejected
        for bad in [
            "--3", "-+1", "+-1", "++2", "0x+5", "0x-5", "0b+1", "0o-7", "0x", "1_0",
        ] {
            assert!(
                parse_int_auto_radix(bad).is_err(),
                "expected '{bad}' to be rejected by parse_int_auto_radix"
            );
        }
        assert_eq!(parse_int_auto_radix("0x3d").unwrap(), 0x3d);
        assert_eq!(parse_int_auto_radix("-0x10").unwrap(), -16);
        assert_eq!(parse_int_auto_radix("+5").unwrap(), 5);
    }
}
