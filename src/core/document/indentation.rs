//! Local indentation for editing, with a document-wide guess for sparse blocks.

use super::Document;
use crate::core::IndentationMode;
use crate::editor::layout::{byte_column_for, indentation_len, indentation_width};
use crate::editor::{EditorBuffer, SelectionSet};
use std::borrow::Cow;
use std::collections::HashMap;

const SAMPLE_LINES: usize = 1_000;
const SAMPLE_BYTES: usize = 64 * 1024;
const NEARBY_LINES: usize = 100;
const WIDE_OFFSET: usize = 2 * IndentationMode::DEFAULT_SPACE_WIDTH as usize;

/// Repeated Tab presses should not learn a larger step from their own edits.
#[derive(Debug, Clone)]
pub(crate) struct IndentRun {
    selection: SelectionSet,
    default: IndentationMode,
    steps: HashMap<usize, String>,
    pub(crate) repeats: usize,
}

impl IndentRun {
    pub(crate) fn inserted_step(&self, line: usize) -> Option<&str> {
        self.steps.get(&line).map(String::as_str)
    }

    pub(crate) fn step(&mut self, doc: &Document, line: usize) -> &str {
        self.steps.entry(line).or_insert_with(|| {
            doc.local_indent(line)
                .unwrap_or_else(|| doc.default_indent(self.default).into_owned())
        })
    }
}

impl Document {
    pub(crate) fn take_indent_run(&mut self, default: IndentationMode) -> Option<IndentRun> {
        self.indent_run
            .take()
            .filter(|run| run.selection == self.selection_set && run.default == default)
    }

    pub(crate) fn start_indent_run(&mut self, default: IndentationMode) -> IndentRun {
        self.take_indent_run(default).unwrap_or_else(|| IndentRun {
            selection: self.selection_set.clone(),
            default,
            steps: HashMap::new(),
            repeats: 0,
        })
    }

    pub(crate) fn remember_indent_run(&mut self, mut run: IndentRun) {
        if run.repeats > 0 {
            run.selection = self.selection_set.clone();
            self.indent_run = Some(run);
        }
    }

    /// Width in columns used for layout, selections, and the status bar.
    pub(crate) fn tab_width(&self) -> usize {
        self.decorations.settings.indent_width
    }

    /// Return whether the viewport needs new tab stops.
    pub(super) fn redetect_indentation(&mut self) -> bool {
        let previous_width = self.tab_width();
        self.detected_indentation = detect_indentation(&self.buffer);
        self.decorations.settings.indent_width = indent_width(
            self.detected_indentation.as_deref(),
            self.default_indent_width,
        );
        self.tab_width() != previous_width
    }

    fn default_indent(&self, configured: IndentationMode) -> Cow<'_, str> {
        if let Some(indent) = &self.detected_indentation {
            return Cow::Borrowed(indent);
        }
        match configured {
            IndentationMode::Tabs => Cow::Borrowed("\t"),
            IndentationMode::Spaces(width) => Cow::Owned(" ".repeat(width.into())),
        }
    }

    /// Prefer the step into a line's existing children, then the step from its
    /// parent. Use the preceding block as context for an empty line.
    fn local_indent(&self, line: usize) -> Option<String> {
        let current = self.line_indent(line)?;
        let mut previous = self.nearby_indents((0..line).rev());
        let current = if current.blank && current.column == 0 {
            previous.next().unwrap_or(current)
        } else {
            current
        };
        let next = self
            .nearby_indents(line + 1..self.buffer.line_count())
            .next();
        if let Some(child) = next
            && let Some(step) = current.step_to(&child, self.tab_width())
        {
            return Some(step);
        }

        if current.column == 0 {
            return None;
        }
        let parent = previous.find(|indent| indent.column < current.column)?;
        parent.step_to(&current, self.tab_width())
    }

    /// Shift+Tab moves to the closest enclosing column. A continuation can
    /// return to its parent without making its alignment the default step.
    pub(crate) fn unindent_width(
        &self,
        line: usize,
        column: usize,
        default: IndentationMode,
    ) -> usize {
        self.nearby_indents((0..line).rev())
            .find(|indent| indent.column < column)
            .map(|parent| column - parent.column)
            .unwrap_or_else(|| indentation_width(&self.default_indent(default), self.tab_width()))
    }

    fn nearby_indents(
        &self,
        lines: impl Iterator<Item = usize>,
    ) -> impl Iterator<Item = LineIndent<'_>> {
        lines
            .take(NEARBY_LINES)
            .filter_map(|index| self.line_indent(index))
            .filter(|indent| !indent.blank)
    }

    fn line_indent(&self, index: usize) -> Option<LineIndent<'_>> {
        let line = self.buffer.line_slice(index)?;
        let len = indentation_len(line.bytes());
        let text = Cow::<str>::from(line.byte_slice(..len));
        let first = line.get_byte(len);
        Some(LineIndent {
            column: indentation_width(&text, self.tab_width()),
            text,
            blank: first.is_none(),
            continuation: starts_continuation(first),
        })
    }
}

fn starts_continuation(first: Option<u8>) -> bool {
    matches!(first, Some(b'.' | b':' | b',' | b'+' | b'|' | b'&'))
}

struct LineIndent<'a> {
    text: Cow<'a, str>,
    column: usize,
    blank: bool,
    continuation: bool,
}

impl LineIndent<'_> {
    fn step_to(&self, child: &Self, tab_width: usize) -> Option<String> {
        if child.column <= self.column {
            return None;
        }
        let increase = child.column - self.column;
        if child.continuation && increase > tab_width * 2 {
            return None;
        }
        // A tab can straddle the parent's column when the two lines mix styles.
        let start = byte_column_for(&child.text, self.column, tab_width);
        Some(child.text[start..].to_owned())
    }
}

pub(super) fn indent_width(detected: Option<&str>, default_width: usize) -> usize {
    match detected {
        Some("\t") => IndentationMode::DEFAULT_SPACE_WIDTH.into(),
        Some(spaces) => spaces.len(),
        None => default_width,
    }
}

/// Count increases between nonblank lines. A dedent can close several blocks
/// at once, and counting absolute widths would let a long inner block win.
pub(super) fn detect_indentation(buffer: &EditorBuffer) -> Option<String> {
    let mut tab_lines = 0;
    let mut space_lines = 0;
    let mut increases = HashMap::<usize, usize>::new();
    let mut previous_spaces = 0;
    let mut remaining = SAMPLE_BYTES;

    for index in 0..buffer.line_count().min(SAMPLE_LINES) {
        let line = buffer.line_slice(index)?;
        let len = indentation_len(line.bytes().take(remaining));
        remaining -= len;
        if remaining == 0 {
            break;
        }
        if len == line.len_bytes() {
            continue;
        }
        if line.bytes().take(len).any(|b| b == b'\t') {
            if line.byte(0) == b'\t' {
                tab_lines += 1;
            }
            previous_spaces = 0;
            continue;
        }
        let spaces = len;
        let step = spaces.saturating_sub(previous_spaces);
        if step > WIDE_OFFSET && starts_continuation(line.get_byte(len)) {
            continue;
        }
        if spaces > 0 {
            space_lines += 1;
        }
        if step > 0 {
            *increases.entry(step).or_default() += 1;
        }
        previous_spaces = spaces;
    }

    if tab_lines > space_lines {
        return (tab_lines >= 2).then(|| "\t".to_owned());
    }
    if space_lines < 2 || space_lines == tab_lines {
        return None;
    }
    let (&width, &count) = increases.iter().max_by_key(|(_, count)| *count)?;
    // Wide offsets need repetition before they influence unrelated blocks.
    if count == 1 && width > WIDE_OFFSET {
        return None;
    }
    (count * 2 > increases.values().sum::<usize>()).then(|| " ".repeat(width))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indentation_uses_steps_even_when_most_lines_are_nested() {
        for width in [1, 2, 3, 4, 5, 8, 12, 300] {
            let step = " ".repeat(width);
            let text = format!(
                "root\r\n{step}branch\r\n \t \r\n{step}{step}leaf\r\n{step}{step}leaf\r\nend"
            );
            assert_eq!(
                detect_indentation(&EditorBuffer::from_text(text)),
                Some(step)
            );
        }
    }

    #[test]
    fn sparse_or_ambiguous_indentation_keeps_the_default() {
        for text in [
            "text\n\t \n    \n",
            "text\n  one offset\ntext",
            "a\n  b\nc\n    d",
            "a\n\tb\n\tc\nd\n  e\n  f",
            "a\n              b\n              c",
        ] {
            assert_eq!(
                detect_indentation(&EditorBuffer::from_text(text)),
                None,
                "{text:?}"
            );
        }
    }
}
