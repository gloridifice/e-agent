# Implementation design

## 1. Baseline and goals
At `6d578f0` live Desktop and the Projects row explicitly select Windows, the product `e-server` gets LAN only on Windows, and `Identity::load_or_create` rejects other systems. The local macOS packager selects only Debug or Release. Windows and Mac start from the same clean sources.

## 2. Overall approach
Keep protected storage in `e-runtime::lan` using the macOS Security framework through the target-specific `security-framework` crate. Retain the blocking API already used off the async executor by `Fleet` and the gateway. Enable the service feature in `e-agent`, the existing fleet and UI in Desktop, and verify only local filesystems qualify for Mac hosting. Use the shared distribution packager from `1d0886e`. Local variant overrides must not enter publication jobs; those jobs select their own channel. The macOS compatibility entry point forwards local Preview selection only.

## 3. APIs and data model
`Identity::load_or_create(&Path) -> Result<Identity>` receives a verified private state root. Use a versioned, app-specific generic password in the default Keychain, indexed by a fresh key's public fingerprint. Persist just that fingerprint as an owner-only reference in the root. Existing references require a matching, readable ML-DSA-65 key. Neither the wire format nor Windows storage changes.

## 4. Algorithms and rules
Open the bounded reference without following symlinks. Create only on absence; add, never replace, a Keychain item before atomic no-clobber publication. On publication conflict discard the losing item and load the winner. Propagate denial and corruption without fallback. Keep access lazy, on host management or a visitor connection. OS prompts belong to the signed-in user; never unlock or change the default Keychain in automation.

## 5. Fixed decisions and discretion
Do not change cryptographic algorithms, trust, sharing defaults or protocol versions. Use the existing Preview feature and production data policy. Helper naming and test fixtures are local choices. No changes to user installations or firewall settings.

## 6. Verification and documentation impact
Check native persistence, corruption, concurrent creation and root isolation, service/catalog paths, package identity and signed contents. Verify Windows compatibility and record the boundary of live two-machine testing. Update architecture, interaction, storage, runtime and development references. No ADR change.
