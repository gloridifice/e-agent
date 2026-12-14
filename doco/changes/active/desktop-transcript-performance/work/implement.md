# Implementation design

## 1. Baseline and goals

At 2541823 content.rs builds every item. Retain concurrent attachment edits to Chat, sent cards and composer.

## 2. Overall approach

Use GPUI ListState for long transcripts. Render grouped ranges and the footer lazily in the same scroll region. Keep small conversation alignment.

## 3. APIs and data model

Chat owns transient measured rows and manual preview selection. Carry history provenance with the desktop projection only. Never open workspace paths. Explicit activation uses the existing asynchronous snapshot loader and fallback.

## 4. Algorithms and rules

Reuse measured rows across frames, update ranges on transcript changes, preserve tail following and pause on manual scroll. Reuse keyed Markdown state, avoid revealing old rows again and bound highlighting work. Keep copy and selection keyed by original index.

## 5. Fixed decisions and discretion

Do not change backend contracts, dependencies or global tracing settings. Thresholds and helper placement are local choices.

## 6. Verification and documentation impact

Check desktop build, scoped tests and release interaction fixtures. Update presentation for Read behavior. Separate paint proxies from GPU display evidence.
