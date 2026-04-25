use cgfd_collector::{CgroupRow, Snapshot, HISTORY_LEN, TABLE_SPARK_WINDOW};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Block, Borders, Cell, Chart, Dataset, GraphType, Paragraph, Row, Table, Wrap,
};
use ratatui::Frame;

use super::app::{App, View};
use super::theme;

const SPARK_WIDTH: usize = 16;
const SPARK_CHARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

const COL_FDS: u16 = 8;
const COL_PCT: u16 = 6;
const COL_DELTA: u16 = 6;
const COL_BAR: u16 = 20;

/// Compact sparkline: take the last `samples` from `history`, bucket
/// them into `width` characters (each bucket = max of its samples so
/// brief spikes don't disappear into a smoothing average).
fn sparkline(history: &[i64], width: usize, samples: usize) -> String {
    if history.is_empty() || width == 0 {
        return " ".repeat(width);
    }
    let take = history.len().min(samples);
    let start = history.len() - take;
    let window = &history[start..];

    if window.is_empty() {
        return " ".repeat(width);
    }
    let max_val = window.iter().copied().max().unwrap_or(1).max(1) as f64;

    let mut s = String::with_capacity(width);
    if window.len() <= width {
        for &v in window {
            let r = (v as f64) / max_val;
            let idx = ((r * (SPARK_CHARS.len() - 1) as f64).round()) as usize;
            s.push(SPARK_CHARS[idx.min(SPARK_CHARS.len() - 1)]);
        }
        while s.chars().count() < width {
            s.push(' ');
        }
    } else {
        for bucket in 0..width {
            let lo = bucket * window.len() / width;
            let hi = ((bucket + 1) * window.len() / width).max(lo + 1);
            let v = window[lo..hi.min(window.len())]
                .iter()
                .copied()
                .max()
                .unwrap_or(0);
            let r = (v as f64) / max_val;
            let idx = ((r * (SPARK_CHARS.len() - 1) as f64).round()) as usize;
            s.push(SPARK_CHARS[idx.min(SPARK_CHARS.len() - 1)]);
        }
    }
    s
}

fn truncate_path(p: &str, max: usize) -> String {
    if p.chars().count() <= max {
        return format!("{:<width$}", p, width = max);
    }
    let keep = max.saturating_sub(1);
    let bytes = p.as_bytes();
    let tail_start = bytes.len().saturating_sub(keep);
    format!("…{}", &p[tail_start..])
}

pub fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), /* header */
            Constraint::Min(0),    /* body   */
            Constraint::Length(1), /* footer */
        ])
        .split(area);

    render_header(f, chunks[0], &app.snap, app);

    if app.detail {
        render_detail(f, chunks[1], app);
    } else {
        match app.view {
            View::Table => render_table(f, chunks[1], app),
            View::Tree => render_tree(f, chunks[1], app),
        }
    }

    render_footer(f, chunks[2], app);
}

fn render_header(f: &mut Frame, area: Rect, s: &Snapshot, app: &App) {
    let view_label = match app.view {
        View::Table => "Table",
        View::Tree => "Tree",
    };
    let sort_label = match app.sort {
        super::app::SortKey::Fds => "FDs",
        super::app::SortKey::Delta => "Δ/s",
        super::app::SortKey::Name => "name",
    };

    let mut line: Vec<Span> = vec![
        Span::styled("cgfdtop ", theme::header().add_modifier(Modifier::BOLD)),
        Span::raw(format!(
            " {:>9} fds   {:>5} cgroups   {:>4} watches   ",
            s.total_fds, s.total_cgroups, s.inotify_watches,
        )),
        Span::styled(
            format!("view: {}", view_label),
            Style::default().fg(theme::ACCENT),
        ),
        Span::raw("   "),
        Span::styled(
            format!("sort: {}", sort_label),
            Style::default().fg(theme::ACCENT),
        ),
    ];

    let h = &s.health;
    if !h.iter_done {
        line.push(Span::raw("   "));
        line.push(Span::styled("[scanning…]", Style::default().fg(theme::WARN)));
    }
    if h.cg_full > 0 || h.meta_full > 0 {
        line.push(Span::raw("   "));
        line.push(Span::styled(
            format!("[map full meta={} cg={}]", h.meta_full, h.cg_full),
            Style::default().fg(theme::ERROR).add_modifier(Modifier::BOLD),
        ));
    }
    if h.negative_cgroups_now > 0 {
        line.push(Span::raw("   "));
        line.push(Span::styled(
            format!("[drift={}]", h.negative_cgroups_now),
            Style::default().fg(theme::WARN),
        ));
    }

    let p = Paragraph::new(Line::from(line)).block(Block::default().borders(Borders::ALL));
    f.render_widget(p, area);
}

fn render_footer(f: &mut Frame, area: Rect, app: &App) {
    let detail_hint = if app.detail {
        "Esc: close detail"
    } else {
        "Enter: detail"
    };
    let line = Line::from(vec![
        Span::styled(" 1", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":table  "),
        Span::styled("2", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":tree  "),
        Span::styled("t", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":toggle  │  "),
        Span::styled("f", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":sort fds  "),
        Span::styled("d", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":delta  "),
        Span::styled("n", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":name  │  "),
        Span::styled("↑↓", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":move  "),
        Span::raw(detail_hint),
        Span::raw("  │  "),
        Span::styled("q", Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw(":quit"),
    ]);
    let p = Paragraph::new(line).style(Style::default().fg(theme::DIM));
    f.render_widget(p, area);
}

fn render_table(f: &mut Frame, area: Rect, app: &App) {
    let s = &app.snap;
    let path_w = (area.width as usize)
        .saturating_sub(/* borders */ 2 + COL_FDS as usize + COL_PCT as usize + COL_DELTA as usize + SPARK_WIDTH + /* gutters */ 4)
        .max(20);

    let header = Row::new(vec![
        Cell::from("Cgroup"),
        Cell::from(format!("{:>w$}", "FDs", w = COL_FDS as usize)),
        Cell::from(format!("{:>w$}", "%", w = COL_PCT as usize)),
        Cell::from(format!("{:>w$}", "Δ/s", w = COL_DELTA as usize)),
        Cell::from("History"),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));

    let rows: Vec<Row> = s
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let p = if r.path.as_os_str().is_empty() {
                "/".to_string()
            } else {
                format!("/{}", r.path.display())
            };
            let path = truncate_path(&p, path_w);
            let history: Vec<i64> = r.history.iter().copied().collect();
            let spark = sparkline(&history, SPARK_WIDTH, TABLE_SPARK_WINDOW);
            let style = if i == app.selected {
                theme::selected()
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(path),
                Cell::from(format!("{:>w$}", r.count, w = COL_FDS as usize)),
                Cell::from(format!("{:>w$.1}", r.pct_of_total, w = COL_PCT as usize)),
                Cell::from(format!("{:>+w$}", r.delta, w = COL_DELTA as usize)),
                Cell::from(spark),
            ])
            .style(style)
        })
        .collect();

    let widths = [
        Constraint::Min(20),
        Constraint::Length(COL_FDS),
        Constraint::Length(COL_PCT),
        Constraint::Length(COL_DELTA),
        Constraint::Length(SPARK_WIDTH as u16),
    ];

    let table = Table::new(rows, widths).header(header).block(
        Block::default()
            .borders(Borders::ALL)
            .title("Cgroups  (History = last 5 min, max-bucketed)"),
    );
    f.render_widget(table, area);
}

fn render_tree(f: &mut Frame, area: Rect, app: &App) {
    use std::collections::BTreeMap;

    /* Aggregate self-fds per cgroup, then propagate to ancestors. */
    let mut self_fds: BTreeMap<String, i64> = BTreeMap::new();
    for r in &app.snap.rows {
        let key = if r.path.as_os_str().is_empty() {
            "/".to_string()
        } else {
            format!("/{}", r.path.display())
        };
        *self_fds.entry(key).or_insert(0) += r.count;
    }

    let mut subtree: BTreeMap<String, i64> = BTreeMap::new();
    for (path, fds) in &self_fds {
        let mut p = path.as_str();
        loop {
            *subtree.entry(p.to_string()).or_insert(0) += *fds;
            if p == "/" {
                break;
            }
            match p.rfind('/') {
                Some(0) => p = "/",
                Some(i) => p = &p[..i],
                None => break,
            }
        }
    }

    let total = subtree.get("/").copied().unwrap_or(1).max(1) as f64;

    /* Layout:  [name col, padded][FDs][%][bar]
     * name col = inner_width - (col_fds + col_pct + col_bar + 3 gutters)
     */
    let inner_width = area.width.saturating_sub(2) as usize; /* minus borders */
    let fixed = COL_FDS as usize + COL_PCT as usize + COL_BAR as usize + 3 /* gutters */;
    let name_col = inner_width.saturating_sub(fixed).max(20);

    let mut paths: Vec<&String> = subtree.keys().collect();
    paths.sort();
    let mut lines: Vec<Line> = Vec::with_capacity(paths.len());

    for p in paths {
        let depth = if p == "/" {
            0
        } else {
            p.matches('/').count()
        };
        let leaf = if p == "/" {
            "/".to_string()
        } else {
            p.rsplit('/').next().unwrap_or("/").to_string()
        };
        /* Render name as "  ├ leaf" with 2-char-per-depth indent. */
        let prefix = if depth == 0 {
            String::new()
        } else {
            format!("{}└ ", "  ".repeat(depth - 1))
        };
        let name = format!("{}{}", prefix, leaf);
        let name_padded = if name.chars().count() > name_col {
            let truncated = name
                .chars()
                .take(name_col.saturating_sub(1))
                .collect::<String>();
            format!("{}…", truncated)
        } else {
            format!("{:<width$}", name, width = name_col)
        };

        let st = subtree[p];
        let pct = (st as f64) / total * 100.0;
        let filled = ((pct / 100.0) * COL_BAR as f64).round() as usize;
        let bar = format!(
            "{}{}",
            "█".repeat(filled.min(COL_BAR as usize)),
            "░".repeat((COL_BAR as usize).saturating_sub(filled))
        );

        lines.push(Line::from(vec![
            Span::raw(name_padded),
            Span::raw(" "),
            Span::styled(
                format!("{:>w$}", st, w = COL_FDS as usize),
                Style::default().fg(theme::ACCENT),
            ),
            Span::raw(" "),
            Span::raw(format!("{:>w$.1}%", pct, w = COL_PCT as usize - 1)),
            Span::raw(" "),
            Span::styled(bar, Style::default().fg(theme::DIM)),
        ]));
    }

    let header = Line::from(vec![
        Span::styled(
            format!("{:<width$}", "Cgroup tree", width = name_col),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("{:>w$}", "FDs", w = COL_FDS as usize),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("{:>w$}", "%", w = COL_PCT as usize),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("{:<w$}", "subtree share", w = COL_BAR as usize),
            Style::default().add_modifier(Modifier::BOLD),
        ),
    ]);

    let mut all_lines = Vec::with_capacity(lines.len() + 1);
    all_lines.push(header);
    all_lines.extend(lines);

    let p = Paragraph::new(all_lines)
        .block(Block::default().borders(Borders::ALL).title("Tree"))
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

/// Build a `(seconds-ago, value)` series from the trailing `window`
/// samples of `history`. X is negative seconds (now = 0).
fn chart_series(history: &std::collections::VecDeque<i64>, window: usize) -> Vec<(f64, f64)> {
    let take = history.len().min(window);
    let start = history.len() - take;
    history
        .iter()
        .skip(start)
        .enumerate()
        .map(|(i, &v)| {
            let age = -(take as f64 - 1.0 - i as f64); /* -window..0 */
            (age, v as f64)
        })
        .collect()
}

fn render_chart(f: &mut Frame, area: Rect, title: &str, span_secs: f64, data: &[(f64, f64)]) {
    /* Compute Y-bounds from the data plus a touch of headroom so the
     * top line isn't right at the chart border. */
    let mut y_min = 0.0_f64;
    let mut y_max = data.iter().map(|(_, v)| *v).fold(0.0_f64, f64::max);
    if y_max <= 0.0 {
        y_max = 1.0;
    }
    let y_span = (y_max - y_min).max(1.0);
    y_max += y_span * 0.10;
    y_min -= y_span * 0.05;
    if y_min < 0.0 {
        y_min = 0.0;
    }

    let dataset = Dataset::default()
        .marker(symbols::Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(theme::ACCENT))
        .data(data);

    let span_label_left = if span_secs >= 3600.0 {
        format!("-{:.0}h", span_secs / 3600.0)
    } else {
        format!("-{:.0}m", span_secs / 60.0)
    };
    let span_label_mid = if span_secs >= 3600.0 {
        format!("-{:.0}m", span_secs / 60.0 / 2.0)
    } else {
        format!("-{:.0}m", span_secs / 60.0 / 2.0)
    };

    let chart = Chart::new(vec![dataset])
        .block(Block::default().borders(Borders::ALL).title(title.to_string()))
        .x_axis(
            Axis::default()
                .style(Style::default().fg(theme::DIM))
                .bounds([-span_secs, 0.0])
                .labels(vec![
                    Span::raw(span_label_left),
                    Span::raw(span_label_mid),
                    Span::raw("now".to_string()),
                ]),
        )
        .y_axis(
            Axis::default()
                .title(Span::styled("FDs", Style::default().fg(theme::DIM)))
                .style(Style::default().fg(theme::DIM))
                .bounds([y_min, y_max])
                .labels(vec![
                    Span::raw(format!("{:>5.0}", y_min)),
                    Span::raw(format!("{:>5.0}", y_min + (y_max - y_min) * 0.25)),
                    Span::raw(format!("{:>5.0}", (y_min + y_max) / 2.0)),
                    Span::raw(format!("{:>5.0}", y_min + (y_max - y_min) * 0.75)),
                    Span::raw(format!("{:>5.0}", y_max)),
                ]),
        );

    f.render_widget(chart, area);
}

fn render_detail(f: &mut Frame, area: Rect, app: &App) {
    let row: Option<&CgroupRow> = app.snap.rows.get(app.selected);
    let Some(r) = row else {
        let p = Paragraph::new("no selection")
            .block(Block::default().borders(Borders::ALL).title("Detail"));
        f.render_widget(p, area);
        return;
    };
    let path = if r.path.as_os_str().is_empty() {
        "/".to_string()
    } else {
        format!("/{}", r.path.display())
    };

    /* Layout: header (7 rows), 5-min chart (45% of remainder),
     * 1-hour chart (rest). */
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7),
            Constraint::Percentage(45),
            Constraint::Min(0),
        ])
        .split(area);

    let history_len = r.history.len();
    let oldest_age_s = history_len.saturating_sub(1);

    /* Cheap stats from the history. */
    let recent_5min: Vec<i64> = r
        .history
        .iter()
        .rev()
        .take(TABLE_SPARK_WINDOW)
        .copied()
        .collect();
    let max_5m = recent_5min.iter().copied().max().unwrap_or(0);
    let min_5m = recent_5min.iter().copied().min().unwrap_or(0);
    let avg_5m = if !recent_5min.is_empty() {
        recent_5min.iter().sum::<i64>() / recent_5min.len() as i64
    } else {
        0
    };

    let max_1h = r.history.iter().copied().max().unwrap_or(0);
    let min_1h = r.history.iter().copied().min().unwrap_or(0);
    let avg_1h = if !r.history.is_empty() {
        r.history.iter().sum::<i64>() / r.history.len() as i64
    } else {
        0
    };

    let header_lines = vec![
        Line::from(vec![Span::styled(
            path,
            Style::default().add_modifier(Modifier::BOLD).fg(theme::ACCENT),
        )]),
        Line::from(format!("cgroup_id        : {}", r.id)),
        Line::from(format!(
            "count (now)      : {} (raw {})    Δ this tick: {:+}    share: {:.1}%",
            r.count, r.raw_count, r.delta, r.pct_of_total
        )),
        Line::from(format!(
            "5 min   stats    : min={}  avg={}  max={}",
            min_5m, avg_5m, max_5m
        )),
        Line::from(format!(
            "1 hour  stats    : min={}  avg={}  max={}",
            min_1h, avg_1h, max_1h
        )),
        Line::from(format!(
            "history retained : {} / {} samples ({}s, ≈{:.1} min)",
            history_len,
            HISTORY_LEN,
            oldest_age_s,
            oldest_age_s as f64 / 60.0
        )),
    ];
    let header =
        Paragraph::new(header_lines).block(Block::default().borders(Borders::ALL).title("Detail"));
    f.render_widget(header, chunks[0]);

    /* Past 5 min chart — 1 sample per col. */
    let s5m = chart_series(&r.history, TABLE_SPARK_WINDOW);
    render_chart(f, chunks[1], "Past 5 min", TABLE_SPARK_WINDOW as f64, &s5m);

    /* Past 1 hour chart — full retention. */
    let s1h = chart_series(&r.history, HISTORY_LEN);
    render_chart(f, chunks[2], "Past 1 hour", HISTORY_LEN as f64, &s1h);
}
