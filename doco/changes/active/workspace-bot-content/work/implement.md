# Implementation design

## 1. Baseline and goals
Start at 92d08020 plus the uncommitted standalone website Bot preview (visual reference only). Existing e-desktop content.rs, content/links, ui/files and ui/files/peek.rs resolve local references, display rich text and preview resolved attachments. The web preview contains original SVG paths, pose definitions, colors and card geometry.

## 2. Overall approach
Implement reusable native drawing in ui/bot_art.rs; no WebView. Use existing GPUI motion and color machinery with fixed Ferra palette. Integrate the explicit attachment form in the native Markdown/answer path, preserving source and using existing file resolution and AttachmentPeek. Keep measurement, virtual layout and rendering aligned. No storage or service linkage. The Desktop owner registers pub(crate) mod bot_art; in ui.rs.

## 3. APIs and data model
Expose crate::ui::bot_art::avatar(profile: &e_runtime::bot::Profile, mood: Mood, size: f32, w: &mut Window, cx: &mut Cx) -> AnyElement, Mood enum Idle, Think, Work, Wait, Done, Error, Sleep; pub(crate) fn card(cx: &App) -> Div with shared surface, stroke and corner radius. Desktop supplies Desktop::bot_profile(k: Key) -> Option<&Profile> for detecting Bot chats; suppress normal activity timeline in Bot replies without hiding decisions, errors, pending work or affecting ordinary conversations. Use e_runtime::bot::{Shape,Tone}.

## 4. Algorithms and rules
A standalone Markdown link with title `"attachment"` in a completed local assistant reply requests a file reference, not authority. Resolve regular files in the authorized project, not arbitrary message text, URLs, traversal or executable auto-launch. Card metadata and revalidated reveal have no file size limit. Apply the 16 MiB limit to preview reads and affordances, independently of remote transfers. Never resolve visitor paths. Preserve a text link on missing/ineligible targets. Read type, size and filename from the file, support spaces. No eager body reads. Use the existing photo mask for a visible, authorized thumbnail, archive sheet for compressed files, and folded paper with an extension for other documents. Keep the slight tilt, full filename, size, open/reveal and context actions. Lay out consecutive cards in source order with horizontal wrapping. Reuse hover preview for text/images. Keep the five original shapes, eight colors unchanged on light, distinct eye/mouth animation, smaller 20px eyes, reduced motion and no offscreen spin.

Treat dispatch records as independent, non-foldable blocks with a stable history key. Use the same two-line layout for ordinary and virtual lists. Keep the normal response indicator and decisions separate from hidden internal activity. Never render callback summaries or receipts on a session link.

## 5. Fixed decisions and discretion
The scope, authorization boundaries, cross-team APIs and persistence rules above are fixed. Local helper names, layout details and test fixtures are discretionary. No new runtime, network authority or TUI workflow. The integration owner synchronizes shared architecture and reviews inter-package behavior. Blocked: none.

## 6. Verification and documentation impact
Run scoped parsing/resource tests including negative cases and desktop checks; verify native fixtures with mixed content in both themes. Update presentation for delivered behavior. Integration owner supplies Desktop prompt guidance.
