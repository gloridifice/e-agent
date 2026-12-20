# Implementation design

## 1. Baseline and goals
At ebd6189, `content.rs` requires a local Markdown cwd to prepare reply images. [Desktop's remote gallery](../../../../../crates/e-desktop/src/ui/images/remote.rs) already renders successful tool occurrences. [Host image capture](../../../../../crates/e-server/src/shared_session/actor/remote.rs) publishes only from anchored workspace files while sharing. The initial branch was clean.

## 2. Overall approach
Preserve local resolution. Use the existing sanitized Preview path of a preceding successful image occurrence to match a remote Markdown destination lexically. Reuse that occurrence for thumbnail and original requests. Requests carry no path or snapshot ID. No new bulk kind or identity field is needed.

## 3. APIs and data model
Separate Markdown display edits from the local loader. Bind remote reply state to the row, preceding image occurrences and current Media channel. Reuse the existing remote tile actions. Host publication accepts an eligible structured image from the correlated result capture when the source is outside the workspace. Keep the existing per-call publication index and limits; never read snapshot payloads in response to visitor requests.

## 4. Algorithms and rules
Bound candidate lookback and Markdown file count, prefer nearest matches, never match by basename alone. Only approved structured locations count. Keep original Markdown; unavailable images retain text. Use the background decoder and reply memory budget. Drop stale results and retire the viewer. Publish only at successful shared completion, validating image type, size and privacy before re-encoding; no reconstruction of unshared or failed reads.

## 5. Fixed decisions and discretion
No visitor filesystem lookup or host read from a Markdown destination. Keep subscription and sharing checks, local behavior, protocol and storage schema intact. Private helper placement is discretionary. No open decisions.

## 6. Verification and documentation impact
Exercise host immutable capture and denial, remote GPUI gallery interactions and lifecycle, and local regressions. Update architecture, presentation and publication contracts. Keep active for S.
