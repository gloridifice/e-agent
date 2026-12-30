# Tasks

- [x] 1.1 Publish live native palettes and expose `e_svg` through shared parent bridges.
  Acceptance: Current controller colors and drawing guidance are available without modifying prompt lifetimes or history.
  Verification: `cargo test --locked -p e-server --lib desktop_guidance_follows_only_the_live_controller`, `cargo test --locked -p e-agent --test codex_native -- background` and `cargo test --locked -p e-agent --test pi_shared -- callback-delegation` passed. The controller test covers takeover, palette replacement and disconnect. The bridge fixtures exercise parameter validation, live RGB delivery over IPC and a Pi session without an advertised theme. The scoped LAN negotiation test passed.
- [x] 1.2 Render static SVG with native graph controls.
  Acceptance: Complete supported graphs render; invalid inputs remain code and original SVG is copyable.
  Verification: `cargo test --locked -p e-native-ui --lib content::` passed. The hidden Windows client used the [SVG demo](../../../../../crates/e-desktop/fixtures/svg-graph.json) at 1250×870 (125% DPI), 910×848 and 1800×1093. Screenshots verified proportional layout, code toggle and return, zoom and Escape, Ferra to Light repaint, and plain and animated SVG as code. Pasting from the private clipboard showed the SVG body with variables, without fences. Desktop and Mobile production dependency graphs passed. No iOS SDK or device was available for a native Mobile run.
- [x] 2.1 Verify, update contracts and open a native demo.
  Dependencies: 1.1, 1.2
  Acceptance: Scoped checks and native interaction evidence are recorded with platform limitations.
  Verification: `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets` (existing warnings), server architecture and prompt tests and `git diff --check` passed. Updated current architecture, presentation and runtime specs. Opened the visible Windows fixture with isolated state and confirmed the demo window was responding. Mobile interaction acceptance remains unverified.
