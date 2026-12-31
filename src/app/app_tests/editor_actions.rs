use super::test_support::*;

fn app_with_caret_at_end() -> App {
    let (mut app, _) = App::new();
    let end = EditorPosition::new(100, 0);
    set_active_document_text(
        &mut app,
        &"line\n".repeat(100),
        EditorSelection::new(end, end),
    );
    app
}

#[test]
fn empty_edits_and_pending_paste_leave_the_view_above_the_caret() {
    let mut app = app_with_caret_at_end();
    let id = app.workspace.active_document_id();
    let _ = app.update(Message::EditorAction(id, EditorAction::ScrollToRow(20)));
    for action in [
        EditorAction::Delete,
        EditorAction::Undo,
        EditorAction::Redo,
        EditorAction::Paste,
    ] {
        let _ = app.update(Message::EditorAction(id, action.clone()));
        assert_eq!(
            app.workspace.document(id).unwrap().scroll.first_visible_row,
            20,
            "{action:?}"
        );
    }
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::InsertText("!".into()),
    ));
    let document = app.workspace.document(id).unwrap();
    assert_eq!(
        document.scroll.first_visible_row + document.viewport_visible_rows,
        101
    );
}

#[test]
fn last_page_stays_in_view_across_minimize_resize_and_navigation() {
    let mut app = app_with_caret_at_end();
    let id = app.workspace.active_document_id();
    let _ = app.update(viewport_changed(id, 10, 642));
    let document = app.workspace.document_mut(id).unwrap();
    let end = document.main_selection().cursor;
    document.reveal_position(end);
    assert_eq!(document.scroll.first_visible_row, 91);
    document.reveal_line(end.line);
    assert_eq!(document.scroll.first_visible_row, 91);
    let _ = app.update(viewport_changed(id, 1, 1));
    let document = app.workspace.document(id).unwrap();
    assert_eq!(document.viewport_visible_rows, 10);
    assert_eq!(document.scroll.first_visible_row, 91);
    let _ = app.update(viewport_changed(id, 25, 642));
    let first_row = |app: &App| app.workspace.document(id).unwrap().scroll.first_visible_row;
    assert_eq!(first_row(&app), 76);
    for (action, expected) in [
        (EditorAction::ScrollToRow(usize::MAX), 76),
        (EditorAction::ScrollLines(10), 76),
        (EditorAction::ScrollLines(-1), 75),
    ] {
        let _ = app.update(Message::EditorAction(id, action));
        assert_eq!(first_row(&app), expected);
    }
}

#[test]
fn horizontal_scroll_preserves_fractional_pixels_without_changing_document_or_vertical_scroll() {
    let (mut app, _) = App::new();
    app.settings.set_word_wrap(false);
    let id = app.workspace.active_document_id();
    set_active_document_text(
        &mut app,
        &"abcdefghijklmnopqrstuvwxyz\n".repeat(20),
        EditorSelection::new(EditorPosition::new(2, 3), EditorPosition::new(2, 3)),
    );
    app.workspace.document_mut(id).unwrap().set_word_wrap(false);
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::InsertText("!".into()),
    ));
    let _ = app.update(Message::EditorAction(id, EditorAction::InsertNewline));
    let _ = app.update(Message::Undo);
    let (selections, history, text, revision, dirty) = {
        let document = app.workspace.document_mut(id).unwrap();
        assert!(document.can_undo());
        assert!(document.can_redo());
        document.scroll.first_visible_row = 7;
        document.set_selection_set(crate::editor::SelectionSet::from_ranges(
            vec![
                EditorSelection::new(EditorPosition::new(2, 1), EditorPosition::new(2, 4)),
                EditorSelection::new(EditorPosition::new(3, 2), EditorPosition::new(3, 5)),
            ],
            1,
        ));
        (
            document.selection_set().clone(),
            document.history.clone(),
            document.text(),
            document.revision(),
            document.is_dirty,
        )
    };

    for (offset_milli, expected_px) in [(12_375, 12.375), (4_125, 4.125), (0, 0.0)] {
        let _ = app.update(Message::EditorAction(
            id,
            EditorAction::ScrollToHorizontal { offset_milli },
        ));
        let document = app.workspace.document(id).unwrap();
        assert_eq!(document.scroll.horizontal_px, expected_px);
        assert_eq!(document.scroll.first_visible_row, 7);
        assert_eq!(document.selection_set(), &selections);
        assert_eq!(document.history, history);
        assert_eq!(document.text(), text);
        assert_eq!(document.revision(), revision);
        assert_eq!(document.is_dirty, dirty);
    }
}

#[test]
fn horizontal_scroll_keeps_wrapped_documents_at_zero() {
    let (mut app, _) = App::new();
    app.settings.set_word_wrap(true);
    let id = app.workspace.active_document_id();
    app.workspace.document_mut(id).unwrap().set_word_wrap(true);
    assert!(app.workspace.document(id).unwrap().word_wrap());

    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::ScrollToHorizontal {
            offset_milli: 12_375,
        },
    ));

    assert_eq!(
        app.workspace.document(id).unwrap().scroll.horizontal_px,
        0.0
    );
}

#[test]
fn drag_move_updates_search_and_undo_through_app_messages() {
    let (mut app, _) = App::new();
    let id = app.workspace.active_document_id();
    set_active_document_text(
        &mut app,
        "one two three",
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 3)),
    );
    let _ = app.update(Message::FindQueryChanged("one".into()));
    let source = app
        .workspace
        .active_document()
        .unwrap()
        .selection_set()
        .clone();
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::MoveSelection {
            source: source.clone(),
            target: EditorPosition::new(0, 13),
        },
    ));
    assert_eq!(
        app.workspace.active_document().unwrap().buffer.text(),
        " two threeone"
    );
    assert_eq!(app.find.matches, vec![crate::core::TextMatch::new(10, 13)]);
    let _ = app.update(Message::Undo);
    let document = app.workspace.active_document().unwrap();
    assert_eq!(document.buffer.text(), "one two three");
    assert_eq!(document.selection_set(), &source);
    assert!(!document.is_dirty);
}

#[test]
fn navigation_keeps_caret_visible_without_scrolling_visible_moves() {
    let (mut app, _) = App::new();
    let id = app.workspace.active_document_id();
    let text = (0..100).map(|_| "line").collect::<Vec<_>>().join("\n");
    set_active_document_text(
        &mut app,
        &text,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 0)),
    );
    let _ = app.update(viewport_changed(id, 10, 640));
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::MoveCaret(crate::editor::CaretMotion::Down),
    ));
    assert_eq!(
        app.workspace
            .active_document()
            .unwrap()
            .scroll
            .first_visible_row,
        0
    );
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::MoveCaret(crate::editor::CaretMotion::DocumentEnd),
    ));
    let document = app.workspace.active_document().unwrap();
    assert_eq!(document.main_selection().cursor, EditorPosition::new(99, 4));
    assert!(document.scroll.first_visible_row <= 99 && document.scroll.first_visible_row + 10 > 99);
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::MoveCaret(crate::editor::CaretMotion::DocumentStart),
    ));
    assert_eq!(
        app.workspace
            .active_document()
            .unwrap()
            .scroll
            .first_visible_row,
        0
    );
}

#[test]
fn vertical_navigation_preserves_visual_columns_across_utf8_and_tabs() {
    let (mut app, _) = App::new();
    let id = app.workspace.active_document_id();
    set_active_document_text(
        &mut app,
        "éé\nabcd\n\tend\nabcdef",
        EditorSelection::new(EditorPosition::new(0, 4), EditorPosition::new(0, 4)),
    );
    for expected in [
        EditorPosition::new(1, 2),
        EditorPosition::new(2, 0),
        EditorPosition::new(3, 2),
    ] {
        let _ = app.update(Message::EditorAction(
            id,
            EditorAction::MoveCaret(crate::editor::CaretMotion::Down),
        ));
        assert_eq!(
            app.workspace
                .active_document()
                .unwrap()
                .main_selection()
                .cursor,
            expected
        );
    }
}

#[test]
fn indent_shortcut_and_editor_action_preserve_multiline_selection() {
    for shortcut in [false, true] {
        let (mut app, _) = App::new();
        let id = app.workspace.active_document_id();
        app.settings.indentation = IndentationMode::Spaces(2);
        set_active_document_text(
            &mut app,
            "one\ntwo",
            EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(1, 3)),
        );
        if shortcut {
            let _ = app.update_shortcut(crate::core::ShortcutCommand::Indent);
        } else {
            let _ = app.update(Message::EditorAction(id, EditorAction::Indent));
        }
        assert_eq!(
            app.workspace.active_document().unwrap().text(),
            "  one\n  two"
        );
        let _ = app.update(Message::Undo);
        assert_eq!(app.workspace.active_document().unwrap().text(), "one\ntwo");
    }
}

#[test]
fn indentation_follows_each_document_across_settings_changes_and_edits() {
    let (mut app, _) = App::new();
    let spaces = app
        .workspace
        .insert_loaded_file("one.lua", "if a then\n  if b then\n    run()\n  end\nend");
    let tabs = app
        .workspace
        .insert_loaded_file("two.go", "func f() {\n\ta()\n\tb()\n}");
    let default = IndentationMode::Spaces(8);
    let _ = app.update(Message::DraftIndentationSelected(default));
    let _ = app.update(Message::ApplySettings);
    let _ = app.update(Message::ToggleVisibleSpaces);

    for (id, expected, width) in [(spaces, "  ", 2), (tabs, "\t", 4)] {
        let document = app.workspace.document_mut(id).unwrap();
        let original = document.text();
        let start = EditorPosition::new(2, 0);
        document.set_main_selection(EditorSelection::new(start, start));
        let _ = app.update(Message::EditorAction(id, EditorAction::Indent));
        let document = app.workspace.document(id).unwrap();
        assert_eq!(document.tab_width(), width);
        assert_eq!(
            document.buffer.line(2).unwrap(),
            format!("{expected}{}", original.lines().nth(2).unwrap())
        );
        let _ = app.update(Message::EditorAction(id, EditorAction::Unindent));
        assert_eq!(app.workspace.document(id).unwrap().text(), original);
    }
    assert_eq!(app.settings.indentation, default);
    let _ = app.update(Message::NewFile);
    let id = app.workspace.active_document_id();
    let _ = app.update(Message::EditorAction(id, EditorAction::Indent));
    assert_eq!(app.workspace.document(id).unwrap().text(), "        ");
}

#[test]
fn pasted_indentation_in_a_new_tab_follows_undo_and_redo() {
    let (mut app, _) = App::new();
    let _ = app.update(clipboard_read(&app, "a\n  b\n    c"));
    let width = |app: &App| app.workspace.active_document().unwrap().tab_width();
    assert_eq!(width(&app), 2);
    let _ = app.update(Message::Undo);
    assert_eq!(width(&app), 4);
    let _ = app.update(Message::Redo);
    assert_eq!(width(&app), 2);
}

#[test]
fn editor_tab_action_inserts_configured_indentation() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    app.settings.indentation = crate::core::IndentationMode::Spaces(2);
    let _ = app.update(Message::EditorAction(document_id, EditorAction::Indent));

    assert_eq!(
        app.workspace.active_document().expect("active").text(),
        "  "
    );
    assert!(app.workspace.active_document().expect("active").is_dirty);
}

#[test]
fn editor_unindent_caret_removes_configured_width_leading_spaces_from_current_line() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    app.settings.indentation = IndentationMode::Spaces(2);
    set_active_document_text(
        &mut app,
        "  alpha\n    beta",
        EditorSelection::new(EditorPosition::new(1, 4), EditorPosition::new(1, 4)),
    );

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Unindent));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "  alpha\n  beta");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(1, 2), EditorPosition::new(1, 2))
    );
    assert!(document.is_dirty);
}

#[test]
fn editor_unindent_selection_excludes_final_line_when_selection_ends_at_column_zero() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    app.settings.indentation = IndentationMode::Spaces(2);
    set_active_document_text(
        &mut app,
        "  one\n  two\n  three",
        EditorSelection::new(EditorPosition::new(0, 2), EditorPosition::new(2, 0)),
    );

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Unindent));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "one\ntwo\n  three");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(2, 0))
    );
}

#[test]
fn editor_unindent_full_selection_includes_final_touched_line() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    app.settings.indentation = IndentationMode::Spaces(2);
    set_active_document_text(
        &mut app,
        "  one\n  two\n  three",
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(2, 7)),
    );

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Unindent));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "one\ntwo\nthree");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(2, 5))
    );
}

#[test]
fn editor_unindent_removes_leading_tab() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    app.settings.indentation = IndentationMode::Spaces(4);
    set_active_document_text(
        &mut app,
        "\talpha",
        EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1)),
    );

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Unindent));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "alpha");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 0))
    );
}

#[test]
fn editor_unindent_reversed_selection_preserves_anchor_and_cursor_direction() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    app.settings.indentation = IndentationMode::Spaces(4);
    set_active_document_text(
        &mut app,
        "    one\n    two",
        EditorSelection::new(EditorPosition::new(1, 7), EditorPosition::new(0, 4)),
    );

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Unindent));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "one\ntwo");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(1, 3), EditorPosition::new(0, 0))
    );
}

#[test]
fn editor_unindent_is_one_undoable_edit_restoring_text_and_selection() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();
    let original_text = "  one\n  two\nplain";
    let original_selection =
        EditorSelection::new(EditorPosition::new(0, 2), EditorPosition::new(1, 5));

    app.settings.indentation = IndentationMode::Spaces(2);
    set_active_document_text(&mut app, original_text, original_selection);

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Unindent));

    assert_eq!(
        app.workspace.active_document().expect("active").text(),
        "one\ntwo\nplain"
    );

    let _ = app.update(Message::Undo);

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), original_text);
    assert_eq!(document.selection, original_selection);
    assert!(!document.is_dirty);
    assert!(!document.can_undo());
}

#[test]
fn applying_indentation_settings_updates_document_decoration_width() {
    let (mut app, _) = App::new();

    let _ = app.update(Message::DraftIndentationSelected(
        crate::core::IndentationMode::Spaces(2),
    ));
    let _ = app.update(Message::ApplySettings);

    assert_eq!(
        app.workspace
            .active_document()
            .expect("active")
            .decorations
            .settings
            .indent_width,
        2
    );
}

#[test]
fn backspace_deletes_previous_utf8_character() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("a\u{597d}b");
        document.selection =
            EditorSelection::new(EditorPosition::new(0, 4), EditorPosition::new(0, 4));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Backspace));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "ab");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1))
    );
}

#[test]
fn delete_removes_next_utf8_character() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("a\u{597d}b");
        document.selection =
            EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Delete));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "ab");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1))
    );
}

#[test]
fn backspace_deletes_previous_grapheme_cluster() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();
    let text = "a\u{0065}\u{0301}b";
    let cursor = "a\u{0065}\u{0301}".len();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text(text);
        document.selection = EditorSelection::new(
            EditorPosition::new(0, cursor),
            EditorPosition::new(0, cursor),
        );
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Backspace));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "ab");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1))
    );
}

#[test]
fn delete_removes_next_grapheme_cluster() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("a\u{0065}\u{0301}b");
        document.selection =
            EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Delete));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "ab");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 1), EditorPosition::new(0, 1))
    );
}

#[test]
fn new_file_applies_current_decoration_settings_immediately() {
    let (mut app, _) = App::new();

    app.settings.decorations.show_line_numbers = false;
    let _ = app.update(Message::NewFile);

    let document = app.workspace.active_document().expect("active document");
    assert!(
        document
            .decorations
            .line_decorations
            .iter()
            .all(|line| line.line_number.is_none())
    );
}

#[test]
fn copy_action_does_not_mutate_active_document() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("copy me");
        document.selection =
            EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 4));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Copy));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "copy me");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 4))
    );
    assert!(!document.is_dirty);
}

#[test]
fn edit_menu_clipboard_messages_route_to_active_editor() {
    let (mut app, _) = App::new();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = EditorBuffer::from_text("cut me");
        document.selection =
            EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 3));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::MenuToggled(Menu::Edit));
    let _ = app.update(Message::MenuPathHovered(crate::message::MenuPath {
        depth: 0,
        segments: vec![String::from("clipboard")],
    }));
    let _ = app.update(Message::Cut);

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), " me");
    assert!(document.is_dirty);
    assert_eq!(app.menu.active(), None);
    assert!(app.menu.path().is_empty());

    let _ = app.update(Message::Undo);
    let _ = app.update(Message::Copy);

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "cut me");
    assert!(!document.is_dirty);

    let task = app.update(Message::Paste);
    assert_eq!(
        task.units(),
        2,
        "read the clipboard and restore editor focus"
    );
}

#[test]
fn edit_delete_menu_message_deletes_selection() {
    let (mut app, _) = App::new();

    set_active_document_text(
        &mut app,
        "delete me",
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 7)),
    );

    let _ = app.update(Message::Delete);

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "me");
    assert!(document.is_dirty);
}

#[test]
fn cut_action_deletes_selection_as_one_undoable_edit() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("cut me");
        document.selection =
            EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 3));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(document_id, EditorAction::Cut));

    assert_eq!(
        app.workspace.active_document().expect("active").text(),
        " me"
    );
    assert!(app.workspace.active_document().expect("active").is_dirty);

    let _ = app.update(Message::Undo);

    assert_eq!(
        app.workspace.active_document().expect("active").text(),
        "cut me"
    );
    assert_eq!(
        app.workspace.active_document().expect("active").selection,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 3))
    );
    assert!(!app.workspace.active_document().expect("active").is_dirty);
}

fn clipboard_read(app: &App, text: &str) -> Message {
    let request = app
        .paste_request(app.workspace.active_document_id())
        .unwrap();
    Message::ClipboardRead(request, Ok(Arc::new(text.to_owned())))
}

const PYTHON: &str = "#!/usr/bin/env python3
import sys

def main():
    print(sys.argv[1:])

if __name__ == '__main__':
    main()
";

#[test]
fn first_paste_detects_the_language_in_the_original_tab() {
    let (mut app, _) = App::new();
    let _ = app.update(Message::NewFile);
    let id = app.workspace.active_document_id();
    let task = app.update(clipboard_read(&app, PYTHON));
    assert_eq!(app.workspace.document(id).unwrap().text(), PYTHON);

    let _ = app.update(Message::NewFile);
    run_task(&mut app, task);
    assert_eq!(app.workspace.active_document().unwrap().syntax_token, "txt");
    let document = app.workspace.document_mut(id).unwrap();
    assert_eq!(document.syntax_token, "py");
    assert!(document.syntax_is_automatic());
    assert!(document.undo());
    assert_eq!(document.text(), "");
    assert!(!document.is_dirty);
}

#[test]
fn disabling_paste_detection_ignores_pending_results_and_skips_new_checks() {
    let (mut app, _) = App::new();
    let pending = app.update(clipboard_read(&app, PYTHON));
    let _ = app.update(Message::DraftDetectLanguageOnPasteToggled(false));
    let _ = app.update(Message::ApplySettings);
    run_task(&mut app, pending);
    assert_eq!(app.workspace.active_document().unwrap().syntax_token, "txt");

    let _ = app.update(Message::NewFile);
    let request = app
        .paste_request(app.workspace.active_document_id())
        .unwrap();
    let task = app.update_clipboard_read(request, Ok(Arc::new(PYTHON.to_owned())));
    assert_eq!(task.units(), 0, "disabled detection should start no worker");
    let document = app.workspace.active_document().unwrap();
    assert_eq!(document.text(), PYTHON);
    assert_eq!(document.syntax_token, "txt");
}

#[test]
fn detecting_the_first_paste_does_not_cancel_a_pending_second_paste() {
    let (mut app, _) = App::new();
    let json = r#"{"files": ["one.txt", "two.txt"], "active": 0, "settings": {"wrap": true}}"#;
    let task = app.update(clipboard_read(&app, json));
    let second = clipboard_read(&app, "\n");
    run_task(&mut app, task);
    let _ = app.update(second);
    let document = app.workspace.active_document().unwrap();
    assert_eq!(document.syntax_token, "json");
    assert_eq!(document.text(), format!("{json}\n"));
}

#[test]
fn paste_detection_respects_edits_and_language_choices_while_running() {
    let (mut app, _) = App::new();
    let task = app.update(clipboard_read(&app, PYTHON));
    let _ = app.update(Message::Undo);
    run_task(&mut app, task);
    assert_eq!(app.workspace.active_document().unwrap().syntax_token, "txt");

    let _ = app.update(Message::NewFile);
    let task = app.update(clipboard_read(&app, PYTHON));
    let _ = app.update(Message::LanguageSelected("rs".into()));
    run_task(&mut app, task);
    assert_eq!(app.workspace.active_document().unwrap().syntax_token, "rs");
}

#[test]
fn paste_skips_existing_files_previously_edited_tabs_and_explicit_plain_text() {
    let (mut app, _) = App::new();
    let id = app.workspace.active_document_id();
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::InsertText("a".into()),
    ));
    let _ = app.update(Message::Undo);
    let edited = app.update(clipboard_read(&app, PYTHON));

    let file = app.workspace.insert_loaded_file("empty.txt", "");
    let saved = app.update(clipboard_read(&app, PYTHON));
    let _ = app.update(Message::NewFile);
    let _ = app.update(Message::LanguageSelected("txt".into()));
    let plain = app.update(clipboard_read(&app, PYTHON));
    run_task(&mut app, iced::Task::batch([edited, saved, plain]));
    for id in [id, file, app.workspace.active_document_id()] {
        let document = app.workspace.document(id).unwrap();
        assert_eq!(document.text(), PYTHON);
        assert_eq!(document.syntax_token, "txt");
    }
}

#[test]
fn clipboard_read_replaces_selection_and_refreshes_find_matches() {
    let (mut app, _) = App::new();

    app.find.set_query("paste");
    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("replace");
        document.set_main_selection(EditorSelection::new(
            EditorPosition::new(0, 0),
            EditorPosition::new(0, 7),
        ));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(clipboard_read(&app, "paste"));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "paste");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 5), EditorPosition::new(0, 5))
    );
    assert!(document.is_dirty);
    assert_eq!(app.find.matches.len(), 1);
}

#[test]
fn clipboard_read_replaces_original_paste_selection_after_caret_moves() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("abc def");
        document.set_main_selection(EditorSelection::new(
            EditorPosition::new(0, 4),
            EditorPosition::new(0, 7),
        ));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let paste = clipboard_read(&app, "XYZ");
    let _ = app.update(Message::EditorAction(
        document_id,
        EditorAction::PlaceCaret(EditorPosition::new(0, 0)),
    ));
    let _ = app.update(paste);

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "abc XYZ");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 7), EditorPosition::new(0, 7))
    );
}

#[test]
fn clipboard_read_is_ignored_after_document_changes() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer = crate::editor::EditorBuffer::from_text("abc def");
        document.set_main_selection(EditorSelection::new(
            EditorPosition::new(0, 4),
            EditorPosition::new(0, 7),
        ));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let paste = clipboard_read(&app, "XYZ");
    let _ = app.update(Message::EditorAction(
        document_id,
        EditorAction::InsertText("!".to_owned()),
    ));
    let _ = app.update(paste);

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(document.text(), "abc !");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 5), EditorPosition::new(0, 5))
    );
}

#[test]
fn collapsing_fold_moves_hidden_selection_to_fold_header() {
    let (mut app, _) = App::new();
    let document_id = app.workspace.active_document_id();

    {
        let document = app
            .workspace
            .active_document_mut()
            .expect("active document");
        document.buffer =
            crate::editor::EditorBuffer::from_text("fn main() {\n    let value = 1;\n}\n");
        document.selection =
            EditorSelection::new(EditorPosition::new(1, 8), EditorPosition::new(1, 8));
        document.refresh_after_text_change();
        document.mark_clean();
    }

    let _ = app.update(Message::EditorAction(
        document_id,
        EditorAction::ToggleFold(crate::editor::FoldRange::new(0, 2)),
    ));

    let document = app.workspace.active_document().expect("active document");
    assert_eq!(
        document.selection,
        EditorSelection::new(EditorPosition::new(0, 0), EditorPosition::new(0, 0))
    );
    assert_eq!(document.viewport.document_line_to_visible_row(1), None);
}
