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

static WORD_SCALE: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.95), (0.7, 1.04), (1.0, 1.0)]));
static WORD_LIFT: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.01), (0.9, -1.0 / 60.0), (1.0, 0.0)]));
static LETTER_SCALE: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.95), (0.7, 1.175), (1.0, 1.0)]));
static LETTER_LIFT: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.02), (0.9, -2.0 / 56.0), (1.0, 0.0)]));
static WORD_GLOW: LazyLock<Spline<4>> =
    LazyLock::new(|| Spline::new([(0.0, 0.0), (0.15, 1.0), (0.6, 1.0), (1.0, 0.0)]));
static LINE_GLOW: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]));
static DOT_SCALE: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.75), (0.7, 1.05), (1.0, 1.0)]));
static DOT_LIFT: LazyLock<Spline<3>> =
    LazyLock::new(|| Spline::new([(0.0, 0.0), (0.9, -0.12), (1.0, 0.0)]));

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Frame {
    pub(super) position: u64,
    pub(super) dt: f64,
    pub(super) reset: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cue {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) letter: Option<(usize, usize, u64, u64)>,
}

impl Cue {
    pub(super) fn progress(self, position: u64) -> f64 {
        progress(position, self.start, self.end)
    }

    pub(super) fn split(self, index: usize, count: usize) -> Self {
        let span = self.end.saturating_sub(self.start).saturating_sub(250);
        let start = self
            .start
            .saturating_add(span * index as u64 / count as u64);
        let end = self
            .start
            .saturating_add(span * (index + 1) as u64 / count as u64);
        Self {
            start,
            end,
            letter: Some((index, count, self.start, self.end)),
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

pub(super) struct Visual {
    pub(super) scale: f64,
    pub(super) lift: f64,
    pub(super) glow: f64,
    pub(super) sweep: f64,
    pub(super) spread: f64,
}

pub(super) struct Motion {
    scale: Spring,
    lift: Spring,
    glow: Spring,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            scale: Spring::at(0.95),
            lift: Spring::at(0.0),
            glow: Spring::at(0.0),
        }
    }
}

impl Motion {
    pub(super) fn sample(
        &mut self,
        cue: Cue,
        frame: Frame,
        renderer: LyricsRenderer,
        animate: bool,
        line: bool,
    ) -> Visual {
        let progress = cue.progress(frame.position);
        let letter = cue.letter.is_some();
        let mut visual = Visual {
            scale: 1.0,
            lift: 0.0,
            glow: 0.0,
            spread: 0.0,
            sweep: -0.2
                + 1.2
                    * if letter {
                        (progress * TAU / 4.0).sin()
                    } else {
                        progress
                    },
        };
        if !animate {
            return visual;
        }
        match renderer {
            LyricsRenderer::Spring => {
                let (scale, lift, glow) = if line {
                    (1.0, 0.0, LINE_GLOW.sample(progress))
                } else if letter {
                    (
                        LETTER_SCALE.sample(progress),
                        LETTER_LIFT.sample(progress),
                        WORD_GLOW.sample(progress),
                    )
                } else {
                    (
                        WORD_SCALE.sample(progress),
                        WORD_LIFT.sample(progress),
                        WORD_GLOW.sample(progress),
                    )
                };
                visual.scale = sample_spring(
                    &mut self.scale,
                    scale,
                    frame,
                    0.88,
                    if letter { 0.8 } else { 0.64 },
                );
                visual.lift = sample_spring(
                    &mut self.lift,
                    lift,
                    frame,
                    1.45,
                    if letter { 0.75 } else { 0.52 },
                );
                visual.glow =
                    sample_spring(&mut self.glow, glow, frame, 1.18, 0.56).clamp(0.0, 1.0);
            }
            LyricsRenderer::Bloom => {
                let goal = if frame.position >= cue.start {
                    -0.0588
                } else {
                    0.0
                };
                visual.lift = sample_spring(
                    &mut self.lift,
                    goal,
                    frame,
                    5.0 / TAU,
                    if letter { 0.93 } else { 1.0 },
                );
                if let Some((index, count, start, end)) = cue.letter {
                    let duration = end.saturating_sub(start) as f64;
                    let stagger = (0.4 * duration / count as f64).min(400.0);
                    let phase = (2.0 * duration / count as f64).min(3000.0).max(1.0);
                    let age = frame.position.saturating_sub(start) as f64 - index as f64 * stagger;
                    let flame = if age < phase {
                        age / phase
                    } else {
                        2.0 - age / phase
                    };
                    let strength = ((duration - 1000.0) / 1000.0).clamp(0.0, 1.0);
                    let flame = css_ease(flame) * strength;
                    visual.scale = 1.0 + 0.14 * flame;
                    visual.glow = flame;
                    visual.spread = (index as f64 - (count - 1) as f64 * 0.5) * 0.07 * flame;
                }
            }
        }
        visual
    }
}

fn sample_spring(spring: &mut Spring, goal: f64, frame: Frame, hz: f64, damping: f64) -> f64 {
    if frame.reset {
        *spring = Spring::at(goal);
    }
    spring.step(goal, frame.dt, hz, damping)
}

fn css_ease(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..10 {
        let t = (low + high) * 0.5;
        let x = cubic(t, 0.25, 0.25);
        if x < progress {
            low = t;
        } else {
            high = t;
        }
    }
    cubic((low + high) * 0.5, 0.1, 1.0)
}

fn cubic(t: f64, first: f64, second: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * first * u * u * t + 3.0 * second * u * t * t + t * t * t
}

pub(super) fn letters(
    text: &str,
    cue: Cue,
    renderer: LyricsRenderer,
    background: bool,
) -> Option<Vec<&str>> {
    // Keep contextual and bidirectional shaping in the whole run. These scripts can safely
    // be emphasized one grapheme at a time, keeping combining marks with their base glyphs.
    let text = text.trim_end();
    if background && renderer == LyricsRenderer::Bloom
        || cue.end.saturating_sub(cue.start) < 1000
        || !text
            .graphemes(true)
            .filter_map(|grapheme| grapheme.chars().next())
            .all(|first| {
                matches!(first as u32, 0x0041..=0x024f | 0x0370..=0x052f | 0x1e00..=0x1fff)
                    || first.is_ascii_punctuation()
                    || first.is_ascii_digit()
            })
    {
        return None;
    }
    let graphemes: Vec<_> = text.graphemes(true).collect();
    let max_letters = if renderer == LyricsRenderer::Bloom {
        7
    } else {
        24
    };
    (2..=max_letters)
        .contains(&graphemes.len())
        .then_some(graphemes)
}

pub(super) fn dot(
    index: usize,
    position: u64,
    start: u64,
    end: u64,
    renderer: LyricsRenderer,
    animate: bool,
) -> (f64, f64, f64) {
    if !animate {
        return (1.0, 0.0, 0.7);
    }
    let duration = end.saturating_sub(start).max(1);
    let age = position.saturating_sub(start.saturating_add(50 * index as u64)) as f64;
    match renderer {
        LyricsRenderer::Spring => {
            let segment = (duration as f64 / 3.0).max(1.0);
            let local =
                (position.saturating_sub(start) as f64 / segment - index as f64).clamp(0.0, 1.0);
            (
                DOT_SCALE.sample(local),
                DOT_LIFT.sample(local),
                0.35 + 0.65 * (local / 0.6).min(1.0),
            )
        }
        LyricsRenderer::Bloom => {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn letters_keep_combining_marks_and_skip_contextual_scripts() {
        let cue = Cue {
            start: 5,
            end: 1005,
            letter: None,
        };
        assert_eq!(
            letters("Cafe\u{301} ", cue, LyricsRenderer::Spring, false),
            Some(vec!["C", "a", "f", "e\u{301}"])
        );
        assert!(letters("العربية", cue, LyricsRenderer::Spring, false).is_none());
        assert!(letters("alphabet", cue, LyricsRenderer::Bloom, false).is_none());
        assert!(letters("hello", cue, LyricsRenderer::Bloom, true).is_none());
        assert_eq!(cue.split(1, 3).start, 255);
        assert_eq!(cue.split(1, 3).end, 505);
    }

    #[test]
    fn malformed_zero_length_cue_lights_at_its_timestamp() {
        assert_eq!(progress(42, 43, 43), 0.0);
        assert_eq!(progress(43, 43, 43), 1.0);
    }
}
