//! Unwrapped lines beyond the paragraph limit use tab stops and cell widths.
//! Cache the visual column at rope chunk boundaries so scrolling only reads
//! nearby bytes. Appending text extends the last line's index on demand.

use super::EditorBuffer;
use crate::editor::layout::{
    MAX_MEASURED_LINE_BYTES, byte_column_for_with_offset, visual_column_for_with_offset,
};
use ropey::RopeSlice;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct LineColumns(Mutex<HashMap<usize, ColumnStops>>);

// A worker snapshot needs only the rope and the line starts.
impl Clone for LineColumns {
    fn clone(&self) -> Self {
        Self::default()
    }
}

struct ColumnStops {
    tab_width: usize,
    // (UTF-8 byte offset, display column), including both ends of the line.
    stops: Vec<(usize, usize)>,
}

impl ColumnStops {
    fn new(tab_width: usize) -> Self {
        Self {
            tab_width,
            stops: vec![(0, 0)],
        }
    }

    fn extend(&mut self, text: RopeSlice<'_>) {
        let (mut byte, mut visual) = *self.stops.last().unwrap();
        if byte == text.len_bytes() {
            return;
        }
        for chunk in text.byte_slice(byte..).chunks() {
            byte += chunk.len();
            visual = if chunk.bytes().all(|b| (b' '..=b'~').contains(&b)) {
                visual + chunk.len()
            } else {
                visual_column_for_with_offset(chunk, chunk.len(), self.tab_width, visual)
            };
            self.stops.push((byte, visual));
        }
    }
}

impl EditorBuffer {
    /// Look up one or more positions under the same cache lock. Short lines
    /// use the widget's normal font measurements.
    pub(in crate::editor) fn long_line_columns<T>(
        &self,
        line: usize,
        tab_width: usize,
        read: impl FnOnce(LongLine<'_>) -> T,
    ) -> Option<T> {
        let text = self.line_slice(line)?;
        if text.len_bytes() <= MAX_MEASURED_LINE_BYTES {
            return None;
        }
        let mut lines = self.long_lines.0.lock().unwrap();
        let index = lines
            .entry(line)
            .or_insert_with(|| ColumnStops::new(tab_width));
        if index.tab_width != tab_width {
            *index = ColumnStops::new(tab_width);
        }
        index.extend(text);
        Some(read(LongLine {
            text,
            tab_width,
            stops: &index.stops,
        }))
    }
}

pub(in crate::editor) struct LongLine<'a> {
    text: RopeSlice<'a>,
    tab_width: usize,
    stops: &'a [(usize, usize)],
}

impl LongLine<'_> {
    pub(in crate::editor) fn end(&self) -> (usize, usize) {
        *self.stops.last().unwrap()
    }

    pub(in crate::editor) fn visual_column(&self, column: usize) -> usize {
        let next = self.stops.partition_point(|&(byte, _)| byte <= column);
        let (byte, visual) = self.stops[next - 1];
        if byte == column || next == self.stops.len() {
            return visual;
        }
        let chunk = Cow::<str>::from(self.text.byte_slice(byte..self.stops[next].0));
        visual_column_for_with_offset(&chunk, column - byte, self.tab_width, visual)
    }

    /// Snap to the start of a tab or wide character that spans the target.
    pub(in crate::editor) fn at_visual(&self, target: usize) -> (usize, usize) {
        let next = self.stops.partition_point(|&(_, visual)| visual <= target);
        if next == self.stops.len() {
            return self.end();
        }
        let (byte, visual) = self.stops[next - 1];
        let chunk = Cow::<str>::from(self.text.byte_slice(byte..self.stops[next].0));
        let offset = byte_column_for_with_offset(&chunk, target, self.tab_width, visual);
        (
            byte + offset,
            visual_column_for_with_offset(&chunk, offset, self.tab_width, visual),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditorPosition, EditorRange};

    #[test]
    fn columns_follow_appends_changes_to_tab_width_and_edits() {
        let mut buffer = EditorBuffer::from_text("x".repeat(5000));
        let end = |line: LongLine<'_>| line.end();
        assert_eq!(buffer.long_line_columns(0, 4, end), Some((5000, 5000)));
        buffer.append_text("\t字\nnext");
        assert_eq!(buffer.long_line_columns(0, 4, end), Some((5004, 5006)));
        assert_eq!(buffer.long_line_columns(0, 8, end), Some((5004, 5010)));
        assert_eq!(
            buffer.long_line_columns(0, 8, |line| line.at_visual(5009)),
            Some((5001, 5008))
        );
        buffer.replace_range(
            EditorRange::new(EditorPosition::new(0, 0), EditorPosition::new(0, 12)),
            "",
        );
        assert_eq!(buffer.long_line_columns(0, 8, end), Some((4992, 4994)));
    }
}
