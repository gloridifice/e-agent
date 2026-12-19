//! Input-line state and key handling (design §4.1, D23/D24).
//!
//! The input bar uses transparent horizontal rules around a text area (1 row,
//! or up to 5 scrolling rows in multiline mode). Each paste over the placeholder
//! threshold is an independent atomic
//! block that renders as `[N text pasted]` (like pi's paste markers); typed
//! text around blocks stays editable and the cursor skips blocks whole.

use crate::key_mapping::{
    Action, KeyMapping,
    MappedKey::{Command, Text},
    Scope,
};
use std::ops::Range;

mod completion;
mod files;
pub(crate) use files::paste_preview_text;
pub use files::{PasteChipId, PasteRef, PasteSubmission, SavedComposer};
pub(crate) mod layout;
mod macro_completion;
pub use completion::{match_efforts, match_models, match_new_modes, match_skills};

#[cfg(test)]
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use e_runtime::{PromptImage, PromptInput, PromptPart};
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::catalog::CatalogModel;
pub use crate::command_catalog::NewMode;
use crate::command_catalog::{
    candidate_description, completion_context, match_command_catalog, match_fixed_subcommands,
    CommandSource, CompletionKind,
};
use crate::{
    config::Config,
    i18n::{tr, tr_args, Language},
};
#[cfg(test)]
use e_runtime::agent::{CommandDescriptor, ModelDescriptor, ModelProvider, ReasoningEffort, Skill};

const IMAGE_MARKER: char = '\u{fffc}';
const IMAGE_NAME_DISPLAY_WIDTH: usize = 28;

#[derive(Clone)]
pub struct InputState {
    pub key_mapping: KeyMapping,
    pub buf: String,
    /// Cursor as a char index into `buf`.
    pub cursor: usize,
    pub history: Vec<String>,
    pub hist_idx: Option<usize>,
    pub multiline: bool,
    pub(crate) navigation: e_frontend::composer::HistoryNavigation,
    draft_cursor: usize,
    /// Draft saved when browsing history.
    pub draft: Option<String>,
    /// Atomic ranges belonging to the saved history-browsing draft.
    draft_paste_blocks: Vec<PasteBlock>,
    draft_image_blocks: Vec<ImageBlock>,
    files: files::DraftFiles,
    saved_files: files::DraftFiles,
    pub(crate) temp_paste: Option<String>,
    /// History search, when active.
    pub search: Option<SearchState>,
    /// Active language for localized stateful suggestions and placeholders.
    pub language: Language,
    /// Paste placeholder threshold (D24, config-driven).
    pub paste_placeholder_chars: usize,
    /// Over-threshold paste ranges in expanded-buffer character offsets.
    /// Each range renders as one placeholder and remains independently atomic.
    paste_blocks: Vec<PasteBlock>,
    /// Pending image attachments represented by one raw object marker and one
    /// atomic display block. Image bytes never enter `buf`.
    image_blocks: Vec<ImageBlock>,
    /// History cap (D28).
    pub history_limit: usize,
    // Characterization fixtures retain local catalogs only in test builds;
    // production obtains them from the sole `CatalogModel` owner.
    #[cfg(test)]
    pub new_modes: Vec<NewMode>,
    #[cfg(test)]
    pub integrated_commands: Vec<CommandDescriptor>,
    #[cfg(test)]
    pub skills: Vec<Skill>,
    /// Command or project-path suggestion popup, when open.
    pub suggest: Option<Suggestion>,
    command_completion: Option<CommandCompletion>,
    path_request: Option<crate::path_completion::PathCompletionRequest>,
    macro_definition_completion: bool,
}

#[derive(Clone, Copy)]
struct CommandCompletion {
    /// Editable range in characters; model marks and suffixes stay outside completion.
    start: usize,
    end: usize,
    query_cursor: usize,
    filled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PasteBlock {
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ImageBlock {
    start: usize,
    end: usize,
    image: PromptImage,
}

trait AtomicBlockRange {
    fn start(&self) -> usize;
    fn end(&self) -> usize;
    fn shift(&mut self, delta: isize);
}

impl AtomicBlockRange for PasteBlock {
    fn start(&self) -> usize {
        self.start
    }

    fn end(&self) -> usize {
        self.end
    }

    fn shift(&mut self, delta: isize) {
        if delta >= 0 {
            self.start += delta as usize;
            self.end += delta as usize;
        } else {
            self.start -= delta.unsigned_abs();
            self.end -= delta.unsigned_abs();
        }
    }
}

impl AtomicBlockRange for ImageBlock {
    fn start(&self) -> usize {
        self.start
    }

    fn end(&self) -> usize {
        self.end
    }

    fn shift(&mut self, delta: isize) {
        if delta >= 0 {
            self.start += delta as usize;
            self.end += delta as usize;
        } else {
            self.start -= delta.unsigned_abs();
            self.end -= delta.unsigned_abs();
        }
    }
}

fn shift_atomic_ranges<T: AtomicBlockRange>(blocks: &mut [T], at: usize, amount: usize) {
    for block in blocks {
        if block.start() >= at {
            block.shift(amount as isize);
        }
    }
}

fn remove_atomic_ranges<T: AtomicBlockRange>(
    blocks: &mut Vec<T>,
    start: usize,
    end: usize,
    removed: usize,
) {
    blocks.retain(|block| block.end() <= start || block.start() >= end);
    for block in blocks {
        if block.start() >= end {
            block.shift(-(removed as isize));
        }
    }
}

/// Display projection of the expanded input buffer. Large paste contents are
/// replaced by compact placeholders while the cursor is mapped to the same
/// logical boundary in display-character coordinates.
pub struct InputDisplay {
    pub text: String,
    pub cursor: usize,
    pub paste_ranges: Vec<Range<usize>>,
}

impl InputDisplay {
    pub fn is_paste_char(&self, index: usize) -> bool {
        self.paste_ranges.iter().any(|range| range.contains(&index))
    }
}

#[derive(Clone)]
pub struct SearchState {
    pub query: String,
    pub sel: usize,
}

/// Suggestion popup state: the ranked rows for the typed query, the
/// highlighted selection, and the original editable prefix (kept for Esc
/// restore while navigation fills candidates). File queries retain the buffer.
#[derive(Clone)]
pub struct Suggestion {
    pub query: String,
    pub sel: usize,
    /// Ranked fill-in rows (what navigation and acceptance fill):
    /// command lines like `/settings`, or `/new <mode-id>` lines.
    pub matches: Vec<String>,
    /// Per-row description column, parallel to `matches` (the command
    /// description or the mode's display name).
    pub descriptions: Vec<String>,
    /// Per-row source, parallel to `matches`: Builtin vs Integrated. Mode and
    /// skill rows are all Builtin (their popup headers identify the roster).
    pub sources: Vec<CommandSource>,
    pub kind: SuggestionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Commands,
    Subcommands,
    Modes,
    Models,
    Efforts,
    Skills,
    Files,
    Macros,
}

/// Normalize terminal and system-clipboard line endings to the frontend's
/// internal newline representation.
pub fn normalize_paste_text(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else {
            normalized.push(character);
        }
    }
    normalized
}

impl InputState {
    pub fn new(config: &Config) -> Self {
        Self {
            key_mapping: config.key_mapping.clone(),
            buf: String::new(),
            cursor: 0,
            history: Vec::new(),
            hist_idx: None,
            navigation: Default::default(),
            draft_cursor: 0,
            multiline: false,
            draft: None,
            draft_paste_blocks: Vec::new(),
            draft_image_blocks: Vec::new(),
            files: Default::default(),
            saved_files: Default::default(),
            temp_paste: None,
            search: None,
            language: config.language,
            paste_placeholder_chars: config.paste_placeholder_chars,
            paste_blocks: Vec::new(),
            image_blocks: Vec::new(),
            history_limit: config.history_limit,
            #[cfg(test)]
            new_modes: Vec::new(),
            #[cfg(test)]
            integrated_commands: Vec::new(),
            #[cfg(test)]
            skills: Vec::new(),
            suggest: None,
            command_completion: None,
            path_request: None,
            macro_definition_completion: false,
        }
    }

    pub fn sync_path_workspace(&mut self, cwd: &str) {
        if self
            .path_request
            .as_ref()
            .is_some_and(|request| request.cwd != cwd)
        {
            self.path_request = None;
            if self
                .suggest
                .as_ref()
                .is_some_and(|s| s.kind == SuggestionKind::Files)
            {
                self.suggest = None;
            }
        }
    }

    pub fn next_path_request(
        &mut self,
        cwd: &str,
    ) -> Option<crate::path_completion::PathCompletionRequest> {
        let request = if self.paste_blocks.is_empty()
            && self.image_blocks.is_empty()
            && self.files.chips.is_empty()
            && self.search.is_none()
        {
            crate::path_completion::PathCompletionRequest::new(cwd, &self.buf, self.cursor)
        } else {
            None
        };
        if request == self.path_request {
            return None;
        }
        self.path_request = request.clone();
        if self
            .suggest
            .as_ref()
            .is_some_and(|s| s.kind == SuggestionKind::Files)
        {
            self.suggest = None;
        }
        request
    }

    pub fn complete_paths(
        &mut self,
        request: crate::path_completion::PathCompletionRequest,
        candidates: Vec<crate::path_completion::PathCandidate>,
    ) -> bool {
        if self.path_request.as_ref() != Some(&request)
            || self.buf != request.buffer
            || self.cursor != request.cursor
            || !self.paste_blocks.is_empty()
            || !self.image_blocks.is_empty()
            || !self.files.chips.is_empty()
            || self.search.is_some()
        {
            return false;
        }
        self.command_completion = None;
        self.suggest = (!candidates.is_empty()).then(|| Suggestion {
            query: self.buf.clone(),
            sel: 0,
            matches: candidates.iter().map(|c| request.fill(&c.path).0).collect(),
            descriptions: candidates.iter().map(|c| c.label.clone()).collect(),
            sources: vec![CommandSource::Builtin; candidates.len()],
            kind: SuggestionKind::Files,
        });
        true
    }

    /// Rebuild any open popup after the sole catalog owner changes.
    pub fn catalog_changed(&mut self, catalogs: &CatalogModel) {
        if self
            .suggest
            .as_ref()
            .is_some_and(|s| s.kind == SuggestionKind::Files)
        {
            return;
        }
        let selected = self
            .suggest
            .as_ref()
            .and_then(|suggest| suggest.matches.get(suggest.sel))
            .cloned();
        self.suggest = None;
        self.refresh_suggest_at_cursor(catalogs);
        if let Some(selected) = selected {
            if let Some(suggest) = self.suggest.as_mut() {
                if let Some(index) = suggest.matches.iter().position(|line| line == &selected) {
                    suggest.sel = index;
                }
            }
        }
    }

    #[cfg(test)]
    pub fn replace_integrated_commands(&mut self, commands: Vec<CommandDescriptor>) {
        self.integrated_commands = commands;
        let catalogs = self.test_catalogs();
        self.catalog_changed(&catalogs);
    }

    #[cfg(test)]
    pub fn replace_skills(&mut self, skills: Vec<Skill>) {
        self.skills = skills;
        let catalogs = self.test_catalogs();
        self.catalog_changed(&catalogs);
    }

    /// Insert pasted text at the cursor. Paste content over the threshold
    /// becomes an independent atomic block: surrounding typed text and other
    /// paste blocks remain editable, while cursor movement and deletion treat
    /// this range as one unit.
    pub fn paste(&mut self, text: &str) {
        self.insert_pasted_text(text, true);
    }

    pub(crate) fn paste_temp_path(&mut self, path: &str) {
        self.insert_pasted_text(path, false);
    }

    fn insert_pasted_text(&mut self, text: &str, fold: bool) {
        self.navigation = Default::default();
        let count = text.chars().count();
        if count == 0 {
            return;
        }
        let start = self.cursor;
        self.shift_blocks_for_insert(start, count);
        self.buf.insert_str(char_to_byte(&self.buf, start), text);
        self.cursor += count;
        if fold && count > self.paste_placeholder_chars {
            self.paste_blocks.push(PasteBlock {
                start,
                end: self.cursor,
            });
            self.paste_blocks.sort_by_key(|block| block.start);
        }
        self.suggest = None;
        self.command_completion = None;
    }

    /// Insert one pending image as an atomic object at the cursor.
    pub fn paste_image(&mut self, image: PromptImage) {
        self.navigation = Default::default();
        let start = self.cursor;
        self.shift_blocks_for_insert(start, 1);
        self.buf
            .insert(char_to_byte(&self.buf, start), IMAGE_MARKER);
        self.cursor += 1;
        self.image_blocks.push(ImageBlock {
            start,
            end: self.cursor,
            image,
        });
        self.image_blocks.sort_by_key(|block| block.start);
        self.suggest = None;
        self.command_completion = None;
    }

    /// Keep the submitted editor recoverable, but let subsequent edits start a new draft.
    pub fn take_submitted(&mut self, prompt: &PromptInput, config: &Config) -> Option<Box<Self>> {
        if !self.composer_matches(prompt) {
            return None;
        }
        let mut next = Self::new(config);
        next.history = std::mem::take(&mut self.history);
        Some(Box::new(std::mem::replace(self, next)))
    }

    /// Replace the composer with ordinary text, without reconstructing paste identity.
    pub fn restore_text(&mut self, text: String) {
        self.navigation = Default::default();
        self.buf = text;
        self.cursor = self.buf.chars().count();
        self.files = Default::default();
        self.temp_paste = None;
        self.paste_blocks.clear();
        self.image_blocks.clear();
        self.suggest = None;
        self.command_completion = None;
    }

    /// Restore a complete prompt after deferred submission fails.
    pub fn restore_prompt(&mut self, prompt: PromptInput) {
        self.navigation = Default::default();
        self.files = Default::default();
        self.temp_paste = None;
        self.buf.clear();
        self.paste_blocks.clear();
        self.image_blocks.clear();
        for part in prompt.parts {
            match part {
                PromptPart::Text(text) => self.buf.push_str(&text),
                PromptPart::Image(image) => {
                    let start = self.buf.chars().count();
                    self.buf.push(IMAGE_MARKER);
                    self.image_blocks.push(ImageBlock {
                        start,
                        end: start + 1,
                        image,
                    });
                }
            }
        }
        self.cursor = self.buf.chars().count();
        self.suggest = None;
        self.command_completion = None;
    }

    fn retain_command_suffix(&mut self) {
        if self
            .command_completion
            .is_some_and(|c| char_to_byte(&self.buf, c.end) == self.buf.len())
        {
            self.command_completion = None;
        }
    }

    fn command_prefix(&self) -> &str {
        let (start, end) = self
            .command_completion
            .map_or((0, self.buf.len()), |completion| {
                (
                    char_to_byte(&self.buf, completion.start),
                    char_to_byte(&self.buf, completion.end),
                )
            });
        &self.buf[start..end]
    }

    fn replace_command_prefix(&mut self, text: &str) {
        let (start, end) = self
            .command_completion
            .map_or((0, self.cursor), |c| (c.start, c.end));
        if end > start {
            self.remove_range(start, end);
        }
        let count = text.chars().count();
        self.shift_blocks_for_insert(start, count);
        self.buf.insert_str(char_to_byte(&self.buf, start), text);
        self.cursor = start + count;
        if let Some(completion) = &mut self.command_completion {
            completion.end = self.cursor;
        }
    }

    fn fill_command(&mut self, mut text: String) {
        let end = self.command_completion.map_or(self.cursor, |c| c.end);
        if self
            .buf
            .chars()
            .nth(end)
            .is_some_and(|c| !c.is_whitespace())
        {
            text.push(' ');
        }
        self.replace_command_prefix(&text);
        if let Some(completion) = &mut self.command_completion {
            completion.filled = true;
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum InputAction {
    None,
    /// Send the committed buffer as soon as the active turn can accept it.
    Send(PromptInput),
    /// Keep the committed buffer until the active turn has fully ended.
    SendAfterTurn(PromptInput),
    FileDraft(Result<PasteSubmission, String>),
    Macro {
        entry: crate::prompt_macros::PromptMacro,
        original: PromptInput,
        after_turn: bool,
    },
    /// Send the committed buffer as a slash command line with any image inputs.
    Command {
        line: String,
        images: Vec<PromptImage>,
        original: PromptInput,
    },
    Shell {
        command: String,
        original: PromptInput,
    },
    /// Interrupt the active local command or agent.
    Interrupt,
    /// Quit the TUI (Ctrl+C while idle).
    Quit,
    /// Toggle full-screen Preview on narrow terminals.
    PreviewToggle,
    /// Enter semantic Reading View (Ctrl+Y selected binding).
    ReadingToggle,
    /// Toggle multiline mode.
    ToggleMultiline,
}

/// Byte index of the char at `idx` in `s` (or `s.len()` when `idx` is past
/// the end). `InputState::cursor` is a char index; `String::insert`/`remove`
/// and slicing need a byte index — mixing the two panics on multi-byte (CJK)
/// input.
fn char_to_byte(s: &str, idx: usize) -> usize {
    s.char_indices().nth(idx).map(|(i, _)| i).unwrap_or(s.len())
}

fn truncate_image_name(name: &str) -> String {
    if UnicodeWidthStr::width(name) <= IMAGE_NAME_DISPLAY_WIDTH {
        return name.to_owned();
    }
    let graphemes = name.graphemes(true).collect::<Vec<_>>();
    let suffix_budget = (IMAGE_NAME_DISPLAY_WIDTH / 3).max(6);
    let mut suffix = Vec::new();
    let mut suffix_width = 0;
    for grapheme in graphemes.iter().rev() {
        let width = UnicodeWidthStr::width(*grapheme);
        if suffix_width + width > suffix_budget {
            break;
        }
        suffix.push(*grapheme);
        suffix_width += width;
    }
    suffix.reverse();
    let head_budget = IMAGE_NAME_DISPLAY_WIDTH.saturating_sub(1 + suffix_width);
    let mut head = String::new();
    let mut head_width = 0;
    for grapheme in &graphemes {
        let width = UnicodeWidthStr::width(*grapheme);
        if head_width + width > head_budget {
            break;
        }
        head.push_str(grapheme);
        head_width += width;
    }
    format!("{head}…{}", suffix.concat())
}

fn image_placeholder(image: &PromptImage, language: Language) -> String {
    tr_args(
        language,
        "composer.image",
        &[(
            "name",
            truncate_image_name(image.name.as_deref().unwrap_or("clipboard.png")),
        )],
    )
}

/// Han ideographs and kana carry no space separation, so each grapheme is
/// its own word-deletion unit (VS Code behavior); Hangul uses spaces and
/// stays a regular word run. Script_Extensions covers halfwidth and extended
/// kana without maintaining scalar ranges by hand.
fn is_cjk_ish(grapheme: &str) -> bool {
    grapheme.chars().any(|c| {
        c.script_extension()
            .iter()
            .any(|script| matches!(script, Script::Han | Script::Hiragana | Script::Katakana))
    })
}

/// Word-deletion class: 0 word graphemes (letters, digits, `_`), 1 symbols,
/// 2 whitespace. A unit is a run of one non-whitespace class.
fn word_class(grapheme: &str) -> u8 {
    if grapheme.chars().all(char::is_whitespace) {
        2
    } else if grapheme
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        0
    } else {
        1
    }
}

/// Start index (char) of the grapheme-safe word-deletion unit ending at
/// `end`, where the preceding grapheme is already known to be non-whitespace.
fn word_unit_start(text: &str, end: usize) -> usize {
    let byte_end = char_to_byte(text, end);
    let mut char_start = 0;
    let units: Vec<(usize, u8, bool)> = text[..byte_end]
        .graphemes(true)
        .map(|grapheme| {
            let unit = (char_start, word_class(grapheme), is_cjk_ish(grapheme));
            char_start += grapheme.chars().count();
            unit
        })
        .collect();
    let &(mut start, class, cjk) = units
        .last()
        .expect("word_unit_start requires a non-empty prefix");
    if cjk {
        return start;
    }
    for &(candidate, candidate_class, candidate_cjk) in units[..units.len() - 1].iter().rev() {
        if candidate_cjk || candidate_class != class {
            break;
        }
        start = candidate;
    }
    start
}

/// Back up over whitespace without crossing `barrier` (a preceding paste-block
/// boundary). Returns the index of the first non-whitespace char, or `barrier`.
fn back_over_whitespace(chars: &[char], mut idx: usize, barrier: usize) -> usize {
    while idx > barrier && chars[idx - 1].is_whitespace() {
        idx -= 1;
    }
    idx
}

/// Built-in-only matching helper kept for callers/tests that do not own a
/// live bridge directory. Interactive completion uses `match_command_catalog`
/// below and therefore includes auto-discovered plugin commands.
pub fn match_commands(query: &str) -> Vec<String> {
    match_command_catalog(query, &[])
        .into_iter()
        .map(|candidate| candidate.line)
        .collect()
}

impl InputState {
    /// Compatibility helper for catalog-free callers and focused input tests.
    /// Production routes through `handle_key_with_catalog`.
    pub fn handle_key(&mut self, key: &KeyEvent, idle: bool) -> InputAction {
        #[cfg(test)]
        let catalogs = self.test_catalogs();
        #[cfg(not(test))]
        let catalogs = CatalogModel::default();
        self.handle_key_with_catalog(key, idle, &catalogs)
    }

    pub fn key_scope(&self, idle: bool) -> Scope {
        if self.search.is_some() {
            Scope::MessageSearch
        } else if self.suggest.is_some() {
            Scope::MessageSuggest
        } else if idle {
            Scope::MessageIdle
        } else {
            Scope::MessageWorking
        }
    }

    pub fn handle_key_with_catalog(
        &mut self,
        key: &KeyEvent,
        idle: bool,
        catalogs: &CatalogModel,
    ) -> InputAction {
        self.handle_key_with_layout(key, idle, catalogs, usize::MAX, None)
    }

    pub(crate) fn handle_key_with_layout(
        &mut self,
        key: &KeyEvent,
        idle: bool,
        catalogs: &CatalogModel,
        width: usize,
        model_hint: Option<&str>,
    ) -> InputAction {
        self.handle_key_with_macros(key, idle, catalogs, width, model_hint, &Default::default())
    }

    pub(crate) fn handle_key_with_macros(
        &mut self,
        key: &KeyEvent,
        idle: bool,
        catalogs: &CatalogModel,
        width: usize,
        model_hint: Option<&str>,
        macros: &crate::prompt_macros::PromptMacros,
    ) -> InputAction {
        let scope = self.key_scope(idle);
        let mapped = self.key_mapping.input(scope, key);
        let repeat = key.kind != crossterm::event::KeyEventKind::Press;
        let previous = std::mem::take(&mut self.navigation);
        if mapped == Command(Action::ClearOrQuit) {
            if !self.buf.is_empty() {
                if self.image_blocks.is_empty() && self.files.chips.is_empty() {
                    self.push_history(self.buf.clone());
                }
                self.hist_idx = None;
                self.clear();
                self.search = None;
                self.multiline = false;
                self.draft = None;
                self.draft_paste_blocks.clear();
                self.draft_image_blocks.clear();
                self.saved_files = Default::default();
                return InputAction::None;
            }
            if idle {
                return InputAction::Quit;
            }
            return InputAction::None;
        }
        if mapped == Command(Action::HistorySearch) {
            if !self.multiline {
                self.search = Some(SearchState {
                    query: String::new(),
                    sel: 0,
                });
            }
            return InputAction::None;
        }

        // History search mode owns the keys.
        if self.search.is_some() {
            let mut search = self.search.take().unwrap();
            match mapped {
                Command(Action::Cancel) => {
                    return InputAction::None;
                }
                Command(Action::Accept) => {
                    let matches = self.matching_history(&search.query);
                    if let Some(entry) = matches.get(search.sel) {
                        self.restore_text(entry.clone());
                    }
                    return InputAction::None;
                }
                Command(Action::Previous) => {
                    let n = self.matching_history(&search.query).len();
                    if n > 0 {
                        search.sel = (search.sel + n - 1) % n;
                    }
                }
                Command(Action::Next) => {
                    let n = self.matching_history(&search.query).len();
                    if n > 0 {
                        search.sel = (search.sel + 1) % n;
                    }
                }
                Text(c) => {
                    search.query.push(c);
                    search.sel = 0;
                }
                Command(Action::DeleteBackward) => {
                    search.query.pop();
                    search.sel = 0;
                }
                _ => {}
            }
            self.search = Some(search);
            return InputAction::None;
        }

        if self
            .suggest
            .as_ref()
            .is_some_and(|s| s.kind == SuggestionKind::Files)
        {
            match mapped {
                Command(Action::Cancel) => {
                    self.suggest = None;
                    return InputAction::None;
                }
                Command(Action::Previous | Action::Next) => {
                    let s = self.suggest.as_mut().unwrap();
                    s.sel = if mapped == Command(Action::Previous) {
                        s.sel.saturating_sub(1)
                    } else {
                        (s.sel + 1).min(s.matches.len() - 1)
                    };
                    return InputAction::None;
                }
                Command(Action::Complete | Action::Accept) => {
                    let s = self.suggest.take().unwrap();
                    let request = self.path_request.clone().unwrap();
                    let suffix_len = request.buffer.chars().count() - request.token.end;
                    self.buf = s.matches[s.sel].clone();
                    self.cursor = self.buf.chars().count() - suffix_len;
                    self.hist_idx = None;
                    self.path_request = if s.descriptions[s.sel].ends_with('/') {
                        if self.buf.chars().nth(self.cursor - 1) == Some('"') {
                            self.cursor -= 1;
                        }
                        None
                    } else {
                        crate::path_completion::PathCompletionRequest::new(
                            &request.cwd,
                            &self.buf,
                            self.cursor,
                        )
                    };
                    return InputAction::None;
                }
                _ => {
                    self.suggest = None;
                }
            }
        }

        // Slash-command suggestion popup: navigation owns the keys while open.
        if self.suggest.is_some() {
            match mapped {
                Command(Action::Cancel) => {
                    let query = self.suggest.take().map(|s| s.query).unwrap_or_default();
                    if let Some(completion) = self.command_completion {
                        self.replace_command_prefix(&query);
                        self.cursor = completion.query_cursor;
                        self.retain_command_suffix();
                    } else {
                        self.restore_text(query);
                    }
                    return InputAction::None;
                }
                Command(Action::Previous | Action::Next) => {
                    // At the popup boundary the arrow escapes the list and
                    // recalls the previous/next history prompt exactly like
                    // plain input; only inside the list does it move the
                    // selection (no wrap-around that would trap the user in
                    // the popup).
                    let at_edge = {
                        let s = self.suggest.as_mut().unwrap();
                        if mapped == Command(Action::Previous) {
                            if s.sel == 0 {
                                true
                            } else {
                                s.sel -= 1;
                                false
                            }
                        } else {
                            let n = s.matches.len();
                            if s.sel + 1 >= n {
                                true
                            } else {
                                s.sel += 1;
                                false
                            }
                        }
                    };
                    if at_edge {
                        self.navigation = previous;
                        self.navigate_history(
                            mapped == Command(Action::Previous),
                            repeat,
                            width,
                            model_hint,
                        );
                        // Recompute the popup for the recalled prompt, the
                        // same way plain Up/Down refreshes after each key.
                        self.refresh_suggest_with_macros(catalogs, macros);
                        return InputAction::None;
                    }
                    let cmd = {
                        let s = self.suggest.as_ref().unwrap();
                        s.matches[s.sel].to_string()
                    };
                    self.fill_command(cmd.clone());
                    if cmd == "/skill" {
                        self.refresh_suggest_with_macros(catalogs, macros);
                    }
                    return InputAction::None;
                }
                Command(Action::Complete) => {
                    // A partial buffer completes the highlighted row first;
                    // only a fully-typed row advances to the next candidate.
                    let s = self.suggest.as_ref().unwrap();
                    let filled = self.command_completion.is_some_and(|c| c.filled)
                        || self.command_prefix() == s.matches[s.sel];
                    let s = self.suggest.as_mut().unwrap();
                    if filled {
                        s.sel = (s.sel + 1) % s.matches.len();
                    }
                    let cmd = s.matches[s.sel].to_string();
                    self.fill_command(cmd.clone());
                    if cmd == "/skill" {
                        self.refresh_suggest_with_macros(catalogs, macros);
                    }
                    return InputAction::None;
                }
                Command(Action::Accept) => {
                    if self
                        .suggest
                        .as_ref()
                        .is_some_and(|s| s.kind == SuggestionKind::Macros)
                    {
                        return self.commit_with_macros(macros);
                    }
                    let definition = self.macro_definition_completion
                        || self
                            .suggest
                            .as_ref()
                            .is_some_and(|s| s.matches[s.sel] == "/prompt-macro");
                    let cmd = self
                        .suggest
                        .take()
                        .map(|s| s.matches[s.sel].to_string())
                        .unwrap_or_default();
                    let has_suffix = self
                        .command_completion
                        .is_some_and(|c| char_to_byte(&self.buf, c.end) < self.buf.len());
                    if !cmd.is_empty() {
                        self.fill_command(cmd);
                    }
                    self.retain_command_suffix();
                    return if has_suffix || definition {
                        self.command_completion = None;
                        InputAction::None
                    } else {
                        self.commit_with_macros(macros)
                    };
                }
                _ => {}
            }
        }

        if mapped == Command(Action::NewLine) {
            self.insert_char('\n');
            self.multiline = true;
            self.suggest = None;
            return InputAction::None;
        }
        if mapped == Command(Action::ToggleMultiline) {
            return self.toggle_multiline();
        }

        if mapped == Command(Action::SendAfterTurn) {
            return match self.commit_with_macros(macros) {
                InputAction::Send(prompt) => InputAction::SendAfterTurn(prompt),
                InputAction::Macro {
                    entry, original, ..
                } => InputAction::Macro {
                    entry,
                    original,
                    after_turn: true,
                },
                action => action,
            };
        }
        let action = match mapped {
            Command(Action::Send | Action::SendAsap) => self.commit_with_macros(macros),
            Command(Action::Complete) => {
                self.refresh_suggest_with_macros(catalogs, macros);
                if let Some(s) = &self.suggest {
                    let cmd = s.matches[s.sel].clone();
                    self.fill_command(cmd.clone());
                    if cmd == "/skill" {
                        self.refresh_suggest_with_macros(catalogs, macros);
                    }
                }
                InputAction::None
            }
            Text(c) => {
                self.insert_char(c);
                InputAction::None
            }
            Command(Action::DeleteWordBackward) => {
                self.delete_word_back();
                InputAction::None
            }
            Command(Action::DeleteBackward) => {
                if let Some((start, end)) = self.block_ending_at(self.cursor) {
                    self.remove_range(start, end);
                } else if self.cursor > 0 {
                    let end = self.cursor;
                    self.remove_range(end - 1, end);
                }
                InputAction::None
            }
            Command(Action::DeleteForward) => {
                if let Some((start, end)) = self.block_starting_at(self.cursor) {
                    self.remove_range(start, end);
                } else if self.cursor < self.buf.chars().count() {
                    self.remove_range(self.cursor, self.cursor + 1);
                }
                InputAction::None
            }
            Command(Action::MoveLeft) => {
                if let Some((start, _)) = self.block_ending_at(self.cursor) {
                    self.cursor = start;
                } else if self.cursor > 0 {
                    self.cursor -= 1;
                }
                InputAction::None
            }
            Command(Action::MoveRight) => {
                if let Some((_, end)) = self.block_starting_at(self.cursor) {
                    self.cursor = end;
                } else if self.cursor < self.buf.chars().count() {
                    self.cursor += 1;
                }
                InputAction::None
            }
            Command(Action::MoveStart) => {
                self.move_row_boundary(false, width, model_hint);
                InputAction::None
            }
            Command(Action::MoveEnd) => {
                self.move_row_boundary(true, width, model_hint);
                InputAction::None
            }
            Command(Action::MoveUp | Action::MoveDown) => {
                self.navigation = previous;
                self.navigate_history(mapped == Command(Action::MoveUp), repeat, width, model_hint);
                InputAction::None
            }
            Command(Action::CancelOrInterrupt) => {
                if idle {
                    InputAction::None
                } else {
                    InputAction::Interrupt
                }
            }
            _ => InputAction::None,
        };
        self.refresh_suggest_with_macros(catalogs, macros);
        action
    }

    #[cfg(test)]
    fn test_catalogs(&self) -> CatalogModel {
        CatalogModel {
            new_modes: self.new_modes.clone(),
            integrated_commands: self.integrated_commands.clone(),
            skills: self.skills.clone(),
            ..CatalogModel::default()
        }
    }

    pub fn matching_history(&self, query: &str) -> Vec<String> {
        if query.is_empty() {
            return self.history.iter().rev().cloned().collect();
        }
        let q = query.to_lowercase();
        self.history
            .iter()
            .rev()
            .filter(|h| h.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    fn refresh_suggest_at_cursor(&mut self, catalogs: &CatalogModel) {
        let byte_start = crate::model_marks::prefix(&self.buf).map_or(0, |(_, offset)| offset);
        let start = self.buf[..byte_start].chars().count();
        let active = self.command_completion.filter(|c| c.start == start);
        let end = active.map_or(self.cursor, |c| c.end);
        let body = &self.buf[byte_start..];
        if !body.starts_with('/')
            || body.starts_with("//")
            || self.cursor < start
            || self.block_ranges().any(|(start, _)| start < end)
            || self.buf[..char_to_byte(&self.buf, end)].contains('\n')
        {
            self.suggest = None;
            self.command_completion = None;
            return;
        }
        self.command_completion = active;
        if self.cursor > end {
            self.suggest = None;
            return;
        }
        if let (Some(s), Some(completion)) = (&self.suggest, active) {
            let prefix = self.command_prefix();
            let entering_skill_roster = s.kind == SuggestionKind::Commands
                && (prefix == "/skill" || (completion.filled && s.matches[s.sel] == "/skill"));
            let unchanged_query = self.cursor == completion.query_cursor && s.query == prefix;
            if !entering_skill_roster
                && (unchanged_query || (completion.filled && self.cursor == completion.end))
            {
                return;
            }
        }
        self.command_completion = Some(CommandCompletion {
            start,
            end,
            query_cursor: self.cursor,
            filled: false,
        });
        self.refresh_suggest(catalogs);
        if self.suggest.is_none() {
            if active.is_none() {
                self.command_completion = None;
            } else {
                self.retain_command_suffix();
            }
        }
    }

    /// Rebuild candidates for the active cursor query, or the entire buffer
    /// when no editable completion prefix has been established.
    fn refresh_suggest(&mut self, catalogs: &CatalogModel) {
        let line = if let Some(completion) = self.command_completion {
            &self.buf
                [char_to_byte(&self.buf, completion.start)..char_to_byte(&self.buf, self.cursor)]
        } else {
            &self.buf
        }
        .to_owned();
        // Exact `/skill` transitions directly to the skill roster.
        if let Some((command, query)) = completion_context(&line) {
            if command.completion == CompletionKind::Model {
                if let Some((reference, arguments)) = query.split_once(char::is_whitespace) {
                    self.suggest =
                        self.model_setting_suggestion(&line, reference, arguments, catalogs);
                    return;
                }
            }
            let compact_model =
                command.completion == CompletionKind::Compact && query.starts_with("set-model ");
            let query = if compact_model {
                query.strip_prefix("set-model ").unwrap_or(query)
            } else {
                query
            };
            if !query.contains([' ', '\n']) {
                match command.completion {
                    CompletionKind::Side => {
                        if !catalogs
                            .integrated_commands
                            .iter()
                            .any(|command| command.name == "side")
                        {
                            self.suggest = None;
                            return;
                        }
                        let matches: Vec<String> = catalogs
                            .side_arguments
                            .unwrap_or(crate::command_catalog::SIDE_ARGUMENTS)
                            .iter()
                            .filter(|name| name.starts_with(query))
                            .map(|name| format!("/side {name}"))
                            .collect();
                        self.suggest = (!matches.is_empty()).then(|| Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            descriptions: vec![String::new(); matches.len()],
                            matches,
                            kind: SuggestionKind::Subcommands,
                        });
                        return;
                    }
                    CompletionKind::FixedSubcommands => {
                        let ranked = match_fixed_subcommands(command, query);
                        if ranked.is_empty() {
                            self.suggest = None;
                            return;
                        }
                        let matches: Vec<String> = ranked
                            .iter()
                            .map(|subcommand| format!("/{} {}", command.name, subcommand.name))
                            .collect();
                        let descriptions = ranked
                            .iter()
                            .map(|subcommand| tr(self.language, subcommand.description_key))
                            .collect();
                        self.suggest = Some(Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            matches,
                            descriptions,
                            kind: SuggestionKind::Subcommands,
                        });
                        return;
                    }
                    CompletionKind::NewMode => {
                        let ranked = match_new_modes(query, &catalogs.new_modes);
                        if ranked.is_empty() {
                            self.suggest = None;
                            return;
                        }
                        let matches: Vec<String> = ranked
                            .iter()
                            .map(|mode| format!("/{} {}", command.name, mode.id))
                            .collect();
                        let descriptions: Vec<String> = ranked
                            .iter()
                            .map(|mode| mode.name.clone().unwrap_or_else(|| mode.id.clone()))
                            .collect();
                        self.suggest = Some(Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            matches,
                            descriptions,
                            kind: SuggestionKind::Modes,
                        });
                        return;
                    }
                    CompletionKind::Compact if !compact_model => {
                        let matches: Vec<String> = ["set-model", "unset-model"]
                            .into_iter()
                            .filter(|name| name.starts_with(query))
                            .map(|name| format!("/compact {name}"))
                            .collect();
                        self.suggest = (!matches.is_empty()).then(|| Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            descriptions: vec![String::new(); matches.len()],
                            matches,
                            kind: SuggestionKind::Commands,
                        });
                        return;
                    }
                    CompletionKind::Model | CompletionKind::Compact => {
                        let ranked = match_models(query, &catalogs.model_providers);
                        if ranked.is_empty() {
                            self.suggest = None;
                            return;
                        }
                        let matches: Vec<String> = ranked
                            .iter()
                            .map(|(provider, model)| {
                                format!(
                                    "{} {}/{}",
                                    if compact_model {
                                        "/compact set-model"
                                    } else {
                                        "/model"
                                    },
                                    provider.id,
                                    model.id
                                )
                            })
                            .collect();
                        let descriptions: Vec<String> = ranked
                            .iter()
                            .map(|(provider, model)| {
                                if model.name == model.id {
                                    provider.name.clone()
                                } else {
                                    format!("{} · {}", model.name, provider.name)
                                }
                            })
                            .collect();
                        self.suggest = Some(Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            matches,
                            descriptions,
                            kind: SuggestionKind::Models,
                        });
                        return;
                    }
                    CompletionKind::Effort => {
                        let ranked =
                            match_efforts(query, catalogs.current_efforts().unwrap_or_default());
                        if ranked.is_empty() {
                            self.suggest = None;
                            return;
                        }
                        let matches: Vec<String> = ranked
                            .iter()
                            .map(|effort| format!("/effort {}", effort.id))
                            .collect();
                        let descriptions =
                            ranked.iter().map(|effort| effort.name.clone()).collect();
                        self.suggest = Some(Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            matches,
                            descriptions,
                            kind: SuggestionKind::Efforts,
                        });
                        return;
                    }
                    CompletionKind::Skill => {
                        let ranked = match_skills(query, &catalogs.skills);
                        if ranked.is_empty() {
                            self.suggest = None;
                            return;
                        }
                        let matches: Vec<String> = ranked
                            .iter()
                            .map(|skill| format!("/skill:{}", skill.name))
                            .collect();
                        let descriptions = ranked
                            .iter()
                            .map(|skill| skill.description.clone())
                            .collect();
                        self.suggest = Some(Suggestion {
                            query: self.command_prefix().to_owned(),
                            sel: 0,
                            sources: vec![CommandSource::Builtin; matches.len()],
                            matches,
                            descriptions,
                            kind: SuggestionKind::Skills,
                        });
                        return;
                    }
                    CompletionKind::PromptMacro => {}
                    CompletionKind::None => unreachable!("filtered by completion_context"),
                }
            }
        }
        // Command-name popup: "/" or "/set…" without a space.
        let slash = line.starts_with('/') && !line.contains(char::is_whitespace);
        if slash {
            let matched = match_command_catalog(&line[1..], &catalogs.integrated_commands);
            if matched.is_empty() {
                self.suggest = None;
                return;
            }
            self.suggest = Some(Suggestion {
                query: self.command_prefix().to_owned(),
                sel: 0,
                matches: matched
                    .iter()
                    .map(|candidate| candidate.line.clone())
                    .collect(),
                descriptions: matched
                    .iter()
                    .map(|candidate| candidate_description(candidate, |key| tr(self.language, key)))
                    .collect(),
                sources: matched.iter().map(|candidate| candidate.source).collect(),
                kind: SuggestionKind::Commands,
            });
            return;
        }
        self.suggest = None;
    }

    fn model_setting_suggestion(
        &self,
        line: &str,
        reference: &str,
        arguments: &str,
        catalogs: &CatalogModel,
    ) -> Option<Suggestion> {
        if line.contains('\n') {
            return None;
        }
        let (_, model) =
            crate::catalog::resolve_model_reference(&catalogs.model_providers, reference)?;
        let efforts = &model.reasoning.as_ref()?.efforts;
        if efforts.is_empty() {
            return None;
        }
        let arguments = arguments.trim_start();
        let (matches, descriptions, kind) = if let Some((subcommand, query)) =
            arguments.split_once(char::is_whitespace)
        {
            let query = query.trim_start();
            if subcommand != "set-default-effort" || query.contains(char::is_whitespace) {
                return None;
            }
            let ranked = match_efforts(query, efforts);
            (
                ranked
                    .iter()
                    .map(|effort| format!("/model {reference} set-default-effort {}", effort.id))
                    .collect::<Vec<_>>(),
                ranked.iter().map(|effort| effort.name.clone()).collect(),
                SuggestionKind::Efforts,
            )
        } else {
            crate::command_catalog::rank_text(&arguments.to_lowercase(), "set-default-effort")?;
            (
                vec![format!("/model {reference} set-default-effort")],
                vec![tr(self.language, "command.model.set_default_effort")],
                SuggestionKind::Subcommands,
            )
        };
        (!matches.is_empty()).then(|| Suggestion {
            query: self.command_prefix().to_owned(),
            sel: 0,
            sources: vec![CommandSource::Builtin; matches.len()],
            matches,
            descriptions,
            kind,
        })
    }

    fn insert_char(&mut self, c: char) {
        let at = self.cursor;
        self.shift_blocks_for_insert(at, 1);
        self.buf.insert(char_to_byte(&self.buf, at), c);
        self.cursor += 1;
        if let Some(completion) = &mut self.command_completion {
            if at <= completion.end {
                completion.end += 1;
            }
            completion.filled = false;
        }
    }

    fn shift_blocks_for_insert(&mut self, at: usize, count: usize) {
        shift_atomic_ranges(&mut self.paste_blocks, at, count);
        shift_atomic_ranges(&mut self.image_blocks, at, count);
        shift_atomic_ranges(&mut self.files.chips, at, count);
    }

    fn block_ranges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.paste_blocks
            .iter()
            .map(|block| (block.start, block.end))
            .chain(
                self.image_blocks
                    .iter()
                    .map(|block| (block.start, block.end)),
            )
            .chain(
                self.files
                    .chips
                    .iter()
                    .map(|chip| (chip.start(), chip.end())),
            )
    }

    fn block_starting_at(&self, cursor: usize) -> Option<(usize, usize)> {
        self.block_ranges().find(|(start, _)| *start == cursor)
    }

    fn block_ending_at(&self, cursor: usize) -> Option<(usize, usize)> {
        self.block_ranges().find(|(_, end)| *end == cursor)
    }

    fn preceding_block_end(&self, cursor: usize) -> usize {
        self.block_ranges()
            .map(|(_, end)| end)
            .filter(|&end| end <= cursor)
            .max()
            .unwrap_or(0)
    }

    fn remove_range(&mut self, start: usize, end: usize) {
        debug_assert!(start < end);
        let byte_start = char_to_byte(&self.buf, start);
        let byte_end = char_to_byte(&self.buf, end);
        self.buf.replace_range(byte_start..byte_end, "");
        let removed = end - start;
        // Drop any block the removal touched (fully or partially); a block
        // whose content was edited is no longer an atomic paste.
        remove_atomic_ranges(&mut self.paste_blocks, start, end, removed);
        remove_atomic_ranges(&mut self.image_blocks, start, end, removed);
        remove_atomic_ranges(&mut self.files.chips, start, end, removed);
        self.cursor = start;
        if let Some(completion) = &mut self.command_completion {
            completion.end -= end.min(completion.end).saturating_sub(start);
            completion.filled = false;
        }
    }

    /// Ctrl+Backspace / Ctrl+W / Alt+Backspace: delete the word before the cursor
    /// together with the whitespace around it (Windows textbox style, so
    /// repeated presses clear the bar without leaving stray spaces). Paste
    /// blocks are atomic units; CJK ideographs and kana delete one grapheme
    /// at a time because they carry no spaces.
    fn delete_word_back(&mut self) {
        let end = self.cursor;
        if end == 0 {
            return;
        }
        let chars: Vec<char> = self.buf.chars().collect();
        // Check the cursor boundary before inspecting content: trailing
        // whitespace may belong to the atomic paste block itself.
        let unit_start = if let Some((start, _)) = self.block_ending_at(end) {
            start
        } else {
            let trailing_barrier = self.preceding_block_end(end);
            // Whitespace directly before the cursor goes with the word, but
            // the scan may reach, never enter, a preceding paste block.
            let start = back_over_whitespace(&chars, end, trailing_barrier);
            // A paste block ending at the word start is the unit; otherwise
            // the ordinary word scan stops at the nearest block boundary.
            match self.block_ending_at(start) {
                Some((block_start, _)) => block_start,
                None => {
                    if start == 0 {
                        // Only whitespace before the cursor.
                        self.remove_range(0, end);
                        return;
                    }
                    word_unit_start(&self.buf, start).max(trailing_barrier)
                }
            }
        };
        // The whitespace between the unit and whatever precedes it goes too,
        // without crossing into a previous atomic block that ends in space.
        let leading_barrier = self.preceding_block_end(unit_start);
        let final_start = back_over_whitespace(&chars, unit_start, leading_barrier);
        self.remove_range(final_start, end);
    }

    fn move_row_boundary(&mut self, end: bool, width: usize, model_hint: Option<&str>) {
        let (display, hint_range) = self.display_with_model_hint(model_hint);
        let layout = layout::InputLayout::new(&display, width);
        let mut target = if end {
            layout.cursor_at_column(layout.cursor_row, usize::MAX)
        } else {
            layout.chunks[layout.cursor_row].start
        };
        if let Some(range) = display
            .paste_ranges
            .iter()
            .find(|range| range.contains(&target))
        {
            target = if end { range.end } else { range.start };
        }
        if target > hint_range.start {
            target = target
                .saturating_sub(hint_range.len())
                .max(hint_range.start);
        }
        self.cursor = self.display_to_raw_cursor(target);
    }

    fn move_vertical(&mut self, up: bool, width: usize, model_hint: Option<&str>) -> bool {
        let (display, hint_range) = self.display_with_model_hint(model_hint);
        let layout = layout::InputLayout::new(&display, width);
        let column = layout.cursor_column(display.cursor);
        let original_cursor = self.cursor;
        let mut row = layout.cursor_row;
        loop {
            row = if up {
                let Some(previous) = row.checked_sub(1) else {
                    return false;
                };
                previous
            } else if row + 1 < layout.chunks.len() {
                row + 1
            } else {
                return false;
            };
            let mut target = layout.cursor_at_column(row, column);
            if let Some(range) = display
                .paste_ranges
                .iter()
                .find(|range| range.contains(&target))
            {
                target = if !up && layout.row_for_cursor(range.start) <= layout.cursor_row {
                    range.end
                } else {
                    range.start
                };
            }
            let target = if target > hint_range.start {
                target
                    .saturating_sub(hint_range.len())
                    .max(hint_range.start)
            } else {
                target
            };
            self.cursor = self.display_to_raw_cursor(target);
            let (candidate, _) = self.display_with_model_hint(model_hint);
            let candidate_row = layout.row_for_cursor(candidate.cursor);
            if (up && candidate_row < layout.cursor_row)
                || (!up && candidate_row > layout.cursor_row)
            {
                return true;
            }
            self.cursor = original_cursor;
        }
    }

    fn prompt(&self) -> PromptInput {
        self.prompt_with_parts(std::iter::empty())
    }

    fn prompt_with_parts(
        &self,
        replacements: impl Iterator<Item = (usize, usize, PromptPart)>,
    ) -> PromptInput {
        let mut parts = Vec::new();
        let mut raw = 0usize;
        let raw_end = self.buf.trim_end_matches('\n').chars().count();
        let mut ordered: Vec<_> = replacements
            .chain(self.image_blocks.iter().map(|block| {
                (
                    block.start,
                    block.end,
                    PromptPart::Image(block.image.clone()),
                )
            }))
            .collect();
        ordered.sort_by_key(|part| part.0);
        for (start, end, part) in ordered {
            if start > raw_end {
                break;
            }
            let text = self
                .buf
                .chars()
                .skip(raw)
                .take(start.saturating_sub(raw))
                .collect::<String>();
            if !text.is_empty() {
                parts.push(PromptPart::Text(text));
            }
            parts.push(part);
            raw = end;
        }
        let text = self
            .buf
            .chars()
            .skip(raw)
            .take(raw_end.saturating_sub(raw))
            .collect::<String>();
        if !text.is_empty() {
            parts.push(PromptPart::Text(text));
        }
        let mut merged = Vec::new();
        for part in parts {
            match (merged.last_mut(), part) {
                (Some(PromptPart::Text(previous)), PromptPart::Text(text)) => {
                    previous.push_str(&text)
                }
                (_, part) => merged.push(part),
            }
        }
        PromptInput { parts: merged }
    }

    #[cfg(test)]
    fn commit(&mut self) -> InputAction {
        self.commit_with_macros(&Default::default())
    }

    fn commit_with_macros(&mut self, macros: &crate::prompt_macros::PromptMacros) -> InputAction {
        if !self.files.chips.is_empty() {
            return self.file_submission();
        }
        let matched = self.matched_macro(macros).cloned();
        let raw = self.buf.clone();
        let mut prompt = self.prompt();
        if crate::command_catalog::parse_command_line(&raw)
            .is_some_and(|(name, _)| matches!(name, "prompt-macro" | "customprompt"))
            && !prompt.has_images()
        {
            prompt = PromptInput::text(raw.clone());
        }
        if prompt.is_empty() {
            self.suggest = None;
            return InputAction::None;
        }
        let command_line = prompt
            .parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Text(text) => Some(text.as_str()),
                PromptPart::Image(_) => None,
            })
            .collect::<String>();
        let images = prompt
            .parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Image(image) => Some(image.clone()),
                PromptPart::Text(_) => None,
            })
            .collect::<Vec<_>>();
        self.suggest = None;
        self.command_completion = None;
        if images.is_empty()
            && !crate::command_catalog::parse_command_line(&command_line)
                .is_some_and(|(name, _)| name == "customprompt")
        {
            self.push_history(command_line.clone());
        }
        self.hist_idx = None;
        self.buf.clear();
        self.cursor = 0;
        self.paste_blocks.clear();
        self.image_blocks.clear();
        self.draft = None;
        self.draft_paste_blocks.clear();
        self.draft_image_blocks.clear();
        self.files = Default::default();
        self.saved_files = Default::default();
        if self.multiline {
            self.multiline = false;
        }
        if let Some(entry) = matched {
            return InputAction::Macro {
                entry,
                original: PromptInput::text(raw),
                after_turn: false,
            };
        }
        Self::classify(prompt)
    }

    pub(crate) fn classify(prompt: PromptInput) -> InputAction {
        let command_line = prompt
            .parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Text(text) => Some(text.as_str()),
                PromptPart::Image(_) => None,
            })
            .collect::<String>();
        let images = prompt
            .parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Image(image) => Some(image.clone()),
                PromptPart::Text(_) => None,
            })
            .collect::<Vec<_>>();
        if let Some(command) = command_line.strip_prefix('!') {
            InputAction::Shell {
                command: command.to_owned(),
                original: prompt,
            }
        } else if command_line.starts_with('/') && !command_line.starts_with("//") {
            InputAction::Command {
                line: command_line,
                images,
                original: prompt,
            }
        } else {
            InputAction::Send(prompt)
        }
    }

    fn toggle_multiline(&mut self) -> InputAction {
        self.multiline = !self.multiline;
        InputAction::ToggleMultiline
    }

    pub fn push_history(&mut self, text: String) {
        self.history.push(text);
        if self.history.len() > self.history_limit {
            self.history.remove(0);
            self.hist_idx = self.hist_idx.map(|index| index.saturating_sub(1));
        }
    }

    fn navigate_history(&mut self, up: bool, repeat: bool, width: usize, model_hint: Option<&str>) {
        if !self.navigation.browsing() && self.move_vertical(up, width, model_hint) {
            self.navigation = Default::default();
            return;
        }
        if !self.navigation.step(up, self.buf.is_empty(), repeat) {
            return;
        }
        self.suggest = None;
        if up {
            self.history_prev();
        } else {
            self.history_next();
        }
        if self.hist_idx.is_none() {
            self.navigation = Default::default();
        }
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let idx = match self.hist_idx {
            None => self.history.len().saturating_sub(1),
            Some(0) => 0,
            Some(i) => i - 1,
        };
        if self.hist_idx.is_none() {
            self.draft_cursor = self.cursor;
            self.draft = Some(self.buf.clone());
            self.draft_paste_blocks = self.paste_blocks.clone();
            self.draft_image_blocks = self.image_blocks.clone();
            self.saved_files = std::mem::take(&mut self.files);
        }
        self.hist_idx = Some(idx);
        self.buf = self.history[idx].clone();
        self.files = Default::default();
        self.command_completion = None;
        self.cursor = self.buf.chars().count();
        self.paste_blocks.clear();
        self.image_blocks.clear();
    }

    fn history_next(&mut self) {
        let Some(idx) = self.hist_idx else { return };
        if idx + 1 < self.history.len() {
            self.hist_idx = Some(idx + 1);
            self.buf = self.history[idx + 1].clone();
            self.files = Default::default();
            self.paste_blocks.clear();
            self.image_blocks.clear();
        } else {
            self.hist_idx = None;
            self.buf = self.draft.take().unwrap_or_default();
            self.paste_blocks = std::mem::take(&mut self.draft_paste_blocks);
            self.image_blocks = std::mem::take(&mut self.draft_image_blocks);
            self.files = std::mem::take(&mut self.saved_files);
        }
        self.command_completion = None;
        self.cursor = if self.hist_idx.is_none() {
            self.draft_cursor.min(self.buf.chars().count())
        } else {
            self.buf.chars().count()
        };
    }

    fn clear(&mut self) {
        self.navigation = Default::default();
        self.files = Default::default();
        self.temp_paste = None;
        self.buf.clear();
        self.cursor = 0;
        self.suggest = None;
        self.command_completion = None;
        self.paste_blocks.clear();
        self.image_blocks.clear();
    }

    /// The buffer as shown: each atomic paste block collapses into a
    /// placeholder (D24). The returned cursor is a character index into the
    /// returned display text; `paste_ranges` are display-character ranges of
    /// placeholder content.
    fn display_blocks(&self) -> Vec<(usize, usize, String)> {
        let mut blocks = self
            .paste_blocks
            .iter()
            .map(|block| {
                (
                    block.start,
                    block.end,
                    tr_args(
                        self.language,
                        "composer.paste",
                        &[("count", (block.end - block.start).to_string())],
                    ),
                )
            })
            .chain(self.image_blocks.iter().map(|block| {
                (
                    block.start,
                    block.end,
                    image_placeholder(&block.image, self.language),
                )
            }))
            .chain(
                self.files
                    .chips
                    .iter()
                    .map(|chip| (chip.start(), chip.end(), chip.value.label(self.language))),
            )
            .collect::<Vec<_>>();
        blocks.sort_by_key(|(start, _, _)| *start);
        blocks
    }

    pub(crate) fn is_shell_command(&self) -> bool {
        self.buf.starts_with('!')
    }

    pub(crate) fn command_name_range(&self, catalogs: &CatalogModel) -> Range<usize> {
        let Some((name, _)) = crate::command_catalog::parse_command_line(&self.buf) else {
            return 0..0;
        };
        let known = crate::command_catalog::builtin_command(name).is_some()
            || catalogs
                .integrated_commands
                .iter()
                .any(|command| command.name == name)
            || name
                .strip_prefix("skill:")
                .is_some_and(|name| catalogs.skills.iter().any(|skill| skill.name == name));
        let end = 1 + name.chars().count();
        if known && !self.block_ranges().any(|(start, _)| start < end) {
            0..end
        } else {
            0..0
        }
    }

    pub fn model_hint<'a>(&self, config: &Config, catalogs: &'a CatalogModel) -> Option<&'a str> {
        let (letter, _) = crate::model_marks::prefix(&self.buf)?;
        if self.display_blocks().iter().any(|(start, _, _)| *start < 3) {
            return None;
        }
        let (_, model) = catalogs.marked_model(config, letter)?;
        Some(if model.name.is_empty() {
            &model.id
        } else {
            &model.name
        })
    }

    pub fn display_with_model_hint(&self, hint: Option<&str>) -> (InputDisplay, Range<usize>) {
        let mut display = self.display_text();
        let Some(hint) = hint.filter(|_| crate::model_marks::prefix(&display.text).is_some())
        else {
            return (display, 0..0);
        };
        let preview = format!(" {hint}");
        let count = preview.chars().count();
        display.text.insert_str(3, &preview);
        if display.cursor > 3 {
            display.cursor += count;
        }
        for range in &mut display.paste_ranges {
            range.start += count;
            range.end += count;
        }
        (display, 3..3 + count)
    }

    pub fn display_text(&self) -> InputDisplay {
        let blocks = self.display_blocks();
        if blocks.is_empty() {
            return InputDisplay {
                text: self.buf.clone(),
                cursor: self.cursor,
                paste_ranges: Vec::new(),
            };
        }
        let raw_cursor = self.cursor;
        let mut text = String::with_capacity(self.buf.len());
        let mut paste_ranges = Vec::with_capacity(blocks.len());
        let mut cursor = raw_cursor;
        let mut raw = 0usize;
        let mut display_pos = 0usize;
        let mut mapped = false;
        for (start, end, placeholder) in blocks {
            let before = self.buf.chars().skip(raw).take(start - raw);
            for c in before {
                text.push(c);
            }
            let before_len = start - raw;
            if !mapped && raw_cursor <= start {
                cursor = display_pos + (raw_cursor - raw);
                mapped = true;
            }
            display_pos += before_len;
            let placeholder_len = placeholder.chars().count();
            if !mapped && raw_cursor <= end {
                cursor = display_pos + placeholder_len;
                mapped = true;
            }
            text.push_str(&placeholder);
            display_pos += placeholder_len;
            paste_ranges.push(display_pos - placeholder_len..display_pos);
            raw = end;
        }
        for c in self.buf.chars().skip(raw) {
            text.push(c);
        }
        if !mapped {
            cursor = display_pos + (raw_cursor - raw);
        }
        InputDisplay {
            text,
            cursor,
            paste_ranges,
        }
    }

    /// Map a display-character cursor (from `display_text`) back to the
    /// raw-buffer character index, keeping it out of atomic-block interiors.
    fn display_to_raw_cursor(&self, display_cursor: usize) -> usize {
        let blocks = self.display_blocks();
        if blocks.is_empty() {
            return display_cursor;
        }
        let mut raw = 0usize;
        let mut display_pos = 0usize;
        for (start, end, placeholder) in blocks {
            let before = start - raw;
            if display_cursor <= display_pos + before {
                return raw + (display_cursor - display_pos);
            }
            display_pos += before;
            let placeholder_len = placeholder.chars().count();
            if display_cursor < display_pos + placeholder_len {
                return start;
            }
            display_pos += placeholder_len;
            raw = end;
        }
        raw + (display_cursor - display_pos).min(self.buf.chars().count() - raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_catalog::BUILTIN_COMMANDS;
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn state() -> InputState {
        let config = Config::default();
        InputState::new(&config)
    }

    fn image(name: &str) -> PromptImage {
        PromptImage {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
            name: Some(name.into()),
        }
    }

    #[test]
    fn image_blocks_render_atomically_and_truncate_long_names() {
        let mut input = state();
        input.paste_image(image(
            "very-long-图片-capture-filename-that-keeps-going.png",
        ));
        let display = input.display_text();
        assert!(display.text.starts_with("[Image "));
        assert!(display.text.ends_with(".png]"));
        assert!(display.text.contains('…'));
        assert!(UnicodeWidthStr::width(display.text.as_str()) <= IMAGE_NAME_DISPLAY_WIDTH + 8);
        assert_eq!(input.buf, IMAGE_MARKER.to_string());

        input.handle_key(&key(KeyCode::Left), true);
        assert_eq!(input.cursor, 0, "Left skips the complete image block");
        input.handle_key(&key(KeyCode::Right), true);
        assert_eq!(input.cursor, 1, "Right skips the complete image block");
        input.handle_key(&key(KeyCode::Backspace), true);
        assert!(input.buf.is_empty());
        assert!(input.image_blocks.is_empty());

        input.paste_image(image("delete.png"));
        input.handle_key(&key(KeyCode::Left), true);
        input.handle_key(&key(KeyCode::Delete), true);
        assert!(input.buf.is_empty());
        assert!(input.image_blocks.is_empty());
    }

    #[test]
    fn mixed_and_image_only_commits_preserve_order_without_marker_text() {
        let mut input = state();
        input.paste("before ");
        let expected = image("clip.png");
        input.paste_image(expected.clone());
        input.paste(" after");
        let action = input.handle_key(&key(KeyCode::Enter), true);
        assert_eq!(
            action,
            InputAction::Send(PromptInput {
                parts: vec![
                    PromptPart::Text("before ".into()),
                    PromptPart::Image(expected.clone()),
                    PromptPart::Text(" after".into()),
                ],
            })
        );

        input.paste_image(expected.clone());
        assert_eq!(
            input.handle_key(&key(KeyCode::Enter), true),
            InputAction::Send(PromptInput {
                parts: vec![PromptPart::Image(expected.clone())],
            })
        );

        input.restore_prompt(PromptInput {
            parts: vec![PromptPart::Text("x".into()), PromptPart::Image(expected)],
        });
        assert_eq!(input.display_text().text, "x[Image clip.png]");
    }

    #[test]
    fn paste_text_normalizes_windows_line_endings() {
        assert_eq!(normalize_paste_text("a\r\nb\rc\n"), "a\nb\nc\n");
    }

    #[test]
    fn history_search_filters_and_loads() {
        let mut s = state();
        s.history = vec!["hello".into(), "world".into(), "help me".into()];
        s.key_mapping = KeyMapping::from_user_toml("[message]\nhistory_search='f2'").unwrap();
        s.handle_key(&key(KeyCode::F(2)), true);
        assert!(s.search.is_some());
        for c in "he".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&key(KeyCode::Enter), true);
        assert_eq!(s.buf, "help me");
        assert!(s.search.is_none());
    }

    fn path_candidates(paths: &[&str]) -> Vec<crate::path_completion::PathCandidate> {
        paths
            .iter()
            .map(|path| crate::path_completion::PathCandidate {
                path: (*path).into(),
                label: path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned()
                    + if path.ends_with('/') { "/" } else { "" },
            })
            .collect()
    }

    #[test]
    fn path_completion_descends_without_sending_and_preserves_surrounding_text() {
        let mut s = state();
        s.restore_text("看 @ 后面".into());
        s.cursor = 3;
        let request = s.next_path_request("root").unwrap();
        assert!(s.complete_paths(request, path_candidates(&["foo/", "bar/"])));
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.buf, "看 @ 后面", "navigation must not edit the draft");
        assert_eq!(s.handle_key(&key(KeyCode::Tab), true), InputAction::None);
        assert_eq!(s.buf, "看 @bar/ 后面");
        let request = s.next_path_request("root").unwrap();
        assert_eq!(request.query, "bar/");
        s.complete_paths(request, path_candidates(&["bar/c.rs", "bar/d.rs"]));
        assert_eq!(s.handle_key(&key(KeyCode::Enter), true), InputAction::None);
        assert_eq!(s.buf, "看 @bar/c.rs 后面");
        assert!(s.next_path_request("root").is_none());
        assert!(s.suggest.is_none());
        assert!(matches!(
            s.handle_key(&key(KeyCode::Enter), true),
            InputAction::Send(_)
        ));
    }

    #[test]
    fn path_completion_rejects_stale_results_and_escape_stays_closed() {
        let mut s = state();
        s.restore_text("@".into());
        let stale = s.next_path_request("root").unwrap();
        s.handle_key(&key(KeyCode::Char('f')), true);
        let current = s.next_path_request("root").unwrap();
        assert!(!s.complete_paths(stale, path_candidates(&["bar/"])));
        s.complete_paths(current, path_candidates(&["foo/"]));
        s.catalog_changed(&CatalogModel::default());
        assert!(s.suggest.is_some());
        s.handle_key(&key(KeyCode::Esc), true);
        assert_eq!(s.buf, "@f");
        assert!(s.next_path_request("root").is_none());
        assert!(s.suggest.is_none());
        let request = s.next_path_request("other-root").unwrap();
        s.complete_paths(request, path_candidates(&["fresh/"]));
        s.sync_path_workspace("third-root");
        assert!(s.suggest.is_none());
        assert!(s.next_path_request("third-root").is_some());
        s.paste_placeholder_chars = 1;
        s.paste("long paste");
        assert!(s.next_path_request("root").is_none());
    }

    #[test]
    fn path_completion_keeps_quoted_directory_editable() {
        let mut s = state();
        s.restore_text("@".into());
        let request = s.next_path_request("root").unwrap();
        s.complete_paths(request, path_candidates(&["foo bar/"]));
        s.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s.buf, "@\"foo bar/\"");
        s.handle_key(&key(KeyCode::Char('a')), true);
        let request = s.next_path_request("root").unwrap();
        assert_eq!(request.query, "foo bar/a");
        s.complete_paths(request, path_candidates(&["foo bar/a.rs"]));
        s.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s.buf, "@\"foo bar/a.rs\"");
    }

    #[test]
    fn model_prefix_preview_never_enters_editor_history_or_submission() {
        let mut s = state();
        let mut config = Config::default();
        config.model_marks.toggle('i', "p", "luna");
        let catalogs = CatalogModel {
            model_providers: vec![crate::agent::ModelProvider {
                id: "p".into(),
                name: "P".into(),
                models: vec![crate::agent::ModelDescriptor {
                    id: "luna".into(),
                    name: "gpt-5.6-luna".into(),
                    description: None,
                    reasoning: None,
                    context_window: None,
                }],
            }],
            ..Default::default()
        };
        for c in "//i".chars() {
            s.handle_key_with_catalog(&key(KeyCode::Char(c)), true, &catalogs);
        }
        assert!(s.suggest.is_none());
        let hint = s.model_hint(&config, &catalogs);
        let (display, range) = s.display_with_model_hint(hint);
        assert_eq!(display.text, "//i gpt-5.6-luna");
        assert_eq!(display.cursor, 3);
        assert_eq!(range, 3..16);
        assert_eq!(s.buf, "//i");
        for c in " commit".chars() {
            s.handle_key_with_catalog(&key(KeyCode::Char(c)), true, &catalogs);
        }
        let (display, _) = s.display_with_model_hint(s.model_hint(&config, &catalogs));
        assert_eq!(display.text, "//i gpt-5.6-luna commit");
        assert_eq!(display.cursor, display.text.chars().count());
        assert!(
            matches!(s.handle_key_with_catalog(&key(KeyCode::Enter), true, &catalogs),
            InputAction::Send(prompt) if prompt == "//i commit")
        );
        assert_eq!(s.history.last().unwrap(), "//i commit");
        s.restore_text("//i commit".into());
        assert!(s.model_hint(&config, &CatalogModel::default()).is_none());
    }

    #[test]
    fn model_prefix_preview_preserves_atomic_blocks_and_image_payloads() {
        let mut s = state();
        s.restore_text("//i ".into());
        s.paste_placeholder_chars = 2;
        s.paste("中文内容");
        s.paste_image(PromptImage {
            media_type: "image/png".into(),
            data: vec![1, 2],
            name: None,
        });
        let raw = s.display_text();
        let (display, _) = s.display_with_model_hint(Some("luna"));
        assert_eq!(display.cursor, raw.cursor + 5);
        assert_eq!(display.paste_ranges[0].start, raw.paste_ranges[0].start + 5);
        assert_eq!(display.paste_ranges[1].start, raw.paste_ranges[1].start + 5);
        let InputAction::Send(prompt) = s.commit() else {
            panic!("expected prompt")
        };
        assert!(prompt.has_images());
        assert_eq!(prompt.parts[0], PromptPart::Text("//i 中文内容".into()));
    }

    #[test]
    fn tab_completes_commands() {
        let mut s = state();
        for c in "/set".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s.buf, "/settings");
    }

    #[test]
    fn ctrl_c_clears_input_when_non_empty() {
        let mut s = state();
        for c in "abc".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(!s.buf.is_empty());
        let action = s.handle_key(&ctrl('c'), true);
        assert_eq!(action, InputAction::None);
        assert!(s.buf.is_empty(), "Ctrl+C clears the input bar");
    }

    #[test]
    fn ctrl_c_quits_only_when_idle_and_empty() {
        let mut s = state();
        // Running + empty bar: no-op (Esc interrupts instead).
        assert_eq!(s.handle_key(&ctrl('c'), false), InputAction::None);
        // Idle + empty bar: quit.
        assert_eq!(s.handle_key(&ctrl('c'), true), InputAction::Quit);
    }

    #[test]
    fn global_shortcuts_are_not_composer_actions_or_text() {
        let mut s = state();
        for c in ['p', 'y', 'r', 'l', 'e'] {
            assert_eq!(s.handle_key(&ctrl(c), true), InputAction::None);
        }
        assert!(s.buf.is_empty());
        assert!(s.search.is_none());
    }

    #[test]
    fn esc_interrupts_while_running() {
        let mut s = state();
        assert_eq!(
            s.handle_key(&key(KeyCode::Esc), false),
            InputAction::Interrupt
        );
        assert_eq!(s.handle_key(&key(KeyCode::Esc), true), InputAction::None);
    }

    #[test]
    fn exit_commands_are_slash_commands() {
        let mut s = state();
        for c in "/quit".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let action = s.handle_key(&key(KeyCode::Enter), true);
        assert!(
            matches!(action, InputAction::Command { line, images, .. } if line == "/quit" && images.is_empty())
        );
        // All three variants fuzzy-match from "q".
        let m = match_commands("q");
        assert!(
            m.iter().any(|item| item == "/q") && m.iter().any(|item| item == "/quit"),
            "got: {m:?}"
        );
    }

    #[test]
    fn slash_opens_full_command_list() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('/')), true);
        let suggest = s.suggest.as_ref().expect("popup opens on /");
        assert_eq!(suggest.matches.len(), BUILTIN_COMMANDS.len());
        assert_eq!(suggest.query, "/");
        assert_eq!(suggest.sel, 0);
    }

    #[test]
    fn fuzzy_search_ranks_prefix_then_substring_then_fuzzy() {
        let mut s = state();
        s.integrated_commands = ["x-y-z", "axyz", "xyz", "unrelated"]
            .into_iter()
            .map(|name| CommandDescriptor {
                name: name.into(),
                description: String::new(),
                input_hint: None,
            })
            .collect();
        for c in "/xyz".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(
            s.suggest.as_ref().unwrap().matches,
            ["/xyz", "/axyz", "/x-y-z"]
        );
    }

    #[test]
    fn integrated_plugin_command_is_auto_completed_with_its_hint() {
        let mut s = state();
        s.integrated_commands = vec![CommandDescriptor {
            name: "feedback".into(),
            description: "record feedback".into(),
            input_hint: Some("<text>".into()),
        }];
        for c in "/feed".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let suggest = s.suggest.as_ref().expect("plugin command is discovered");
        assert_eq!(suggest.matches, vec!["/feedback"]);
        assert!(suggest.descriptions[0].contains("<text>"));
    }

    #[test]
    fn live_directory_change_refreshes_an_open_popup() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('/')), true);
        s.replace_integrated_commands(vec![CommandDescriptor {
            name: "feedback".into(),
            description: "record feedback".into(),
            input_hint: None,
        }]);
        assert!(s
            .suggest
            .as_ref()
            .unwrap()
            .matches
            .iter()
            .any(|item| item == "/feedback"));
    }

    #[test]
    fn up_down_navigate_and_fill_buffer() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('/')), true);
        let list = s.suggest.as_ref().unwrap().matches.to_vec();
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.buf, list[1], "Down fills the next command");
        assert_eq!(s.suggest.as_ref().unwrap().sel, 1);
        assert_eq!(
            s.suggest.as_ref().unwrap().matches.len(),
            list.len(),
            "list stays open"
        );
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, list[0]);
        assert_eq!(s.cursor, s.buf.chars().count());
    }

    #[test]
    fn up_at_popup_top_recalls_previous_prompt() {
        let mut s = state();
        s.history = vec!["a previous prompt".into()];
        for c in "/set".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(s.suggest.is_some());
        // At the top row, Up must escape the popup and recall the previous
        // prompt instead of wrapping around to the bottom row.
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, "/set");
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, "a previous prompt");
        assert!(s.suggest.is_none(), "popup closes at the boundary");
    }

    #[test]
    fn down_at_popup_bottom_restores_draft_instead_of_wrapping() {
        let mut s = state();
        s.history = vec!["/compact".into()];
        s.handle_key(&key(KeyCode::Char('/')), true);
        // Up at the top row recalls the history entry; the recalled
        // "/compact" reopens a one-row popup whose only row is also the
        // bottom of the list.
        s.handle_key(&key(KeyCode::Up), true);
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, "/compact");
        assert_eq!(s.suggest.as_ref().unwrap().matches.len(), 1);
        // Down on that bottom row must restore the draft ("/") — never
        // wrap around to the first row.
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.buf, "/");
        assert!(s.hist_idx.is_none());
    }

    #[test]
    fn tab_completes_partial_row_before_advancing() {
        // User report: typing "/res" with the "/resume" candidate — the
        // first Tab must complete the highlighted row, not jump to the
        // next candidate in the list.
        let mut s = state();
        for c in "/res".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s.buf, "/resume", "first Tab completes the row");
        let sel = s.suggest.as_ref().unwrap().sel;
        assert_eq!(s.suggest.as_ref().unwrap().matches[sel], "/resume");
        // With several candidates the second Tab advances to the next row.
        let mut s2 = state();
        for c in "/r".chars() {
            s2.handle_key(&key(KeyCode::Char(c)), true);
        }
        s2.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s2.buf, "/read", "first Tab completes");
        s2.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s2.buf, "/reload", "second Tab advances to the next row");
        assert_eq!(s2.suggest.as_ref().unwrap().sel, 1);
    }

    #[test]
    fn esc_restores_typed_query() {
        let mut s = state();
        // "/r" matches several rows so Down stays inside the popup.
        for c in "/r".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(s.suggest.is_some());
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.buf, "/reload");
        s.handle_key(&key(KeyCode::Esc), true);
        assert_eq!(s.buf, "/r", "Esc restores what was typed");
        assert!(s.suggest.is_none());
    }

    #[test]
    fn enter_sends_selected_command() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('/')), true);
        let list = s.suggest.as_ref().unwrap().matches.to_vec();
        s.handle_key(&key(KeyCode::Down), true);
        let action = s.handle_key(&key(KeyCode::Enter), true);
        assert!(
            matches!(action, InputAction::Command { line, images, .. } if line == list[1] && images.is_empty())
        );
        assert!(s.buf.is_empty());
        assert!(s.suggest.is_none());
    }

    #[test]
    fn enter_sends_highlight_even_without_navigation() {
        let mut s = state();
        for c in "/set".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let action = s.handle_key(&key(KeyCode::Enter), true);
        assert!(
            matches!(action, InputAction::Command { line, images, .. } if line == "/settings" && images.is_empty())
        );
    }

    #[test]
    fn space_closes_suggestions() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('/')), true);
        assert!(s.suggest.is_some());
        s.handle_key(&key(KeyCode::Char('s')), true);
        assert!(s.suggest.is_some());
        s.handle_key(&key(KeyCode::Char(' ')), true);
        assert!(s.suggest.is_none());
    }

    #[test]
    fn history_subcommands_are_described_filtered_and_fill_without_execution() {
        let mut s = state();
        for c in "/history ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let suggest = s.suggest.as_ref().unwrap();
        assert_eq!(suggest.kind, SuggestionKind::Subcommands);
        assert_eq!(
            suggest.matches,
            [
                "/history show",
                "/history path",
                "/history copy",
                "/history copy-10"
            ]
        );
        assert!(suggest
            .descriptions
            .iter()
            .all(|description| !description.is_empty()));
        let mut filtered = state();
        for c in "/history cop".chars() {
            filtered.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(
            filtered.suggest.as_ref().unwrap().matches,
            ["/history copy", "/history copy-10"]
        );
        filtered.handle_key(&key(KeyCode::Down), true);
        assert_eq!(filtered.buf, "/history copy-10");
        assert_eq!(
            filtered.handle_key(&key(KeyCode::Esc), true),
            InputAction::None
        );
        assert_eq!(filtered.buf, "/history cop");
    }

    fn sample_skills() -> Vec<Skill> {
        vec![
            Skill {
                name: "brooks-audit".into(),
                description: "Audit architecture".into(),
            },
            Skill {
                name: "code-review".into(),
                description: "Review a change".into(),
            },
            Skill {
                name: "imagegen".into(),
                description: "Generate an image".into(),
            },
        ]
    }

    #[test]
    fn skill_command_immediately_opens_skill_completion() {
        let mut s = state();
        s.skills = sample_skills();
        for c in "/skill".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let suggest = s.suggest.as_ref().expect("skill roster opens at /skill");
        assert_eq!(suggest.kind, SuggestionKind::Skills);
        assert_eq!(
            suggest.matches,
            vec![
                "/skill:brooks-audit",
                "/skill:code-review",
                "/skill:imagegen"
            ]
        );
        assert_eq!(suggest.descriptions[0], "Audit architecture");
    }

    #[test]
    fn skill_completion_filters_colon_and_space_forms_to_canonical_colon() {
        let mut colon = state();
        colon.skills = sample_skills();
        for c in "/skill:aud".chars() {
            colon.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(
            colon.suggest.as_ref().unwrap().matches,
            vec!["/skill:brooks-audit"]
        );

        let mut space = state();
        space.skills = sample_skills();
        for c in "/skill image".chars() {
            space.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(
            space.suggest.as_ref().unwrap().matches,
            vec!["/skill:imagegen"]
        );
    }

    #[test]
    fn skill_with_trailing_prompt_is_not_replaced_by_completion_on_enter() {
        for pasted in [false, true] {
            let mut s = state();
            s.skills = sample_skills();
            let line = "/skill:code-review 检查这段代码 AAAAAAAA";
            if pasted {
                s.paste(line);
            } else {
                for c in line.chars() {
                    s.handle_key(&key(KeyCode::Char(c)), true);
                }
            }
            let action = s.handle_key(&key(KeyCode::Enter), true);
            assert!(matches!(action, InputAction::Command { line: sent, .. } if sent == line));
        }
    }

    #[test]
    fn skill_directory_change_refreshes_an_open_popup() {
        let mut s = state();
        for c in "/skill".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(s.suggest.is_none());
        s.replace_skills(sample_skills());
        assert_eq!(s.suggest.as_ref().unwrap().kind, SuggestionKind::Skills);
    }

    fn sample_model_catalog() -> CatalogModel {
        CatalogModel {
            model_providers: vec![
                ModelProvider {
                    id: "anthropic".into(),
                    name: "Anthropic".into(),
                    models: vec![ModelDescriptor {
                        id: "claude-sonnet".into(),
                        name: "Claude Sonnet".into(),
                        description: None,
                        context_window: None,
                        reasoning: None,
                    }],
                },
                ModelProvider {
                    id: "openrouter".into(),
                    name: "OpenRouter".into(),
                    models: vec![ModelDescriptor {
                        id: "anthropic/claude-sonnet".into(),
                        name: "Claude Sonnet (OpenRouter)".into(),
                        description: None,
                        context_window: None,
                        reasoning: None,
                    }],
                },
            ],
            ..CatalogModel::default()
        }
    }

    #[test]
    fn compaction_model_completion_preserves_the_subcommand() {
        let mut input = state();
        let catalogs = sample_model_catalog();
        for character in "/compact set-model openr".chars() {
            input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
        }
        assert_eq!(
            input.suggest.as_ref().unwrap().matches,
            vec!["/compact set-model openrouter/anthropic/claude-sonnet"]
        );
    }

    #[test]
    fn model_space_opens_canonical_model_completion() {
        let mut input = state();
        let catalogs = sample_model_catalog();
        for character in "/model ".chars() {
            input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
        }

        let suggest = input
            .suggest
            .as_ref()
            .expect("model popup opens after /model<space>");
        assert_eq!(suggest.kind, SuggestionKind::Models);
        assert_eq!(
            suggest.matches,
            vec![
                "/model anthropic/claude-sonnet",
                "/model openrouter/anthropic/claude-sonnet"
            ]
        );
        assert_eq!(suggest.query, "/model ");
    }

    #[test]
    fn model_completion_fuzzy_matches_id_provider_and_name() {
        let catalogs = sample_model_catalog();
        for (query, expected) in [
            ("/model openr", "/model openrouter/anthropic/claude-sonnet"),
            (
                "/model (OpenRouter)",
                "/model openrouter/anthropic/claude-sonnet",
            ),
        ] {
            let mut input = state();
            for character in query.chars() {
                input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
            }
            assert_eq!(
                input.suggest.as_ref().unwrap().matches,
                vec![expected.to_owned()]
            );
        }
    }

    fn sample_effort_catalog() -> CatalogModel {
        CatalogModel {
            current_model: Some(crate::agent::ModelSelection {
                provider: "openai".into(),
                model: "gpt".into(),
                reasoning_effort: Some("medium".into()),
            }),
            model_providers: vec![ModelProvider {
                id: "openai".into(),
                name: "OpenAI".into(),
                models: vec![ModelDescriptor {
                    id: "gpt".into(),
                    name: "GPT".into(),
                    description: None,
                    context_window: None,
                    reasoning: Some(crate::agent::ModelReasoning {
                        efforts: vec![
                            ReasoningEffort {
                                id: "low".into(),
                                name: "Low".into(),
                                description: None,
                            },
                            ReasoningEffort {
                                id: "medium".into(),
                                name: "Balanced".into(),
                                description: None,
                            },
                            ReasoningEffort {
                                id: "xhigh".into(),
                                name: "Maximum".into(),
                                description: None,
                            },
                        ],
                        default_effort: Some("medium".into()),
                    }),
                }],
            }],
            ..CatalogModel::default()
        }
    }

    #[test]
    fn model_default_effort_completion_uses_target_not_current_route() {
        let mut catalogs = sample_effort_catalog();
        let mut other = catalogs.model_providers[0].clone();
        other.id = "other".into();
        other.models[0].id = "vendor/other-model".into();
        other.models[0]
            .reasoning
            .as_mut()
            .unwrap()
            .efforts
            .truncate(1);
        catalogs.model_providers.push(other);
        for (line, expected) in [
            ("/model gpt ", vec!["/model gpt set-default-effort"]),
            (
                "/model openai/gpt set-d",
                vec!["/model openai/gpt set-default-effort"],
            ),
            (
                "/model other/vendor/other-model set-default-effort ",
                vec!["/model other/vendor/other-model set-default-effort low"],
            ),
            (
                "/model gpt set-default-effort max",
                vec!["/model gpt set-default-effort xhigh"],
            ),
            ("/model unknown set-default-effort ", vec![]),
            ("/model gpt unknown ", vec![]),
            ("/model gpt set-default-effort low extra", vec![]),
        ] {
            let mut input = state();
            for character in line.chars() {
                input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
            }
            let actual = input
                .suggest
                .as_ref()
                .map(|s| s.matches.clone())
                .unwrap_or_default();
            assert_eq!(actual, expected, "{line}");
        }
        catalogs.model_providers[1].models[0].id = "gpt".into();
        let mut input = state();
        input.buf = "/model gpt set-default-effort ".into();
        input.refresh_suggest(&catalogs);
        assert!(
            input.suggest.is_none(),
            "ambiguous bare ids have no effort completion"
        );
        input.buf = "/model other/gpt set-default-effort ".into();
        input.refresh_suggest(&catalogs);
        assert_eq!(
            input.suggest.unwrap().matches,
            ["/model other/gpt set-default-effort low"]
        );
    }

    #[test]
    fn model_default_effort_completion_tab_and_escape_preserve_typed_query() {
        let catalogs = sample_effort_catalog();
        let mut input = state();
        for character in "/model gpt set-d".chars() {
            input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
        }
        input.handle_key_with_catalog(&key(KeyCode::Tab), true, &catalogs);
        assert_eq!(input.buf, "/model gpt set-default-effort");
        for character in " max".chars() {
            input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
        }
        input.handle_key_with_catalog(&key(KeyCode::Tab), true, &catalogs);
        assert_eq!(input.buf, "/model gpt set-default-effort xhigh");
        input.handle_key_with_catalog(&key(KeyCode::Esc), true, &catalogs);
        assert_eq!(input.buf, "/model gpt set-default-effort max");
        assert!(input.suggest.is_none());
    }

    #[test]
    fn effort_space_opens_current_model_effort_completion() {
        let catalogs = sample_effort_catalog();
        let mut input = state();
        for character in "/effort ".chars() {
            input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
        }

        let suggest = input
            .suggest
            .as_ref()
            .expect("effort popup opens after /effort<space>");
        assert_eq!(suggest.kind, SuggestionKind::Efforts);
        assert_eq!(
            suggest.matches,
            vec!["/effort low", "/effort medium", "/effort xhigh"]
        );
        assert_eq!(suggest.descriptions, vec!["Low", "Balanced", "Maximum"]);
    }

    #[test]
    fn effort_completion_fuzzy_matches_id_and_display_name() {
        let catalogs = sample_effort_catalog();
        for (query, expected) in [
            ("/effort xh", "/effort xhigh"),
            ("/effort max", "/effort xhigh"),
        ] {
            let mut input = state();
            for character in query.chars() {
                input.handle_key_with_catalog(&key(KeyCode::Char(character)), true, &catalogs);
            }
            assert_eq!(
                input.suggest.as_ref().unwrap().matches,
                vec![expected.to_owned()]
            );
        }
    }

    fn sample_modes() -> Vec<NewMode> {
        vec![
            NewMode {
                id: "standard".into(),
                name: Some("标准模式".into()),
                description: Some("功能完整".into()),
            },
            NewMode {
                id: "code".into(),
                name: Some("PTC 模式".into()),
                description: None,
            },
            NewMode {
                id: "minimal".into(),
                name: Some("极简模式".into()),
                description: Some("双工具".into()),
            },
            NewMode {
                id: "cordis".into(),
                name: Some("创造模式".into()),
                description: None,
            },
        ]
    }

    #[test]
    fn new_space_opens_mode_popup() {
        let mut s = state();
        s.new_modes = sample_modes();
        for c in "/new ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let suggest = s
            .suggest
            .as_ref()
            .expect("mode popup opens after /new<space>");
        assert_eq!(suggest.kind, SuggestionKind::Modes);
        assert_eq!(suggest.matches.len(), 4, "empty query lists every mode");
        assert_eq!(suggest.matches[0], "/new standard", "roster order is kept");
        assert_eq!(suggest.descriptions[0], "标准模式");
        assert_eq!(suggest.query, "/new ");
        assert_eq!(suggest.sel, 0);
    }

    #[test]
    fn new_mode_query_filters_by_id_and_name() {
        let mut s = state();
        s.new_modes = sample_modes();
        for c in "/new m".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        let suggest = s.suggest.as_ref().expect("popup stays for a partial mode");
        assert_eq!(suggest.matches, vec!["/new minimal"], "id prefix match");
        assert_eq!(suggest.descriptions, vec!["极简模式"]);
        // 创造模式 matches by its display name (substring), not its id.
        let mut s2 = state();
        s2.new_modes = sample_modes();
        for c in "/new 创造".chars() {
            s2.handle_key(&key(KeyCode::Char(c)), true);
        }
        let suggest2 = s2.suggest.as_ref().expect("name match opens the popup");
        assert_eq!(suggest2.matches, vec!["/new cordis"]);
    }

    #[test]
    fn new_mode_popup_closes_without_roster_or_on_second_space() {
        let mut s = state();
        for c in "/new ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(
            s.suggest.is_none(),
            "no popup until the bridge sends the presets roster"
        );
        s.new_modes = sample_modes();
        s.handle_key(&key(KeyCode::Char('m')), true);
        assert!(s.suggest.is_some());
        s.handle_key(&key(KeyCode::Char(' ')), true);
        assert!(
            s.suggest.is_none(),
            "a second space leaves the command line"
        );
    }

    #[test]
    fn new_mode_navigation_and_enter_send_the_mode() {
        let mut s = state();
        s.new_modes = sample_modes();
        for c in "/new ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.buf, "/new code", "Down fills the next mode");
        let action = s.handle_key(&key(KeyCode::Enter), true);
        assert!(
            matches!(action, InputAction::Command { line, images, .. } if line == "/new code" && images.is_empty())
        );
        assert!(s.buf.is_empty());
        assert!(s.suggest.is_none());
    }

    #[test]
    fn new_mode_tab_cycles_and_esc_restores_query() {
        let mut s = state();
        s.new_modes = sample_modes();
        for c in "/new m".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(s.suggest.is_some());
        // Tab on a partial buffer completes the highlighted row (with a
        // single match that fills "/new minimal"); a second Tab would
        // cycle the one-row list in place.
        s.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s.buf, "/new minimal");
        s.handle_key(&key(KeyCode::Esc), true);
        assert_eq!(s.buf, "/new m", "Esc restores the typed query");
        assert!(s.suggest.is_none());
    }

    #[test]
    fn new_tab_fills_first_mode_when_popup_is_closed() {
        let mut s = state();
        s.new_modes = sample_modes();
        for c in "/new ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(s.suggest.is_some(), "popup opens on the space");
        // The popup is open, so Tab cycles instead of filling the first
        // match; Esc first, then Tab opens a fresh popup on row 0.
        s.handle_key(&key(KeyCode::Esc), true);
        s.handle_key(&key(KeyCode::Tab), true);
        assert_eq!(s.buf, "/new standard", "Tab fills the first mode");
    }

    #[test]
    fn enter_always_sends_even_with_legacy_config_false() {
        let mut config = Config::default();
        config.enter_sends = false;
        let mut s = InputState::new(&config);
        s.handle_key(&key(KeyCode::Char('a')), true);
        assert_eq!(
            s.handle_key(&key(KeyCode::Enter), true),
            InputAction::Send("a".into())
        );
        assert!(s.buf.is_empty());
    }

    #[test]
    fn ctrl_enter_marks_an_ordinary_prompt_for_after_turn_delivery() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('a')), false);
        assert_eq!(
            s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL), false,),
            InputAction::SendAfterTurn("a".into())
        );
    }

    #[test]
    fn shift_enter_inserts_newline() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('a')), true);
        let action = s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), true);
        assert_eq!(action, InputAction::None, "Shift+Enter must not send");
        assert_eq!(s.buf, "a\n");
        assert!(s.multiline);
        // A second Shift+Enter keeps breaking lines.
        s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), true);
        assert_eq!(s.buf, "a\n\n");
        // Plain Enter still sends, even in multiline mode.
        let action = s.handle_key(&key(KeyCode::Enter), true);
        assert!(matches!(action, InputAction::Send(text) if text == "a"));
        assert!(!s.multiline);
        assert!(s.buf.is_empty());
    }

    #[test]
    fn enter_after_newline_sends_multiline_content() {
        use crate::key_mapping::Platform;
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        for (platform, newline) in [
            (Platform::Other, shift_enter),
            (Platform::Mac, shift_enter),
            (Platform::Mac, ctrl('j')),
        ] {
            let mut s = state();
            s.key_mapping = KeyMapping::from_user_toml_for("", platform).unwrap();
            s.handle_key(&key(KeyCode::Char('a')), true);
            assert_eq!(s.handle_key(&newline, true), InputAction::None);
            s.handle_key(&key(KeyCode::Char('b')), true);
            let action = s.handle_key(&key(KeyCode::Enter), true);
            assert!(matches!(action, InputAction::Send(text) if text == "a\nb"));
            assert!(!s.multiline);
        }
    }

    #[test]
    fn shift_enter_closes_suggestion_and_breaks() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('/')), true);
        assert!(s.suggest.is_some());
        let action = s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), true);
        assert_eq!(
            action,
            InputAction::None,
            "popup Enter must not fire on Shift+Enter"
        );
        assert!(s.suggest.is_none());
        assert_eq!(s.buf, "/\n");
    }

    #[test]
    fn alt_enter_toggles_multiline() {
        let mut s = state();
        s.handle_key(&key(KeyCode::Char('a')), true);
        let action = s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT), true);
        assert_eq!(action, InputAction::ToggleMultiline);
        assert!(s.multiline);
        let action = s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT), true);
        assert_eq!(action, InputAction::ToggleMultiline);
        assert!(!s.multiline);
    }

    #[test]
    fn paste_over_threshold_becomes_block() {
        let mut s = state();
        s.paste_placeholder_chars = 5;
        s.paste("123456");
        assert_eq!(
            s.paste_blocks.len(),
            1,
            "paste over the threshold becomes a block"
        );
        let display = s.display_text();
        assert_eq!(display.text, "[6 text pasted]");
        assert_eq!(display.paste_ranges.len(), 1);
        assert_eq!(display.cursor, display.text.chars().count());
        assert_eq!(s.cursor, 6, "cursor sits at the end of the block");
        // A short paste stays ordinary text.
        let mut s2 = state();
        s2.paste_placeholder_chars = 5;
        s2.paste("12345");
        assert!(s2.paste_blocks.is_empty());
        assert_eq!(s2.display_text().text, "12345");
    }

    /// A paste block between typed text stays atomic: the cursor skips it
    /// as one unit, Backspace/Delete remove the whole block, and surrounding
    /// text remains editable.
    #[test]
    fn paste_block_cursor_is_atomic() {
        let mut s = state();
        s.paste_placeholder_chars = 5;
        for c in "ab".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.paste("123456");
        for c in "cd".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(s.buf, "ab123456cd");
        // Left walks up to the block boundary, then skips it whole.
        s.handle_key(&key(KeyCode::Left), true);
        assert_eq!(s.cursor, 9, "Left moves before 'd'");
        s.handle_key(&key(KeyCode::Left), true);
        assert_eq!(s.cursor, 8, "Left stops at the block end");
        s.handle_key(&key(KeyCode::Left), true);
        assert_eq!(s.cursor, 2, "Left skips across the block");
        // Right from the front jumps to the very end of the block.
        s.handle_key(&key(KeyCode::Right), true);
        assert_eq!(s.cursor, 8, "Right skips across the block");
        // Backspace removes the whole block, keeping surrounding text.
        s.handle_key(&key(KeyCode::Backspace), true);
        assert_eq!(s.buf, "abcd");
        assert!(s.paste_blocks.is_empty());
        assert_eq!(s.cursor, 2);
        // Delete before the block removes it too.
        s.paste("123456");
        s.handle_key(&key(KeyCode::Left), true);
        s.handle_key(&key(KeyCode::Delete), true);
        assert_eq!(s.buf, "abcd");
        assert!(s.paste_blocks.is_empty());
    }

    /// Ctrl+Backspace/Ctrl+W deletes the word before the cursor together with the
    /// whitespace between it and the cursor (Windows textbox style).
    #[test]
    fn ctrl_backspace_deletes_word_with_whitespace() {
        let ctrl_bs = KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL);
        let mut s = state();
        for c in "hello world".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "hello");
        assert_eq!(s.cursor, 5);
        // A second press clears the bar without leaving stray spaces.
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        // Multiple spaces collapse in one press.
        let mut s = state();
        for c in "a   b".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "a");
        // Trailing whitespace takes the word before it with it.
        let mut s = state();
        for c in "a   ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        // Mid-word deletes only the part before the cursor.
        let mut s = state();
        for c in "hello".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&key(KeyCode::Left), true);
        s.handle_key(&key(KeyCode::Left), true);
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "lo");
        assert_eq!(s.cursor, 0);
    }

    /// CJK ideographs and kana delete one grapheme per press; Latin runs stay
    /// whole words; symbol runs are their own unit.
    #[test]
    fn ctrl_backspace_word_units() {
        let ctrl_bs = KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL);
        // CJK: one grapheme per press.
        let mut s = state();
        for c in "你好世界".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "你好世");
        // Mixed: the CJK grapheme is its own unit, then the Latin word.
        let mut s = state();
        for c in "hello你好".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "hello你");
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "hello");
        // snake_case is one word (underscore is a word character).
        let mut s = state();
        for c in "foo_bar".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        // A symbol run is one unit; its separating space goes with it.
        let mut s = state();
        for c in "foo ...".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "foo");
        // Combining marks remain attached to their base word.
        let mut s = state();
        for c in "cafe\u{301}".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        // Script_Extensions recognizes halfwidth kana outside the old ranges.
        let mut s = state();
        for c in "ｶﾅ".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "ｶ");
        // Supplementary kana and current Han extensions use the same property
        // path instead of depending on manually updated scalar ranges.
        let mut s = state();
        for c in "\u{1aff0}\u{1aff1}".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "\u{1aff0}");
        let mut s = state();
        for c in "\u{2ebf0}\u{2ebf1}".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "\u{2ebf0}");
    }

    /// Alt/Option+Backspace (the macOS delete-word gesture) shares the
    /// Ctrl+Backspace path.
    #[test]
    fn alt_backspace_deletes_word() {
        let mut s = state();
        for c in "hello world".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT), true);
        assert_eq!(s.buf, "hello");
    }

    /// Windows Terminal sends Ctrl+W's byte for Ctrl+Backspace, so Ctrl+W
    /// shares the delete-word path.
    #[test]
    fn ctrl_w_deletes_word() {
        let mut s = state();
        for c in "hello world".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(
            &KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
            true,
        );
        assert_eq!(s.buf, "hello");
        // Plain 'w' still types normally.
        s.handle_key(&key(KeyCode::Char('w')), true);
        assert_eq!(s.buf, "hellow");
    }

    /// Ctrl+Backspace treats a paste block as one atomic word unit.
    #[test]
    fn ctrl_backspace_deletes_paste_block_whole() {
        let ctrl_bs = KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL);
        let mut s = state();
        s.paste_placeholder_chars = 5;
        for c in "ab".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.paste("123456");
        for c in "cd".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        // "cd" goes first as an ordinary word.
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "ab123456");
        assert_eq!(s.paste_blocks.len(), 1);
        // The block is the next unit and is removed whole.
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "ab");
        assert!(s.paste_blocks.is_empty());
        assert_eq!(s.cursor, 2);
        // Whitespace after a block goes with the block.
        let mut s = state();
        s.paste_placeholder_chars = 5;
        s.paste("123456");
        s.handle_key(&key(KeyCode::Char(' ')), true);
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        assert!(s.paste_blocks.is_empty());
        // Whitespace inside the block cannot let the scan partially enter it.
        let mut s = state();
        s.paste_placeholder_chars = 5;
        s.paste("foo bar ");
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        assert!(s.paste_blocks.is_empty());
        // A following typed word is deleted without consuming trailing
        // whitespace that belongs to the preceding block.
        let mut s = state();
        s.paste_placeholder_chars = 5;
        s.paste("123456 ");
        for c in "word".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "123456 ");
        assert_eq!(s.paste_blocks, vec![PasteBlock { start: 0, end: 7 }]);
        s.handle_key(&ctrl_bs, true);
        assert_eq!(s.buf, "");
        assert!(s.paste_blocks.is_empty());
    }

    /// Two paste blocks are independently atomic; deleting one leaves the
    /// other's range shifted correctly.
    #[test]
    fn multiple_paste_blocks_are_independent() {
        let mut s = state();
        s.paste_placeholder_chars = 5;
        s.paste("AAAAAA");
        for c in "xy".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.paste("BBBBBB");
        assert_eq!(s.buf, "AAAAAAxyBBBBBB");
        assert_eq!(s.paste_blocks.len(), 2);
        let display = s.display_text();
        assert_eq!(display.text, "[6 text pasted]xy[6 text pasted]");
        assert_eq!(display.paste_ranges.len(), 2);
        // Backspace at the end removes only the second block.
        s.handle_key(&key(KeyCode::Backspace), true);
        assert_eq!(s.buf, "AAAAAAxy");
        assert_eq!(s.paste_blocks.len(), 1);
        assert_eq!(s.paste_blocks[0].end, 6);
        // Enter sends the full expanded content verbatim.
        let action = s.handle_key(&key(KeyCode::Enter), true);
        assert!(matches!(action, InputAction::Send(text) if text == "AAAAAAxy"));
    }

    #[test]
    fn multiple_paste_blocks_map_cursor_to_placeholder_boundaries() {
        let mut s = state();
        s.paste_placeholder_chars = 5;
        s.paste("AAAAAA");
        for c in "xy".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.paste("BBBBBB");
        let expected = "[6 text pasted]xy[6 text pasted]";

        // Cursor after the first block sits at the first placeholder end, not
        // inside a later placeholder.
        s.cursor = 6;
        let display = s.display_text();
        assert_eq!(display.text, expected);
        assert_eq!(display.cursor, "[6 text pasted]".chars().count());

        // Cursor before the second block sits at the second placeholder start.
        s.cursor = 8;
        let display = s.display_text();
        assert_eq!(display.text, expected);
        assert_eq!(display.cursor, "[6 text pasted]xy".chars().count());

        // A cursor forced into a block still snaps to that block's placeholder end.
        s.cursor = 3;
        let display = s.display_text();
        assert_eq!(display.text, expected);
        assert_eq!(display.cursor, "[6 text pasted]".chars().count());
    }

    /// A paste inside multiline content keeps Up/Down line movement working:
    /// the cursor maps through the placeholder and never rests inside it.
    #[test]
    fn multiline_navigation_maps_through_paste_block() {
        let mut s = state();
        s.paste_placeholder_chars = 5;
        for c in "ab".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), true);
        s.paste("123456");
        s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), true);
        for c in "cd".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(s.buf, "ab\n123456\ncd");
        assert_eq!(s.cursor, 12);
        // Up from the last line lands on the placeholder line, snapped to
        // the block start (pi's snap-to-marker-start behavior).
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.cursor, 3, "cursor snaps to the block start");
        // Up again reaches the first line.
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.cursor, 0);
        // Down maps back onto the placeholder line without entering it.
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.cursor, 3);
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.cursor, 10);
    }

    /// Typed text over the threshold stays ordinary (the block is for
    /// pastes only).
    #[test]
    fn typed_long_text_is_not_a_block() {
        let mut s = state();
        s.paste_placeholder_chars = 5;
        for c in "123456".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert!(s.paste_blocks.is_empty());
        assert_eq!(s.display_text().text, "123456");
        assert_eq!(s.cursor, 6);
    }

    /// Shift+Enter multiline: Up/Down move between lines instead of walking
    /// history.
    #[test]
    fn multiline_up_down_move_between_lines() {
        let mut s = state();
        for c in "ab".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        s.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), true);
        for c in "cd".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(s.buf, "ab\ncd");
        assert_eq!(s.cursor, 5);
        // Up → end of the previous line.
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.cursor, 2);
        // Up again → no-op (already on the first line).
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.cursor, 2);
        // Down → end of the next line.
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.cursor, 5);
        // Down again → no-op (last line).
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.cursor, 5);
        // History is untouched in multiline mode.
        s.history = vec!["old".into()];
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.cursor, 2);
        assert_eq!(s.buf, "ab\ncd", "Up moves lines, not history");
    }

    #[test]
    fn editing_a_recalled_prompt_restores_wrapped_row_navigation() {
        let mut s = state();
        s.history = vec!["older".into(), "abcdefgh".into()];
        let catalogs = s.test_catalogs();
        for (code, cursor) in [
            (KeyCode::Up, 8),
            (KeyCode::Left, 7),
            (KeyCode::Up, 4),
            (KeyCode::Up, 1),
            (KeyCode::Up, 1),
            (KeyCode::Down, 4),
            (KeyCode::Up, 1),
            (KeyCode::Up, 1),
            (KeyCode::Char('x'), 2),
            (KeyCode::Up, 2),
        ] {
            s.handle_key_with_layout(&key(code), true, &catalogs, 3, None);
            assert_eq!(s.cursor, cursor, "after {code:?}");
        }
        assert_eq!(s.buf, "axbcdefgh");
        s.handle_key_with_layout(&key(KeyCode::Up), true, &catalogs, 3, None);
        assert_eq!(s.buf, "older");
    }

    #[test]
    fn multiline_boundaries_switch_prompt_history() {
        let mut s = state();
        s.history = vec!["older".into(), "new\ner".into()];
        s.restore_text("ab\ncd\nef".into());
        s.multiline = true;
        for cursor in [5, 2, 2] {
            s.handle_key(&key(KeyCode::Up), true);
            assert_eq!(s.cursor, cursor);
        }
        let mut held = key(KeyCode::Up);
        held.kind = crossterm::event::KeyEventKind::Repeat;
        s.handle_key(&held, true);
        assert_eq!(s.buf, "ab\ncd\nef");
        s.handle_key(&key(KeyCode::Left), true);
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, "ab\ncd\nef");
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, "new\ner");
        s.handle_key(&key(KeyCode::Up), true);
        assert_eq!(s.buf, "older");
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(s.buf, "new\ner");
        s.handle_key(&key(KeyCode::Down), true);
        assert_eq!(
            s.buf, "ab\ncd\nef",
            "Down at the history end restores the draft"
        );
        assert_eq!(s.cursor, 1);
    }

    /// Regression: inserting/removing CJK characters used to panic because
    /// `String::insert`/`remove` need byte indices while `cursor` is a char
    /// index. Typing the second multi-byte char crashed the program.
    #[test]
    fn cjk_insert_and_delete_are_char_boundary_safe() {
        let mut s = state();
        for c in "你好".chars() {
            s.handle_key(&key(KeyCode::Char(c)), true);
        }
        assert_eq!(s.buf, "你好");
        assert_eq!(s.cursor, 2);
        // Insert between the two chars.
        s.handle_key(&key(KeyCode::Left), true);
        s.handle_key(&key(KeyCode::Char('中')), true);
        assert_eq!(s.buf, "你中好");
        assert_eq!(s.cursor, 2);
        // Backspace removes the inserted char.
        s.handle_key(&key(KeyCode::Backspace), true);
        assert_eq!(s.buf, "你好");
        assert_eq!(s.cursor, 1);
        // Delete removes the char ahead.
        s.handle_key(&key(KeyCode::Delete), true);
        assert_eq!(s.buf, "你");
        assert_eq!(s.cursor, 1);
    }
}
