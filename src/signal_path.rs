//! Real-time audio signal path model, bit-perfect classification, and device metadata.

use crate::{
    i18n::{t, tf},
    model::{AudioFormat, State},
};
use serde::{Deserialize, Serialize};

/// An active audio playback endpoint reported by Native Core.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub default: bool,
    pub active: bool,
}

impl AudioDevice {
    pub fn system_default() -> Self {
        Self {
            id: "default".into(),
            name: "System Audio Output".into(),
            default: true,
            active: true,
        }
    }
}

/// Requested output routing configuration sent to Native Core.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutputConfig {
    pub device_id: String,
    pub exclusive: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            device_id: "default".into(),
            exclusive: false,
        }
    }
}

impl OutputConfig {
    pub fn normalized(&self) -> Self {
        let trimmed = self.device_id.trim();
        Self {
            device_id: if trimmed.is_empty() {
                "default".into()
            } else {
                trimmed.to_owned()
            },
            exclusive: self.exclusive,
        }
    }
}

/// Decoded source stream parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SignalSource {
    pub codec: String,
    pub sample_rate: u32,
    pub bits: u8,
    pub channels: u8,
    pub quality: String,
}

/// One active DSP processing stage in Native Core.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DspStage {
    pub kind: String,
    pub name: String,
    pub detail: String,
}

/// Negotiated audio hardware/OS output endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SignalOutput {
    pub mode: String,
    pub device_id: String,
    pub device_name: String,
    pub sample_rate: u32,
    pub bits: u8,
    pub channels: u8,
    pub device_fallback: bool,
    pub exclusive_fallback: String,
}

/// Complete Source -> DSP -> Output signal chain reported by Native Core.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SignalPath {
    pub source: SignalSource,
    pub dsp: Vec<DspStage>,
    pub output: SignalOutput,
    pub bit_perfect: bool,
}

/// Audio quality shown in the Now Playing card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityBadge {
    HiRes,
    Lossless,
    Aac,
    Mp3,
}

impl QualityBadge {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::HiRes => "Hi-Res",
            Self::Lossless => "Lossless",
            Self::Aac => "AAC",
            Self::Mp3 => "MP3",
        }
    }

    pub fn css_key(self) -> &'static str {
        match self {
            Self::HiRes => "hires",
            Self::Lossless => "lossless",
            Self::Aac => "aac",
            Self::Mp3 => "mp3",
        }
    }
}

/// High-level signal integrity classification for the popover header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalGrade {
    BitPerfect,
    Enhanced,
    HighQuality,
    Standard,
}

impl SignalGrade {
    pub fn label(self) -> &'static str {
        match self {
            Self::BitPerfect => "Bit-Perfect",
            Self::Enhanced => t("С обработкой DSP"),
            Self::HighQuality => t("Высокое качество"),
            Self::Standard => t("Стандартное качество"),
        }
    }

    pub fn tone(self) -> &'static str {
        match self {
            Self::BitPerfect => "bit-perfect",
            Self::Enhanced => "enhanced",
            Self::HighQuality => "high",
            Self::Standard => "standard",
        }
    }
}

/// One human-readable step in the Signal Path popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageRow {
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
}

impl SignalPath {
    /// Builds a `SignalPath` from `State`, preferring the real core-reported path and falling
    /// back gracefully to `format` + `output_rate` on older Native Core builds.
    pub fn from_state(state: &State) -> Option<Self> {
        if let Some(path) = &state.signal_path {
            return Some(path.clone());
        }
        let format = state.format.as_ref()?;
        Some(Self::from_legacy_format(format, state.output_rate))
    }

    pub fn from_legacy_format(format: &AudioFormat, output_rate: Option<f64>) -> Self {
        let quality = match format.codec.as_str() {
            "alac" if format.sample_rate > 48_000 => "hires",
            "alac" => "lossless",
            "aac" => "aac",
            "mp3" => "mp3",
            _ => "",
        };
        let out_rate = output_rate
            .filter(|rate| rate.is_finite() && *rate > 0.0)
            .map_or(0, |rate| rate.round() as u32);
        Self {
            source: SignalSource {
                codec: format.codec.clone(),
                sample_rate: format.sample_rate,
                bits: format.bits,
                channels: format.channels,
                quality: quality.into(),
            },
            dsp: Vec::new(),
            output: SignalOutput {
                mode: "shared".into(),
                device_id: "default".into(),
                device_name: "System Audio Output".into(),
                sample_rate: out_rate,
                bits: format.bits,
                channels: format.channels,
                device_fallback: false,
                exclusive_fallback: String::new(),
            },
            bit_perfect: false,
        }
    }

    pub fn is_lossless(&self) -> bool {
        self.source.codec.eq_ignore_ascii_case("alac")
            || matches!(self.source.quality.as_str(), "hires" | "lossless")
    }

    pub fn is_exclusive(&self) -> bool {
        self.output.mode.eq_ignore_ascii_case("exclusive")
    }

    pub fn is_resampled(&self) -> bool {
        self.output.sample_rate > 0
            && self.source.sample_rate > 0
            && self.output.sample_rate != self.source.sample_rate
    }

    /// Evaluates bit-perfect integrity from the reported source, DSP and output parameters.
    pub fn evaluate_bit_perfect(&self) -> bool {
        self.blocker().is_none()
    }

    pub fn blocker(&self)->Option<&'static str>{
        if !self.is_lossless(){return Some(t("Источник с потерями."));}
        if let Some(stage)=self.dsp.iter().find(|s|s.kind!="gapless"){
            return Some(match stage.kind.as_str(){
                "night"=>t("Включён ночной режим."),
                "volume"=>t("Громкость плеера отличается от 100 %."),
                "equalizer"=>t("Включён эквалайзер."),
                "normalization"=>t("Включена нормализация."),
                "transition"=>t("Сейчас смешиваются два трека."),
                "resample"=>t("Изменена частота дискретизации."),
                _=>t("Обработка изменяет отсчёты PCM."),
            });
        }
        if !self.is_exclusive(){return Some(t("Shared использует микшер Windows."));}
        if self.is_resampled(){return Some(t("Изменена частота дискретизации."));}
        if self.output.channels!=self.source.channels{return Some(t("Число каналов изменилось."));}
        if self.output.bits>0 && self.output.bits<self.source.bits{return Some(t("Разрядность выхода ниже исходной."));}
        if !self.bit_perfect || self.output.device_fallback || !self.output.exclusive_fallback.is_empty()
            || self.output.bits==0 || self.source.bits==0 || self.source.sample_rate==0
            || self.output.sample_rate==0 || self.output.channels==0 {
            return Some(t("Точный формат выхода не подтверждён."));
        }
        None
    }

    pub fn badge(&self) -> Option<QualityBadge> {
        match self.source.quality.as_str() {
            "hires" => Some(QualityBadge::HiRes),
            "lossless" => Some(QualityBadge::Lossless),
            "aac" => Some(QualityBadge::Aac),
            "mp3" => Some(QualityBadge::Mp3),
            _ => match self.source.codec.as_str() {
                "alac" if self.source.sample_rate > 48_000 => Some(QualityBadge::HiRes),
                "alac" => Some(QualityBadge::Lossless),
                "aac" => Some(QualityBadge::Aac),
                "mp3" => Some(QualityBadge::Mp3),
                _ => None,
            },
        }
    }

    pub fn grade(&self) -> SignalGrade {
        if self.evaluate_bit_perfect() {
            SignalGrade::BitPerfect
        } else if !self.dsp.is_empty() {
            SignalGrade::Enhanced
        } else if self.is_lossless() {
            SignalGrade::HighQuality
        } else {
            SignalGrade::Standard
        }
    }

    /// Human-readable Source -> DSP -> Output stage rows for the Signal Path popover.
    pub fn stages(&self) -> Vec<StageRow> {
        let mut rows = Vec::with_capacity(self.dsp.len() + 3);
        let codec_label = match self.source.codec.as_str() {
            "alac" if self.source.sample_rate > 48_000 => "ALAC Hi-Res",
            "alac" => "ALAC Lossless",
            "aac" => "AAC",
            "mp3" => "MP3",
            other if !other.is_empty() => other,
            _ => "PCM",
        };
        let source_detail = format_stream_spec(
            self.source.bits,
            self.source.sample_rate,
            self.source.channels,
        );
        rows.push(StageRow {
            kind: "source",
            title: tf("Источник · {}", &[&codec_label]),
            detail: source_detail,
        });

        if self.dsp.is_empty() {
            rows.push(StageRow {
                kind: "dsp-bypass",
                title: t("Обработка DSP").to_owned(),
                detail: t("Отключена (прямой поток)").to_owned(),
            });
        } else {
            for stage in &self.dsp {
                let (title, detail) = localize_dsp_stage(stage);
                rows.push(StageRow {
                    kind: "dsp",
                    title,
                    detail,
                });
            }
        }

        if self.is_resampled() && !self.dsp.iter().any(|s|s.kind=="resample") {
            rows.push(StageRow {
                kind: "resample",
                title: t("Передискретизация ОС").to_owned(),
                detail: tf(
                    "{} кГц → {} кГц",
                    &[
                        &format_rate_khz(self.source.sample_rate),
                        &format_rate_khz(self.output.sample_rate),
                    ],
                ),
            });
        }

        let mode_label = if self.is_exclusive() {
            "WASAPI Exclusive"
        } else {
            t("Общий режим (Shared)")
        };
        let device_name = if self.output.device_name.trim().is_empty()
            || self.output.device_name == "System Audio Output"
        {
            t("Системное устройство по умолчанию").to_owned()
        } else {
            self.output.device_name.clone()
        };
        let out_spec = format_stream_spec(
            self.output.bits,
            self.output.sample_rate,
            self.output.channels,
        );
        let output_detail = if out_spec.is_empty() {
            device_name
        } else {
            format!("{device_name} · {out_spec}")
        };
        rows.push(StageRow {
            kind: "output",
            title: tf("Вывод · {}", &[&mode_label]),
            detail: output_detail,
        });

        rows
    }

    /// Returns any active fallback notice (exclusive fallback or missing device fallback).
    pub fn fallback_notices(&self) -> Vec<&'static str> {
        let mut notices = Vec::new();
        if self.output.device_fallback {
            notices.push(device_fallback_notice());
        }
        if let Some(msg) = exclusive_fallback_notice(&self.output.exclusive_fallback) {
            notices.push(msg);
        }
        notices
    }
}

pub fn format_rate_khz(rate: u32) -> String {
    if rate == 0 {
        return String::new();
    }
    if rate % 1000 == 0 {
        format!("{}", rate / 1000)
    } else {
        format!("{:.1}", f64::from(rate) / 1000.0)
    }
}

pub fn format_channels(channels: u8) -> &'static str {
    match channels {
        1 => t("Моно"),
        2 => t("Стерео"),
        _ => t("Многоканальный"),
    }
}

pub fn format_stream_spec(bits: u8, rate: u32, channels: u8) -> String {
    let mut parts = Vec::with_capacity(3);
    if bits > 0 {
        parts.push(tf("{} бит", &[&bits]));
    }
    if rate > 0 {
        parts.push(tf("{} кГц", &[&format_rate_khz(rate)]));
    }
    if channels > 0 {
        parts.push(format_channels(channels).to_owned());
    }
    parts.join(" · ")
}

fn localize_dsp_stage(stage: &DspStage) -> (String, String) {
    match stage.kind.as_str() {
        "gapless" | "transition" => {
            let detail = stage.detail.split('|').map(|key| match key {
                "phrase" => t("Сохраняем вокальную фразу"),
                "album" => t("Альбом по порядку"),
                "natural" | "protected" => t("Сохраняем исходный стык"),
                "late" => t("Переход не успел подготовиться"),
                _ => key,
            }).collect::<Vec<_>>().join(" · ");
            (stage.name.clone(), detail)
        }
        "night" => (t("Ночной режим").to_owned(),stage.detail.clone()),
        "volume" => (t("Громкость").to_owned(),stage.detail.clone()),
        "resample" => (t("Передискретизация").to_owned(),stage.detail.clone()),
        "normalization" => (t("Нормализация громкости").to_owned(), stage.detail.clone()),
        "equalizer" => (t("Эквалайзер").to_owned(), stage.detail.clone()),
        "limiter" => (t("Лимитер пиков").to_owned(), stage.detail.clone()),
        _ => (stage.name.clone(), stage.detail.clone()),
    }
}

pub fn device_fallback_notice() -> &'static str {
    t("Выбранное аудиоустройство недоступно. Воспроизведение переключено на системное устройство по умолчанию.")
}

pub fn exclusive_fallback_notice(reason: &str) -> Option<&'static str> {
    match reason {
        "busy" => Some(t("Эксклюзивный режим WASAPI недоступен: устройство занято другим приложением. Используется общий режим.")),
        "accessDenied" => Some(t("Эксклюзивный режим WASAPI запрещён настройками устройства. Используется общий режим.")),
        "unsupported" => Some(t("Устройство не поддерживает эксклюзивный режим WASAPI для этого формата. Используется общий режим.")),
        "unavailable" => Some(t("Не удалось включить эксклюзивный режим WASAPI. Используется общий режим.")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_path(
        (codec, src_rate, src_bits): (&str, u32, u8),
        (mode, out_rate, out_bits): (&str, u32, u8),
        dsp: Vec<DspStage>,
        bit_perfect: bool,
    ) -> SignalPath {
        SignalPath {
            source: SignalSource {
                codec: codec.into(),
                sample_rate: src_rate,
                bits: src_bits,
                channels: 2,
                quality: match codec {
                    "alac" if src_rate > 48_000 => "hires".into(),
                    "alac" => "lossless".into(),
                    "aac" => "aac".into(),
                    _ => String::new(),
                },
            },
            dsp,
            output: SignalOutput {
                mode: mode.into(),
                device_id: "dac-1".into(),
                device_name: "USB Audio DAC".into(),
                sample_rate: out_rate,
                bits: out_bits,
                channels: 2,
                device_fallback: false,
                exclusive_fallback: String::new(),
            },
            bit_perfect,
        }
    }

    #[test]
    fn bit_perfect_requires_lossless_exclusive_matching_rate_and_no_dsp() {
        let perfect = sample_path(("alac", 96_000, 24), ("exclusive", 96_000, 32), vec![], true);
        assert!(perfect.evaluate_bit_perfect());
        let mut unknown=perfect.clone();
        unknown.output.bits=0;
        assert!(unknown.blocker().is_some());
        unknown=perfect.clone();
        unknown.output.channels=1;
        assert!(unknown.blocker().is_some());
        let mut transition = perfect.clone();
        transition.dsp.push(serde_json::from_str(r#"{"kind":"gapless","name":"Gapless"}"#).unwrap());
        assert!(transition.evaluate_bit_perfect());
        transition.dsp[0].kind = "transition".into();
        assert!(!transition.evaluate_bit_perfect());
        assert_eq!(perfect.grade(), SignalGrade::BitPerfect);
        assert_eq!(perfect.badge(), Some(QualityBadge::HiRes));

        let shared = sample_path(("alac", 96_000, 24), ("shared", 96_000, 24), vec![], true);
        assert!(!shared.evaluate_bit_perfect());
        assert_eq!(shared.grade(), SignalGrade::HighQuality);

        let resampled = sample_path(("alac", 96_000, 24), ("exclusive", 48_000, 24), vec![], true);
        assert!(!resampled.evaluate_bit_perfect());
        assert!(resampled.is_resampled());

        let with_dsp = sample_path(
            ("alac", 44_100, 16),
            ("exclusive", 44_100, 16),
            vec![DspStage {
                kind: "equalizer".into(),
                name: "Equalizer".into(),
                detail: "-3.0 dB · 10 bands".into(),
            }],
            true,
        );
        assert!(!with_dsp.evaluate_bit_perfect());
        assert_eq!(with_dsp.grade(), SignalGrade::Enhanced);
        assert_eq!(with_dsp.badge(), Some(QualityBadge::Lossless));

        let aac = sample_path(("aac", 44_100, 16), ("exclusive", 44_100, 16), vec![], true);
        assert!(!aac.evaluate_bit_perfect());
        assert_eq!(aac.grade(), SignalGrade::Standard);
        assert_eq!(aac.badge(), Some(QualityBadge::Aac));

        let mp3 = sample_path(("mp3", 44_100, 16), ("exclusive", 44_100, 16), vec![], true);
        assert!(!mp3.evaluate_bit_perfect());
        assert_eq!(mp3.grade(), SignalGrade::Standard);
        assert_eq!(mp3.badge(), Some(QualityBadge::Mp3));
    }

    #[test]
    fn stages_show_source_dsp_resampling_and_output() {
        let path = sample_path(
            ("alac", 96_000, 24),
            ("shared", 48_000, 24),
            vec![DspStage {
                kind: "normalization".into(),
                name: "LUFS Normalization".into(),
                detail: "-14 LUFS".into(),
            }],
            false,
        );
        let stages = path.stages();
        assert_eq!(stages.len(), 4);
        assert_eq!(stages[0].kind, "source");
        assert!(stages[0].detail.contains("96"));
        assert_eq!(stages[1].kind, "dsp");
        assert_eq!(stages[1].detail, "-14 LUFS");
        assert_eq!(stages[2].kind, "resample");
        assert!(stages[2].detail.contains("96") && stages[2].detail.contains("48"));
        assert_eq!(stages[3].kind, "output");
        assert!(stages[3].detail.contains("USB Audio DAC"));
    }

    #[test]
    fn fallback_notices_map_all_reasons() {
        let mut path = sample_path(("alac", 48_000, 24), ("shared", 48_000, 24), vec![], false);
        assert!(path.fallback_notices().is_empty());
        path.output.device_fallback = true;
        path.output.exclusive_fallback = "busy".into();
        let notices = path.fallback_notices();
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[0], device_fallback_notice());
        assert_eq!(notices[1], exclusive_fallback_notice("busy").unwrap());
        for reason in ["busy", "accessDenied", "unsupported", "unavailable"] {
            assert!(exclusive_fallback_notice(reason).is_some(), "{reason}");
        }
        assert!(exclusive_fallback_notice("").is_none());
    }

    #[test]
    fn legacy_format_synthesizes_shared_signal_path() {
        let state = State {
            format: Some(AudioFormat {
                codec: "alac".into(),
                sample_rate: 44_100,
                bits: 16,
                channels: 2,
            }),
            output_rate: Some(48_000.0),
            ..State::default()
        };
        let path = SignalPath::from_state(&state).unwrap();
        assert_eq!(path.badge(), Some(QualityBadge::Lossless));
        assert!(!path.bit_perfect);
        assert!(path.is_resampled());
        assert_eq!(path.output.sample_rate, 48_000);
    }

    #[test]
    fn output_config_normalizes_blank_device_to_default() {
        let cfg = OutputConfig {
            device_id: "   ".into(),
            exclusive: true,
        };
        assert_eq!(
            cfg.normalized(),
            OutputConfig {
                device_id: "default".into(),
                exclusive: true,
            }
        );
    }

    #[test]
    fn format_rate_khz_formats_integers_and_decimals_cleanly() {
        assert_eq!(format_rate_khz(44_100), "44.1");
        assert_eq!(format_rate_khz(48_000), "48");
        assert_eq!(format_rate_khz(96_000), "96");
        assert_eq!(format_rate_khz(192_000), "192");
        assert_eq!(format_rate_khz(0), "");
    }
}
