//! Whole-document folding and indentation scans, including worker results.

use super::{Document, DocumentId, MAX_FULL_DOCUMENT_ANALYSIS_BYTES};
use crate::editor::layout::indentation_width;
use crate::editor::{
    DecorationModel, DecorationSettings, EditorBuffer, FoldModel, IndentBraceFoldProvider,
    IndentGuide,
};

/// Folding and indent guides computed from one document revision and its settings.
#[derive(Debug, Clone)]
pub struct DocumentAnalysis {
    pub document_id: DocumentId,
    pub revision: u64,
    pub syntax_token: String,
    pub indent_width: usize,
    pub folds: FoldModel,
    pub guides: Vec<IndentGuide>,
}

impl Document {
    /// Captures pending analysis once the text index is complete.
    pub fn analysis_request(&self) -> Option<(EditorBuffer, DocumentAnalysis)> {
        (self.analysis_pending && self.has_complete_text_index()).then(|| {
            let buffer = if self.buffer.len_bytes() > MAX_FULL_DOCUMENT_ANALYSIS_BYTES {
                // Large documents still need a completion result, but their text is not analyzed.
                EditorBuffer::from_text(String::new())
            } else {
                self.buffer.clone()
            };
            (
                buffer,
                DocumentAnalysis {
                    document_id: self.id,
                    revision: self.revision,
                    syntax_token: self.syntax_token.clone(),
                    indent_width: self.tab_width(),
                    folds: FoldModel::default(),
                    guides: Vec::new(),
                },
            )
        })
    }

    /// Rejects results whose document, text revision, syntax, or indentation changed.
    pub fn apply_analysis(&mut self, result: DocumentAnalysis) -> bool {
        if self.id != result.document_id
            || self.revision != result.revision
            || self.syntax_token != result.syntax_token
            || self.tab_width() != result.indent_width
        {
            return false;
        }
        let delimiter_changed = self
            .folds
            .collapsed_ranges()
            .any(|&range| self.folds.delimiter(range) != result.folds.delimiter(range));
        let visibility_before = self.folds.visibility_revision();
        self.folds.recompute_from_model(result.folds);
        let visibility_changed = self.folds.visibility_revision() != visibility_before;
        if visibility_changed
            || delimiter_changed
            || self.viewport.line_count() != self.buffer.line_count()
        {
            self.rebuild_viewport();
        }
        self.decorations = DecorationModel::from_folds(
            self.decorations.settings,
            self.buffer.line_count(),
            &self.folds,
            result.guides,
        );
        self.analysis_pending = false;
        self.clamp_scroll();
        true
    }

    pub fn restore_collapsed_folds(&mut self, ranges: &[(usize, usize)]) {
        for &(start, end) in ranges {
            self.folds
                .set_collapsed(crate::editor::FoldRange::new(start, end), true);
        }
        self.rebuild_viewport();
        self.decorations = DecorationModel::from_folds(
            self.decorations.settings,
            self.buffer.line_count(),
            &self.folds,
            std::mem::take(&mut self.decorations.indent_guides),
        );
        self.clamp_scroll();
        self.session_folds_pending = false;
        if self.viewport_geometry_initialized {
            self.finish_session_scroll_restore();
        }
    }
}

/// Computes folds and guides below the full-analysis size limit.
pub fn analyze_document(buffer: EditorBuffer, mut result: DocumentAnalysis) -> DocumentAnalysis {
    if buffer.len_bytes() == 0 {
        result.folds = FoldModel::default();
        result.guides.clear();
    } else if buffer.len_bytes() <= MAX_FULL_DOCUMENT_ANALYSIS_BYTES {
        result.folds =
            IndentBraceFoldProvider::for_syntax(result.indent_width, &result.syntax_token)
                .compute_fold_model(&buffer);
        result.guides = indent_guides(&buffer, result.indent_width);
    }
    result
}

pub(super) fn indent_guides(buffer: &EditorBuffer, tab_width: usize) -> Vec<IndentGuide> {
    let mut guides = Vec::new();
    let mut parents = Vec::new();

    buffer.visit_lines_from(0, 0, |line, text| {
        let column = indentation_width(text, tab_width);
        // A wide continuation is one increase. Only draw columns that an
        // enclosing line actually used. Blank lines leave the stack intact.
        let blank = text.trim_start().is_empty();
        if !blank {
            while parents.last().is_some_and(|&parent| parent >= column) {
                parents.pop();
            }
        }
        for (index, &parent) in parents.iter().take_while(|&&p| p < column).enumerate() {
            guides.push(IndentGuide {
                line,
                depth: index + 1,
                column: parent,
            });
        }
        if !blank && column > 0 {
            parents.push(column);
        }
    });

    guides
}

pub(super) fn fold_provider(
    settings: DecorationSettings,
    syntax_token: &str,
) -> IndentBraceFoldProvider {
    IndentBraceFoldProvider::for_syntax(settings.indent_width, syntax_token)
}
