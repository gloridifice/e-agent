# Implementation design

## 1. Baseline and goals
At 91d7c06f the registry and cache cover six agents. OMP 19.9.1 uses ACP with flat model options.

## 2. Overall approach
Build e-adapter-omp on e-agent-acp and dispatch. Use the managed HTTP MCP bridge.

## 3. APIs and data model
Add BackendId::Omp and NewOmp. Extend the detached catalog constraint transactionally.

## 4. Algorithms and rules
Verify route before sending. Match session and operation IDs, resolve relative paths against cwd, reject stale decisions, await the prompt reply on cancellation.

## 5. Fixed decisions and discretion
Use fresh sessions and local compaction. Keep optional capabilities disabled.

## 6. Verification and documentation impact
Exercise isolated CLI, service and both clients. Update runtime, storage and architecture contracts.
