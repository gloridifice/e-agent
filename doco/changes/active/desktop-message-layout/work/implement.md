# Implementation design

## 1. Baseline and goals
The desktop live projector already adapts runtime facts into ordered port items. Preserve this boundary and decouple folds from Preview eligibility.

## 2. Overall approach
In content/rows.rs classify visible items, assemble contiguous work, coalesce file rows and emit a flattened block plan for both list paths. Keep viewport-dependent Responding separate from stored records; do not borrow the list during its render callback.

## 3. APIs and data model
Distinguish transient send progress from retained notices in the desktop port. Use source ranges, not copies. Render per-instance MessageIndicator implementations with one desktop frame time and stable animation origins. Only visible moving indicators request motion; countdown time is real even under reduced motion.

## 4. Algorithms and rules
Skip blank thinking. Fold only work, preserving expansion by stable owner and open/closed state; temporary progress and Responding never close or count. A turn ending without a following block does not close a group. Derive spacing once at each block start, outside attached content.

## 5. Fixed decisions and discretion
No change to IPC, persistence or Preview selection. Revised boundaries and mixed counts replace the earlier compact behavior in doco:desktop-compact-tools. Internal naming is discretionary. No open design decisions.

## 6. Verification and documentation impact
Check grouped history, suffix updates, both fold modes, hidden desktop rendering and formatting. Update current presentation, architecture and desktop style guidance.
