# Synthetic reference traces v1

Use a new private endpoint and temporary state for each run. These are expected observations, not results from an implementation. Unless stated otherwise, every row continues the prior state. The stream is S, conversation C, controller generation 7, binding (1,5), route Pi. A desktop attach advertises charts; a terminal attach does not. Do not compare frame counts between clients.

| Input | Required observation |
|---|---|
| Initial S:0, before 9, history users 9 and 11 (both `same`) | Two users in record order, no native activation |
| Bind, then queue one AfterTurn entry 40, updates 1 and 2 | One waiting entry on Pi, not admitted |
| Older(9), then private acceptance of an ordinary send after a composer edit | New edit survives; live cursor still 2; no inferred echo |
| History [], before 6; update 3 removes 40; Older(6) returns users 1 and 5, end | Users 1,5,9,11; queue empty; committed cursor S:3/end |
| Submit once, lose reply and connection halfway through update 4 | Unknown delivery, no resend. Sibling remains usable. A deliberately reused numeric ID on a different connection cannot complete the old request |
| Resume S:3/end, no header binding, then update 4 (title) | Binding retained; title changes once, no new rows |
| Takeover, control update 5 before direct success | New controller generation, reply consumed once, live cursor 5 |
| Drop update 6 and deliver 7 | Reject, still S:5/end, no application of 7 |
| Reconnect after expiry, snapshot R:12 through 11, history 9 and 11, partial answer, bound child decision, task, submission | One replacement containing both users and all four live facts; no replay of the unknown send |

Fork the last step independently with wrong C, mismatched history cursor, watermark 10, duplicate task section, truncated final section and a direct reply instead of a section. Each leaves the original view intact. Fork resume with a different stream, sequence or before; reject each. Fork Older(9) with before 9 or record 9; reject each. Retire a controller before recovery confirmation or a binding before its private result; neither grants a new action. In the native fixture admit both sends once, drop only the second reply and count exactly two dispatches after reconnect.

For projection compare `scrollback_stream_and_tool_workload_v1`: four history users, first chunk, twelve four-user prepends alternating with twelve UTF-8 suffixes, then a command start and finish. Expected users 1 through 52, one exact answer, one finished tool. Count full view emissions, total items in them and suffix deliveries independently. For tab switching retain two active subscriptions, alternate focus ten times without inputs, expect zero mutations or worker activations and unchanged drafts. Missing paint or layout instrumentation is unavailable, not zero.
