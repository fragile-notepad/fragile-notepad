//! Composition of the main workbench surface and its transient overlays.

mod background;
mod tab_context_menu;
#[cfg(test)]
mod tests;

use iced::widget::{
    Column, Row, button, column, container, responsive, row, space, stack, text, tooltip,
};
use iced::{Element, Fill, Length};

use crate::core::{DiskState, Document, FindState};
use crate::message::Message;
use crate::ui::icons::hero::{self, HeroIcon, IconTone};

use super::view_model::{ChromeAnimationInfo, WorkbenchView};
use super::{
    about_dialog, dirty_close_dialog, editor, find_panel, function_list_panel, go_to_line_prompt,
    motion, raster_cache, status_bar, styles, tab_list_dialog, tabs, toolbar, window_list_dialog,
};

const FIND_PANEL_COLLAPSED_HEIGHT: f32 = 46.0;
const FIND_PANEL_EXPANDED_HEIGHT: f32 = 86.0;

pub(crate) fn view<'a>(model: WorkbenchView<'a>) -> Element<'a, Message> {
    let WorkbenchView {
        workspace,
        editor_window,
        find,
        settings,
        is_find_visible,
        is_inline_replace_visible,
        is_function_list_visible,
        function_list_query,
        chrome_animation,
        active_menu,
        active_menu_path,
        mut window_menu_state,
        dragged_tab,
        tab_drag_position,
        hovered_drop_tab,
        dirty_close_document,
        about_tab,
        rendering_debug_info,
        window_list_entries,
        window_list_query,
        tab_list_query,
        go_to_line_prompt,
        file_status,
        confirming_reload,
        path_copy_feedback,
        active_outline_state,
    } = model;
    let active_document = workspace.active_document_in(editor_window);

    let mut overlays = Vec::new();
    if let Some(document) = dirty_close_document {
        overlays.push(dirty_close_dialog::view(
            document,
            chrome_animation.dirty_close_progress,
            chrome_animation.dirty_close_interactive,
        ));
    }
    if let Some(entries) = window_list_entries {
        overlays.push(window_list_dialog::view_animated(
            entries,
            window_list_query,
            chrome_animation.selector_progress,
            chrome_animation.selector_interactive,
        ));
    } else if let Some(query) = tab_list_query {
        overlays.push(tab_list_dialog::view_animated(
            workspace,
            editor_window,
            query,
            chrome_animation.selector_progress,
            chrome_animation.selector_interactive,
        ));
    }
    if let Some(tab) = about_tab {
        overlays.push(about_dialog::view(
            tab,
            rendering_debug_info,
            chrome_animation.about_progress,
            chrome_animation.about_interactive,
        ));
    }
    if let Some(prompt) = go_to_line_prompt {
        overlays.push(go_to_line_prompt::view(
            prompt.input,
            prompt.error,
            prompt.progress,
            prompt.interactive,
        ));
    }
    if overlays.is_empty() && !cfg!(target_os = "macos") && active_menu.is_some() {
        // Only the open menu needs the window list. The tab popup is inactive.
        overlays.push(
            container(toolbar::menu_overlay(
                active_menu,
                active_menu_path,
                std::mem::take(&mut window_menu_state),
                settings,
                active_document,
            ))
            .width(Fill)
            .height(Fill)
            .into(),
        );
    }
    let interactive = overlays.is_empty();

    // These transitions are driven by App messages, outside child redraw
    // deadlines. Capture settled pixels instead of rebuilding surfaces per frame.
    let retain = [
        (chrome_animation.find_progress, is_find_visible),
        (
            chrome_animation.inline_replace_progress,
            is_inline_replace_visible,
        ),
        (
            chrome_animation.function_list_progress,
            is_function_list_visible,
        ),
        (
            chrome_animation.about_progress,
            chrome_animation.about_interactive,
        ),
        (
            chrome_animation.dirty_close_progress,
            chrome_animation.dirty_close_interactive,
        ),
        (
            chrome_animation.selector_progress,
            chrome_animation.selector_interactive,
        ),
    ]
    .into_iter()
    // Compare the target too: the first closing frame still has opacity 1,
    // and the first opening frame still has opacity 0.
    .all(|(progress, visible)| progress == if visible { 1.0 } else { 0.0 });
    let editor = if let Some(document) = active_document {
        // Wrap outside the context menu, whose child is the AdvancedEditor tree.
        let editor = editor::view_with_context_menu(document, settings, interactive);
        raster_cache::cached_editor(background::editor(editor), retain)
    } else {
        editor::empty()
    };

    // from_vec preserves the Find slot at zero height. This lets its opening
    // focus operation reach the input and keeps the editor's tree index stable.
    let mut workbench = vec![
        if cfg!(target_os = "macos") {
            space::vertical().height(0.0).width(Fill).into()
        } else {
            raster_cache::cached(toolbar::menu_bar(active_menu), retain)
        },
        raster_cache::cached(
            toolbar::tool_bar(active_document, settings, is_function_list_visible),
            retain,
        ),
        tabs::view_with_drag(
            workspace,
            editor_window,
            dragged_tab,
            hovered_drop_tab,
            tab_drag_position,
            interactive,
        ),
        disk_notice_slot(active_document, confirming_reload),
        find_panel_slot(
            find,
            is_find_visible,
            is_inline_replace_visible,
            chrome_animation,
        ),
    ];

    let editor_surface = container(editor)
        .height(Fill)
        .width(Fill)
        .style(move |theme| {
            let mut style = styles::editor_surface(theme);
            // AdvancedEditor fills its bounds; retain the fill for the empty state.
            if active_document.is_some() {
                style.background = None;
            }
            style
        });

    // Keep the editor in the same row when the panel closes. Row::from_vec
    // also keeps the filter focusable on the first frame at zero width.
    let mut main_area = vec![editor_surface.into()];
    if let Some(document) = active_document
        && (chrome_animation.function_list_rendered_visible || is_function_list_visible)
    {
        let function_list_width = function_list_panel::FUNCTION_LIST_PANEL_WIDTH
            * chrome_animation.function_list_progress.clamp(0.0, 1.0);
        main_area.push(
            container(motion::fade(
                function_list_panel::view(document, active_outline_state, function_list_query),
                chrome_animation.function_list_progress,
                styles::editor_background,
                is_function_list_visible,
            ))
            .width(Length::Fixed(function_list_width))
            .height(Fill)
            .clip(true)
            .into(),
        );
    }

    workbench.push(Row::from_vec(main_area).height(Fill).width(Fill).into());
    workbench.push(raster_cache::cached(
        status_bar::view_with_feedback(active_document, settings, file_status, path_copy_feedback),
        retain,
    ));
    let shell = container(background::shell(Column::from_vec(workbench)))
        .height(Fill)
        .width(Fill)
        .style(styles::app_shell);
    // A quiet shell needs one composite. When any child has a pending redraw
    // (caret, scrolling, or fade), draw it live and let the smaller caches help.
    let shell = raster_cache::cached_animated(shell, retain);
    // The popup owns input after every workbench child has updated, so the
    // editor cannot re-enable IME while it is open. Keep redraws uncaptured:
    // Iced removes rendered overlays when the base captures an event.
    let shell = tab_context_menu::wrap(
        shell,
        workspace,
        editor_window,
        settings,
        window_menu_state.editor_windows,
        interactive && dragged_tab.is_none(),
    );

    // Keep the same first child even without overlays. Iced stores scroll
    // offsets and input focus in the widget tree at that position.
    let base = motion::fade(shell, 1.0, styles::editor_background, interactive);
    stack![base].extend(overlays).into()
}

fn disk_notice_slot(document: Option<&Document>, confirming_reload: bool) -> Element<'_, Message> {
    // Keep the editor's widget position stable when the notice appears.
    let empty = || space::vertical().height(0.0).width(Fill).into();
    let Some(document) = document else {
        return empty();
    };
    let label = match document.disk_state {
        DiskState::Current => return empty(),
        DiskState::Missing => "File no longer on disk. You can keep editing.",
        DiskState::Changed if confirming_reload => "Discard unsaved changes and reload from disk?",
        DiskState::Changed => "File changed on disk. You can keep editing this copy.",
        DiskState::Unreadable(std::io::ErrorKind::PermissionDenied) => {
            "File access denied. You can keep editing."
        }
        DiskState::Unreadable(_) => "File unavailable on disk. You can keep editing.",
    };
    let changed = document.disk_state == DiskState::Changed;
    let confirm = changed && confirming_reload;
    let hint = if confirm {
        "Reloading replaces this copy and clears its undo history."
    } else {
        "Save As keeps this copy in another file."
    };
    let path = document
        .path
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| document.title());

    let notice = responsive(move |size| {
        let message = row![
            hero::icon(HeroIcon::ExclamationTriangle, 16, IconTone::Warning),
            tooltip(
                text(label).size(13).width(Fill),
                container(text(format!("{path}\n{hint}")).size(12))
                    .padding([8, 10])
                    .max_width(480)
                    .style(styles::utility_card),
                tooltip::Position::Bottom,
            )
            .delay(std::time::Duration::from_millis(450)),
        ]
        .spacing(8)
        .align_y(iced::Center)
        .width(Fill);
        let actions = disk_notice_actions(document, confirm);

        if changed && size.width < 360.0 {
            Element::from(column![message, actions].spacing(4).align_x(iced::Right))
        } else {
            row![message, actions]
                .spacing(8)
                .align_y(iced::Center)
                .width(Fill)
                .into()
        }
    })
    .height(Length::Shrink);
    container(notice)
        .padding([4, 10])
        .width(Fill)
        .style(styles::file_notice)
        .into()
}

fn disk_notice_actions(document: &Document, confirm: bool) -> Row<'static, Message> {
    let action = |label: &'static str, message| {
        button(super::controls::centered_button_label(label, 12))
            .padding([3, 9])
            .style(styles::icon_button)
            .on_press_maybe(document.has_complete_text_index().then_some(message))
    };
    if confirm {
        row![
            action("Cancel", Message::CancelReload(document.id)),
            action("Discard", Message::DiscardAndReload(document.id))
                .style(styles::danger_command_button),
        ]
    } else {
        row![
            (document.disk_state == DiskState::Changed)
                .then(|| action("Reload from disk", Message::ReloadFromDisk)),
            action("Save As", Message::SaveFileAs),
        ]
    }
    .spacing(8)
}

fn find_panel_slot(
    find: &FindState,
    visible: bool,
    replace_visible: bool,
    animation: ChromeAnimationInfo,
) -> Element<'_, Message> {
    if !visible && !animation.find_rendered_visible {
        return space::vertical().height(0.0).width(Fill).into();
    }
    container(motion::fade(
        find_panel::view(
            find,
            replace_visible,
            animation.inline_replace_rendered_visible,
            animation.inline_replace_progress,
        ),
        animation.find_progress,
        styles::utility_bar_background,
        visible,
    ))
    .height(Length::Fixed(animated_find_height(animation)))
    .width(Fill)
    .clip(true)
    .into()
}

fn animated_find_height(animation: ChromeAnimationInfo) -> f32 {
    let find_progress = animation.find_progress.clamp(0.0, 1.0);
    let replace_progress = animation.inline_replace_progress.clamp(0.0, 1.0);
    let expanded_height = FIND_PANEL_COLLAPSED_HEIGHT
        + ((FIND_PANEL_EXPANDED_HEIGHT - FIND_PANEL_COLLAPSED_HEIGHT) * replace_progress);

    expanded_height * find_progress
}
