<!-- doco:lifecycle v=1 created-at=2026-12-19T11:24:12Z completed-at=- archived-at=- -->
# lan-password-pairing

## Purpose
Connecting two nearby computers currently requires moving a 64-character device fingerprint between them before entering a password. A discovery announcement cannot establish identity. Let a visitor enter only a secret obtained from the host, without asking the user to transfer a fingerprint or trusting a broadcast.

## Scope and acceptance
Replace the manual first-use fingerprint check and LAN password submission with a password-authenticated key exchange bound to the live connection and the two proved device keys. Keep hybrid QUIC transport, explicit host approval and key-pinned returning connections. Incompatible LAN admission versions must fail closed, never fall back. This changes first pairing, not workspace permissions, the device identity store, or the Release entry policy. It does not claim post-quantum security for password authentication.

- Sharing alone permits discovery and already authorized connections, not new pairings. A local host can issue an eight-digit random code or set a custom password. Both expire after five minutes, allow at most five attempts across connections, and work once.
- In Windows and Apple Silicon macOS Preview, selecting a nearby computer or entering its address requires no fingerprint input. The visitor enters the secret and chooses temporary or remembered access. The host sees the requesting device and execution risk and must approve before access. Fingerprints remain available in details.
- Remembered devices reconnect by key. Changed keys, revocation, rejection, expiry, canceled requests and incompatible versions must not grant access. Do not send the secret to the remote peer, log it or persist it.
- Verify native Preview on two physical computers in both directions, including workspace access after approval, restart and revocation. Record automated checks separately from interactive evidence. This change depends on the pending macOS platform support but does not complete it or publish a release.

## Result
Pending — not completed.
