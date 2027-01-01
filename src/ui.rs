use crate::{
    assets::AssetsInfo,
    history::History,
    model::{
        CpuStatus, DiskStatus, GpuStatus, InferenceState, InferenceStatus, LogEntry, MemoryStatus,
        RequestRecord, Snapshot,
    },
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{
        Axis, Block, BorderType, Borders, Cell, Chart, Dataset, GraphType, Paragraph, Row,
        Scrollbar, ScrollbarOrientation, ScrollbarState, Table, Wrap,
    },
    Frame,
};
use std::collections::VecDeque;

// Tokyo Night-inspired palette.
const BACKGROUND: Color = Color::Rgb(26, 27, 38);
const FOREGROUND: Color = Color::Rgb(192, 202, 245);
const MUTED: Color = Color::Rgb(86, 95, 137);
const BORDER: Color = Color::Rgb(68, 75, 106);
const CYAN: Color = Color::Rgb(125, 207, 255);
const GREEN: Color = Color::Rgb(158, 206, 106);
const YELLOW: Color = Color::Rgb(224, 175, 104);
const RED: Color = Color::Rgb(247, 118, 142);
const ORANGE: Color = Color::Rgb(255, 120, 70);
const LOGO_WHITE: Color = Color::Rgb(255, 255, 255);
const LOGO_TAIL: Color = Color::Rgb(255, 200, 150);
const LOGO_TAIL_FADE: Color = Color::Rgb(255, 150, 90);
const MAX_DASHBOARD_WIDTH: u16 = 140;
const MAX_DASHBOARD_HEIGHT: u16 = 30;
const LONG_REQUEST_DURATION_S: f64 = 5.0;
const KEYHOLE_LOGO: [&str; 6] = [
    r#"   .---------.   _  __           _           _      "#,
    r#"  /   .-.     | | |/ /___  _   _| |__   ___ | | ___ "#,
    r#" |   (   )    | | ' // _ \| | | | '_ \ / _ \| |/ _ \"#,
    r#" |    / \     | | . \  __/| |_| | | | | (_) | |  __/"#,
    r#" |   /___\   /  |_|\_\___| \__, |_| |_|\___/|_|\___|"#,
    r#" '----------'              |___/"#,
];
const PARTIAL_BAR: char = '╾';
const SPARKLINE_BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Trends,
    Hardware,
    Requests,
    Log,
    Crashes,
    Connection,
    Assets,
}

impl Tab {
    const ALL: [Tab; 8] = [
        Tab::Overview,
        Tab::Trends,
        Tab::Hardware,
        Tab::Requests,
        Tab::Log,
        Tab::Crashes,
        Tab::Connection,
        Tab::Assets,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap()
    }

    pub fn from_digit(digit: char) -> Option<Self> {
        let index = digit.to_digit(10)?.checked_sub(1)? as usize;
        Self::ALL.get(index).copied()
    }

    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    pub fn previous(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

fn base_style() -> Style {
    Style::default().fg(FOREGROUND).bg(BACKGROUND)
}

fn muted_style() -> Style {
    Style::default().fg(MUTED).bg(BACKGROUND)
}

fn border_style() -> Style {
    Style::default().fg(BORDER).bg(BACKGROUND)
}

fn colored_style(color: Color) -> Style {
    Style::default().fg(color).bg(BACKGROUND)
}

fn emphasized_style(color: Color) -> Style {
    colored_style(color).add_modifier(Modifier::BOLD)
}

fn request_duration_style(duration: Option<f64>, color: Color) -> Style {
    if duration.is_some_and(|seconds| seconds >= LONG_REQUEST_DURATION_S) {
        colored_style(color)
    } else {
        muted_style()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub port: u16,
    pub lan_addresses: Option<String>,
    pub api_key: Option<String>,
}

pub struct TabData<'a> {
    pub log_lines: &'a [LogEntry],
    pub requests: &'a [RequestRecord],
    pub connection: &'a ConnectionInfo,
    pub assets: &'a AssetsInfo,
    pub log_scroll: usize,
    pub logo_tick: u64,
}

pub fn draw(
    frame: &mut Frame,
    snapshot: &Snapshot,
    history: &History,
    data: TabData,
    selected_tab: Tab,
) -> Vec<(Rect, Tab)> {
    let terminal_area = frame.area();
    frame
        .buffer_mut()
        .set_style(terminal_area, Style::default().bg(BACKGROUND));
    let area = centered_area(frame.area(), MAX_DASHBOARD_WIDTH, MAX_DASHBOARD_HEIGHT);
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style())
        .title("Keyhole Control");
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
    let mut regions = draw_tab_bar(frame, rows[0], selected_tab);
    match selected_tab {
        Tab::Overview => {
            regions.extend(draw_overview(frame, rows[1], snapshot, data.logo_tick));
        }
        Tab::Trends => draw_trends(frame, rows[1], history),
        Tab::Hardware => draw_hardware(frame, rows[1], snapshot),
        Tab::Log => draw_log(frame, rows[1], data.log_lines, data.log_scroll),
        Tab::Crashes => draw_crashes(
            frame,
            rows[1],
            snapshot.inference.error.as_deref(),
            data.log_scroll,
        ),
        Tab::Requests => draw_requests(frame, rows[1], data.requests),
        Tab::Connection => draw_connection(frame, rows[1], data.connection),
        Tab::Assets => draw_assets(frame, rows[1], data.assets),
    }
    let scroll_hint = if matches!(selected_tab, Tab::Log | Tab::Crashes) {
        "  Up/Down scroll"
    } else {
        ""
    };
    let restart_hint = if snapshot.inference.state == InferenceState::Error {
        "  r restart"
    } else {
        ""
    };
    let footer = format!("1-8/click panes  Tab/Left/Right tabs  q quit{scroll_hint}{restart_hint}");
    frame.render_widget(Paragraph::new(footer).style(muted_style()), rows[2]);
    regions
}

/// Returns the tab for the clicked terminal cell, if it lies in a clickable region.
pub fn tab_at(regions: &[(Rect, Tab)], x: u16, y: u16) -> Option<Tab> {
    regions
        .iter()
        .find(|(area, _)| {
            x >= area.x
                && x < area.x.saturating_add(area.width)
                && y >= area.y
                && y < area.y.saturating_add(area.height)
        })
        .map(|(_, tab)| *tab)
}

fn draw_tab_bar(frame: &mut Frame, area: Rect, selected: Tab) -> Vec<(Rect, Tab)> {
    let titles = [
        "Overview",
        "Trends",
        "Hardware",
        "Requests",
        "Log",
        "Crashes",
        "Connection",
        "Assets",
    ];
    let mut spans = Vec::new();
    let mut regions = Vec::new();
    let mut x = area.x;
    for (index, title) in titles.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  ", muted_style()));
            x += 2;
        }
        let width = title.chars().count() as u16 + 2;
        regions.push((
            Rect {
                x,
                y: area.y,
                width,
                height: 1,
            },
            Tab::ALL[index],
        ));
        let style = if index == selected.index() {
            Style::default()
                .fg(ORANGE)
                .bg(BACKGROUND)
                .add_modifier(Modifier::BOLD)
        } else {
            base_style()
        };
        spans.push(Span::styled(format!(" {title} "), style));
        x += width;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(base_style()), area);
    regions
}

fn draw_overview(
    frame: &mut Frame,
    area: Rect,
    snapshot: &Snapshot,
    logo_tick: u64,
) -> Vec<(Rect, Tab)> {
    if area.width < 80 || area.height < 20 {
        let show_logo = area.height >= 26;
        let mut constraints = vec![Constraint::Min(4); 4];
        if show_logo {
            constraints.push(Constraint::Length(6));
        }
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        draw_inference(frame, rows[0], &snapshot.inference);
        draw_gpu(frame, rows[1], &snapshot.gpu);
        draw_memory(frame, rows[2], &snapshot.memory);
        draw_cpu(frame, rows[3], &snapshot.cpu, &snapshot.gpu);
        if show_logo {
            draw_logo(frame, rows[4], &snapshot.inference.state, logo_tick);
        }
        return vec![
            (rows[0], Tab::Trends),
            (rows[1], Tab::Hardware),
            (rows[2], Tab::Hardware),
            (rows[3], Tab::Hardware),
        ];
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(6),
            Constraint::Length(6),
            Constraint::Length(1),
            Constraint::Length(6),
        ])
        .split(area);
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[0]);
    draw_inference(frame, columns[0], &snapshot.inference);
    draw_gpu(frame, columns[1], &snapshot.gpu);
    let bottom_columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[1]);
    draw_memory(frame, bottom_columns[0], &snapshot.memory);
    draw_cpu(frame, bottom_columns[1], &snapshot.cpu, &snapshot.gpu);
    draw_logo(frame, rows[3], &snapshot.inference.state, logo_tick);
    vec![
        (columns[0], Tab::Trends),
        (columns[1], Tab::Hardware),
        (bottom_columns[0], Tab::Hardware),
        (bottom_columns[1], Tab::Hardware),
    ]
}

fn draw_logo(frame: &mut Frame, area: Rect, state: &InferenceState, tick: u64) {
    let logo_width = KEYHOLE_LOGO
        .iter()
        .map(|line| line.chars().count() as u16)
        .max()
        .unwrap_or(0);
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(logo_width)])
        .split(area);
    let highlights = logo_highlights(state, tick);
    let logo = Paragraph::new(
        KEYHOLE_LOGO
            .iter()
            .enumerate()
            .map(|(row, line)| {
                let spans = line
                    .chars()
                    .enumerate()
                    .map(|(column, character)| {
                        let color = highlights
                            .iter()
                            .find(|(highlight_row, highlight_column, _)| {
                                *highlight_row == row && *highlight_column == column
                            })
                            .map(|(_, _, color)| *color)
                            .unwrap_or(ORANGE);
                        Span::styled(
                            character.to_string(),
                            Style::default().fg(color).bg(BACKGROUND),
                        )
                    })
                    .collect::<Vec<_>>();
                Line::from(spans)
            })
            .collect::<Vec<_>>(),
    )
    .style(Style::default().fg(ORANGE).bg(BACKGROUND));
    frame.render_widget(logo, columns[1]);
}

fn logo_highlights(state: &InferenceState, tick: u64) -> Vec<(usize, usize, Color)> {
    let mut positions = Vec::new();
    for (row, line) in KEYHOLE_LOGO.iter().enumerate() {
        for (column, character) in line.chars().enumerate() {
            if !character.is_whitespace() {
                positions.push((row, column));
            }
        }
    }
    if positions.is_empty() {
        return Vec::new();
    }

    let position_count = positions.len() as u64;
    let highlight_count = position_count.min(3);
    match state {
        InferenceState::Reading | InferenceState::Writing | InferenceState::LookingAtPictures => {
            let head = tick % position_count;
            let colors = [LOGO_WHITE, LOGO_TAIL, LOGO_TAIL_FADE];
            (0..highlight_count)
                .map(|offset| {
                    let index = (head + position_count - offset) % position_count;
                    let (row, column) = positions[index as usize];
                    (row, column, colors[offset as usize])
                })
                .collect()
        }
        InferenceState::Ready | InferenceState::Idle if tick >= 12 && tick % 12 < 3 => {
            let wave = tick / 12;
            let start = ((wave % position_count) * 37 + 11) % position_count;
            (0..highlight_count)
                .map(|offset| {
                    let index = (start + offset) % position_count;
                    let (row, column) = positions[index as usize];
                    (row, column, LOGO_WHITE)
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

fn draw_trends(frame: &mut Frame, area: Rect, history: &History) {
    let block = Block::default()
        .title("Live trends (last 90 samples)")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let metrics: [(&str, &VecDeque<f64>, &str, Color); 7] = [
        ("Read tok/s", &history.read_tok_s, "tok/s", CYAN),
        ("Decode/write tok/s", &history.write_tok_s, "tok/s", GREEN),
        ("GPU load", &history.gpu_util, "%", CYAN),
        ("GPU temperature", &history.gpu_temp, "C", ORANGE),
        ("GPU power", &history.gpu_power, "W", YELLOW),
        ("RAM used", &history.ram_gib, "GiB", GREEN),
        ("CPU load", &history.cpu, "%", CYAN),
    ];
    let column_count = if inner.width >= 90 && inner.height >= 24 {
        3
    } else if inner.width >= 60 && inner.height >= 28 {
        2
    } else {
        0
    };
    if column_count > 0 {
        draw_trend_charts(frame, inner, &metrics, column_count);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![Constraint::Length(3); metrics.len()])
        .split(inner);
    for (index, (title, values, unit, color)) in metrics.iter().enumerate() {
        let row = rows[index];
        let label_area = Rect {
            x: row.x,
            y: row.y,
            width: row.width,
            height: 1,
        };
        let spark_area = Rect {
            x: row.x,
            y: row.y.saturating_add(1),
            width: row.width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(metric_line(title, values, unit, *color)).style(base_style()),
            label_area,
        );
        let spark = if values.is_empty() {
            String::from("n/a")
        } else {
            sparkline(values, row.width as usize)
        };
        frame.render_widget(
            Paragraph::new(spark).style(Style::default().fg(*color).bg(BACKGROUND)),
            spark_area,
        );
    }
}

fn draw_trend_charts(
    frame: &mut Frame,
    area: Rect,
    metrics: &[(&str, &VecDeque<f64>, &str, Color)],
    column_count: usize,
) {
    let row_count = (metrics.len() + column_count - 1) / column_count;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![Constraint::Min(6); row_count])
        .split(area);
    for (index, metric) in metrics.iter().enumerate() {
        let (title, values, unit, color) = *metric;
        let row = index / column_count;
        let column = index % column_count;
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(vec![
                Constraint::Ratio(1, column_count as u32);
                column_count
            ])
            .split(rows[row]);
        draw_trend_chart(frame, columns[column], title, values, unit, color);
    }
}

fn draw_trend_chart(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    values: &VecDeque<f64>,
    unit: &str,
    color: Color,
) {
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(
        Paragraph::new(metric_line(title, values, unit, color)).style(base_style()),
        rows[0],
    );
    let chart_area = rows[1];
    if values.is_empty() {
        frame.render_widget(Paragraph::new("n/a").style(muted_style()), chart_area);
        return;
    }
    if chart_area.width < 20 || chart_area.height < 3 {
        frame.render_widget(
            Paragraph::new(sparkline(values, chart_area.width as usize))
                .style(Style::default().fg(color).bg(BACKGROUND)),
            chart_area,
        );
        return;
    }

    let points = values
        .iter()
        .enumerate()
        .map(|(index, value)| (index as f64, *value))
        .collect::<Vec<_>>();
    let y_bounds = trend_chart_bounds(values);
    let x_max = if points.len() == 1 {
        1.0
    } else {
        (points.len() - 1) as f64
    };
    let dataset = Dataset::default()
        .data(&points)
        .marker(Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(color).bg(BACKGROUND));
    let chart = Chart::new(vec![dataset])
        .style(base_style())
        .x_axis(
            Axis::default()
                .bounds([0.0, x_max])
                .labels([String::from("0"), format!("{x_max:.0}")])
                .style(muted_style()),
        )
        .y_axis(
            Axis::default()
                .bounds(y_bounds)
                .labels([format!("{:.1}", y_bounds[0]), format!("{:.1}", y_bounds[1])])
                .style(muted_style()),
        )
        .legend_position(None);
    frame.render_widget(chart, chart_area);
}

fn trend_chart_bounds(values: &VecDeque<f64>) -> [f64; 2] {
    if values.is_empty() {
        return [0.0, 1.0];
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let padding = if (max - min).abs() < f64::EPSILON {
        (min.abs() * 0.1).max(1.0)
    } else {
        (max - min) * 0.1
    };
    [min - padding, max + padding]
}

fn draw_hardware(frame: &mut Frame, area: Rect, snapshot: &Snapshot) {
    if area.width < 80 || area.height < 20 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4); 4])
            .split(area);
        draw_gpu_details(frame, rows[0], &snapshot.gpu);
        draw_memory(frame, rows[1], &snapshot.memory);
        draw_cpu(frame, rows[2], &snapshot.cpu, &snapshot.gpu);
        draw_disk(frame, rows[3], &snapshot.disk);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);
    let top = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[0]);
    draw_gpu_details(frame, top[0], &snapshot.gpu);
    draw_memory(frame, top[1], &snapshot.memory);
    let bottom = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[1]);
    draw_cpu(frame, bottom[0], &snapshot.cpu, &snapshot.gpu);
    draw_disk(frame, bottom[1], &snapshot.disk);
}

fn draw_inference(frame: &mut Frame, area: Rect, status: &InferenceStatus) {
    let block = Block::default()
        .title("Inference")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let state_style = match status.state {
        InferenceState::Offline | InferenceState::Error => emphasized_style(RED),
        InferenceState::Writing => emphasized_style(GREEN),
        _ => emphasized_style(CYAN),
    };
    let info_rows = if inner.height >= 6 {
        4
    } else if inner.height >= 4 {
        2
    } else {
        1
    };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(info_rows),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);
    let (tokens_label, tokens_value, tokens_ratio) = match status.state {
        InferenceState::Reading => {
            let total = status.reading_total.or(status.prompt_tokens);
            (
                "Tokens / context",
                format!("{} / {}", format_count(status.tokens), format_count(total)),
                memory_ratio(status.tokens, total),
            )
        }
        InferenceState::Writing => {
            let limit = estimated_output_limit(status);
            if let Some(limit) = limit {
                (
                    "Tokens / max",
                    format!(
                        "{} / {}",
                        format_count(status.tokens),
                        format_count(Some(limit))
                    ),
                    memory_ratio(status.tokens, Some(limit)),
                )
            } else {
                ("Tokens written", format_count(status.tokens), None)
            }
        }
        _ => {
            let context_used = used_context(status).or(status.context);
            (
                "Tokens / context",
                format!(
                    "{} / {}",
                    format_count(status.tokens),
                    format_count(context_used)
                ),
                None,
            )
        }
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled("State: ".to_string(), muted_style()),
            Span::styled(status.state.as_str(), state_style),
        ]),
        labeled_with_style("Model", status.model.clone(), emphasized_style(CYAN)),
        labeled_with_style(
            "Throughput",
            format_rate(status.tok_per_sec),
            emphasized_style(GREEN),
        ),
        labeled(tokens_label, tokens_value),
    ];
    lines.truncate(info_rows as usize);
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[0],
    );
    render_gauge_colored(
        frame,
        rows[1],
        tokens_ratio,
        String::new(),
        inference_gauge_color(&status.state),
    );
    let mut remaining = vec![labeled_with_style(
        "Requests",
        format_count(status.requests),
        emphasized_style(CYAN),
    )];
    if let (Some(vram), Some(ram)) = (status.experts_vram, status.experts_ram) {
        remaining.push(labeled("Experts", format!("{vram} in VRAM, {ram} in RAM")));
    }
    if let Some(error) = &status.error {
        remaining.push(error_line(error));
    }
    frame.render_widget(
        Paragraph::new(remaining)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[2],
    );
}

fn draw_gpu(frame: &mut Frame, area: Rect, gpu: &GpuStatus) {
    let block = Block::default()
        .title("AMD GPU")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new(gpu.name.clone()).style(emphasized_style(CYAN)),
        rows[0],
    );

    let vram_ratio = memory_ratio(gpu.vram_used, gpu.vram_total);
    let vram_label = memory_label("VRAM", gpu.vram_used, gpu.vram_total);
    render_gauge(frame, rows[1], vram_ratio, vram_label);
    let load_ratio = gpu.busy_percent.map(|value| value / 100.0);
    let load_label = gpu
        .busy_percent
        .map(|value| format!("GPU load {value:.0}%"))
        .unwrap_or_else(|| "GPU load n/a".into());
    render_gauge(frame, rows[2], load_ratio, load_label);

    let mut details = vec![
        labeled(
            "Power",
            format_power(gpu.power_watts, gpu.power_limit_watts),
        ),
        labeled("Temperature", format_temperature(gpu.temperature_c)),
        labeled("Fan", format_fan_rpm(gpu.fan_rpm)),
    ];
    if let Some(error) = &gpu.error {
        details.push(error_line(error));
    }
    frame.render_widget(
        Paragraph::new(details)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[3],
    );
}

fn draw_gpu_details(frame: &mut Frame, area: Rect, gpu: &GpuStatus) {
    let block = Block::default()
        .title("AMD GPU / hardware")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new(gpu.name.clone()).style(emphasized_style(CYAN)),
        rows[0],
    );
    render_gauge(
        frame,
        rows[1],
        memory_ratio(gpu.vram_used, gpu.vram_total),
        memory_label("VRAM", gpu.vram_used, gpu.vram_total),
    );
    render_gauge(
        frame,
        rows[2],
        memory_ratio(gpu.gtt_used, gpu.gtt_total),
        memory_label("GTT", gpu.gtt_used, gpu.gtt_total),
    );
    render_gauge(
        frame,
        rows[3],
        gpu.busy_percent.map(|value| value / 100.0),
        gpu.busy_percent
            .map(|value| format!("GPU load {value:.0}%"))
            .unwrap_or_else(|| "GPU load n/a".into()),
    );

    let pcie = match (&gpu.link_speed, gpu.link_width) {
        (Some(speed), Some(width)) => format!("{speed} x{width}"),
        (Some(speed), None) => speed.clone(),
        (None, Some(width)) => format!("x{width}"),
        (None, None) => String::from("n/a"),
    };
    let mut details = vec![
        labeled(
            "Power",
            format_power(gpu.power_watts, gpu.power_limit_watts),
        ),
        labeled("Temperature", format_temperature(gpu.temperature_c)),
        labeled("Fan", format_fan_rpm(gpu.fan_rpm)),
        labeled(
            "SCLK",
            gpu.sclk_mhz
                .map(|value| format!("{value:.0} MHz"))
                .unwrap_or_else(|| "n/a".into()),
        ),
        labeled("PCIe", pcie),
    ];
    if let Some(error) = &gpu.error {
        details.push(error_line(error));
    }
    frame.render_widget(
        Paragraph::new(details)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[4],
    );
}

fn draw_memory(frame: &mut Frame, area: Rect, memory: &MemoryStatus) {
    let block = Block::default()
        .title("System memory")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    let ram_ratio = if memory.total_bytes > 0 {
        Some(memory.used_bytes as f64 / memory.total_bytes as f64)
    } else {
        None
    };
    render_gauge(
        frame,
        rows[0],
        ram_ratio,
        format!(
            "RAM {} / {}",
            gib(memory.used_bytes),
            gib(memory.total_bytes)
        ),
    );
    let mut lines = vec![
        labeled("Used", gib(memory.used_bytes)),
        labeled("Available", gib(memory.available_bytes)),
        labeled(
            "Cached",
            memory.cached_bytes.map(gib).unwrap_or_else(|| "n/a".into()),
        ),
        labeled(
            "Locked / Mlocked",
            memory.locked_bytes.map(gib).unwrap_or_else(|| "n/a".into()),
        ),
    ];
    if let Some(error) = &memory.error {
        lines.push(error_line(error));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[1],
    );
}

fn system_power_estimate(cpu: &CpuStatus, gpu: &GpuStatus) -> Option<f64> {
    match (cpu.power_watts, gpu.power_watts) {
        (Some(cpu), Some(gpu)) => Some(cpu + gpu),
        _ => None,
    }
}

fn draw_cpu(frame: &mut Frame, area: Rect, cpu: &CpuStatus, gpu: &GpuStatus) {
    let block = Block::default()
        .title("CPU")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new(cpu.name.clone()).style(emphasized_style(CYAN)),
        rows[0],
    );

    let load_ratio = cpu.usage_percent.map(|value| value / 100.0);
    let load_label = cpu
        .usage_percent
        .map(|value| format!("CPU {value:.0}%"))
        .unwrap_or_else(|| "CPU n/a".into());
    render_gauge(frame, rows[1], load_ratio, load_label);

    let cores = if cpu.core_count > 0 {
        format!("{} logical", cpu.core_count)
    } else {
        "n/a".into()
    };
    let system_power = system_power_estimate(cpu, gpu);
    let mut details = vec![
        labeled("Cores", cores),
        labeled(
            "Power",
            format_power(cpu.power_watts, cpu.power_limit_watts),
        ),
        labeled("System est. (CPU+GPU)", format_power(system_power, None)),
    ];
    if let Some(error) = &cpu.error {
        details.push(error_line(error));
    } else {
        let summary = match (
            cpu.per_core_min_percent,
            cpu.per_core_avg_percent,
            cpu.per_core_max_percent,
        ) {
            (Some(min), Some(avg), Some(max)) => format!("{min:.0}% / {avg:.0}% / {max:.0}%"),
            _ => "n/a".into(),
        };
        details.push(labeled("Per-core min/avg/max", summary));
    }
    frame.render_widget(
        Paragraph::new(details)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[2],
    );
}

fn draw_disk(frame: &mut Frame, area: Rect, disk: &DiskStatus) {
    let block = Block::default()
        .title("Disk I/O")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = vec![
        labeled("Read", format_rate_per_second(disk.read_mb_s, "MiB/s")),
        labeled("Write", format_rate_per_second(disk.write_mb_s, "MiB/s")),
    ];
    if let Some(error) = &disk.error {
        lines.push(error_line(error));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_requests(frame: &mut Frame, area: Rect, requests: &[RequestRecord]) {
    let block = Block::default()
        .title(format!("Recent requests ({})", requests.len()))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    if requests.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new("No completed requests yet").style(muted_style()),
            inner,
        );
        return;
    }

    let rows = requests.iter().rev().map(|request| {
        let cell = |value: String, style: Style| Cell::new(Line::from(Span::styled(value, style)));
        let cached = request
            .cached_percent
            .map(|value| format!("{value:.1}%"))
            .unwrap_or_else(|| "n/a".into());
        let cached_style = if request.cached_percent.is_some() {
            colored_style(YELLOW)
        } else {
            muted_style()
        };
        let format_duration = |value: Option<f64>| {
            value
                .map(|value| format!("{value:.1}s"))
                .unwrap_or_else(|| "n/a".into())
        };
        let read_duration = format_duration(request.read_duration_s);
        let read_duration_style = request_duration_style(request.read_duration_s, YELLOW);
        let write_duration = format_duration(request.write_duration_s);
        let write_duration_style = request_duration_style(request.write_duration_s, CYAN);
        let rate = request
            .tok_per_sec
            .map(|value| format!("{value:.1}"))
            .unwrap_or_else(|| "n/a".into());
        let rate_style = if request.tok_per_sec.is_some() {
            emphasized_style(GREEN)
        } else {
            muted_style()
        };
        let output_style = if request.output_tokens.is_some() {
            emphasized_style(GREEN)
        } else {
            muted_style()
        };
        Row::new(vec![
            cell(request.timestamp.clone(), muted_style()),
            cell(request.id.clone(), emphasized_style(CYAN)),
            cell(format_count(request.prompt_tokens), base_style()),
            cell(cached, cached_style),
            cell(format_count(request.output_tokens), output_style),
            cell(read_duration, read_duration_style),
            cell(write_duration, write_duration_style),
            cell(rate, rate_style),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(10),
            Constraint::Min(10),
            Constraint::Length(8),
            Constraint::Length(9),
            Constraint::Length(8),
            Constraint::Length(7),
            Constraint::Length(7),
            Constraint::Length(8),
        ],
    )
    .header(
        Row::new(vec![
            "Time (UTC)",
            "ID",
            "Prompt",
            "Cached %",
            "Output",
            "Read s",
            "Write s",
            "tok/s",
        ])
        .style(
            Style::default()
                .fg(ORANGE)
                .bg(BACKGROUND)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(block)
    .column_spacing(1)
    .style(base_style());
    frame.render_widget(table, area);
}

fn draw_assets(frame: &mut Frame, area: Rect, info: &AssetsInfo) {
    let block = Block::default()
        .title("Assets / Downloads")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines = vec![Line::from(vec![
        Span::styled("Models", emphasized_style(ORANGE)),
        Span::styled(format!("  {}", info.models_path), muted_style()),
    ])];
    for model in &info.models {
        let active = model.id == info.active_model;
        let shards_ready = model.shards_present == model.shards_total;
        let mut spans = vec![
            Span::styled(
                if active { "* " } else { "  " },
                if active {
                    emphasized_style(CYAN)
                } else {
                    muted_style()
                },
            ),
            Span::styled(
                model.id.clone(),
                if active {
                    emphasized_style(CYAN)
                } else {
                    base_style()
                },
            ),
            Span::styled(
                format!("  {}  ", gib(model.size_bytes)),
                if shards_ready {
                    emphasized_style(GREEN)
                } else {
                    muted_style()
                },
            ),
            Span::styled(
                if shards_ready {
                    "ready"
                } else {
                    "pull required"
                },
                if shards_ready {
                    emphasized_style(GREEN)
                } else {
                    colored_style(YELLOW)
                },
            ),
            Span::styled(
                format!("  shards {}/{}", model.shards_present, model.shards_total),
                muted_style(),
            ),
        ];
        if model.extras_total > 0 {
            spans.push(Span::styled(
                format!("  optional {}/{}", model.extras_present, model.extras_total),
                muted_style(),
            ));
        }
        lines.push(Line::from(spans));
    }

    let active_model = if info.active_model.is_empty() {
        "MODEL"
    } else {
        info.active_model.as_str()
    };
    let active_model_missing = info
        .models
        .iter()
        .any(|model| model.id == info.active_model && model.shards_present < model.shards_total);
    if active_model_missing {
        lines.push(Line::from(Span::styled(
            format!(
                "Missing model assets: run 'keyhole-control pull {active_model}' before serve."
            ),
            colored_style(YELLOW),
        )));
    }
    if !info.engine_present || !info.warmup_present {
        lines.push(Line::from(Span::styled(
            "Missing engine/fixture: run 'keyhole-control engine download' before serve.",
            colored_style(YELLOW),
        )));
    }

    lines.push(Line::from(Span::styled("", base_style())));
    lines.push(Line::from(Span::styled(
        "Keyhole engine",
        emphasized_style(ORANGE),
    )));
    lines.push(labeled_with_style(
        "Version",
        info.engine_version
            .clone()
            .unwrap_or_else(|| "unknown".to_string()),
        if info.engine_version.is_some() {
            colored_style(CYAN)
        } else {
            muted_style()
        },
    ));
    lines.push(labeled_with_style(
        "Executable",
        if info.engine_present {
            "present".to_string()
        } else {
            "download required".to_string()
        },
        if info.engine_present {
            emphasized_style(GREEN)
        } else {
            colored_style(YELLOW)
        },
    ));
    lines.push(labeled_with_style(
        "Warm-up fixture",
        if info.warmup_present {
            "present".to_string()
        } else {
            "download with engine".to_string()
        },
        if info.warmup_present {
            emphasized_style(GREEN)
        } else {
            colored_style(YELLOW)
        },
    ));
    lines.push(Line::from(Span::styled(
        format!("  {}", info.engine_path),
        muted_style(),
    )));
    lines.push(Line::from(Span::styled(
        format!("  {}", info.warmup_path),
        muted_style(),
    )));

    lines.push(Line::from(Span::styled("", base_style())));
    lines.push(Line::from(Span::styled(
        "Download commands",
        emphasized_style(ORANGE),
    )));
    for command in [
        "keyhole-control pull MODEL",
        "keyhole-control engine list",
        "keyhole-control engine download [VERSION]",
        "keyhole-control engine update",
    ] {
        lines.push(Line::from(Span::styled(
            format!("  {command}"),
            colored_style(CYAN),
        )));
    }
    lines.push(Line::from(Span::styled(
        "Assets are read-only; serve offers confirmed downloads for missing assets.",
        muted_style(),
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_connection(frame: &mut Frame, area: Rect, info: &ConnectionInfo) {
    let block = Block::default()
        .title("Connection / API")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lan_enabled = info.api_key.as_deref().map_or(false, |key| !key.is_empty());
    let addresses = if lan_enabled {
        info.lan_addresses
            .clone()
            .unwrap_or_else(|| "all local addresses".to_string())
    } else {
        "localhost only".to_string()
    };
    let lan_value = if lan_enabled {
        "enabled".to_string()
    } else {
        "disabled (localhost only)".to_string()
    };
    let lan_style = if lan_enabled {
        emphasized_style(GREEN)
    } else {
        muted_style()
    };
    let lines = vec![
        labeled_with_style(
            "Local API",
            format!("http://127.0.0.1:{}/v1", info.port),
            emphasized_style(CYAN),
        ),
        labeled_with_style("LAN", lan_value, lan_style),
        labeled("LAN addresses", addresses),
        labeled_with_style(
            "API key",
            info.api_key
                .clone()
                .unwrap_or_else(|| "not set".to_string()),
            colored_style(YELLOW),
        ),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn log_line_style(line: &str) -> Style {
    let lowercase = line.to_ascii_lowercase();
    if [
        "error",
        "failed",
        "failure",
        "fatal",
        "panic",
        "exception",
        "traceback",
    ]
    .iter()
    .any(|needle| lowercase.contains(needle))
    {
        emphasized_style(RED)
    } else if lowercase.contains("warn") {
        emphasized_style(YELLOW)
    } else if lowercase.starts_with("serving ") {
        emphasized_style(CYAN)
    } else if lowercase.starts_with("loaded ") {
        emphasized_style(GREEN)
    } else if lowercase.contains("written")
        || lowercase.contains("read ")
        || lowercase.contains("looking at")
    {
        colored_style(GREEN)
    } else {
        base_style()
    }
}

fn log_line(entry: &LogEntry) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{} ", entry.timestamp), muted_style()),
        Span::styled(entry.line.clone(), log_line_style(&entry.line)),
    ])
}

fn draw_log(frame: &mut Frame, area: Rect, lines: &[LogEntry], scroll: usize) {
    let block = Block::default()
        .title("Keyhole log (UTC)")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let page_size = inner.height as usize;
    let scroll = clamp_log_scroll(scroll, lines.len(), page_size);
    let start = lines.len().saturating_sub(page_size.saturating_add(scroll));
    let show_scrollbar = lines.len() > page_size;
    let text_area = Rect {
        width: inner.width.saturating_sub(u16::from(show_scrollbar)),
        ..inner
    };
    let visible = if lines.is_empty() {
        vec![Line::from(Span::styled(
            "No Keyhole output yet",
            muted_style(),
        ))]
    } else {
        lines
            .iter()
            .skip(start)
            .take(page_size)
            .map(log_line)
            .collect()
    };
    frame.render_widget(
        Paragraph::new(visible)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        text_area,
    );

    if show_scrollbar {
        let scrollbar_area = Rect {
            x: inner.x.saturating_add(text_area.width),
            width: 1,
            ..inner
        };
        let scrollbar_content_length = lines.len().saturating_sub(page_size).saturating_add(1);
        let mut scrollbar_state = ScrollbarState::new(scrollbar_content_length)
            .position(start)
            .viewport_content_length(page_size);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .thumb_symbol("█")
                .track_symbol(Some("│"))
                .begin_symbol(Some("↑"))
                .end_symbol(None)
                .style(muted_style())
                .thumb_style(Style::default().fg(ORANGE).bg(BACKGROUND)),
            scrollbar_area,
            &mut scrollbar_state,
        );
    }
}

fn crash_text(error: Option<&str>) -> String {
    match error {
        Some(error) => format!(
            "Keyhole engine error\n\n{error}\n\nPress r to restart the engine. Raw output is available in the Log tab."
        ),
        None => String::from(
            "No crash recorded.\n\nThe Crashes tab opens automatically when the engine fails.",
        ),
    }
}

fn crash_line(line: &str, has_error: bool) -> Line<'static> {
    let style = if line == "Keyhole engine error" {
        emphasized_style(RED)
    } else if line == "No crash recorded."
        || line.starts_with("Press r to restart")
        || line.starts_with("The Crashes tab")
    {
        muted_style()
    } else if has_error && !line.is_empty() {
        colored_style(RED)
    } else {
        base_style()
    };
    Line::from(Span::styled(line.to_string(), style))
}

fn wrapped_lines(text: &str, width: u16) -> Vec<String> {
    let width = usize::from(width.max(1));
    let mut wrapped = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            wrapped.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut column = 0;
        for character in line.chars() {
            if column == width {
                wrapped.push(current);
                current = String::new();
                column = 0;
            }
            current.push(character);
            column += 1;
        }
        wrapped.push(current);
    }
    wrapped
}

pub fn crash_line_count(error: Option<&str>, terminal_width: u16) -> usize {
    let width = terminal_width.min(MAX_DASHBOARD_WIDTH).saturating_sub(4);
    wrapped_lines(&crash_text(error), width).len()
}

fn draw_crashes(frame: &mut Frame, area: Rect, error: Option<&str>, scroll: usize) {
    let block = Block::default()
        .title("Crashes")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let lines = wrapped_lines(&crash_text(error), inner.width);
    let line_count = lines.len();
    let page_size = inner.height as usize;
    let scroll = clamp_log_scroll(scroll, line_count, page_size);
    let start = line_count.saturating_sub(page_size.saturating_add(scroll));
    let visible = lines
        .iter()
        .skip(start)
        .take(page_size)
        .map(|line| crash_line(line, error.is_some()))
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(visible).style(base_style()), inner);
}

pub fn log_page_size(terminal_height: u16) -> usize {
    terminal_height
        .min(MAX_DASHBOARD_HEIGHT)
        .saturating_sub(6)
        .max(1) as usize
}

pub fn clamp_log_scroll(scroll: usize, line_count: usize, page_size: usize) -> usize {
    scroll.min(line_count.saturating_sub(page_size))
}

fn centered_area(area: Rect, max_width: u16, max_height: u16) -> Rect {
    let width = area.width.min(max_width);
    let height = area.height.min(max_height);
    Rect {
        x: area.x.saturating_add((area.width - width) / 2),
        y: area.y.saturating_add((area.height - height) / 2),
        width,
        height,
    }
}

fn inference_gauge_color(state: &InferenceState) -> Color {
    match state {
        InferenceState::Reading => CYAN,
        InferenceState::Writing => GREEN,
        InferenceState::LookingAtPictures => YELLOW,
        InferenceState::Offline | InferenceState::Error => RED,
        _ => MUTED,
    }
}

fn render_gauge(frame: &mut Frame, area: Rect, ratio: Option<f64>, label: String) {
    let area = Rect {
        x: area.x.saturating_add(1),
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    if area.width == 0 || area.height == 0 {
        return;
    }

    let gauge_color = match ratio {
        Some(value) if value >= 0.90 => RED,
        Some(value) if value >= 0.75 => YELLOW,
        Some(_) => GREEN,
        None => MUTED,
    };
    render_gauge_colored(frame, area, ratio, label, gauge_color);
}

fn render_gauge_colored(
    frame: &mut Frame,
    area: Rect,
    ratio: Option<f64>,
    label: String,
    gauge_color: Color,
) {
    let ratio = ratio.unwrap_or(0.0).clamp(0.0, 1.0);
    let label = format!("{label} ");
    let label_width = label.chars().count() as u16;
    let bar_width = area.width.saturating_sub(label_width.saturating_add(2));
    let label_style = if gauge_color == MUTED {
        muted_style()
    } else {
        colored_style(gauge_color)
    };
    let mut spans = vec![Span::styled(label, label_style)];
    if bar_width > 0 {
        let exact = bar_width as f64 * ratio;
        let filled_width = (exact.floor() as u16).min(bar_width);
        let fraction = exact - filled_width as f64;
        let has_partial = filled_width < bar_width && fraction > 0.0;
        let used_width = filled_width + has_partial as u16;
        spans.push(Span::styled(" ", muted_style()));
        spans.push(Span::styled(
            "━".repeat(filled_width as usize),
            Style::default().fg(gauge_color).bg(BACKGROUND),
        ));
        if has_partial {
            spans.push(Span::styled(
                PARTIAL_BAR.to_string(),
                Style::default().fg(gauge_color).bg(BACKGROUND),
            ));
        }
        spans.push(Span::styled(
            "─".repeat((bar_width - used_width) as usize),
            muted_style(),
        ));
        spans.push(Span::styled(" ", muted_style()));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(base_style()), area);
}

fn sparkline(values: &VecDeque<f64>, width: usize) -> String {
    if values.is_empty() || width == 0 {
        return String::new();
    }
    let start = values.len().saturating_sub(width);
    let sample: Vec<f64> = values.iter().skip(start).copied().collect();
    let min = sample.iter().copied().fold(f64::INFINITY, f64::min);
    let max = sample.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if (max - min).abs() < f64::EPSILON {
        return SPARKLINE_BARS[3].to_string().repeat(sample.len());
    }
    sample
        .iter()
        .map(|value| {
            let normalized = (value - min) / (max - min);
            let index = (normalized * 7.0).round() as usize;
            SPARKLINE_BARS[index.min(7)]
        })
        .collect()
}

fn metric_line(title: &str, values: &VecDeque<f64>, unit: &str, color: Color) -> Line<'static> {
    let style = if values.is_empty() {
        muted_style()
    } else {
        emphasized_style(color)
    };
    Line::from(vec![
        Span::styled(format!("{title}: "), muted_style()),
        Span::styled(metric_stats(values, unit), style),
    ])
}

fn metric_stats(values: &VecDeque<f64>, unit: &str) -> String {
    if values.is_empty() {
        return String::from("n/a");
    }
    let last = values.back().copied().unwrap_or(0.0);
    let average = values.iter().sum::<f64>() / values.len() as f64;
    let peak = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if unit == "W" {
        format!("{last:.0} {unit}  avg {average:.0}  peak {peak:.0}")
    } else {
        format!("{last:.1} {unit}  avg {average:.1}  peak {peak:.1}")
    }
}

fn memory_ratio(used: Option<u64>, total: Option<u64>) -> Option<f64> {
    match (used, total) {
        (Some(used), Some(total)) if total > 0 => Some(used as f64 / total as f64),
        _ => None,
    }
}

fn estimated_output_limit(status: &InferenceStatus) -> Option<u64> {
    let context = status.context?;
    let prompt = status.prompt_tokens?;
    context
        .checked_sub(prompt)
        .filter(|remaining| *remaining > 0)
}

fn used_context(status: &InferenceStatus) -> Option<u64> {
    Some(status.prompt_tokens?.saturating_add(status.tokens?))
}

fn memory_label(label: &str, used: Option<u64>, total: Option<u64>) -> String {
    match (used, total) {
        (Some(used), Some(total)) => format!("{label} {} / {}", gib(used), gib(total)),
        _ => format!("{label} n/a"),
    }
}

fn labeled_with_style(label: &str, value: String, value_style: Style) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label}: "), muted_style()),
        Span::styled(value, value_style),
    ])
}

fn labeled(label: &str, value: String) -> Line<'static> {
    labeled_with_style(label, value, base_style())
}

fn error_line(error: &str) -> Line<'static> {
    labeled_with_style("Error", error.to_string(), emphasized_style(RED))
}

fn format_rate(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.1} tok/s"))
        .unwrap_or_else(|| "n/a".into())
}

fn format_rate_per_second(value: Option<f64>, unit: &str) -> String {
    value
        .map(|value| format!("{value:.1} {unit}"))
        .unwrap_or_else(|| "n/a".into())
}

fn format_count(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".into())
}

fn format_power(value: Option<f64>, limit: Option<f64>) -> String {
    match (value, limit) {
        (Some(value), Some(limit)) => format!("{value:.0} W / {limit:.0} W limit"),
        (Some(value), None) => format!("{value:.0} W"),
        (None, Some(limit)) => format!("n/a / {limit:.0} W limit"),
        (None, None) => "n/a".into(),
    }
}

fn format_temperature(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.1} C"))
        .unwrap_or_else(|| "n/a".into())
}

fn format_fan_rpm(value: Option<u64>) -> String {
    value
        .map(|value| format!("{value} RPM"))
        .unwrap_or_else(|| "n/a".into())
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn log_entries(lines: &[String]) -> Vec<LogEntry> {
        lines
            .iter()
            .map(|line| LogEntry {
                timestamp: String::from("12:00:00"),
                line: line.clone(),
            })
            .collect()
    }

    fn draw_test(frame: &mut Frame, tab: Tab, lines: &[String]) {
        let log_lines = log_entries(lines);
        draw(
            frame,
            &Snapshot::default(),
            &History::default(),
            TabData {
                assets: &AssetsInfo::default(),
                log_lines: &log_lines,
                requests: &[],
                connection: &ConnectionInfo::default(),
                log_scroll: 0,
                logo_tick: 0,
            },
            tab,
        );
    }

    #[test]
    fn gauge_uses_line_glyphs_and_space_padding() {
        let backend = TestBackend::new(30, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_gauge(
                    frame,
                    Rect::new(0, 0, 30, 1),
                    Some(0.5),
                    String::from("Load"),
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let symbols: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(symbols.contains('━'), "missing filled glyph: {symbols:?}");
        assert!(symbols.contains('─'), "missing unfilled glyph: {symbols:?}");
        assert!(
            symbols.contains('╾'),
            "missing transition glyph: {symbols:?}"
        );
        assert!(!symbols.contains('[') && !symbols.contains(']'));
        assert_eq!(buffer.content[0].symbol(), " ");
        assert_eq!(buffer.content[29].symbol(), " ");
    }

    #[test]
    fn panels_use_rounded_borders() {
        let backend = TestBackend::new(30, 7);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_connection(frame, Rect::new(0, 0, 30, 7), &ConnectionInfo::default());
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let width = buffer.area.width as usize;
        let height = buffer.area.height as usize;
        assert_eq!(buffer.content[0].symbol(), "╭");
        assert_eq!(buffer.content[width - 1].symbol(), "╮");
        assert_eq!(buffer.content[(height - 1) * width].symbol(), "╰");
        assert_eq!(buffer.content[height * width - 1].symbol(), "╯");
    }

    #[test]
    fn compact_overview_stacks_panels() {
        let backend = TestBackend::new(60, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_overview(frame, Rect::new(0, 0, 60, 24), &Snapshot::default(), 0);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let inference_row = rows
            .iter()
            .position(|row| row.contains("Inference"))
            .unwrap();
        let gpu_row = rows.iter().position(|row| row.contains("AMD GPU")).unwrap();
        let memory_row = rows
            .iter()
            .position(|row| row.contains("System memory"))
            .unwrap();
        let cpu_row = rows.iter().position(|row| row.contains("CPU")).unwrap();
        assert!(inference_row < gpu_row);
        assert!(gpu_row < memory_row);
        assert!(memory_row < cpu_row);
    }

    #[test]
    fn compact_hardware_stacks_panels() {
        let backend = TestBackend::new(60, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_hardware(frame, Rect::new(0, 0, 60, 24), &Snapshot::default());
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let gpu_row = rows
            .iter()
            .position(|row| row.contains("AMD GPU / hardware"))
            .unwrap();
        let memory_row = rows
            .iter()
            .position(|row| row.contains("System memory"))
            .unwrap();
        let cpu_row = rows.iter().position(|row| row.contains("CPU")).unwrap();
        let disk_row = rows
            .iter()
            .position(|row| row.contains("Disk I/O"))
            .unwrap();
        assert!(gpu_row < memory_row);
        assert!(memory_row < cpu_row);
        assert!(cpu_row < disk_row);
    }

    #[test]
    fn memory_and_cpu_share_the_bottom_row() {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_test(frame, Tab::Overview, &[]))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let memory_row = rows
            .iter()
            .position(|row| row.contains("System memory"))
            .unwrap();
        let cpu_row = rows.iter().position(|row| row.contains("CPU")).unwrap();
        assert_eq!(memory_row, cpu_row);
    }

    #[test]
    fn inference_panel_truncates_info_rows_on_small_heights() {
        let status = InferenceStatus {
            state: InferenceState::Reading,
            model: "keyhole-model".to_string(),
            tokens: Some(50),
            context: Some(4096),
            prompt_tokens: Some(200),
            reading_total: Some(100),
            tok_per_sec: Some(20.0),
            requests: Some(3),
            ..Default::default()
        };

        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_inference(frame, Rect::new(0, 0, 60, 12), &status))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(content.contains("State:"));
        assert!(content.contains("Model"));
        assert!(content.contains("Throughput"));
        assert!(content.contains("Tokens / context"));

        let backend = TestBackend::new(60, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_inference(frame, Rect::new(0, 0, 60, 5), &status))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(content.contains("State:"));
        assert!(!content.contains("Model"));
        assert!(!content.contains("Throughput"));
    }

    #[test]
    fn inference_gauge_color_follows_the_state() {
        assert_eq!(inference_gauge_color(&InferenceState::Reading), CYAN);
        assert_eq!(inference_gauge_color(&InferenceState::Writing), GREEN);
        assert_eq!(
            inference_gauge_color(&InferenceState::LookingAtPictures),
            YELLOW
        );
        assert_eq!(inference_gauge_color(&InferenceState::Offline), RED);
        assert_eq!(inference_gauge_color(&InferenceState::Error), RED);
        assert_eq!(inference_gauge_color(&InferenceState::Ready), MUTED);
        assert_eq!(inference_gauge_color(&InferenceState::Idle), MUTED);
        assert_eq!(inference_gauge_color(&InferenceState::Starting), MUTED);
    }

    #[test]
    fn overview_shows_cached_expert_counts() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let snapshot = Snapshot {
            inference: InferenceStatus {
                experts_vram: Some(5161),
                experts_ram: Some(1200),
                ..Default::default()
            },
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Overview,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let symbols: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(symbols.contains("Experts:"), "missing experts label");
        assert!(
            symbols.contains("5161 in VRAM, 1200 in RAM"),
            "missing expert counts"
        );
    }

    #[test]
    fn logo_last_line_keeps_its_alignment() {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_test(frame, Tab::Overview, &[]))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let logo_row = rows
            .iter()
            .position(|row| row.contains(".---------."))
            .unwrap();
        let above = &rows[logo_row + 4];
        let last = &rows[logo_row + 5];
        let above_keyhole = above.find('|').expect("missing keyhole above");
        let last_keyhole = last.find('\'').expect("missing keyhole last line");
        assert_eq!(above_keyhole, last_keyhole);
    }

    #[test]
    fn log_tab_shows_keyhole_output() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let lines = vec![
            String::from("serving keyhole-model on local context of 4096 tokens"),
            String::from("now chatcmpl-1: written 80 in 2 s"),
        ];
        terminal
            .draw(|frame| draw_test(frame, Tab::Log, &lines))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("Keyhole log (UTC)")));
        assert!(rows.iter().any(|row| row.contains("12:00:00")));
        assert!(rows.iter().any(|row| row.contains("written 80 in 2 s")));
    }

    #[test]
    fn log_lines_use_semantic_styles() {
        let entry = |line: &str| LogEntry {
            timestamp: String::from("12:00:00"),
            line: line.to_string(),
        };
        let error = log_line(&entry("ERROR: failed to load model"));
        assert_eq!(error.spans[0].style, muted_style());
        assert_eq!(error.spans[1].style, emphasized_style(RED));
        assert_eq!(
            log_line_style("warning: context is full"),
            emphasized_style(YELLOW)
        );
        assert_eq!(
            log_line_style("serving keyhole-model"),
            emphasized_style(CYAN)
        );
        assert_eq!(
            log_line_style("loaded keyhole-model"),
            emphasized_style(GREEN)
        );
        assert_eq!(
            log_line_style("now chatcmpl-1: written 80 in 2 s"),
            colored_style(GREEN)
        );
        assert_eq!(log_line_style("ordinary output"), base_style());
    }

    #[test]
    fn crash_lines_emphasize_errors_and_mute_instructions() {
        assert_eq!(
            crash_line("Keyhole engine error", true).spans[0].style,
            emphasized_style(RED)
        );
        assert_eq!(
            crash_line("engine failed", true).spans[0].style,
            colored_style(RED)
        );
        assert_eq!(
            crash_line("Press r to restart the engine.", true).spans[0].style,
            muted_style()
        );
        assert_eq!(
            crash_line("No crash recorded.", false).spans[0].style,
            muted_style()
        );
    }

    #[test]
    fn connection_tab_shows_api_and_lan_details() {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let connection = ConnectionInfo {
            port: 9090,
            lan_addresses: Some("192.168.1.20".to_string()),
            api_key: Some("explicit-key-1234".to_string()),
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &Snapshot::default(),
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &connection,
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Connection,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(content.contains("Connection / API"));
        assert!(content.contains("http://127.0.0.1:9090/v1"));
        assert!(content.contains("192.168.1.20"));
        assert!(content.contains("explicit-key-1234"));
        assert!(!content.contains("Authentication:"));
        assert!(!content.contains("Authorization: Bearer KEY"));
        assert!(!content.contains("x-api-key: KEY"));
    }

    #[test]
    fn digits_select_all_panes() {
        assert_eq!(Tab::from_digit('1'), Some(Tab::Overview));
        assert_eq!(Tab::from_digit('2'), Some(Tab::Trends));
        assert_eq!(Tab::from_digit('3'), Some(Tab::Hardware));
        assert_eq!(Tab::from_digit('4'), Some(Tab::Requests));
        assert_eq!(Tab::from_digit('5'), Some(Tab::Log));
        assert_eq!(Tab::from_digit('6'), Some(Tab::Crashes));
        assert_eq!(Tab::from_digit('7'), Some(Tab::Connection));
        assert_eq!(Tab::from_digit('8'), Some(Tab::Assets));
        assert_eq!(Tab::from_digit('0'), None);
        assert_eq!(Tab::from_digit('9'), None);
    }

    #[test]
    fn assets_tab_shows_model_and_engine_status() {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let assets = AssetsInfo {
            active_model: "nemochonk-gsq-iq3s".to_string(),
            models_path: "/models".to_string(),
            models: vec![
                crate::assets::ModelAssetInfo {
                    id: "nemochonk-gsq-iq3s".to_string(),
                    size_bytes: 37_009_231_456,
                    shards_present: 1,
                    shards_total: 1,
                    extras_present: 0,
                    extras_total: 2,
                },
                crate::assets::ModelAssetInfo {
                    id: "nemochonk-q4kxl".to_string(),
                    size_bytes: 53_382_844_864,
                    shards_present: 1,
                    shards_total: 2,
                    extras_present: 2,
                    extras_total: 2,
                },
            ],
            engine_version: Some("0.1.35".to_string()),
            engine_present: true,
            warmup_present: false,
            engine_path: "/engine".to_string(),
            warmup_path: "/warm".to_string(),
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_assets(frame, area, &assets);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(content.contains("Assets / Downloads"));
        assert!(content.contains("nemochonk-gsq-iq3s"));
        assert!(content.contains("ready"));
        assert!(content.contains("pull required"));
        assert!(content.contains("optional 0/2"));
        assert!(content.contains("0.1.35"));
        assert!(content.contains("Warm-up fixture"));
        assert!(content.contains("download with engine"));
        assert!(!content.contains("Missing model assets:"));
        assert!(content.contains("Missing engine/fixture:"));
        assert!(content.contains("keyhole-control pull MODEL"));
        assert!(content.contains("keyhole-control engine download [VERSION]"));

        let width = buffer.area.width as usize;
        let size_styles = |model_id: &str, size_bytes: u64| {
            let row = buffer
                .content
                .chunks(width)
                .find(|row| {
                    row.iter()
                        .map(|cell| cell.symbol())
                        .collect::<String>()
                        .contains(model_id)
                })
                .unwrap();
            let size = gib(size_bytes);
            let size_len = size.chars().count();
            let symbols: Vec<String> = row.iter().map(|cell| cell.symbol().to_string()).collect();
            let start = symbols
                .windows(size_len)
                .position(|window| window.concat() == size)
                .unwrap();
            row[start..start + size_len]
                .iter()
                .map(|cell| (cell.fg, cell.modifier))
                .collect::<Vec<_>>()
        };
        assert!(size_styles("nemochonk-gsq-iq3s", 37_009_231_456)
            .iter()
            .all(|(fg, modifier)| *fg == GREEN && modifier.contains(Modifier::BOLD)));
        assert!(size_styles("nemochonk-q4kxl", 53_382_844_864)
            .iter()
            .all(|(fg, _)| *fg == MUTED));
    }

    #[test]
    fn assets_tab_shows_pull_hint_for_missing_active_model() {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let assets = AssetsInfo {
            active_model: "nemochonk-gsq-iq3s".to_string(),
            models: vec![crate::assets::ModelAssetInfo {
                id: "nemochonk-gsq-iq3s".to_string(),
                shards_present: 0,
                shards_total: 1,
                ..Default::default()
            }],
            engine_present: true,
            warmup_present: true,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_assets(frame, area, &assets);
            })
            .unwrap();

        let content: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(content.contains(
            "Missing model assets: run 'keyhole-control pull nemochonk-gsq-iq3s' before serve."
        ));
    }

    #[test]
    fn requests_tab_shows_recent_request_metrics() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let requests = vec![
            RequestRecord {
                timestamp: String::from("12:34:56"),
                id: String::from("chatcmpl-1"),
                prompt_tokens: Some(100),
                cached_percent: Some(20.0),
                output_tokens: Some(80),
                read_duration_s: Some(0.5),
                write_duration_s: Some(1.5),
                tok_per_sec: Some(40.0),
            },
            RequestRecord {
                timestamp: String::from("12:34:56"),
                id: String::from("chatcmpl-2"),
                prompt_tokens: Some(50),
                cached_percent: None,
                output_tokens: Some(20),
                read_duration_s: None,
                write_duration_s: Some(1.0),
                tok_per_sec: Some(20.0),
            },
        ];
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &Snapshot::default(),
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &requests,
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Requests,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("Recent requests")));
        assert!(rows.iter().any(|row| row.contains("Time (UTC)")));
        assert!(rows.iter().any(|row| row.contains("Cached %")));
        assert!(rows.iter().any(|row| row.contains("Read s")));
        assert!(rows.iter().any(|row| row.contains("Write s")));
        assert!(rows.iter().any(|row| row.contains("12:34:56")));
        assert!(rows.iter().any(|row| row.contains("chatcmpl-2")));
        assert!(rows.iter().any(|row| row.contains("20.0%")));
        assert!(rows.iter().any(|row| row.contains("0.5s")));
        assert!(rows.iter().any(|row| row.contains("1.5s")));
        assert!(rows.iter().any(|row| row.contains("1.0s")));
        assert!(rows.iter().any(|row| row.contains("40.0")));
    }

    #[test]
    fn request_cells_use_semantic_styles() {
        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let requests = vec![RequestRecord {
            timestamp: String::from("12:34:56"),
            id: String::from("chatcmpl-1"),
            prompt_tokens: Some(100),
            cached_percent: Some(20.0),
            output_tokens: Some(80),
            read_duration_s: Some(0.5),
            write_duration_s: Some(1.5),
            tok_per_sec: Some(40.0),
        }];
        terminal
            .draw(|frame| draw_requests(frame, Rect::new(0, 0, 100, 12), &requests))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let width = buffer.area.width as usize;
        let row = buffer
            .content
            .chunks(width)
            .find(|row| {
                row.iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
                    .contains("chatcmpl-1")
            })
            .unwrap();
        let text: String = row.iter().map(|cell| cell.symbol()).collect();
        let column = |needle: &str| {
            let byte = text.find(needle).unwrap();
            text[..byte].chars().count()
        };
        let assert_style = |needle: &str, expected: Style| {
            let actual = row[column(needle)].style();
            assert_eq!(actual.fg, expected.fg, "{needle}");
            assert_eq!(actual.bg, expected.bg, "{needle}");
            assert_eq!(actual.add_modifier, expected.add_modifier, "{needle}");
        };
        assert_style("12:34:56", muted_style());
        assert_style("chatcmpl-1", emphasized_style(CYAN));
        assert_style("20.0%", colored_style(YELLOW));
        assert_style("0.5s", muted_style());
        assert_style("1.5s", muted_style());
        assert_style("40.0", emphasized_style(GREEN));
    }

    #[test]
    fn request_duration_styles_follow_the_threshold() {
        assert_eq!(request_duration_style(Some(4.9), YELLOW), muted_style());
        assert_eq!(
            request_duration_style(Some(5.0), YELLOW),
            colored_style(YELLOW)
        );
        assert_eq!(request_duration_style(Some(6.0), CYAN), colored_style(CYAN));
        assert_eq!(request_duration_style(None, CYAN), muted_style());
    }

    #[test]
    fn trends_shows_separate_read_and_write_rates() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let history = History {
            read_tok_s: VecDeque::from([120.0]),
            write_tok_s: VecDeque::from([40.0]),
            ..History::default()
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &Snapshot::default(),
                    &history,
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Trends,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows
            .iter()
            .any(|row| row.contains("Read tok/s: 120.0 tok/s")));
        assert!(rows
            .iter()
            .any(|row| row.contains("Decode/write tok/s: 40.0 tok/s")));
        let tab_row = rows
            .iter()
            .find(|row| row.contains("Overview") && row.contains("Trends"))
            .unwrap();
        assert!(tab_row.find("Requests").unwrap() < tab_row.find("Log").unwrap());
    }

    #[test]
    fn trend_chart_renders_axes_for_short_constant_history() {
        let values = VecDeque::from([42.0, 42.0]);
        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_trend_chart(
                    frame,
                    Rect::new(0, 0, 40, 10),
                    "GPU power",
                    &values,
                    "W",
                    YELLOW,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(content.contains("GPU power: 42 W  avg 42  peak 42"));
        assert!(content.contains("37.8"));
        assert!(content.contains("46.2"));
    }

    #[test]
    fn trend_chart_shows_na_for_empty_history() {
        let values = VecDeque::new();
        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_trend_chart(
                    frame,
                    Rect::new(0, 0, 40, 10),
                    "GPU load",
                    &values,
                    "%",
                    CYAN,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(content.contains("GPU load: n/a"));
        assert!(content.contains("n/a"));
    }

    #[test]
    fn trend_charts_include_gpu_and_system_metrics() {
        let history = History {
            read_tok_s: VecDeque::from([10.0, 20.0]),
            write_tok_s: VecDeque::from([5.0]),
            gpu_util: VecDeque::from([50.0, 75.0]),
            gpu_temp: VecDeque::from([60.0, 65.0]),
            gpu_power: VecDeque::from([100.0, 150.0]),
            ram_gib: VecDeque::from([20.0, 24.0]),
            cpu: VecDeque::from([30.0, 40.0]),
        };
        let metrics: [(&str, &VecDeque<f64>, &str, Color); 7] = [
            ("Read tok/s", &history.read_tok_s, "tok/s", CYAN),
            ("Decode/write tok/s", &history.write_tok_s, "tok/s", GREEN),
            ("GPU load", &history.gpu_util, "%", CYAN),
            ("GPU temperature", &history.gpu_temp, "C", ORANGE),
            ("GPU power", &history.gpu_power, "W", YELLOW),
            ("RAM used", &history.ram_gib, "GiB", GREEN),
            ("CPU load", &history.cpu, "%", CYAN),
        ];
        let backend = TestBackend::new(90, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_trend_charts(frame, Rect::new(0, 0, 90, 24), &metrics, 3);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let content: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        for label in [
            "Read tok/s",
            "Decode/write tok/s",
            "GPU load",
            "GPU temperature",
            "GPU power",
            "RAM used",
            "CPU load",
        ] {
            assert!(content.contains(label), "missing {label}");
        }
    }

    #[test]
    fn overview_shows_gauge_under_tokens() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let snapshot = Snapshot {
            inference: InferenceStatus {
                state: InferenceState::Reading,
                tokens: Some(50),
                context: Some(4096),
                prompt_tokens: Some(200),
                reading_total: Some(100),
                ..InferenceStatus::default()
            },
            ..Snapshot::default()
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Overview,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let tokens_row = rows
            .iter()
            .position(|row| row.contains("Tokens / context: 50 / 100"))
            .unwrap();
        let gauge_row = &rows[tokens_row + 1];
        assert!(!gauge_row.contains("Loading"));
        assert!(gauge_row.contains('━'));
        assert!(gauge_row.contains('─'));
        assert!(rows[tokens_row + 2].contains("Requests"));
    }

    #[test]
    fn writing_shows_an_empty_gauge_without_prompt_context() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let snapshot = Snapshot {
            inference: InferenceStatus {
                state: InferenceState::Writing,
                tokens: Some(80),
                context: Some(4096),
                ..InferenceStatus::default()
            },
            ..Snapshot::default()
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Overview,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let tokens_row = rows
            .iter()
            .position(|row| row.contains("Tokens written: 80"))
            .unwrap();
        let gauge_row = &rows[tokens_row + 1];
        assert!(!rows.iter().any(|row| row.contains("Tokens / context")));
        assert!(!gauge_row.contains('━'));
        assert!(gauge_row.contains('─'));
        assert!(!gauge_row.contains('╾'));
    }

    #[test]
    fn writing_shows_a_gauge_from_context_and_prompt_size() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let snapshot = Snapshot {
            inference: InferenceStatus {
                state: InferenceState::Writing,
                tokens: Some(50),
                context: Some(200),
                prompt_tokens: Some(100),
                ..InferenceStatus::default()
            },
            ..Snapshot::default()
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Overview,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        let tokens_row = rows
            .iter()
            .position(|row| row.contains("Tokens / max: 50 / 100"))
            .unwrap();
        let gauge_row = &rows[tokens_row + 1];
        assert!(gauge_row.contains('━'));
        assert!(gauge_row.contains('─'));
        assert!(!rows.iter().any(|row| row.contains("Tokens written")));
    }

    #[test]
    fn fan_format_uses_rpm() {
        assert_eq!(format_fan_rpm(Some(1441)), "1441 RPM");
        assert_eq!(format_fan_rpm(None), "n/a");
    }

    #[test]
    fn power_format_includes_the_configured_limit() {
        assert_eq!(
            format_power(Some(275.0), Some(282.0)),
            "275 W / 282 W limit"
        );
        assert_eq!(format_power(Some(275.0), None), "275 W");
        assert_eq!(format_power(None, Some(282.0)), "n/a / 282 W limit");
    }

    #[test]
    fn system_power_estimate_requires_both_components() {
        let cpu = CpuStatus {
            power_watts: Some(100.0),
            ..Default::default()
        };
        let gpu = GpuStatus {
            power_watts: Some(250.0),
            ..Default::default()
        };
        assert_eq!(system_power_estimate(&cpu, &gpu), Some(350.0));
        assert_eq!(system_power_estimate(&CpuStatus::default(), &gpu), None);
        assert_eq!(system_power_estimate(&cpu, &GpuStatus::default()), None);
    }

    #[test]
    fn power_trends_use_whole_watts() {
        let values = VecDeque::from([275.4, 282.6]);
        assert_eq!(metric_stats(&values, "W"), "283 W  avg 279  peak 283");
    }

    #[test]
    fn log_tab_scrolls_to_older_lines() {
        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let lines: Vec<String> = (0..10).map(|index| format!("line-{index:02}")).collect();
        let lines = log_entries(&lines);
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &Snapshot::default(),
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &lines,
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 2,
                        logo_tick: 0,
                    },
                    Tab::Log,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("line-02")));
        assert!(rows.iter().any(|row| row.contains("line-07")));
        assert!(!rows.iter().any(|row| row.contains("line-00")));
        assert!(!rows.iter().any(|row| row.contains("line-09")));
        assert_eq!(log_page_size(12), 6);
        assert_eq!(clamp_log_scroll(99, 10, 6), 4);
        assert!(rows.iter().any(|row| row.contains('█')));
        assert!(rows.iter().any(|row| row.contains('│')));
        assert!(rows.iter().any(|row| row.contains('↑')));
    }

    #[test]
    fn log_scrollbar_reaches_bottom_at_latest_lines() {
        let backend = TestBackend::new(20, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        let lines: Vec<String> = (0..10).map(|index| format!("line-{index:02}")).collect();
        let lines = log_entries(&lines);
        terminal
            .draw(|frame| draw_log(frame, Rect::new(0, 0, 20, 8), &lines, 0))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let x = buffer.area.width - 2;
        let y = buffer.area.height - 2;
        let cell = &buffer.content[(y * buffer.area.width + x) as usize];
        assert_eq!(cell.symbol(), "█");
    }

    #[test]
    fn crashes_tab_renders_and_scrolls_error_details() {
        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let error = (0..10)
            .map(|index| format!("line-{index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let snapshot = Snapshot {
            inference: InferenceStatus {
                error: Some(error.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 4,
                        logo_tick: 0,
                    },
                    Tab::Crashes,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("line-02")));
        assert!(rows.iter().any(|row| row.contains("line-07")));
        assert!(!rows.iter().any(|row| row.contains("line-00")));
        assert!(!rows.iter().any(|row| row.contains("line-09")));
        assert_eq!(crash_line_count(Some(&error), 100), 14);
    }

    #[test]
    fn disk_io_omits_the_source_row() {
        let backend = TestBackend::new(40, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_disk(frame, Rect::new(0, 0, 40, 8), &DiskStatus::default());
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let output: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(output.contains("Read"));
        assert!(output.contains("Write"));
        assert!(!output.contains("Source"));
        assert!(!output.contains("/proc/diskstats"));
    }

    #[test]
    fn sparkline_uses_distinct_utf8_glyphs() {
        let values = VecDeque::from([0.0, 50.0, 100.0]);
        let spark = sparkline(&values, 3);
        assert_eq!(spark.chars().count(), 3);
        assert!(spark.contains('▁'));
        assert!(spark.contains('█'));
    }

    #[test]
    fn logo_highlights_are_rendered_with_comet_colors() {
        let backend = TestBackend::new(100, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_logo(frame, Rect::new(0, 0, 100, 6), &InferenceState::Reading, 0))
            .unwrap();

        let buffer = terminal.backend().buffer();
        assert!(buffer.content.iter().any(|cell| cell.fg == LOGO_WHITE));
        assert!(buffer.content.iter().any(|cell| cell.fg == LOGO_TAIL));
        assert!(buffer.content.iter().any(|cell| cell.fg == LOGO_TAIL_FADE));
        assert!(buffer.content.iter().any(|cell| cell.fg == ORANGE));
    }

    #[test]
    fn busy_logo_highlight_moves_as_a_fading_comet() {
        let first = logo_highlights(&InferenceState::Reading, 0);
        let second = logo_highlights(&InferenceState::Writing, 1);
        assert_eq!(first.len(), 3);
        assert_eq!(second.len(), 3);
        assert_ne!(first, second);
        assert_eq!(first[0].2, LOGO_WHITE);
        assert_eq!(first[1].2, LOGO_TAIL);
        assert_eq!(first[2].2, LOGO_TAIL_FADE);
        assert!(!logo_highlights(&InferenceState::LookingAtPictures, 1).is_empty());
        for &(row, column, _) in first.iter().chain(second.iter()) {
            let character = KEYHOLE_LOGO[row].chars().nth(column).unwrap();
            assert!(!character.is_whitespace());
        }
    }

    #[test]
    fn idle_logo_sparkles_as_a_three_character_wave() {
        assert!(logo_highlights(&InferenceState::Ready, 0).is_empty());
        assert!(logo_highlights(&InferenceState::Ready, 1).is_empty());
        assert_eq!(logo_highlights(&InferenceState::Ready, 12).len(), 3);
        assert_eq!(logo_highlights(&InferenceState::Ready, 13).len(), 3);
        assert_eq!(logo_highlights(&InferenceState::Ready, 14).len(), 3);
        assert!(logo_highlights(&InferenceState::Ready, 15).is_empty());
        assert_eq!(logo_highlights(&InferenceState::Idle, 24).len(), 3);
        assert!(logo_highlights(&InferenceState::Starting, 12).is_empty());

        let idle = logo_highlights(&InferenceState::Idle, 12);
        for &(row, column, color) in idle.iter() {
            assert_eq!(color, LOGO_WHITE);
            let character = KEYHOLE_LOGO[row].chars().nth(column).unwrap();
            assert!(!character.is_whitespace());
        }
    }

    fn overview_regions() -> Vec<(Rect, Tab)> {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut regions = Vec::new();
        terminal
            .draw(|frame| {
                regions = draw(
                    frame,
                    &Snapshot::default(),
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Overview,
                );
            })
            .unwrap();
        regions
    }

    #[test]
    fn tab_bar_titles_are_clickable() {
        let regions = overview_regions();
        for tab in Tab::ALL {
            let (area, _) = regions
                .iter()
                .find(|(area, candidate)| *candidate == tab && area.height == 1)
                .unwrap();
            assert_eq!(tab_at(&regions, area.x, area.y), Some(tab));
            assert_eq!(tab_at(&regions, area.x + area.width - 1, area.y), Some(tab));
        }
        assert_eq!(tab_at(&regions, 0, 0), None);
    }

    #[test]
    fn overview_panes_open_detail_tabs() {
        let regions = overview_regions();
        let panes: Vec<(Rect, Tab)> = regions
            .iter()
            .copied()
            .filter(|(area, _)| area.height > 1)
            .collect();
        assert_eq!(
            panes
                .iter()
                .filter(|(_, tab)| *tab == Tab::Hardware)
                .count(),
            3
        );
        assert_eq!(
            panes.iter().filter(|(_, tab)| *tab == Tab::Trends).count(),
            1
        );
        let (gpu, _) = panes.iter().find(|(_, tab)| *tab == Tab::Hardware).unwrap();
        assert_eq!(tab_at(&regions, gpu.x + 1, gpu.y + 1), Some(Tab::Hardware));
        let (inference, _) = panes.iter().find(|(_, tab)| *tab == Tab::Trends).unwrap();
        assert_eq!(
            tab_at(&regions, inference.x + 1, inference.y + 1),
            Some(Tab::Trends)
        );
    }

    #[test]
    fn background_fills_the_whole_terminal() {
        let backend = TestBackend::new(150, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &Snapshot::default(),
                    &History::default(),
                    TabData {
                        assets: &AssetsInfo::default(),
                        log_lines: &[],
                        requests: &[],
                        connection: &ConnectionInfo::default(),
                        log_scroll: 0,
                        logo_tick: 0,
                    },
                    Tab::Overview,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert!(buffer.content.iter().all(|cell| cell.bg == BACKGROUND));
    }
}
