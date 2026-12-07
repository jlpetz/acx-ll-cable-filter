//! The meters and the live latency readout (gui.md sections 4 and 5): a child component with its own
//! re-armed telemetry timer, so a 20 Hz tick re-renders only this small view, not the whole window
//! (windows-reactor.md pitfall 6). The window suspends the timer when minimized.
//!
//! The timer runs at 20 Hz while the engine runs and either section is shown, at 2 Hz while the
//! engine is stopped (to notice it start), and not at all while both are hidden: the window's own
//! 2 Hz status waiter is the clock then.

use std::sync::Arc;
use std::time::Duration;

use llcable_control::voice::{Engine, EngineState, MeterSnapshot, TelemetrySnapshot};
use windows_reactor::*;

use crate::meter::{self, CLIP_RED};
use crate::widgets::{card, secondary, show_switch};
use crate::{SharedEngine, format};

/// 20 Hz: the meters' rate while the engine runs.
const FAST_TICK: Duration = Duration::from_millis(50);
/// 2 Hz while the engine isn't running: nothing moves, but a start shows within half a second.
const SLOW_TICK: Duration = Duration::from_millis(500);

/// What the window hands the live section. Compared on every window render: the engine by pointer,
/// the callbacks by identity (captureless mappers keep it across renders).
#[derive(Clone, PartialEq)]
pub(crate) struct LiveInput {
    pub engine: SharedEngine,
    /// `processing.meters_enabled`: the "Show meters" toggle.
    pub show_meters: bool,
    /// `processing.latency_readout_enabled`: the "Live readout" toggle.
    pub show_readout: bool,
    pub minimized: bool,
    pub direct: bool,
    /// The meters' track width ([`crate::widgets::track_width`]).
    pub track: f64,
    pub on_show_meters: Callback<bool>,
    pub on_show_readout: Callback<bool>,
}

impl LiveInput {
    fn visible(&self) -> bool {
        !self.minimized && (self.show_meters || self.show_readout)
    }
}

pub(crate) enum LiveMsg {
    Tick,
    /// The CLIP badge was clicked.
    ResetClip,
}

pub(crate) struct Live {
    engine: Arc<Engine>,
    visible: bool,
    telemetry: TelemetrySnapshot,
    /// Dropping the timer cancels delivery when the meters are hidden or their component unmounts.
    feed: Option<ComponentTimer>,
}

impl Live {
    fn ensure_feed(&mut self, context: &ComponentContext<Self>) {
        if !self.visible {
            self.feed = None;
            return;
        }
        if self.feed.is_none() {
            let tick = if self.telemetry.state == EngineState::Running { FAST_TICK } else { SLOW_TICK };
            self.feed = Some(context.set_timeout(tick, LiveMsg::Tick));
        }
    }

    fn meters(&self, track: f64, context: &ViewContext<Self>) -> View {
        let t = &self.telemetry;
        let running = t.state == EngineState::Running;
        // Not running: the atomics hold the last run's values, so show empty bars instead
        let shown = |m: MeterSnapshot| {
            if running { m } else { MeterSnapshot { peak_dbfs: f32::NEG_INFINITY, rms_dbfs: f32::NEG_INFINITY } }
        };
        let numbers = |m: MeterSnapshot| if running { format::meter_numbers(m) } else { format::DASH.to_owned() };
        let near_clip: View =
            if running && t.near_clip { secondary("Near clipping: turn the mic's gain down").into() } else { View::from(Border::new()) };
        let output_extra: View = if running { secondary(format::reduction_and_speech(t)).into() } else { View::from(Border::new()) };
        StackPanel::new()
            .spacing(6.0)
            .children((
                meter_header("Input", numbers(t.input), clip_badge(t.clip_latched, context), 0.0),
                meter::bar(shown(t.input), track),
                near_clip,
                meter_header("Output", numbers(t.output), View::from(Border::new()), 6.0),
                meter::bar(shown(t.output), track),
                output_extra,
            ))
            .into()
    }

    fn readout(&self, direct: bool) -> View {
        let t = &self.telemetry;
        let note = secondary(if direct {
            "The driver reader supplies the output clock while a recording app is active. Recorder delivery is measured separately."
        } else {
            "Excludes the cable's own buffer and the receiving app."
        });
        if t.state != EngineState::Running {
            return StackPanel::new().spacing(4.0).children((secondary("Shown while the filter runs."), note)).into();
        }
        StackPanel::new()
            .spacing(4.0)
            .children((
                TextBlock::new().text(format::pipeline(t)).font_weight(FontWeight::SEMI_BOLD),
                TextBlock::new().text(format::budget(t)).text_wrapping(TextWrapping::Wrap),
                TextBlock::new().text(format::clocks(t)).text_wrapping(TextWrapping::Wrap),
                TextBlock::new().text(format::streams(t, direct)).text_wrapping(TextWrapping::Wrap),
                TextBlock::new().text(format::cpu(t)).text_wrapping(TextWrapping::Wrap),
                TextBlock::new().text(format::dropouts(t)).text_wrapping(TextWrapping::Wrap),
                TextBlock::new().text(format::allocations(t)).text_wrapping(TextWrapping::Wrap),
                note,
            ))
            .into()
    }
}

/// A meter's header row: its name, its numbers, and the clip badge (input only) at the right.
/// `top` adds air above the second meter.
fn meter_header(name: &str, numbers: String, badge: View, top: f64) -> View {
    Grid::new()
        .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .margin(Thickness::new(0.0, top, 0.0, 0.0))
        .children((
            TextBlock::new().text(name).font_weight(FontWeight::SEMI_BOLD).vertical_alignment(VerticalAlignment::Center).grid_column(0),
            TextBlock::new()
                .text(numbers)
                .opacity(0.72)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(1)
                .tooltip("The bar starts at −60 dBFS. Levels at or below −120 dBFS display as −∞."),
            Border::new().grid_column(2).vertical_alignment(VerticalAlignment::Center).content(badge),
        ))
        .into()
}

/// The "CLIP" badge: red once the input has clipped, until clicked (which resets the engine's latch).
fn clip_badge(latched: bool, context: &ViewContext<Live>) -> View {
    let (fill, text, opacity): (Brush, Brush, f64) = if latched {
        (CLIP_RED.into(), Color::rgb(0xFF, 0xFF, 0xFF).into(), 1.0)
    } else {
        (Color::transparent().into(), ThemeBrush::PrimaryText.into(), 0.45)
    };
    Button::new()
        .style(ButtonStyle::Subtle)
        .on_click(context.callback(|()| LiveMsg::ResetClip))
        .content(
            Border::new()
                .background(fill)
                .border_brush(ThemeBrush::CardStroke)
                .border_thickness(1.0)
                .corner_radius(4.0)
                .padding(Thickness::xy(6.0, 1.0))
                .content(TextBlock::new().text("CLIP").font_size(11.0).font_weight(FontWeight::BOLD).foreground(text).opacity(opacity)),
        )
        .tooltip(if latched { "The input clipped. Click to reset." } else { "Lights when the input clips, until clicked." })
}

impl Component for Live {
    type Input = LiveInput;
    type Message = LiveMsg;

    fn create(input: &LiveInput, context: &ComponentContext<Self>) -> Self {
        let engine = Arc::clone(&input.engine.0);
        let telemetry = engine.telemetry();
        let mut live = Self { engine, visible: input.visible(), telemetry, feed: None };
        live.ensure_feed(context);
        live
    }

    fn input_changed(&mut self, input: &LiveInput, context: &ComponentContext<Self>) {
        self.engine = Arc::clone(&input.engine.0);
        if input.visible() && !self.visible {
            // Shown again: the snapshot is as old as the hiding, so don't draw it for a tick
            self.telemetry = self.engine.telemetry();
        }
        self.visible = input.visible();
        self.ensure_feed(context);
    }

    fn update(&mut self, message: LiveMsg, context: &ComponentContext<Self>) {
        match message {
            LiveMsg::Tick => {
                self.feed = None;
                if self.visible {
                    self.telemetry = self.engine.telemetry();
                }
            }
            LiveMsg::ResetClip => {
                // Cheap: one atomic store. Cleared here too, so the badge doesn't wait for the next tick.
                self.engine.reset_clip();
                self.telemetry.clip_latched = false;
            }
        }
        self.ensure_feed(context);
    }

    fn view(&self, input: &LiveInput, context: &mut ViewContext<Self>) -> View {
        let meters = if input.show_meters { self.meters(input.track, context) } else { View::from(Border::new()) };
        let readout = if input.show_readout { self.readout(input.direct) } else { View::from(Border::new()) };
        StackPanel::new()
            .spacing(crate::widgets::SECTION_SPACING)
            .children((
                card("Meters", Some(show_switch("Show meters", input.show_meters, input.on_show_meters.clone())), meters),
                card("Latency", Some(show_switch("Live readout", input.show_readout, input.on_show_readout.clone())), readout),
            ))
            .into()
    }
}
