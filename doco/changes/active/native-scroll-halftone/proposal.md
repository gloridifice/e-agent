<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-28T14:34:19Z completed-at=- archived-at=- -->
# native-scroll-halftone

## Purpose
Images and text currently stop abruptly at the top of native scrolling content. Carry the approved Bot web sample's short halftone edge into both native frontends.

## Scope and acceptance
Share a paint-only edge in e-native-ui. Update the presentation contract for Desktop transcripts (including Bot), project trees, iOS chat, project and conversation lists. Use the viewport background, solid at the top with shrinking staggered dots over 28 logical pixels. Show it only while content extends above the viewport, including after resize and programmatic movement. Verify that scrolling through padding or Bot headroom alone leaves the first item intact, and that returning to the top or fitting all content hides the edge. Keep controls, avatar and scroll thumb above it; preserve hit testing, scrolling, selection, anchors and layout. Do not change the website, scrollbar, native dependencies or navigation. Verify Desktop with hidden scrolling captures and check the isolated iOS production graph. Verify touch and scale on iOS when an Apple toolchain is available.

## Result
Pending — not completed.
