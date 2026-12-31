//! Wrapping, scrolling, and caret placement using source positions as scroll anchors.

use super::Document;
use crate::editor::cjk::CjkContext;
use crate::editor::viewport::{MeasuredRows, WrapRequest};
use crate::editor::wrap_measurement::WrapMeasurement;
use crate::editor::{EditorBuffer, EditorPosition, FoldModel, ViewportModel};
use std::sync::Arc;

const DEFAULT_REVEAL_CONTEXT_ROWS: usize = 3;

pub(crate) enum WrapWork {
    Resize {
        buffer: EditorBuffer,
        columns: usize,
        tab_width: usize,
        fold_columns: usize,
        measurement: Option<WrapMeasurement>,
    },
    Measure(WrapRequest, Arc<CjkContext>),
}

#[derive(Debug, Clone)]
pub enum WrapResult {
    Resized(Arc<ViewportModel>),
    Measured(MeasuredRows),
}

impl WrapWork {
    pub(crate) fn run(self) -> WrapResult {
        match self {
            Self::Resize {
                buffer,
                columns,
                tab_width,
                fold_columns,
                measurement,
            } => WrapResult::Resized(Arc::new(ViewportModel::new_wrapped_with_measurement(
                &buffer,
                &FoldModel::default(),
                columns,
                tab_width,
                fold_columns,
                measurement,
                None,
            ))),
            Self::Measure(request, context) => WrapResult::Measured(request.measure(&context)),
        }
    }
}

impl Document {
    pub(super) fn clamp_scroll(&mut self) {
        self.scroll.first_visible_row = self
            .scroll
            .first_visible_row
            .min(self.viewport.visible_row_count().saturating_sub(1));
        if self.word_wrap {
            self.scroll.horizontal_px = 0.0;
        }
    }

    pub fn word_wrap(&self) -> bool {
        self.word_wrap
    }

    pub fn set_word_wrap(&mut self, enabled: bool) {
        if self.word_wrap == enabled {
            return;
        }
        let caret_was_visible = self.caret_is_in_view();
        self.word_wrap = enabled;
        self.preferred_vertical_column = None;
        self.rebuild_viewport();
        if caret_was_visible {
            self.ensure_caret_visible();
        }
    }

    pub fn set_wrap_column_limit(&mut self, columns: Option<usize>) {
        let columns = columns.map(|value| {
            value.clamp(
                crate::core::EditorSettings::MIN_WRAP_COLUMN,
                crate::core::EditorSettings::MAX_WRAP_COLUMN,
            )
        });
        if self.wrap_column_limit == columns {
            return;
        }
        let caret_was_visible = self.caret_is_in_view();
        self.wrap_column_limit = columns;
        if self.word_wrap {
            self.preferred_vertical_column = None;
            self.rebuild_viewport();
            if caret_was_visible {
                self.ensure_caret_visible();
            }
        }
    }

    fn caret_display_column(&self, cursor: EditorPosition) -> usize {
        let tab_width = self.decorations.settings.indent_width;
        let display = self.viewport.display_position(cursor).unwrap_or(cursor);
        if let Some(projection) = self.viewport.projection(display.line) {
            crate::editor::layout::visual_column_for(&projection.text, display.column, tab_width)
        } else {
            self.viewport
                .source_visual_column(cursor, &self.buffer, tab_width)
        }
    }

    fn caret_is_in_view(&self) -> bool {
        if !self.caret_visible_row().is_some_and(|row| {
            row >= self.scroll.first_visible_row
                && row
                    < self
                        .scroll
                        .first_visible_row
                        .saturating_add(self.viewport_visible_rows)
        }) {
            return false;
        }
        if self.word_wrap {
            return true;
        }
        let cursor = self.buffer.clamp_position(self.main_selection().cursor);
        let column = self.caret_display_column(cursor);
        let x = column as f32 * self.viewport_character_width.max(1.0);
        x >= self.scroll.horizontal_px
            && x < self.scroll.horizontal_px + self.viewport_text_width.max(1.0)
    }

    pub fn update_viewport_geometry(
        &mut self,
        visible_rows: usize,
        text_width: f32,
        character_width: f32,
    ) {
        self.set_geometry(visible_rows, text_width, character_width, false);
    }

    fn set_geometry(
        &mut self,
        visible_rows: usize,
        text_width: f32,
        character_width: f32,
        background: bool,
    ) {
        let caret_was_visible = self.caret_is_in_view();
        let previous_visible_rows = self.viewport_visible_rows;
        self.viewport_visible_rows = visible_rows.max(1);
        self.viewport_text_width = text_width.max(1.0);
        self.viewport_character_width = character_width.max(1.0);
        if self.needs_reflow(
            visible_rows,
            text_width,
            character_width,
            self.wrap_measurement,
        ) {
            self.preferred_vertical_column = None;
            if background && self.uses_wrap_preview() {
                self.wrap_resize_pending = true;
                self.wrap_layout = Arc::new(());
            } else {
                self.rebuild_viewport();
            }
        } else if self.wrap_resize_pending {
            // The window returned to the current width before the worker finished.
            self.wrap_resize_pending = false;
            self.wrap_layout = Arc::new(());
        }
        if caret_was_visible
            && (self.word_wrap || self.viewport_visible_rows < previous_visible_rows)
        {
            self.ensure_caret_visible();
        }
    }

    /// Uses the editor's typography for the shared Unicode wrap map.
    pub fn update_viewport_geometry_with_typography(
        &mut self,
        visible_rows: usize,
        text_width: f32,
        character_width: f32,
        font_size: f32,
        hint_factor: Option<f32>,
    ) {
        self.wrap_measurement = Some(WrapMeasurement::new(
            character_width,
            font_size,
            hint_factor,
        ));
        self.update_viewport_geometry(visible_rows, text_width, character_width);
    }

    /// Keep the old rows usable while the window's new width is applied.
    pub(crate) fn request_viewport_geometry(
        &mut self,
        visible_rows: usize,
        text_width: f32,
        character_width: f32,
        font_size: f32,
        hint_factor: Option<f32>,
    ) {
        self.wrap_measurement = Some(WrapMeasurement::new(
            character_width,
            font_size,
            hint_factor,
        ));
        self.set_geometry(visible_rows, text_width, character_width, true);
    }

    fn wrap_columns(&self) -> usize {
        self.wrap_columns_for(self.viewport_text_width, self.viewport_character_width)
    }

    fn wrap_columns_for(&self, text_width: f32, character_width: f32) -> usize {
        // Keep the insertion caret inside the text area at the end of a full row.
        let character_width = character_width.max(1.0);
        let marker_width = if self.decorations.settings.show_end_of_line_markers {
            crate::editor::render::end_of_line_marker_reservation(character_width)
        } else {
            0.0
        };
        let window_columns = ((text_width.max(1.0) - marker_width - 2.0).max(1.0) / character_width)
            .floor()
            .max(1.0) as usize;
        self.wrap_column_limit
            .map_or(window_columns, |limit| limit.min(window_columns))
    }

    fn wrap_fold_indicator_columns(&self) -> usize {
        self.wrap_fold_indicator_columns_for(self.viewport_character_width)
    }

    fn wrap_fold_indicator_columns_for(&self, character_width: f32) -> usize {
        let character_width = character_width.max(1.0);
        (crate::editor::render::collapsed_fold_indicator_reservation(character_width)
            / character_width)
            .ceil() as usize
    }

    pub(crate) fn should_defer_viewport_geometry(
        &self,
        visible_rows: usize,
        text_width: f32,
        character_width: f32,
        font_size: f32,
        hint_factor: Option<f32>,
    ) -> bool {
        self.viewport_geometry_initialized
            && self.viewport.wrap_columns().is_some()
            && self.needs_reflow(
                visible_rows,
                text_width,
                character_width,
                Some(WrapMeasurement::new(
                    character_width,
                    font_size,
                    hint_factor,
                )),
            )
    }

    fn needs_reflow(
        &self,
        visible_rows: usize,
        text_width: f32,
        character_width: f32,
        measurement: Option<WrapMeasurement>,
    ) -> bool {
        // A minimized window can report only a few columns. Wait for the
        // restored width before rebuilding the entire document at that size.
        let minimized = visible_rows <= 1 && text_width.max(1.0) <= character_width.max(1.0) * 8.0;
        self.word_wrap
            && !minimized
            && (self.viewport.wrap_columns()
                != Some(self.wrap_columns_for(text_width, character_width))
                || self.viewport.fold_indicator_columns()
                    != self.wrap_fold_indicator_columns_for(character_width)
                || self.viewport.wrap_measurement() != measurement)
    }

    pub(crate) fn next_viewport_geometry_request(&mut self) -> u64 {
        self.viewport_geometry_request = self.viewport_geometry_request.wrapping_add(1);
        self.viewport_geometry_request
    }

    pub(crate) fn viewport_geometry_request_is_current(&self, request: u64) -> bool {
        self.viewport_geometry_request == request
    }

    /// Returns the exact recovery anchor until the first measured viewport is
    /// available, so an early snapshot cannot replace it with a rounded row.
    pub fn session_top_position(&self) -> Option<EditorPosition> {
        self.pending_session_top
            .or_else(|| self.viewport_top_position())
    }

    /// Restores saved scrolling without relying on a provisional wrap width.
    pub fn restore_session_scroll(
        &mut self,
        position: Option<EditorPosition>,
        fallback_row: usize,
        horizontal_offset: f32,
        wait_for_folds: bool,
    ) {
        self.pending_session_top = None;
        self.session_folds_pending = wait_for_folds;
        if let Some(position) = position {
            let position = self.buffer.clamp_position(position);
            self.restore_viewport_top(Some(position));
            if !self.viewport_geometry_initialized || self.session_folds_pending {
                self.pending_session_top = Some(position);
            }
        } else {
            self.scroll.first_visible_row =
                fallback_row.min(self.viewport.visible_row_count().saturating_sub(1));
        }
        self.scroll.horizontal_px = if self.word_wrap {
            0.0
        } else {
            horizontal_offset.max(0.0)
        };
    }

    /// Called after the widget reports its measured viewport geometry. This
    /// also records geometry received before a streamed document finishes.
    pub fn finish_session_scroll_restore(&mut self) {
        self.viewport_geometry_initialized = true;
        if let Some(position) = self.pending_session_top {
            self.restore_viewport_top(Some(position));
            if !self.session_folds_pending {
                self.pending_session_top = None;
            }
        }
    }

    fn viewport_top_position(&self) -> Option<EditorPosition> {
        self.viewport
            .visible_row_to_document_line(self.scroll.first_visible_row)
            .map(|line| {
                let column = if self.viewport.wrap_columns().is_some() {
                    self.viewport
                        .row_segment(self.scroll.first_visible_row, &self.buffer)
                        .map_or(0, |segment| segment.start_column)
                } else {
                    0
                };
                self.buffer.clamp_position(
                    self.viewport
                        .source_position(EditorPosition::new(line, column)),
                )
            })
    }

    pub(super) fn refresh_wrapped_lines(&mut self, first: usize, last: usize) {
        let top_position = self.viewport_top_position();
        let context = self.wrap_context();
        if self.viewport.reflow_wrapped_lines_with_context(
            &self.buffer,
            &self.folds,
            first,
            last,
            context.as_deref(),
        ) {
            self.restore_viewport_top(top_position);
        } else {
            self.rebuild_viewport();
        }
    }

    pub(super) fn rebuild_viewport(&mut self) {
        let top_position = self.viewport_top_position();
        self.wrap_resize_pending = false;
        self.wrap_layout = Arc::new(());
        self.viewport = if self.word_wrap {
            let context = self.wrap_context();
            ViewportModel::new_wrapped_with_measurement(
                &self.buffer,
                &self.folds,
                self.wrap_columns(),
                self.decorations.settings.indent_width,
                self.wrap_fold_indicator_columns(),
                self.wrap_measurement,
                context.as_deref(),
            )
        } else {
            ViewportModel::new_with_buffer(
                &self.buffer,
                &self.folds,
                self.decorations.settings.indent_width,
            )
        };
        self.restore_viewport_top(top_position);
    }

    fn uses_wrap_preview(&self) -> bool {
        ViewportModel::use_column_preview(&self.buffer)
            && self.folds.collapsed_ranges().next().is_none()
    }

    pub(super) fn wrap_context(&self) -> Option<Arc<CjkContext>> {
        self.wrap_measurement
            .filter(|_| !self.uses_wrap_preview())
            .map(|_| self.cjk_context())
    }

    pub(crate) fn wrap_work(&self) -> Option<WrapWork> {
        if !self.has_complete_text_index() {
            return None;
        }
        if self.wrap_resize_pending {
            return Some(WrapWork::Resize {
                buffer: self.buffer.clone(),
                columns: self.wrap_columns(),
                tab_width: self.decorations.settings.indent_width,
                fold_columns: self.wrap_fold_indicator_columns(),
                measurement: self.wrap_measurement,
            });
        }
        let request = self.viewport.wrap_request(
            &self.buffer,
            self.scroll.first_visible_row,
            self.viewport_visible_rows,
        )?;
        Some(WrapWork::Measure(request, self.cjk_context()))
    }

    pub(crate) fn apply_wrap_result(&mut self, result: WrapResult) {
        let top = self.viewport_top_position();
        let reveal = self.caret_is_in_view();
        // A click or End can leave the caret on the upstream side of a break
        // while the worker is still measuring nearby text.
        let mut upstream = std::mem::take(&mut self.caret_row_affinities);
        upstream.retain(|(position, row)| {
            self.viewport.position_to_visible_row(*position) == row.checked_add(1)
        });
        match result {
            WrapResult::Resized(viewport) => {
                self.viewport = Arc::unwrap_or_clone(viewport);
                self.wrap_resize_pending = false;
            }
            WrapResult::Measured(rows) => self.viewport.apply_measured_rows(rows),
        }
        self.restore_viewport_top(top);
        for (position, _) in upstream {
            if let Some(row) = self.viewport.position_to_visible_row(position)
                && self
                    .viewport
                    .row_segment(row, &self.buffer)
                    .is_some_and(|s| s.is_continuation() && s.start_column == position.column)
            {
                self.caret_row_affinities.push((position, row - 1));
            }
        }
        if reveal {
            self.ensure_caret_visible();
        }
    }

    pub(crate) fn wrap_worker_failed(&mut self) {
        if self.wrap_resize_pending {
            self.rebuild_viewport();
        } else {
            self.viewport.stop_measuring();
        }
    }

    // Hidden anchors move to the header of their enclosing collapsed fold.
    fn restore_viewport_top(&mut self, top_position: Option<EditorPosition>) {
        if let Some(mut position) = top_position {
            while self.viewport.display_position(position).is_none()
                && let Some(range) = self
                    .folds
                    .collapsed_covering_position(position)
                    .or_else(|| self.folds.collapsed_covering(position.line))
            {
                position = EditorPosition::new(range.start_line, 0);
            }
            if let Some(row) = self.viewport.position_to_visible_row(position) {
                self.scroll.first_visible_row = row;
            }
        }
        self.caret_row_affinities.clear();
        self.clamp_scroll();
    }

    /// Carets can sit at either side of a soft line break. Keyboard End,
    /// vertical navigation, and pointer placement retain the chosen display row.
    pub fn caret_visible_row(&self) -> Option<usize> {
        self.position_visible_row(self.main_selection().cursor)
    }

    pub fn position_visible_row(&self, position: EditorPosition) -> Option<usize> {
        let position = self.buffer.clamp_position(position);
        let display = self.viewport.display_position(position)?;
        if let Some(&(_, row)) = self
            .caret_row_affinities
            .iter()
            .find(|(caret, _)| *caret == position)
            && self.viewport.visible_row_to_document_line(row) == Some(display.line)
            && self
                .viewport
                .row_segment(row, &self.buffer)
                .is_some_and(|segment| {
                    display.column >= segment.start_column && display.column <= segment.end_column
                })
        {
            return Some(row);
        }
        self.viewport.position_to_visible_row(position)
    }

    /// Chooses the caret's row at a soft wrap; cleared by text changes or reflow.
    pub fn set_caret_row_affinity(&mut self, position: EditorPosition, row: usize) {
        let position = self.buffer.clamp_position(position);
        if let Some((_, previous_row)) = self
            .caret_row_affinities
            .iter_mut()
            .find(|(caret, _)| *caret == position)
        {
            *previous_row = row;
        } else {
            self.caret_row_affinities.push((position, row));
        }
    }

    pub fn caret_row_affinities(&self) -> &[(EditorPosition, usize)] {
        &self.caret_row_affinities
    }

    pub fn clear_caret_row_affinity(&mut self) {
        self.caret_row_affinities.clear();
    }

    pub fn ensure_caret_visible(&mut self) {
        let cursor = self.buffer.clamp_position(self.main_selection().cursor);
        let mut unfolded = false;
        while self.viewport.display_position(cursor).is_none()
            && let Some(range) = self
                .folds
                .collapsed_covering_position(cursor)
                .or_else(|| self.folds.collapsed_covering(cursor.line))
        {
            self.folds.set_collapsed(range, false);
            unfolded = true;
        }
        if unfolded {
            self.refresh_view_models();
        }
        if let Some(row) = self.caret_visible_row() {
            let capacity = self.viewport_visible_rows.max(1);
            if row < self.scroll.first_visible_row {
                self.scroll.first_visible_row = row;
            } else if row >= self.scroll.first_visible_row.saturating_add(capacity) {
                self.scroll.first_visible_row = row.saturating_sub(capacity - 1);
            }
        }
        if self.word_wrap {
            self.scroll.horizontal_px = 0.0;
            return;
        }
        let column = self.caret_display_column(cursor);
        let char_width = self.viewport_character_width.max(1.0);
        let x = column as f32 * char_width;
        let width = self.viewport_text_width.max(char_width);
        if x < self.scroll.horizontal_px {
            self.scroll.horizontal_px = x;
        } else if x + char_width > self.scroll.horizontal_px + width {
            self.scroll.horizontal_px = (x + char_width - width).max(0.0);
        }
    }

    pub fn reveal_line(&mut self, line: usize) {
        self.reveal_line_with_context(line, DEFAULT_REVEAL_CONTEXT_ROWS);
    }

    pub fn reveal_position(&mut self, position: EditorPosition) {
        let position = self.buffer.clamp_position(position);
        let mut unfolded = false;
        while self.viewport.display_position(position).is_none()
            && let Some(range) = self
                .folds
                .collapsed_covering_position(position)
                .or_else(|| self.folds.collapsed_covering(position.line))
        {
            self.folds.set_collapsed(range, false);
            unfolded = true;
        }
        if unfolded {
            self.refresh_view_models();
        }
        let row = if position == self.main_selection().cursor {
            self.caret_visible_row()
        } else {
            self.viewport.position_to_visible_row(position)
        };
        if let Some(row) = row {
            let context =
                DEFAULT_REVEAL_CONTEXT_ROWS.min(self.viewport_visible_rows.saturating_sub(1));
            self.scroll.first_visible_row = row.saturating_sub(context);
        }
    }

    pub fn reveal_line_with_context(&mut self, line: usize, context_rows: usize) {
        let Some(visible_row) = self.viewport.document_line_to_visible_row(line) else {
            return;
        };

        let max = self.viewport.visible_row_count().saturating_sub(1);
        self.scroll.first_visible_row = visible_row.saturating_sub(context_rows).min(max);
    }
}
