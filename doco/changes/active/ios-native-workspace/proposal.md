# ios-native-workspace

## Purpose
Apply the approved browser prototype to the native iOS visitor while keeping host authority, private state and real input operations intact.

## Scope and acceptance
Reuse native components for compact activity, device branches, catalog and hidden history, menus, icon actions and model selection. Anchor recent conversations above search, record visitor hide dates in memory, and never invent host hide dates. Use condensed type only for conversation rows and model names. Replace the composer during approval, expose Stop and AfterTurn by holding Send, and offer Photos, clipboard image and file imports. Preserve draft, queue, control, review and Preview safeguards. Check the independent simulator build, production graph and representative interactions against a synthetic host. Do not change desktop behavior or the host protocol.

## Result
Implemented the iOS workspace and shared the Compact header, marker and connector rendering with Desktop. The visitor restores an advertised model on opening an existing conversation, using the host default effort if the saved effort is unavailable. Visitor hides are dated locally; inherited hides have no timestamp in the host catalog.

Verified with an isolated iPhone 16 simulator (iOS 18.2) and the synthetic loopback host: pairing, device menu, model navigation, approval, Photos import and removal, long-press queue and withdrawal, confirmed stop, catalog history, restoration, model reuse on a fresh submission, Preview and foreground continuity. The simulator build, mobile dependency graph, formatting and Clippy passed. One Desktop compact scroll-anchor test also fails on unmodified d1ae308d. Physical devices, iPad, clipboard and Files imports were not verified. Doco CLI validation remains unavailable.
