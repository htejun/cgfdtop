use std::io::{self, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use cgfd_collector::{CollectorBuilder, Snapshot};
use clap::Parser;
use crossbeam_channel::{select, tick, unbounded, Receiver};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

mod tui;

use tui::widgets;
use tui::App;

#[derive(Parser, Debug)]
#[command(version, about = "Per-cgroup open-FD count TUI")]
struct Cli {
    /// BPF cg_counts max entries.
    #[arg(long, default_value_t = 1024)]
    cgroups_max: u32,
    /// BPF fdtable_meta max entries.
    #[arg(long, default_value_t = 65536)]
    fdtables_max: u32,
    /// Aggregation tick (milliseconds).
    #[arg(long, default_value_t = 1000)]
    tick_ms: u64,
    /// Top-N for the bar view.
    #[arg(long, default_value_t = 20)]
    top_n: usize,
    /// Stream JSONL snapshots to stdout instead of running the TUI.
    #[arg(long)]
    no_tui: bool,
    /// Verbose logging (-v INFO, -vv DEBUG).
    #[arg(short, action = clap::ArgAction::Count)]
    verbose: u8,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let level = match cli.verbose {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level)).init();

    let handle = CollectorBuilder::new()
        .cgroups_max(cli.cgroups_max)
        .fdtables_max(cli.fdtables_max)
        .tick(Duration::from_millis(cli.tick_ms))
        .build()
        .context("build collector")?
        .start()
        .context("start collector")?;

    if cli.no_tui {
        let rx = handle.subscribe();
        let stdout = io::stdout();
        let mut w = stdout.lock();
        while let Ok(snap) = rx.recv() {
            let _ = writeln!(
                w,
                r#"{{"ts":{:?},"total_fds":{},"cgroups":{},"watches":{}}}"#,
                snap.ts, snap.total_fds, snap.total_cgroups, snap.inotify_watches,
            );
            w.flush().ok();
        }
        return Ok(());
    }

    run_tui(handle.subscribe(), cli.top_n)
}

fn run_tui(snapshots: Receiver<Snapshot>, top_n: usize) -> Result<()> {
    enable_raw_mode().context("enable_raw_mode")?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).context("enter alt screen")?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("Terminal::new")?;

    let result = tui_loop(&mut terminal, snapshots, top_n);

    disable_raw_mode().ok();
    execute!(io::stdout(), LeaveAlternateScreen).ok();
    terminal.show_cursor().ok();
    result
}

fn tui_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    snapshots: Receiver<Snapshot>,
    top_n: usize,
) -> Result<()> {
    let mut app = App::new(top_n);

    /* Spawn a key reader so we can select! across snapshots and input. */
    let (key_tx, key_rx) = unbounded::<KeyEvent>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = stop.clone();
    std::thread::spawn(move || {
        while !stop_for_thread.load(Ordering::Relaxed) {
            if let Ok(true) = crossterm::event::poll(Duration::from_millis(100)) {
                if let Ok(Event::Key(k)) = crossterm::event::read() {
                    if k.kind == KeyEventKind::Press || k.kind == KeyEventKind::Repeat {
                        let _ = key_tx.send(k);
                    }
                }
            }
        }
    });

    let render_tick = tick(Duration::from_millis(33));

    while !app.should_quit {
        terminal.draw(|f| widgets::render(f, &app))?;
        select! {
            recv(snapshots) -> snap => {
                if let Ok(s) = snap { app.update(s); }
            }
            recv(key_rx) -> ev => {
                if let Ok(k) = ev { handle_key(&mut app, k); }
            }
            recv(render_tick) -> _ => {}
        }
    }

    stop.store(true, Ordering::Relaxed);
    Ok(())
}

fn handle_key(app: &mut App, k: KeyEvent) {
    if k.modifiers.contains(KeyModifiers::CONTROL) && matches!(k.code, KeyCode::Char('c')) {
        app.should_quit = true;
        return;
    }
    match k.code {
        KeyCode::Char(c) => app.on_key(c),
        KeyCode::Up => app.on_up(),
        KeyCode::Down => app.on_down(),
        KeyCode::Enter => app.on_enter(),
        KeyCode::Esc => app.on_esc(),
        _ => {}
    }
}
