# Desktop discovery experiment

## Baseline and goals
At 348c5bb Desktop consumes ModelProbes results in live.rs but drops errors and filters native routes from ModelPicker. Show enabled agents before discovery completes.

## Overall approach
Extend the existing registration and cancellation path with a Desktop policy. Bound retries within each registered job. Keep native details in the owning adapters.

## APIs and data model
Publish transient discovery state through the desktop port. Preserve cached routes on error and prefer live updates over delayed probes. No schema or IPC changes.

## Algorithms and rules
Use Claude's version-checked safe initialization and idle model control; parse only Cursor's bounded, successful, noninteractive --list-models response. The installed CLI lists more than 256 IDs; use a larger bounded directory for both Cursor paths. Neither probe can confirm a live route.

## Fixed decisions and discretion
Group existing native routes only for backends without exact rows. Keep model preferences exclusive to exact rows. DSH has no model discovery protocol. Fixtures remain offline. Local labels and retry intervals may vary.

## Verification and documentation impact
Check native output, catalog bounds and picker behavior, then run an isolated development build. Update current discovery and picker contracts after verification.

Blocked: none
