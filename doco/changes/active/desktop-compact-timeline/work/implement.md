# Implementation design

## 1. Baseline and goals
The worktree includes the reviewed local web example and the latest master changes. Native rendering currently replaces a whole block with a latest-call or count disclosure in content/rows.rs and content.rs.

## 2. Overall approach
Use the shared Desktop row plan, preserving item ranges and token identities through pagination and fold toggles. Split compact activity at operation and message boundaries. Allocate individual detail rows only for open steps. Use operation facts, image availability and bounded tool labels for classification. Keep grouping independent of translated captions, Preview selection and gallery layout. Reuse the existing activity target, color roles, clock, icons, duration formatter, gallery and virtual list. Standard retains middle folding.

## 3. APIs and data model
Use the local driver's read-only Inspection path to correlate bounded usage data by conversation, binding and run with settled tool records in completion order. Reject ambiguous mappings and unavailable measurements. Pass durations to the projector at history insertion. Do not open tool payloads or touch remote stores.

## 4. Algorithms and rules
Running calls contribute observed elapsed time independently, including parallel work. Compute totals from durations at display time. Omit incomplete totals.

## 5. Fixed decisions and discretion
Keep presentation choices within Desktop. Both modes use the same action classification and icon renderer. Save the Standard icon switch with appearance preferences. No protocol change, history writes or migration.

## 6. Verification and documentation impact
Validate Rust plan and projection boundaries, elapsed values and lifecycle behavior. Exercise native hidden fixtures and check the current presentation and architecture contracts.
