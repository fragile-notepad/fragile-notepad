use super::*;
use crate::app::tests::test_support::viewport_changed;
use crate::core::DirtyCloseDecision;
use crate::core::{DecodedText, EditorSettings, TextEncoding};
use crate::editor::EditorAction;
use crate::services::types::{FileLoadChunk, FileLoadFinished};
use std::sync::Arc;

fn ready(saved: Session) -> App {
    let (mut app, _) = App::new_with_options(StartupOptions::default());
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    let _ = app.update(Message::SessionLoaded(Ok(Some(saved))));
    let _ = app.update(Message::StartupReady);
    app
}

#[test]
fn missing_session_schedules_the_first_save_after_startup() {
    let (mut app, _) = App::new_with_options(StartupOptions::default());
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    let _ = app.update(Message::StartupReady);
    // Exclude saves triggered by platform-specific new-file defaults.
    app.session.dirty = false;
    let _ = app.update(Message::SessionRecoveryLoaded(
        crate::services::session_store::LoadedSession {
            session: None,
            warning: None,
        },
    ));
    assert!(app.session.flush_scheduled());
    app.snapshot_session().validate().unwrap();
}

#[test]
fn previous_recovery_notice_is_visible_and_allows_new_snapshots() {
    let (mut app, _) = App::new_with_options(StartupOptions::default());
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    let _ = app.update(Message::SessionRecoveryLoaded(
        crate::services::session_store::LoadedSession {
            session: Some(Session {
                documents: vec![SessionDocument {
                    text: Some("previous recovery".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            warning: Some("Recovered previous snapshot; recent edits may be missing".into()),
        },
    ));
    let _ = app.update(Message::StartupReady);
    assert_eq!(
        app.workspace.active_document().unwrap().text(),
        "previous recovery"
    );
    assert!(
        app.file_status
            .as_deref()
            .unwrap()
            .contains("recent edits may be missing")
    );
    assert!(!app.session.read_failed());
    assert!(app.capture_session().materialize().validate().is_ok());
}

#[test]
fn decoding_errors_survive_dirty_recovery_and_block_overwrite() {
    let session = Session {
        documents: vec![SessionDocument {
            path: Some("malformed.txt".into()),
            text: Some("replacement \u{fffd} and edits".into()),
            is_dirty: true,
            had_decoding_errors: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let serialized = serde_json::to_vec(&session).unwrap();
    let mut app = ready(serde_json::from_slice(&serialized).unwrap());
    assert!(
        app.workspace
            .active_document()
            .unwrap()
            .had_decoding_errors()
    );
    assert!(app.snapshot_session().documents[0].had_decoding_errors);
    let _ = app.update(Message::SaveFile);
    assert!(
        app.file_status
            .as_deref()
            .is_some_and(|status| status.contains("Save As"))
    );
}

#[test]
fn decoding_errors_from_clean_disk_reload_override_legacy_recovery_metadata() {
    use crate::app::tests::test_support::{TestFile, run_task};
    let file = TestFile::new(b"\xef\xbb\xbfmalformed \xff");
    let saved = Session {
        documents: vec![SessionDocument {
            path: Some(file.0.clone()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (mut app, _) = App::new_with_options(StartupOptions::default());
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    let _ = app.update(Message::SessionLoaded(Ok(Some(saved))));
    let task = app.update(Message::StartupReady);
    run_task(&mut app, task);
    let document = app.workspace.active_document().unwrap();
    assert!(!document.is_dirty);
    assert!(document.had_decoding_errors());
    let snapshot = app.snapshot_session();
    assert!(snapshot.documents[0].had_decoding_errors);
    assert_eq!(
        snapshot.documents[0].text.as_deref(),
        Some("malformed \u{fffd}")
    );

    let encoded = serde_json::to_vec(&snapshot).unwrap();
    let saved = serde_json::from_slice(&encoded).unwrap();
    let (mut restored, _) = App::new_with_options(StartupOptions::default());
    let _ = restored.update(Message::SettingsLoaded(Ok(None)));
    let _ = restored.update(Message::SessionLoaded(Ok(Some(saved))));
    let task = restored.update(Message::StartupReady);
    run_task(&mut restored, task);
    assert!(
        restored
            .workspace
            .active_document()
            .unwrap()
            .had_decoding_errors()
    );
    assert_eq!(
        std::fs::read(&file.0).unwrap(),
        b"\xef\xbb\xbfmalformed \xff"
    );
}

#[test]
fn clean_legacy_session_documents_restore_using_the_saved_input_encoding() {
    use crate::app::tests::test_support::{TestFile, run_task};
    let original = crate::core::encode_text("あ", TextEncoding::ShiftJis).unwrap();
    let file = TestFile::new(&original);
    let (mut app, _) = App::new_with_options(StartupOptions::default());
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    let _ = app.update(Message::SessionLoaded(Ok(Some(Session {
        documents: vec![SessionDocument {
            path: Some(file.0.clone()),
            encoding: TextEncoding::ShiftJis,
            ..Default::default()
        }],
        ..Default::default()
    }))));
    let task = app.update(Message::StartupReady);
    run_task(&mut app, task);
    let document = app.workspace.active_document().unwrap();
    assert_eq!(document.text(), "あ");
    assert_eq!(document.encoding, TextEncoding::ShiftJis);
    assert!(!document.is_dirty);
    assert_eq!(document.bytes_for_save().unwrap(), original);
}

#[test]
fn recovered_edits_retain_the_original_disk_revision() {
    let revision = crate::core::FileRevision::from_bytes(b"original disk bytes");
    let saved = SessionDocument {
        path: Some("recovered.txt".into()),
        disk_revision: Some(revision),
        text: Some("unsaved editor changes".into()),
        is_dirty: true,
        ..Default::default()
    };
    let serialized = serde_json::to_vec(&Session {
        documents: vec![saved],
        ..Default::default()
    })
    .unwrap();
    let app = ready(serde_json::from_slice(&serialized).unwrap());
    let document = app.workspace.active_document().unwrap();
    assert_eq!(document.text(), "unsaved editor changes");
    assert!(document.is_dirty);
    assert_eq!(document.disk_revision, Some(revision));
    assert_eq!(
        app.snapshot_session().documents[0].disk_revision,
        Some(revision)
    );

    let legacy = ready(Session {
        documents: vec![SessionDocument {
            path: Some("legacy.txt".into()),
            text: Some("legacy recovery".into()),
            is_dirty: true,
            ..Default::default()
        }],
        ..Default::default()
    });
    assert_eq!(
        legacy.workspace.active_document().unwrap().disk_revision,
        None
    );
}

#[test]
fn clean_recovery_without_original_disk_revision_requires_a_close_choice() {
    let mut app = ready(Session {
        documents: vec![SessionDocument {
            path: Some("legacy-recovery.txt".into()),
            text: Some("keep this recovered text".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    let document = app.workspace.active_document().unwrap();
    let id = document.id;
    assert_eq!(document.text(), "keep this recovered text");
    assert_eq!(document.disk_revision, None);
    assert!(document.is_dirty);
    let _ = app.update(Message::TabClosed(id));
    assert_eq!(app.close_prompt.document(), Some(id));
    assert!(app.workspace.document(id).is_some());
}

#[test]
fn clean_file_recovery_preserves_text_and_reports_disk_changes() {
    use crate::app::tests::test_support::{TestFile, run_task};
    use crate::core::DiskState;
    let original = b"last saved text\r\n";
    for state in [DiskState::Current, DiskState::Missing, DiskState::Changed] {
        let file = TestFile::new(original);
        let mut app = ready(Session::default());
        let _ = app.update(Message::FileOpened(Ok(
            crate::services::types::OpenedFile {
                path: file.0.clone(),
                contents: Arc::new(crate::core::decode_bytes(original)),
                disk_revision: crate::core::FileRevision::from_bytes(original),
            },
        )));
        let snapshot = app.snapshot_session();
        let entry = &snapshot.documents[snapshot.active_index];
        assert!(!entry.is_dirty);
        assert_eq!(entry.text.as_deref(), Some("last saved text\r\n"));

        match state {
            DiskState::Missing => std::fs::remove_file(&file.0).unwrap(),
            DiskState::Changed => {
                std::fs::write(&file.0, b"replacement from another program").unwrap();
            }
            _ => {}
        }
        let serialized = serde_json::to_vec(&snapshot).unwrap();
        let (mut restored, _) = App::new_with_options(StartupOptions::default());
        let _ = restored.update(Message::SettingsLoaded(Ok(None)));
        let _ = restored.update(Message::SessionLoaded(Ok(Some(
            serde_json::from_slice(&serialized).unwrap(),
        ))));
        let task = restored.update(Message::StartupReady);
        run_task(&mut restored, task);
        let document = restored.workspace.active_document().unwrap();
        assert_eq!(document.text(), "last saved text\r\n");
        assert_eq!(document.disk_state, state);
        assert_eq!(document.is_dirty, state != DiskState::Current);
        assert_eq!(
            document.disk_revision,
            Some(crate::core::FileRevision::from_bytes(original))
        );
        let recovered_snapshot = restored.snapshot_session();
        assert_eq!(
            recovered_snapshot.documents[recovered_snapshot.active_index]
                .text
                .as_deref(),
            Some("last saved text\r\n")
        );
        if state == DiskState::Changed {
            assert_eq!(
                std::fs::read(&file.0).unwrap(),
                b"replacement from another program"
            );
        }
    }
}

#[test]
fn recovery_during_reload_keeps_the_previous_complete_text() {
    use crate::app::tests::test_support::TestFile;
    let file = TestFile::new(b"previous complete file");
    let mut app = ready(Session::default());
    let _ = app.update(Message::FileOpened(Ok(
        crate::services::types::OpenedFile {
            path: file.0.clone(),
            contents: Arc::new(crate::core::decode_bytes(b"previous complete file")),
            disk_revision: crate::core::FileRevision::from_bytes(b"previous complete file"),
        },
    )));
    std::fs::write(&file.0, b"changed disk text").unwrap();
    let _ = app.update(Message::ReloadFromDisk);
    let document = app.workspace.active_document().unwrap();
    let id = document.id;
    let generation = document.load_generation().unwrap();
    let _ = app.update(Message::FileLoadChunk(FileLoadChunk {
        document_id: id,
        generation,
        path: file.0.clone(),
        text: Arc::new("changed ".into()),
        reset: false,
        bytes_read: 8,
        total_bytes: Some(17),
    }));

    let snapshot = app.snapshot_session();
    let entry = &snapshot.documents[snapshot.active_index];
    assert_eq!(entry.text.as_deref(), Some("previous complete file"));
    let restored = ready(snapshot);
    assert_eq!(
        restored.workspace.active_document().unwrap().text(),
        "previous complete file"
    );
}

#[test]
fn failed_initial_read_does_not_restore_partial_text_as_a_complete_file() {
    use crate::services::types::{FileError, FileLoadFailure};
    let mut app = App::new().0;
    let path = std::path::absolute("initial-read-failure.txt").unwrap();
    let _ = app.update(Message::FilePicked(Ok(path.clone())));
    let document = app.workspace.active_document().unwrap();
    let id = document.id;
    let generation = document.load_generation().unwrap();
    let _ = app.update(Message::FileLoadChunk(FileLoadChunk {
        document_id: id,
        generation,
        path: path.clone(),
        text: Arc::new("partial text".into()),
        reset: false,
        bytes_read: 12,
        total_bytes: Some(100),
    }));
    let _ = app.update(Message::FileLoadFinished(Err(FileLoadFailure {
        document_id: id,
        generation,
        path: path.clone(),
        error: FileError::Io(std::io::ErrorKind::PermissionDenied),
    })));

    let snapshot = app.snapshot_session();
    let entry = &snapshot.documents[snapshot.active_index];
    assert_eq!(entry.path.as_ref(), Some(&path));
    assert!(entry.text.is_none());
    assert!(!entry.is_dirty);
}

#[test]
fn save_all_restores_inactive_recovery_metadata_before_saving() {
    use crate::app::tests::test_support::{TestFile, run_task};
    let original = crate::core::encode_text("on disk\r\n", TextEncoding::Utf16LeBom).unwrap();
    let file = TestFile::new(&original);
    let mut app = ready(Session {
        documents: vec![
            SessionDocument {
                text: Some("active clean tab".into()),
                ..Default::default()
            },
            SessionDocument {
                path: Some(file.0.clone()),
                disk_revision: Some(crate::core::FileRevision::from_bytes(&original)),
                text: Some("recovered unsaved edits".into()),
                is_dirty: true,
                encoding: TextEncoding::Utf16LeBom,
                line_ending: Some("\r\n".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let active = app.workspace.active_document_id();
    let recovered = app.workspace.documents()[1].id;
    assert!(matches!(
        app.workspace.document(recovered).unwrap().load_state,
        DocumentLoadState::Deferred { .. }
    ));

    let expected =
        crate::core::encode_text("recovered unsaved edits\r\n", TextEncoding::Utf16LeBom).unwrap();
    let task = app.update(Message::SaveAllFiles);
    assert_eq!(
        app.files.pending_save().unwrap().snapshot.as_slice(),
        expected.as_slice()
    );
    run_task(&mut app, task);

    assert_eq!(std::fs::read(&file.0).unwrap(), expected);
    assert_eq!(app.workspace.active_document_id(), active);
    let document = app.workspace.document(recovered).unwrap();
    assert!(!document.is_dirty);
    assert_eq!(
        document.disk_revision,
        Some(crate::core::FileRevision::from_bytes(&expected))
    );
    assert!(app.files.pending_save_all().is_empty());
    assert!(app.file_status.is_none());
}

#[test]
fn save_all_on_inactive_recovery_still_rejects_external_edits() {
    use crate::app::tests::test_support::{TestFile, run_task};
    let file = TestFile::new(b"original");
    let original_revision = crate::core::FileRevision::from_bytes(b"original");
    let mut app = ready(Session {
        documents: vec![
            SessionDocument {
                text: Some("active clean tab".into()),
                ..Default::default()
            },
            SessionDocument {
                path: Some(file.0.clone()),
                disk_revision: Some(original_revision),
                text: Some("recovered unsaved edits".into()),
                is_dirty: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let recovered = app.workspace.documents()[1].id;
    std::fs::write(&file.0, b"external edits").unwrap();

    let task = app.update(Message::SaveAllFiles);
    run_task(&mut app, task);

    assert_eq!(std::fs::read(&file.0).unwrap(), b"external edits");
    let document = app.workspace.document(recovered).unwrap();
    assert_eq!(document.text(), "recovered unsaved edits");
    assert!(document.is_dirty);
    assert_eq!(document.disk_revision, Some(original_revision));
    assert!(app.files.pending_save_all().is_empty());
    assert!(app.file_status.as_deref().unwrap().contains("file changed"));
}

#[test]
fn wrapped_session_restores_logical_top_after_provisional_geometry_and_analysis() {
    use crate::app::tests::test_support::run_task;

    let mut original = ready(Session::default());
    let original_id = original.workspace.active_document_id();
    let document = original.workspace.document_mut(original_id).unwrap();
    document.buffer = EditorBuffer::from_text("x".repeat(12_000));
    document.refresh_after_text_change();
    let _ = original.update(viewport_changed(original_id, 6, 962));
    let _ = original.update(Message::EditorAction(
        original_id,
        EditorAction::ScrollToRow(20),
    ));
    let saved = original.snapshot_session();
    assert_eq!(saved.documents[0].first_visible_position, Some((0, 2400)));

    let mut restored = ready(saved);
    let id = restored.workspace.active_document_id();
    assert_eq!(
        restored.snapshot_session().documents[0].first_visible_position,
        Some((0, 2400)),
        "an early snapshot must retain the exact recovery anchor"
    );
    let document = restored.workspace.document_mut(id).unwrap();
    let (buffer, request) = document.analysis_request().unwrap();
    let _ = restored.update(Message::DocumentAnalyzed(
        crate::core::document::analyze_document(buffer, request),
    ));
    let _ = restored.update(viewport_changed(id, 6, 242));

    let document = restored.workspace.document(id).unwrap();
    assert_eq!(document.viewport.wrap_columns(), Some(30));
    assert_eq!(document.scroll.first_visible_row, 80);
    assert_eq!(
        document.session_top_position(),
        Some(EditorPosition::new(0, 2400))
    );

    let _ = restored.update(Message::EditorAction(id, EditorAction::ScrollToRow(90)));
    let resize = restored.update(viewport_changed(id, 6, 482));
    run_task(&mut restored, resize);
    assert_eq!(
        restored
            .workspace
            .document(id)
            .unwrap()
            .scroll
            .first_visible_row,
        45,
        "later resizing must preserve user scrolling, not reapply recovery"
    );
}

#[test]
fn legacy_wrapped_sessions_clamp_against_screen_rows_and_clear_horizontal_scroll() {
    for saved_row in [50, usize::MAX] {
        let restored = ready(Session {
            documents: vec![SessionDocument {
                text: Some("x".repeat(16_000)),
                first_visible_row: saved_row,
                horizontal_offset: 240.0,
                ..Default::default()
            }],
            ..Default::default()
        });
        let document = restored.workspace.active_document().unwrap();

        assert!(document.word_wrap());
        assert_eq!(document.buffer.line_count(), 1);
        assert_eq!(
            document.scroll.first_visible_row,
            saved_row.min(document.viewport.visible_row_count() - 1)
        );
        assert_eq!(document.scroll.horizontal_px, 0.0);
    }
}

#[test]
fn streamed_session_restores_immediately_when_geometry_was_already_measured() {
    use crate::app::tests::test_support::run_task;

    let mut restored = ready(Session {
        documents: vec![SessionDocument {
            path: Some(std::path::absolute("wrapped-session.txt").unwrap()),
            first_visible_row: 20,
            first_visible_position: Some((0, 2400)),
            ..Default::default()
        }],
        ..Default::default()
    });
    let id = restored.workspace.active_document_id();
    let _ = restored.update(viewport_changed(id, 6, 802));
    let document = restored.workspace.document_mut(id).unwrap();
    let generation = document.load_generation().unwrap();
    assert!(document.replace_loading_preview(
        generation,
        &"x".repeat(6000),
        true,
        6000,
        Some(6000),
    ));
    assert!(document.complete_streaming_load(generation, TextEncoding::Utf8));
    let _ = restored.update(Message::None);
    assert_eq!(
        restored
            .workspace
            .document(id)
            .unwrap()
            .scroll
            .first_visible_row,
        24
    );

    let _ = restored.update(Message::EditorAction(id, EditorAction::ScrollToRow(30)));
    let resize = restored.update(viewport_changed(id, 6, 402));
    run_task(&mut restored, resize);
    assert_eq!(
        restored
            .workspace
            .document(id)
            .unwrap()
            .scroll
            .first_visible_row,
        60
    );
}

#[test]
fn scrolling_a_loading_preview_overrides_the_saved_top() {
    let mut app = ready(Session {
        documents: vec![SessionDocument {
            path: Some(std::path::absolute("scroll-preview.txt").unwrap()),
            first_visible_position: Some((90, 0)),
            ..Default::default()
        }],
        ..Default::default()
    });
    let id = app.workspace.active_document_id();
    let document = app.workspace.document_mut(id).unwrap();
    let generation = document.load_generation().unwrap();
    let text = "line\n".repeat(100);
    assert!(document.replace_loading_preview(generation, &text, true, 500, None));
    let _ = app.update(Message::EditorAction(id, EditorAction::ScrollLines(12)));
    let document = app.workspace.document_mut(id).unwrap();
    assert!(document.complete_streaming_load(generation, TextEncoding::Utf8));
    let _ = app.update(Message::None);
    assert_eq!(
        app.workspace.document(id).unwrap().scroll.first_visible_row,
        12
    );
}

#[test]
fn saved_folds_still_collapse_after_the_user_scrolls_away() {
    let mut app = ready(Session {
        documents: vec![SessionDocument {
            text: Some(format!(
                "fn main() {{\n    work();\n}}\n{}",
                "line\n".repeat(100)
            )),
            first_visible_position: Some((90, 0)),
            collapsed_folds: vec![(0, 2)],
            ..Default::default()
        }],
        ..Default::default()
    });
    let id = app.workspace.active_document_id();
    let _ = app.update(viewport_changed(id, 10, 642));
    let document = app.workspace.document(id).unwrap();
    assert_eq!(document.scroll.first_visible_row, 90);
    let (buffer, request) = document.analysis_request().unwrap();
    let _ = app.update(Message::EditorAction(id, EditorAction::ScrollToRow(20)));
    assert_eq!(
        app.snapshot_session().documents[0].first_visible_position,
        Some((20, 0))
    );
    let _ = app.update(Message::DocumentAnalyzed(
        crate::core::document::analyze_document(buffer, request),
    ));
    let document = app.workspace.document(id).unwrap();
    assert!(
        document
            .folds
            .is_collapsed(crate::editor::FoldRange::new(0, 2))
    );
    assert_eq!(
        document.session_top_position(),
        Some(EditorPosition::new(20, 0))
    );
}

#[test]
fn wrapped_session_keeps_exact_header_position_until_saved_folds_are_restored() {
    let mut restored = ready(Session {
        documents: vec![SessionDocument {
            text: Some(format!("{} {{\n  body\n}}\ntail", "x".repeat(96))),
            first_visible_position: Some((0, 30)),
            collapsed_folds: vec![(0, 2)],
            ..Default::default()
        }],
        ..Default::default()
    });
    let id = restored.workspace.active_document_id();
    let _ = restored.update(viewport_changed(id, 4, 90));
    assert_eq!(
        restored.snapshot_session().documents[0].first_visible_position,
        Some((0, 30))
    );
    let document = restored.workspace.document_mut(id).unwrap();
    let (buffer, request) = document.analysis_request().unwrap();
    let _ = restored.update(Message::DocumentAnalyzed(
        crate::core::document::analyze_document(buffer, request),
    ));

    let document = restored.workspace.document(id).unwrap();
    assert!(
        document
            .folds
            .is_collapsed(crate::editor::FoldRange::new(0, 2))
    );
    assert_eq!(
        document.scroll.first_visible_row,
        document
            .viewport
            .position_to_visible_row(EditorPosition::new(0, 30))
            .unwrap()
    );
    assert_eq!(
        document.session_top_position(),
        Some(EditorPosition::new(0, 30))
    );
}

#[test]
fn restores_one_active_file_and_keeps_99_tabs_deferred() {
    let saved = Session {
        documents: (0..100)
            .map(|i| SessionDocument {
                path: Some(std::path::absolute(format!("restore-{i}.txt")).unwrap()),
                is_pinned: i < 2,
                ..Default::default()
            })
            .collect(),
        active_index: 42,
        ..Default::default()
    };
    let mut app = ready(saved.clone());
    assert_eq!(app.workspace.documents().len(), 100);
    assert_eq!(
        app.workspace
            .documents()
            .iter()
            .filter(|doc| doc.is_loading())
            .count(),
        1
    );
    assert_eq!(
        app.workspace
            .documents()
            .iter()
            .filter(|doc| matches!(doc.load_state, DocumentLoadState::Deferred { .. }))
            .count(),
        99
    );
    let snapshot = app.snapshot_session();
    assert_eq!(snapshot.documents, saved.documents);
    assert_eq!(snapshot.active_index, saved.active_index);
    assert_eq!(snapshot.version, 2);
    assert_eq!(snapshot.windows.len(), 1);
    assert_eq!(snapshot.windows[0].active_index, saved.active_index);
    assert_eq!(
        snapshot.windows[0].document_indices,
        (0..100).collect::<Vec<_>>()
    );
    let id = app.workspace.documents()[4].id;
    let _ = app.update(Message::TabSelected(id));
    assert!(app.workspace.document(id).unwrap().is_loading());
    assert_eq!(app.files.load_handles().len(), 2);
    let _ = app.update(Message::TabClosed(id));
    assert!(!app.files.load_handles().contains_key(&id));
    assert_eq!(app.files.load_handles().len(), 2); // the newly active deferred neighbor starts loading
    assert!(!app.session.pending.contains_key(&id));
}

#[test]
fn preserves_inactive_unsaved_tabs_and_recovers_exact_text_on_selection() {
    let unsaved = SessionDocument {
        text: Some("one\r\n二\r\n".into()),
        is_dirty: true,
        is_pinned: true,
        encoding: TextEncoding::Utf16LeBom,
        line_ending: Some("\r\n".into()),
        anchor_line: 1,
        cursor_line: 1,
        anchor_column: 3,
        cursor_column: 3,
        ..Default::default()
    };
    let mut app = ready(Session {
        documents: vec![
            SessionDocument {
                text: Some("active".into()),
                ..Default::default()
            },
            unsaved.clone(),
        ],
        ..Default::default()
    });
    let snapshot = app.snapshot_session();
    let layout = &snapshot.windows[0];
    let pinned_index = layout.document_indices[0];
    assert_eq!(snapshot.documents[pinned_index], unsaved);
    assert_eq!(
        snapshot.documents[layout.document_indices[layout.active_index]]
            .text
            .as_deref(),
        Some("active")
    );
    let id = app
        .workspace
        .window_tab_ids(app.workspace.current_window_id())[0];
    assert_ne!(id, app.workspace.active_document_id());
    assert!(app.workspace.document(id).unwrap().is_pinned);
    let _ = app.update(Message::TabSelected(id));
    let document = app.workspace.document(id).unwrap();
    assert_eq!(document.text(), "one\r\n二\r\n");
    assert_eq!(document.viewport.document_line_to_visible_row(2), Some(2));
    assert_eq!(document.decorations.line_decorations.len(), 3);
    assert!(document.is_dirty);
    assert_eq!(document.encoding, TextEncoding::Utf16LeBom);
    assert_eq!(document.main_selection().cursor, EditorPosition::new(1, 3));
    let snapshot = app.snapshot_session();
    assert_eq!(
        snapshot.documents[snapshot.windows[0].document_indices[0]].text,
        unsaved.text
    );
    let _ = app.update(Message::TabClosed(id));
    assert_eq!(app.close_prompt.document(), Some(id));
    let _ = app.update(Message::DirtyCloseResolved(id, DirtyCloseDecision::Cancel));
    assert!(app.workspace.document(id).is_some());
}

#[test]
fn missing_file_keeps_session_metadata_and_can_retry_after_failure() {
    let path = std::path::absolute("missing-session.txt").unwrap();
    let entry = SessionDocument {
        path: Some(path.clone()),
        cursor_line: 80,
        ..Default::default()
    };
    let mut app = ready(Session {
        documents: vec![entry.clone()],
        ..Default::default()
    });
    let doc = app.workspace.active_document().unwrap();
    let id = doc.id;
    let generation = doc.load_generation().unwrap();
    let _ = app.update(Message::FileLoadFinished(Err(
        crate::services::types::FileLoadFailure {
            document_id: id,
            generation,
            path,
            error: crate::services::types::FileError::Io(std::io::ErrorKind::NotFound),
        },
    )));
    assert_eq!(app.snapshot_session().documents[0], entry);
    assert!(matches!(
        app.workspace.document(id).unwrap().load_state,
        DocumentLoadState::Failed { .. }
    ));
}

#[test]
fn settings_initialization_merges_early_history_and_preferences() {
    let (mut app, _) = App::new();
    let _ = app.update(Message::ZoomIn);
    app.settings.record_open_history_path("new.txt");
    let mut loaded = EditorSettings {
        word_wrap: true,
        ..EditorSettings::default()
    };
    loaded.record_open_history_path("old.txt");
    let _ = app.update(Message::SettingsLoaded(Ok(Some(loaded))));
    assert_eq!(app.settings.zoom, 1.1);
    assert!(app.settings.word_wrap);
    assert_eq!(
        app.settings.open_history,
        vec![PathBuf::from("new.txt"), PathBuf::from("old.txt")]
    );
    assert!(app.settings_persistence.flush_scheduled());
}

#[test]
fn early_external_paths_are_opened_after_initialization_without_session() {
    let (mut app, _) = App::new();
    let _ = app.update(Message::OpenPaths(vec![
        "forwarded-before-settings.txt".into(),
    ]));
    assert_eq!(app.workspace.documents().len(), 1);
    assert!(app.workspace.active_document().unwrap().path.is_none());
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    assert!(
        app.workspace
            .active_document()
            .unwrap()
            .path
            .as_ref()
            .unwrap()
            .ends_with("forwarded-before-settings.txt")
    );
}

#[test]
fn explicit_default_reset_before_settings_load_wins_without_losing_other_preferences() {
    let (mut app, _) = App::new();
    let _ = app.update(Message::ZoomReset);
    let _ = app.update(Message::ToggleLineNumbers);
    let _ = app.update(Message::ToggleLineNumbers);
    let mut loaded = EditorSettings {
        zoom: 2.0,
        ..EditorSettings::default()
    };
    loaded.decorations.show_line_numbers = false;
    loaded.decorations.show_spaces = true;
    let _ = app.update(Message::SettingsLoaded(Ok(Some(loaded))));
    assert_eq!(app.settings.zoom, 1.0);
    assert!(app.settings.decorations.show_line_numbers);
    assert!(app.settings.decorations.show_spaces);
}

#[test]
fn streaming_completion_defers_analysis_and_rejects_stale_result() {
    let (mut app, _) = App::new();
    let _ = app.update(Message::FilePicked(Ok("background.rs".into())));
    let document = app.workspace.active_document().unwrap();
    let id = document.id;
    let generation = document.load_generation().unwrap();
    let path = document.path.clone().unwrap();
    let source = "fn sample() {\n    let x = 1;\n}\n";
    let _ = app.update(Message::FileLoadChunk(FileLoadChunk {
        document_id: id,
        generation,
        path: path.clone(),
        text: Arc::new(source.into()),
        reset: false,
        bytes_read: source.len() as u64,
        total_bytes: Some(source.len() as u64),
    }));
    let _ = app.update(Message::FileLoadFinished(Ok(FileLoadFinished {
        disk_revision: crate::core::FileRevision::from_bytes(b"fixture"),
        document_id: id,
        generation,
        path,
        encoding: TextEncoding::Utf8,
        had_errors: false,
        fallback_contents: None,
        bytes_read: source.len() as u64,
        total_bytes: Some(source.len() as u64),
    })));
    let document = app.workspace.document(id).unwrap();
    assert!(document.analysis_pending);
    assert!(document.folds.ranges().is_empty());
    let (buffer, request) = document.analysis_request().unwrap();
    let stale = crate::core::document::analyze_document(buffer, request);
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::InsertText("x".into()),
    ));
    assert!(
        !app.workspace
            .document_mut(id)
            .unwrap()
            .apply_analysis(stale)
    );
    let document = app.workspace.document(id).unwrap();
    let (buffer, request) = document.analysis_request().unwrap();
    assert!(
        app.workspace
            .document_mut(id)
            .unwrap()
            .apply_analysis(crate::core::document::analyze_document(buffer, request))
    );
    assert!(
        !app.workspace
            .document(id)
            .unwrap()
            .folds
            .ranges()
            .is_empty()
    );
}

#[test]
fn duplicate_paths_select_existing_document() {
    let (mut app, _) = App::new();
    let _ = app.update(Message::SettingsLoaded(Ok(None)));
    let _ = app.update(Message::OpenPaths(vec![
        "same.txt".into(),
        "same.txt".into(),
    ]));
    assert_eq!(app.workspace.documents().len(), 1);
}

#[test]
fn recovery_snapshot_contains_unsaved_edits_and_clean_file_text() {
    let mut app = ready(Session {
        documents: vec![SessionDocument {
            text: Some("before".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    let id = app.workspace.active_document_id();
    let _ = app.update(Message::EditorAction(id, EditorAction::SelectAll));
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::InsertText("after🙂".into()),
    ));
    let session = app.snapshot_session();
    session.validate().unwrap();
    assert_eq!(session.documents[0].text.as_deref(), Some("after🙂"));
    assert!(session.documents[0].is_dirty);
    assert!(app.session.dirty);
    let disk = app.workspace.insert_decoded_file(
        "disk.txt",
        DecodedText {
            text: "on disk".into(),
            encoding: TextEncoding::Utf8,
            had_errors: false,
        },
    );
    assert!(
        app.snapshot_session()
            .documents
            .iter()
            .any(
                |d| d.path.as_deref() == Some(std::path::Path::new("disk.txt"))
                    && d.text.as_deref() == Some("on disk")
            )
    );
    let document = app.workspace.document_mut(disk).unwrap();
    let before = document.folds.ranges().to_vec();
    let mut settings = document.decorations.settings;
    settings.show_line_numbers = false;
    document.set_decoration_settings(settings);
    assert_eq!(document.folds.ranges(), before);
    assert!(
        document
            .decorations
            .line_decorations
            .iter()
            .all(|line| line.line_number.is_none())
    );
}

#[test]
fn actual_tab_click_activates_deferred_recovery_and_close_activates_neighbor() {
    let mut app = ready(Session {
        documents: (0..3)
            .map(|i| SessionDocument {
                text: Some(format!("tab {i}")),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    });
    let first = app.workspace.documents()[0].id;
    let last = app.workspace.documents()[2].id;
    let _ = app.update(Message::TabDragStarted(last));
    assert_eq!(app.workspace.active_document().unwrap().text(), "tab 2");
    let _ = app.update(Message::TabClosed(first));
    let _ = app.update(Message::TabClosed(last));
    assert_eq!(app.workspace.active_document().unwrap().text(), "tab 1");
    assert!(
        app.workspace
            .active_document()
            .unwrap()
            .has_complete_text_index()
    );
}

#[test]
fn failed_shutdown_keeps_current_unsaved_document_open() {
    let mut app = ready(Session {
        documents: vec![SessionDocument {
            text: Some("recover me".into()),
            is_dirty: true,
            ..Default::default()
        }],
        ..Default::default()
    });
    app.lifecycle.begin_shutdown();
    let _ = app.update(Message::ShutdownPersisted(Err("disk full".into())));
    assert!(!app.lifecycle.is_exiting());
    assert!(app.workspace.active_document().unwrap().is_dirty);
    assert_eq!(
        app.workspace.active_document().unwrap().text(),
        "recover me"
    );
    assert!(app.file_status.as_ref().unwrap().contains("disk full"));
}

#[test]
fn failed_restoration_is_read_only_and_legacy_edits_are_snapshotted() {
    let path = std::path::absolute("missing-recovery.txt").unwrap();
    let entry = SessionDocument {
        path: Some(path.clone()),
        ..Default::default()
    };
    let mut app = ready(Session {
        documents: vec![entry.clone()],
        ..Default::default()
    });
    let document = app.workspace.active_document().unwrap();
    let id = document.id;
    let generation = document.load_generation().unwrap();
    let _ = app.update(Message::FileLoadFinished(Err(
        crate::services::types::FileLoadFailure {
            document_id: id,
            generation,
            path,
            error: crate::services::types::FileError::Io(std::io::ErrorKind::NotFound),
        },
    )));
    let _ = app.update(Message::EditorAction(
        id,
        EditorAction::InsertText("cannot lose this".into()),
    ));
    let _ = app.update(Message::EncodingSelected(TextEncoding::Utf16LeBom));
    let document = app.workspace.document(id).unwrap();
    assert!(document.text().is_empty());
    assert!(!document.is_dirty);
    assert_eq!(document.encoding, TextEncoding::Utf8);
    assert_eq!(app.snapshot_session().documents[0], entry);

    // Also preserve dirty buffers produced before the failed-load guard was
    // introduced, rather than returning stale deferred metadata.
    let document = app.workspace.document_mut(id).unwrap();
    document.buffer = EditorBuffer::from_text("existing unsaved work");
    document.mark_dirty();
    let snapshot = app.snapshot_session();
    snapshot.validate().unwrap();
    assert_eq!(
        snapshot.documents[0].text.as_deref(),
        Some("existing unsaved work")
    );
    assert!(snapshot.documents[0].is_dirty);
    let recovered = ready(snapshot);
    assert_eq!(
        recovered.workspace.active_document().unwrap().text(),
        "existing unsaved work"
    );
    assert!(recovered.workspace.active_document().unwrap().is_dirty);
}

#[test]
fn deferred_pin_changes_survive_activation_and_another_session() {
    for originally_pinned in [false, true] {
        let mut app = ready(Session {
            documents: vec![
                SessionDocument {
                    text: Some("active".into()),
                    ..Default::default()
                },
                SessionDocument {
                    text: Some("deferred".into()),
                    is_pinned: originally_pinned,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let active = app.workspace.active_document_id();
        let id = app
            .workspace
            .window_tab_ids(app.workspace.current_window_id())
            .iter()
            .copied()
            .find(|id| *id != active)
            .unwrap();
        assert_eq!(
            app.workspace.document(id).unwrap().is_pinned,
            originally_pinned
        );
        let _ = app.update(Message::TabPinToggled(id));
        assert_eq!(
            app.workspace.document(id).unwrap().is_pinned,
            !originally_pinned
        );
        let _ = app.update(Message::TabSelected(id));
        assert_eq!(
            app.workspace.document(id).unwrap().is_pinned,
            !originally_pinned
        );
        let snapshot = app.snapshot_session();
        let window = &snapshot.windows[0];
        let entry = &snapshot.documents[window.document_indices[window.active_index]];
        assert_eq!(entry.text.as_deref(), Some("deferred"));
        assert_eq!(entry.is_pinned, !originally_pinned);
        let restored = ready(snapshot);
        assert_eq!(
            restored.workspace.active_document().unwrap().text(),
            "deferred"
        );
        assert_eq!(
            restored.workspace.active_document().unwrap().is_pinned,
            !originally_pinned
        );
    }
}

#[test]
fn restoration_preserves_automatic_and_manual_language_selection() {
    for manual in [false, true] {
        let (mut original, _) = App::new();
        let id = original
            .workspace
            .insert_loaded_file("automatic.rs", "fn main() {}");
        if manual {
            original
                .workspace
                .document_mut(id)
                .unwrap()
                .set_syntax_token("rs");
        }
        original.workspace.document_mut(id).unwrap().mark_dirty();
        let snapshot = original.snapshot_session();
        assert_eq!(
            snapshot.documents.last().unwrap().syntax_automatic,
            Some(!manual)
        );
        let mut restored = ready(snapshot);
        let document = restored.workspace.active_document_mut().unwrap();
        assert_eq!(document.syntax_is_automatic(), !manual);
        document.set_path("renamed.py");
        assert_eq!(document.syntax_token, if manual { "rs" } else { "py" });
    }
}

#[test]
fn unsaved_paste_keeps_its_detected_language_until_saved_with_an_extension() {
    let mut restored = ready(Session {
        documents: vec![SessionDocument {
            text: Some("fn main() {}".into()),
            syntax_token: Some("rs".into()),
            syntax_automatic: Some(true),
            ..Default::default()
        }],
        ..Default::default()
    });
    let document = restored.workspace.active_document_mut().unwrap();
    assert_eq!(document.syntax_token, "rs");
    assert!(document.syntax_is_automatic());
    document.set_path("renamed.py");
    assert_eq!(document.syntax_token, "py");
}

#[test]
fn legacy_sessions_infer_automatic_syntax_when_extension_matches() {
    let mut restored = ready(Session {
        documents: vec![SessionDocument {
            path: Some("legacy.rs".into()),
            text: Some("fn main() {}".into()),
            syntax_token: Some("rs".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    let document = restored.workspace.active_document_mut().unwrap();
    assert!(document.syntax_is_automatic());
    document.set_path("renamed.py");
    assert_eq!(document.syntax_token, "py");
}

#[test]
fn forwarded_files_are_rejected_while_shutdown_is_persisting() {
    let mut app = ready(Session::default());
    app.lifecycle.begin_shutdown();
    let receipt = crate::ipc::AdmissionReceipt::new();
    let _ = app.update(Message::ForwardedFiles(
        vec!["shutdown-forward.txt".into()],
        crate::ipc::ActivationRequest::default(),
        receipt.clone(),
    ));
    assert!(!receipt.wait_for_acceptance());
    assert_eq!(app.workspace.documents().len(), 1);
    assert!(app.workspace.active_document().unwrap().path.is_none());
}

#[test]
fn rejected_forwarding_cannot_open_late_and_accepted_paths_enter_session() {
    let mut app = ready(Session::default());
    let receipt = crate::ipc::AdmissionReceipt::new();
    receipt.resolve(false);
    let _ = app.update(Message::ForwardedFiles(
        vec!["late.txt".into()],
        crate::ipc::ActivationRequest::default(),
        receipt,
    ));
    assert!(app.workspace.active_document().unwrap().path.is_none());
    let receipt = crate::ipc::AdmissionReceipt::new();
    let path = std::path::absolute("accepted.txt").unwrap();
    let _ = app.update(Message::ForwardedFiles(
        vec![path.clone()],
        crate::ipc::ActivationRequest::default(),
        receipt.clone(),
    ));
    assert!(receipt.wait_for_acceptance());
    assert_eq!(
        app.snapshot_session().documents[0].path.as_ref(),
        Some(&path)
    );
    assert!(!app.lifecycle.is_exiting());
}

#[test]
fn replace_all_and_background_analysis_keep_scrolling_within_document() {
    for advanced in [false, true] {
        let mut app = ready(Session {
            documents: vec![SessionDocument {
                text: Some("line\n".repeat(100)),
                is_dirty: true,
                ..Default::default()
            }],
            ..Default::default()
        });
        let id = app.workspace.active_document_id();
        let _ = app.update(Message::EditorAction(id, EditorAction::ScrollToRow(80)));
        if advanced {
            app.search_dialog.query = "(?s).+".into();
            app.search_dialog.mode = crate::core::SearchMode::Regex;
            app.search_dialog.replacement = "X".into();
            let _ = app.update(Message::AdvancedReplaceAllCurrentRun);
        } else {
            let _ = app.update(Message::FindQueryChanged("line\n".repeat(100)));
            let _ = app.update(Message::FindReplacementChanged("X".into()));
            let _ = app.update(Message::ReplaceAll);
        }
        let document = app.workspace.document_mut(id).unwrap();
        assert_eq!(document.text(), "X");
        assert_eq!(document.scroll.first_visible_row, 0);
        let (buffer, request) = document.analysis_request().unwrap();
        assert!(document.apply_analysis(crate::core::document::analyze_document(buffer, request)));
        assert_eq!(document.scroll.first_visible_row, 0);
        assert_eq!(document.viewport.visible_row_count(), 1);
    }
}

#[test]
fn restoring_collapsed_folds_clamps_scroll_after_viewport_shrinks() {
    let mut document = Document::from_path(
        DocumentId::new(1),
        "scroll.rs",
        "fn main() {\n    a();\n    b();\n}\n",
    );
    document.scroll.first_visible_row = 4;
    document.restore_collapsed_folds(&[(0, 3)]);
    assert_eq!(document.viewport.visible_row_count(), 2);
    assert_eq!(document.scroll.first_visible_row, 1);
}
