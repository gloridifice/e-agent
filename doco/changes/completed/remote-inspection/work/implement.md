# Implementation design

## 1. Baseline and goals

At fcc68e7 only this package was untracked. `../../../../../crates/e-server/src/shared_session/remote/projection/timeline.rs` strips tool data. `../../../../../crates/e-server/src/shared_session/content.rs` remembers compact calls and reconstructs only successful history reads. `remote_resources::public_preview` deliberately rejects JSON and secondary output. `../../../../../crates/e-desktop/src/ui/branches.rs` watches local paths only and `../../../../../crates/e-desktop/src/ui.rs` renders the globe as a sibling. Preserve the privacy contract in `../../../../specs/runtime-and-adapters.md` and the local presentation behavior in `../../../../specs/presentation.md`.

## 2. Overall approach

Use the host's existing `ToolSnapshot::load`, not raw fields. Keep the session stream compact. Serve display sections only over the existing Preview bulk request, independent of image publication. Desktop's visible Preview owns the asynchronous request, `ToolDetail` and copy source. A separate optional workspace RPC supplies Git metadata even for collapsed projects. No management, identity, or pairing changes.

## 3. APIs and data model

Extend Preview JSON with an optional typed inspection (display sections, protected or unavailable). Keep a safe `ToolPreview` base for old readers and decode old bodies with the existing public check. Limit the serialized extension to a few hundred KiB, with fixed section, text and coordinate bounds. Never persist inspection bytes. Use the existing bulk digest, stream cancellation and access checks. Use `Request::Branch { workspace, revision }` and `Reply::Branch(Option<Branch>)` on an independent RPC stream. Old servers can reject just that stream; no protocol version change. Add one scoped client read and a short-lived Desktop driver request, not a new fleet lifecycle.

## 4. Algorithms and rules

- Resolve only observed records on this subscription. Issue subscription-local live occurrence numbers independent of native sequence reuse. Join result and call by activity and server-owned call identity. Retain bounded host descriptors for the exact tool records delivered across pages; resolve their immutable captures on the lease. Do blocking snapshot work off the actor. Revalidate before delivery. No workspace reread, model history lookup, or visitor snapshot fallback.
- Allow only literal bounded display fields. Check call, paths, JSON, diffs, result and display text on the host before publishing. Reject protected, malformed or oversized material as a unit, with no revealing diagnostic. Share section semantics with Desktop. Keep legacy safe Read operands for records without snapshots. Do not weaken `public_preview`. Use the existing row revision and media channel to invalidate stale selection and copy.
- Resolve the mount on the host before and after bounded background Git probes. Share local command semantics, suppress lazy fetch, limit concurrency and polling, return no label on failure or detached HEAD. Use visible, online device/workspace keys, cancel old views and clear retired results. Reuse the local label and overlay the badge inside the existing icon slot.

## 5. Fixed decisions and discretion

The authorization boundary, no persistent visitor data, additive compatibility, local components and label semantics are fixed. Helper placement and exact budgets may follow owner conventions. No blocking decisions. Coordinate adjacent client changes separately.

## 6. Verification and documentation impact

Exercise the actual resource stream and mount RPC with disposable state, snapshot and Git fixtures; cover privacy, paging, live results, retirement and visitor rendering. Use the hidden Windows skill for project alignment and interactions. Run formatting, Clippy, scoped tests and Doco checks. Update current architecture, runtime, presentation and interaction contracts. No ADR or README changes.
