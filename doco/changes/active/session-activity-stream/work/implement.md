# Implementation design

## 1. Baseline and goals
At 49837b18, `actor::run` invalidates the catalog for Bot target status. The local and remote Desktop catalogs create idle rows and Bot cards have a separate fallback. Use combined IPC 66 for activity, session watches and Bot prompt editing, and LAN ALPN e-remote/11. The activity stream requires no storage change.

## 2. Overall approach
`e-server` samples ordinary main actors at reduction boundaries. A latest-value registry publishes changes without holding actor command senders. Bot ownership and interrupt fences stay local. `e-runtime` defines a closed wire vocabulary. One dedicated QUIC stream per visiting device multiplexes confirmed mount revisions, through either direct access or the visiting service. Never dispatch peer activity as session messages.

## 3. APIs and data model
An activity reader starts with sequence zero (replacement), then receives contiguous per-reader deltas of puts and removals keyed by scope and conversation. Values contain only opaque incarnation, state and measured duration. `e-client` owns the bounded projection, disconnect resets and reconnect. Device and mount generations fence cached values. Desktop consumes presentation values separately from the full conversation state.

## 4. Algorithms and rules
Coalesce before sequencing by comparing the last delivered view with the latest actor map. Retire with an incarnation check, including cancellation. Filter by saved ordinary membership and live mount before emission. Bound streams, frames and output waits. A gap or malformed frame discards the reader; the next reader starts from a fresh snapshot. Keep discovery on additions and title changes. Activity can precede listing; use current values by identity, never by list position. Prefer synchronized full-session evidence and preserve elapsed time across opening. Never derive completion, input or control from activity.

## 5. Fixed decisions and discretion
Use no new dependency, durable log, per-row subscription or polling. Names and internal batching are local choices. Keep this change active for independent acceptance. Blocked: none.

## 6. Verification and documentation impact
Exercise actual service and visitor paths, activity ordering, recovery, privacy, resource bounds and Desktop rendering without visible windows. Check mobile composition separately. Update architecture, runtime and presentation contracts. Run scoped tests, formatting, Clippy and Doco checks.
