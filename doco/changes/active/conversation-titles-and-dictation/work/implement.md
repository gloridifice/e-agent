# Delivery design

## Baseline and goals
The shared actor currently reads a static conversation title. Desktop aliases are local and there is no speech input. Preserve concurrent desktop edits when merging.

## Overall approach
Persist automatic/manual mode with the conversation under its lease. Schedule bounded private requests on the active binding at first actual user dispatch and live compaction. Desktop owns microphone, editable draft, activation and cancellation.

## APIs and data model
GenerateText requests carry an opaque id, instruction, bounded text and token budget. Broadcast only saved Title updates; route Refined replies to the initiating controller. Matching IPC binaries required. Use the existing Desktop live driver and terminal projection.

## Algorithms and rules
Discard superseded and timed out results. Native adapters must use isolated generation or fail closed, never send ordinary prompts. Background jobs send provisional and final events. Local models install separately with integrity checks. Cloud transport uses a configured URL and environment credential. Track request and conversation ownership until final insertion, falling back to raw transcription on cleanup failure.

## Fixed decisions and discretion
No default uploads. No auto-submit. Whisper and SenseVoice are independent CPU child binaries. Ship both as client components. Pin the SHA-256 of each sibling executable in Desktop at packaging time and verify it before launch. Pin model digests separately. The Desktop manager serializes downloads and resource mutations, exposes snapshots to both UI surfaces and retains resumable stages until explicit cancellation or installation.

## Verification and documentation impact
Verify with scoped tests, formatting, Clippy and hardware checks where available. Update shared session, storage and interaction contracts for delivered behavior.
