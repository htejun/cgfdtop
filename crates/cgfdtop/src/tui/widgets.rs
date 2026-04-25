use cgfd_collector::{CgroupRow, Snapshot};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    BarChart, Block, Borders, Cell, LineGauge, Paragraph, Row, Table, Wrap,
};
use ratatui::Frame;

use super::app::{App, View};
use super::theme;

const SPARK_WIDTH: usize = 8;
const SPARK_CHARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

fn sparkline(history: &[i64], width: usize) -> String {
    if history.is_empty() {
        return " ".repeat(width);
    }
    let max = history.iter().copied().max().unwrap_or(1).max(1) as f64;
    let mut s = String::with_capacity(width);
    let take = history.len().min(width);
    let skip = history.len() - take;
    for &v in &history[skip..] {
        let r = (v as f64) / max;
        let idx = ((r * (SPARK_CHARS.len() - 1) as f64).round()) as usize;
        s.push(SPARK_CHARS[idx.min(SPARK_CHARS.len() - 1)]);
    }
    while s.chars().count() < width {
        s.push(' ');
    }
    s
}

fn truncate_path(p: &str, max: usize) -> String {
    if p.len() <= max {
        return p.to_string();
    }
    let keep = max.saturating_sub(1);
    let tail = &p[p.len() - keep..];
    format!("…{}", tail)
}

pub fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    render_header(f, chunks[0], &app.snap, app);

    if app.detail {
        render_detail(f, chunks[1], app);
    } else {
        match app.view {
            View::Top => render_top(f, chunks[1], app),
            View::Bar => render_bar(f, chunks[1], app),
            View::Tree => render_tree(f, chunks[1], app),
        }
    }
}

fn render_header(f: &mut Frame, area: Rect, s: &Snapshot, app: &App) {
    let view_label = match app.view {
        View::Top => "[1]Top",
        View::Bar => "[2]Bar",
        View::Tree => "[3]Tree",
    };

    let mut line: Vec<Span> = vec![
        Span::styled("cgfdtop ", theme::header().add_modifier(Modifier::BOLD)),
        Span::raw(format!(
            " {:>9} fds   {:>5} cgroups   {:>4} watches   ",
            s.total_fds, s.total_cgroups, s.inotify_watches,
        )),
        Span::styled(view_label, Style::default().fg(theme::ACCENT)),
        Span::raw("   sort: "),
        Span::raw(format!("{:?}", app.sort)),
    ];

    let h = &s.health;
    if !h.iter_done {
        line.push(Span::raw("   "));
        line.push(Span::styled(
            "[scanning…]",
            Style::default().fg(theme::WARN),
        ));
    }
    if h.cg_full > 0 || h.meta_full > 0 {
        line.push(Span::raw("   "));
        line.push(Span::styled(
            format!(
                "[map full meta={} cg={}]",
                h.meta_full, h.cg_full
            ),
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

fn render_top(f: &mut Frame, area: Rect, app: &App) {
    let s = &app.snap;
    let path_w = (area.width as usize).saturating_sub(40).max(20);
    let header = Row::new(vec![
        Cell::from("Cgroup"),
        Cell::from("FDs"),
        Cell::from("%"),
        Cell::from("Δ/s"),
        Cell::from("Spark"),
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
            let spark = sparkline(&history, SPARK_WIDTH);
            let style = if i == app.selected {
                theme::selected()
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(path),
                Cell::from(format!("{:>7}", r.count)),
                Cell::from(format!("{:>5.1}", r.pct_of_total)),
                Cell::from(format!("{:>+5}", r.delta)),
                Cell::from(spark),
            ])
            .style(style)
        })
        .collect();

    let widths = [
        Constraint::Min(20),
        Constraint::Length(8),
        Constraint::Length(6),
        Constraint::Length(6),
        Constraint::Length(SPARK_WIDTH as u16),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().borders(Borders::ALL).title("cgroups"));
    f.render_widget(table, area);
}

fn render_bar(f: &mut Frame, area: Rect, app: &App) {
    let take = app.top_n.min(app.snap.rows.len());
    let owned: Vec<(String, u64)> = app.snap.rows[..take]
        .iter()
        .map(|r| {
            let p = if r.path.as_os_str().is_empty() {
                "/".to_string()
            } else {
                format!("/{}", r.path.display())
            };
            (truncate_path(&p, 24), r.count.max(0) as u64)
        })
        .collect();
    let data: Vec<(&str, u64)> = owned.iter().map(|(s, v)| (s.as_str(), *v)).collect();
    let bar = BarChart::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("Top {} cgroups by FD count", take)),
        )
        .bar_width(3)
        .bar_gap(1)
        .bar_style(Style::default().fg(theme::ACCENT))
        .value_style(
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .data(data.as_slice());
    f.render_widget(bar, area);
}

fn render_tree(f: &mut Frame, area: Rect, app: &App) {
    use std::collections::BTreeMap;

    // Build a map: path -> (self_fds, total_fds (subtree)).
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

    let mut lines: Vec<Line> = Vec::new();
    let mut paths: Vec<&String> = subtree.keys().collect();
    paths.sort();
    for p in paths {
        let depth = if p == "/" {
            0
        } else {
            p.matches('/').count()
        };
        let indent = "  ".repeat(depth);
        let last = if p == "/" {
            "/".to_string()
        } else {
            p.rsplit('/').next().unwrap_or("/").to_string()
        };
        let st = subtree[p];
        let _self_only = self_fds.get(p).copied().unwrap_or(0);
        let pct = (st as f64) / total * 100.0;
        let bar_w = 20;
        let filled = ((pct / 100.0) * bar_w as f64).round() as usize;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(bar_w - filled));
        lines.push(Line::from(vec![
            Span::raw(indent),
            Span::raw(last),
            Span::raw("  "),
            Span::styled(format!("{:>7}", st), Style::default().fg(theme::ACCENT)),
            Span::raw(format!("  {:>5.1}%  ", pct)),
            Span::styled(bar, Style::default().fg(theme::DIM)),
        ]));
    }

    let p = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title("tree"))
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

fn render_detail(f: &mut Frame, area: Rect, app: &App) {
    let row: Option<&CgroupRow> = app.snap.rows.get(app.selected);
    let body: Vec<Line> = match row {
        None => vec![Line::from("no selection")],
        Some(r) => {
            let p = if r.path.as_os_str().is_empty() {
                "/".to_string()
            } else {
                format!("/{}", r.path.display())
            };
            let history: Vec<i64> = r.history.iter().copied().collect();
            let spark = sparkline(&history, area.width.saturating_sub(4) as usize);
            vec![
                Line::from(vec![Span::styled(
                    p.clone(),
                    Style::default().add_modifier(Modifier::BOLD).fg(theme::ACCENT),
                )]),
                Line::from(format!("cgroup_id   : {}", r.id)),
                Line::from(format!("count       : {} (raw {})", r.count, r.raw_count)),
                Line::from(format!(
                    "delta this tick : {:+} ({:.1}% of system)",
                    r.delta, r.pct_of_total
                )),
                Line::from(""),
                Line::from(Span::raw(format!("history: {}", spark))),
                Line::from(""),
                Line::from("press Enter / Esc to return"),
            ]
        }
    };
    let p = Paragraph::new(body)
        .block(Block::default().borders(Borders::ALL).title("detail"));
    f.render_widget(p, area);

    /* faint health line at the bottom */
    if area.height > 4 {
        let h = &app.snap.health;
        let line = format!(
            " iter_done={}  meta_full={}  cg_full={}  underflow={}  neg_at_teardown={}",
            h.iter_done, h.meta_full, h.cg_full, h.underflow, h.neg_at_teardown,
        );
        let lg = LineGauge::default()
            .label(line)
            .filled_style(Style::default().fg(theme::DIM));
        let bottom = Rect {
            x: area.x + 1,
            y: area.bottom().saturating_sub(2),
            width: area.width.saturating_sub(2),
            height: 1,
        };
        f.render_widget(lg, bottom);
    }
}
