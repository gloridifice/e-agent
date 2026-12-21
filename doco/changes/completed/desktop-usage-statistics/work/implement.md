# Implementation

## Baseline and goals

Baseline `e2ec5566`: `desktop-usage` owns detached subscription quota probes only. The service writes semantic transcript records through `LiveTranscript`; the older TUI execution trace is not wired to IPC. SQLite v23 records turn boundaries but no qualified usage ledger. Pi already emits live final-response metrics, cost and token facts; assistant segments in other adapters do not prove model-call counts.

## Overall approach

- Add a private v24 turn ledger. Capture only current admitted, settled parent input in the active binding via `LiveTranscript`, in the settlement transaction. Record run identity, time, confirmed route, and bounded sanitized numeric/call metadata, never arguments, output or a duplicate prompt. Link display excerpts to the existing user history on demand. Exclude synthetic callbacks, delegated/side workers, cloned prefixes and unconfirmed settlements rather than folding them into the parent's bill. Independently admitted conversations count normally.
## Algorithms and rules

- Pair Pi model start/final events and tool start/terminal updates. Use observed monotonic intervals where available; union concurrent tools for elapsed allocations. Preserve unavailable dimensions explicitly and treat provider-reported price as a non-invoice value. Other adapters retain supported route/time/tool observations without inferring usage from streamed segments. Work discarded or incomplete at a capture bound is partial.
## APIs and data model

- Add negotiated local catalog requests for bounded usage pages, with cursor and high watermark. Read from a separate read-only connection on a storage worker. Resolve deleted and delegated visibility on the server, never LAN. Desktop requests through `e-client` and fences replies from closed/replaced windows. Fixtures implement the same desktop port with deterministic relative dates.
## Fixed decisions and discretion

- Implement the four Desktop pages as a native modal using shared form and navigation controls. Bucket calendar dates in Desktop, attribute statistics to captured execution rather than transcript recency, and use native paint for stacked areas and overlapping tool lanes. Keep ranking query and sort independent of session navigation.
## Verification and documentation impact

- Synchronize delivered behavior to presentation, sessions, storage and runtime contracts. Validate with scoped owner tests, formatting, Clippy, Doco checks, and native Windows visual and isolated persistence runs.
