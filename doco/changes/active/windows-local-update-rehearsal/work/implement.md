# Implementation design

## 1. Baseline and goals

Baseline `760a9a98`: the [Windows packager](../../../../../tools/distribution/release.py) emits Windows schema 1; `signing.py` signs exact JSON with detached Ed25519. `e-desktop` reports build identity but does not discover or apply updates. The service owns live work but offers no maintenance admission barrier. This change is independent of the proposed full transaction in `doco:windows-desktop-updates`.

## 2. Overall approach

Desktop owns discovery, staging, confirmation, and restart. Keep validation and the filesystem worker out of GPUI. Preview opts into local-directory selection on Windows x64. A distinct rehearsal cargo feature requires an independently generated build-time key and Preview tag; published builds reject that feature. Configured Stable and Preview builds pin their respective publication keys and use GitHub release endpoints. No unconfigured build silently uses a default key. Explicit local selection never performs network IO. Both paths validate identical JSON and archive formats.

## 3. APIs and data model

Use the running desktop's compiled version/tag to select its signed baseline and independently check the installed file digests. Reject stale versions/tags, lower component revisions, same revision with different metadata and incompatible IPC. First pass can update the Desktop executable only: other client executables and the service must match the signed baseline and target exactly. This allows one same-volume atomic replace instead of a multi-file transaction with mixed-generation failure modes. Block all other bundles, even if idle; the current local protocol cannot fence service activation or prove detached service work is settled. Do not stop or replace the service. Do not restart if Desktop still owns work (including terminal panels, open conversations other than an untouched blank composer, or active setup).

## 4. Algorithms and rules

Preflight/stage off the UI thread, consume exact-size SHA-256 checked ZIPs, and extract only the allowlisted Desktop image after checking all signed client members. Other expected entries are informational licenses and are not installed. While running, hold a shared installation guard. Start the verified current Desktop copy as a worker from a private same-volume staging directory and close the old window normally. The worker waits for an exclusive guard without killing anything, revalidates metadata and bytes, makes a verified backup, and atomically replaces the executable. Restart the same launch with a startup receipt; on failure roll back only if the new process has exited and replacement is safe. Retain the backup/diagnostic on a crash or timeout instead of killing another process. The demo launcher provides a fresh-generation reset, not recovery of user work.

## 5. Fixed decisions and discretion

The demo builder uses disposable build outputs, an ephemeral key, and two distinct Preview tags in a portable copy. It shares the publisher's manifest and archive inventory. Keep the candidate offline; no GitHub publishing, Inno registration changes, or schema migrations.

## 6. Verification and documentation impact

Verification uses a copy separate from the user's untouched demo. Update current architecture, presentation, and release guidance for the implemented subset.
