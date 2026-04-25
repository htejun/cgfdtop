use ratatui::style::{Color, Style};

pub const ACCENT: Color = Color::Cyan;
pub const WARN: Color = Color::Yellow;
pub const ERROR: Color = Color::Red;
pub const DIM: Color = Color::DarkGray;

pub fn header() -> Style {
    Style::default().fg(ACCENT).bg(Color::Reset)
}
pub fn selected() -> Style {
    Style::default().bg(Color::DarkGray)
}
