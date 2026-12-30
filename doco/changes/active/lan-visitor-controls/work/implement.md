# Implementation design

## 1. Baseline and goals
The existing Desktop device dialog, including the uncommitted settings card work, renders pending requests inside Devices. The host gateway exposes a boolean decision, disconnect and revoke. The runtime gate stores remembered peers under the private service root.

## 2. Overall approach
Keep the request modal independent of the dialog. Desktop owns input focus and a best-effort background notification, not admission. Project service status through the existing fleet. Implement block and unblock on the local management stream only. Mirror the outcomes in the isolated demo.

## 3. APIs and data model
Advance local IPC to 69. Resolve a block target from a live request ID or an existing visitor fingerprint. Add blocked peers with timestamps to host status. Extend the bounded trust array with distinct blocked records; existing peer entries remain readable. Older services reject a file with blocks. No change to visitor streams.

## 4. Algorithms and rules
Serialize trust and block writes. Publish both lists in one atomic replacement. Recheck admission under the gate lock, reject blocked visitors before consuming invitation attempts and retire active and recoverable links. Unblocking never restores trust. Report failed operations without showing success. Keep Deny and block on the left, apart from Ignore and Allow on the right. Require explicit confirmation within the same request and deadline. Cancel or Escape during confirmation returns to the request. On the request itself, Ignore and Escape decline only that request. Do not allow implicit approval, click-through or dismissal by backdrop. Retire the modal on service cancellation or timeout.

## 5. Fixed decisions and discretion
Use the existing settings hierarchy and native controls. Keep system notifications informational and suppress them in demo mode. Device names and network addresses are not identity. No foreground activation, live LAN or publishing.

## 6. Verification and documentation impact
Exercise disposable loopback admission and hidden native fixtures. Check the interaction, runtime and storage contracts, scoped tests, formatting, Clippy and Doco. Report platform checks not run. Architecture ownership remains unchanged.
