//! Morph options: how the baked morph is *timed*.
//!
//! The simulation is baked once and never depends on anything here. These options only decide
//! which moment of the bake is shown at which moment of real time, so changing them never
//! re-simulates, and the live preview and exports read exactly the same timeline:
//!
//! ```text
//!  |-- delay before --|------ morph (eased) ------|-- delay after --|
//!   first frame held     morph_secs, exact length     last frame held
//! ```

use serde::{Deserialize, Serialize};

pub const MAX_DELAY_SECS: f32 = 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Easing {
    #[default]
    Linear,
    SmoothStep,
    SmootherStep,
    SineIn,
    SineOut,
    SineInOut,
    QuadIn,
    QuadOut,
    QuadInOut,
    CubicIn,
    CubicOut,
    CubicInOut,
    QuartIn,
    QuartOut,
    QuartInOut,
    QuintIn,
    QuintOut,
    QuintInOut,
    ExpoIn,
    ExpoOut,
    ExpoInOut,
    CircIn,
    CircOut,
    CircInOut,
    BounceIn,
    BounceOut,
    BounceInOut,
}

use Easing::*;

impl Easing {
    /// Menu order, grouped like the usual easing cheat-sheets.
    pub const GROUPS: &'static [(&'static str, &'static [Easing])] = &[
        ("basic", &[Linear, SmoothStep, SmootherStep]),
        ("sine", &[SineIn, SineOut, SineInOut]),
        ("quad", &[QuadIn, QuadOut, QuadInOut]),
        ("cubic", &[CubicIn, CubicOut, CubicInOut]),
        ("quart", &[QuartIn, QuartOut, QuartInOut]),
        ("quint", &[QuintIn, QuintOut, QuintInOut]),
        ("expo", &[ExpoIn, ExpoOut, ExpoInOut]),
        ("circ", &[CircIn, CircOut, CircInOut]),
        ("bounce", &[BounceIn, BounceOut, BounceInOut]),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Linear => "linear",
            SmoothStep => "smoothstep",
            SmootherStep => "smootherstep",
            SineIn => "sine in",
            SineOut => "sine out",
            SineInOut => "sine in-out",
            QuadIn => "quad in",
            QuadOut => "quad out",
            QuadInOut => "quad in-out",
            CubicIn => "cubic in",
            CubicOut => "cubic out",
            CubicInOut => "cubic in-out",
            QuartIn => "quart in",
            QuartOut => "quart out",
            QuartInOut => "quart in-out",
            QuintIn => "quint in",
            QuintOut => "quint out",
            QuintInOut => "quint in-out",
            ExpoIn => "expo in",
            ExpoOut => "expo out",
            ExpoInOut => "expo in-out",
            CircIn => "circ in",
            CircOut => "circ out",
            CircInOut => "circ in-out",
            BounceIn => "bounce in",
            BounceOut => "bounce out",
            BounceInOut => "bounce in-out",
        }
    }

    /// Maps linear progress `t` (0..=1) to eased progress. Always returns 0 at 0 and 1 at 1,
    /// and stays inside 0..=1 (the baked morph cannot be played past its ends).
    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        use std::f64::consts::PI;
        let v = match self {
            Linear => t,
            SmoothStep => t * t * (3.0 - 2.0 * t),
            SmootherStep => t * t * t * (t * (t * 6.0 - 15.0) + 10.0),
            SineIn => 1.0 - (t * PI / 2.0).cos(),
            SineOut => (t * PI / 2.0).sin(),
            SineInOut => -((PI * t).cos() - 1.0) / 2.0,
            QuadIn => t * t,
            QuadOut => 1.0 - (1.0 - t) * (1.0 - t),
            QuadInOut => in_out(t, |x| x * x),
            CubicIn => t.powi(3),
            CubicOut => 1.0 - (1.0 - t).powi(3),
            CubicInOut => in_out(t, |x| x.powi(3)),
            QuartIn => t.powi(4),
            QuartOut => 1.0 - (1.0 - t).powi(4),
            QuartInOut => in_out(t, |x| x.powi(4)),
            QuintIn => t.powi(5),
            QuintOut => 1.0 - (1.0 - t).powi(5),
            QuintInOut => in_out(t, |x| x.powi(5)),
            ExpoIn => expo_in(t),
            ExpoOut => 1.0 - expo_in(1.0 - t),
            ExpoInOut => in_out(t, expo_in),
            CircIn => 1.0 - (1.0 - t * t).sqrt(),
            CircOut => (1.0 - (t - 1.0) * (t - 1.0)).sqrt(),
            CircInOut => in_out(t, |x| 1.0 - (1.0 - x * x).sqrt()),
            BounceIn => 1.0 - bounce_out(1.0 - t),
            BounceOut => bounce_out(t),
            BounceInOut => {
                if t < 0.5 {
                    (1.0 - bounce_out(1.0 - 2.0 * t)) / 2.0
                } else {
                    (1.0 + bounce_out(2.0 * t - 1.0)) / 2.0
                }
            }
        };
        v.clamp(0.0, 1.0)
    }
}

/// Builds an in-out curve from an "in" curve `f` (with f(0)=0, f(1)=1).
fn in_out(t: f64, f: impl Fn(f64) -> f64) -> f64 {
    if t < 0.5 {
        f(2.0 * t) / 2.0
    } else {
        1.0 - f(2.0 * (1.0 - t)) / 2.0
    }
}

/// 2^(10(t-1)) rescaled so it is exactly 0 at t=0 and 1 at t=1.
fn expo_in(t: f64) -> f64 {
    if t <= 0.0 {
        0.0
    } else {
        ((10.0 * (t - 1.0)).exp2() - 2f64.powi(-10)) / (1.0 - 2f64.powi(-10))
    }
}

fn bounce_out(t: f64) -> f64 {
    const N1: f64 = 7.5625;
    const D1: f64 = 2.75;
    if t < 1.0 / D1 {
        N1 * t * t
    } else if t < 2.0 / D1 {
        let t = t - 1.5 / D1;
        N1 * t * t + 0.75
    } else if t < 2.5 / D1 {
        let t = t - 2.25 / D1;
        N1 * t * t + 0.9375
    } else {
        let t = t - 2.625 / D1;
        N1 * t * t + 0.984375
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MorphOptions {
    pub easing: Easing,
    /// seconds the first frame is held before the morph starts
    pub delay_before: f32,
    /// seconds the last frame is held after the morph ends
    pub delay_after: f32,
}

impl Default for MorphOptions {
    /// The defaults reproduce the plain morph: linear, no delays.
    fn default() -> Self {
        Self {
            easing: Easing::Linear,
            delay_before: 0.0,
            delay_after: 0.0,
        }
    }
}

impl MorphOptions {
    fn before(&self) -> f64 {
        self.delay_before.clamp(0.0, MAX_DELAY_SECS) as f64
    }

    fn after(&self) -> f64 {
        self.delay_after.clamp(0.0, MAX_DELAY_SECS) as f64
    }

    /// Length of the whole timeline: delay before + morph + delay after.
    pub fn total_secs(&self, morph_secs: f64) -> f64 {
        self.before() + morph_secs + self.after()
    }

    /// How far through the baked morph (0..=1) the timeline is at `time` seconds.
    pub fn progress_at(&self, time: f64, morph_secs: f64) -> f64 {
        let m = ((time - self.before()) / morph_secs.max(1e-6)).clamp(0.0, 1.0);
        self.easing.apply(m)
    }
}

/// What the user did in the options window this frame.
#[derive(Default)]
pub struct OptionsResponse {
    /// something changed and was released: replay so the effect is visible right away
    pub replay: bool,
}

/// The contents of the "morph options" window.
///
/// `morph_secs` is the morph length (edited here too); `playhead` is where the preview is on
/// the timeline, in seconds, drawn as a dot on the curve.
pub fn ui(
    ui: &mut egui::Ui,
    opts: &mut MorphOptions,
    morph_secs: &mut f32,
    playhead: Option<f64>,
) -> OptionsResponse {
    let mut out = OptionsResponse::default();

    // Changing the length replays the morph at the new speed, so the effect is visible in
    // the app right away (not just in saved gifs). The bake does not depend on the length,
    // so nothing is simulated again. While dragging it keeps playing live; it restarts on
    // release.
    let length = ui.add(
        egui::Slider::new(morph_secs, 1.0..=60.0)
            .logarithmic(true)
            .text("morph length")
            .suffix(" s"),
    );
    if length.drag_stopped() || (length.changed() && !length.dragged()) {
        out.replay = true;
    }
    let morph_secs = (*morph_secs).max(0.05) as f64;

    ui.add_space(6.0);
    ui.label("easing");
    let before = opts.easing;
    egui::ComboBox::from_id_salt("morph_easing")
        .selected_text(opts.easing.label())
        .height(360.0)
        .show_ui(ui, |ui| {
            for (group, items) in Easing::GROUPS {
                ui.label(egui::RichText::new(*group).weak().small());
                for &e in *items {
                    ui.selectable_value(&mut opts.easing, e, e.label());
                }
            }
        });
    if opts.easing != before {
        out.replay = true;
    }

    ui.add_space(6.0);
    for (value, text, hint) in [
        (
            &mut opts.delay_before,
            "delay before",
            "how long the first frame is held before the morph starts",
        ),
        (
            &mut opts.delay_after,
            "delay after",
            "how long the last frame is held after the morph ends",
        ),
    ] {
        let r = ui
            .add(
                egui::Slider::new(value, 0.0..=MAX_DELAY_SECS)
                    .step_by(0.1)
                    .fixed_decimals(1)
                    .text(text)
                    .suffix(" s"),
            )
            .on_hover_text(hint);
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            out.replay = true;
        }
    }

    ui.add_space(6.0);
    curve(ui, opts, morph_secs, playhead);

    let total = opts.total_secs(morph_secs);
    ui.label(
        egui::RichText::new(format!(
            "{:.1} s wait + {:.1} s morph + {:.1} s wait = {:.1} s",
            opts.before(),
            morph_secs,
            opts.after(),
            total
        ))
        .weak()
        .small(),
    );

    ui.add_space(4.0);
    if ui
        .add_enabled(*opts != MorphOptions::default(), egui::Button::new("reset"))
        .on_hover_text("linear, no delays")
        .clicked()
    {
        *opts = MorphOptions::default();
        out.replay = true;
    }
    out
}

/// Progress over the whole timeline, so the waits show up as flat stretches.
fn curve(ui: &mut egui::Ui, opts: &MorphOptions, morph_secs: f64, playhead: Option<f64>) {
    let width = ui.available_width().clamp(160.0, 320.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 90.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    painter.rect_stroke(
        rect,
        4.0,
        visuals.widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(6.0);
    let total = opts.total_secs(morph_secs).max(1e-6);
    let to_screen = |time: f64, p: f64| {
        egui::pos2(
            inner.left() + (time / total) as f32 * inner.width(),
            inner.bottom() - p as f32 * inner.height(),
        )
    };

    let n = 160;
    let points: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let time = total * i as f64 / n as f64;
            to_screen(time, opts.progress_at(time, morph_secs))
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.8_f32, visuals.hyperlink_color),
    ));

    if let Some(t) = playhead {
        let t = t.clamp(0.0, total);
        let x = to_screen(t, 0.0).x;
        painter.line_segment(
            [egui::pos2(x, inner.top()), egui::pos2(x, inner.bottom())],
            egui::Stroke::new(1.0_f32, visuals.weak_text_color()),
        );
        painter.circle_filled(
            to_screen(t, opts.progress_at(t, morph_secs)),
            3.5,
            visuals.strong_text_color(),
        );
    }
}
