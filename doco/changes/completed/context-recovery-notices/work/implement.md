# Implementation design

## 1. Baseline and goals
At a4128b47 e-server shared_session/actor/checkpoint.rs emits English notices after durable checkpoint/omission writes. The latter can succeed without any gap. Native continuation is verified separately. The existing timeline already reports compaction progress and results. The parent checkout has unrelated pending Desktop locale edits; integrate without overwriting those.

## 2. Overall approach
Remove success notices from native checkpoint persistence, not errors or the separate manual local command notice. In history/context.rs classify the final rendered handoff after native coverage, previous summary, omission and capacity selection. No parsing rendered text. Pass a small typed summary or reduced-history fact through Context to LiveTranscript.

## 3. APIs and data model
Use a nonpersistent payload with an optional unsigned turn count. For an actual gap, count complete turn ends strictly after the final omission through the handoff watermark using the indexed store table, not user messages or current configuration. Do not query per candidate, change selection, block delivery on count failure, or count later inputs. Use a generic gap label for unknown/zero, including index-only transfers. A gap outranks summary, including capacity reduction; never label a full suffix as a fallback.

## 4. Algorithms and rules
Associate the fact only with an input that actually carries that context reference. Publish once at matching native admission (LiveTranscript::accept and its actor caller), not on preparation, binding install, failed/uncertain delivery, storage reconciliation or settlement alone. Preserve normal echo, switching and prompt refresh. Do not synthesize it for callbacks or controls with no model handoff. No durable records, model text or new retries. Add a typed local shared_session::Update variant in e-runtime, following existing local notice replay and remote redaction policy; use local IPC 74 (73 previously identified a different, reverted wire format). Keep LAN e-remote/14 unchanged by projecting the update to a heartbeat for visitors. Use normal shared in-memory cursor replay, not cold history. Bind the fact to the prepared input. Return it once on the Uncertain to Accepted transition through observe, independently of persistence retries and scheduler ownership, including Bot handoffs. Broadcast after processing the triggering submission event. Full native suffixes are silent; only a gap beyond verified coverage counts. Keep localized wording in Desktop and TUI catalogs with named counts and grammatically safe labels.

## 5. Fixed decisions and discretion
Admission timing, local audience and typed payload are fixed. Exact helper names and wording are discretionary.

## 6. Verification and documentation impact
Exercise the Pi shared service fixture across compaction, fresh handoff and verified resume; update existing consumers of the old text. Check locale coverage, affected builds, formatting and Doco. Wait for control settlement rather than checkpoint prose, verify the actual suffix and run terminal compaction scenarios. Synchronize presentation and the local protocol contract; no change to execution or storage invariants.
