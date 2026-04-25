use cgfd_collector::Snapshot;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum View {
    Table,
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
    pub selected: usize,
    pub detail: bool,
    pub should_quit: bool,
}

impl App {
    pub fn new() -> Self {
        Self {
            snap: Snapshot::empty(),
            view: View::Table,
            sort: SortKey::Fds,
            selected: 0,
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
            '1' => self.view = View::Table,
            '2' => self.view = View::Tree,
            't' => {
                self.view = match self.view {
                    View::Table => View::Tree,
                    View::Tree => View::Table,
                };
            }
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
