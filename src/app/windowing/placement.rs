//! Keep normal editor bounds while the native window is in another mode.
use crate::app::App;
use crate::core::{EditorWindowId, WindowPlacement};
use crate::message::Message;
use iced::window::Placement;
use iced::{Point, Size, Task, window};

const MIN_SIZE: Size = Size::new(640.0, 400.0);

pub(in crate::app) fn editor_settings() -> window::Settings {
    window::Settings {
        min_size: Some(MIN_SIZE),
        exit_on_close_request: false,
        ..Default::default()
    }
}

fn for_restore(mut placement: WindowPlacement) -> WindowPlacement {
    // Iced scales the requested size, but the native minimum is in display
    // units. Older Windows sessions may contain the tiny minimized rectangle.
    let scale = crate::startup::ui_scale_factor();
    let min = Size::new(MIN_SIZE.width / scale, MIN_SIZE.height / scale);
    if let Some([x, y, width, height]) = placement.bounds {
        placement.bounds = if cfg!(windows) && width < min.width && height < min.height {
            None
        } else {
            Some([x, y, width.max(min.width), height.max(min.height)])
        };
    }
    placement
}

fn updated(previous: WindowPlacement, native: Placement) -> WindowPlacement {
    let bounds = match native {
        Placement::Minimized => return previous,
        Placement::Fullscreen | Placement::Maximized(None) => previous.bounds,
        Placement::Maximized(Some(rect)) => Some([rect.x, rect.y, rect.width, rect.height]),
        Placement::Windowed { position, size } => {
            if size.width <= 0.0 || size.height <= 0.0 {
                return previous;
            }
            let point = position.unwrap_or_else(|| {
                previous
                    .bounds
                    .map_or(Point::ORIGIN, |[x, y, ..]| Point::new(x, y))
            });
            Some([point.x, point.y, size.width, size.height])
        }
    };
    WindowPlacement {
        bounds,
        maximized: matches!(native, Placement::Maximized(_)),
        fullscreen: matches!(native, Placement::Fullscreen),
    }
}

impl App {
    pub(in crate::app) fn refresh_window_state(&self, id: window::Id) -> Task<Message> {
        if !self.owns_window(id) {
            return Task::none();
        }
        window::placement(id).map(move |placement| Message::WindowPlacementCaptured(id, placement))
    }

    /// Return whether the session needs to be saved. Utility windows only
    /// need their maximized state for the caption buttons.
    pub(in crate::app) fn record_window_placement(
        &mut self,
        id: window::Id,
        placement: Placement,
    ) -> bool {
        if let Some(editor) = self.editor_id(id) {
            let previous = self.editor_placement(editor);
            let next = updated(previous, placement);
            self.remember_placement(editor, next);
            return previous != next;
        }
        if let Some((closed, last)) = &mut self.session.last_closed_window
            && *closed == id
        {
            let previous = *last;
            *last = updated(previous, placement);
            return previous != *last;
        }
        if self.owns_window(id) && placement != Placement::Minimized {
            self.maximized_windows
                .insert(id, matches!(placement, Placement::Maximized(_)));
        }
        false
    }

    pub(in crate::app) fn editor_placement(&self, id: EditorWindowId) -> WindowPlacement {
        let Some(editor) = self.editor_windows.get(&id) else {
            return WindowPlacement::default();
        };
        WindowPlacement {
            bounds: editor.bounds,
            maximized: self
                .maximized_windows
                .get(&editor.native)
                .copied()
                .unwrap_or(false),
            fullscreen: editor.fullscreen,
        }
    }

    /// The first editor already exists by the time the session loads.
    pub(in crate::app) fn restore_editor_placement(
        &mut self,
        id: EditorWindowId,
        placement: WindowPlacement,
    ) -> Task<Message> {
        let Some(editor) = self.editor_windows.get(&id) else {
            return Task::none();
        };
        let native = editor.native;
        let placement = for_restore(placement);
        self.remember_placement(id, placement);
        let mut task = Task::none();
        if let Some([x, y, width, height]) = placement.bounds {
            task = window::resize(native, Size::new(width, height))
                .chain(window::move_to(native, Point::new(x, y)))
                .chain(window::ensure_visible(native));
        }
        // Moving a maximized window on Windows restores it to normal size.
        if placement.fullscreen {
            task = task.chain(window::set_mode(native, window::Mode::Fullscreen));
        } else if placement.maximized {
            task = task.chain(window::maximize(native, true));
        }
        task
    }

    pub(in crate::app) fn open_placed_editor(
        &mut self,
        empty: bool,
        placement: WindowPlacement,
    ) -> (EditorWindowId, Task<Message>) {
        let placement = for_restore(placement);
        let mut settings = editor_settings();
        settings.maximized = placement.maximized;
        settings.fullscreen = placement.fullscreen;
        if let Some([x, y, width, height]) = placement.bounds {
            settings.size = Size::new(width, height);
            settings.position = window::Position::Specific(Point::new(x, y));
        }
        let (id, open) = self.create_editor(empty, Some(settings));
        self.remember_placement(id, placement);
        (id, open)
    }

    fn remember_placement(&mut self, id: EditorWindowId, placement: WindowPlacement) {
        let editor = self.editor_windows.get_mut(&id).unwrap();
        editor.bounds = placement.bounds;
        editor.fullscreen = placement.fullscreen;
        self.maximized_windows
            .insert(editor.native, placement.maximized);
    }
}
