<!-- doco:lifecycle v=1 created-at=2026-12-23T03:22:09Z completed-at=- archived-at=- -->
# callback-batches

## Purpose
Make background results identifiable to the model and show users which results were delivered together, including when a callback ends silently.

## Scope and acceptance
Include the task name alongside its ID in command and child callbacks without changing follow-up instructions. Combine up to 16 already-ready compatible commands under the existing 64 KiB limit. Keep child results separate. Render each real delivery as its own compact group in Desktop and TUI, live and on replay. Twenty small compatible commands ready together must show two distinct groups of 16 and 4, not one group of 20.

After successful silent callback handling, show a localized history-only notice, “模型已收到回调，模型认为无需进一步操作”. Keep one notice at the end of consecutive silent batches. Remove it if a subsequent callback in that sequence produces visible output or uses a tool. A user message starts a new sequence. Never classify errors, interruption or timeout as silence. Do not force replies, retry delivery or change model instructions.

## Result
Pending — not completed.
