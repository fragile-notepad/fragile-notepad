//! Context commands retain the clicked document ID without selecting its tab.

use super::{CloseGoal, FileOperations};
use crate::app::App;
use crate::core::{Document, DocumentId};
use crate::message::{ClipboardWriteResult, FileMessage, Message, TabContextAction};
use iced::{Task, clipboard};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const COPY_FEEDBACK_DURATION: Duration = Duration::from_millis(1600);

impl App {
    pub(super) fn update_tab_context_action(
        &mut self,
        document: DocumentId,
        action: TabContextAction,
    ) -> Task<Message> {
        let Some(owner) = self.workspace.owner_of(document) else {
            return Task::none();
        };
        if self.close_operation_pending() && action != TabContextAction::CopyPath {
            return Task::none();
        }
        if !self.switch_editor(owner) {
            return Task::none();
        }
        self.menu.close();

        let ids = match action {
            TabContextAction::TogglePin => {
                return self.update_file(FileMessage::TabPinToggled(document));
            }
            TabContextAction::CopyPath => return self.copy_path(document),
            TabContextAction::MoveToNewWindow => return self.move_tab_to_new_window(document),
            TabContextAction::MoveToWindow(native) => {
                return self.move_tab_to_window(document, native);
            }
            TabContextAction::Close => vec![document],
            TabContextAction::CloseOthers => self.workspace.document_ids_except(document),
            TabContextAction::CloseAll => self.workspace.document_ids(),
            TabContextAction::CloseUnmodified => self.workspace.document_ids_clean(),
            TabContextAction::CloseToLeft => self.workspace.document_ids_to_left_of(document),
            TabContextAction::CloseToRight => self.workspace.document_ids_to_right_of(document),
            TabContextAction::CloseUnpinned => self.workspace.document_ids_unpinned(),
        };
        self.files.close_goal = CloseGoal::KeepOpen;
        self.close_documents(ids)
    }

    fn copy_path(&mut self, id: DocumentId) -> Task<Message> {
        let Some(path) = self
            .workspace
            .document(id)
            .and_then(|doc| doc.path.as_ref())
        else {
            return Task::none();
        };
        let started = Instant::now();
        let copy = PathCopy {
            path: path.clone(),
            started,
            result: None,
        };
        self.files.path_copies.insert(id, copy);

        let full_path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        clipboard::write(full_path.to_string_lossy().into_owned())
            .map(move |result| Message::PathCopyFinished(id, started, result))
    }
}

#[derive(Debug)]
pub(super) struct PathCopy {
    path: PathBuf,
    started: Instant,
    result: Option<ClipboardWriteResult>,
}

impl FileOperations {
    pub(in crate::app) fn path_copy_result(
        &self,
        document: &Document,
    ) -> Option<(Instant, &ClipboardWriteResult)> {
        let copy = self.path_copies.get(&document.id)?;
        // Save As can change the path while the feedback is visible.
        if document.path.as_ref()? != &copy.path {
            return None;
        }
        Some((copy.started, copy.result.as_ref()?))
    }

    pub(super) fn finish_path_copy(
        &mut self,
        id: DocumentId,
        started: Instant,
        result: ClipboardWriteResult,
    ) -> Task<Message> {
        let Some(copy) = self.path_copies.get_mut(&id) else {
            return Task::none();
        };
        if copy.started != started {
            return Task::none();
        }
        copy.result = Some(result);
        Task::perform(
            async { tokio::time::sleep(COPY_FEEDBACK_DURATION).await },
            move |()| Message::ClearPathCopy(id, started),
        )
    }

    pub(super) fn clear_path_copy(&mut self, id: DocumentId, started: Instant) {
        if let Some(copy) = self.path_copies.get(&id)
            && copy.started == started
        {
            self.path_copies.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests;
