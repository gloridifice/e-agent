# Implementation design

## 1. Baseline and goals
At `31bb2d65` the updater already reports signed byte progress, stages and verifies a Desktop-only replacement, and hands off to a copied worker. The desktop menu does not consume the byte progress visually and blocks all saved open tabs. Normal startup restores tabs from the validated Desktop snapshot, and local drafts have a separate private checkpoint owner. The broader Windows update plan describes a future service replacement path; this change does not implement it.

## 2. Overall approach
Keep the progress mark in the Windows updater UI, drawn using the resolved desktop palette and with a true cutout. Use the shared option popup, with explicit localized restart choices. Reuse normal layout and draft checkpoint paths for the restore choice. The no-restore choice removes tab membership from the in-memory startup projection only.

## 3. APIs and data model
Pass the restart choice from the popup through the updater into an optional launch-only marker in that attempt's existing private stage. Only an internal restart with a validated stage reads the marker, including a fallback launch; normal starts ignore it. A window that acknowledges startup removes it. The worker does not interpret the choice or alter what is verified, replaced or rolled back. No persistent settings schema changes.

## 4. Algorithms and rules
At click time reevaluate current Desktop operations, pending deliveries, composer imports/IME, work, decisions, terminal panels and any draft that cannot be checkpointed. Treat a tab as recoverable only after it is known to the conversation catalog; a newly attached blank may already have a provisional ID. Persist the normal local layout and confirm nonempty draft checkpoints before starting the worker. Keep the verified stage on a preflight failure. Continue using the ordinary subscription/attach path to restore saved tabs, with no submissions. When suppressing tabs, keep the rest of the validated Desktop settings and independent draft store; start with the project layout without conversation tabs. A remote conversation is not persisted or silently reattached. It may be left closed on restart only when there is no unsaved remote input or other blocker.

## 5. Fixed decisions and discretion
No service shutdown, task recovery, execution, trust change or additional preference. The icon drawing and menu presentation are local implementation choices. Compatibility for existing signed packages and older restart stages without the marker remains unchanged.

## 6. Verification and documentation impact
Use an isolated signed rehearsal with the live driver. Inspect available, progress and ready states; dismiss/reopen the confirmation; exercise both choices with the same split workspace and a local draft, plus the no-tabs case. Compare the actual successor PID and Desktop and companion file identities. Update the current presentation, configuration, architecture and rehearsal guide. Independent acceptance remains pending after implementation.
