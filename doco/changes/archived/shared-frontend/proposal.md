<!-- doco:lifecycle v=1 created-at=2026-12-14T09:11:17Z completed-at=2026-12-21T07:24:54Z archived-at=2026-12-21T07:29:30Z -->
# shared-frontend

## Purpose
The terminal and desktop clients interpret the same content and user intent separately. Terminal output colors drift, command and code lexers disagree, and desktop shortcuts, menus and help can contradict each other. Users need to change shortcuts directly in desktop Settings without breaking their terminal configuration.

## Scope and acceptance
- Both clients consume a framework-independent `e-frontend` workspace crate for semantic highlighting and key bindings. No client depends on the other. Shared ANSI, command, JSON, language and grammar processing preserve text, copy behavior, theme changes and bounded fallback. Tool terminal output uses Umber for plain and Bark for explicit foreground in Ferra.
- Share action registration, chord parsing, configuration, scope resolution, conflict diagnostics and effective shortcut labels. Keep native focus, event adapters, rendering and effects local. Existing TUI key files and actions remain valid. One `key_mapping.toml` supports common and frontend-specific overrides, including distinct defaults.
- Route existing desktop application shortcuts and core conversation keys through this system. Add focus-aware cancellation, paging and top/bottom navigation, after-turn sending, model/effort selection and help. Keep native text editing, IME, approvals and modal ownership safe.
- Desktop Settings includes a real localized keyboard shortcuts editor: find actions, inspect effective bindings, record or replace shortcuts, disable, reset, detect conflicts and persist changes across restart. Edits take effect without restart and do not rewrite unrelated configuration. Help and menu hints follow actual bindings.
- Verify both clients and document the shared boundary, key file and workflows. The broader audit is a roadmap: no new command palette, sequences/macros, global approval keys, full-text search, full preview document, math renderer, or UI framework unification here.

## Result
Delivered the UI-neutral frontend library for semantic highlighting, action bindings and effective key labels. Desktop and terminal use the shared registry while retaining native input and effects. Scoped tests, paired builds and architecture checks passed. An in-process GPUI fixture exercised editable shortcuts, navigation and queue actions; an IPC peer verified ASAP and AfterTurn routing. Physical keyboard, OS IME and visible-window checks were not performed.
