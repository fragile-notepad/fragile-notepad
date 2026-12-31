//! Larger buffers get a column map first. Only rows near the screen need
//! paragraphs shaped with the editor fonts.

use super::{EditorBuffer, RowSegment, ViewportModel, WrapMeasurement, append_measured_segments};
use crate::editor::cjk::CjkContext;
use crate::editor::layout::{visual_column_for_with_offset, visual_width_with_tab_width};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

// Bound both synchronous font work and the text copied into a worker request.
const MEASURE_BYTES: usize = 32 * 1024;
// Split long lines at the same preview row regardless of scroll direction.
const FRAGMENT_BYTES: usize = MEASURE_BYTES / 2;

impl ViewportModel {
    pub(crate) fn use_column_preview(buffer: &EditorBuffer) -> bool {
        buffer.len_bytes() > MEASURE_BYTES
    }

    pub(super) fn append_unfolded(
        &mut self,
        buffer: &EditorBuffer,
        first_line: usize,
        columns: usize,
        context: Option<&CjkContext>,
    ) {
        let preview = Self::use_column_preview(buffer);
        let segments = self.wrapped_segments.as_mut().expect("wrapped viewport");
        let first_row = self.document_to_visible[first_line].unwrap_or(0);
        // An append can extend the last grapheme or change the break before
        // it. Resume one row earlier so a split cluster stays together.
        let resume = if preview && !self.pending_measurement.is_empty() {
            first_row.max(segments.len().saturating_sub(2))
        } else {
            first_row
        };
        let (column, visual) = segments
            .get(resume)
            .map_or((0, 0), |s| (s.start_column, s.start_visual_column));
        self.visible_lines.truncate(resume);
        if preview {
            self.pending_measurement.resize(resume, false);
        }
        segments.truncate(resume);
        self.line_count = buffer.line_count();
        self.document_to_visible.resize(self.line_count, None);
        self.document_to_visible[first_line] = Some(first_row);
        buffer.visit_lines_from(first_line, column, |line, text| {
            let (column, visual) = if line == first_line {
                (column, visual)
            } else {
                self.document_to_visible[line] = Some(segments.len());
                (0, 0)
            };
            if preview {
                append_preview(
                    segments,
                    &mut self.pending_measurement,
                    text,
                    columns,
                    self.tab_width,
                    (column, visual),
                );
            } else {
                super::append_wrapped_segments_with_measurement(
                    segments,
                    text,
                    columns,
                    self.tab_width,
                    line,
                    self.wrap_measurement,
                    context,
                    &[],
                );
            }
            self.visible_lines.resize(segments.len(), line);
        });
    }

    pub(crate) fn wrap_request(
        &self,
        buffer: &EditorBuffer,
        first: usize,
        count: usize,
    ) -> Option<WrapRequest> {
        let measurement = self.wrap_measurement?;
        let segments = self.wrapped_segments.as_ref()?;
        let pending = &self.pending_measurement;
        let end = first
            .saturating_add(count.saturating_mul(2))
            .min(pending.len());
        let visible = pending.get(first..end)?;
        let mut start = first + visible.iter().position(|&p| p)?;
        let end = first + visible.iter().rposition(|&p| p)? + 1;
        // Measure a logical line together where possible. Very long records
        // are divided at existing grapheme boundaries, keeping tab offsets.
        while start > 0
            && pending[start - 1]
            && same_fragment(&segments[start - 1], &segments[start])
        {
            start -= 1;
        }
        let mut pieces = Vec::new();
        let mut next = start;
        let mut remaining = MEASURE_BYTES;
        while next < end && remaining > 0 {
            let line = self.visible_lines[next];
            let segment = segments[next];
            // Carry intervening ASCII rows with the measured lines so there
            // is only one splice of the potentially large offscreen suffix.
            if !pending[next] {
                pieces.push(Piece::Keep { line, segment });
                next += 1;
                continue;
            }
            let mut last = next;
            while last + 1 < pending.len()
                && pending[last + 1]
                && same_fragment(&segments[last], &segments[last + 1])
            {
                last += 1;
            }
            let range = segment.start_column..segments[last].end_column;
            if range.len() > remaining && !pieces.is_empty() {
                break;
            }
            remaining = remaining.saturating_sub(range.len());
            pieces.push(Piece::Measure {
                line,
                start: segment.start_column,
                visual: segment.start_visual_column,
                is_last: segments[last].is_last,
                text: buffer.line_slice(line)?.byte_slice(range).to_string(),
            });
            next = last + 1;
        }
        Some(WrapRequest {
            rows: start..next,
            pieces,
            columns: self.wrap_columns?,
            tab_width: self.tab_width,
            measurement,
        })
    }

    pub(crate) fn apply_measured_rows(&mut self, result: MeasuredRows) {
        let MeasuredRows {
            rows,
            lines,
            segments,
        } = result;
        let pending = std::iter::repeat_n(false, segments.len());
        self.replace_rows(rows, lines, segments, pending);
    }

    pub(crate) fn stop_measuring(&mut self) {
        self.pending_measurement.fill(false);
    }
}

enum Piece {
    Keep {
        line: usize,
        segment: RowSegment,
    },
    Measure {
        line: usize,
        start: usize,
        visual: usize,
        is_last: bool,
        text: String,
    },
}

pub(crate) struct WrapRequest {
    rows: Range<usize>,
    pieces: Vec<Piece>,
    columns: usize,
    tab_width: usize,
    measurement: WrapMeasurement,
}

#[derive(Debug, Clone)]
pub struct MeasuredRows {
    rows: Range<usize>,
    lines: Vec<usize>,
    segments: Vec<RowSegment>,
}

impl WrapRequest {
    pub(crate) fn measure(self, context: &CjkContext) -> MeasuredRows {
        let mut segments = Vec::new();
        let mut lines = Vec::new();
        for piece in self.pieces {
            match piece {
                Piece::Keep { line, segment } => {
                    segments.push(segment);
                    lines.push(line);
                }
                Piece::Measure {
                    line,
                    start,
                    visual,
                    is_last,
                    text,
                } => {
                    append_measured_segments(
                        &mut segments,
                        &text,
                        self.columns,
                        self.tab_width,
                        line,
                        self.measurement,
                        Some(context),
                        &[],
                        start,
                        visual,
                    );
                    segments.last_mut().expect("nonempty fragment").is_last = is_last;
                    lines.resize(segments.len(), line);
                }
            }
        }
        MeasuredRows {
            rows: self.rows,
            lines,
            segments,
        }
    }
}

fn same_fragment(previous: &RowSegment, next: &RowSegment) -> bool {
    !previous.is_last
        && previous.start_column / FRAGMENT_BYTES == next.start_column / FRAGMENT_BYTES
}

pub(super) fn append_preview(
    segments: &mut Vec<RowSegment>,
    pending: &mut Vec<bool>,
    text: &str,
    columns: usize,
    tab_width: usize,
    (offset, visual): (usize, usize),
) {
    let mut start = segments.len();
    wrap_columns(segments, text, columns, tab_width, offset, visual);
    for group in segments[start..].chunk_by(same_fragment) {
        let first = group[0].start_column;
        let end = group.last().unwrap().end_column;
        let mut begin = start;
        while begin > 0 && same_fragment(&segments[begin - 1], &segments[begin]) {
            begin -= 1;
        }
        let measure =
            (begin < start && pending[begin]) || !text[first - offset..end - offset].is_ascii();
        if measure {
            pending[begin..].fill(true);
        }
        start += group.len();
        pending.resize(start, measure);
    }
}

/// Use the same tab stops and byte offsets as the measured rows. Printable
/// ASCII needs no grapheme lookup unless followed by a possible combining mark.
fn wrap_columns(
    segments: &mut Vec<RowSegment>,
    text: &str,
    columns: usize,
    tab_width: usize,
    offset: usize,
    mut visual: usize,
) {
    let mut start = (offset, visual);
    let mut last_break = None;
    let mut byte = 0;
    let bytes = text.as_bytes();
    while byte < bytes.len() {
        let ch = bytes[byte];
        let column = offset + byte;
        let (width, can_break) = if ch.is_ascii() && bytes.get(byte + 1).is_none_or(u8::is_ascii) {
            byte += 1;
            let width = if ch.is_ascii_graphic() || ch == b' ' {
                1
            } else {
                visual_width_with_tab_width(ch as char, visual, tab_width)
            };
            (
                width,
                (ch == b' ' && bytes.get(byte) != Some(&b' '))
                    || ch == b'\t'
                    || (ch.is_ascii_punctuation() && ch != b'_'),
            )
        } else {
            let grapheme = text[byte..].graphemes(true).next().expect("remaining text");
            byte += grapheme.len();
            let end = visual_column_for_with_offset(grapheme, grapheme.len(), tab_width, visual);
            (end - visual, !ch.is_ascii_alphanumeric())
        };
        while column > start.0 && visual + width - start.1 > columns {
            let end = last_break.take().unwrap_or((column, visual));
            segments.push(RowSegment {
                start_column: start.0,
                end_column: end.0,
                start_visual_column: start.1,
                end_visual_column: end.1,
                is_last: false,
            });
            start = end;
        }
        visual += width;
        if can_break {
            last_break = Some((offset + byte, visual));
        }
    }
    segments.push(RowSegment {
        start_column: start.0,
        end_column: offset + text.len(),
        start_visual_column: start.1,
        end_visual_column: visual,
        is_last: true,
    });
}
