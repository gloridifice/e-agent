# Stage 3 repair: Windows offline regressions

**Result: all 21 previously failing cases passed the targeted rerun.** This is repair-owner evidence, not independent acceptance. The [original FAIL report](independent-acceptance.md) and its evidence remain unchanged. Tasks 3.4 and 4.1 remain open.

Starting point: `da8cfa6b`. Service and Pi child regression: `492c5b46`. Offline planner and regression: `47f92cb8`. Private evidence root: `D:/waf3/`. Do not publish raw paths or captures. All model traffic in these probes used disposable loopbacks; no installation, sign-in, hosted inference, Cursor trust or daily configuration edits.

## What failed

Pi reports the request on its opening operation. After checking the pending call, nonce, session, committed answer and Boolean outcome, its tool hook reports `ApprovalWithdrawn` on the **answer** attempt. Both the parent actor and child reducer required the opening attempt for every close. The native request had finished, but the service retained a pending decision. The next callback correctly hit the overlap guard. With no next callback, the stale decision silently held ordinary dispatch, including queued route changes.

Temporary diagnostics on the unfixed build reproduced all three Pi symptoms (`trace/desktop-qa-HHllMA`, `reviews.log`, `trace.log`):

- `tools-pi`: binding 1/1, run 1, sequence 10 opened the read on operation 1. Sequence 11 closed the same request on operation 2, the exact reserved answer. Sequence 19 opened the write on operation 1 with the read still pending. The foreground matched; the overlap was real in service state, not concurrent native prompts.
- `steering-pi`: sequence 14 opened on 1, sequence 15 closed on answer 6. Withdrawal preserved AfterTurn. The endpoint saw the read result and `QA_NATIVE_FOLLOW`; Desktop showed both answers, but `QA_NEXT` never reached the endpoint. The follow-up fixture was not missing.
- `handoff-pi-dsh`: sequences 10/11 repeated the 1/2 mismatch. The read completed, but one queued send remained on Pi and no DSH inference arrived. Dispatch checks the decision hold before preparing the switch. No reason to change retirement or increase the deadline.

The service now shares one approval-close check. Native withdrawal by the opener remains valid. For tools only, a receipt can also close the exact reserved answer on the same binding and run, including a binding-only background tool. The approval key must match. No next request clears an old review. Broker policy, one-time authorization, revocation, overlap and repeated-ID checks, questions, confirmation and handoff fences are unchanged. Full access still actively answers each valid tool request.

The other defect was the offline planner copying an exact DSH route into managed children. The service correctly rejects an explicit model or effort. The planner now uses a native-default DSH child for **any** offline parent, including both parallel entries, without changing the exact DSH parent, live selections or service restrictions. The original `delegate-pi-dsh` stopped at the Pi overlap before reaching this second defect.

## Reproduction and results

Built the real Windows acceptance Desktop and sibling service with `node tools/desktop-accept.mjs build`, then ran `doctor`. Used `plan --mode offline --suite full --only <original failed IDs> --out D:/waf3/offline` and `run --plan D:/waf3/offline/plan.json --out D:/waf3/offline`. The IDs came directly from the independent `offline/desktop-qa-mMsr9p/summary.json`. No changes to timeouts, verdicts or launch budgets.

`offline/desktop-qa-vqe6aM/` records clean `47f92cb8986441eef0dc333263c564c541d6d572`, build digest `27134841a58e5e744967eaaa6a0ee7253f3da7cf185fcd7c509ac001dad9cd5b`. Compared the exact case list, confirmed routes, admission events, result ledger and cleanup. Machine: 21 pass, 0 fail, 0 blocked; all 21 scratch cleanups reported success. Reviewed all 69 numbered tiles across 21 composites (`review.json`, `final-all.json`, `final-failed.json`). Some fast tasks were already terminal at the admission capture; the action and ledger checks are separate. Scratch removal is not process-tree proof.

| Original failures | Observed after repair |
| --- | --- |
| `guard-pi`, `tools-pi`, `history-pi` | All three unplanned launches denied, then `QA_REFUSED`; read, write, edit, Bash, file effect and Preview collapse; search then read with the same marker. |
| `steering-pi` | Confirm, dismiss, reopen and approve; only AfterTurn remains. Read answer, `QA_FOLLOW_OK`, then `QA_NEXT`, no withdrawn text at the endpoint. 9.1 s total. |
| `command-pi`, `nonzero-pi`, `timeout-pi`, `stop-pi`, `pause-pi` | Completed, failed (exit 7), failed (timeout), cancelled and completed respectively. All consumed. Paused result stayed deferred until the new send. |
| `delegate-pi-pi`, `cancel-pi-pi`, `parallel-pi-pi`, `spawn-pi-pi` | One completion, one cancellation, two distinct completed returns, and a separate session without a child ledger entry. |
| `late-pi-codex`, `late-pi-dsh` | New route answered `QA_NEXT`. Old child completed with delivery `Unreconciled`, as required; no callback crossed the binding. |
| `delegate-pi-codex`, `delegate-pi-dsh` | Both completed and were consumed with the child marker. DSH received a native-default child request. |
| `handoff-pi-dsh` | After deleting the seed file, the same chat retained the read marker through Pi → DSH → Pi with one tool total and one DSH model request. 12.1 s total. |
| `delegate-dsh-dsh`, `cancel-dsh-dsh`, `parallel-dsh-dsh` | Exact `deepseek-official/deepseek-v4-flash` low parent. Native-default children completed, cancelled and completed twice respectively; all four deliveries consumed. |

Separate diagnostic runs, not substitutes for the clean plan: `after-trace/desktop-qa-EL4x6a/` and `after-trace.log` show the model requests for five repaired cases. `extra/desktop-qa-6RkN8F/` captured Desktop timing only. `handoff/desktop-qa-WtSzGC/` and `handoff.log` record Pi epoch 1 read result, DSH epoch 2 preparation and route confirmation with successful source retirement, one DSH recall containing that marker, then Pi epoch 3 with the same retirement and recall checks. Removed the temporary instrumentation and restaged a clean build (`clean-build.log`, `doctor` passed). Its digest differs from the tested build; generate a fresh plan after rebuilding.

## Regression checks

- Extended the ordinary Pi child in `pi_shared receipts` to request read and write approvals back-to-back, checking both native IDs and positive answers before emitting matching hook receipts. The old service produced unreconciled delivery (`red.log`); the fixed service passed (`green.log`). The offline planner assertion failed on the old explicit child route and passed after repair (`node --test tools/acceptance/desktop-plan.test.mjs`, 6/6).
- `scoped-short-native/results.jsonl` and sibling logs: isolated `pi_shared` steering, interrupt and receipts; `codex_native shared-children` including the explicit DSH route rejection at the managed MCP boundary; installed Pi `dispatch --include-ignored` 28/28 including 12 installed cases; installed `dsh_acp --dispatch-native`, `--native-tools`, `--native-parity`. All exited successfully. No adapter change required.
- Rebuilt `e` and `e-server` and reused a private copy of the independent 120×36 ConPTY tool probe against the fixed binaries only. `terminal/tool-{1,2}-candidate/` each recorded the read and write results, exact file content, visible `REPLYSENDTOOLS`, no overlap error and normal terminal/service exit. This is not a full terminal qualification.
- Server `shared_session::actor permissions:: delegation::` filters: 26 passed. Workspace formatting and scoped Clippy passed (existing warnings). `doco check worker-adapter-features` passed mechanical checks with the expected open tasks and blockers. No public contract, persistent format or architecture change.

**Handoff:** Independent S high must rebuild and repeat the entire offline plan, not add these results to the earlier 32 passes. The remaining first-attempt, launch-profile, terminal, matched A20 and separately authorized live evidence in the independent report are still outstanding. Do not complete or archive on this repair run.
