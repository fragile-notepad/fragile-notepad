//! Editor preferences and their XML format.

use iced::highlighter;
use iced::widget::text_editor::LineEnding;

use crate::core::encoding::TextEncoding;
use crate::core::shortcuts::{KeyBinding, ShortcutCommand, ShortcutMap};
use crate::editor::DecorationSettings;

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceMode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareAccelerationMode {
    Off,
    Lazy,
    Diagnostic,
}

impl HardwareAccelerationMode {
    pub const ALL: &'static [Self] = &[Self::Lazy, Self::Off, Self::Diagnostic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Software only",
            Self::Lazy => "Hybrid rendering",
            Self::Diagnostic => "Hardware diagnostic",
        }
    }
}

/// Tabs use the default width for display and folds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentationMode {
    Tabs,
    Spaces(u8),
}

impl IndentationMode {
    pub const DEFAULT_SPACE_WIDTH: u8 = 4;

    pub const fn spaces(width: u8) -> Self {
        Self::Spaces(width)
    }

    pub const fn width(self) -> u8 {
        match self {
            Self::Tabs => Self::DEFAULT_SPACE_WIDTH,
            Self::Spaces(width) => width,
        }
    }
}

/// Preview lengths count Unicode scalar values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchResultSettings {
    pub result_limit: usize,
    pub preview_chars: usize,
    pub context_before: usize,
}

impl SearchResultSettings {
    pub const DEFAULT_RESULT_LIMIT: usize = 500;
    pub const MIN_RESULT_LIMIT: usize = 1;
    pub const MAX_RESULT_LIMIT: usize = 10_000;
    pub const DEFAULT_PREVIEW_CHARS: usize = 160;
    pub const MIN_PREVIEW_CHARS: usize = 1;
    pub const MAX_PREVIEW_CHARS: usize = 2_000;
    pub const DEFAULT_CONTEXT_BEFORE: usize = 40;

    /// Leaves room for a match character after the leading context.
    pub fn normalized(self) -> Self {
        let preview_chars = self
            .preview_chars
            .clamp(Self::MIN_PREVIEW_CHARS, Self::MAX_PREVIEW_CHARS);
        Self {
            result_limit: self
                .result_limit
                .clamp(Self::MIN_RESULT_LIMIT, Self::MAX_RESULT_LIMIT),
            preview_chars,
            context_before: self.context_before.min(preview_chars - 1),
        }
    }
}

impl Default for SearchResultSettings {
    fn default() -> Self {
        Self {
            result_limit: Self::DEFAULT_RESULT_LIMIT,
            preview_chars: Self::DEFAULT_PREVIEW_CHARS,
            context_before: Self::DEFAULT_CONTEXT_BEFORE,
        }
    }
}

/// Preferences shared by all editor windows.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorSettings {
    pub word_wrap: bool,
    /// Maximum wrap width in columns; `None` lets the viewport width decide.
    pub wrap_column_limit: Option<usize>,
    pub auto_save: bool,
    pub exit_on_last_window_close: bool,
    pub new_file_encoding: TextEncoding,
    pub new_file_line_ending: LineEnding,
    pub detect_language_on_paste: bool,
    pub recent_file_limit: usize,
    pub zoom: f32,
    pub scroll_speed: f32,
    pub smooth_scrolling: bool,
    pub search_results: SearchResultSettings,
    pub indentation: IndentationMode,
    pub appearance: AppearanceMode,
    pub hardware_acceleration: HardwareAccelerationMode,
    /// Maximum frames per second while a window changes.
    pub max_fps: u32,
    /// Synchronizes presentation with the display's refresh rate.
    pub vsync: bool,
    pub syntax_theme: highlighter::Theme,
    pub decorations: DecorationSettings,
    pub shortcuts: ShortcutMap,
    pub open_history: Vec<PathBuf>,
}

impl EditorSettings {
    pub const DEFAULT_NEW_FILE_LINE_ENDING: LineEnding = if cfg!(windows) {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    };
    pub const DEFAULT_RECENT_FILE_LIMIT: usize = 16;
    pub const MIN_RECENT_FILE_LIMIT: usize = 0;
    pub const MAX_RECENT_FILE_LIMIT: usize = 100;
    pub const MAX_OPEN_HISTORY: usize = Self::DEFAULT_RECENT_FILE_LIMIT;
    pub const DEFAULT_ZOOM: f32 = 1.0;
    pub const MIN_ZOOM: f32 = 0.5;
    pub const MAX_ZOOM: f32 = 3.0;
    pub const ZOOM_STEP: f32 = 0.1;
    pub const DEFAULT_SCROLL_SPEED: f32 = 1.5;
    pub const MIN_SCROLL_SPEED: f32 = 0.25;
    pub const MAX_SCROLL_SPEED: f32 = 4.0;
    pub const SCROLL_SPEED_STEP: f32 = 0.25;
    pub const DEFAULT_WRAP_COLUMN: usize = 100;
    pub const MIN_WRAP_COLUMN: usize = 1;
    pub const MAX_WRAP_COLUMN: usize = 1000;
    pub const DEFAULT_MAX_FPS: u32 = 120;
    pub const MIN_FPS: u32 = 1;
    pub const MAX_FPS: u32 = 1000;

    pub fn set_max_fps(&mut self, max_fps: u32) {
        self.max_fps = max_fps.clamp(Self::MIN_FPS, Self::MAX_FPS);
    }

    pub fn valid_wrap_column(columns: usize) -> bool {
        (Self::MIN_WRAP_COLUMN..=Self::MAX_WRAP_COLUMN).contains(&columns)
    }

    /// Ignores non-finite values; clamps to the zoom range.
    pub fn set_zoom(&mut self, zoom: f32) {
        if zoom.is_finite() {
            self.zoom = zoom.clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        }
    }

    pub fn zoom_in(&mut self) {
        self.set_zoom(self.zoom + Self::ZOOM_STEP);
    }

    pub fn zoom_out(&mut self) {
        self.set_zoom(self.zoom - Self::ZOOM_STEP);
    }

    pub fn reset_zoom(&mut self) {
        self.zoom = Self::DEFAULT_ZOOM;
    }

    /// Applies to line-wheel input; pixel-distance input keeps its native distance.
    pub fn set_scroll_speed(&mut self, scroll_speed: f32) {
        if scroll_speed.is_finite() {
            self.scroll_speed = scroll_speed.clamp(Self::MIN_SCROLL_SPEED, Self::MAX_SCROLL_SPEED);
        }
    }

    pub fn increase_scroll_speed(&mut self) {
        self.set_scroll_speed(self.scroll_speed + Self::SCROLL_SPEED_STEP);
    }

    pub fn decrease_scroll_speed(&mut self) {
        self.set_scroll_speed(self.scroll_speed - Self::SCROLL_SPEED_STEP);
    }

    pub fn reset_scroll_speed(&mut self) {
        self.scroll_speed = Self::DEFAULT_SCROLL_SPEED;
    }

    pub fn set_word_wrap(&mut self, word_wrap: bool) {
        self.word_wrap = word_wrap;
    }

    pub fn set_auto_save(&mut self, auto_save: bool) {
        self.auto_save = auto_save;
    }

    pub fn set_recent_file_limit(&mut self, limit: usize) {
        self.recent_file_limit =
            limit.clamp(Self::MIN_RECENT_FILE_LIMIT, Self::MAX_RECENT_FILE_LIMIT);
        self.open_history.truncate(self.recent_file_limit);
    }

    pub fn set_indentation(&mut self, indentation: IndentationMode) {
        self.indentation = indentation;
        self.decorations.indent_width = indentation.width() as usize;
    }

    /// Derives indent width from `indentation` to avoid a stale value in `decorations`.
    pub fn decoration_settings(&self) -> DecorationSettings {
        DecorationSettings {
            indent_width: self.indentation.width() as usize,
            ..self.decorations
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceMode) {
        self.appearance = appearance;
    }

    pub fn resolved_syntax_theme(&self, system_dark: bool) -> highlighter::Theme {
        let dark = match self.appearance {
            AppearanceMode::System => system_dark,
            AppearanceMode::Dark => true,
            AppearanceMode::Light => false,
        };
        self.syntax_theme.variant(dark)
    }

    pub fn set_hardware_acceleration(&mut self, hardware_acceleration: HardwareAccelerationMode) {
        self.hardware_acceleration = hardware_acceleration;
    }

    pub fn set_syntax_theme(&mut self, syntax_theme: highlighter::Theme) {
        self.syntax_theme = syntax_theme.family();
    }

    pub fn set_show_line_numbers(&mut self, show_line_numbers: bool) {
        self.decorations.show_line_numbers = show_line_numbers;
    }

    pub fn set_show_spaces(&mut self, show_spaces: bool) {
        self.decorations.show_spaces = show_spaces;
    }

    pub fn set_show_tabs(&mut self, show_tabs: bool) {
        self.decorations.show_tabs = show_tabs;
    }

    pub fn set_show_end_of_line_markers(&mut self, show_end_of_line_markers: bool) {
        self.decorations.show_end_of_line_markers = show_end_of_line_markers;
    }

    pub fn set_show_indentation_guides(&mut self, show_indentation_guides: bool) {
        self.decorations.show_indentation_guides = show_indentation_guides;
    }

    pub fn set_show_folding_controls(&mut self, show_folding_controls: bool) {
        self.decorations.show_folding_controls = show_folding_controls;
    }

    /// Returns whether recent files changed. Compares paths without canonicalizing them.
    pub fn record_open_history_path(&mut self, path: impl Into<PathBuf>) -> bool {
        let path = path.into();
        if path.as_os_str().is_empty() {
            return false;
        }

        let before = self.open_history.clone();
        self.open_history.retain(|existing| existing != &path);
        self.open_history.insert(0, path);
        self.open_history
            .truncate(self.recent_file_limit.min(Self::MAX_RECENT_FILE_LIMIT));

        self.open_history != before
    }

    fn set_open_history<I>(&mut self, paths: I)
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.open_history.clear();

        for path in paths {
            if self.open_history.len() >= self.recent_file_limit.min(Self::MAX_RECENT_FILE_LIMIT) {
                break;
            }
            if path.as_os_str().is_empty() || self.open_history.iter().any(|entry| entry == &path) {
                continue;
            }

            self.open_history.push(path);
        }
    }

    /// Unknown XML fields from a loaded file are not preserved.
    pub fn to_xml_string(&self) -> String {
        let search_results = self.search_results.normalized();
        let mut shortcuts = XmlElement::new("shortcuts");
        for entry in self.shortcuts.entries() {
            let mut shortcut =
                XmlElement::new("shortcut").attribute("command", entry.command.key());
            if let Some(binding) = entry.binding {
                shortcut = shortcut.attribute("binding", binding.persisted());
            }
            shortcuts.push_child(shortcut);
        }

        let mut open_history = XmlElement::new("open-history");
        for path in self
            .open_history
            .iter()
            .take(self.recent_file_limit.min(Self::MAX_RECENT_FILE_LIMIT))
        {
            open_history
                .push_child(XmlElement::new("file").attribute("path", persisted_path(path)));
        }

        XmlElement::new("fragile-notepad-settings")
            .attribute("version", "1")
            .child(
                XmlElement::new("general")
                    .attribute("appearance", appearance_key(self.appearance))
                    .attribute(
                        "hardware-acceleration",
                        hardware_acceleration_key(self.hardware_acceleration),
                    )
                    .attribute("max-fps", self.max_fps.clamp(Self::MIN_FPS, Self::MAX_FPS))
                    .attribute("vsync", self.vsync)
                    .attribute("auto-save", self.auto_save)
                    .attribute("exit-on-last-window-close", self.exit_on_last_window_close)
                    .attribute("syntax-theme", self.syntax_theme.to_string()),
            )
            .child(
                XmlElement::new("files")
                    .attribute("new-file-encoding", self.new_file_encoding.label())
                    .attribute(
                        "new-file-line-ending",
                        line_ending_key(self.new_file_line_ending),
                    )
                    .attribute("detect-language-on-paste", self.detect_language_on_paste)
                    .attribute(
                        "recent-file-limit",
                        self.recent_file_limit.min(Self::MAX_RECENT_FILE_LIMIT),
                    ),
            )
            .child(open_history)
            .child(
                XmlElement::new("editor")
                    .attribute("word-wrap", self.word_wrap)
                    .attribute("wrap-column", self.wrap_column_limit.unwrap_or(0))
                    .attribute("indentation", indentation_key(self.indentation))
                    .attribute("smooth-scrolling", self.smooth_scrolling)
                    .attribute("scroll-speed", format!("{:.3}", self.scroll_speed)),
            )
            .child(XmlElement::new("appearance").attribute("zoom", format!("{:.3}", self.zoom)))
            .child(
                XmlElement::new("search")
                    .attribute("result-limit", search_results.result_limit)
                    .attribute("preview-chars", search_results.preview_chars)
                    .attribute("context-before", search_results.context_before),
            )
            .child(
                XmlElement::new("decorations")
                    .attribute("wrap-indicator", self.decorations.show_wrap_indicator)
                    .attribute("wrap-guide", self.decorations.show_wrap_guide)
                    .attribute("line-numbers", self.decorations.show_line_numbers)
                    .attribute("spaces", self.decorations.show_spaces)
                    .attribute("tabs", self.decorations.show_tabs)
                    .attribute("eol-markers", self.decorations.show_end_of_line_markers)
                    .attribute(
                        "indentation-guides",
                        self.decorations.show_indentation_guides,
                    )
                    .attribute("folding-controls", self.decorations.show_folding_controls),
            )
            .child(shortcuts)
            .document()
    }

    /// Loads recognized fields over defaults. Malformed XML or an unexpected root
    /// returns defaults; individual invalid values are ignored or clamped.
    pub fn from_xml_str(input: &str) -> Self {
        let mut settings = Self::default();
        let Ok(document) = roxmltree::Document::parse(input) else {
            return settings;
        };
        let root = document.root_element();

        if root.tag_name().name() != "fragile-notepad-settings" {
            return settings;
        }

        if let Some(general) = child(root, "general") {
            if let Some(appearance) = general.attribute("appearance").and_then(parse_appearance) {
                settings.set_appearance(appearance);
            }
            if let Some(theme) = general
                .attribute("syntax-theme")
                .and_then(parse_syntax_theme)
            {
                settings.syntax_theme = theme;
            }
            if let Some(hardware_acceleration) = general
                .attribute("hardware-acceleration")
                .and_then(parse_hardware_acceleration)
            {
                settings.hardware_acceleration = hardware_acceleration;
            }
            if let Some(auto_save) = general.attribute("auto-save").and_then(parse_bool) {
                settings.auto_save = auto_save;
            }
            if let Some(max_fps) = general
                .attribute("max-fps")
                .and_then(|value| value.parse::<u32>().ok())
            {
                settings.set_max_fps(max_fps);
            }
            if let Some(vsync) = general.attribute("vsync").and_then(parse_bool) {
                settings.vsync = vsync;
            }
            if let Some(exit) = general
                .attribute("exit-on-last-window-close")
                .and_then(parse_bool)
            {
                settings.exit_on_last_window_close = exit;
            }
        }

        if let Some(files) = child(root, "files") {
            if let Some(encoding) = files
                .attribute("new-file-encoding")
                .and_then(TextEncoding::from_label)
            {
                settings.new_file_encoding = encoding;
            }
            if let Some(ending) = files
                .attribute("new-file-line-ending")
                .and_then(parse_line_ending)
            {
                settings.new_file_line_ending = ending;
            }
            if let Some(enabled) = files
                .attribute("detect-language-on-paste")
                .and_then(parse_bool)
            {
                settings.detect_language_on_paste = enabled;
            }
            if let Some(limit) = files
                .attribute("recent-file-limit")
                .and_then(|value| value.parse::<usize>().ok())
            {
                settings.set_recent_file_limit(limit);
            }
        }

        if let Some(editor) = child(root, "editor") {
            if let Some(word_wrap) = editor.attribute("word-wrap").and_then(parse_bool) {
                settings.word_wrap = word_wrap;
            }
            settings.wrap_column_limit = editor
                .attribute("wrap-column")
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|value| Self::valid_wrap_column(*value));
            if let Some(indentation) = editor.attribute("indentation").and_then(parse_indentation) {
                settings.set_indentation(indentation);
            }
            if let Some(smooth_scrolling) =
                editor.attribute("smooth-scrolling").and_then(parse_bool)
            {
                settings.smooth_scrolling = smooth_scrolling;
            }
            if let Some(scroll_speed) = editor
                .attribute("scroll-speed")
                .and_then(|value| value.parse::<f32>().ok())
            {
                settings.set_scroll_speed(scroll_speed);
            }
        }

        if let Some(search) = child(root, "search") {
            if let Some(value) = search
                .attribute("result-limit")
                .and_then(|value| value.parse::<usize>().ok())
            {
                settings.search_results.result_limit = value;
            }
            if let Some(value) = search
                .attribute("preview-chars")
                .and_then(|value| value.parse::<usize>().ok())
            {
                settings.search_results.preview_chars = value;
            }
            if let Some(value) = search
                .attribute("context-before")
                .and_then(|value| value.parse::<usize>().ok())
            {
                settings.search_results.context_before = value;
            }
            settings.search_results = settings.search_results.normalized();
        }

        if let Some(appearance) = child(root, "appearance")
            && let Some(zoom) = appearance
                .attribute("zoom")
                .and_then(|value| value.parse::<f32>().ok())
        {
            settings.set_zoom(zoom);
        }

        if let Some(decorations) = child(root, "decorations") {
            if let Some(show_line_numbers) =
                decorations.attribute("line-numbers").and_then(parse_bool)
            {
                settings.decorations.show_line_numbers = show_line_numbers;
            }
            if let Some(show_spaces) = decorations.attribute("spaces").and_then(parse_bool) {
                settings.decorations.show_spaces = show_spaces;
            }
            if let Some(show_tabs) = decorations.attribute("tabs").and_then(parse_bool) {
                settings.decorations.show_tabs = show_tabs;
            }
            if let Some(show_end_of_line_markers) =
                decorations.attribute("eol-markers").and_then(parse_bool)
            {
                settings.decorations.show_end_of_line_markers = show_end_of_line_markers;
            }
            if let Some(show_indentation_guides) = decorations
                .attribute("indentation-guides")
                .and_then(parse_bool)
            {
                settings.decorations.show_indentation_guides = show_indentation_guides;
            }
            if let Some(show) = decorations.attribute("wrap-indicator").and_then(parse_bool) {
                settings.decorations.show_wrap_indicator = show;
            }
            if let Some(show) = decorations.attribute("wrap-guide").and_then(parse_bool) {
                settings.decorations.show_wrap_guide = show;
            }
            if let Some(show_folding_controls) = decorations
                .attribute("folding-controls")
                .and_then(parse_bool)
            {
                settings.decorations.show_folding_controls = show_folding_controls;
            }
        }

        if let Some(shortcuts) = child(root, "shortcuts") {
            settings.shortcuts = ShortcutMap::from_persisted(
                shortcuts
                    .children()
                    .filter(|node| node.has_tag_name("shortcut"))
                    .filter_map(|node| {
                        Some((
                            node.attribute("command")
                                .and_then(ShortcutCommand::from_key)?,
                            node.attribute("binding").and_then(KeyBinding::parse),
                        ))
                    }),
            );
        }

        if let Some(open_history) = child(root, "open-history") {
            let paths = open_history
                .children()
                .filter(|node| node.has_tag_name("file"))
                .filter_map(|node| node.attribute("path"))
                .map(PathBuf::from);
            settings.set_open_history(paths);
        }

        settings
    }
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            word_wrap: true,
            wrap_column_limit: None,
            auto_save: false,
            exit_on_last_window_close: true,
            new_file_encoding: TextEncoding::Utf8,
            new_file_line_ending: Self::DEFAULT_NEW_FILE_LINE_ENDING,
            detect_language_on_paste: true,
            recent_file_limit: Self::DEFAULT_RECENT_FILE_LIMIT,
            zoom: Self::DEFAULT_ZOOM,
            scroll_speed: Self::DEFAULT_SCROLL_SPEED,
            smooth_scrolling: true,
            search_results: SearchResultSettings::default(),
            indentation: IndentationMode::Spaces(IndentationMode::DEFAULT_SPACE_WIDTH),
            appearance: AppearanceMode::System,
            hardware_acceleration: HardwareAccelerationMode::Lazy,
            max_fps: Self::DEFAULT_MAX_FPS,
            vsync: true,
            syntax_theme: highlighter::Theme::VSCodeDark,
            decorations: DecorationSettings {
                indent_width: IndentationMode::DEFAULT_SPACE_WIDTH as usize,
                ..DecorationSettings::default()
            },
            shortcuts: ShortcutMap::default(),
            open_history: Vec::new(),
        }
    }
}

fn persisted_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn line_ending_key(ending: LineEnding) -> &'static str {
    match ending {
        LineEnding::Lf => "lf",
        LineEnding::CrLf => "crlf",
        LineEnding::Cr => "cr",
        LineEnding::LfCr => "lfcr",
        LineEnding::None => line_ending_key(EditorSettings::DEFAULT_NEW_FILE_LINE_ENDING),
    }
}

fn parse_line_ending(value: &str) -> Option<LineEnding> {
    match value {
        "lf" => Some(LineEnding::Lf),
        "crlf" => Some(LineEnding::CrLf),
        "cr" => Some(LineEnding::Cr),
        "lfcr" => Some(LineEnding::LfCr),
        _ => None,
    }
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

fn appearance_key(appearance: AppearanceMode) -> &'static str {
    match appearance {
        AppearanceMode::System => "system",
        AppearanceMode::Light => "light",
        AppearanceMode::Dark => "dark",
    }
}

fn parse_appearance(value: &str) -> Option<AppearanceMode> {
    match value {
        "system" => Some(AppearanceMode::System),
        "light" => Some(AppearanceMode::Light),
        "dark" => Some(AppearanceMode::Dark),
        _ => None,
    }
}

fn hardware_acceleration_key(mode: HardwareAccelerationMode) -> &'static str {
    match mode {
        HardwareAccelerationMode::Off => "off",
        HardwareAccelerationMode::Lazy => "lazy",
        HardwareAccelerationMode::Diagnostic => "diagnostic",
    }
}

fn parse_hardware_acceleration(value: &str) -> Option<HardwareAccelerationMode> {
    match value {
        "off" | "software" => Some(HardwareAccelerationMode::Off),
        "lazy" | "lazy-gpu" => Some(HardwareAccelerationMode::Lazy),
        "diagnostic" | "hardware-diagnostic" => Some(HardwareAccelerationMode::Diagnostic),
        _ => None,
    }
}

fn indentation_key(indentation: IndentationMode) -> String {
    match indentation {
        IndentationMode::Tabs => String::from("tabs"),
        IndentationMode::Spaces(width) => format!("spaces:{width}"),
    }
}

fn parse_indentation(value: &str) -> Option<IndentationMode> {
    if value == "tabs" {
        return Some(IndentationMode::Tabs);
    }

    let width = value.strip_prefix("spaces:")?.parse::<u8>().ok()?;
    (width > 0).then_some(IndentationMode::Spaces(width))
}

fn parse_syntax_theme(value: &str) -> Option<highlighter::Theme> {
    // Accept names persisted before presets became automatic light/dark pairs.
    let value = match value {
        "VS Code inspired · Dark" | "VS Code inspired · Light" => "VS Code",
        "JetBrains inspired · Dark" | "JetBrains inspired · Light" => "JetBrains",
        "Solarized Dark" | "Solarized Light" => "Solarized",
        value => value,
    };
    highlighter::Theme::ALL
        .iter()
        .copied()
        .find(|theme| theme.to_string() == value)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[derive(Debug)]
struct XmlElement {
    name: &'static str,
    attributes: Vec<XmlAttribute>,
    children: Vec<XmlElement>,
}

#[derive(Debug)]
struct XmlAttribute {
    name: &'static str,
    value: String,
}

impl XmlElement {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            attributes: Vec::new(),
            children: Vec::new(),
        }
    }

    fn attribute(mut self, name: &'static str, value: impl ToString) -> Self {
        self.attributes.push(XmlAttribute {
            name,
            value: value.to_string(),
        });
        self
    }

    fn child(mut self, child: XmlElement) -> Self {
        self.children.push(child);
        self
    }

    fn push_child(&mut self, child: XmlElement) {
        self.children.push(child);
    }

    fn document(self) -> String {
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        self.write(&mut xml, 0);
        xml
    }

    fn write(&self, xml: &mut String, depth: usize) {
        let indent = "  ".repeat(depth);
        xml.push_str(&indent);
        xml.push('<');
        xml.push_str(self.name);

        for attribute in &self.attributes {
            xml.push(' ');
            xml.push_str(attribute.name);
            xml.push_str("=\"");
            xml.push_str(&escape_xml_attr(&attribute.value));
            xml.push('"');
        }

        if self.children.is_empty() {
            xml.push_str(" />\n");
            return;
        }

        xml.push_str(">\n");
        for child in &self.children {
            child.write(xml, depth + 1);
        }
        xml.push_str(&indent);
        xml.push_str("</");
        xml.push_str(self.name);
        xml.push_str(">\n");
    }
}

fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod multiwindow_settings_tests {
    use super::*;

    #[test]
    fn final_window_exit_defaults_and_round_trips() {
        assert!(EditorSettings::default().exit_on_last_window_close);
        let legacy = EditorSettings::from_xml_str("<fragile-notepad-settings />");
        assert!(legacy.exit_on_last_window_close);
        for exit in [false, true] {
            let settings = EditorSettings {
                exit_on_last_window_close: exit,
                ..EditorSettings::default()
            };
            let restored = EditorSettings::from_xml_str(&settings.to_xml_string());
            assert_eq!(restored.exit_on_last_window_close, exit);
        }
    }

    #[test]
    fn newly_added_window_shortcuts_preserve_existing_custom_bindings() {
        let xml = r#"<fragile-notepad-settings><shortcuts>
            <shortcut command="open_file" binding="primary+shift+n" />
            <shortcut command="save_file" binding="primary+q" />
        </shortcuts></fragile-notepad-settings>"#;
        let settings = EditorSettings::from_xml_str(xml);
        assert_eq!(settings.shortcuts.binding(ShortcutCommand::NewWindow), None);
        assert_eq!(settings.shortcuts.binding(ShortcutCommand::Quit), None);
        assert_eq!(
            settings
                .shortcuts
                .command_for_binding(KeyBinding::parse("primary+shift+n").unwrap()),
            Some(ShortcutCommand::OpenFile)
        );
        assert_eq!(
            settings
                .shortcuts
                .command_for_binding(KeyBinding::parse("primary+q").unwrap()),
            Some(ShortcutCommand::SaveFile)
        );
    }

    #[test]
    fn custom_new_file_primary_shift_n_keeps_priority_over_new_window_default() {
        for binding in [
            "primary+shift+n",
            if cfg!(target_os = "macos") {
                "logo+shift+n"
            } else {
                "ctrl+shift+n"
            },
        ] {
            let settings = EditorSettings::from_xml_str(&format!(
                r#"<fragile-notepad-settings><shortcuts>
                    <shortcut command="new_file" binding="{binding}" />
                </shortcuts></fragile-notepad-settings>"#,
            ));
            assert_eq!(
                settings.shortcuts.binding(ShortcutCommand::NewFile),
                KeyBinding::parse(binding)
            );
            assert_eq!(settings.shortcuts.binding(ShortcutCommand::NewWindow), None);
            let key = iced::keyboard::Key::Character("n".into());
            assert_eq!(
                settings.shortcuts.resolve(
                    &key,
                    &key,
                    iced::keyboard::Modifiers::COMMAND | iced::keyboard::Modifiers::SHIFT
                ),
                Some(ShortcutCommand::NewFile),
            );
            let saved = settings.to_xml_string();
            let reloaded = EditorSettings::from_xml_str(&saved);
            assert_eq!(reloaded.shortcuts.binding(ShortcutCommand::NewWindow), None);
            assert_eq!(
                reloaded.shortcuts.binding(ShortcutCommand::NewFile),
                KeyBinding::parse(binding)
            );
        }
    }

    #[test]
    fn default_close_shortcuts_are_exclusive_to_macos() {
        for settings in [
            EditorSettings::default(),
            EditorSettings::from_xml_str("<fragile-notepad-settings />"),
            EditorSettings::from_xml_str(
                "<fragile-notepad-settings><shortcuts /></fragile-notepad-settings>",
            ),
        ] {
            for (command, binding) in [
                (ShortcutCommand::CloseFile, "primary+w"),
                (ShortcutCommand::CloseWindow, "primary+shift+w"),
            ] {
                assert_eq!(
                    settings.shortcuts.binding(command),
                    cfg!(target_os = "macos").then(|| KeyBinding::parse(binding).unwrap()),
                );
            }
        }
    }

    #[test]
    fn explicit_close_shortcuts_are_exclusive_to_macos() {
        let settings = EditorSettings::from_xml_str(
            r#"<fragile-notepad-settings><shortcuts>
                <shortcut command="close_file" binding="primary+alt+w" />
                <shortcut command="close_window" binding="primary+alt+shift+w" />
            </shortcuts></fragile-notepad-settings>"#,
        );
        for (command, binding) in [
            (ShortcutCommand::CloseFile, "primary+alt+w"),
            (ShortcutCommand::CloseWindow, "primary+alt+shift+w"),
        ] {
            assert_eq!(
                settings.shortcuts.binding(command),
                cfg!(target_os = "macos").then(|| KeyBinding::parse(binding).unwrap())
            );
            assert_eq!(
                ShortcutCommand::from_key(command.key()),
                cfg!(target_os = "macos").then_some(command),
            );
            assert_eq!(
                settings.to_xml_string().contains(command.key()),
                cfg!(target_os = "macos"),
            );
        }
        assert_eq!(
            EditorSettings::from_xml_str(&settings.to_xml_string()).shortcuts,
            settings.shortcuts,
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn macos_close_shortcuts_cannot_be_assigned_on_other_platforms() {
        for command in [ShortcutCommand::CloseFile, ShortcutCommand::CloseWindow] {
            let mut shortcuts = ShortcutMap::default();
            let binding = KeyBinding::parse("primary+alt+w").unwrap();
            shortcuts.set_binding(command, binding).unwrap();
            assert_eq!(shortcuts.binding(command), None);
            shortcuts.set_unchecked(command, Some(binding));
            assert_eq!(shortcuts.command_for_binding(binding), None);
            assert!(
                shortcuts
                    .entries()
                    .iter()
                    .all(|entry| entry.command != command)
            );
        }
    }

    #[test]
    fn new_close_shortcuts_preserve_custom_w_bindings_and_round_trip() {
        for (close_file_binding, close_window_binding) in [
            ("primary+w", "primary+shift+w"),
            if cfg!(target_os = "macos") {
                ("logo+w", "logo+shift+w")
            } else {
                ("ctrl+w", "ctrl+shift+w")
            },
        ] {
            let settings = EditorSettings::from_xml_str(&format!(
                r#"<fragile-notepad-settings><shortcuts>
                    <shortcut command="open_file" binding="{close_file_binding}" />
                    <shortcut command="save_file" binding="{close_window_binding}" />
                </shortcuts></fragile-notepad-settings>"#,
            ));
            let key = iced::keyboard::Key::Character("w".into());
            for (command, binding, modifiers) in [
                (
                    ShortcutCommand::OpenFile,
                    close_file_binding,
                    iced::keyboard::Modifiers::COMMAND,
                ),
                (
                    ShortcutCommand::SaveFile,
                    close_window_binding,
                    iced::keyboard::Modifiers::COMMAND | iced::keyboard::Modifiers::SHIFT,
                ),
            ] {
                assert_eq!(
                    settings.shortcuts.binding(command),
                    KeyBinding::parse(binding)
                );
                assert_eq!(
                    settings.shortcuts.resolve(&key, &key, modifiers),
                    Some(command),
                );
            }
            assert_eq!(settings.shortcuts.binding(ShortcutCommand::CloseFile), None);
            assert_eq!(
                settings.shortcuts.binding(ShortcutCommand::CloseWindow),
                None
            );
            assert_eq!(
                EditorSettings::from_xml_str(&settings.to_xml_string()).shortcuts,
                settings.shortcuts,
            );
        }
    }

    #[test]
    fn explicit_window_shortcuts_and_unassigned_choices_survive_reload() {
        let settings = EditorSettings::from_xml_str(
            r#"<fragile-notepad-settings><shortcuts>
                <shortcut command="new_window" binding="primary+alt+n" />
                <shortcut command="quit" />
            </shortcuts></fragile-notepad-settings>"#,
        );
        assert_eq!(
            settings.shortcuts.binding(ShortcutCommand::NewWindow),
            KeyBinding::parse("primary+alt+n")
        );
        assert_eq!(settings.shortcuts.binding(ShortcutCommand::Quit), None);
        assert_eq!(
            EditorSettings::from_xml_str(&settings.to_xml_string()).shortcuts,
            settings.shortcuts
        );
    }
}
