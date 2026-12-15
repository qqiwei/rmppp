//! `rmppp books`: a lazy, two-pane comparison of the device library and a
//! local folder, with copy and delete shortcuts.
//!
//! The UI only loads a folder when it is expanded and keeps loaded folders for
//! a short TTL.  Folders are navigation only; only PDF/EPUB documents are
//! compared, and a local EPUB pairs with the device's converted PDF.

mod model;
mod ops;
mod ui;

use crossterm::cursor;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use model::{Direction, Library, Node, Row, Side, Tree};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A second Ctrl+D within this window confirms a delete.
const DELETE_WINDOW: Duration = Duration::from_secs(3);

pub struct Options {
    pub root: PathBuf,
    pub host: String,
    pub device: Option<String>,
    pub indent: usize,
    pub cache_ttl: u64,
}

pub fn run(options: Options) -> Result<(), String> {
    let mut library = Library::open(
        &options.root,
        &options.host,
        options.device.as_deref(),
        Duration::from_secs(options.cache_ttl),
    )?;
    let tree = Tree::load(&mut library)?;
    let mut app = App {
        lib: library,
        tree,
        rows: Vec::new(),
        selected: 0,
        active: Side::Device,
        status: String::new(),
        status_error: false,
        copies: HashMap::new(),
        delete_armed: None,
        indent: options.indent,
        cache_ttl: options.cache_ttl,
    };
    app.refresh_rows();
    app.status = format!(
        "{} rows; enter folds folders, yellow arrows suggest, green arrows are real copies",
        app.rows.len()
    );

    let mut session = Session::start()?;
    let terminal = session
        .terminal
        .as_mut()
        .ok_or_else(|| "cannot open the terminal".to_owned())?;
    let result = app.event_loop(terminal);
    drop(session);
    result
}

struct App {
    lib: Library,
    tree: Tree,
    rows: Vec<Row>,
    selected: usize,
    active: Side,
    status: String,
    status_error: bool,
    /// Successful copies, keyed by merged path; the arrow turns green.
    copies: HashMap<String, Direction>,
    delete_armed: Option<(String, Instant)>,
    indent: usize,
    cache_ttl: u64,
}

impl App {
    fn event_loop(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    ) -> Result<(), String> {
        loop {
            terminal
                .draw(|frame| ui::draw(frame, self))
                .map_err(|err| format!("cannot draw the books view: {err}"))?;
            let event = event::read().map_err(|err| format!("cannot read a key: {err}"))?;
            if let Event::Key(key) = event {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                if self.handle(terminal, key) {
                    return Ok(());
                }
            }
        }
    }

    fn handle(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
        key: KeyEvent,
    ) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if !(control && key.code == KeyCode::Char('d')) {
            self.delete_armed = None;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc if !control => return true,
            KeyCode::Char('c') if control => return true,
            KeyCode::Left if control => self.copy(terminal, Direction::ToDevice),
            KeyCode::Right if control => self.copy(terminal, Direction::ToLocal),
            KeyCode::Left => self.active = Side::Device,
            KeyCode::Right => self.active = Side::Local,
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::Home => {
                self.selected = 0;
                self.reconcile_side();
            }
            KeyCode::End => {
                self.selected = self.rows.len().saturating_sub(1);
                self.reconcile_side();
            }
            KeyCode::Enter => self.toggle_selected(),
            KeyCode::Char('d') if control => self.delete_selected(terminal),
            KeyCode::Char('r') => self.refresh(),
            _ => {}
        }
        false
    }

    /// Paint a status line before a blocking operation (a large export or an
    /// rmdoc conversion can take a while).
    fn busy(&mut self, terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, text: String) {
        self.status = text;
        self.status_error = false;
        let _ = terminal.draw(|frame| ui::draw(frame, self));
    }

    fn selected_node(&self) -> Option<&Node> {
        let row = self.rows.get(self.selected)?;
        self.tree.node_at(&row.path)
    }

    fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let next = self.selected as isize + delta;
        self.selected = next.clamp(0, last as isize) as usize;
        self.reconcile_side();
    }

    /// Keep the active pane on a side that actually has this row.
    fn reconcile_side(&mut self) {
        let Some(node) = self.selected_node() else {
            return;
        };
        if node.item(self.active).is_none() && node.item(self.active.other()).is_some() {
            self.active = self.active.other();
        }
    }

    fn toggle_selected(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let path = row.path.clone();
        match self.tree.toggle(&mut self.lib, &path) {
            Ok(()) => {
                self.refresh_rows();
                self.status = format!("{} rows", self.rows.len());
                self.status_error = false;
            }
            Err(err) => {
                self.refresh_rows();
                self.set_error(err);
            }
        }
    }

    fn copy(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
        direction: Direction,
    ) {
        let Some(node) = self.selected_node().cloned() else {
            return;
        };
        self.busy(
            terminal,
            format!(
                "copying {} {}…",
                node.name(),
                match direction {
                    Direction::ToDevice => "to the device",
                    Direction::ToLocal => "to the local folder",
                }
            ),
        );
        match ops::copy(&mut self.lib, &node, direction) {
            Ok(message) => {
                self.copies.insert(node.rel(), direction);
                self.active = direction.target();
                self.status = message;
                self.status_error = false;
                self.reload_dir(&node.parent, Some(&node.rel()));
            }
            Err(err) => self.set_error(err),
        }
    }

    fn delete_selected(&mut self, terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) {
        let Some(node) = self.selected_node().cloned() else {
            return;
        };
        if node.dir {
            self.set_error("folders cannot be deleted in this view".to_owned());
            return;
        }
        let side = self.active;
        let key = format!("{}:{}", side.label(), node.rel());
        let now = Instant::now();
        let armed = matches!(
            &self.delete_armed,
            Some((armed_key, at)) if *armed_key == key && now.duration_since(*at) <= DELETE_WINDOW
        );
        if !armed {
            self.delete_armed = Some((key, now));
            self.status = format!(
                "delete {} on {}? press ctrl+d again within 3s",
                node.name(),
                side.label()
            );
            self.status_error = true;
            return;
        }
        self.delete_armed = None;
        self.busy(terminal, format!("deleting {}…", node.name()));

        let old_index = self.selected;
        match ops::delete(&self.lib, &node, side) {
            Ok(message) => {
                self.copies.remove(&node.rel());
                self.status = message;
                self.status_error = false;
                // Forget the row locally instead of re-listing: a device
                // delete restarts xochitl, so the web interface is briefly
                // down and an immediate reload would just show a curl error.
                self.lib.invalidate(&node.parent);
                self.tree.drop_item(side, &node.rel());
                self.refresh_rows();
                // The row disappeared: land on the next row below, or the last
                // row above when the deleted file was the last one.
                self.selected = old_index.min(self.rows.len().saturating_sub(1));
            }
            Err(err) => self.set_error(err),
        }
    }

    fn reload_dir(&mut self, rel: &str, prefer: Option<&str>) {
        let old_index = self.selected;
        if let Err(err) = self.tree.reload(&mut self.lib, rel) {
            self.set_error(err);
            return;
        }
        self.refresh_rows();
        if let Some(prefer) = prefer {
            self.select_rel(prefer);
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        if self.rows.is_empty() {
            self.selected = 0;
        } else if prefer.is_none() {
            self.selected = old_index.min(self.rows.len() - 1);
        }
        self.reconcile_side();
    }

    fn refresh(&mut self) {
        let expanded = self.tree.expanded_dirs();
        let prefer = self.selected_node().map(Node::rel);
        self.lib.clear_caches();
        let mut tree = match Tree::load(&mut self.lib) {
            Ok(tree) => tree,
            Err(err) => {
                self.set_error(err);
                return;
            }
        };
        let mut failure = None;
        if let Err(err) = tree.expand_all(&mut self.lib, &expanded) {
            failure = Some(err);
        }
        self.tree = tree;
        self.refresh_rows();
        if let Some(prefer) = prefer {
            self.select_rel(&prefer);
        }
        match failure {
            Some(err) => self.set_error(err),
            None => {
                self.status = format!("cache cleared; ttl {}s", self.cache_ttl);
                self.status_error = false;
            }
        }
    }

    fn refresh_rows(&mut self) {
        self.rows = model::rows(&self.tree.root);
        if self.rows.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.rows.len() {
            self.selected = self.rows.len() - 1;
        }
        self.reconcile_side();
    }

    fn select_rel(&mut self, rel: &str) {
        let found = self.rows.iter().position(|row| {
            self.tree
                .node_at(&row.path)
                .map(|node| node.rel() == rel)
                .unwrap_or(false)
        });
        if let Some(index) = found {
            self.selected = index;
        }
    }

    fn set_error(&mut self, message: String) {
        self.status = message;
        self.status_error = true;
    }
}

struct Session {
    terminal: Option<Terminal<CrosstermBackend<io::Stdout>>>,
}

impl Session {
    fn start() -> Result<Self, String> {
        enable_raw_mode().map_err(|err| format!("cannot enable the terminal: {err}"))?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen, cursor::Hide) {
            let _ = disable_raw_mode();
            return Err(format!("cannot enter the alternate screen: {err}"));
        }
        match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(terminal) => Ok(Self {
                terminal: Some(terminal),
            }),
            Err(err) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), LeaveAlternateScreen, cursor::Show);
                Err(format!("cannot open the terminal: {err}"))
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        if let Some(terminal) = self.terminal.as_mut() {
            let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen, cursor::Show);
        }
    }
}
