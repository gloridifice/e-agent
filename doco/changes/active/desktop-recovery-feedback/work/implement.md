# Desktop recovery and feedback

## Baseline and goals

At ee26e8f the tab handle only reveals on selection/open. Use the actual GPUI strip geometry to re-arm a nearest reveal on layout change. Keep scope actions visible at minimum height. In content/code.rs apply the error role only to failed output and remove duplicate path metadata from the listing, preserving original copy data.

## Overall approach

In live/transcript.rs and live.rs project outcomes from structured queue, tool, answer and turn facts, not error wording. Keep active work and real decisions authoritative. Distinguish settled errors from blocking states. Correlate trust cancellation with the submission, retain unchanged input and preserve newer edits. Coalesce only matching diagnostics. Initial and resume streams can replay old updates without a replay-end marker. Only assign local completion times past a trusted live boundary; never use attach time.

## APIs and data model

Use a live-only desktop checkpoint owner under private-drafts, in a distinct desktop namespace with a nonblocking exclusive identity lease. Keep bounded per-conversation JSON separate from layout and transcript. 

## Algorithms and rules

Restore once into pristine editors, never on reconnect. Serialize writes outside the UI guard, atomically replace nonempty files, remove cleared checkpoints and flush on orderly exit. Keep text and eligible existing file references only. The existing maintenance scan protects nonempty drafts and deletes temporary checkpoints. 

## Fixed decisions and discretion

No migration or IPC change. Local types and fixture data are discretionary. Report unavailable recovery without disabling editing.

## Verification and documentation impact

Verify scoped tests, hidden fixtures, formatting, Clippy and Doco. Update current presentation, interaction and storage contracts; no service or terminal changes.
