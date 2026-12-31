use super::*;
use crate::core::DocumentId;
use iced::advanced::graphics::core::shell::Waker;
use iced::advanced::renderer::{self, Headless};
use iced::advanced::widget::{Id, Operation, Tree};
use iced::advanced::{Layout, Shell, layout, mouse};
use iced::{Event, Rectangle, Renderer, Size, window};

#[derive(Default)]
struct NoticeText(Vec<(String, Rectangle)>);

impl Operation for NoticeText {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
        self.0.push((text.to_owned(), bounds));
    }
}

fn check_notice(renderer: &Renderer, document: &Document, confirming: bool, width: f32) -> f32 {
    let viewport = Rectangle::with_size(Size::new(width, 600.0));
    let mut content = disk_notice_slot(Some(document), confirming);
    let mut tree = Tree::empty();
    tree.diff(content.as_widget_mut());
    let widget = content.as_widget_mut();
    let node = widget.layout(
        &mut tree,
        renderer,
        &layout::Limits::new(Size::ZERO, viewport.size()),
    );
    assert!(node.bounds().is_within(&viewport));
    if document.disk_state == DiskState::Current {
        return node.bounds().height;
    }

    let layout = Layout::new(&node);
    let mut text = NoticeText::default();
    widget.operate(&mut tree, layout, renderer, &mut text);
    for (label, bounds) in &text.0 {
        assert!(
            bounds.width > 0.0 && bounds.height > 0.0,
            "{label} has no size"
        );
        assert!(
            bounds.is_within(&node.bounds()),
            "{label} extends outside the notice"
        );
    }

    let find = |name: &str| text.0.iter().find(|(label, _)| label == name);
    let mut click = |name: &str| {
        let (_, bounds) = find(name).unwrap_or_else(|| panic!("missing {name} action"));
        let mut messages = Vec::new();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            widget.update(
                &mut tree,
                &Event::Mouse(event),
                layout,
                mouse::Cursor::Available(bounds.center()),
                renderer,
                &mut Shell::new(&window::Headless, Waker::noop(), &mut messages),
                &viewport,
            );
        }
        assert_eq!(messages.len(), 1, "clicking {name} should send one command");
        messages.pop().unwrap()
    };

    if confirming {
        assert!(
            text.0
                .iter()
                .any(|(s, _)| s.contains("Discard unsaved changes"))
        );
        assert!(matches!(click("Cancel"), Message::CancelReload(id) if id == document.id));
        assert!(matches!(click("Discard"), Message::DiscardAndReload(id) if id == document.id));
    } else {
        assert!(text.0.iter().any(|(s, _)| s.contains("keep editing")));
        assert!(matches!(click("Save As"), Message::SaveFileAs));
        if document.disk_state == DiskState::Changed {
            assert!(matches!(click("Reload from disk"), Message::ReloadFromDisk));
        } else {
            assert!(find("Reload from disk").is_none());
        }
    }
    node.bounds().height
}

#[test]
fn disk_notice_wraps_and_keeps_its_actions_clickable_in_a_narrow_window() {
    let renderer = futures::executor::block_on(<Renderer as Headless>::new(
        renderer::Settings::default(),
        Some("tiny-skia"),
    ))
    .expect("CPU headless renderer must be available");
    let mut document = Document::from_path(DocumentId::new(7), "notes.txt", "notes");
    assert_eq!(check_notice(&renderer, &document, false, 240.0), 0.0);

    for (state, confirming) in [
        (DiskState::Missing, false),
        (DiskState::Changed, false),
        (DiskState::Changed, true),
        (
            DiskState::Unreadable(std::io::ErrorKind::PermissionDenied),
            false,
        ),
        (DiskState::Unreadable(std::io::ErrorKind::Other), false),
    ] {
        document.disk_state = state;
        let narrow = check_notice(&renderer, &document, confirming, 240.0);
        let wide = check_notice(&renderer, &document, confirming, 800.0);
        assert!(narrow > wide, "the notice must wrap at narrow widths");
        assert!(
            wide <= 32.0,
            "the notice should stay compact when its text fits"
        );
    }
}
