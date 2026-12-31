//! Opening, reloading, and streamed file loading.

use super::FileOperations;
use crate::app::App;
use crate::core::{
    DiskState, Document, DocumentId, DocumentIndexState, DocumentLoadGeneration, DocumentLoadState,
    TextEncoding,
};
use crate::message::Message;
use crate::services::chunked_file::{self, DEFAULT_CHUNK_SIZE};
use crate::services::types::{
    FileLoadChunk, FileLoadFailure, FileLoadFinished, FileLoadProgress, FileLoadRequest,
    FileOpenResult, FileResult,
};
use iced::{Task, window};
use std::path::PathBuf;

pub(super) enum Reload {
    FromDisk,
    DiscardChanges(DocumentId),
    WithEncoding(TextEncoding),
}

impl FileOperations {
    /// Show progress on the live tab but keep incoming text separate until the read succeeds.
    fn stage_reload(&mut self, document: &mut Document, path: PathBuf) -> FileLoadRequest {
        let generation = DocumentLoadGeneration::next();
        let staged = Document::loading(document.id, path.clone(), generation);
        document.load_state = staged.load_state;
        document.index_state = staged.index_state;
        self.forget_disk_check(document.id);
        self.pending_reloads.insert(document.id, staged);
        self.is_loading = true;

        FileLoadRequest {
            document_id: document.id,
            generation,
            path,
            chunk_size: DEFAULT_CHUNK_SIZE,
        }
    }
}

impl App {
    pub(super) fn open_done(&mut self, result: FileOpenResult) -> Task<Message> {
        let task = match result {
            Ok(opened) => {
                self.file_status = None;
                let opened_path = opened.path.clone();
                if let Some(document_id) = self.loading_document_id_for_path(&opened.path) {
                    self.files.forget_disk_check(document_id);
                    let auto_save = self.auto_save_before_switch(Some(document_id));
                    if let Some(document) = self.workspace.document_mut(document_id)
                        && let Some(generation) = document.load_generation()
                    {
                        document.complete_loading(generation, opened.contents.as_ref().clone());
                        document.disk_revision = Some(opened.disk_revision);
                        document.disk_state = DiskState::Current;
                    }
                    if let Some(owner) = self.workspace.owner_of(document_id) {
                        self.switch_editor(owner);
                    }
                    self.workspace.select(document_id);
                    let history = self.record_open_history(opened_path);
                    Task::batch([auto_save, history])
                } else {
                    let auto_save = self.auto_save_before_switch(None);
                    self.workspace
                        .insert_decoded_file(opened.path, opened.contents.as_ref().clone());
                    if let Some(document) = self.workspace.active_document_mut() {
                        document.disk_revision = Some(opened.disk_revision);
                    }
                    let history = self.record_open_history(opened_path);
                    Task::batch([auto_save, history])
                }
            }
            Err(error) => {
                self.file_status = Some(format!("Open failed: {}", error.summary()));
                Task::none()
            }
        };

        self.refresh_file_loading_state();
        task
    }

    pub(super) fn file_picked(&mut self, result: FileResult<PathBuf>) -> Task<Message> {
        match result {
            Ok(path) => self.start_loading_file(path),
            Err(error) => {
                self.file_status = Some(format!("Open failed: {}", error.summary()));
                self.refresh_file_loading_state();
                Task::none()
            }
        }
    }

    pub(super) fn open_dropped_file(
        &mut self,
        window_id: window::Id,
        path: PathBuf,
    ) -> Task<Message> {
        if self.main_window_id != Some(window_id) {
            return Task::none();
        }

        self.menu.close();
        self.start_loading_file(path)
    }

    pub(in crate::app) fn start_loading_file(&mut self, path: PathBuf) -> Task<Message> {
        if self.session.waiting_for_startup() {
            self.session.queue_paths([path]);
            return Task::none();
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        if let Some(id) = self
            .workspace
            .documents()
            .iter()
            .find(|doc| {
                doc.path
                    .as_ref()
                    .is_some_and(|existing| same_file_path(existing, &path))
            })
            .map(|doc| doc.id)
        {
            let auto_save = self.auto_save_before_switch(Some(id));
            if let Some(owner) = self.workspace.owner_of(id) {
                self.switch_editor(owner);
                self.last_active_editor = Some(owner);
            }
            self.file_status = None;
            self.workspace.select(id);
            let activate = self.activate_document(id);
            let focus = self
                .main_window_id
                .map(window::gain_focus)
                .unwrap_or_else(Task::none);
            return Task::batch([auto_save, activate, focus]);
        }
        self.files.is_loading = true;
        self.file_status = None;

        let auto_save = self.auto_save_before_switch(None);
        let (document_id, generation) = self.workspace.insert_loading_file(path.clone());
        if let Some(document) = self.workspace.document_mut(document_id) {
            document.defer_analysis = true;
        }

        let load = self.start_load_request(FileLoadRequest {
            document_id,
            generation,
            path,
            chunk_size: DEFAULT_CHUNK_SIZE,
        });
        Task::batch([auto_save, load])
    }

    pub(super) fn reopen_active_with_encoding(&mut self, encoding: TextEncoding) -> Task<Message> {
        let Some(document) = self.workspace.active_document_mut() else {
            return Task::none();
        };
        if !document.has_complete_text_index() {
            self.file_status = Some("Finish loading before changing encoding.".into());
            return Task::none();
        }
        if document.path.is_none() {
            document.set_encoding(encoding);
            return Task::none();
        }
        self.reload_active(Reload::WithEncoding(encoding))
    }

    pub(super) fn reload_active(&mut self, reload: Reload) -> Task<Message> {
        let Some(document) = self.workspace.active_document_mut() else {
            return Task::none();
        };
        let Some(path) = document.path.clone() else {
            self.file_status = Some("Reload from disk requires a saved file.".into());
            return Task::none();
        };
        if document.is_loading_or_indexing() {
            self.file_status = Some("Finish loading before reloading.".into());
            return Task::none();
        }
        if self.files.pending_save.is_some() {
            self.file_status = Some("Finish the current save before reloading.".into());
            return Task::none();
        }

        let changed = document.disk_state == DiskState::Changed;
        let encoding = match reload {
            Reload::DiscardChanges(id) => {
                if id != document.id || !changed || !self.files.confirming_reload(id) {
                    return Task::none();
                }
                document.encoding
            }
            Reload::FromDisk if changed && document.has_local_changes() => {
                self.files.reload_prompts.insert(document.id);
                return Task::none();
            }
            Reload::FromDisk if changed || !document.is_dirty => document.encoding,
            Reload::WithEncoding(encoding) if !document.is_dirty => encoding,
            _ => {
                self.file_status = Some("Save changes before reloading from disk.".into());
                return Task::none();
            }
        };

        let request = self.files.stage_reload(document, path);
        self.file_status = None;
        self.start_load_request_with_encoding(request, Some(encoding))
    }

    pub(super) fn load_progress(&mut self, progress: FileLoadProgress) -> Task<Message> {
        let Some(document) = self.workspace.document_mut(progress.document_id) else {
            return Task::none();
        };

        document.update_load_progress(
            progress.generation,
            progress.bytes_read,
            progress.total_bytes,
        );
        Task::none()
    }

    pub(super) fn load_chunk(&mut self, chunk: FileLoadChunk) -> Task<Message> {
        if let Some(staged) = self.files.pending_reloads.get_mut(&chunk.document_id) {
            staged.replace_loading_preview(
                chunk.generation,
                chunk.text.as_ref(),
                chunk.reset,
                chunk.bytes_read,
                chunk.total_bytes,
            );
            if let Some(document) = self.workspace.document_mut(chunk.document_id) {
                document.update_load_progress(
                    chunk.generation,
                    chunk.bytes_read,
                    chunk.total_bytes,
                );
            }
            return Task::none();
        }
        let Some(document) = self.workspace.document_mut(chunk.document_id) else {
            return Task::none();
        };

        document.replace_loading_preview(
            chunk.generation,
            chunk.text.as_ref(),
            chunk.reset,
            chunk.bytes_read,
            chunk.total_bytes,
        );

        Task::none()
    }

    pub(super) fn load_finished(
        &mut self,
        result: Result<FileLoadFinished, FileLoadFailure>,
    ) -> Task<Message> {
        let (id, generation) = match &result {
            Ok(done) => (done.document_id, done.generation),
            Err(failed) => (failed.document_id, failed.generation),
        };
        if self
            .workspace
            .document(id)
            .is_some_and(|doc| doc.has_active_load(generation))
        {
            self.files.load_handles.remove(&id);
        }
        let task = match result {
            Ok(finished) => {
                let opened_path = finished.path.clone();
                let Some(document) = self.workspace.document_mut(finished.document_id) else {
                    self.files.pending_reloads.remove(&finished.document_id);
                    self.refresh_file_loading_state();
                    return Task::none();
                };

                if !document.has_active_load(finished.generation) {
                    self.refresh_file_loading_state();
                    return Task::none();
                }
                // Only publish a reload after every chunk has arrived successfully.
                let staged = self.files.pending_reloads.remove(&finished.document_id);

                let completed = if let Some(contents) = finished.fallback_contents {
                    document.complete_loading(finished.generation, contents.as_ref().clone())
                } else if let Some(staged) = staged {
                    document.complete_buffer_load(
                        finished.generation,
                        finished.encoding,
                        staged.buffer,
                    )
                } else {
                    document.complete_streaming_load(finished.generation, finished.encoding)
                };

                if !completed {
                    self.refresh_file_loading_state();
                    return Task::none();
                }
                document.disk_revision = Some(finished.disk_revision);
                document.disk_state = DiskState::Current;
                self.files.forget_disk_check(finished.document_id);
                document.set_had_decoding_errors(finished.had_errors);

                if self.workspace.active_document_id() == finished.document_id {
                    self.file_status = finished.had_errors.then(|| {
                        String::from("Decoding errors; use Save As to save to a different file, or reopen with the correct encoding.")
                    });
                }
                self.record_open_history(opened_path)
            }
            Err(failure) => self.load_failed(failure),
        };

        self.refresh_file_loading_state();
        task
    }

    pub(super) fn load_failed(&mut self, failure: FileLoadFailure) -> Task<Message> {
        let Some(document) = self.workspace.document_mut(failure.document_id) else {
            return Task::none();
        };

        if document.fail_loading(failure.generation) {
            if self
                .files
                .pending_reloads
                .remove(&failure.document_id)
                .is_some()
            {
                document.load_state = DocumentLoadState::Complete;
                document.index_state = DocumentIndexState::Complete;
                document.disk_state = match failure.error {
                    crate::services::types::FileError::Io(std::io::ErrorKind::NotFound) => {
                        DiskState::Missing
                    }
                    crate::services::types::FileError::Io(kind) => DiskState::Unreadable(kind),
                    _ => DiskState::Changed,
                };
            }
            if self.workspace.active_document_id() == failure.document_id {
                self.file_status = Some(format!("Open failed: {}", failure.error.summary()));
            }
        }

        Task::none()
    }

    pub(super) fn refresh_file_loading_state(&mut self) {
        self.files.refresh_loading_state(&self.workspace);
    }

    pub(super) fn cancel_reload_for_close(&mut self, id: DocumentId) {
        if self.files.pending_reloads.remove(&id).is_none() {
            return;
        }
        if let Some(handle) = self.files.load_handles.remove(&id) {
            handle.abort();
        }
        // Reload chunks were staged separately; the live buffer is still complete.
        if let Some(document) = self.workspace.document_mut(id) {
            document.load_state = DocumentLoadState::Complete;
            document.index_state = DocumentIndexState::Complete;
        }
        self.refresh_file_loading_state();
    }

    pub(super) fn loading_document_id_for_path(
        &self,
        path: &std::path::Path,
    ) -> Option<DocumentId> {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        self.workspace
            .documents()
            .iter()
            .find(|document| {
                document.is_loading()
                    && document
                        .path
                        .as_ref()
                        .is_some_and(|existing| same_file_path(existing, &path))
            })
            .map(|document| document.id)
    }

    pub(in crate::app) fn start_load_request(&mut self, request: FileLoadRequest) -> Task<Message> {
        self.start_load_request_with_encoding(request, None)
    }

    pub(in crate::app) fn start_load_request_with_encoding(
        &mut self,
        request: FileLoadRequest,
        encoding: Option<TextEncoding>,
    ) -> Task<Message> {
        let id = request.document_id;
        let (task, handle) = Task::run(
            chunked_file::load_file_chunks_with_encoding(request, encoding),
            Message::from,
        )
        .abortable();
        if let Some(previous) = self.files.load_handles.insert(id, handle) {
            previous.abort();
        }
        task
    }
}

fn same_file_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        fn fold(unit: u16) -> u16 {
            if (b'A' as u16..=b'Z' as u16).contains(&unit) {
                unit + 32
            } else {
                unit
            }
        }
        a.as_os_str()
            .encode_wide()
            .map(fold)
            .eq(b.as_os_str().encode_wide().map(fold))
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::test_support::{TestFile, run_task};

    #[test]
    fn open_error_clears_when_creating_a_note_or_switching_tabs() {
        let mut app = App::new().0;
        let original = app.workspace.active_document_id();
        let error = crate::services::types::FileError::Io(std::io::ErrorKind::NotFound);
        let _ = app.update(Message::FilePicked(Err(error.clone())));
        assert!(
            app.file_status
                .as_deref()
                .unwrap()
                .starts_with("Open failed:")
        );

        let _ = app.update(Message::NewFile);
        let new_note = app.workspace.active_document_id();
        assert!(app.file_status.is_none());
        assert!(app.workspace.active_document().unwrap().path.is_none());

        let _ = app.update(Message::FilePicked(Err(error.clone())));
        let _ = app.update(Message::TabSelected(original));
        assert!(app.file_status.is_none());

        let _ = app.update(Message::FilePicked(Err(error)));
        let _ = app.update(Message::TabPressed(
            new_note,
            iced::Point::new(10.0, 60.0),
            iced::keyboard::Modifiers::default(),
        ));
        assert_eq!(app.workspace.active_document_id(), new_note);
        assert!(app.file_status.is_none());
    }

    #[test]
    fn background_load_failure_does_not_relabel_the_active_note() {
        let mut app = App::new().0;
        let (failed, generation) = app.workspace.insert_loading_file("missing.txt");
        let _ = app.update(Message::NewFile);
        let active = app.workspace.active_document_id();
        let _ = app.update(Message::FileLoadFinished(Err(FileLoadFailure {
            document_id: failed,
            generation,
            path: "missing.txt".into(),
            error: crate::services::types::FileError::Io(std::io::ErrorKind::NotFound),
        })));
        assert_eq!(app.workspace.active_document_id(), active);
        assert!(app.file_status.is_none());
        assert!(app.workspace.active_document().unwrap().path.is_none());
        let _ = app.update(Message::TabSelected(failed));
        assert_eq!(app.workspace.active_document_id(), failed);
        assert!(matches!(
            app.workspace.active_document().unwrap().load_state,
            DocumentLoadState::Failed { .. }
        ));
    }

    #[test]
    fn decoding_protection_tracks_streamed_load_and_lossless_reload() {
        let file = TestFile::new(b"\xef\xbb\xbfhello\xff");
        let mut app = App::new().0;
        let task = app.start_loading_file(file.0.clone());
        run_task(&mut app, task);
        assert!(
            app.workspace
                .active_document()
                .unwrap()
                .had_decoding_errors()
        );

        // A failed reload preserves the text and its safety state.
        let _ = app.update(Message::ReloadFromDisk);
        let document = app.workspace.active_document().unwrap();
        let failure = FileLoadFailure {
            document_id: document.id,
            generation: document.load_generation().unwrap(),
            path: file.0.clone(),
            error: crate::services::types::FileError::Io(std::io::ErrorKind::PermissionDenied),
        };
        let _ = app.load_failed(failure);
        assert!(
            app.workspace
                .active_document()
                .unwrap()
                .had_decoding_errors()
        );

        std::fs::write(&file.0, b"\xef\xbb\xbfclean").unwrap();
        let task = app.update(Message::ReloadFromDisk);
        run_task(&mut app, task);
        let document = app.workspace.active_document().unwrap();
        assert_eq!(document.text(), "clean");
        assert!(!document.had_decoding_errors());
    }
}
