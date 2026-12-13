# Implementation design

## 1. Baseline and goals
At d106e5e actor::join prefers self.model over self.route; shared_frontend installs it for replacement snapshots, then prioritizes it over live catalog. Record restoration need not broadcast a persistent change.

## 2. Overall approach
The actor owns the confirmed next-send default; the live catalog continues to describe actual native execution. Keep explicit client selection private. Review initial replay, snapshots, resume, branch and retirement consumers for leaks.

## 3. APIs and data model
Use existing Attached.route and Update::Route as stable intent, not live model telemetry. Keep default versus exact selection and provider, model and effort intact. Prefer no IPC shape change.

## 4. Algorithms and rules
Capture or resolve the confirmed baseline before overrides. During selection, body, reconciliation and restoration never derive persistent default from a temporary catalog. Only a verified persistent change updates intent. Do not alter already captured routes or use unknown confirmation as success.

## 5. Fixed decisions and discretion
Fix at ownership boundaries rather than masking in a widget. Internal representation and test synchronization are discretionary; no unrelated edits to admission or command qualification.

## 6. Verification and documentation impact
Exercise pi_shared controls with a held temporary route and another client; check Codex routing for shared effects. Clarify current route contract only where changed.
