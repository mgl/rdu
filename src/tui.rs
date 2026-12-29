//! Interactive browser: keys update a [`Model`], and [`view`] draws it.

mod view;

use std::io;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;

use crate::format::SizeFormat;
use crate::session::{Applied, Session};
use crate::tree::{Flag, SortBy};

/// What the browser is currently doing.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Browsing,
    /// Typing a name filter.
    Filtering,
    Help,
    ConfirmDelete,
    Deleting,
    Message,
}

/// Browser state.
struct Model {
    session: Session,
    /// Selected row.
    cursor: usize,
    mode: Mode,
    size_format: SizeFormat,
    quit: bool,
    confirmation: String,
    exit_after_delete: bool,
    apply_requested: bool,
    message: String,
    dialog_scroll: u16,
}

impl Model {
    fn new(session: Session, size_format: SizeFormat) -> Self {
        Self {
            session,
            cursor: 0,
            mode: Mode::Browsing,
            size_format,
            quit: false,
            confirmation: String::new(),
            exit_after_delete: false,
            apply_requested: false,
            message: String::new(),
            dialog_scroll: 0,
        }
    }

    /// Handles one key press.
    fn on_key(&mut self, key: KeyEvent) {
        let interrupt = key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL;
        match self.mode {
            Mode::Filtering | Mode::Help | Mode::Message if interrupt => {
                self.mode = Mode::Browsing;
                self.request_delete(true);
            }
            Mode::Help => self.mode = Mode::Browsing,
            Mode::Filtering => self.filter_key(key),
            Mode::Browsing => self.browse_key(key),
            Mode::ConfirmDelete => self.confirm_key(key),
            Mode::Deleting => {}
            Mode::Message => match key.code {
                KeyCode::PageDown => self.dialog_scroll = self.dialog_scroll.saturating_add(5),
                KeyCode::PageUp => self.dialog_scroll = self.dialog_scroll.saturating_sub(5),
                _ => self.mode = Mode::Browsing,
            },
        }
    }

    fn browse_key(&mut self, key: KeyEvent) {
        let last = self.session.rows().len().saturating_sub(1);
        match key.code {
            KeyCode::Char('q') => self.request_delete(true),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.request_delete(true);
            }

            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.cursor = 0,
            KeyCode::End | KeyCode::Char('G') => self.cursor = last,
            KeyCode::PageDown => self.cursor = (self.cursor + 10).min(last),
            KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(10),

            KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => {
                if self.session.enter(self.cursor) {
                    self.cursor = 0;
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if let Some(row) = self.session.leave() {
                    self.cursor = row;
                }
            }

            KeyCode::Char('s') => self.sort_by(SortBy::Usage),
            KeyCode::Char('n') => self.sort_by(SortBy::Name),
            KeyCode::Char('C') => self.sort_by(SortBy::ItemCount),
            KeyCode::Char('m') => self.sort_by(SortBy::Mtime),
            KeyCode::Char('a') => self.session.toggle_apparent(),
            KeyCode::Char('d') | KeyCode::Delete => self.toggle_mark(),
            KeyCode::Char('u') => self.session.clear_marks(),
            KeyCode::Char('x') => self.request_delete(false),

            KeyCode::Char('/') => {
                self.mode = Mode::Filtering;
                self.session.set_filter(String::new());
            }
            KeyCode::Char('?') => self.mode = Mode::Help,
            _ => {}
        }
    }

    fn sort_by(&mut self, sort: SortBy) {
        self.session.sort_by(sort);
        self.cursor = 0;
    }

    fn toggle_mark(&mut self) {
        if self.session.marks().is_none() {
            self.show_message(
                "This browser is read-only; deletion is disabled (saved report or failed rescan)."
                    .into(),
            );
        } else if let Err(err) = self.session.toggle_mark(self.cursor) {
            self.show_message(format!("Cannot mark entry: {err}"));
        }
    }

    fn request_delete(&mut self, exiting: bool) {
        if self.session.marks().is_some_and(|marks| marks.len() > 0) {
            self.confirmation.clear();
            self.dialog_scroll = 0;
            self.exit_after_delete = exiting;
            self.mode = Mode::ConfirmDelete;
        } else if exiting {
            self.quit = true;
        }
    }

    fn confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.mode = Mode::Browsing,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.mode = Mode::Browsing;
            }
            KeyCode::PageDown => self.dialog_scroll = self.dialog_scroll.saturating_add(5),
            KeyCode::PageUp => self.dialog_scroll = self.dialog_scroll.saturating_sub(5),
            KeyCode::Backspace => {
                self.confirmation.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.confirmation.len() < 32 {
                    self.confirmation.push(c);
                }
            }
            KeyCode::Enter if self.confirmation == "DELETE" => {
                self.apply_requested = true;
                self.mode = Mode::Deleting;
            }
            _ => {}
        }
    }

    fn show_message(&mut self, message: String) {
        self.message = message;
        self.dialog_scroll = 0;
        self.mode = Mode::Message;
    }

    fn filter_key(&mut self, key: KeyEvent) {
        let mut filter = self.session.filter().to_owned();
        match key.code {
            KeyCode::Esc => {
                filter.clear();
                self.mode = Mode::Browsing;
            }
            KeyCode::Enter => self.mode = Mode::Browsing,
            KeyCode::Backspace => {
                filter.pop();
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                filter.push(c);
            }
            _ => {}
        }
        self.session.set_filter(filter);
        self.clamp_cursor();
    }

    /// Keeps the cursor on a row after the list has changed.
    fn clamp_cursor(&mut self) {
        let last = self.session.rows().len().saturating_sub(1);
        self.cursor = self.cursor.min(last);
    }

    /// Shows the outcome of a deletion, or leaves if that was requested.
    fn finish_apply(&mut self, applied: Applied) {
        let (message, succeeded) = self.session.finish_apply(applied);
        self.clamp_cursor();
        if succeeded && self.exit_after_delete {
            self.quit = true;
        } else {
            self.show_message(message);
        }
    }
}

/// Runs the browser and restores the terminal on exit. Returns the final state
/// of the tree.
pub fn run(session: Session, size_format: SizeFormat) -> io::Result<Flag> {
    let mut model = Model::new(session, size_format);
    let result = ratatui::try_init().and_then(|mut terminal| event_loop(&mut terminal, &mut model));
    let restored = ratatui::try_restore();
    result.and(restored)?;
    Ok(model.session.tree().stats.flag)
}

fn event_loop(terminal: &mut DefaultTerminal, model: &mut Model) -> io::Result<()> {
    std::thread::scope(|scope| {
        let mut worker: Option<std::thread::ScopedJoinHandle<'_, Applied>> = None;
        loop {
            if let Some(finished) = worker.take_if(|worker| worker.is_finished()) {
                let applied = finished.join().map_err(|_| {
                    io::Error::other("Deletion worker panicked; filesystem may have changed")
                })?;
                model.finish_apply(applied);
            }
            if model.quit {
                return Ok(());
            }
            if std::mem::take(&mut model.apply_requested) {
                let live = model.session.start_apply().expect("live session");
                worker = Some(scope.spawn(move || live.apply()));
            }
            terminal.draw(|frame| view::draw(frame, model))?;

            if (worker.is_none() || event::poll(Duration::from_millis(50))?)
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                model.on_key(key);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Dir, Order, Stats};
    use std::path::PathBuf;

    fn press(model: &mut Model, code: KeyCode) {
        model.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// ```text
    /// root/           big.bin 8k, small.txt 1k
    ///   docs/         notes.md 4k
    ///     deep/       leaf 2k
    ///   empty/
    /// ```
    fn sample() -> Dir {
        let mut root = Dir::new("/tmp/sample");
        root.push_file("big.bin", Stats::file(8192, 8192, 300));
        root.push_file("small.txt", Stats::file(1024, 1024, 100));

        let mut docs = Dir::new("docs");
        docs.push_file("notes.md", Stats::file(4096, 4096, 200));
        let mut deep = Dir::new("deep");
        deep.push_file("leaf", Stats::file(2048, 2048, 150));
        deep.finish(1);
        docs.push_dir(deep);
        docs.finish(2);

        let mut empty = Dir::new("empty");
        empty.finish(0);

        root.push_dir(docs);
        root.push_dir(empty);
        root.finish(4);
        root
    }

    fn browse(tree: Dir) -> Model {
        let session = Session::new(tree, false, None).unwrap();
        Model::new(session, SizeFormat::Binary)
    }

    fn model() -> Model {
        browse(sample())
    }

    fn live_model(root: &std::path::Path) -> Model {
        let root = root.to_owned();
        let rescan = move || {
            crate::scan::run(
                &root,
                &crate::filter::Filters::default(),
                crate::scan::Options::default(),
                &crate::scan::Progress::default(),
                1,
            )
        };
        let tree = rescan().unwrap();
        let session = Session::new(tree, false, Some(Box::new(rescan))).unwrap();
        Model::new(session, SizeFormat::Binary)
    }

    /// Applies the marks as the event loop does.
    fn apply(model: &mut Model) {
        let live = model.session.start_apply().unwrap();
        model.finish_apply(live.apply());
    }

    fn type_text(model: &mut Model, text: &str) {
        for c in text.chars() {
            press(model, KeyCode::Char(c));
        }
    }

    #[test]
    fn marking_and_cancelling_never_delete_and_confirmation_is_exact() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), "data").unwrap();
        let mut model = live_model(root.path());
        press(&mut model, KeyCode::Char('d'));
        assert_eq!(model.session.marks().unwrap().len(), 1);
        assert!(root.path().join("file").exists());
        let screen = render(&model, 120, 12);
        assert!(
            screen.contains("1 marked") && screen.contains("potential release"),
            "{screen}"
        );
        assert!(
            screen
                .lines()
                .any(|line| line.contains("file") && line.contains('D'))
        );

        press(&mut model, KeyCode::Char('x'));
        assert_eq!(model.mode, Mode::ConfirmDelete);
        press(&mut model, KeyCode::Enter);
        assert!(!model.apply_requested);
        type_text(&mut model, "delete");
        press(&mut model, KeyCode::Enter);
        assert!(!model.apply_requested);
        press(&mut model, KeyCode::Esc);
        assert_eq!(model.mode, Mode::Browsing);
        assert_eq!(model.session.marks().unwrap().len(), 1);

        press(&mut model, KeyCode::Char('x'));
        assert!(model.confirmation.is_empty());
        type_text(&mut model, "DELETE");
        let screen = render(&model, 120, 20);
        assert!(screen.contains("PERMANENT deletion"), "{screen}");
        assert!(screen.contains("ALL contents"), "{screen}");
        assert!(
            screen.contains(&root.path().join("file").to_string_lossy().to_string()),
            "{screen}"
        );
        assert!(screen.contains("Type DELETE: DELETE"), "{screen}");
        press(&mut model, KeyCode::Enter);
        assert!(model.apply_requested);
        assert_eq!(model.mode, Mode::Deleting);
        assert!(root.path().join("file").exists(), "only the worker deletes");
    }

    #[test]
    fn quitting_reviews_marks_and_clearing_them_allows_a_non_destructive_exit() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), "data").unwrap();
        let mut model = live_model(root.path());
        press(&mut model, KeyCode::Char('d'));
        press(&mut model, KeyCode::Char('q'));
        assert!(!model.quit);
        assert!(model.exit_after_delete);
        assert_eq!(model.mode, Mode::ConfirmDelete);
        press(&mut model, KeyCode::Esc);
        press(&mut model, KeyCode::Char('u'));
        assert_eq!(model.session.marks().unwrap().len(), 0);
        press(&mut model, KeyCode::Char('q'));
        assert!(model.quit);
        assert!(root.path().join("file").exists());
    }

    #[test]
    fn imported_reports_cannot_mark_or_delete() {
        let mut model = model();
        press(&mut model, KeyCode::Char('d'));
        assert_eq!(model.mode, Mode::Message);
        assert!(model.message.contains("read-only"));
        assert!(model.session.marks().is_none());
        assert!(!model.apply_requested);
        press(&mut model, KeyCode::Esc);
        press(&mut model, KeyCode::Char('x'));
        assert_eq!(model.mode, Mode::Browsing);
    }

    #[test]
    fn marking_uses_filtered_selection_and_preserves_exact_filename_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let name = std::ffi::OsStr::from_bytes(b"bad\xff");
        std::fs::write(root.path().join(name), "data").unwrap();
        std::fs::write(root.path().join("keep"), "data").unwrap();
        let mut model = live_model(root.path());
        press(&mut model, KeyCode::Char('/'));
        type_text(&mut model, "bad");
        press(&mut model, KeyCode::Enter);
        press(&mut model, KeyCode::Char('d'));
        let marks = model.session.marks().unwrap();
        assert!(marks.covers(std::path::Path::new(name)));
        apply(&mut model);
        assert!(!root.path().join(name).exists());
        assert!(root.path().join("keep").exists());
    }

    #[test]
    fn marked_directories_cover_children_without_counting_them_twice() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("folder")).unwrap();
        std::fs::write(root.path().join("folder/file"), "data").unwrap();
        let mut model = live_model(root.path());
        let expected_usage = model.session.rows()[0].stats.usage;
        press(&mut model, KeyCode::Right);
        press(&mut model, KeyCode::Char('d'));
        press(&mut model, KeyCode::Left);
        press(&mut model, KeyCode::Char('d'));
        assert_eq!(model.session.marks().unwrap().len(), 1);
        assert_eq!(model.session.marks().unwrap().usage(), expected_usage);
        press(&mut model, KeyCode::Right);
        let screen = render(&model, 120, 12);
        assert!(
            screen
                .lines()
                .any(|line| line.contains("file") && line.contains('D'))
        );
        press(&mut model, KeyCode::Char('a'));
        assert_eq!(model.session.marks().unwrap().usage(), expected_usage);
    }

    #[test]
    fn rescanning_recomputes_totals_and_restores_navigation_by_name_not_index() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("folder")).unwrap();
        std::fs::write(root.path().join("folder/file"), "data").unwrap();
        let mut model = live_model(root.path());
        let old_items = model.session.tree().stats.items;
        let old_usage = model.session.tree().stats.usage;
        press(&mut model, KeyCode::Right);
        press(&mut model, KeyCode::Char('d'));
        apply(&mut model);
        assert!(model.session.current_path().ends_with("folder"));
        assert!(model.session.rows().is_empty());
        assert_eq!(model.session.tree().stats.items, old_items - 1);
        assert!(model.session.tree().stats.usage < old_usage);
        assert_eq!(model.session.current().stats.flag, Flag::Empty);
    }

    #[test]
    fn pending_delete_dialogs_render_at_small_sizes_and_keep_the_prompt_visible() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), "data").unwrap();
        let mut model = live_model(root.path());
        press(&mut model, KeyCode::Char('d'));
        press(&mut model, KeyCode::Char('x'));
        for (width, height) in [(100, 10), (20, 5), (5, 2), (1, 1)] {
            render(&model, width, height);
        }
        press(&mut model, KeyCode::PageDown);
        let screen = render(&model, 100, 10);
        assert!(screen.contains("Type DELETE:"), "{screen}");
        assert!(!model.apply_requested);
    }

    #[test]
    fn opens_on_the_largest_child() {
        let model = model();
        let rows = model.session.rows();
        assert_eq!(rows[0].name, "big.bin", "8k beats docs' 6k");
        assert_eq!(model.cursor, 0, "and the cursor starts on it");
    }

    #[test]
    fn navigation_descends_and_returns_to_the_directory_it_left() {
        let mut model = model();
        press(&mut model, KeyCode::Down);
        assert_eq!(model.session.rows()[model.cursor].name, "docs");
        press(&mut model, KeyCode::Right);

        assert!(model.session.current_path().ends_with("docs"));
        assert!(model.session.rows().iter().any(|r| r.name == "notes.md"));

        press(&mut model, KeyCode::Left);
        assert_eq!(
            model
                .session
                .rows()
                .get(model.cursor)
                .map(|r| r.name.as_str()),
            Some("docs"),
            "coming back up lands on the directory just left"
        );
    }

    #[test]
    fn entering_a_file_does_nothing() {
        let mut model = model();
        assert_eq!(model.session.rows()[model.cursor].name, "big.bin");
        press(&mut model, KeyCode::Right);
        assert_eq!(model.session.current_path(), PathBuf::from("/tmp/sample"));
    }

    #[test]
    fn repeating_a_sort_key_reverses_it() {
        let mut model = model();
        assert_eq!(model.session.rows()[0].name, "big.bin");

        press(&mut model, KeyCode::Char('s'));
        assert_eq!(model.session.sort().1, Order::Ascending);
        assert_eq!(model.session.rows()[0].name, "empty", "smallest first now");

        press(&mut model, KeyCode::Char('n'));
        assert_eq!(model.session.sort().0, SortBy::Name);
        assert_eq!(
            model.session.sort().1,
            Order::Descending,
            "a different sort key resets the direction"
        );
    }

    #[test]
    fn every_sort_key_selects_its_field_and_the_header_names_it() {
        for (key, field, title) in [
            ('s', SortBy::Usage, "size ↑"),
            ('n', SortBy::Name, "name ↓"),
            ('C', SortBy::ItemCount, "items ↓"),
            ('m', SortBy::Mtime, "mtime ↓"),
        ] {
            let mut model = model();
            press(&mut model, KeyCode::Down);
            press(&mut model, KeyCode::Char(key));
            assert_eq!(model.session.sort().0, field);
            assert_eq!(model.cursor, 0);
            let screen = render(&model, 100, 10);
            assert!(screen.contains(title), "{screen}");
        }
    }

    #[test]
    fn the_footer_shows_marks_only_when_there_are_some() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), "data").unwrap();
        let mut model = live_model(root.path());
        assert!(!render(&model, 100, 10).contains("marked"));
        press(&mut model, KeyCode::Char('d'));
        assert!(render(&model, 100, 10).contains("1 marked"));
    }

    #[test]
    fn only_a_successful_deletion_exits_and_only_when_asked_to() {
        for (key, root_vanishes, quits) in
            [('q', false, true), ('x', false, false), ('q', true, false)]
        {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("file"), "data").unwrap();
            let mut model = live_model(root.path());
            press(&mut model, KeyCode::Char('d'));
            press(&mut model, KeyCode::Char(key));
            if root_vanishes {
                std::fs::remove_dir_all(root.path()).unwrap();
            }
            apply(&mut model);
            assert_eq!(model.quit, quits);
            assert_eq!(model.mode == Mode::Message, !quits);
        }
    }

    #[test]
    fn apparent_mode_sorts_by_apparent_size() {
        let mut root = Dir::new("root");
        root.push_file("sparse", Stats::file(8192, 0, 0));
        root.push_file("allocated", Stats::file(1024, 4096, 0));
        let mut model = browse(root);

        assert_eq!(model.session.rows()[0].name, "allocated");
        press(&mut model, KeyCode::Char('a'));
        assert_eq!(model.session.rows()[0].name, "sparse");
    }

    #[test]
    fn the_filter_narrows_and_escape_restores() {
        let mut model = model();
        let total = model.session.rows().len();

        press(&mut model, KeyCode::Char('/'));
        for c in "big".chars() {
            press(&mut model, KeyCode::Char(c));
        }
        assert_eq!(model.session.rows().len(), 1);
        assert_eq!(model.session.rows()[0].name, "big.bin");

        press(&mut model, KeyCode::Char('x'));
        assert!(model.session.rows().is_empty());
        press(&mut model, KeyCode::Backspace);
        assert_eq!(model.session.rows().len(), 1);

        press(&mut model, KeyCode::Esc);
        assert_eq!(model.session.rows().len(), total, "Esc clears the filter");
        assert_eq!(model.mode, Mode::Browsing);
    }

    #[test]
    fn ctrl_c_quits_from_every_non_destructive_mode() {
        let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        for opener in ['/', '?', 'd'] {
            let mut model = model();
            press(&mut model, KeyCode::Char(opener));
            assert_ne!(model.mode, Mode::Browsing);
            model.on_key(interrupt);
            assert!(model.quit, "after {opener}");
            assert!(model.session.filter().is_empty());
        }
    }

    #[test]
    fn long_lists_draw_the_page_that_contains_the_cursor() {
        let mut root = Dir::new("/tmp/long");
        for index in 0..100 {
            root.push_file(format!("file{index:03}"), Stats::file(1, 1, 0));
        }
        let mut model = browse(root);
        press(&mut model, KeyCode::Char('n'));
        press(&mut model, KeyCode::Char('n'));
        let screen = render(&model, 100, 12);
        assert!(screen.contains("file000") && screen.contains("file009"));
        assert!(!screen.contains("file010"));
        press(&mut model, KeyCode::End);
        let screen = render(&model, 100, 12);
        assert!(screen.contains("file090") && screen.contains("file099"));
        assert!(!screen.contains("file089"));
    }

    #[test]
    fn narrowing_the_list_keeps_the_cursor_on_it() {
        let mut model = model();
        press(&mut model, KeyCode::End);
        press(&mut model, KeyCode::Char('/'));
        type_text(&mut model, "big");
        assert_eq!(model.cursor, 0);
    }

    #[test]
    fn filtering_is_case_insensitive() {
        let mut model = model();
        press(&mut model, KeyCode::Char('/'));
        for c in "BIG".chars() {
            press(&mut model, KeyCode::Char(c));
        }
        assert_eq!(model.session.rows().len(), 1);
    }

    #[test]
    fn help_opens_and_any_key_closes_it() {
        let mut model = model();
        press(&mut model, KeyCode::Char('?'));
        assert_eq!(model.mode, Mode::Help);
        press(&mut model, KeyCode::Char('x'));
        assert_eq!(model.mode, Mode::Browsing);
    }

    #[test]
    fn the_cursor_never_leaves_the_list() {
        let mut model = model();
        for _ in 0..50 {
            press(&mut model, KeyCode::Down);
        }
        assert_eq!(model.cursor, model.session.rows().len() - 1);

        for _ in 0..50 {
            press(&mut model, KeyCode::Up);
        }
        assert_eq!(model.cursor, 0);
    }

    /// Renders one frame off-screen as plain text.
    fn render(model: &Model, width: u16, height: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| view::draw(frame, model)).unwrap();

        terminal
            .backend()
            .buffer()
            .content()
            .chunks(width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_frame_shows_the_path_totals_and_a_proportional_bar() {
        let screen = render(&model(), 100, 10);

        assert!(
            screen.contains("/tmp/sample"),
            "header path missing:\n{screen}"
        );
        assert!(
            screen.contains("8.0 KiB"),
            "the largest child's size:\n{screen}"
        );
        assert!(
            screen.contains("/docs"),
            "directories are marked:\n{screen}"
        );

        let big = screen.lines().find(|l| l.contains("big.bin")).unwrap();
        let small = screen.lines().find(|l| l.contains("small.txt")).unwrap();
        assert_eq!(
            big.matches('█').count(),
            view::BAR_WIDTH,
            "largest fills it: {big}"
        );
        assert!(
            small.matches('█').count() < view::BAR_WIDTH / 2,
            "1 KiB against 8 KiB should be a short bar: {small}"
        );
        assert!(big.contains("100%") && small.contains("12%"), "{screen}");
    }

    #[test]
    fn rendered_names_escape_terminal_controls() {
        let mut root = Dir::new("/tmp/root\n\u{202e}");
        root.push_file("bad\u{1b}\r\u{7f}", Stats::file(8, 8, 0));
        let model = browse(root);

        let screen = render(&model, 100, 10);
        assert!(screen.contains(r"/tmp/root\n\u{202e}"), "{screen:?}");
        assert!(screen.contains(r"bad\x1b\r\x7f"), "{screen:?}");
        assert!(!screen.contains('\u{1b}'));
    }

    #[test]
    fn the_help_overlay_renders() {
        let mut model = model();
        press(&mut model, KeyCode::Char('?'));
        let screen = render(&model, 100, 16);
        assert!(screen.contains("Keys"), "{screen}");
        assert!(screen.contains("sort by size"), "{screen}");
    }

    #[test]
    fn a_narrow_terminal_still_renders_without_panicking() {
        for (width, height) in [(20, 5), (10, 3), (5, 2), (1, 1)] {
            let mut model = model();
            render(&model, width, height);
            press(&mut model, KeyCode::Char('?'));
            render(&model, width, height);
            press(&mut model, KeyCode::Char('x'));
            render(&model, width, height);
        }
    }

    #[test]
    fn quitting_sets_the_flag() {
        let mut model = model();
        assert!(!model.quit);
        press(&mut model, KeyCode::Char('q'));
        assert!(model.quit);
    }
}
