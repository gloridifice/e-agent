# Implementation design

## 1. Baseline and goals
Start at 92d08020 plus the uncommitted standalone website Bot preview (visual reference only). Existing Store queues SQLite work on its bounded worker (storage/mod.rs, db.rs schema 25). worktrees::discover already provides checkout metadata. Existing local_catalog, shared_session/catalog.rs and e-client/local/catalog.rs handle one-shot probes but have no Bot API.

## 2. Overall approach
e-agent-store owns the additive migration, uniqueness, identity and durable state. Use the project Git common directory, not a branch name; non-Git keys use the canonical directory. Prefer the stable main root for the saved Bot when available. Insert a real ordinary resumable conversation and its Bot record atomically; do not create a worker. Conversation ID is also Bot ID. Keep task records distinct from app_tasks. Query on the bounded worker; perform Git discovery outside it. Reject scratch, absent and invalid roots. Preserve unrelated records. Local protocol 61 requires aligned local binaries. No LAN change.

## 3. APIs and data model
Shared types: e_runtime::bot in crates/e-runtime/src/bot.rs. The integration owner supplies this file, local catalog wiring, protocol version and LocalHost::bot(Request) -> io::Result<Snapshot>. Store provides these async methods (arguments owned, returns storage::Result):
- bot_request(&self, request: e_runtime::bot::Request) -> Result<Snapshot> for Desktop. List returns profiles (including hidden), routes, bounded recent jobs but no facts. Other operations return current snapshot with facts only for the selected Bot (Routes is global). Create maps cwd to its real root. Profile/visibility/memory address the exact Bot conversation.
- bot(&self, id: ConversationId) -> Result<Option<e_runtime::bot::Profile>>; bot_tasks(&self, owner: ConversationId) -> Result<Vec<e_runtime::bot::Task>>; bot_task_for(&self, target: ConversationId) -> Result<Option<Task>> (latest assignment, including terminal). bot_same_project(&self, owner: ConversationId, cwd: PathBuf) -> Result<bool>.
- reserve_bot_task(&self, task: Task) -> Result<bool> inserts before dispatch. A fresh task has unique id, owner and target string conversation IDs (target can be preallocated), state Running. Return false on duplicate id; reject conflicting active target/other owner. transition_bot_task(&self, id: String, from: TaskState, to: TaskState, summary: String, user_cancelled: bool) -> Result<bool> compare and set. confirm_bot_delivery(&self, id: String, outcome: TaskState) -> Result<bool> records one receipt for the matching terminal outcome without rewriting it. Mark unfinished Running as Uncertain only on exclusive service recovery via explicit recover_bot_tasks(&self) -> Result<()> called by service, never on generic Store::open. Coordinate with doco:workspace-bot-coordination via this API.

## 4. Algorithms and rules
Use explicit bounded remember, edit, forget and recall (literal substring including two-character Chinese, pinned first); never reconstruct facts from old turns. Empty routes mean no assignments; validate concrete routes and notes. Limit profile fields, memory, per-turn text and catalog responses; reject invalid shapes/tones. Respect leases, transactions and existing offline deletion integrity. Preserve active jobs when bounding history. Reject cross-Bot fact edits and never let an unrelated conversation claim ownership.

Upgrade v27 in place to v28. Mark legacy associations without inventing positions and distinguish confirmed user cancellation from the outcome and receipt. Use the leased record sequence for display-only dispatch links. The project index supplies legacy IDs and the last saved target outcome, independent of the bounded catalog. Return no assignment summaries in the Desktop catalog.

Upgrade v28 to v29 in place. Store optional exact work and role labels in the assignment ledger, with no inference for existing rows. Index the latest association by project owner and work independently of catalog limits. Require an exact predecessor and independent saved target for continuation. Resolve the latest saved route separately from immutable dispatch cards.

## 5. Fixed decisions and discretion
The scope, authorization boundaries, cross-team APIs and persistence rules above are fixed. Local helper names, layout details and test fixtures are discretionary. No new runtime, network authority or TUI workflow. The integration owner synchronizes shared architecture and reviews inter-package behavior. Blocked: none.

## 6. Verification and documentation impact
Run scoped store Bot tests covering migration/reopen, linked worktrees, isolation, correction/forget, route persistence, task deduplication and recovery. Integration owner verifies local IPC and documents it in runtime-and-adapters; update configuration-and-storage for delivered formats.
