// Timing, spring and spline constants adapted from Spicy Lyrics
// (GamerNation12/spicetify-extensions, spicy-lyrics/src/utils/Lyrics/Animator/Lyrics/LyricsAnimator.ts,
// Applyer/Utils/Emphasize.ts, Applyer/Utils/IsLetterCapable.ts, Applyer/Synced/*.ts, lyrics.ts and
// css/Lyrics/Mixed.css at 8ee3121b), AGPL-3.0. See assets/third-party/spicy-lyrics/LICENSE.

use crate::model::LyricsRenderer;
use std::{f64::consts::TAU, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

/// Closed-form solution of x″ + 2ζωx′ + ω²x = 0 for a constant goal.
#[derive(Clone, Copy, Debug)]
pub(super) struct Spring {
    value: f64,
    velocity: f64,
}

impl Spring {
    pub(super) fn at(value: f64) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    pub(super) fn step(&mut self, goal: f64, seconds: f64, hz: f64, damping: f64) -> f64 {
        let x = self.value - goal;
        if x.abs() < 1.0 / 3840.0 && self.velocity.abs() < 0.01 {
            *self = Self::at(goal);
            return goal;
        }
        let omega = hz * TAU;
        let decay = damping * omega;
        let v = self.velocity;
        let (displacement, velocity) = if (damping - 1.0).abs() <= 1e-4 {
            let slope = v + decay * x;
            let displacement = x + slope * seconds;
            let envelope = (-decay * seconds).exp();
            (
                envelope * displacement,
                envelope * (slope - decay * displacement),
            )
        } else if damping < 1.0 {
            let frequency = omega * (1.0 - damping * damping).sqrt();
            let (sin, cos) = (frequency * seconds).sin_cos();
            let sine_weight = (v + decay * x) / frequency;
            let displacement = x * cos + sine_weight * sin;
            let envelope = (-decay * seconds).exp();
            (
                envelope * displacement,
                envelope * (frequency * (sine_weight * cos - x * sin) - decay * displacement),
            )
        } else {
            let spread = omega * (damping * damping - 1.0).sqrt();
            let slow_root = -omega * omega / (decay + spread);
            let fast_root = -decay - spread;
            let slow = (v - fast_root * x) / (slow_root - fast_root) * (slow_root * seconds).exp();
            let fast =
                (x - (v - fast_root * x) / (slow_root - fast_root)) * (fast_root * seconds).exp();
            (slow + fast, slow_root * slow + fast_root * fast)
        };
        if displacement.abs() < 1.0 / 3840.0 && velocity.abs() < 0.01 {
            *self = Self::at(goal);
        } else {
            self.value = goal + displacement;
            self.velocity = velocity;
        }
        self.value
    }
}

struct Spline<const N: usize> {
    knots: [(f64, f64); N],
    second: [f64; N],
}

impl<const N: usize> Spline<N> {
    fn new(knots: [(f64, f64); N]) -> Self {
        let mut upper = [0.0; N];
        let mut second = [0.0; N];
        for i in 1..N - 1 {
            let (x0, y0) = knots[i - 1];
            let (x1, y1) = knots[i];
            let (x2, y2) = knots[i + 1];
            let left = x1 - x0;
            let right = x2 - x1;
            let pivot = 2.0 * (left + right) - left * upper[i - 1];
            upper[i] = right / pivot;
            second[i] =
                (6.0 * ((y2 - y1) / right - (y1 - y0) / left) - left * second[i - 1]) / pivot;
        }
        for i in (1..N - 1).rev() {
            second[i] -= upper[i] * second[i + 1];
        }
        Self { knots, second }
    }

    fn sample(&self, x: f64) -> f64 {
        let x = x.clamp(self.knots[0].0, self.knots[N - 1].0);
        let i = self
            .knots
            .partition_point(|knot| knot.0 <= x)
            .clamp(1, N - 1)
            - 1;
        let (x0, y0) = self.knots[i];
        let (x1, y1) = self.knots[i + 1];
        let width = x1 - x0;
        let b = (x - x0) / width;
        let a = 1.0 - b;
        a * y0
            + b * y1
            + width * width / 6.0
                * ((a * a * a - a) * self.second[i] + (b * b * b - b) * self.second[i + 1])
    }
}

macro_rules! spline {
    ($name:ident, $n:literal, $knots:expr) => {
        static $name: LazyLock<Spline<$n>> = LazyLock::new(|| Spline::new($knots));
    };
}

// LyricsAnimator.ts ranges of Spikerko/spicy-lyrics 710ce3f. Y offsets are fractions of the
// lyric font size.
spline!(SCALE, 3, [(0.0, 0.95), (0.7, 1.04), (1.0, 1.0)]);
spline!(LETTER_SCALE, 3, [(0.0, 0.95), (0.7, 1.175), (1.0, 1.0)]);
spline!(SIMPLE_LETTER_SCALE, 3, [(0.0, 0.95), (0.7, 1.07), (1.0, 1.0)]);
spline!(Y_OFFSET, 3, [(0.0, 0.01), (0.9, -1.0 / 60.0), (1.0, 0.0)]);
spline!(SIMPLE_Y_OFFSET, 2, [(0.0, 0.01), (1.0, -0.033)]);
spline!(LETTER_Y_OFFSET, 3, [(0.0, 0.01), (0.9, -1.0 / 56.0), (1.0, 0.0)]);
spline!(SIMPLE_LETTER_Y_OFFSET, 3, [(0.0, 0.01), (0.9, -1.0 / 62.0), (1.0, 0.0)]);
spline!(GLOW, 4, [(0.0, 0.0), (0.15, 1.0), (0.6, 1.0), (1.0, 0.0)]);
spline!(LINE_GLOW, 3, [(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
spline!(DOT_SCALE, 3, [(0.0, 0.75), (0.7, 1.05), (1.0, 1.0)]);
spline!(DOT_Y_OFFSET, 3, [(0.0, 0.0), (0.9, -0.12), (1.0, 0.0)]);
spline!(DOT_GLOW, 3, [(0.0, 0.0), (0.6, 1.0), (1.0, 1.0)]);
spline!(DOT_OPACITY, 3, [(0.0, 0.35), (0.6, 1.0), (1.0, 1.0)]);
spline!(SIMPLE_DOT_OPACITY, 3, [(0.0, 0.27), (0.6, 1.0), (1.0, 1.0)]);

/// (frequency in Hz, damping ratio) of the upstream springs.
const SCALE_SPRING: (f64, f64) = (0.88, 0.64);
const Y_OFFSET_SPRING: (f64, f64) = (1.45, 0.52);
/// Letters settle more slowly than words.
const LETTER_SCALE_SPRING: (f64, f64) = (0.88, 0.8);
const LETTER_Y_OFFSET_SPRING: (f64, f64) = (1.45, 0.75);
const GLOW_SPRING: (f64, f64) = (1.18, 0.56);
const LINE_GLOW_SPRING: (f64, f64) = (1.0, 0.5);
const DOT_SCALE_SPRING: (f64, f64) = (0.7, 0.6);
const DOT_Y_OFFSET_SPRING: (f64, f64) = (1.25, 0.4);
const DOT_GLOW_SPRING: (f64, f64) = (1.0, 0.5);
const DOT_OPACITY_SPRING: (f64, f64) = (1.0, 0.5);

/// `SungLetterGlow`: glow of sung letters while no letter of their word is active.
const SUNG_LETTER_GLOW: f64 = 0.2;
/// Letter text-shadow: blur `4 + 8g` px at `80g` % opacity.
const LETTER_GLOW_OPACITY: f64 = 0.8;
const LETTER_GLOW_BLUR: f64 = 8.0;
/// `Substractions` of Emphasize.ts: letter groups start this much later and end this much
/// earlier than the syllable (simple mode: start 21 ms later, end 40 ms later).
const EMPHASIS_END_CUT: u64 = 250;
const SIMPLE_EMPHASIS_START_DELAY: u64 = 21;
const SIMPLE_EMPHASIS_END_DELAY: u64 = 40;
/// Simple Lyrics Mode animates 33.5 ms behind the playback clock.
pub(super) const SIMPLE_MODE_LAG_MS: u64 = 34;
/// `SimpleLyricsMode_LetterEffectsStrengthConfig`.
const SIMPLE_LONGER_THAN: u64 = 1500;
const SIMPLE_LONGER: Strength = Strength {
    glow: 0.4,
    lift: 0.45,
    scale: 1.103,
};
const SIMPLE_SHORTER: Strength = Strength {
    glow: 0.285,
    lift: 0.1,
    scale: 1.09,
};
/// `preHiddenDotLineMs` and `getInterludeTimePadding()` of lyrics.ts.
const PRE_HIDDEN_DOT_LINE: u64 = 500;
const INTERLUDE_PADDING: f64 = 550.0;
/// `BlurMultiplier` and the blur cap of `applyBlur`.
pub(super) const BLUR_MULTIPLIER: f64 = 1.25;
pub(super) const MAX_BLUR: f64 = BLUR_MULTIPLIER * 5.0 + BLUR_MULTIPLIER * 0.465;

struct Strength {
    glow: f64,
    lift: f64,
    scale: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Frame {
    pub(super) position: u64,
    pub(super) dt: f64,
    pub(super) reset: bool,
}

/// One letter of an emphasized ("letter group") syllable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Letter {
    pub(super) index: usize,
    pub(super) count: usize,
    /// The syllable's own timing, before the emphasis cut.
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) simple: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cue {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) letter: Option<Letter>,
}

impl Cue {
    pub(super) fn progress(self, position: u64) -> f64 {
        progress(position, self.start, self.end)
    }

    /// Timing of a letter group as Emphasize.ts stores it.
    pub(super) fn emphasis(self, simple: bool) -> Self {
        let (start, end) = if simple {
            (
                self.start.saturating_add(SIMPLE_EMPHASIS_START_DELAY),
                self.end.saturating_add(SIMPLE_EMPHASIS_END_DELAY),
            )
        } else {
            (self.start, self.end.saturating_sub(EMPHASIS_END_CUT))
        };
        Self {
            start,
            end: end.max(start),
            letter: None,
        }
    }

    /// The `index`-th of `count` equal letter slots of the whole syllable, without the
    /// emphasis timing (Bloom).
    pub(super) fn slot(self, index: usize, count: usize) -> Self {
        let span = u128::from(self.end.saturating_sub(self.start));
        let at = |slot: usize| {
            let offset = span * slot as u128 / count.max(1) as u128;
            self.start.saturating_add(u64::try_from(offset).unwrap_or(u64::MAX))
        };
        Self {
            start: at(index),
            end: at(index + 1),
            letter: Some(Letter { index, count, start: self.start, end: self.end, simple: false }),
        }
    }

    /// The `index`-th of `count` equal letter slots of the emphasized syllable.
    pub(super) fn split(self, index: usize, count: usize, simple: bool) -> Self {
        let word = self.emphasis(simple);
        // In u128: a broken lyric file can time a syllable across most of the u64 range.
        let span = u128::from(word.end - word.start);
        let at = |slot: usize| {
            let offset = span * slot as u128 / count.max(1) as u128;
            word.start.saturating_add(u64::try_from(offset).unwrap_or(u64::MAX))
        };
        Self {
            start: at(index),
            end: at(index + 1),
            letter: Some(Letter {
                index,
                count,
                start: self.start,
                end: self.end,
                simple,
            }),
        }
    }
}

pub(super) fn progress(position: u64, start: u64, end: u64) -> f64 {
    if position < start {
        return 0.0;
    }
    if position >= end {
        return 1.0;
    }
    (position - start) as f64 / (end - start) as f64
}

/// `getElementState` with `getProgressPercentage` folded into the active state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Phase {
    NotSung,
    Active(f64),
    Sung,
}

impl Phase {
    pub(super) fn at(position: u64, start: u64, end: u64) -> Self {
        if position < start {
            Self::NotSung
        } else if position >= end {
            Self::Sung
        } else {
            Self::Active(progress(position, start, end))
        }
    }
}

/// What an animated piece of a vocal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A syllable rendered as one span.
    Word,
    /// One letter of an emphasized syllable.
    Letter,
    /// The whole emphasized syllable that holds the letters.
    Group,
    /// A line-synced line.
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mode {
    pub(super) renderer: LyricsRenderer,
    pub(super) animate: bool,
    pub(super) simple: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Goal {
    scale: f64,
    lift: f64,
    glow: f64,
    sweep: f64,
}

fn sweep_start(simple: bool) -> f64 {
    if simple { -0.5 } else { -0.2 }
}

/// Width of the soft gradient edge as a fraction of the element (20 %, +30 % in simple mode).
pub(super) fn gradient_width(kind: Kind, simple: bool) -> f64 {
    if simple && kind != Kind::Line {
        0.5
    } else {
        0.2
    }
}

fn ease_sin_out(t: f64) -> f64 {
    (t * TAU / 4.0).sin()
}

fn goal(kind: Kind, cue: Cue, position: u64, simple: bool) -> Goal {
    let start = sweep_start(simple);
    match kind {
        Kind::Word | Kind::Group => {
            let cue = if kind == Kind::Group {
                cue.emphasis(simple)
            } else {
                cue
            };
            let lift: &Spline<3> = &Y_OFFSET;
            let at = |p: f64, sweep: f64| Goal {
                scale: SCALE.sample(p),
                lift: if simple {
                    SIMPLE_Y_OFFSET.sample(p)
                } else {
                    lift.sample(p)
                },
                glow: GLOW.sample(p),
                sweep,
            };
            match Phase::at(position, cue.start, cue.end) {
                Phase::NotSung => at(0.0, start),
                Phase::Active(p) => at(p, start + (1.0 - start) * p),
                Phase::Sung => at(1.0, 1.0),
            }
        }
        Kind::Line => {
            let (glow, sweep) = match Phase::at(position, cue.start, cue.end) {
                Phase::NotSung => (LINE_GLOW.sample(0.0), -0.2),
                Phase::Active(p) => (LINE_GLOW.sample(p), p),
                Phase::Sung => (LINE_GLOW.sample(1.0), 1.0),
            };
            Goal {
                scale: 1.0,
                lift: 0.0,
                glow,
                sweep,
            }
        }
        Kind::Letter => letter_goal(cue, position, simple),
    }
}

fn letter_splines(simple: bool) -> (&'static Spline<3>, &'static Spline<3>) {
    if simple {
        (&SIMPLE_LETTER_SCALE, &SIMPLE_LETTER_Y_OFFSET)
    } else {
        (&LETTER_SCALE, &LETTER_Y_OFFSET)
    }
}

/// Letters of the active syllable follow the active letter with a distance falloff.
fn letter_goal(cue: Cue, position: u64, simple: bool) -> Goal {
    let Some(letter) = cue.letter else {
        return goal(Kind::Word, cue, position, simple);
    };
    let (scale, lift) = letter_splines(simple);
    let start = sweep_start(simple);
    let rest = Goal {
        scale: scale.sample(0.0),
        lift: lift.sample(0.0),
        glow: GLOW.sample(0.0),
        sweep: start,
    };
    let syllable = Cue {
        start: letter.start,
        end: letter.end,
        letter: None,
    };
    let word = syllable.emphasis(simple);
    let word_progress = match Phase::at(position, word.start, word.end) {
        Phase::NotSung => return rest,
        Phase::Sung => {
            return Goal {
                scale: scale.sample(1.0),
                lift: lift.sample(1.0),
                glow: GLOW.sample(1.0),
                sweep: 1.0,
            };
        }
        Phase::Active(p) => p,
    };
    let active = (0..letter.count).find_map(|index| {
        let slot = syllable.split(index, letter.count, simple);
        match Phase::at(position, slot.start, slot.end) {
            Phase::Active(p) => Some((index, p)),
            _ => None,
        }
    });
    let mut target = rest;
    if let Some((active, active_progress)) = active {
        let percentage = if simple {
            word_progress
        } else {
            active_progress
        };
        let strength = match (simple, word.end - word.start > SIMPLE_LONGER_THAN) {
            (false, _) => &Strength {
                glow: 1.0,
                lift: 1.0,
                scale: 1.0,
            },
            (true, true) => &SIMPLE_LONGER,
            (true, false) => &SIMPLE_SHORTER,
        };
        let distance = letter.index.abs_diff(active) as f64;
        let falloff = 1.0 / (1.0 + distance.powf(2.8));
        let glow_falloff = 1.0 / (1.0 + distance * 0.9);
        target.scale += (scale.sample(percentage) * strength.scale - rest.scale) * falloff;
        target.lift += (lift.sample(percentage) * strength.lift - rest.lift) * falloff;
        target.glow += (GLOW.sample(percentage) * strength.glow - rest.glow) * glow_falloff;
    }
    let own = Phase::at(position, cue.start, cue.end);
    match own {
        Phase::NotSung if !simple => {
            target = rest;
        }
        Phase::Sung if active.is_none() => target.glow = GLOW.sample(SUNG_LETTER_GLOW),
        _ => {}
    }
    target.sweep = match own {
        Phase::NotSung => start,
        Phase::Sung => 1.0,
        Phase::Active(p) if active.is_some_and(|(index, _)| index == letter.index) => {
            start + (1.0 - start) * ease_sin_out(p)
        }
        Phase::Active(_) => start,
    };
    target
}

/// Initial transform of a piece that has not been sung yet (`IdleLyricsScale` and the
/// inline translateY values set when the lines are built).
pub(super) fn idle(kind: Kind, mode: Mode, sung: bool) -> (f64, f64) {
    if sung || !mode.animate || mode.renderer != LyricsRenderer::Spring {
        return (1.0, 0.0);
    }
    match kind {
        Kind::Word if !mode.simple => (0.95, 0.01),
        Kind::Group if !mode.simple => (0.95, 0.02),
        Kind::Letter => (0.95, 0.02),
        _ => (1.0, 0.0),
    }
}

pub(super) struct Visual {
    pub(super) scale: f64,
    /// Vertical shift in lyric font sizes.
    pub(super) lift: f64,
    /// Opacity of the white text-shadow.
    pub(super) glow: f64,
    /// Blur radius of the text-shadow in CSS pixels.
    pub(super) glow_blur: f64,
    /// Gradient position as a fraction of the element (`--gradient-position`).
    pub(super) sweep: f64,
    /// Extra horizontal offset in layout pixels, computed for a whole split word.
    pub(super) spread: f64,
}

#[derive(Default)]
pub(super) struct Motion {
    /// Scale, Y offset and glow.
    springs: Option<[Spring; 3]>,
}

fn rest_springs(kind: Kind, simple: bool) -> [Spring; 3] {
    let (scale, lift) = match kind {
        Kind::Letter => {
            let (scale, lift) = letter_splines(simple);
            (scale.sample(0.0), lift.sample(0.0))
        }
        Kind::Line => (1.0, 0.0),
        _ => (
            SCALE.sample(0.0),
            if simple {
                SIMPLE_Y_OFFSET.sample(0.0)
            } else {
                Y_OFFSET.sample(0.0)
            },
        ),
    };
    [Spring::at(scale), Spring::at(lift), Spring::at(0.0)]
}

impl Motion {
    pub(super) fn sample(&mut self, kind: Kind, cue: Cue, frame: Frame, mode: Mode) -> Visual {
        if mode.renderer == LyricsRenderer::Bloom {
            return self.bloom(cue, frame, mode.animate);
        }
        let simple = mode.simple;
        let goal = goal(kind, cue, frame.position, simple);
        let mut visual = Visual {
            scale: 1.0,
            lift: 0.0,
            glow: 0.0,
            glow_blur: 0.0,
            sweep: goal.sweep,
            spread: 0.0,
        };
        if !mode.animate {
            return visual;
        }
        let springs = self
            .springs
            .get_or_insert_with(|| rest_springs(kind, simple));
        if frame.reset {
            *springs = [Spring::at(goal.scale), Spring::at(goal.lift), Spring::at(goal.glow)];
        }
        let step = |spring: &mut Spring, goal: f64, (hz, damping): (f64, f64)| {
            spring.step(goal, frame.dt, hz, damping)
        };
        // Simple mode leaves the scale and glow springs of syllables out.
        let plain = simple && matches!(kind, Kind::Word | Kind::Group);
        let (scale_spring, lift_spring) = if kind == Kind::Letter {
            (LETTER_SCALE_SPRING, LETTER_Y_OFFSET_SPRING)
        } else {
            (SCALE_SPRING, Y_OFFSET_SPRING)
        };
        if kind != Kind::Line {
            if !plain {
                visual.scale = step(&mut springs[0], goal.scale, scale_spring);
            }
            visual.lift = step(&mut springs[1], goal.lift, lift_spring);
        }
        let glow = match kind {
            Kind::Word if !simple => step(&mut springs[2], goal.glow, GLOW_SPRING),
            Kind::Letter => step(&mut springs[2], goal.glow, GLOW_SPRING),
            Kind::Line if !simple => step(&mut springs[2], goal.glow, LINE_GLOW_SPRING),
            _ => 0.0,
        };
        let (lift, opacity, blur) = match kind {
            Kind::Word => (1.0, 0.35, 2.0),
            Kind::Letter => (2.0, LETTER_GLOW_OPACITY, LETTER_GLOW_BLUR),
            Kind::Line => (0.0, 0.5, 8.0),
            Kind::Group => (1.0, 0.0, 0.0),
        };
        visual.lift *= lift;
        visual.glow = (glow * opacity).clamp(0.0, 1.0);
        visual.glow_blur = (4.0 + blur * glow).max(0.0);
        visual
    }

    fn bloom(&mut self, cue: Cue, frame: Frame, animate: bool) -> Visual {
        let mut visual = Visual {
            scale: 1.0,
            lift: 0.0,
            glow: 0.0,
            glow_blur: 0.0,
            spread: 0.0,
            // The Bloom sweep is measured across the row in layout pixels.
            sweep: 0.0,
        };
        if !animate {
            return visual;
        }
        // Bloom's lift is a function of the audio clock. A late frame or a seek must
        // produce the same height as uninterrupted playback at the same timestamp.
        let age = if let Some(letter) = cue.letter {
            let duration = (letter.end.saturating_sub(letter.start) as f64).max(1.0);
            let count = letter.count as f64;
            let stagger = (0.4 * duration / count).min(400.0);
            let phase = duration.min(3000.0);
            let hold = 2.0 * duration / count;
            let age = (frame.position.saturating_sub(letter.start) as f64
                - letter.index as f64 * stagger).max(0.0);
            let amount = if age < hold {
                css_ease(age / phase)
            } else {
                css_ease(hold / phase) * (1.0 - css_ease((age - hold) / phase))
            };
            let strength = ((duration - 1000.0) / 1000.0).clamp(0.0, 1.0);
            visual.scale = 1.0 + 0.14 * strength * amount;
            visual.glow = 0.5 * amount;
            age
        } else {
            frame.position.saturating_sub(cue.start) as f64
        };
        visual.lift = -0.0588 * bloom_lift(age);
        visual
    }
}

pub(super) fn bloom_lift(age_ms: f64) -> f64 {
    Spring::at(0.0).step(1.0, age_ms / 1000.0, 5.0 / TAU, 0.93)
}

/// Opacity and scale of a whole line, with the CSS transitions of Mixed.css.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineLook {
    pub(super) opacity: f64,
    pub(super) scale: f64,
}

pub(super) fn line_look(
    cue: Cue,
    position: u64,
    mode: Mode,
    line_synced: bool,
    minimal: bool,
) -> LineLook {
    if mode.renderer == LyricsRenderer::Bloom {
        // Mixed.css: Bloom uses the text's own tone, with a delayed fade for
        // timed words. Lines without word timings fade as one unit.
        let age = position.min(cue.end).saturating_sub(cue.start) as f64;
        let since = position.saturating_sub(cue.end) as f64;
        let intensity = if line_synced {
            let curve = (0.33, 0.0, 0.2, 1.0);
            bezier(curve, age / 300.0) * (1.0 - bezier(curve, since / 400.0))
        } else if position < cue.start {
            0.0
        } else {
            1.0 - bezier((0.39, 0.575, 0.565, 1.0), (since - 250.0) / 350.0)
        };
        let scale = if !mode.animate || minimal {
            1.0
        } else {
            let curve = (0.4, 0.1, 0.0, 1.0);
            let grow = bezier(curve, (age - 150.0) / 500.0);
            let shrink = bezier(curve, (since - 50.0) / 350.0);
            0.98 + 0.02 * grow * (1.0 - shrink)
        };
        return LineLook {
            opacity: intensity,
            scale,
        };
    }
    // (NotSung, Active, Sung) values, transition length and timing function.
    let (opacity, scale, duration, opacity_curve, scale_curve) = if minimal {
        (
            (0.5, 1.0, 0.0),
            (0.965, 1.0, 0.95),
            400.0,
            (0.0, 0.0, 1.0, 1.0),
            (0.42, 0.0, 0.58, 1.0),
        )
    } else {
        let (not_sung, sung) = if mode.simple {
            (0.45, 0.35)
        } else {
            (0.51, 0.497)
        };
        let curve = if line_synced {
            (0.37, 0.0, 0.63, 1.0)
        } else {
            (0.61, 1.0, 0.88, 1.0)
        };
        let active_scale = if line_synced { 1.05 } else { 1.0 };
        (
            (not_sung, 1.0, sung),
            (1.0, active_scale, 1.0),
            200.0,
            curve,
            (0.37, 0.0, 0.63, 1.0),
        )
    };
    let transition = |(from, to): (f64, f64), since: u64, curve: (f64, f64, f64, f64)| {
        let eased = bezier(curve, since as f64 / duration);
        if !mode.animate || eased == 1.0 {
            return to;
        }
        from + (to - from) * eased
    };
    if position < cue.start {
        LineLook {
            opacity: opacity.0,
            scale: scale.0,
        }
    } else if position < cue.end {
        let since = position - cue.start;
        LineLook {
            opacity: transition((opacity.0, opacity.1), since, opacity_curve),
            scale: transition((scale.0, scale.1), since, scale_curve),
        }
    } else {
        let since = position - cue.end;
        LineLook {
            opacity: transition((opacity.1, opacity.2), since, opacity_curve),
            scale: transition((scale.1, scale.2), since, scale_curve),
        }
    }
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` at `t`.
pub(super) fn bezier((x1, y1, x2, y2): (f64, f64, f64, f64), t: f64) -> f64 {
    if t <= 0.0 || t >= 1.0 {
        return t.clamp(0.0, 1.0);
    }
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..32 {
        let mid = (low + high) * 0.5;
        if cubic(mid, x1, x2) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    cubic((low + high) * 0.5, y1, y2)
}

/// CSS `ease`.
fn css_ease(progress: f64) -> f64 {
    bezier((0.25, 0.1, 0.25, 1.0), progress)
}

fn cubic(t: f64, first: f64, second: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * first * u * u * t + 3.0 * second * u * t * t + t * t * t
}

/// CSS `linear()` easing through (input, output) stops.
fn linear_easing(stops: &[(f64, f64)], t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let index = stops.partition_point(|stop| stop.0 <= t).clamp(1, stops.len() - 1);
    let (x0, y0) = stops[index - 1];
    let (x1, y1) = stops[index];
    if x1 <= x0 {
        return y1;
    }
    y0 + (y1 - y0) * (t - x0) / (x1 - x0)
}

/// The pop-then-shrink `linear()` curve of `.musical-line.pre-hidden .dotGroup`.
const DOT_GROUP_HIDE: [(f64, f64); 14] = [
    (0.0, 0.0),
    (0.094, -0.006),
    (0.18, -0.029),
    (0.433, -0.157),
    (0.514, -0.185),
    (0.559, -0.189),
    (0.6, -0.182),
    (0.639, -0.163),
    (0.676, -0.133),
    (0.723, -0.074),
    (0.767, 0.006),
    (0.85, 0.238),
    (0.927, 0.566),
    (1.0, 1.0),
];

pub(super) fn letters(
    text: &str,
    cue: Cue,
    renderer: LyricsRenderer,
    background: bool,
    simple: bool,
) -> Option<Vec<&str>> {
    // Keep contextual and bidirectional shaping in the whole run. These scripts can safely
    // be emphasized one grapheme at a time, keeping combining marks with their base glyphs.
    let text = text.trim_end();
    let bloom = renderer == LyricsRenderer::Bloom;
    // IsLetterCapable: 1 s, or 1.05 s and at most 12 letters in simple mode.
    let min_duration = if simple && !bloom { 1050 } else { 1000 };
    if background && bloom
        || cue.end.saturating_sub(cue.start) < min_duration
        || !text
            .graphemes(true)
            .filter_map(|grapheme| grapheme.chars().next())
            .all(|first| {
                matches!(first as u32, 0x0041..=0x024f | 0x0370..=0x052f | 0x1e00..=0x1fff
                    | 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af)
                    || first.is_ascii_punctuation()
                    || first.is_ascii_digit()
            })
    {
        return None;
    }
    let graphemes: Vec<_> = text.graphemes(true).collect();
    let range = match (bloom, simple) {
        (true, _) => 2..=7,
        (false, true) => 1..=12,
        (false, false) => 1..=24,
    };
    range.contains(&graphemes.len()).then_some(graphemes)
}

/// The three dots of an interlude: they split the gap and finish 550 ms before its end.
pub(super) fn dot_cues(start: u64, end: u64) -> [Cue; 3] {
    let total = end.saturating_sub(start) as f64;
    let base = total / 3.0;
    let padding = -INTERLUDE_PADDING / 3.0;
    let first = start as f64 + (base + padding).max(0.0);
    let second = first.max(start as f64 + base * 2.0 + padding * 2.0);
    let third = second.max(start as f64 + total - INTERLUDE_PADDING);
    let [first, second, third] = [first, second, third].map(|time| time.round() as u64);
    let cue = |start, end| Cue {
        start,
        end,
        letter: None,
    };
    [cue(start, first), cue(first, second), cue(second, third)]
}

/// Scale of the dot group: it grows in with `ease` over 300 ms and, 500 ms before the
/// next line, pops and shrinks away over 400 ms.
pub(super) fn dot_group_scale(position: u64, start: u64, end: u64, animate: bool) -> f64 {
    if position < start || position >= end {
        return 0.0;
    }
    let hide = end.saturating_sub(PRE_HIDDEN_DOT_LINE);
    if !animate {
        return if position > hide { 0.0 } else { 1.0 };
    }
    let grow = |at: u64| css_ease(at.saturating_sub(start) as f64 / 300.0);
    if position > hide {
        let from = grow(hide.max(start));
        from * (1.0 - linear_easing(&DOT_GROUP_HIDE, (position - hide) as f64 / 400.0))
    } else {
        grow(position)
    }
}

pub(super) struct DotVisual {
    pub(super) scale: f64,
    pub(super) lift: f64,
    pub(super) opacity: f64,
    pub(super) glow: f64,
    pub(super) glow_blur: f64,
}

/// Scale, Y offset, glow and opacity springs of one interlude dot.
#[derive(Default)]
pub(super) struct DotMotion {
    springs: Option<[Spring; 4]>,
}

impl DotMotion {
    pub(super) fn sample(&mut self, cue: Cue, frame: Frame, simple: bool, animate: bool) -> DotVisual {
        let opacity: &Spline<3> = if simple {
            &SIMPLE_DOT_OPACITY
        } else {
            &DOT_OPACITY
        };
        let at = |p: f64| {
            [
                DOT_SCALE.sample(p),
                DOT_Y_OFFSET.sample(p),
                DOT_GLOW.sample(p),
                opacity.sample(p),
            ]
        };
        let goal = match Phase::at(frame.position, cue.start, cue.end) {
            Phase::NotSung => at(0.0),
            Phase::Active(p) => at(p),
            Phase::Sung => at(1.0),
        };
        if !animate {
            return DotVisual {
                scale: 1.0,
                lift: 0.0,
                opacity: goal[3],
                glow: 0.0,
                glow_blur: 0.0,
            };
        }
        let springs = self
            .springs
            .get_or_insert_with(|| at(0.0).map(Spring::at));
        if frame.reset {
            *springs = goal.map(Spring::at);
        }
        let configs = [
            DOT_SCALE_SPRING,
            DOT_Y_OFFSET_SPRING,
            DOT_GLOW_SPRING,
            DOT_OPACITY_SPRING,
        ];
        let mut values = [0.0; 4];
        for (index, spring) in springs.iter_mut().enumerate() {
            let (hz, damping) = configs[index];
            values[index] = spring.step(goal[index], frame.dt, hz, damping);
        }
        let [scale, lift, glow, opacity] = values;
        // Simple mode only animates the dot opacity.
        if simple {
            return DotVisual {
                scale: 1.0,
                lift: 0.0,
                opacity,
                glow: 0.0,
                glow_blur: 0.0,
            };
        }
        DotVisual {
            scale,
            lift,
            opacity,
            glow: (glow * 0.9).clamp(0.0, 1.0),
            glow_blur: (4.0 + 6.0 * glow).max(0.0),
        }
    }
}

/// Juniper's own Bloom interlude dots.
pub(super) fn dot(index: usize, position: u64, start: u64, end: u64, animate: bool) -> (f64, f64, f64) {
    if !animate {
        return (1.0, 0.0, 0.7);
    }
    let age = position.saturating_sub(start.saturating_add(50 * index as u64)) as f64;
    let breath = 1.0 - 0.2 * (age / 4000.0 * TAU).cos();
    let entrance = css_ease(age / 750.0);
    let remaining = end.saturating_sub(position) as f64;
    let exit = css_ease((remaining - 150.0) / 250.0);
    (
        0.5 + (breath - 0.5) * exit,
        -0.06 * (breath - 1.0),
        (0.18 + 0.76 * entrance) * exit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPRING: Mode = Mode {
        renderer: LyricsRenderer::Spring,
        animate: true,
        simple: false,
    };

    fn cue(start: u64, end: u64) -> Cue {
        Cue {
            start,
            end,
            letter: None,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn spline_passes_through_all_knots_and_has_natural_endpoints() {
        let spline = Spline::new([(0.0, 0.0), (0.25, 0.7), (0.5, 0.9), (1.0, 1.0)]);
        for (x, y) in spline.knots {
            assert!((spline.sample(x) - y).abs() < 1e-12);
        }
        assert_eq!(spline.second[0], 0.0);
        assert_eq!(spline.second[3], 0.0);
    }

    #[test]
    fn spring_solution_is_independent_of_step_size_in_each_damping_regime() {
        for damping in [0.52, 1.0, 1.75] {
            let mut once = Spring::at(0.2);
            let mut many = once;
            once.step(1.0, 0.25, 0.88, damping);
            for _ in 0..25 {
                many.step(1.0, 0.01, 0.88, damping);
            }
            assert!((once.value - many.value).abs() < 1e-12);
            assert!((once.velocity - many.velocity).abs() < 1e-12);
            assert_eq!(once.step(1.0, 15.0, 0.88, damping), 1.0);
        }
    }

    /// One step of spr's underdamped branch (Spring.ts), as upstream runs it.
    fn spr_underdamped(p: f64, v: f64, g: f64, f: f64, d: f64, dt: f64) -> (f64, f64) {
        let f = f * TAU;
        let q = (-d * f * dt).exp();
        let c = (1.0 - d * d).sqrt();
        let (i, j) = ((dt * f * c).cos(), (dt * f * c).sin());
        let z = j / c;
        let y = j / (f * c);
        let o = p - g;
        ((o * (i + z * d) + v * y) * q + g, (v * (i - z * d) - o * (z * f)) * q)
    }

    #[test]
    fn springs_follow_the_upstream_spr_solution() {
        for (hz, damping) in [
            SCALE_SPRING, Y_OFFSET_SPRING, GLOW_SPRING, DOT_OPACITY_SPRING,
            LETTER_SCALE_SPRING, LETTER_Y_OFFSET_SPRING,
        ] {
            let mut spring = Spring::at(0.95);
            let (mut p, mut v) = (0.95, 0.0);
            for _ in 0..30 {
                spring.step(1.04, 1.0 / 60.0, hz, damping);
                (p, v) = spr_underdamped(p, v, 1.04, hz, damping, 1.0 / 60.0);
            }
            assert!((spring.value - p).abs() < 1e-9, "{hz} {damping}");
            assert!((spring.velocity - v).abs() < 1e-9);
        }
    }

    #[test]
    fn word_targets_match_the_upstream_ranges() {
        let word = cue(1000, 2000);
        let at = |position| goal(Kind::Word, word, position, false);
        assert_eq!(at(500), Goal { scale: 0.95, lift: 0.01, glow: 0.0, sweep: -0.2 });
        assert!(close(at(1700).scale, 1.04));
        assert!(close(at(1900).lift, -1.0 / 60.0));
        assert!(close(at(1150).glow, 1.0));
        assert!(close(at(1500).sweep, 0.4));
        assert_eq!(at(2000), Goal { scale: 1.0, lift: 0.0, glow: 0.0, sweep: 1.0 });
        let simple = goal(Kind::Word, word, 1500, true);
        assert!(close(simple.sweep, 0.25));
        assert!(close(goal(Kind::Word, word, 2000, true).lift, -0.033));
        let line = goal(Kind::Line, word, 1500, false);
        assert!(close(line.glow, 1.0) && close(line.sweep, 0.5));
        assert_eq!(goal(Kind::Line, word, 1500, true).sweep, 0.5);
    }

    #[test]
    fn bloom_lines_fade_in_and_sung_words_dim_after_the_hold() {
        let mode = Mode { renderer: LyricsRenderer::Bloom, ..SPRING };
        let look = |ms, synced| line_look(cue(1000, 2000), ms, mode, synced, false);
        assert_eq!(look(1000, true).opacity, 0.0);
        assert!((0.01..0.99).contains(&look(1150, true).opacity));
        assert_eq!(look(1300, true).opacity, 1.0);
        assert_eq!(look(2400, true).opacity, 0.0);
        assert_eq!(look(2250, false).opacity, 1.0);
        assert!((0.01..0.99).contains(&look(2425, false).opacity));
        assert_eq!(look(2600, false).opacity, 0.0);
        assert_eq!(look(1000, false).scale, 0.98);
        assert_eq!(look(1650, false).scale, 1.0);
    }

    #[test]
    fn bloom_lift_does_not_snap_when_the_clock_resyncs() {
        let mode = Mode { renderer: LyricsRenderer::Bloom, ..SPRING };
        let mut motion = Motion::default();
        let mut last = 0.0;
        for ms in (1000..2000).step_by(16) {
            let frame = Frame { position: ms, dt: 0.016, reset: ms % 80 == 40 };
            let value = motion.sample(Kind::Word, cue(1000, 1800), frame, mode).lift;
            assert!((value - last).abs() < 0.003);
            last = value;
        }
        assert!(last < -0.055);
    }

    #[test]
    fn emphasized_letters_split_the_syllable_like_emphasize_ts() {
        let word = cue(5, 1005);
        assert_eq!(word.split(1, 3, false).start, 255);
        assert_eq!(word.split(1, 3, false).end, 505);
        assert_eq!(word.split(2, 3, false).end, 755);
        let simple = word.split(0, 2, true);
        assert_eq!((simple.start, simple.end), (26, 535));
        assert_eq!(word.split(1, 2, true).end, 1045);
    }

    #[test]
    fn letters_fall_off_around_the_active_letter() {
        // Four letters of 250 ms each between 0 and 1000 ms (the syllable ends at 1250 ms).
        let word = cue(0, 1250);
        let letter = |index| word.split(index, 4, false);
        // 125 ms into letter 1.
        let position = 375;
        let base = LETTER_SCALE.sample(0.5);
        let rest = LETTER_SCALE.sample(0.0);
        let active = goal(Kind::Letter, letter(1), position, false);
        assert!(close(active.scale, base));
        assert!(close(active.sweep, -0.2 + 1.2 * (0.5 * TAU / 4.0).sin()));
        // The sung neighbour follows with 1 / (1 + 1^2.8) of the effect and full gradient.
        let sung = goal(Kind::Letter, letter(0), position, false);
        assert!(close(sung.scale, rest + (base - rest) * 0.5));
        assert!(close(sung.glow, GLOW.sample(0.5) / 1.9));
        assert_eq!(sung.sweep, 1.0);
        // Letters not sung yet rest until their turn.
        let waiting = goal(Kind::Letter, letter(3), position, false);
        assert_eq!((waiting.scale, waiting.sweep), (rest, -0.2));
        // In simple mode they follow the word progress with the strength config instead.
        let simple = goal(Kind::Letter, word.split(3, 4, true), 400, true);
        let word_progress = (400.0 - 21.0) / (1290.0 - 21.0);
        let expected = 0.95
            + (SIMPLE_LETTER_SCALE.sample(word_progress) * 1.09 - 0.95) / (1.0 + 2f64.powf(2.8));
        assert!(close(simple.scale, expected));
        assert_eq!(simple.sweep, -0.5);
        // The whole group is sung at the emphasized end.
        assert_eq!(goal(Kind::Letter, letter(3), 1000, false).sweep, 1.0);
    }

    #[test]
    fn sampled_visual_maps_glow_to_the_upstream_text_shadow() {
        let mut motion = Motion::default();
        let frame = Frame {
            position: 1150,
            dt: 10.0,
            reset: false,
        };
        let word = motion.sample(Kind::Word, cue(1000, 2000), frame, SPRING);
        assert!(close(word.glow, 0.35) && close(word.glow_blur, 6.0));
        let mut letter = Motion::default();
        let slot = cue(1000, 3000).split(0, 2, false);
        let visual = letter.sample(Kind::Letter, slot, Frame { position: 1200, ..frame }, SPRING);
        // Spikerko: blur `4 + 8g` px at `min(80g, 100)` %; the glow spline overshoots 1 here.
        let g = GLOW.sample(200.0 / 875.0);
        assert!(close(visual.glow_blur, 4.0 + 8.0 * g), "{}", visual.glow_blur);
        assert!(close(visual.glow, (0.8 * g).min(1.0)), "{}", visual.glow);
        assert!(close(visual.lift, 2.0 * LETTER_Y_OFFSET.sample(200.0 / 875.0)));
        let simple = Mode { simple: true, ..SPRING };
        let plain = Motion::default().sample(Kind::Word, cue(1000, 2000), frame, simple);
        assert_eq!((plain.scale, plain.glow), (1.0, 0.0));
    }

    #[test]
    fn idle_lines_keep_the_initial_upstream_transform() {
        assert_eq!(idle(Kind::Word, SPRING, false), (0.95, 0.01));
        assert_eq!(idle(Kind::Letter, SPRING, false), (0.95, 0.02));
        assert_eq!(idle(Kind::Word, SPRING, true), (1.0, 0.0));
        assert_eq!(idle(Kind::Word, Mode { simple: true, ..SPRING }, false), (1.0, 0.0));
        assert_eq!(idle(Kind::Line, SPRING, false), (1.0, 0.0));
    }

    #[test]
    fn lines_fade_and_scale_with_the_css_transitions() {
        let line = cue(1000, 3000);
        let look = |position, synced, minimal| line_look(line, position, SPRING, synced, minimal);
        assert_eq!(look(500, false, false), LineLook { opacity: 0.51, scale: 1.0 });
        assert_eq!(look(1200, false, false), LineLook { opacity: 1.0, scale: 1.0 });
        assert_eq!(look(3200, false, false), LineLook { opacity: 0.497, scale: 1.0 });
        let entering = look(1100, true, false);
        assert!(close(entering.scale, 1.025) && close(entering.opacity, 0.755));
        assert_eq!(look(2000, true, false).scale, 1.05);
        assert_eq!(look(3400, true, true), LineLook { opacity: 0.0, scale: 0.95 });
        assert_eq!(look(500, true, true), LineLook { opacity: 0.5, scale: 0.965 });
        let simple = Mode { simple: true, ..SPRING };
        assert_eq!(line_look(line, 500, simple, false, false).opacity, 0.45);
    }

    #[test]
    fn interlude_dots_use_the_upstream_padding() {
        let [first, second, third] = dot_cues(10_000, 13_000);
        assert_eq!((first.start, first.end), (10_000, 10_817));
        assert_eq!((second.start, second.end), (10_817, 11_633));
        assert_eq!((third.start, third.end), (11_633, 12_450));
        assert_eq!(dot_cues(0, 300)[2].end, 0);
        assert_eq!(dot_group_scale(9_999, 10_000, 13_000, true), 0.0);
        assert!(close(dot_group_scale(10_300, 10_000, 13_000, true), 1.0));
        // Pops up to 1.189 before it shrinks away by 100 ms before the next line.
        assert!((dot_group_scale(12_500 + 224, 10_000, 13_000, true) - 1.189).abs() < 1e-3);
        assert!(dot_group_scale(12_900, 10_000, 13_000, true).abs() < 1e-9);
    }

    #[test]
    fn dot_springs_rest_at_the_upstream_values() {
        let mut motion = DotMotion::default();
        let frame = Frame {
            position: 0,
            dt: 1.0 / 60.0,
            reset: false,
        };
        let dot = motion.sample(cue(100, 900), frame, false, true);
        assert_eq!((dot.scale, dot.lift, dot.opacity, dot.glow), (0.75, 0.0, 0.35, 0.0));
        let simple = DotMotion::default().sample(cue(100, 900), frame, true, true);
        assert_eq!((simple.scale, simple.opacity), (1.0, 0.27));
    }

    #[test]
    fn letters_keep_combining_marks_and_skip_contextual_scripts() {
        let cue = cue(5, 1005);
        assert_eq!(
            letters("Cafe\u{301} ", cue, LyricsRenderer::Spring, false, false),
            Some(vec!["C", "a", "f", "e\u{301}"])
        );
        assert_eq!(letters("I ", cue, LyricsRenderer::Spring, false, false), Some(vec!["I"]));
        assert!(letters("العربية", cue, LyricsRenderer::Spring, false, false).is_none());
        assert!(letters("alphabet", cue, LyricsRenderer::Bloom, false, false).is_none());
        assert!(letters("hello", cue, LyricsRenderer::Bloom, true, false).is_none());
        // Simple mode needs 1.05 s and at most 12 letters.
        assert!(letters("hello", cue, LyricsRenderer::Spring, false, true).is_none());
        let long = Cue { end: 1100, ..cue };
        assert!(letters("hello", long, LyricsRenderer::Spring, false, true).is_some());
        assert!(letters("thirteenchars", long, LyricsRenderer::Spring, false, true).is_none());
    }

    #[test]
    fn malformed_zero_length_cue_lights_at_its_timestamp() {
        assert_eq!(progress(42, 43, 43), 0.0);
        assert_eq!(progress(43, 43, 43), 1.0);
    }
}
