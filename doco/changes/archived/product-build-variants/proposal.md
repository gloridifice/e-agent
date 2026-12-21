<!-- doco:lifecycle v=1 created-at=2026-12-19T08:15:45Z completed-at=2026-12-19T08:55:51Z archived-at=2026-12-21T07:28:17Z -->
# Desktop product build variants

## Purpose
Ship a release-optimized Preview for daily use without exposing unfinished controls in the public Release. A developer should be able to promote one capability at a time without branching the product, changing the service protocol or maintaining separate user data.

## Scope and acceptance
- Separate the optimization profile, compiled Desktop capabilities, packaging mode and storage policy. Debug and Preview include the Projects device entry on supported surfaces. Release omits the entry and its count at compile time, even in fixtures. The folder action keeps its normal position and behavior. Hiding the entry is not a security boundary and does not disable LAN, suppress connection requests or erase bookmarks.
- Build both Windows x64 variants from one revision. Preview is an explicit local choice. Release is the default and the only permitted variant in manual and stable release pipelines. Check the actual binary's machine-readable build identity before accepting a package, including after component reuse. Preserve official names, revisions, signatures and update contracts.
- Provide separate runnable directories and portable ZIPs for Preview and Release. Both default to the same production data, configuration and compatible service. Preserve direct Cargo-directory development isolation, explicit overrides and opt-in portable storage. Verify by switching packages with disposable data, not by opening the user's profile.
- Confirm the visible difference in the packaged Desktop, validate the shared components and fail a mismatched package. Document the commands, compatibility boundary and path for adding or promoting capabilities.
- No new installer identity, update channel, website change, macOS LAN support, agent feature, database migration, IPC change, version bump, release tag or publication. Existing LAN and merge acceptance remain separate.

## Result
Windows Preview and Release now use the same optimized profile and production data and service defaults. Preview is local-only and retains the experimental Projects device entry; Release omits that entry without changing LAN or storage behavior. Both runnable payloads and portable ZIPs were built and checked, including hidden UI interactions, shared disposable state and IPC, and rejection of an incorrect reused client. Local Release Setup and manual release artifacts were built and verified without installing, signing or publishing a package.
