//! Live `ratatui` terminal dashboard for interactive `torr load` runs.

use std::io::{self, Stdout};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Gauge, Paragraph, Row, Sparkline, Table, Wrap};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use torr_load::LoadSnapshot;
use torr_metrics::{LatencySummaryMs, TrustLevel};

const MAX_SPARKLINE_SAMPLES: usize = 120;
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(80);

/// Returns `true` when `torr load` should render the interactive live terminal dashboard.
#[must_use]
pub const fn should_enable_tui(json: bool, no_tui: bool, stdout_is_tty: bool) -> bool {
    !json && !no_tui && stdout_is_tty
}

/// UI state rendered on each frame of the live load-testing dashboard.
#[derive(Debug, Clone)]
pub struct DashboardState {
    /// Load profile or request name.
    pub title: String,
    /// Executor mode summary (e.g. `open-loop rate=100.0/s max_vus=64`).
    pub mode_label: String,
    /// Target endpoint URL.
    pub target_url: String,
    /// Scheduled test duration.
    pub target_duration: Duration,
    /// Latest cumulative metrics snapshot received from the load engine.
    pub latest: Option<LoadSnapshot>,
    /// Bounded history of instantaneous RPS samples for the sparkline.
    pub rps_history: Vec<u64>,
    /// Set once graceful shutdown has been requested by the user.
    pub stopping: bool,
}

impl DashboardState {
    /// Creates an initial empty dashboard state before the first snapshot arrives.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        mode_label: impl Into<String>,
        target_url: impl Into<String>,
        target_duration: Duration,
    ) -> Self {
        Self {
            title: title.into(),
            mode_label: mode_label.into(),
            target_url: target_url.into(),
            target_duration,
            latest: None,
            rps_history: Vec::new(),
            stopping: false,
        }
    }

    /// Incorporates a new [`LoadSnapshot`] and appends to the bounded RPS history.
    pub fn apply_snapshot(&mut self, snapshot: LoadSnapshot) {
        let rounded_rps = if snapshot.recent_rps.is_finite() && snapshot.recent_rps >= 0.0 {
            snapshot.recent_rps.round() as u64
        } else {
            0
        };
        self.rps_history.push(rounded_rps);
        if self.rps_history.len() > MAX_SPARKLINE_SAMPLES {
            let excess = self.rps_history.len() - MAX_SPARKLINE_SAMPLES;
            self.rps_history.drain(..excess);
        }
        self.latest = Some(snapshot);
    }
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen, Hide) {
            let _ = disable_raw_mode();
            return Err(err.into());
        }

        let backend = CrosstermBackend::new(stdout);
        let mut terminal = match Terminal::new(backend) {
            Ok(term) => term,
            Err(err) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
                return Err(err.into());
            }
        };

        if let Err(err) = terminal.clear() {
            let _ = disable_raw_mode();
            let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen, Show);
            let _ = terminal.show_cursor();
            return Err(err.into());
        }

        Ok(Self { terminal })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen, Show);
        let _ = self.terminal.show_cursor();
    }
}

/// Runs the blocking terminal event/render loop until the load task signals completion.
///
/// Guarantees terminal restoration via RAII [`TerminalGuard`] on normal completion,
/// `q` / `Esc` / `Ctrl-C` cancellation, errors, or panics.
pub fn run_tui_loop(
    mut state: DashboardState,
    mut snapshot_rx: watch::Receiver<Option<LoadSnapshot>>,
    done: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut guard = TerminalGuard::enter()?;

    loop {
        if snapshot_rx.has_changed().unwrap_or(false)
            && let Some(snapshot) = snapshot_rx.borrow_and_update().clone()
        {
            state.apply_snapshot(snapshot);
        }

        if cancel.is_cancelled() {
            state.stopping = true;
        }

        guard
            .terminal
            .draw(|frame| render_dashboard(frame, &state))?;

        if done.load(Ordering::Acquire) {
            break;
        }

        if event::poll(EVENT_POLL_INTERVAL)?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
            && is_stop_key(key.code, key.modifiers)
        {
            state.stopping = true;
            cancel.cancel();
        }
    }

    Ok(())
}

const fn is_stop_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    matches!(code, KeyCode::Char('q' | 'Q') | KeyCode::Esc)
        || (matches!(code, KeyCode::Char('c' | 'C')) && modifiers.contains(KeyModifiers::CONTROL))
}

/// Renders the current [`DashboardState`] into a `ratatui` frame.
pub fn render_dashboard(frame: &mut Frame<'_>, state: &DashboardState) {
    let constraints = if frame.area().height >= 20 {
        [
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Length(6),
            Constraint::Min(3),
            Constraint::Length(1),
        ]
    } else {
        [
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(4),
            Constraint::Min(0),
            Constraint::Min(0),
            Constraint::Length(1),
        ]
    };

    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(frame.area());

    render_header(frame, areas[0], state);
    render_progress_gauge(frame, areas[1], state);
    render_throughput_row(frame, areas[2], state);
    render_latency_table(frame, areas[3], state);
    render_bottom_row(frame, areas[4], state);
    render_footer(frame, areas[5], state);
}

fn render_header(frame: &mut Frame<'_>, area: ratatui::layout::Rect, state: &DashboardState) {
    let trust_span = trust_badge_span(state.latest.as_ref());
    let header_line = Line::from(vec![
        Span::styled(
            format!(" {} ", state.title),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "| {} | {} | Trust: ",
            state.mode_label, state.target_url
        )),
        trust_span,
    ]);

    let block = Paragraph::new(header_line)
        .block(
            Block::default()
                .title("Torr Load Monitor")
                .borders(Borders::ALL),
        )
        .wrap(Wrap { trim: true });
    frame.render_widget(block, area);
}

fn render_progress_gauge(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    state: &DashboardState,
) {
    let target_secs = state.target_duration.as_secs_f64().max(0.001);
    let elapsed_secs = state
        .latest
        .as_ref()
        .map_or(0.0, |snap| snap.elapsed.as_secs_f64());
    let ratio = (elapsed_secs / target_secs).clamp(0.0, 1.0);
    let pct = ratio * 100.0;

    let label = if state.stopping {
        format!("Stopping gracefully... {elapsed_secs:.1}s / {target_secs:.1}s ({pct:.0}%)")
    } else {
        format!("{elapsed_secs:.1}s / {target_secs:.1}s ({pct:.0}%)")
    };

    let color = if state.stopping {
        Color::Yellow
    } else {
        Color::Cyan
    };

    let gauge = Gauge::default()
        .block(Block::default().title("Elapsed").borders(Borders::ALL))
        .gauge_style(Style::default().fg(color))
        .ratio(ratio)
        .label(label);
    frame.render_widget(gauge, area);
}

fn render_throughput_row(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    state: &DashboardState,
) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(area);

    let (live_rps, avg_rps, total, ok, errors, err_pct, dropped) = match &state.latest {
        Some(snap) => (
            snap.recent_rps,
            snap.summary.rps,
            snap.summary.total,
            snap.summary.ok,
            snap.summary.errors,
            snap.summary.error_rate * 100.0,
            snap.summary.dropped_iterations,
        ),
        None => (0.0, 0.0, 0, 0, 0, 0.0, 0),
    };

    let stats = Paragraph::new(vec![
        Line::from(format!(
            "Live RPS: {live_rps:.1}   |   Avg RPS: {avg_rps:.1}"
        )),
        Line::from(format!(
            "Total: {total}   OK: {ok}   Errors: {errors} ({err_pct:.2}%)   Dropped: {dropped}"
        )),
    ])
    .block(Block::default().title("Throughput").borders(Borders::ALL));
    frame.render_widget(stats, cols[0]);

    let sparkline = Sparkline::default()
        .block(Block::default().title("RPS History").borders(Borders::ALL))
        .data(&state.rps_history)
        .style(Style::default().fg(Color::Cyan));
    frame.render_widget(sparkline, cols[1]);
}

fn render_latency_table(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    state: &DashboardState,
) {
    let header = Row::new(["Metric", "p50", "p95", "p99", "max", "mean"])
        .style(Style::default().add_modifier(Modifier::BOLD));

    let rows: Vec<Row<'_>> = match &state.latest {
        Some(snap) => {
            let mut entries = vec![
                latency_row("Total (CO)", &snap.summary.latency_ms),
                latency_row("Service", &snap.summary.service_latency_ms),
            ];
            if let Some(lag) = &snap.summary.schedule_lag_ms {
                entries.push(latency_row("Sched Lag", lag));
            }
            entries
        }
        None => vec![Row::new(["Waiting", "-", "-", "-", "-", "-"])],
    };

    let widths = [
        Constraint::Length(12),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(10),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().title("Latency (ms)").borders(Borders::ALL));
    frame.render_widget(table, area);
}

fn latency_row<'a>(label: &'a str, summary: &LatencySummaryMs) -> Row<'a> {
    Row::new(vec![
        Cell::from(label),
        Cell::from(format!("{:.2}", summary.p50)),
        Cell::from(format!("{:.2}", summary.p95)),
        Cell::from(format!("{:.2}", summary.p99)),
        Cell::from(format!("{:.2}", summary.max)),
        Cell::from(format!("{:.2}", summary.mean)),
    ])
}

fn render_bottom_row(frame: &mut Frame<'_>, area: ratatui::layout::Rect, state: &DashboardState) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let mut status_lines = Vec::new();
    let mut trust_lines = Vec::new();

    match &state.latest {
        Some(snap) => {
            if snap.summary.status_counts.is_empty() && snap.summary.error_counts.is_empty() {
                status_lines.push(Line::from("No completed responses yet"));
            } else {
                for (code, count) in &snap.summary.status_counts {
                    status_lines.push(Line::from(format!("HTTP {code}: {count}")));
                }
                for (err, count) in &snap.summary.error_counts {
                    status_lines.push(Line::from(Span::styled(
                        format!("ERR ({count}): {err}"),
                        Style::default().fg(Color::Red),
                    )));
                }
            }

            if let Some(trust) = &snap.summary.trust {
                let (label, color) = trust_label_and_color(trust.level);
                trust_lines.push(Line::from(vec![
                    Span::raw("Level: "),
                    Span::styled(
                        label,
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                ]));
                if trust.reasons.is_empty() {
                    trust_lines.push(Line::from("Schedule pacing and VU capacity healthy"));
                } else {
                    for reason in &trust.reasons {
                        trust_lines.push(Line::from(format!("- {reason}")));
                    }
                }
            } else {
                trust_lines.push(Line::from("N/A (closed-loop executor)"));
            }
        }
        None => {
            status_lines.push(Line::from("Waiting for first sample..."));
            trust_lines.push(Line::from("Evaluating..."));
        }
    }

    let status_panel = Paragraph::new(status_lines)
        .block(
            Block::default()
                .title("Status Codes & Errors")
                .borders(Borders::ALL),
        )
        .wrap(Wrap { trim: true });
    frame.render_widget(status_panel, cols[0]);

    let trust_panel = Paragraph::new(trust_lines)
        .block(
            Block::default()
                .title("Trust Score Details")
                .borders(Borders::ALL),
        )
        .wrap(Wrap { trim: true });
    frame.render_widget(trust_panel, cols[1]);
}

fn render_footer(frame: &mut Frame<'_>, area: ratatui::layout::Rect, state: &DashboardState) {
    let text = if state.stopping {
        "Stopping load generator cleanly..."
    } else {
        "Press q, Esc, or Ctrl-C to stop gracefully"
    };
    let footer = Paragraph::new(text).style(Style::default().fg(Color::DarkGray));
    frame.render_widget(footer, area);
}

fn trust_badge_span(snapshot: Option<&LoadSnapshot>) -> Span<'static> {
    match snapshot.and_then(|s| s.summary.trust.as_ref()) {
        Some(trust) => {
            let (label, color) = trust_label_and_color(trust.level);
            Span::styled(
                label,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )
        }
        None => Span::styled(
            "N/A",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        ),
    }
}

const fn trust_label_and_color(level: TrustLevel) -> (&'static str, Color) {
    match level {
        TrustLevel::Green => ("GREEN", Color::Green),
        TrustLevel::Amber => ("AMBER", Color::Yellow),
        TrustLevel::Red => ("RED", Color::Red),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ratatui::backend::TestBackend;
    use torr_metrics::{LatencySummaryMs, LoadSummary, TrustReport};

    use super::*;

    fn sample_summary(trust: Option<TrustReport>) -> LoadSummary {
        LoadSummary {
            duration_secs: 2.5,
            total: 500,
            ok: 495,
            errors: 5,
            error_rate: 0.01,
            rps: 200.0,
            dropped_iterations: 2,
            latency_ms: LatencySummaryMs {
                min: 1.0,
                p50: 4.5,
                p95: 12.8,
                p99: 45.1,
                p999: 88.0,
                max: 110.4,
                mean: 6.3,
            },
            service_latency_ms: LatencySummaryMs {
                min: 0.9,
                p50: 4.1,
                p95: 11.4,
                p99: 39.0,
                p999: 72.0,
                max: 95.2,
                mean: 5.8,
            },
            schedule_lag_ms: trust.as_ref().map(|_| LatencySummaryMs {
                min: 0.01,
                p50: 0.2,
                p95: 1.1,
                p99: 1.9,
                p999: 3.0,
                max: 4.5,
                mean: 0.4,
            }),
            status_counts: BTreeMap::from([(200, 495), (503, 5)]),
            error_counts: BTreeMap::new(),
            trust,
        }
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn should_enable_tui_truth_table() {
        assert!(!should_enable_tui(false, false, false));
        assert!(should_enable_tui(false, false, true));
        assert!(!should_enable_tui(false, true, false));
        assert!(!should_enable_tui(false, true, true));
        assert!(!should_enable_tui(true, false, false));
        assert!(!should_enable_tui(true, false, true));
        assert!(!should_enable_tui(true, true, false));
        assert!(!should_enable_tui(true, true, true));
    }

    #[test]
    fn renders_initial_closed_loop_and_trust_states() {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

        let mut state = DashboardState::new(
            "Smoke Profile",
            "open-loop rate=200.0/s max_vus=64",
            "http://127.0.0.1:8080/work",
            Duration::from_secs(10),
        );

        terminal.draw(|f| render_dashboard(f, &state)).unwrap();
        let initial_text = buffer_text(&terminal);
        assert!(initial_text.contains("Smoke Profile"));
        assert!(initial_text.contains("Waiting"));

        state.apply_snapshot(LoadSnapshot {
            elapsed: Duration::from_secs(2),
            target_duration: Duration::from_secs(10),
            recent_rps: 185.0,
            summary: sample_summary(None),
        });
        terminal.draw(|f| render_dashboard(f, &state)).unwrap();
        let closed_text = buffer_text(&terminal);
        assert!(closed_text.contains("N/A"));
        assert!(closed_text.contains("HTTP 200: 495"));
        assert!(closed_text.contains("45.10"));

        for (level, expected_label, reason) in [
            (TrustLevel::Green, "GREEN", None),
            (
                TrustLevel::Amber,
                "AMBER",
                Some("schedule lag p99 reached 3.5ms".to_string()),
            ),
            (
                TrustLevel::Red,
                "RED",
                Some("12 iterations dropped".to_string()),
            ),
        ] {
            state.apply_snapshot(LoadSnapshot {
                elapsed: Duration::from_secs(5),
                target_duration: Duration::from_secs(10),
                recent_rps: 205.0,
                summary: sample_summary(Some(TrustReport {
                    level,
                    reasons: reason.clone().into_iter().collect(),
                })),
            });
            terminal.draw(|f| render_dashboard(f, &state)).unwrap();
            let rendered = buffer_text(&terminal);
            assert!(rendered.contains(expected_label));
            assert!(rendered.contains("Sched Lag"));
            if let Some(r) = reason {
                assert!(rendered.contains(&r));
            }
        }
    }

    #[test]
    fn renders_compact_terminal_without_panicking() {
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        let mut state = DashboardState::new(
            "Tiny",
            "closed-loop vus=4",
            "http://127.0.0.1:8080/",
            Duration::from_secs(5),
        );
        state.stopping = true;
        state.apply_snapshot(LoadSnapshot {
            elapsed: Duration::from_secs(3),
            target_duration: Duration::from_secs(5),
            recent_rps: 42.0,
            summary: sample_summary(Some(TrustReport {
                level: TrustLevel::Amber,
                reasons: vec!["lag".to_string()],
            })),
        });

        terminal.draw(|f| render_dashboard(f, &state)).unwrap();
        let rendered = buffer_text(&terminal);
        assert!(rendered.contains("Tiny"));
    }
}
