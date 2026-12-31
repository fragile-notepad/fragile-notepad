//! Insert a local indentation step at each caret or shift selected lines together.

use super::{
    apply_concrete_replacements, finish_text_edit, replacement_edits_for_selection_set,
    selected_lines_for_selection_set, selection_set_is_all_carets,
};
use crate::core::document::IndentRun;
use crate::core::{Document, IndentationMode};
use crate::editor::layout::{byte_column_for, indentation_len, indentation_width};
use crate::editor::{EditorPosition, EditorRange, SelectionSet, SelectionShape, line_end};

pub(in crate::app) fn indent(document: &mut Document, default: IndentationMode) -> bool {
    let before = document.selection_set().clone();
    let width = document.tab_width();
    let mut run = document.start_indent_run(default);
    let changed = if selection_set_is_all_carets(&before, &document.buffer, width) {
        let replacements =
            replacement_edits_for_selection_set(&document.buffer, &before, width, |_, position| {
                run.step(document, position.line).to_owned()
            });
        apply_concrete_replacements(document, before, replacements, false)
    } else {
        shift_lines(document, before, false, |doc, line, _| {
            Some(Step::Insert(run.step(doc, line).to_owned()))
        })
    };
    if changed {
        run.repeats += 1;
        document.remember_indent_run(run);
    }
    changed
}

pub(in crate::app) fn unindent(document: &mut Document, default: IndentationMode) -> bool {
    let before = document.selection_set().clone();
    let width = document.tab_width();
    let carets = selection_set_is_all_carets(&before, &document.buffer, width);
    if let Some(mut run) = document.take_indent_run(default) {
        // A just-inserted step may have no corresponding parent in the text.
        let changed = if carets {
            remove_caret_steps(document, &before, &run)
        } else {
            shift_lines(document, before.clone(), false, |_, line, _| {
                run.inserted_step(line).map(Step::RemoveSuffix)
            })
        };
        if changed {
            run.repeats -= 1;
            document.remember_indent_run(run);
            return true;
        }
    }
    shift_lines(document, before, carets, |doc, line, columns| {
        // An unindented heading cannot tell us how far to shift its children.
        (columns > 0).then(|| Step::RemoveColumns(doc.unindent_width(line, columns, default)))
    })
}

fn remove_caret_steps(document: &mut Document, before: &SelectionSet, run: &IndentRun) -> bool {
    let mut edits = replacement_edits_for_selection_set(
        &document.buffer,
        before,
        document.tab_width(),
        |_, _| String::new(),
    );
    for edit in &mut edits {
        let cursor = edit.range.end;
        let Some(start) = run
            .inserted_step(cursor.line)
            .and_then(|step| cursor.column.checked_sub(step.len()))
        else {
            return false;
        };
        let Some(line) = document.buffer.line_slice(cursor.line) else {
            return false;
        };
        // Shift+Tab only changes the leading whitespace, even after an inline Tab.
        if indentation_len(line.bytes().take(cursor.column)) != cursor.column {
            return false;
        }
        edit.range.start.column = start;
    }
    apply_concrete_replacements(document, before.clone(), edits, false)
}

enum Step<'a> {
    Insert(String),
    RemoveSuffix(&'a str),
    RemoveColumns(usize),
}

impl Step<'_> {
    fn write_prefix(&self, output: &mut String, prefix: &str, columns: usize, tab_width: usize) {
        match self {
            Self::Insert(step) => {
                output.push_str(prefix);
                output.push_str(step);
            }
            Self::RemoveSuffix(step) => {
                output.push_str(prefix.strip_suffix(*step).unwrap_or(prefix))
            }
            Self::RemoveColumns(remove) => {
                let target = columns.saturating_sub(*remove);
                let keep = &prefix[..byte_column_for(prefix, target, tab_width)];
                output.push_str(keep);
                // A tab can cross the parent column in a mixed block.
                let padding = target - indentation_width(keep, tab_width);
                output.extend(std::iter::repeat_n(' ', padding));
            }
        }
    }
}

struct Shift {
    line: usize,
    bytes: isize,
    columns: isize,
}

fn shift_lines<'a>(
    document: &mut Document,
    before: SelectionSet,
    independent_carets: bool,
    mut step_for: impl FnMut(&Document, usize, usize) -> Option<Step<'a>>,
) -> bool {
    let tab_width = document.tab_width();
    let lines = selected_lines_for_selection_set(document, &before, tab_width);
    let (Some(&first), Some(&last)) = (lines.first(), lines.last()) else {
        return false;
    };
    let span = EditorRange::new(
        EditorPosition::new(first, 0),
        line_end(&document.buffer, last),
    );
    let start = document.buffer.byte_offset(span.start);
    let source = document.buffer.slice_text(span);
    let mut replacement = String::with_capacity(source.len());
    let mut copied = 0;
    let mut shifts = Vec::with_capacity(lines.len());
    // Keep relative nesting within a selection. Disjoint blocks and
    // independent carets can each use a different convention.
    for block in lines.chunk_by(|a, b| !independent_carets && *a + 1 == *b) {
        let mut step = None;
        for &line in block {
            let offset = document.buffer.byte_offset(EditorPosition::new(line, 0)) - start;
            let tail = &source[offset..];
            let prefix = &tail[..indentation_len(tail.bytes())];
            let columns = indentation_width(prefix, tab_width);
            if step.is_none() {
                step = step_for(document, line, columns);
            }
            let Some(step) = &step else { continue };
            replacement.push_str(&source[copied..offset]);
            let new_start = replacement.len();
            step.write_prefix(&mut replacement, prefix, columns, tab_width);
            copied = offset + prefix.len();
            let new_prefix = &replacement[new_start..];
            shifts.push(Shift {
                line,
                bytes: new_prefix.len() as isize - prefix.len() as isize,
                columns: indentation_width(new_prefix, tab_width) as isize - columns as isize,
            });
        }
    }
    replacement.push_str(&source[copied..]);
    if replacement == source {
        return false;
    }

    let after = shifted_selection(&before, &shifts);
    let delta = document.buffer.replace_range(span, &replacement);
    document.set_selection_set(after);
    finish_text_edit(document, before, delta, false)
}

fn shifted_selection(before: &SelectionSet, shifts: &[Shift]) -> SelectionSet {
    let shift_at = |line| {
        shifts
            .binary_search_by_key(&line, |shift| shift.line)
            .ok()
            .map(|index| &shifts[index])
    };
    let mut ranges = before.ranges().to_vec();
    for range in &mut ranges {
        for position in [&mut range.anchor, &mut range.cursor] {
            if let Some(shift) = shift_at(position.line) {
                position.column = position.column.saturating_add_signed(shift.bytes);
            }
        }
        if let SelectionShape::Rectangular(rectangle) = &mut range.shape
            && let Some(shift) = shift_at(range.anchor.line)
        {
            rectangle.anchor_visual_column = rectangle
                .anchor_visual_column
                .saturating_add_signed(shift.columns);
            rectangle.cursor_visual_column = rectangle
                .cursor_visual_column
                .saturating_add_signed(shift.columns);
        }
    }
    SelectionSet::from_selection_ranges(ranges, before.main_index())
}
