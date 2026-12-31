# Installed CLI continuation checks

Run from the repository root. Use the installed native Codex executable, DSH package's `lib/bin.js` and Pi launcher. Do not use an account, a personal home, a production gateway or a shared session. The driver starts a disposable local service, uses temporary application and CLI state, and only serves synthetic model requests on loopback. Never point these variables at a shell command or credential file.

```powershell
$env:E_TEST_CODEX_EXECUTABLE = '<absolute path to codex.exe>'
$env:E_TEST_DSH_LAUNCHER = '<absolute path to @deepseek-ai/dsh/lib/bin.js>'
$env:E_TEST_PI_EXECUTABLE = '<absolute path to pi.cmd>'
cargo test --locked -j 2 -p e-agent --no-default-features --test codex_native -- native-reuse reuse
cargo test --locked -j 2 -p e-agent --no-default-features --test codex_native -- native-reuse missing
cargo test --locked -j 2 -p e-server --test dsh_acp -- --native-reuse reuse
cargo test --locked -j 2 -p e-server --test dsh_acp -- --native-reuse missing
cargo test --locked -j 2 -p e-server --test dsh_acp -- --native-reuse truncated
```

The [driver](../../../../../crates/e-agent/tests/support/native_reuse.rs) checks the binding and the displayed and stored conversation separately from the [wire and provider checks](../../../../../crates/e-agent/tests/support/native-reuse.mjs). A live takeover uses a second controller before the first detaches. Then the service exits, reopens, sends another turn, switches to Pi, switches back, exits and reopens again. Verify the same native ID across the three cold or return launches, rotated bridge authority, the intervening Pi exchange as the only new handoff, and no repeated reference after the final restart. The extended scenario returns to Pi for turn seven, then reopens it for turn eight. Verify one Pi session file with exactly the three authored inputs and the missing fifth and sixth exchanges only on turn seven. Passive opens must not launch a worker. A second input or unexpected provider request is a failure, not a retry allowance.

The positive driver checks durable head publication separately from idle. A turn that settles but never publishes does not pass. The Codex dispatch test separately exercises shutdown during verification, late RPC replies and a second admitted turn that overtakes the first read. A lost proof permits no optimistic continuation.

The missing and truncated cases require a previously sealed binding. They displace only a synthetic artifact after process exit. Expect no input to the invalid native target and a single fresh send with exactly one application reference. A timeout or refusal does not count as a successful fresh handoff. An unverified owner must remain held.

## Scope

The checks target Codex 0.178.0 with a signed-out local Responses provider and DSH 0.2.2-rc.5 with the stock ACP profile and a synthetic API key. Provider requests terminate at local fixtures. The real CLIs, not the fixture, persist and reload native context. These are not interactive account checks. No prompt-cache metric, hosted identity, arbitrary tools, compaction or production rollout can be inferred from text-only restart results.
