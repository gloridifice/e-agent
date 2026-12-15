# Implementation design

## 1. Baseline and goals
Desktop uses numeric layout keys (0 for projects) and currently assumes every other tab is a chat. The shared registry supplies desktop.global; ui/menus/keyboard.rs and ui/navigation.rs own resolution and delayed tab activation. No related local edits at baseline.

## 2. Overall approach
Keep live terminals in a separate Desktop map using the same key allocator. Reuse layout and tab controls, not chat attachments. Use portable-pty for local transport and alacritty_terminal for grid, VT parsing, resize, selection and responses. GPUI renders the visible grid using desktop fonts/colors. No conversation service transport.

## 3. APIs and data model
Desktop owns a shell preference editor; Saved gains a defaulted shell configuration. Resolve program and argv without shell string interpolation. PTY workers handle blocking reads/writes, coalesce wakeups, report launch and exit errors, and clean up on drop. Keep terminal IDs out of saved layout and chat history. Detect busy shells via foreground process evidence on Windows.

## 4. Algorithms and rules
Prefer the focused terminal group, otherwise reuse an existing terminal group. Without one, split the focused dock right (45%) at 1000 logical pixels or wider, else below (35%). Retain narrow single-dock presentation. Activate and route input immediately. Register new_terminal; preserve effective Alt navigation. Only consume a desktop binding if applicable, including selection-sensitive copy. Encode remaining keys and paste for the emulator mode.

## 5. Fixed decisions and discretion
The agreed priority, layout, process lifetime and storage isolation are fixed. Internal module names, batching and painting details are local decisions. No blocking questions.

## 6. Verification and documentation impact
Verify layout thresholds/reuse, ephemeral persistence, keyboard dispatch and real PTY interaction. Run focused desktop and key tests, formatting, Clippy and fixture checks. Update current architecture and desktop presentation, interaction and storage contracts.
