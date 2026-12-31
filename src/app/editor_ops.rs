use crate::editor::layout::visual_column_for;
use crate::editor::{
    CaretMotion, EditDelta, EditTransaction, EditorBuffer, EditorPosition, EditorRange,
    EditorSelection, ProjectedSelectionLine, SelectionRange, SelectionSet, line_end,
    next_grapheme_position, previous_grapheme_position,
};
use crate::message::ClipboardMode;

pub(super) mod folds;
mod indentation;
pub(super) mod navigation;

pub(super) use indentation::{indent, unindent};

#[derive(Debug, Clone)]
struct ConcreteReplacement {
    range: EditorRange,
    replacement: String,
    source_index: usize,
    main_preferred: bool,
}

pub(super) fn selected_text(document: &crate::core::Document, tab_width: usize) -> Option<String> {
    let newline = document_line_ending(document);
    let mut chunks = Vec::new();
    for selection in document.selection_set().ranges() {
        if selection.is_rectangular() {
            let lines = selection.projected_lines(&document.buffer, tab_width);
            if lines.iter().any(|line| !line.range().is_empty()) {
                chunks.push(
                    lines
                        .into_iter()
                        .map(|line| document.buffer.slice_text(line.range()))
                        .collect::<Vec<_>>()
                        .join(&newline),
                );
            }
        } else {
            let range = document.buffer.clamp_range(selection.range());
            if !range.is_empty() {
                chunks.push(document.buffer.slice_text(range));
            }
        }
    }

    (!chunks.is_empty()).then(|| chunks.join(&newline))
}

pub(super) fn line_span_text(document: &crate::core::Document, tab_width: usize) -> Option<String> {
    let newline = document_line_ending(document);
    let lines = selected_lines_for_selection_set(document, document.selection_set(), tab_width);
    let mut text = String::new();
    for line in lines {
        let position = EditorPosition::new(line, 0);
        let Some(range) =
            selected_touched_line_range(&document.buffer, EditorSelection::new(position, position))
        else {
            continue;
        };
        if !text.is_empty() && !text.ends_with(['\r', '\n']) {
            text.push_str(&newline);
        }
        text.push_str(&document.buffer.slice_text(range));
    }
    (!text.is_empty()).then_some(text)
}

pub(super) fn replace_selection(
    document: &mut crate::core::Document,
    replacement: &str,
    allow_grouping: bool,
    tab_width: usize,
) -> bool {
    let before_selection_set = document.selection_set().clone();
    let replacements = replacement_edits_for_selection_set(
        &document.buffer,
        &before_selection_set,
        tab_width,
        |_, _| replacement.to_owned(),
    );

    apply_concrete_replacements(document, before_selection_set, replacements, allow_grouping)
}

pub(super) fn replace_ranges_for_search(
    document: &mut crate::core::Document,
    ranges: Vec<(EditorRange, String)>,
) -> bool {
    let before = document.selection_set().clone();
    let replacements = ranges
        .into_iter()
        .enumerate()
        .map(|(source_index, (range, replacement))| ConcreteReplacement {
            range,
            replacement,
            source_index,
            main_preferred: source_index == 0,
        })
        .collect();
    apply_concrete_replacements_with_policy(document, before, replacements, false, true)
}

pub(super) fn move_selection(
    document: &mut crate::core::Document,
    source: &SelectionSet,
    target: EditorPosition,
    tab_width: usize,
) -> bool {
    if !document.has_complete_text_index() || document.selection_set() != source {
        return false;
    }

    let mut ranges = Vec::new();
    for selection in source.ranges() {
        if selection.is_rectangular() {
            ranges.extend(
                selection
                    .projected_lines(&document.buffer, tab_width)
                    .into_iter()
                    .map(|line| line.range()),
            );
        } else {
            ranges.push(selection.range());
        }
    }
    ranges = ranges
        .into_iter()
        .map(|range| document.buffer.clamp_range(range))
        .filter(|range| !range.is_empty())
        .collect();
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<EditorRange> = Vec::new();
    for range in ranges {
        if let Some(previous) = merged.last_mut()
            && range.start < previous.end
        {
            previous.end = previous.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    let (Some(first), Some(last)) = (merged.first(), merged.last()) else {
        return false;
    };
    let target = document.buffer.clamp_position(target);
    if merged
        .iter()
        .any(|range| range.start <= target && target <= range.end)
    {
        return false;
    }

    // Replace only the span between the source and destination. The move is one
    // history transaction, including restoration of the original selection set.
    let span = EditorRange::new(first.start.min(target), last.end.max(target));
    let start_offset = document.buffer.byte_offset(span.start);
    let target_offset = document.buffer.byte_offset(target) - start_offset;
    let original = document.buffer.slice_text(span);
    let mut remaining = String::with_capacity(original.len());
    let mut moved = Vec::new();
    let mut copied_until = 0;
    let mut removed_before_target = 0;
    for range in merged {
        let start = document.buffer.byte_offset(range.start) - start_offset;
        let end = document.buffer.byte_offset(range.end) - start_offset;
        remaining.push_str(&original[copied_until..start]);
        moved.push(&original[start..end]);
        if end <= target_offset {
            removed_before_target += end - start;
        }
        copied_until = end;
    }
    remaining.push_str(&original[copied_until..]);
    let moved = moved.join(&document_line_ending(document));
    let insertion = target_offset - removed_before_target;
    remaining.insert_str(insertion, &moved);
    if remaining == original {
        return false;
    }
    let replacement = EditorBuffer::from_text(remaining.clone());
    let (Some(anchor), Some(cursor)) = (
        position_in_replacement_span(span.start, &replacement, insertion),
        position_in_replacement_span(span.start, &replacement, insertion + moved.len()),
    ) else {
        return false;
    };
    let delta = document.buffer.replace_range(span, &remaining);
    let last_changed_line = delta.before_range.end.line.max(delta.after_range.end.line);
    document.set_main_selection(EditorSelection::new(anchor, cursor));
    document.preferred_vertical_column = None;
    document.clear_caret_row_affinity();
    document.history.record_with_selection_sets(
        EditTransaction {
            delta,
            before_selection: source.main(),
            after_selection: document.main_selection(),
        },
        source.clone(),
        document.selection_set().clone(),
    );
    document.refresh_text_lines(span.start.line, last_changed_line);
    true
}

fn replace_document_range(
    document: &mut crate::core::Document,
    range: EditorRange,
    replacement: &str,
    after_selection: EditorSelection,
) -> bool {
    let before_selection_set = document.selection_set().clone();
    let range = document.buffer.clamp_range(range);
    let delta = document.buffer.replace_range(range, replacement);

    if let Some(line_ending) = crate::core::document::detect_line_ending(replacement) {
        document.line_ending = Some(line_ending);
    }

    document.set_main_selection(after_selection);
    finish_text_edit(document, before_selection_set, delta, false)
}

pub(super) fn duplicate_line(document: &mut crate::core::Document) -> bool {
    let before_selection_set = document.selection_set().clone();
    let before_selection = before_selection_set.main();
    let Some(range) = selected_touched_line_range(&document.buffer, before_selection) else {
        return false;
    };

    let insert_position = range.end;
    let end_offset = document.buffer.byte_offset(range.end);
    let copied_text = document.buffer.slice_text(range);

    let line_ending = document
        .line_ending
        .map(|ending| ending.as_str())
        .unwrap_or("\n");
    let needs_leading_line_ending =
        end_offset == document.buffer.len_bytes() && !copied_text.ends_with(['\r', '\n']);
    let mut insertion = String::with_capacity(copied_text.len() + line_ending.len());

    if needs_leading_line_ending {
        insertion.push_str(line_ending);
    }
    insertion.push_str(&copied_text);

    let insert_range = EditorRange::new(insert_position, insert_position);
    let delta = document.buffer.replace_range(insert_range, &insertion);
    let last_changed_line = delta.before_range.end.line.max(delta.after_range.end.line);

    if let Some(line_ending) = crate::core::document::detect_line_ending(&insertion) {
        document.line_ending = Some(line_ending);
    }

    let duplicate_start_offset = end_offset
        + if needs_leading_line_ending {
            line_ending.len()
        } else {
            0
        };
    let duplicate_end_offset = end_offset + insertion.len();
    let Some(duplicate_start) = document
        .buffer
        .position_for_byte_offset(duplicate_start_offset)
    else {
        return false;
    };
    let Some(duplicate_end) = document
        .buffer
        .position_for_byte_offset(duplicate_end_offset)
    else {
        return false;
    };

    document.set_main_selection(EditorSelection::new(duplicate_start, duplicate_end));
    document.preferred_vertical_column = None;

    if delta.before_text == delta.after_text {
        return false;
    }

    document.history.record(EditTransaction {
        delta,
        before_selection,
        after_selection: document.main_selection(),
    });
    document.refresh_text_lines(insert_position.line, last_changed_line);
    true
}

pub(super) fn delete_line(document: &mut crate::core::Document) -> bool {
    let before = document.selection_set().clone();
    let mut replacements = before
        .ranges()
        .iter()
        .enumerate()
        .filter_map(|(source_index, selection)| {
            Some(ConcreteReplacement {
                range: selected_touched_line_range(&document.buffer, *selection)?,
                replacement: String::new(),
                source_index,
                main_preferred: source_index == before.main_index(),
            })
        })
        .collect::<Vec<_>>();
    replacements.sort_by_key(|replacement| (replacement.range.start, replacement.range.end));

    // Adjacent and overlapping selections delete each touched line once and
    // leave one caret at the start of each removed span.
    let mut spans: Vec<ConcreteReplacement> = Vec::new();
    for replacement in replacements {
        if let Some(previous) = spans.last_mut()
            && replacement.range.start <= previous.range.end
        {
            previous.range.end = previous.range.end.max(replacement.range.end);
            if replacement.main_preferred {
                previous.source_index = replacement.source_index;
                previous.main_preferred = true;
            }
        } else {
            spans.push(replacement);
        }
    }

    apply_concrete_replacements(document, before, spans, false)
}

pub(super) fn uppercase_selection(document: &mut crate::core::Document, tab_width: usize) -> bool {
    transform_selected_text(document, tab_width, |text| text.to_uppercase())
}

pub(super) fn lowercase_selection(document: &mut crate::core::Document, tab_width: usize) -> bool {
    transform_selected_text(document, tab_width, |text| text.to_lowercase())
}

fn transform_selected_text(
    document: &mut crate::core::Document,
    tab_width: usize,
    transform: impl Fn(&str) -> String,
) -> bool {
    let before_selection_set = document.selection_set().clone();

    if selection_set_is_all_carets(&before_selection_set, &document.buffer, tab_width) {
        return false;
    }

    let mut replacements = Vec::new();
    for (source_index, line) in concrete_selected_lines(document, &before_selection_set, tab_width)
        .into_iter()
        .enumerate()
    {
        let range = document.buffer.clamp_range(line.range());
        if range.is_empty() {
            continue;
        }

        let before = document.buffer.slice_text(range);
        let replacement = transform(&before);
        if replacement == before {
            continue;
        }

        replacements.push(ConcreteReplacement {
            range,
            replacement,
            source_index,
            main_preferred: line.selection() == before_selection_set.main(),
        });
    }

    apply_concrete_replacements(document, before_selection_set, replacements, false)
}

pub(super) fn trim_trailing_spaces(document: &mut crate::core::Document, tab_width: usize) -> bool {
    let before_selection_set = document.selection_set().clone();
    let lines = selected_lines_for_selection_set(document, &before_selection_set, tab_width);
    let mut replacements = Vec::new();

    for (source_index, line) in lines.into_iter().enumerate() {
        let Some(text) = document.buffer.line(line) else {
            continue;
        };
        let trimmed = text.trim_end_matches(is_ascii_space_or_tab);
        if trimmed.len() == text.len() {
            continue;
        }

        replacements.push(ConcreteReplacement {
            range: EditorRange::new(
                EditorPosition::new(line, trimmed.len()),
                EditorPosition::new(line, text.len()),
            ),
            replacement: String::new(),
            source_index,
            main_preferred: line == before_selection_set.main().cursor.line,
        });
    }

    apply_concrete_replacements(document, before_selection_set, replacements, false)
}

pub(super) fn join_lines(document: &mut crate::core::Document) -> bool {
    let selection = document.main_selection();
    let (first_line, last_line) = if selection.is_caret() {
        let line = document.buffer.clamp_position(selection.cursor).line;
        if line + 1 >= document.buffer.line_count() {
            return false;
        }

        (line, line + 1)
    } else {
        let Some((first_line, last_line)) = selected_line_span(&document.buffer, selection) else {
            return false;
        };

        (first_line, last_line)
    };

    if first_line >= last_line {
        return false;
    }

    let replacement = joined_line_text(&document.buffer, first_line, last_line);
    let range = EditorRange::new(
        EditorPosition::new(first_line, 0),
        line_end(&document.buffer, last_line),
    );
    let after = EditorPosition::new(first_line, replacement.len());

    replace_document_range(
        document,
        range,
        &replacement,
        EditorSelection::new(after, after),
    )
}

pub(super) fn replace_selection_for_search(
    document: &mut crate::core::Document,
    replacement: &str,
) -> bool {
    replace_selection(document, replacement, false, document.tab_width())
}

pub(super) fn backspace(document: &mut crate::core::Document, tab_width: usize) -> bool {
    if !selection_set_is_all_carets(document.selection_set(), &document.buffer, tab_width) {
        return replace_selection(document, "", false, tab_width);
    }

    let before_selection_set = document.selection_set().clone();
    let mut replacements = Vec::new();

    for (source_index, line) in concrete_selected_lines(document, &before_selection_set, tab_width)
        .into_iter()
        .enumerate()
    {
        let cursor = line.start;
        let Some(start) = previous_grapheme_position(&document.buffer, cursor) else {
            continue;
        };

        replacements.push(ConcreteReplacement {
            range: EditorRange::new(start, cursor),
            replacement: String::new(),
            source_index,
            main_preferred: cursor == before_selection_set.main().cursor,
        });
    }

    apply_concrete_replacements(document, before_selection_set, replacements, false)
}

pub(super) fn delete(document: &mut crate::core::Document, tab_width: usize) -> bool {
    if !selection_set_is_all_carets(document.selection_set(), &document.buffer, tab_width) {
        return replace_selection(document, "", false, tab_width);
    }

    let before_selection_set = document.selection_set().clone();
    let mut replacements = Vec::new();

    for (source_index, line) in concrete_selected_lines(document, &before_selection_set, tab_width)
        .into_iter()
        .enumerate()
    {
        let cursor = line.start;
        let Some(end) = next_grapheme_position(&document.buffer, cursor) else {
            continue;
        };

        replacements.push(ConcreteReplacement {
            range: EditorRange::new(cursor, end),
            replacement: String::new(),
            source_index,
            main_preferred: cursor == before_selection_set.main().cursor,
        });
    }

    apply_concrete_replacements(document, before_selection_set, replacements, false)
}

fn selected_line_span(buffer: &EditorBuffer, selection: EditorSelection) -> Option<(usize, usize)> {
    if selection.is_caret() {
        let line = buffer.clamp_position(selection.cursor).line;
        return Some((line, line));
    }

    let range = buffer.clamp_range(selection.range());
    let first_line = range.start.line;
    let last_line = if range.end.column == 0 {
        range.end.line.saturating_sub(1)
    } else {
        range.end.line
    };

    (first_line <= last_line).then_some((first_line, last_line))
}

fn selected_lines_for_selection_set(
    document: &crate::core::Document,
    selection_set: &SelectionSet,
    tab_width: usize,
) -> Vec<usize> {
    let mut lines = Vec::new();
    for selection in selection_set.ranges() {
        if selection.is_rectangular() {
            lines.extend(
                selection
                    .projected_lines(&document.buffer, tab_width)
                    .into_iter()
                    .map(|line| line.line),
            );
        } else {
            let Some((first_line, last_line)) =
                selected_line_span(&document.buffer, selection.selection())
            else {
                continue;
            };

            lines.extend(first_line..=last_line);
        }
    }

    lines.sort_unstable();
    lines.dedup();
    lines
}

fn selected_touched_line_range(
    buffer: &EditorBuffer,
    selection: impl Into<SelectionRange>,
) -> Option<EditorRange> {
    let selection = selection.into();
    let (first_line, last_line) = if selection.is_rectangular() {
        let range = buffer.clamp_range(selection.range());
        (range.start.line, range.end.line)
    } else {
        selected_line_span(buffer, selection.selection())?
    };
    let end = if last_line + 1 < buffer.line_count() {
        EditorPosition::new(last_line + 1, 0)
    } else {
        line_end(buffer, last_line)
    };

    Some(EditorRange::new(EditorPosition::new(first_line, 0), end))
}

fn document_line_ending(document: &crate::core::Document) -> String {
    document
        .line_ending
        .map(|ending| ending.as_str())
        .unwrap_or("\n")
        .to_owned()
}

fn joined_line_text(buffer: &EditorBuffer, first_line: usize, last_line: usize) -> String {
    let mut lines = Vec::new();

    for line in first_line..=last_line {
        let text = buffer.line(line).unwrap_or_default();
        let text = if line == first_line {
            text.trim_end_matches(is_ascii_space_or_tab)
        } else if line == last_line {
            text.trim_start_matches(is_ascii_space_or_tab)
        } else {
            text.trim_matches(is_ascii_space_or_tab)
        };

        lines.push(text.to_owned());
    }

    lines.join(" ")
}

fn is_ascii_space_or_tab(ch: char) -> bool {
    matches!(ch, ' ' | '\t')
}

fn concrete_selected_lines(
    document: &crate::core::Document,
    selection_set: &SelectionSet,
    tab_width: usize,
) -> Vec<ProjectedSelectionLine> {
    let mut lines = selection_set.projected_lines(&document.buffer, tab_width);
    lines.sort_by_key(|line| {
        (
            document.buffer.byte_offset(line.start),
            document.buffer.byte_offset(line.end),
        )
    });
    lines
}

fn concrete_ranges(
    selection: &SelectionRange,
    buffer: &EditorBuffer,
    tab_width: usize,
) -> Vec<EditorRange> {
    if selection.is_rectangular() {
        selection
            .projected_lines(buffer, tab_width)
            .into_iter()
            .map(|line| buffer.clamp_range(line.range()))
            .collect()
    } else {
        vec![buffer.clamp_range(selection.range())]
    }
}

pub(super) fn selection_set_is_all_carets(
    selection_set: &SelectionSet,
    buffer: &EditorBuffer,
    tab_width: usize,
) -> bool {
    selection_set
        .ranges()
        .iter()
        .flat_map(|selection| concrete_ranges(selection, buffer, tab_width))
        .all(|range| range.is_empty())
}

pub(super) fn add_adjacent_caret(document: &mut crate::core::Document, motion: CaretMotion) {
    let before = document.selection_set().clone();
    let main = before.main_range();
    let target = navigation::move_document_position(document, main.cursor, motion);
    let target = document.buffer.clamp_position(target);

    if target == main.cursor {
        return;
    }

    let mut ranges = before.ranges().to_vec();
    ranges.push(SelectionRange::new(target, target));
    document.set_selection_set(SelectionSet::from_selection_ranges(
        ranges,
        before.main_index(),
    ));
    document.preferred_vertical_column = None;
}

pub(super) fn split_selection_into_lines(document: &mut crate::core::Document, tab_width: usize) {
    let projected = document
        .selection_set()
        .projected_lines(&document.buffer, tab_width);
    let mut ranges = Vec::new();
    let mut main = 0;

    for line in projected {
        if line.selection() == document.selection_set().main() {
            main = ranges.len();
        }
        ranges.push(line.selection());
    }

    if !ranges.is_empty() {
        document.set_selection_set(SelectionSet::from_ranges(ranges, main));
        document.preferred_vertical_column = None;
    }
}

pub(super) fn convert_selection_to_rectangle(
    document: &mut crate::core::Document,
    tab_width: usize,
) {
    let selection = document.selection_set().main_range();
    let range = document.buffer.clamp_range(selection.range());

    if range.is_empty() {
        return;
    }

    let start_text = document.buffer.line(range.start.line).unwrap_or_default();
    let end_text = document.buffer.line(range.end.line).unwrap_or_default();
    let start_visual_column = visual_column_for(&start_text, range.start.column, tab_width);
    let end_visual_column = visual_column_for(&end_text, range.end.column, tab_width);
    let rectangular = SelectionRange::rectangular(
        range.start,
        range.end,
        start_visual_column,
        end_visual_column,
    );

    document.set_selection_set(SelectionSet::from(rectangular));
    document.preferred_vertical_column = None;
}

fn replacement_edits_for_selection_set(
    buffer: &EditorBuffer,
    selection_set: &SelectionSet,
    tab_width: usize,
    mut replacement_for_line: impl FnMut(usize, EditorPosition) -> String,
) -> Vec<ConcreteReplacement> {
    let mut edits = Vec::new();
    for (selection_index, selection) in selection_set.ranges().iter().enumerate() {
        for range in concrete_ranges(selection, buffer, tab_width) {
            let source_index = edits.len();
            edits.push(ConcreteReplacement {
                range,
                replacement: replacement_for_line(source_index, range.start),
                source_index,
                main_preferred: selection_index == selection_set.main_index(),
            });
        }
    }
    edits
}

pub(super) fn paste_clipboard_mode(
    document: &crate::core::Document,
    tab_width: usize,
) -> ClipboardMode {
    if document
        .selection_set()
        .ranges()
        .iter()
        .any(|selection| selection.is_rectangular())
    {
        return ClipboardMode::Rectangular {
            line_count: document
                .selection_set()
                .projected_lines(&document.buffer, tab_width)
                .len(),
        };
    }

    ClipboardMode::Linear
}

pub(super) fn paste_selection(
    document: &mut crate::core::Document,
    clipboard_mode: ClipboardMode,
    text: &str,
    tab_width: usize,
) -> bool {
    match clipboard_mode {
        ClipboardMode::Rectangular { line_count } => {
            let before_selection_set = document.selection_set().clone();
            let lines = clipboard_lines(text);
            let target_count = before_selection_set
                .projected_lines(&document.buffer, tab_width)
                .len();

            if !lines.is_empty() && lines.len() == line_count && lines.len() == target_count {
                let replacements = replacement_edits_for_selection_set(
                    &document.buffer,
                    &before_selection_set,
                    tab_width,
                    |index, _| lines.get(index).cloned().unwrap_or_default(),
                );

                return apply_concrete_replacements(
                    document,
                    before_selection_set,
                    replacements,
                    false,
                );
            }

            replace_selection(document, text, false, tab_width)
        }
        ClipboardMode::Linear => replace_selection(document, text, false, tab_width),
    }
}

fn clipboard_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                lines.push(text[start..index].to_owned());
                index += if bytes.get(index + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = index;
            }
            b'\n' => {
                lines.push(text[start..index].to_owned());
                index += if bytes.get(index + 1) == Some(&b'\r') {
                    2
                } else {
                    1
                };
                start = index;
            }
            _ => index += 1,
        }
    }

    if start < text.len() || text.ends_with(['\r', '\n']) {
        lines.push(text[start..].to_owned());
    }

    lines
}

fn apply_concrete_replacements(
    document: &mut crate::core::Document,
    before_selection_set: SelectionSet,
    replacements: Vec<ConcreteReplacement>,
    allow_grouping: bool,
) -> bool {
    apply_concrete_replacements_with_policy(
        document,
        before_selection_set,
        replacements,
        allow_grouping,
        false,
    )
}

fn apply_concrete_replacements_with_policy(
    document: &mut crate::core::Document,
    before_selection_set: SelectionSet,
    mut replacements: Vec<ConcreteReplacement>,
    allow_grouping: bool,
    single_caret_after: bool,
) -> bool {
    for replacement in &mut replacements {
        replacement.range = document.buffer.clamp_range(replacement.range);
    }

    replacements.sort_by_key(|replacement| {
        (
            document.buffer.byte_offset(replacement.range.start),
            document.buffer.byte_offset(replacement.range.end),
            replacement.source_index,
        )
    });
    replacements.dedup_by(|a, b| a.range == b.range && a.replacement == b.replacement);

    let Some((first, rest)) = replacements.split_first() else {
        return false;
    };
    let last = rest.last().unwrap_or(first);

    let span = EditorRange::new(first.range.start, last.range.end);
    let span_start_offset = document.buffer.byte_offset(span.start);
    let span_text = document.buffer.slice_text(span);

    let replacement_offsets = replacements
        .iter()
        .map(|replacement| {
            (
                document.buffer.byte_offset(replacement.range.start) - span_start_offset,
                document.buffer.byte_offset(replacement.range.end) - span_start_offset,
            )
        })
        .collect::<Vec<_>>();
    let mut replacement_text = String::with_capacity(span_text.len());
    let mut copied_until = 0;
    for (replacement, (start, end)) in replacements.iter().zip(replacement_offsets.iter()) {
        if *start < copied_until {
            return false;
        }
        replacement_text.push_str(&span_text[copied_until..*start]);
        replacement_text.push_str(&replacement.replacement);
        copied_until = *end;
    }
    replacement_text.push_str(&span_text[copied_until..]);

    let replacement_buffer = EditorBuffer::from_text(replacement_text.clone());

    let mut cumulative_delta = 0isize;
    let mut after_ranges_by_source = Vec::with_capacity(replacements.len());

    for (replacement, (start, end)) in replacements.iter().zip(replacement_offsets.iter()) {
        if single_caret_after && !after_ranges_by_source.is_empty() {
            break;
        }
        let original_len = end.saturating_sub(*start);
        let final_start = start.saturating_add_signed(cumulative_delta);
        let final_end = final_start + replacement.replacement.len();
        cumulative_delta += replacement.replacement.len() as isize - original_len as isize;
        let Some(after_position) =
            position_in_replacement_span(span.start, &replacement_buffer, final_end)
        else {
            continue;
        };

        after_ranges_by_source.push((
            replacement.source_index,
            replacement.main_preferred,
            EditorSelection::new(after_position, after_position),
        ));
    }

    let delta = document.buffer.replace_range(span, &replacement_text);

    if let Some(line_ending) = crate::core::document::detect_line_ending(&replacement_text) {
        document.line_ending = Some(line_ending);
    }

    let after_selection_set = after_selection_set_for_replacements(
        document,
        &after_ranges_by_source,
        before_selection_set.main_index(),
    );
    if single_caret_after {
        document.set_main_selection(
            after_ranges_by_source
                .first()
                .map(|(_, _, selection)| *selection)
                .unwrap_or(after_selection_set.main()),
        );
    } else {
        document.set_selection_set(after_selection_set);
    }
    finish_text_edit(document, before_selection_set, delta, allow_grouping)
}

/// Record an applied edit after the caller has positioned the selections.
fn finish_text_edit(
    document: &mut crate::core::Document,
    before_selection_set: SelectionSet,
    delta: EditDelta,
    allow_grouping: bool,
) -> bool {
    document.preferred_vertical_column = None;

    if delta.before_text == delta.after_text {
        return false;
    }

    let first_changed_line = delta.before_range.start.line;
    let last_changed_line = delta.before_range.end.line.max(delta.after_range.end.line);
    let transaction = EditTransaction {
        delta,
        before_selection: before_selection_set.main(),
        after_selection: document.main_selection(),
    };

    if allow_grouping
        && before_selection_set.is_single()
        && document.selection_set().is_single()
        && before_selection_set.main().is_caret()
    {
        document.history.record_with_grouping(transaction);
    } else {
        document.history.record_with_selection_sets(
            transaction,
            before_selection_set,
            document.selection_set().clone(),
        );
    }

    document.refresh_text_lines(first_changed_line, last_changed_line);
    true
}

fn position_in_replacement_span(
    span_start: EditorPosition,
    replacement: &EditorBuffer,
    byte_offset: usize,
) -> Option<EditorPosition> {
    let relative = replacement.position_for_byte_offset(byte_offset)?;
    Some(if relative.line == 0 {
        EditorPosition::new(span_start.line, span_start.column + relative.column)
    } else {
        EditorPosition::new(span_start.line + relative.line, relative.column)
    })
}

fn after_selection_set_for_replacements(
    document: &crate::core::Document,
    after_ranges_by_source: &[(usize, bool, EditorSelection)],
    before_main: usize,
) -> SelectionSet {
    let mut ordered = after_ranges_by_source.to_vec();
    ordered.sort_by_key(|(source_index, _, _)| *source_index);

    let mut selections = Vec::new();
    let mut main = 0;

    for (index, (source_index, main_preferred, selection)) in ordered.iter().enumerate() {
        if *main_preferred || *source_index == before_main {
            main = index;
        }
        selections.push(*selection);
    }

    SelectionSet::from_ranges(selections, main).clamped(&document.buffer)
}
