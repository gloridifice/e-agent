<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T14:11:27Z completed-at=2026-12-19T14:31:27Z archived-at=2026-12-21T07:27:45Z -->
# local-tool-privacy

## Purpose
A keyword anywhere in a tool operand currently hides routine development activity and forces repeated reveals in Desktop. Distinguish likely credentials from references to their names at tool publication.

## Scope and acceptance
Show bounded local activity labels and ordinary local previews for source paths, identifier searches and public URLs. Keep the existing protection marker for likely secret assignments, authentication headers, credential-bearing URLs, key material and high-risk files. Check bounded call data before compaction, not output or rendered frames. Preserve conservative filtering for remote resources, exported summaries and model handoff. Do not change masking controls, wire or storage formats, or rewrite old history. Verify publication, snapshot and disclosure boundaries with focused tests and measure classification cost on synthetic inputs.

## Result
Local activity labels and previews now distinguish ordinary development references from likely credentials and high-risk files. Portable summaries and remote publication retain conservative filtering. Existing masking controls and stored history are unchanged.

Verification: the baseline masked a synthetic source path ending in `tokens.rs`. All 15 focused server tests passed with LAN enabled, covering publication, snapshot replay, export, handoff, remote projection and resources. In a 2400×1600 hidden Desktop fixture with service-generated labels, `rg token_count src` displayed directly; `.env.local` required a click and was masked again after reselection. An optimized synthetic probe measured roughly 0.1–0.3 µs per short input and 20 µs for 8 KiB, excluding publication and I/O. Workspace formatting and diff checks passed.
