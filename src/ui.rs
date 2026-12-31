use crate::model::{CpuStatus, GpuStatus, InferenceStatus, MemoryStatus, Snapshot};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

// Tokyo Night-inspired palette.
const BACKGROUND: Color = Color::Rgb(26, 27, 38);
const FOREGROUND: Color = Color::Rgb(192, 202, 245);
const MUTED: Color = Color::Rgb(86, 95, 137);
const BORDER: Color = Color::Rgb(68, 75, 106);
const CYAN: Color = Color::Rgb(125, 207, 255);
const GREEN: Color = Color::Rgb(158, 206, 106);
const RED: Color = Color::Rgb(247, 118, 142);
const ORANGE: Color = Color::Rgb(255, 120, 70);
const MAX_DASHBOARD_WIDTH: u16 = 100;
const MAX_DASHBOARD_HEIGHT: u16 = 24;
const MAX_LOG_DASHBOARD_HEIGHT: u16 = 30;
const KEYHOLE_LOGO: [&str; 6] = [
    r#"   .---------.   _  __           _           _      "#,
    r#"  /   .-.     | | |/ /___  _   _| |__   ___ | | ___ "#,
    r#" |   (   )    | | ' // _ \| | | | '_ \ / _ \| |/ _ \"#,
    r#" |    / \     | | . \  __/| |_| | | | | (_) | |  __/"#,
    r#" |   /___\   /  |_|\_\___| \__, |_| |_|\___/|_|\___|"#,
    r#" '----------'              |___/"#,
];

fn base_style() -> Style {
    Style::default().fg(FOREGROUND).bg(BACKGROUND)
}

fn muted_style() -> Style {
    Style::default().fg(MUTED).bg(BACKGROUND)
}

fn border_style() -> Style {
    Style::default().fg(BORDER).bg(BACKGROUND)
}

pub fn draw(
    frame: &mut Frame,
    snapshot: &Snapshot,
    status_url: &str,
    log_lines: Option<&[String]>,
) {
    let max_height = if log_lines.is_some() {
        MAX_LOG_DASHBOARD_HEIGHT
    } else {
        MAX_DASHBOARD_HEIGHT
    };
    let area = centered_area(frame.area(), MAX_DASHBOARD_WIDTH, max_height);
    let outer = Block::default()
        .borders(Borders::ALL)
        .style(base_style())
        .border_style(border_style())
        .title("Keyhole Dashboard");
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let constraints = if log_lines.is_some() {
        vec![
            Constraint::Min(8),
            Constraint::Length(7),
            Constraint::Length(6),
            Constraint::Length(1),
            Constraint::Length(6),
        ]
    } else {
        vec![
            Constraint::Min(8),
            Constraint::Length(7),
            Constraint::Length(1),
            Constraint::Length(6),
        ]
    };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(inner);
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
    draw_cpu(frame, bottom_columns[1], &snapshot.cpu);
    let (footer_row, logo_row) = if log_lines.is_some() { (3, 4) } else { (2, 3) };
    if let Some(lines) = log_lines {
        draw_log(frame, rows[2], lines);
    }
    let footer =
        Paragraph::new(format!("q quit  r refresh  |  status: {status_url}")).style(muted_style());
    frame.render_widget(footer, rows[footer_row]);
    let logo_width = KEYHOLE_LOGO
        .iter()
        .map(|line| line.chars().count() as u16)
        .max()
        .unwrap_or(0);
    let logo_columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(logo_width)])
        .split(rows[logo_row]);
    let logo = Paragraph::new(
        KEYHOLE_LOGO
            .iter()
            .map(|line| Line::from(*line))
            .collect::<Vec<_>>(),
    )
    .style(Style::default().fg(ORANGE).bg(BACKGROUND));
    frame.render_widget(logo, logo_columns[1]);
}

fn draw_log(frame: &mut Frame, area: Rect, lines: &[String]) {
    let block = Block::default()
        .title("Keyhole log")
        .borders(Borders::ALL)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }

    let tail = if lines.is_empty() {
        vec![String::from("No Keyhole output yet")]
    } else {
        lines
            .iter()
            .skip(lines.len().saturating_sub(inner.height as usize))
            .cloned()
            .collect()
    };
    frame.render_widget(
        Paragraph::new(tail.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(base_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_inference(frame: &mut Frame, area: Rect, status: &InferenceStatus) {
    let block = Block::default()
        .title("Inference")
        .borders(Borders::ALL)
        .style(base_style())
        .border_style(border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let state_style = if matches!(status.state.as_str(), "Offline" | "Error") {
        Style::default().fg(RED).bg(BACKGROUND)
    } else if status.state == "Writing" {
        Style::default().fg(GREEN).bg(BACKGROUND)
    } else {
        Style::default().fg(CYAN).bg(BACKGROUND)
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled("State: ".to_string(), muted_style()),
            Span::styled(status.state.clone(), state_style),
        ]),
        labeled("Model", status.model.clone()),
        labeled("Throughput", format_rate(status.tok_per_sec)),
        labeled(
            "Tokens / context",
            format!(
                "{} / {}",
                format_count(status.tokens),
                format_count(status.context)
            ),
        ),
        labeled("Requests", format_count(status.requests)),
        labeled("Detail", status.detail.clone()),
    ];
    if let Some(error) = &status.error {
        lines.push(labeled("Error", error.clone()));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_gpu(frame: &mut Frame, area: Rect, gpu: &GpuStatus) {
    let block = Block::default()
        .title("AMD GPU")
        .borders(Borders::ALL)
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
        Paragraph::new(gpu.name.clone()).style(base_style()),
        rows[0],
    );

    let vram_ratio = match (gpu.vram_used, gpu.vram_total) {
        (Some(used), Some(total)) if total > 0 => Some(used as f64 / total as f64),
        _ => None,
    };
    let vram_label = match (gpu.vram_used, gpu.vram_total) {
        (Some(used), Some(total)) => format!("VRAM {} / {}", gib(used), gib(total)),
        _ => "VRAM n/a".into(),
    };
    render_gauge(frame, rows[1], vram_ratio, vram_label);
    let load_ratio = gpu.busy_percent.map(|value| value / 100.0);
    let load_label = gpu
        .busy_percent
        .map(|value| format!("GPU load {value:.0}%"))
        .unwrap_or_else(|| "GPU load n/a".into());
    render_gauge(frame, rows[2], load_ratio, load_label);

    let mut details = vec![
        labeled("Power", format_power(gpu.power_watts)),
        labeled("Temperature", format_temperature(gpu.temperature_c)),
    ];
    if let Some(error) = &gpu.error {
        details.push(labeled("Error", error.clone()));
    }
    frame.render_widget(
        Paragraph::new(details)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[3],
    );
}

fn draw_memory(frame: &mut Frame, area: Rect, memory: &MemoryStatus) {
    let block = Block::default()
        .title("System memory")
        .borders(Borders::ALL)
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
        lines.push(labeled("Error", error.clone()));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(base_style())
            .wrap(Wrap { trim: false }),
        rows[1],
    );
}

fn draw_cpu(frame: &mut Frame, area: Rect, cpu: &CpuStatus) {
    let block = Block::default()
        .title("CPU")
        .borders(Borders::ALL)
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
        Paragraph::new(cpu.name.clone()).style(base_style()),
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
    frame.render_widget(
        Paragraph::new(labeled("Cores", cores)).style(base_style()),
        rows[2],
    );

    if let Some(error) = &cpu.error {
        frame.render_widget(
            Paragraph::new(labeled("Error", error.clone())).style(base_style()),
            rows[3],
        );
    } else {
        let summary = match (
            cpu.per_core_min_percent,
            cpu.per_core_avg_percent,
            cpu.per_core_max_percent,
        ) {
            (Some(min), Some(avg), Some(max)) => {
                format!("{min:.0}% / {avg:.0}% / {max:.0}%")
            }
            _ => "n/a".into(),
        };
        frame.render_widget(
            Paragraph::new("Per-core min/avg/max:").style(muted_style()),
            rows[3],
        );
        frame.render_widget(
            Paragraph::new(format!("  {summary}")).style(base_style()),
            rows[4],
        );
    }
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

    let ratio = ratio.unwrap_or(0.0).clamp(0.0, 1.0);
    let label = format!("{label} ");
    let label_width = label.chars().count() as u16;
    let bar_width = area.width.saturating_sub(label_width + 2);
    let filled_width = ((bar_width as f64 * ratio).round() as u16).min(bar_width);
    let mut spans = vec![Span::styled(label, base_style())];
    if bar_width > 0 {
        spans.push(Span::styled("[", muted_style()));
        spans.push(Span::styled(
            "█".repeat(filled_width as usize),
            Style::default().fg(ORANGE).bg(BACKGROUND),
        ));
        spans.push(Span::styled(
            "░".repeat((bar_width - filled_width) as usize),
            muted_style(),
        ));
        spans.push(Span::styled("]", muted_style()));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(base_style()), area);
}

fn labeled(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label}: "), muted_style()),
        Span::styled(value, base_style()),
    ])
}

fn format_rate(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.1} tok/s"))
        .unwrap_or_else(|| "n/a".into())
}

fn format_count(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".into())
}

fn format_power(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.1} W"))
        .unwrap_or_else(|| "n/a".into())
}

fn format_temperature(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.1} C"))
        .unwrap_or_else(|| "n/a".into())
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn gauge_uses_distinct_utf8_glyphs_and_side_padding() {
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
        assert!(symbols.contains('█'), "missing filled glyph: {symbols:?}");
        assert!(symbols.contains('░'), "missing unfilled glyph: {symbols:?}");
        assert_eq!(buffer.content[0].symbol(), " ");
        assert_eq!(buffer.content[29].symbol(), " ");
    }

    #[test]
    fn memory_and_cpu_share_the_bottom_row() {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw(frame, &Snapshot::default(), "status", None))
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
    fn logo_last_line_keeps_its_alignment() {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw(frame, &Snapshot::default(), "status", None))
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
    fn launch_mode_shows_the_keyhole_log() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let lines = vec![
            String::from("serving keyhole-model on local context of 4096 tokens"),
            String::from("now chatcmpl-1: written 80 in 2 s"),
        ];
        terminal
            .draw(|frame| draw(frame, &Snapshot::default(), "status", Some(&lines)))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("Keyhole log")));
        assert!(rows.iter().any(|row| row.contains("written 80 in 2 s")));
    }
}
