# Implementation

## Baseline and goals
The shared parent catalog in e-server provides help to Pi and MCP. Native Markdown renders Mermaid and echart but treats custom SVG as code.

## Overall approach
Add a parameterless read-only tool outside the optional Desktop chart prompt. Keep the rendering path independent of the tool.

## APIs and data model
Publish a bounded RGB palette over each native session subscription at connection and on Desktop theme changes, not in prompt snapshots. Bump local IPC and LAN negotiation. The actor reads only the live owner’s peer entry; without one, return guidance with unavailable colors. Never persist or replay the advertisement.

## Algorithms and rules
Extend the e-native-ui Markdown plugin using the parser's code metadata and original fence closure. Admit a small static XML subset with bounded bytes, nodes, nesting, path work and raster dimensions. Resolve semantic paint attributes in a private rendering copy. Reuse the Mermaid font/image policy, asynchronous asset cache and native code and copy controls.

## Fixed decisions and discretion
Keep viewer state local to each block. Desktop uses its image viewer; touch can zoom inline. No new GUI dependency in the service. Exact raster limits and native controls are implementation choices.

## Verification and documentation impact
Update presentation and runtime contracts. Verify rejected inputs, theme substitution, controller isolation and pointer interactions; iOS device checks require Apple hardware.
