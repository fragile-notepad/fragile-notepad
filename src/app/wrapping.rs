//! Run one wrap job at a time across visible editors. Each job uses the
//! latest window size and scroll position when the previous one finishes.

use crate::core::document::{WrapResult, WrapWork};
use crate::core::{Document, DocumentId, Workspace};
use crate::message::Message;
use iced::Task;
use std::sync::Arc;

#[derive(Debug, Default)]
pub(super) struct Wrapping {
    pending: Option<PendingWrap>,
}

#[derive(Debug)]
struct PendingWrap {
    revision: u64,
    layout: Arc<()>,
}

impl Wrapping {
    pub(super) fn schedule(&mut self, document: &Document) -> Option<Task<Message>> {
        let request = self.request(document)?;
        let document_id = document.id;
        Some(Task::perform(
            async move {
                tokio::task::spawn_blocking(move || request.run())
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| Message::WrapFinished(document_id, result),
        ))
    }

    fn request(&mut self, document: &Document) -> Option<WrapWork> {
        if self.pending.is_some() {
            return None;
        }
        let request = document.wrap_work()?;
        self.pending = Some(PendingWrap {
            revision: document.revision(),
            layout: Arc::clone(&document.wrap_layout),
        });
        Some(request)
    }

    pub(super) fn complete(
        &mut self,
        workspace: &mut Workspace,
        document_id: DocumentId,
        result: Result<WrapResult, String>,
    ) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Some(document) = workspace.document_mut(document_id) else {
            return;
        };
        if document.revision() != pending.revision
            || !Arc::ptr_eq(&document.wrap_layout, &pending.layout)
        {
            return;
        }
        match result {
            Ok(result) => document.apply_wrap_result(result),
            Err(error) => {
                eprintln!("Could not update wrapped rows: {error}");
                document.wrap_worker_failed();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditorBuffer, EditorPosition, EditorRange};

    fn wrap(document: &mut Document, text: &str) {
        document.defer_analysis = true;
        document.buffer = EditorBuffer::from_text(text);
        document.refresh_after_text_change();
        document.update_viewport_geometry_with_typography(6, 162.0, 12.0, 16.0, None);
        document.set_word_wrap(true);
    }

    #[test]
    fn measures_visible_lines_and_keeps_the_source_position_when_scrolled_away() {
        let _guard = crate::font_system_test_guard();
        let mut workspace = Workspace::new();
        let mut wrapping = Wrapping::default();
        let line = "漢字天地山川日月海雨風雲".repeat(2);
        let mut reference = Document::from_path(DocumentId::new(102), "short.txt", "");
        wrap(&mut reference, &line);
        let document = workspace.active_document_mut().unwrap();
        let id = document.id;
        wrap(document, &format!("{line}\n{}\n{line}", "x".repeat(70_000)));
        let request = wrapping.request(document).unwrap();
        assert!(wrapping.request(document).is_none());
        let result = request.run();
        let old_start = document.viewport.document_line_to_visible_row(1).unwrap();
        document.scroll.first_visible_row = old_start + 10;
        let anchor = document.session_top_position();
        wrapping.complete(&mut workspace, id, Ok(result));

        let document = workspace.active_document_mut().unwrap();
        let start = document.viewport.document_line_to_visible_row(1).unwrap();
        assert_ne!(start, old_start);
        assert_eq!(start, reference.viewport.visible_row_count());
        for row in 0..start {
            assert_eq!(
                document.viewport.row_segment(row, &document.buffer),
                reference.viewport.row_segment(row, &reference.buffer)
            );
        }
        assert_eq!(document.session_top_position(), anchor);
        assert!(wrapping.request(document).is_none());
        document.reveal_line(2);
        assert!(wrapping.request(document).is_some());
    }

    #[test]
    fn measuring_inside_a_long_line_keeps_tab_stops_and_upstream_carets() {
        let _guard = crate::font_system_test_guard();
        let mut workspace = Workspace::new();
        let document = workspace.active_document_mut().unwrap();
        let first = format!("{}\t漢字\t日月星辰天地山川", "a".repeat(33_000));
        wrap(document, &format!("{first}\n{}", "b".repeat(40)));
        let next = document.viewport.document_line_to_visible_row(1).unwrap();
        document.scroll.first_visible_row = next - 2;
        let request = document.wrap_work().unwrap();
        let boundary = document
            .viewport
            .row_segment(next, &document.buffer)
            .unwrap()
            .end_column;
        let caret = EditorPosition::new(1, boundary);
        document.set_main_selection(crate::editor::EditorSelection::new(caret, caret));
        document.set_caret_row_affinity(caret, next);
        document.apply_wrap_result(request.run());

        let next = document.viewport.document_line_to_visible_row(1).unwrap();
        assert_eq!(document.caret_visible_row(), Some(next));
        assert_eq!(
            document.viewport.position_to_visible_row(caret),
            Some(next + 1)
        );
        let mut end = first.len();
        for row in (0..next).rev() {
            let segment = document
                .viewport
                .row_segment(row, &document.buffer)
                .unwrap();
            assert_eq!(segment.is_last, row + 1 == next);
            assert_eq!(segment.end_column, end);
            assert_eq!(
                segment.end_visual_column,
                crate::editor::layout::visual_column_for(&first, end, 4)
            );
            end = segment.start_column;
            if end < 32_768 {
                break;
            }
        }
        assert!(end < 32_768);
    }

    #[test]
    fn resize_keeps_the_previous_rows_until_the_latest_width_is_ready() {
        let mut workspace = Workspace::new();
        let mut wrapping = Wrapping::default();
        let document = workspace.active_document_mut().unwrap();
        let id = document.id;
        wrap(document, &"x".repeat(40_000));
        let old_width = document.viewport.wrap_columns();
        document.request_viewport_geometry(6, 802.0, 8.0, 16.0, None);
        let request = wrapping.request(document).unwrap();
        document.request_viewport_geometry(6, 642.0, 8.0, 16.0, None);
        wrapping.complete(&mut workspace, id, Ok(request.run()));
        let document = workspace.active_document_mut().unwrap();
        assert_eq!(document.viewport.wrap_columns(), old_width);
        let request = wrapping.request(document).unwrap();
        document.scroll.first_visible_row = 500;
        let anchor = document.session_top_position().unwrap();
        wrapping.complete(&mut workspace, id, Ok(request.run()));
        let document = workspace.active_document().unwrap();
        assert_eq!(document.viewport.wrap_columns(), Some(80));
        assert_eq!(document.scroll.first_visible_row, anchor.column / 80);
        assert!(wrapping.request(document).is_none());
    }

    #[test]
    fn resize_and_edit_discard_old_wrap_results() {
        let _guard = crate::font_system_test_guard();
        let mut workspace = Workspace::new();
        let mut wrapping = Wrapping::default();
        let document = workspace.active_document_mut().unwrap();
        let id = document.id;
        wrap(
            document,
            &format!("漢字天地山川日月海雨風雲\n{}", "x".repeat(40_000)),
        );
        for resize in [true, false] {
            let document = workspace.active_document_mut().unwrap();
            let request = wrapping.request(document).unwrap();
            let result = request.run();
            if resize {
                document.update_viewport_geometry_with_typography(6, 90.0, 12.0, 16.0, None);
            } else {
                document.buffer.replace_range(
                    EditorRange::new(
                        EditorPosition::new(0, 0),
                        EditorPosition::new(0, usize::MAX),
                    ),
                    "edited",
                );
                document.refresh_text_lines(0, 0);
            }
            let current = document.viewport.clone();
            wrapping.complete(&mut workspace, id, Ok(result));
            assert_eq!(workspace.active_document().unwrap().viewport, current);
        }
    }
}
