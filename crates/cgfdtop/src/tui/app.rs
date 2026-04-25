use std::collections::HashMap;
use std::path::PathBuf;

use cgfd_collector::Snapshot;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum View {
    Top,
    Bar,
    Tree,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum SortKey {
    Fds,
    Delta,
    Name,
}

pub struct App {
    pub snap: Snapshot,
    pub view: View,
    pub sort: SortKey,
    pub top_n: usize,
    pub selected: usize,
    #[allow(dead_code)]
    pub expanded: HashMap<PathBuf, bool>,
    pub detail: bool,
    pub should_quit: bool,
}

impl App {
    pub fn new(top_n: usize) -> Self {
        Self {
            snap: Snapshot::empty(),
            view: View::Top,
            sort: SortKey::Fds,
            top_n,
            selected: 0,
            expanded: HashMap::new(),
            detail: false,
            should_quit: false,
        }
    }

    pub fn update(&mut self, snap: Snapshot) {
        let len_before = self.snap.rows.len();
        self.snap = snap;
        self.sort_rows();
        if len_before == 0 && !self.snap.rows.is_empty() {
            self.selected = 0;
        }
        let n = self.snap.rows.len();
        if n > 0 && self.selected >= n {
            self.selected = n - 1;
        }
    }

    fn sort_rows(&mut self) {
        match self.sort {
            SortKey::Fds => {
                self.snap.rows.sort_by(|a, b| b.count.cmp(&a.count));
            }
            SortKey::Delta => {
                self.snap.rows.sort_by(|a, b| b.delta.cmp(&a.delta));
            }
            SortKey::Name => {
                self.snap.rows.sort_by(|a, b| a.path.cmp(&b.path));
            }
        }
    }

    pub fn on_key(&mut self, c: char) {
        match c {
            'q' => self.should_quit = true,
            '1' => self.view = View::Top,
            '2' => self.view = View::Bar,
            '3' => self.view = View::Tree,
            'f' => {
                self.sort = SortKey::Fds;
                self.sort_rows();
            }
            'd' => {
                self.sort = SortKey::Delta;
                self.sort_rows();
            }
            'n' => {
                self.sort = SortKey::Name;
                self.sort_rows();
            }
            '+' | '=' => self.top_n = (self.top_n + 5).min(200),
            '-' | '_' => self.top_n = self.top_n.saturating_sub(5).max(5),
            _ => {}
        }
    }

    pub fn on_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }
    pub fn on_down(&mut self) {
        let n = self.snap.rows.len();
        if n > 0 && self.selected + 1 < n {
            self.selected += 1;
        }
    }
    pub fn on_enter(&mut self) {
        self.detail = !self.detail;
    }
    pub fn on_esc(&mut self) {
        self.detail = false;
    }
}
