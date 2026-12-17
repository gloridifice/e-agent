# Implementation design

## Baseline and goals
Desktop::close_chat currently detaches and reallocates the BTreeMap key, losing live state and moving the row.

## Overall approach
Keep the chat and subscription warm outside the layout, excluding it from saved tabs. Release idle subscriptions for capacity or project maintenance. Retain existing panel confirmation and isolate retired event keys.

## APIs and data model
Add a controller and binding fenced StopAll IPC action in the session actor. Mirror in the fixture. No persistent format change.

## Algorithms and rules
Select one guarded row action by work state and session kind, independently of tab membership. Share idle hide and temporary deletion with the close shortcut, retaining the intended action through panel confirmation and rechecking work before settlement. Never translate a close shortcut into interruption. Withdraw pending prompts, cancel owned children, prevent their results from restarting the parent and invoke existing native interruption. Report unsupported operations, failed requests or lost connections.

## Fixed decisions and discretion
Do not treat request acknowledgment as settlement. No change to composer interrupt. Private helper names are discretionary.

## Verification and documentation impact
Verify scoped desktop and actor paths and update interaction, runtime and architecture contracts.
