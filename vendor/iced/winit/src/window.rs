mod first_frame;
#[cfg(windows)]
mod placement;
mod state;

use state::State;

pub use crate::core::window::{Event, Id, RedrawRequest, Settings};

use crate::Proxy;
use crate::conversion;
use crate::core;
use crate::core::alignment;
use crate::core::input_method;
use crate::core::mouse;
use crate::core::renderer;
use crate::core::shell;
use crate::core::text;
use crate::core::theme;
use crate::core::time::Instant;
use crate::core::{Color, InputMethod, Padding, Point, Rectangle, Size, Text, Vector};
use crate::graphics::Compositor;
use crate::program::{self, Program};

use winit::dpi::{LogicalPosition, LogicalSize};
use winit::monitor::MonitorHandle;

use std::collections::BTreeMap;
use std::sync::Arc;

pub struct Manager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub tab_drag: crate::tab_drag::Tracker,
    aliases: BTreeMap<winit::window::WindowId, Id>,
    entries: BTreeMap<Id, Window<P, C>>,
}

impl<P, C> Manager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub fn new() -> Self {
        Self {
            tab_drag: crate::tab_drag::Tracker::default(),
            aliases: BTreeMap::new(),
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(
        &mut self,
        id: Id,
        window: Arc<winit::window::Window>,
        program: &program::Instance<P>,
        compositor: &mut C,
        proxy: Proxy<P::Message>,
        renderer_settings: renderer::Settings,
        exit_on_close_request: bool,
        system_theme: theme::Mode,
    ) -> &mut Window<P, C> {
        let state = State::new(program, id, &window, system_theme);
        let surface_size = state.physical_size();
        let surface_version = state.surface_version();
        let surface =
            compositor.create_surface(window.clone(), surface_size.width, surface_size.height);
        let renderer = compositor.create_renderer(renderer_settings);

        let waker = shell::Waker::new(move || {
            proxy.send_action(iced_runtime::Action::Event {
                window: id,
                event: core::Event::Waken,
            });
        });

        let _ = self.aliases.insert(window.id(), id);

        let _ = self.entries.insert(
            id,
            Window {
                first_frame: first_frame::FirstFrame::new(&window, state.background_color()),
                raw: window,
                waker,
                state,
                exit_on_close_request,
                surface,
                surface_version,
                surface_error_at: None,
                renderer,
                mouse_interaction: mouse::Interaction::None,
                redraw_at: None,
                frame_clock: FrameClock::default(),
                preedit: None,
                ime_state: None,
            },
        );

        self.entries
            .get_mut(&id)
            .expect("Get window that was just inserted")
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_idle(&self) -> bool {
        !self.tab_drag.is_active()
            && self
                .entries
                .values()
                .all(|window| window.raw.is_visible() == Some(false) || window.redraw_at.is_none())
    }

    pub fn redraw_at(&self) -> Option<Instant> {
        let drag_tick = self
            .tab_drag
            .is_active()
            .then(|| Instant::now() + core::window::frame_interval());
        self.entries
            .values()
            .filter(|window| window.raw.is_visible() != Some(false))
            .filter_map(|window| window.redraw_at)
            .chain(drag_tick)
            .min()
    }

    pub fn first(&self) -> Option<&Window<P, C>> {
        self.entries.first_key_value().map(|(_id, window)| window)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Id, &mut Window<P, C>)> {
        self.entries.iter_mut().map(|(k, v)| (*k, v))
    }

    pub fn get(&self, id: Id) -> Option<&Window<P, C>> {
        self.entries.get(&id)
    }

    pub fn get_mut(&mut self, id: Id) -> Option<&mut Window<P, C>> {
        self.entries.get_mut(&id)
    }

    pub fn drag_windows(&self) -> Vec<crate::tab_drag::WindowInfo> {
        self.entries
            .iter()
            .map(|(id, window)| (*id, window.raw.clone(), window.state.scale_factor()))
            .collect()
    }

    pub fn process_tab_drag_event(
        &mut self,
        native: winit::window::WindowId,
        event: &winit::event::WindowEvent,
        events: &mut Vec<(Id, core::Event)>,
    ) {
        if let Some(id) = self.aliases.get(&native).copied() {
            let scale = self
                .entries
                .get(&id)
                .map(|window| window.state.scale_factor())
                .unwrap_or(1.0);
            self.tab_drag.window_event(id, event, scale, events);
            if self.tab_drag.is_active() {
                let windows = self.drag_windows();
                self.tab_drag.poll(&windows, events);
            }
        }
    }

    pub fn get_mut_alias(
        &mut self,
        id: winit::window::WindowId,
    ) -> Option<(Id, &mut Window<P, C>)> {
        let id = self.aliases.get(&id).copied()?;

        Some((id, self.get_mut(id)?))
    }

    pub fn last_monitor(&self) -> Option<MonitorHandle> {
        self.entries.values().last()?.raw.current_monitor()
    }

    pub fn remove(&mut self, id: Id) -> Option<Window<P, C>> {
        let window = self.entries.remove(&id)?;
        let _ = self.aliases.remove(&window.raw.id());

        Some(window)
    }

    pub fn replace_with(&mut self, mut f: impl FnMut(Window<P, C>) -> Window<P, C>) {
        self.entries = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(id, window)| (id, f(window)))
            .collect();
    }

    pub fn replace_with_id(&mut self, mut f: impl FnMut(Id, Window<P, C>) -> Window<P, C>) {
        self.entries = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(id, window)| (id, f(id, window)))
            .collect();
    }
}

impl<P, C> Default for Manager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    fn default() -> Self {
        Self::new()
    }
}

pub struct Window<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub raw: Arc<winit::window::Window>,
    pub first_frame: first_frame::FirstFrame,
    pub waker: shell::Waker,
    pub state: State<P>,
    pub exit_on_close_request: bool,
    pub mouse_interaction: mouse::Interaction,
    pub surface: C::Surface,
    pub surface_version: u64,
    pub surface_error_at: Option<Instant>,
    pub renderer: P::Renderer,
    pub redraw_at: Option<Instant>,
    pub frame_clock: FrameClock,
    preedit: Option<Preedit<P::Renderer>>,
    ime_state: Option<(Rectangle, input_method::Purpose)>,
}

pub struct RenderingState<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub surface: C::Surface,
    pub surface_version: u64,
    pub renderer: P::Renderer,
}

/// Keeps redraw deadlines on a fixed cadence across late timer and display wakeups.
#[derive(Default)]
pub struct FrameClock {
    last_frame: Option<Instant>,
    next_frame: Option<Instant>,
    interval: core::time::Duration,
}

impl FrameClock {
    fn scheduled_frame(&self, interval: core::time::Duration) -> Option<Instant> {
        if self.interval == interval {
            self.next_frame
        } else {
            self.last_frame.map(|last| last + interval)
        }
    }

    fn deadline(&self, now: Instant, interval: core::time::Duration) -> Option<Instant> {
        self.scheduled_frame(interval)
            .filter(|deadline| *deadline > now)
    }

    /// Starts an allowed frame, or returns its unchanged future deadline.
    pub fn start(&mut self, now: Instant, interval: core::time::Duration) -> Option<Instant> {
        if let Some(deadline) = self.deadline(now, interval) {
            Some(deadline)
        } else {
            // Keep small wakeup delays from accumulating. A display whose refresh
            // rate differs from the target may need alternating short/long gaps.
            // After a full missed interval, start fresh instead of drawing a burst.
            self.next_frame = Some(
                self.scheduled_frame(interval)
                    .filter(|deadline| now.saturating_duration_since(*deadline) < interval)
                    .map_or(now + interval, |deadline| deadline + interval),
            );
            self.last_frame = Some(now);
            self.interval = interval;
            None
        }
    }
}

impl<P, C> Window<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub fn replace_rendering_state(
        self,
        rendering_state: RenderingState<P, C>,
    ) -> (Self, RenderingState<P, C>) {
        let Window {
            raw,
            first_frame,
            waker,
            state,
            exit_on_close_request,
            mouse_interaction,
            surface,
            surface_version,
            surface_error_at: _,
            renderer,
            redraw_at,
            frame_clock,
            preedit,
            ime_state,
        } = self;

        let old_rendering_state = RenderingState {
            surface,
            surface_version,
            renderer,
        };

        (
            Window {
                raw,
                first_frame,
                waker,
                state,
                exit_on_close_request,
                mouse_interaction,
                surface: rendering_state.surface,
                surface_version: rendering_state.surface_version,
                surface_error_at: None,
                renderer: rendering_state.renderer,
                redraw_at,
                frame_clock,
                preedit,
                ime_state,
            },
            old_rendering_state,
        )
    }

    pub fn position(&self) -> Option<Point> {
        self.raw
            .outer_position()
            .ok()
            .map(|position| position.to_logical(self.raw.scale_factor()))
            .map(|position| Point {
                x: position.x,
                y: position.y,
            })
    }

    pub fn placement(&self) -> crate::runtime::window::Placement {
        use crate::runtime::window::Placement;

        if self.raw.fullscreen().is_some() {
            return Placement::Fullscreen;
        }
        let minimized = self.raw.is_minimized() == Some(true);
        let scale = f64::from(self.state.scale_factor());
        if minimized || self.raw.is_maximized() {
            #[cfg(windows)]
            if let Some(placement) = placement::normal_bounds(&self.raw, scale, minimized) {
                return placement;
            }
            return if minimized {
                Placement::Minimized
            } else {
                Placement::Maximized(None)
            };
        }

        let size = self.raw.inner_size().to_logical::<f32>(scale);
        Placement::Windowed {
            position: self.position(),
            size: Size::new(size.width, size.height),
        }
    }

    pub fn request_redraw(&mut self, redraw_request: RedrawRequest) {
        match redraw_request {
            RedrawRequest::NextFrame => {
                let now = Instant::now();
                if let Some(deadline) = self
                    .frame_clock
                    .deadline(now, core::window::frame_interval())
                {
                    self.redraw_at = Some(self.redraw_at.map_or(deadline, |at| at.min(deadline)));
                } else {
                    self.raw.request_redraw();
                    self.redraw_at = None;
                }
            }
            RedrawRequest::At(at) => {
                self.redraw_at = Some(self.redraw_at.map_or(at, |pending| pending.min(at)));
            }
            RedrawRequest::Wait => {}
        }
    }

    pub fn request_input_method(&mut self, input_method: InputMethod) {
        match input_method {
            InputMethod::Disabled => {
                self.disable_ime();
            }
            InputMethod::Enabled {
                cursor,
                purpose,
                preedit,
            } => {
                self.enable_ime(cursor, purpose);

                if let Some(preedit) = preedit {
                    if preedit.content.is_empty() {
                        self.preedit = None;
                    } else {
                        let mut overlay = self.preedit.take().unwrap_or_else(Preedit::new);

                        overlay.update(
                            cursor,
                            &preedit,
                            self.state.background_color(),
                            &self.renderer,
                        );

                        self.preedit = Some(overlay);
                    }
                } else {
                    self.preedit = None;
                }
            }
        }
    }

    pub fn update_mouse(&mut self, interaction: mouse::Interaction) {
        if interaction != self.mouse_interaction {
            if let Some(icon) = conversion::mouse_interaction(interaction) {
                self.raw.set_cursor(icon);

                if self.mouse_interaction == mouse::Interaction::Hidden {
                    self.raw.set_cursor_visible(true);
                }
            } else {
                self.raw.set_cursor_visible(false);
            }

            self.mouse_interaction = interaction;
        }
    }

    pub fn draw_preedit(&mut self) {
        if let Some(preedit) = &self.preedit {
            preedit.draw(
                &mut self.renderer,
                self.state.text_color(),
                self.state.background_color(),
                &Rectangle::new(Point::ORIGIN, self.state.viewport().logical_size()),
            );
        }
    }

    fn enable_ime(&mut self, cursor: Rectangle, purpose: input_method::Purpose) {
        if self.ime_state.is_none() {
            self.raw.set_ime_allowed(true);
        }

        if self.ime_state != Some((cursor, purpose)) {
            self.raw.set_ime_cursor_area(
                LogicalPosition::new(cursor.x, cursor.y),
                LogicalSize::new(cursor.width, cursor.height),
            );
            self.raw.set_ime_purpose(conversion::ime_purpose(purpose));

            self.ime_state = Some((cursor, purpose));
        }
    }

    fn disable_ime(&mut self) {
        if self.ime_state.is_some() {
            self.raw.set_ime_allowed(false);
            self.ime_state = None;
        }

        self.preedit = None;
    }
}

struct Preedit<Renderer>
where
    Renderer: text::Renderer,
{
    position: Point,
    content: Renderer::Paragraph,
    spans: Vec<text::Span<'static, (), Renderer::Font>>,
}

impl<Renderer> Preedit<Renderer>
where
    Renderer: text::Renderer,
{
    fn new() -> Self {
        Self {
            position: Point::ORIGIN,
            spans: Vec::new(),
            content: Renderer::Paragraph::default(),
        }
    }

    fn update(
        &mut self,
        cursor: Rectangle,
        preedit: &input_method::Preedit,
        background: Color,
        renderer: &Renderer,
    ) {
        self.position = cursor.position() + Vector::new(0.0, cursor.height);

        let background = Color {
            a: 1.0,
            ..background
        };

        let spans = match &preedit.selection {
            Some(selection) => {
                vec![
                    text::Span::new(&preedit.content[..selection.start]),
                    text::Span::new(if selection.start == selection.end {
                        "\u{200A}"
                    } else {
                        &preedit.content[selection.start..selection.end]
                    })
                    .color(background),
                    text::Span::new(&preedit.content[selection.end..]),
                ]
            }
            _ => vec![text::Span::new(&preedit.content)],
        };

        if spans != self.spans.as_slice() {
            use text::Paragraph as _;

            self.content = Renderer::Paragraph::with_spans(Text {
                content: &spans,
                bounds: Size::INFINITE,
                size: preedit.text_size.unwrap_or_else(|| renderer.default_size()),
                line_height: text::LineHeight::default(),
                font: renderer.default_font(),
                align_x: text::Alignment::Default,
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
                ellipsis: text::Ellipsis::None,
                hint_factor: renderer.scale_factor(),
            });

            self.spans.clear();
            self.spans
                .extend(spans.into_iter().map(text::Span::to_static));
        }
    }

    fn draw(&self, renderer: &mut Renderer, color: Color, background: Color, viewport: &Rectangle) {
        use text::Paragraph as _;

        if self.content.min_width() < 1.0 {
            return;
        }

        let mut bounds = Rectangle::new(
            self.position - Vector::new(0.0, self.content.min_height()),
            self.content.min_bounds(),
        );

        bounds.x = bounds
            .x
            .max(viewport.x)
            .min(viewport.x + viewport.width - bounds.width);

        bounds.y = bounds
            .y
            .max(viewport.y)
            .min(viewport.y + viewport.height - bounds.height);

        renderer.with_layer(bounds, |renderer| {
            let background = Color {
                a: 1.0,
                ..background
            };

            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    ..Default::default()
                },
                background,
            );

            renderer.fill_paragraph(&self.content, bounds.position(), color, bounds);

            const UNDERLINE: f32 = 2.0;

            renderer.fill_quad(
                renderer::Quad {
                    bounds: bounds.shrink(Padding {
                        top: bounds.height - UNDERLINE,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                color,
            );

            for span_bounds in self.content.span_bounds(1) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: span_bounds + (bounds.position() - Point::ORIGIN),
                        ..Default::default()
                    },
                    color,
                );
            }
        });
    }
}

#[cfg(test)]
mod frame_clock_tests {
    use super::FrameClock;
    use crate::core::time::{Duration, Instant};

    #[test]
    fn first_frame_and_frames_after_idle_start_immediately() {
        let mut clock = FrameClock::default();
        let now = Instant::now();
        let interval = Duration::from_nanos(8_333_333);

        assert_eq!(clock.start(now, interval), None);
        assert_eq!(clock.start(now + Duration::from_secs(10), interval), None);
        assert_eq!(
            clock.deadline(now + Duration::from_secs(11), interval),
            None
        );
    }

    #[test]
    fn repeated_early_input_keeps_the_original_deadline() {
        let mut clock = FrameClock::default();
        let now = Instant::now();
        let interval = Duration::from_millis(10);

        assert_eq!(clock.start(now, interval), None);
        for milliseconds in 1..10 {
            assert_eq!(
                clock.start(now + Duration::from_millis(milliseconds), interval),
                Some(now + interval),
            );
        }
        assert_eq!(clock.start(now + interval, interval), None);
    }

    #[test]
    fn changed_frame_interval_applies_to_the_pending_frame() {
        let mut clock = FrameClock::default();
        let now = Instant::now();
        let slow = Duration::from_millis(20);
        let fast = Duration::from_millis(5);

        assert_eq!(clock.start(now, slow), None);
        assert_eq!(clock.start(now + fast, slow), Some(now + slow));
        assert_eq!(clock.start(now + fast, fast), None);
        assert_eq!(clock.start(now + fast * 2, slow), Some(now + fast + slow));
    }

    #[test]
    fn a_120_fps_target_uses_120_of_165_display_opportunities() {
        let mut clock = FrameClock::default();
        let started = Instant::now();
        let interval = Duration::from_nanos(1_000_000_000 / 120);
        let mut frames = 0;
        let mut previous = None;
        let mut has_short_gap = false;
        let mut has_long_gap = false;

        for refresh in 0..165 {
            let now = started + Duration::from_nanos(refresh * 1_000_000_000 / 165);
            if clock.start(now, interval).is_none() {
                if let Some(previous) = previous {
                    let elapsed = now - previous;
                    has_short_gap |= elapsed < interval;
                    has_long_gap |= elapsed > interval;
                }
                previous = Some(now);
                frames += 1;
            }
        }

        assert_eq!(frames, 120);
        assert!(has_short_gap && has_long_gap);
    }

    #[test]
    fn repeated_late_timer_wakeups_do_not_shift_the_cadence() {
        let mut clock = FrameClock::default();
        let started = Instant::now();
        let interval = Duration::from_nanos(1_000_000_000 / 120);
        let lateness = Duration::from_micros(200);

        assert_eq!(clock.start(started, interval), None);
        let mut now = started;
        for frame in 1..120 {
            let expected = started + interval * frame;
            assert_eq!(clock.deadline(now, interval), Some(expected));
            now = expected + lateness;
            assert_eq!(clock.start(now, interval), None);
        }
        assert_eq!(
            clock.deadline(now, interval),
            Some(started + interval * 120)
        );
    }

    #[test]
    fn presentation_time_counts_toward_the_interval() {
        let mut clock = FrameClock::default();
        let now = Instant::now();
        let interval = Duration::from_millis(8);

        assert_eq!(clock.start(now, interval), None);
        // A frame that spent the interval presenting needs no additional wait.
        assert_eq!(clock.start(now + interval, interval), None);
        // A slow frame starts once; it does not allow a catch-up burst.
        assert_eq!(clock.start(now + interval * 4, interval), None);
        assert_eq!(
            clock.start(now + interval * 4, interval),
            Some(now + interval * 5)
        );
    }
}
