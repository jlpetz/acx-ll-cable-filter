use llcable_audio::Level;
use llcable_control::Diagnostics;
use llcable_control::routing::StageReading;
use windows_reactor::*;

use super::{FeedState, caption, col, title};

fn count(n: u64) -> String {
    let mut text = n.to_string();
    let mut left = text.len();
    while left > 3 {
        left -= 3;
        text.insert(left, ',');
    }
    text
}

fn label(text: impl AsRef<str>) -> TextBlock {
    TextBlock::new().text(text).font_size(13.0).text_wrapping(TextWrapping::Wrap)
}

fn heading(text: impl AsRef<str>) -> TextBlock {
    label(text).font_weight(FontWeight::SEMI_BOLD)
}

fn value(subject: &str, metric: &str, text: String, alert: bool) -> TextBlock {
    let name = if alert { format!("{subject}, {metric}, error, {text}") } else { format!("{subject}, {metric}, {text}") };
    let cell = if alert {
        label(format!("! {text}")).foreground(ThemeBrush::SystemCritical).font_weight(FontWeight::SEMI_BOLD)
    } else {
        label(text)
    };
    cell.horizontal_alignment(HorizontalAlignment::Right).automation_name(name)
}

/// All rows use the same tracks. Only the window width determines their size, so a counter gaining a digit cannot move its neighbours.
fn table(columns: impl IntoIterator<Item = GridLength>, rows: Vec<Vec<TextBlock>>) -> View {
    let height = rows.len();
    let cells = rows.into_iter().enumerate().flat_map(|(row, cells)| {
        cells.into_iter().enumerate().map(move |(column, cell)| cell.grid_column(column as i32).grid_row(row as i32))
    });
    Grid::new()
        .columns(columns)
        .rows(std::iter::repeat_n(GridLength::Auto, height))
        .row_spacing(3.0)
        .column_spacing(12.0)
        .children(cells.map(View::from).collect::<Vec<_>>())
        .into()
}

pub(super) fn cable_properties(cable: &str, d: &Diagnostics) -> View {
    let period = if d.packet_frames == 0 {
        "Idle".to_owned()
    } else {
        format!("{} frames · {:.2} ms", count(d.packet_frames.into()), d.packet_frames as f32 / 48.0)
    };
    let properties = [
        ("Open capture streams", count(d.capture_streams.into())),
        ("Reader period", period),
        ("Worst timer lateness (lifetime)", format!("{} µs", count(d.timer_late_max_us))),
    ];
    let headers = properties.iter().map(|(name, _)| heading(*name).horizontal_alignment(HorizontalAlignment::Right)).collect();
    let cells = properties.into_iter().map(|(name, text)| value(cable, name, text, false)).collect();
    table([GridLength::STAR; 3], vec![headers, cells])
        .tooltip("Worst timer lateness is the highest capture timer delay since this cable device started.")
}

fn cable_loss_rows(cable: &str, d: &Diagnostics, losses: (u64, Option<u64>)) -> Vec<Vec<TextBlock>> {
    let mut rows = vec![vec![
        heading("Cable losses"),
        heading("Since reset").horizontal_alignment(HorizontalAlignment::Right),
        heading("Device total").horizontal_alignment(HorizontalAlignment::Right),
    ]];
    for (name, recent, lifetime) in [
        ("Capture underrun frames", Some(losses.0), Some(d.underrun_frames)),
        ("Missing playback packets", losses.1, d.render_lost_packets),
    ] {
        let mut row = vec![label(name)];
        for (period, n, highlight_loss) in [("since reset", recent, true), ("device total", lifetime, false)] {
            let metric = format!("{name}, {period}");
            row.push(match n {
                Some(n) => value(cable, &metric, count(n), highlight_loss && n > 0),
                None => value(cable, &metric, "Unavailable".into(), false),
            });
        }
        rows.push(row);
    }
    rows
}

pub(super) fn cable_losses(cable: &str, d: &Diagnostics, losses: (u64, Option<u64>)) -> View {
    table([GridLength::Star(1.2), GridLength::STAR, GridLength::STAR], cable_loss_rows(cable, d, losses))
}

type Channel<'a> = (&'a str, &'a str, &'a Level, FeedState);

fn route_groups<'a>(channels: &'a [Channel<'a>], width: f64) -> impl Iterator<Item = &'a [Channel<'a>]> {
    // Leave space for the card, scroll bar and metric labels. Extra endpoints continue in a new group at narrow window widths.
    channels.chunks((((width - 210.0) / 180.0) as usize).max(1))
}

fn route_rows(group: &[Channel<'_>]) -> Vec<Vec<TextBlock>> {
    let names: Vec<_> = group.iter().map(|(role, name, _, _)| format!("{role} · {name}")).collect();
    let mut header = vec![heading("Frames")];
    for ((_, _, _, state), name) in group.iter().zip(&names) {
        let cell = match state {
            FeedState::Active => heading(name),
            FeedState::Paused => heading(format!("{name} · Paused")).automation_name(format!("{name}, feed paused")),
            FeedState::Offline => {
                heading(format!("! {name} · Offline")).foreground(ThemeBrush::SystemCritical).automation_name(format!("{name}, offline"))
            }
        };
        header.push(cell.horizontal_alignment(HorizontalAlignment::Right));
    }
    let metric_row = |metric: &str, get: fn(&Level) -> u64, highlight_loss: bool| {
        let mut row = vec![label(metric)];
        let metric = format!("{metric} frames");
        for ((_, _, level, _), name) in group.iter().zip(&names) {
            let n = get(level);
            row.push(value(name, &metric, count(n), highlight_loss && n > 0));
        }
        row
    };
    vec![
        header,
        metric_row("Packet size", |l| l.period_frames.into(), false),
        metric_row("Processed", |l| l.frames, false),
        metric_row("Startup silence", |l| l.startup_silent_frames, false),
        metric_row("Dropped", |l| l.dropped_frames, true),
        metric_row("Underrun", |l| l.underrun_frames, true),
    ]
}

pub(super) fn route_levels(channels: &[Channel<'_>], width: f64) -> View {
    let groups = route_groups(channels, width).map(|group| {
        let columns = std::iter::once(GridLength::Pixel(122.0)).chain(std::iter::repeat_n(GridLength::STAR, group.len()));
        table(columns, route_rows(group))
    });
    col(groups.collect())
}

fn effect_rows(stage: &str, reading: StageReading) -> Vec<Vec<TextBlock>> {
    let mut rows = Vec::new();
    let mut add = |name: &str, text: String, alert| rows.push(vec![label(name), value(stage, name, text, alert)]);
    for (name, level, unit) in
        [("Input peak", reading.input_peak, "dBFS"), ("Output peak", reading.output_peak, "dBFS"), ("Gain", reading.gain, "dB")]
    {
        if let Some(v) = level {
            let db = if v > 0.0 { format!("{:.1}", 20.0 * v.log10()) } else { "−∞".into() };
            add(name, format!("{db} {unit}"), false);
        }
    }
    if let Some(open) = reading.gate_open {
        add("Gate", if open { "Open" } else { "Closed" }.into(), false);
    }
    if let Some(v) = reading.speech_probability {
        add("Speech probability", format!("{:.0}%", v * 100.0), false);
    }
    if let Some(v) = reading.worker_misses {
        add("Worker misses", count(v), v > 0);
    }
    if let Some(v) = reading.echo_delay_ms {
        add("Echo delay", format!("{v:.1} ms"), false);
    }
    if let Some(v) = reading.erle_db {
        add("Echo reduction", format!("{v:.1} dB"), false);
    }
    rows
}

pub(super) fn effect(stage: &str, reading: StageReading) -> View {
    let rows = effect_rows(stage, reading);
    col(vec![title(stage, 14.0), if rows.is_empty() { caption("Waiting for samples") } else { table([GridLength::STAR; 2], rows) }])
}

#[cfg(test)]
mod tests {
    use super::*;

    // Compare the actual Reactor declarations supplied to the Grid, including their accessible name, colour and alignment.
    fn reading(text: &str, name: &str, alert: bool) -> TextBlock {
        let cell = label(text);
        let styled = if alert { cell.foreground(ThemeBrush::SystemCritical).font_weight(FontWeight::SEMI_BOLD) } else { cell };
        styled.horizontal_alignment(HorizontalAlignment::Right).automation_name(name)
    }

    #[test]
    fn a_reset_clears_the_cable_alarm_and_preserves_the_device_totals() {
        let stats = Diagnostics { underrun_frames: 1_069, render_lost_packets: Some(2), ..Default::default() };
        let before = cable_loss_rows("LLCable-B", &stats, (17, Some(1)));
        let after = cable_loss_rows("LLCable-B", &stats, (0, Some(0)));
        for (i, (kind, loss, total)) in
            [("Capture underrun frames", "17", "1,069"), ("Missing playback packets", "1", "2")].into_iter().enumerate()
        {
            assert_eq!(before[i + 1][1], reading(&format!("! {loss}"), &format!("LLCable-B, {kind}, since reset, error, {loss}"), true));
            assert_eq!(after[i + 1][1], reading("0", &format!("LLCable-B, {kind}, since reset, 0"), false));
            assert_eq!(after[i + 1][2], reading(total, &format!("LLCable-B, {kind}, device total, {total}"), false));
        }
    }

    #[test]
    fn wide_and_narrow_route_tables_keep_the_exact_counts_and_distinguish_startup_silence_from_loss() {
        let mic = Level { frames: 4_294_967_296, dropped_frames: 23, underrun_frames: 3, startup_silent_frames: 128, ..Default::default() };
        let cable = Level { frames: 19_284, ..Default::default() };
        let other = Level { frames: 57_421, ..Default::default() };
        let channels = [
            ("Input", "Studio mic", &mic, FeedState::Active),
            ("Output", "LLCable-A", &cable, FeedState::Paused),
            ("Output", "LLCable-B", &other, FeedState::Offline),
        ];
        for (width, count) in [(1000., 1), (560., 3)] {
            let groups: Vec<_> = route_groups(&channels, width).map(route_rows).collect();
            assert_eq!(groups.len(), count);
            assert_eq!(groups.iter().map(|rows| rows[0].len() - 1).sum::<usize>(), 3);
            let cells: Vec<_> = groups.into_iter().flatten().flatten().collect();
            for (name, metric, value, alert) in [
                ("Input · Studio mic", "Processed", "4,294,967,296", false),
                ("Input · Studio mic", "Dropped", "23", true),
                ("Input · Studio mic", "Underrun", "3", true),
                ("Input · Studio mic", "Startup silence", "128", false),
                ("Output · LLCable-A", "Processed", "19,284", false),
                ("Output · LLCable-B", "Processed", "57,421", false),
            ] {
                let text = if alert { format!("! {value}") } else { value.into() };
                let state = if alert { "error, " } else { "" };
                assert!(cells.contains(&reading(&text, &format!("{name}, {metric} frames, {state}{value}"), alert)), "{text}");
            }
            assert!(
                cells.contains(
                    &heading("Output · LLCable-A · Paused")
                        .automation_name("Output · LLCable-A, feed paused")
                        .horizontal_alignment(HorizontalAlignment::Right)
                )
            );
            assert!(
                cells.contains(
                    &heading("! Output · LLCable-B · Offline")
                        .foreground(ThemeBrush::SystemCritical)
                        .automation_name("Output · LLCable-B, offline")
                        .horizontal_alignment(HorizontalAlignment::Right)
                )
            );
        }
    }

    #[test]
    fn an_effect_worker_miss_is_visible_and_named_for_its_stage() {
        let rows = effect_rows("Voice effect", StageReading { worker_misses: Some(12_345), ..Default::default() });
        assert_eq!(rows[0][1], reading("! 12,345", "Voice effect, Worker misses, error, 12,345", true));
    }
}
