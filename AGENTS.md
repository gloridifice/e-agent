# AGENTS.md

Project guidance for coding agents. Human-facing documentation starts at [README.md](README.md); all detailed project documentation, including architecture, contracts, and guides, is maintained under [doco/](doco/README.md). `readme/` contains only README assets and translations.

> Maintain this file, root and crate READMEs, and `doco/` documents in English. README translations under `readme/README.<locale>.md` use their target languages.

## Project map

- `website/` — static homepage and interactive desktop replica. See [website development, build and preview](doco/guides/development.md#static-desktop-demo).
- `crates/e-agent/` — application composition and product executable `e`.
- `crates/e-runtime/` — headless runtime contracts and worker infrastructure.
- `crates/e-client/` — headless host selection, visitor access, subscriptions and conversation projection.
- `crates/e-mobile/` — [iOS remote-only visitor](doco/guides/mobile-ios.md). Check its production graph separately from workspace builds.
- `crates/e-server/` — session service, LAN gateway and native adapter composition. The `e-server` executable belongs to `e-agent`.
- `crates/adapters/e-adapter-*/` — one native protocol implementation per crate. Do not import peer adapters or the host.
- `crates/e-agent-kernel/` — deterministic timing, settlement and recovery rules, independent of concrete protocols and IO.
- `crates/e-agent-adapter/` and `crates/e-agent-acp/` — shared native worker infrastructure and ACP protocol support.
- `crates/e-agent-store/` — application storage, offline maintenance, artifacts and worktree tracking.
- `crates/e-native-ui/` — shared GPUI controls, themes, assets and rich text rendering.
- `crates/e-tui/` — runtime-neutral TUI frontend.
- `crates/e-desktop/` — native GPUI frontend for the shared service, with isolated fixture mode. Initialize the `vendor/yummy-gpui` submodule before running Cargo in a new checkout.

DSH uses ACP over child-process stdio; Pi uses its native JSONL RPC over stdio.

## Architecture routing

Start from [current architecture](doco/architecture.md). Before changing a subsystem, read its current contract:

- Runtime, adapter, and lock discipline: [runtime and adapters](doco/specs/runtime-and-adapters.md).
- Before advertising a new Agent as supported or enabling it for general selection, apply the [P0 adapter admission checklist](doco/specs/agent-admission.md).
- Frontend surfaces, layout, reveal, Preview, and copy: [presentation](doco/specs/presentation.md).
- Native desktop visual hierarchy, alignment, handles and motion: [desktop style guide](doco/guides/desktop-style.md).
- Input, pages, queues, commands, and sessions: [interaction and sessions](doco/specs/interaction-and-sessions.md).
- Config, themes, key mapping, and execution history: [configuration and storage](doco/specs/configuration-and-storage.md).

Exact fields, defaults, registries, and capacities come from source, tests, schema, generated output, or `--help`, not prose summaries.

## Working policy

- Preserve [observer-first execution](doco/architecture.md#observer-first-execution). The native agent owns execution. Never stop work solely because observation failed or the agent went quiet. Never infer permission or completion from missing evidence, or resend input whose delivery is uncertain. Follow the [recovery contract](doco/specs/runtime-and-adapters.md#observation-and-link-recovery).

- Prioritize long-term maintainability over minimizing the diff. Choose the appropriate scope of change based on the design, not the number of lines modified.
- Preserve clear module boundaries, low coupling, and high cohesion. Consider performance implications when designing or modifying code.
- When modifying existing systems, identify worthwhile refactoring opportunities and propose them to the user. Explain the benefits and trade-offs before undertaking broader refactoring outside the requested scope.
- Avoid speculative abstractions and unnecessary complexity.
- Do not assume backward compatibility is required. When a proposed change would break compatibility, inform the user of the impact and any necessary migration steps before proceeding.
- Avoid retaining obsolete code, compatibility layers, or fallback paths solely for backward compatibility unless explicitly required.

- Follow the owning subsystem's boundaries and keep each fact in one authoritative location.
- Documentation is not an implementation mirror. No documentation change is normal for internal refactors, private renames, derivable details, and bug fixes that restore an existing contract.
- Update documentation only for a documented public workflow/interface, architecture boundary/invariant, persistent format or cross-boundary ABI, or benchmark methodology. Full policy: [doco/README.md](doco/README.md).
- Do not update `README.md` without explicit user permission. Keep it concise and user-facing; do not add implementation detail there.
- When changing user-visible interaction keys, update the `e-tui` help overlay; update the README quick reference only when applicable and explicitly authorized by the user.
- Keep comments minimal; do not add comments that merely restate code.
- Follow [development guidance](doco/guides/development.md) for dependency ownership and repository commands. Keep workspace packages non-publishable; ship binaries and support installation from source.
- Maintain detailed documentation only in `doco/`. Keep root and crate READMEs concise, and delete obsolete documents instead of preserving history or archive trees; Git retains prior versions.

## Change policy

All new changes use Doco. For code changes, reuse a relevant active Doco change
or create one following the `doco` skill. Keep planning proportional and perform
only the requested phase; implementation does not authorize completion or archive.
Discussion, investigation, and documentation-only maintenance do not require a
change unless tracking is requested.

Read relevant current contracts under `doco/specs/` and effective decisions before
changing behavior. Drafts and historical records do not override current contracts.
Do not invent or weaken requirements to satisfy validation or accommodate a bug.
Synchronize delivered contract and architecture changes into current Doco documents
and run relevant checks before reporting completion; explicitly report deferrals.

OpenSpec is retired and removed. Do not recreate its tree or use its workflows.

## Validation

Choose validation proportionally to the change and read [doco/guides/testing.md](doco/guides/testing.md) before broad checks.

- For QA acceptance, reproduce realistic user workflows and verify
  user-observable outcomes. For UI changes, consider exercising actual
  mouse and keyboard interactions. For agent features, prefer real
  conversations with a low-cost model, using a more capable model only
  when the scenario requires it. Unit tests, mocks, and internal state
  checks complement, but do not replace, end-to-end acceptance.
- Add tests only for real risk or regression prevention, not formal coverage.
- Prefer scoped Rust tests. Do not run `cargo test --lib` or `cargo test` by default; trivial changes may need no tests.
- Adapter changes need scoped service tests and, where available, isolated native CLI checks.
- Large Rust changes require workspace formatting and Clippy; small and medium changes do not require broad end-of-task checks.

## Task guides

- [Release planning](doco/guides/release-planning.md): schedule issues by GitHub milestone, not by version branch. Do not assign a target version, integrate future work early or publish without maintainer approval.
- Build, install, dependency, debug, and performance entry points: [doco/guides/development.md](doco/guides/development.md)
- Test and validation policy, including terminal compatibility: [doco/guides/testing.md](doco/guides/testing.md)
- DSH ACP installation and validation: [doco/guides/dsh-integration.md](doco/guides/dsh-integration.md)
- Operational diagnosis: [doco/guides/troubleshooting.md](doco/guides/troubleshooting.md)

<!-- DOCO:START -->
<!-- doco:entry template=v3 -->
## Doco

For current project documentation and explicitly tracked changes, use the
`doco` skill. Read `.agents/skills/doco/SKILL.md` before creating, executing, completing,
or archiving a change. Perform only the requested phase. Executing a selected
active change includes completing it after acceptance is verified, unless the
user asks to keep it active.
A doco change package is optional for implementation and is not an
implementation-history mechanism: archiving retains only proposal.md. Routine
behavior fixes and implementation-detail changes may proceed without creating
a doco change unless the user explicitly requests tracking. Use Git, pull
requests, or release notes for implementation history. Regardless of tracking,
update current architecture and specs when their documented facts or contracts
change.
Use the doco library nearest to the working directory, or select one with
`doco --root <library-root> ...`. Child libraries keep their own documents and
changes but reuse this installed skill; do not generate child skill or Agent
entry files. Resolve the skill path above from this entry's directory and
`doco/` paths from the selected library. Parent documents describe shared
constraints; child documents describe local facts without automatic overrides.
`doco list` includes all project libraries, current first; write commands and
change IDs remain local to the selected library.
Start from its `doco/architecture.md` and relevant current specs and decisions.
When implementing a selected tracked change, use its proposal and any present
design and task files. Treat completed changes, archived changes, and
`doco/tmp/` as non-current material; consult them only when explicitly needed.
<!-- DOCO:END -->
