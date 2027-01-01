//! Built-in 10-band graphic & parametric equalizer model, built-in presets,
//! per-device preset bindings, and AutoEQ EqualizerAPO `.txt` parser.

use crate::i18n::{n_, t, tf, tr};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

pub const STANDARD_10_FREQS: [f64; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const STANDARD_GRAPHIC_Q: f64 = 1.41;
pub const DEFAULT_SHELF_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
pub const MIN_PREAMP_DB: f64 = -24.0;
pub const MAX_PREAMP_DB: f64 = 12.0;
pub const MIN_BAND_GAIN_DB: f64 = -24.0;
pub const MAX_BAND_GAIN_DB: f64 = 24.0;
pub const GRAPHIC_SLIDER_MIN_DB: f64 = -12.0;
pub const GRAPHIC_SLIDER_MAX_DB: f64 = 12.0;
pub const MAX_AUTOEQ_BYTES: usize = 256 * 1024;
pub const MAX_EQ_BANDS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EqFilterKind {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
}

impl EqFilterKind {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Peaking => "peaking",
            Self::LowShelf => "lowshelf",
            Self::HighShelf => "highshelf",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Peaking => "PK",
            Self::LowShelf => "LS",
            Self::HighShelf => "HS",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqBand {
    pub enabled: bool,
    pub kind: EqFilterKind,
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: EqFilterKind::Peaking,
            freq: 1000.0,
            gain_db: 0.0,
            q: STANDARD_GRAPHIC_Q,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqPreset {
    pub id: String,
    pub name: String,
    pub preamp_db: f64,
    pub bands: Vec<EqBand>,
    pub builtin: bool,
}

impl Default for EqPreset {
    fn default() -> Self {
        Self {
            id: "flat".into(),
            name: n_("Плоский").into(),
            preamp_db: 0.0,
            bands: standard_10_bands([0.0; 10]),
            builtin: true,
        }
    }
}

impl EqPreset {
    pub fn display_name(&self) -> String {
        if self.builtin {
            tr(&self.name).to_owned()
        } else {
            self.name.clone()
        }
    }
}

pub fn standard_10_bands(gains: [f64; 10]) -> Vec<EqBand> {
    STANDARD_10_FREQS
        .into_iter()
        .zip(gains)
        .map(|(freq, gain_db)| EqBand {
            enabled: true,
            kind: EqFilterKind::Peaking,
            freq,
            gain_db,
            q: STANDARD_GRAPHIC_Q,
        })
        .collect()
}

pub fn builtin_presets() -> Vec<EqPreset> {
    let specs: [(&str, &str, f64, [f64; 10]); 8] = [
        ("flat", n_("Плоский"), 0.0, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("bass-boost", n_("Усиление баса"), -3.0, [5.5, 4.5, 3.0, 1.5, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0]),
        ("vocal", n_("Вокал"), -2.0, [-1.5, -1.0, 0.0, 1.5, 3.0, 3.5, 3.0, 1.5, 0.0, -1.0]),
        ("acoustic", n_("Акустика"), -1.5, [2.0, 1.5, 1.0, 0.5, 1.0, 1.0, 2.0, 2.5, 2.0, 1.0]),
        ("electronic", n_("Электроника"), -3.0, [4.5, 3.5, 1.0, -1.0, -1.5, 0.5, 1.5, 3.0, 4.0, 3.5]),
        ("rock", n_("Рок"), -2.5, [4.0, 3.0, 1.5, -0.5, -1.0, 0.5, 2.0, 3.0, 3.5, 3.0]),
        ("classical", n_("Классика"), -1.5, [2.5, 1.5, 0.5, 0.0, -0.5, -0.5, 0.0, 1.5, 2.5, 3.0]),
        ("treble-boost", n_("Высокие частоты"), -2.5, [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 3.5, 4.5, 5.0]),
    ];
    specs
        .into_iter()
        .map(|(id, name, preamp_db, gains)| EqPreset {
            id: id.into(),
            name: name.into(),
            preamp_db,
            bands: standard_10_bands(gains),
            builtin: true,
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqSettings {
    pub night:bool,
    pub enabled: bool,
    pub active_preset: String,
    pub preamp_db: f64,
    pub bands: Vec<EqBand>,
    pub custom_presets: Vec<EqPreset>,
    /// Maps audio device ID -> preset ID so switching outputs auto-loads its profile.
    pub device_presets: BTreeMap<String, String>,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            night:false,
            active_preset: "flat".into(),
            preamp_db: 0.0,
            bands: standard_10_bands([0.0; 10]),
            custom_presets: Vec::new(),
            device_presets: BTreeMap::new(),
        }
    }
}

impl EqSettings {
    pub fn ensure_valid(&mut self) {
        self.preamp_db = if self.preamp_db.is_finite() {
            self.preamp_db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB)
        } else {
            0.0
        };
        if self.bands.is_empty() {
            self.bands = standard_10_bands([0.0; 10]);
        }
        self.bands.truncate(MAX_EQ_BANDS);
        for band in &mut self.bands {
            if !band.gain_db.is_finite() {
                band.gain_db = 0.0;
            }
            band.gain_db = band.gain_db.clamp(MIN_BAND_GAIN_DB, MAX_BAND_GAIN_DB);
            if !band.freq.is_finite() || band.freq < 10.0 {
                band.freq = 1000.0;
                band.enabled = false;
            } else {
                band.freq = band.freq.min(96_000.0);
            }
            if !band.q.is_finite() || band.q < 0.1 {
                band.q = match band.kind {
                    EqFilterKind::Peaking => STANDARD_GRAPHIC_Q,
                    EqFilterKind::LowShelf | EqFilterKind::HighShelf => DEFAULT_SHELF_Q,
                };
            } else {
                band.q = band.q.min(20.0);
            }
        }
    }

    pub fn all_presets(&self) -> Vec<EqPreset> {
        let mut list = builtin_presets();
        list.extend(self.custom_presets.iter().cloned());
        list
    }

    pub fn find_preset(&self, id: &str) -> Option<EqPreset> {
        builtin_presets()
            .into_iter()
            .find(|preset| preset.id == id)
            .or_else(|| self.custom_presets.iter().find(|preset| preset.id == id).cloned())
    }

    pub fn is_standard_10_band(&self) -> bool {
        self.bands.len() == STANDARD_10_FREQS.len()
            && self.bands.iter().zip(STANDARD_10_FREQS).all(|(band, freq)| {
                band.kind == EqFilterKind::Peaking && (band.freq - freq).abs() < 0.5
            })
    }

    pub fn apply_preset(&mut self, id: &str) -> bool {
        let Some(preset) = self.find_preset(id) else {
            return false;
        };
        self.active_preset = preset.id;
        self.preamp_db = preset.preamp_db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB);
        self.bands = preset.bands;
        self.ensure_valid();
        true
    }

    pub fn reset_flat(&mut self) {
        self.active_preset = "flat".into();
        self.preamp_db = 0.0;
        self.bands = standard_10_bands([0.0; 10]);
    }

    pub fn set_preamp(&mut self, db: f64) {
        self.preamp_db = db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB);
        self.active_preset = "custom".into();
    }

    pub fn set_band_gain(&mut self, index: usize, db: f64) {
        if let Some(band) = self.bands.get_mut(index) {
            band.gain_db = db.clamp(MIN_BAND_GAIN_DB, MAX_BAND_GAIN_DB);
            self.active_preset = "custom".into();
        }
    }

    pub fn toggle_band(&mut self, index: usize) {
        if let Some(band) = self.bands.get_mut(index) {
            band.enabled = !band.enabled;
            self.active_preset = "custom".into();
        }
    }

    /// Saves the current EQ curve as a custom preset (updating if the same name already exists).
    pub fn save_custom_preset(&mut self, raw_name: &str) -> Option<String> {
        let name = raw_name.trim();
        if name.is_empty() {
            return None;
        }
        let name = name.chars().take(64).collect::<String>();
        if let Some(existing) = self
            .custom_presets
            .iter_mut()
            .find(|preset| preset.name.eq_ignore_ascii_case(&name))
        {
            existing.name = name;
            existing.preamp_db = self.preamp_db;
            existing.bands = self.bands.clone();
            let id = existing.id.clone();
            self.active_preset = id.clone();
            return Some(id);
        }
        let id = self.next_custom_id(&name);
        self.custom_presets.push(EqPreset {
            id: id.clone(),
            name,
            preamp_db: self.preamp_db,
            bands: self.bands.clone(),
            builtin: false,
        });
        self.active_preset = id.clone();
        Some(id)
    }

    fn next_custom_id(&self, name: &str) -> String {
        let slug: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-');
        let base = if slug.is_empty() {
            "custom-preset".to_owned()
        } else {
            format!("custom-{slug}")
        };
        if self.find_preset(&base).is_none() {
            return base;
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{base}-{n}");
            if self.find_preset(&candidate).is_none() {
                return candidate;
            }
            n += 1;
        }
    }

    pub fn delete_custom_preset(&mut self, id: &str) -> bool {
        let before = self.custom_presets.len();
        self.custom_presets.retain(|preset| preset.id != id);
        if self.custom_presets.len() == before {
            return false;
        }
        self.device_presets.retain(|_, preset_id| preset_id != id);
        if self.active_preset == id {
            self.active_preset = "custom".into();
        }
        true
    }

    pub fn import_autoeq(&mut self, name_hint: &str, text: &str) -> Result<EqPreset, AutoEqError> {
        let profile = parse_autoeq(text)?;
        let name = if name_hint.trim().is_empty() {
            suggest_autoeq_name(text, None)
        } else {
            name_hint.trim().to_owned()
        };
        self.preamp_db = profile.preamp_db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB);
        self.bands = profile.bands;
        self.enabled = true;
        self.ensure_valid();
        let id = self
            .save_custom_preset(&name)
            .unwrap_or_else(|| "custom".into());
        Ok(self.find_preset(&id).unwrap_or(EqPreset {
            id,
            name,
            preamp_db: self.preamp_db,
            bands: self.bands.clone(),
            builtin: false,
        }))
    }

    pub fn bind_device(&mut self, device_id: &str, preset_id: &str) -> bool {
        let device_id = normalize_device_key(device_id);
        if self.find_preset(preset_id).is_none() {
            return false;
        }
        self.device_presets.insert(device_id, preset_id.to_owned());
        true
    }

    pub fn unbind_device(&mut self, device_id: &str) -> bool {
        let device_id = normalize_device_key(device_id);
        self.device_presets.remove(&device_id).is_some()
    }

    pub fn bound_preset_for(&self, device_id: &str) -> Option<&str> {
        let device_id = normalize_device_key(device_id);
        self.device_presets.get(&device_id).map(String::as_str)
    }

    /// Applies the preset bound to `device_id`, if any, returning its display name.
    pub fn apply_device_binding(&mut self, device_id: &str) -> Option<String> {
        let preset_id = self.bound_preset_for(device_id)?.to_owned();
        let preset = self.find_preset(&preset_id)?;
        let display = preset.display_name();
        if self.apply_preset(&preset_id) {
            Some(display)
        } else {
            None
        }
    }

    /// Serializes the active equalizer state into the Native Core `equalizer` RPC payload.
    pub fn to_wire_json(&self) -> serde_json::Value {
        let bands: Vec<serde_json::Value> = self
            .bands
            .iter()
            .take(MAX_EQ_BANDS)
            .map(|band| {
                json!({
                    "enabled": band.enabled,
                    "type": band.kind.wire(),
                    "freq": band.freq,
                    "gainDb": band.gain_db,
                    "q": band.q,
                })
            })
            .collect();
        json!({
            "night":self.night,
            "enabled": self.enabled,
            "preampDb": self.preamp_db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB),
            "bands": bands,
        })
    }
}

fn normalize_device_key(device_id: &str) -> String {
    let trimmed = device_id.trim();
    if trimmed.is_empty() {
        "default".into()
    } else {
        trimmed.to_owned()
    }
}

pub fn format_freq(freq: f64) -> String {
    if freq >= 1000.0 {
        let khz = freq / 1000.0;
        if (khz - khz.round()).abs() < 0.05 {
            tf("{} кГц", &[&(khz.round() as u32)])
        } else {
            tf("{} кГц", &[&format!("{khz:.1}")])
        }
    } else if (freq - freq.round()).abs() < 0.05 {
        tf("{} Гц", &[&(freq.round() as u32)])
    } else {
        tf("{} Гц", &[&format!("{freq:.1}")])
    }
}

pub fn format_db(db: f64) -> String {
    let normalized = if db.abs() < 0.05 { 0.0 } else { db };
    tf("{} дБ", &[&format!("{normalized:+.1}")])
}

/// Parsed AutoEQ EqualizerAPO `.txt` profile.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoEqProfile {
    pub preamp_db: f64,
    pub bands: Vec<EqBand>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoEqErrorKind {
    Empty,
    TooLarge,
    TooManyBands,
    InvalidPreamp,
    InvalidFilter,
    NoFilters,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoEqError {
    pub line: usize,
    pub kind: AutoEqErrorKind,
}

impl AutoEqError {
    pub fn message(&self) -> String {
        match self.kind {
            AutoEqErrorKind::Empty => t("Профиль AutoEQ пуст.").to_owned(),
            AutoEqErrorKind::TooLarge => t("Файл профиля AutoEQ слишком большой.").to_owned(),
            AutoEqErrorKind::TooManyBands => {
                t("В профиле AutoEQ слишком много фильтров (максимум 64).").to_owned()
            }
            AutoEqErrorKind::InvalidPreamp => {
                tf("Некорректная строка Preamp (строка {}).", &[&self.line])
            }
            AutoEqErrorKind::InvalidFilter => {
                tf("Некорректная строка фильтра AutoEQ (строка {}).", &[&self.line])
            }
            AutoEqErrorKind::NoFilters => {
                t("В тексте не найдено ни одного фильтра формата AutoEQ / EqualizerAPO.").to_owned()
            }
        }
    }
}

fn parse_number(token: &str) -> Option<f64> {
    let cleaned = token.trim().replace(',', ".");
    let value: f64 = cleaned.parse().ok()?;
    value.is_finite().then_some(value)
}

/// Parses an EqualizerAPO / AutoEQ parametric profile `.txt`.
///
/// Supports `Preamp: -6.2 dB` and
/// `Filter N: ON|OFF PK|LS|HS|LSC|HSC Fc 105 Hz Gain 4.5 dB Q 0.70`,
/// tolerating comments (`#`), Windows/Unix newlines, extra whitespace,
/// comma or dot decimals, and missing `Q` defaults.
pub fn parse_autoeq(input: &str) -> Result<AutoEqProfile, AutoEqError> {
    if input.len() > MAX_AUTOEQ_BYTES {
        return Err(AutoEqError {
            line: 1,
            kind: AutoEqErrorKind::TooLarge,
        });
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    if text.trim().is_empty() {
        return Err(AutoEqError {
            line: 1,
            kind: AutoEqErrorKind::Empty,
        });
    }

    let mut preamp_db = 0.0;
    let mut bands = Vec::new();

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        // Strip inline or full-line `#` comments.
        let without_comment = raw_line.split('#').next().unwrap_or("").trim();
        if without_comment.is_empty() {
            continue;
        }
        let Some((head, rest)) = without_comment.split_once(':') else {
            return Err(AutoEqError {
                line: line_no,
                kind: AutoEqErrorKind::InvalidFilter,
            });
        };
        let head_trim = head.trim();
        let rest_trim = rest.trim();

        if head_trim.eq_ignore_ascii_case("preamp") {
            let mut tokens = rest_trim.split_whitespace();
            let Some(num_tok) = tokens.next() else {
                return Err(AutoEqError {
                    line: line_no,
                    kind: AutoEqErrorKind::InvalidPreamp,
                });
            };
            let Some(val) = parse_number(num_tok) else {
                return Err(AutoEqError {
                    line: line_no,
                    kind: AutoEqErrorKind::InvalidPreamp,
                });
            };
            if let Some(unit) = tokens.next()
                && !unit.eq_ignore_ascii_case("db")
            {
                return Err(AutoEqError {
                    line: line_no,
                    kind: AutoEqErrorKind::InvalidPreamp,
                });
            }
            if tokens.next().is_some() || !(-48.0..=24.0).contains(&val) {
                return Err(AutoEqError {
                    line: line_no,
                    kind: AutoEqErrorKind::InvalidPreamp,
                });
            }
            preamp_db = val.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB);
            continue;
        }

        // Expect `Filter` or `Filter <N>`.
        let mut head_parts = head_trim.split_whitespace();
        let is_filter = head_parts
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("filter"));
        if !is_filter {
            return Err(AutoEqError {
                line: line_no,
                kind: AutoEqErrorKind::InvalidFilter,
            });
        }
        if let Some(num) = head_parts.next()
            && (!num.bytes().all(|b| b.is_ascii_digit()) || head_parts.next().is_some())
        {
            return Err(AutoEqError {
                line: line_no,
                kind: AutoEqErrorKind::InvalidFilter,
            });
        }

        if let Some(band) = parse_filter_body(rest_trim, line_no)? {
            if bands.len() >= MAX_EQ_BANDS {
                return Err(AutoEqError {
                    line: line_no,
                    kind: AutoEqErrorKind::TooManyBands,
                });
            }
            bands.push(band);
        }
    }

    if bands.is_empty() {
        return Err(AutoEqError {
            line: 1,
            kind: AutoEqErrorKind::NoFilters,
        });
    }

    Ok(AutoEqProfile { preamp_db, bands })
}

fn parse_filter_body(body: &str, line_no: usize) -> Result<Option<EqBand>, AutoEqError> {
    let err = || AutoEqError {
        line: line_no,
        kind: AutoEqErrorKind::InvalidFilter,
    };
    let tokens: Vec<&str> = body.split_whitespace().collect();
    if tokens.len() < 2 {
        return Err(err());
    }
    let enabled = if tokens[0].eq_ignore_ascii_case("on") {
        true
    } else if tokens[0].eq_ignore_ascii_case("off") {
        false
    } else {
        return Err(err());
    };

    if !enabled && tokens[1].eq_ignore_ascii_case("none") {
        // EqualizerAPO placeholder for disabled slot (`Filter 7: OFF None`).
        return Ok(None);
    }

    let kind = match tokens[1].to_ascii_uppercase().as_str() {
        "PK" | "PEAKING" => EqFilterKind::Peaking,
        "LS" | "LSC" | "LSQ" | "LOWSHELF" => EqFilterKind::LowShelf,
        "HS" | "HSC" | "HSQ" | "HIGHSHELF" => EqFilterKind::HighShelf,
        _ => return Err(err()),
    };

    let mut freq: Option<f64> = None;
    let mut gain_db: Option<f64> = None;
    let mut q: Option<f64> = None;

    let mut i = 2;
    while i < tokens.len() {
        let key = tokens[i];
        if key.eq_ignore_ascii_case("fc") {
            let val = tokens.get(i + 1).and_then(|t| parse_number(t)).ok_or_else(err)?;
            freq = Some(val);
            i += 2;
            if tokens.get(i).is_some_and(|u| u.eq_ignore_ascii_case("hz")) {
                i += 1;
            }
        } else if key.eq_ignore_ascii_case("gain") {
            let val = tokens.get(i + 1).and_then(|t| parse_number(t)).ok_or_else(err)?;
            gain_db = Some(val);
            i += 2;
            if tokens.get(i).is_some_and(|u| u.eq_ignore_ascii_case("db")) {
                i += 1;
            }
        } else if key.eq_ignore_ascii_case("q") {
            let val = tokens.get(i + 1).and_then(|t| parse_number(t)).ok_or_else(err)?;
            q = Some(val);
            i += 2;
        } else {
            return Err(err());
        }
    }

    let freq = freq.ok_or_else(err)?;
    let gain_db = gain_db.ok_or_else(err)?;
    let default_q = match kind {
        EqFilterKind::Peaking => STANDARD_GRAPHIC_Q,
        EqFilterKind::LowShelf | EqFilterKind::HighShelf => DEFAULT_SHELF_Q,
    };
    let q_val = match q {
        Some(v) if !enabled && v == 0.0 => default_q,
        Some(v) => v,
        None => default_q,
    };

    if enabled {
        if !(10.0..=96_000.0).contains(&freq)
            || !(-30.0..=30.0).contains(&gain_db)
            || !(0.1..=20.0).contains(&q_val)
        {
            return Err(err());
        }
    } else if freq < 0.0 || freq > 96_000.0 || !(-30.0..=30.0).contains(&gain_db) || !(0.0..=20.0).contains(&q_val) {
        return Err(err());
    }

    Ok(Some(EqBand {
        enabled,
        kind,
        freq: if enabled { freq } else { freq.max(10.0) },
        gain_db: gain_db.clamp(MIN_BAND_GAIN_DB, MAX_BAND_GAIN_DB),
        q: q_val.clamp(0.1, 20.0),
    }))
}

/// Derives a friendly preset name from an AutoEQ filename or leading `#` comment.
pub fn suggest_autoeq_name(text: &str, filename: Option<&str>) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if let Some(name) = filename {
        let stem = std::path::Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(name)
            .trim();
        let cleaned = stem
            .trim_end_matches("ParametricEQ")
            .trim_end_matches("GraphicEQ")
            .trim_end_matches("AutoEQ")
            .trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_');
        if !cleaned.is_empty() {
            return cleaned.chars().take(64).collect();
        }
    }
    for line in text.lines().take(5) {
        let trimmed = line.trim();
        if let Some(comment) = trimmed.strip_prefix('#') {
            let cleaned = comment.trim();
            if !cleaned.is_empty() {
                return cleaned.chars().take(64).collect();
            }
        }
    }
    "AutoEQ".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_oratory1990_and_crinacle_autoeq_profiles() {
        let profile = "\u{feff}# Sennheiser HD 650 (Oratory1990)\r\n\
            Preamp: -6.2 dB\r\n\
            Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.71\r\n\
            Filter 2: ON PK Fc 210 Hz Gain -1.8 dB Q 1.20 # mud cut\r\n\
            Filter 3: ON HSC Fc 10000 Hz Gain 2.0 dB Q 0.70\r\n\
            Filter 4: OFF PK Fc 4000 Hz Gain 1.2 dB Q 2.00\r\n\
            Filter 5: OFF None\r\n";

        let parsed = parse_autoeq(profile).unwrap();
        assert!((parsed.preamp_db - (-6.2)).abs() < 1e-6);
        assert_eq!(parsed.bands.len(), 4);
        assert_eq!(parsed.bands[0].kind, EqFilterKind::LowShelf);
        assert!(parsed.bands[0].enabled);
        assert!((parsed.bands[0].freq - 105.0).abs() < 1e-6);
        assert!((parsed.bands[0].gain_db - 5.5).abs() < 1e-6);
        assert!((parsed.bands[0].q - 0.71).abs() < 1e-6);

        assert_eq!(parsed.bands[1].kind, EqFilterKind::Peaking);
        assert!((parsed.bands[1].gain_db - (-1.8)).abs() < 1e-6);

        assert_eq!(parsed.bands[2].kind, EqFilterKind::HighShelf);
        assert!((parsed.bands[2].freq - 10_000.0).abs() < 1e-6);

        assert!(!parsed.bands[3].enabled);
        assert_eq!(
            suggest_autoeq_name(profile, None),
            "Sennheiser HD 650 (Oratory1990)"
        );
        assert_eq!(
            suggest_autoeq_name(profile, Some("Sony WH-1000XM4 ParametricEQ.txt")),
            "Sony WH-1000XM4"
        );
    }

    #[test]
    fn parses_comma_decimals_extra_spaces_and_missing_q_defaults() {
        let profile = "   Preamp:   -4,5   dB  \n\
            Filter   1:   ON   LS   Fc   80,5   Hz   Gain   3,2   dB\n\
            Filter 2: ON PK Fc 1000 Hz Gain -2,0 dB\n\
            Filter 3: ON HS Fc 8000 Hz Gain +1,5 dB\n";

        let parsed = parse_autoeq(profile).unwrap();
        assert!((parsed.preamp_db - (-4.5)).abs() < 1e-6);
        assert_eq!(parsed.bands.len(), 3);
        assert!((parsed.bands[0].freq - 80.5).abs() < 1e-6);
        assert!((parsed.bands[0].q - DEFAULT_SHELF_Q).abs() < 1e-4);
        assert!((parsed.bands[1].q - STANDARD_GRAPHIC_Q).abs() < 1e-4);
        assert_eq!(parsed.bands[2].kind, EqFilterKind::HighShelf);
        assert!((parsed.bands[2].gain_db - 1.5).abs() < 1e-6);
    }

    #[test]
    fn rejects_malformed_autoeq_with_structured_errors() {
        assert_eq!(
            parse_autoeq("   \n# comment only\n").unwrap_err().kind,
            AutoEqErrorKind::NoFilters
        );
        assert_eq!(parse_autoeq("   ").unwrap_err().kind, AutoEqErrorKind::Empty);
        assert_eq!(
            parse_autoeq("Preamp: banana dB\nFilter 1: ON PK Fc 1000 Hz Gain 2 dB Q 1\n")
                .unwrap_err(),
            AutoEqError {
                line: 1,
                kind: AutoEqErrorKind::InvalidPreamp,
            }
        );
        assert_eq!(
            parse_autoeq("Filter 1: ON BP Fc 1000 Hz Gain 2 dB Q 1\n").unwrap_err(),
            AutoEqError {
                line: 1,
                kind: AutoEqErrorKind::InvalidFilter,
            }
        );
        assert_eq!(
            parse_autoeq("Filter 1: ON PK Fc 2 Hz Gain 2 dB Q 1\n").unwrap_err(),
            AutoEqError {
                line: 1,
                kind: AutoEqErrorKind::InvalidFilter,
            }
        );
        assert_eq!(
            parse_autoeq("Not a valid directive\n").unwrap_err(),
            AutoEqError {
                line: 1,
                kind: AutoEqErrorKind::InvalidFilter,
            }
        );
    }

    #[test]
    fn builtin_presets_and_device_bindings_round_trip() {
        let builtins = builtin_presets();
        assert_eq!(builtins.len(), 8);
        assert_eq!(builtins[0].id, "flat");
        assert!(builtins.iter().all(|p| p.bands.len() == 10 && p.builtin));

        let mut eq = EqSettings::default();
        assert!(eq.is_standard_10_band());
        assert!(eq.apply_preset("bass-boost"));
        assert_eq!(eq.active_preset, "bass-boost");
        assert!(eq.bands[0].gain_db > 4.0);

        let autoeq = "Preamp: -5.0 dB\nFilter 1: ON LSC Fc 105 Hz Gain 4.5 dB Q 0.70\nFilter 2: ON PK Fc 3200 Hz Gain -3.0 dB Q 2.1\n";
        let imported = eq.import_autoeq("HD 600", autoeq).unwrap();
        assert!(eq.enabled);
        assert!(!eq.is_standard_10_band());
        assert_eq!(imported.name, "HD 600");

        assert!(eq.bind_device("usb-dac-1", &imported.id));
        assert!(eq.bind_device("speakers-1", "rock"));

        // Serialize & deserialize round-trip preserves presets and bindings.
        let json = serde_json::to_string(&eq).unwrap();
        let mut restored: EqSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, eq);

        // Switching devices auto-applies bound presets.
        assert!(restored.apply_device_binding("speakers-1").is_some());
        assert_eq!(restored.active_preset, "rock");
        assert!(restored.is_standard_10_band());

        assert!(restored.apply_device_binding("usb-dac-1").is_some());
        assert_eq!(restored.active_preset, imported.id);
        assert!(!restored.is_standard_10_band());

        // Wire JSON matches Native Core schema.
        let wire = restored.to_wire_json();
        assert_eq!(wire["enabled"], true);
        assert_eq!(wire["preampDb"], -5.0);
        assert_eq!(wire["bands"][0]["type"], "lowshelf");

        // Deleting a custom preset removes its device bindings too.
        assert!(restored.delete_custom_preset(&imported.id));
        assert!(restored.bound_preset_for("usb-dac-1").is_none());
    }
}
