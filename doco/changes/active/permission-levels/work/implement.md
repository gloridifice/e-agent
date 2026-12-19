# Implementation design

## 1. Baseline and goals
permissions.rs stores a boolean and adapters cache launch eligibility, excluding Pi. Replace with live server policy.
## 2. Overall approach
Register stateless handlers by agent and share ACP mechanics. Separate native identity, one-time response selection and semantic evidence from the conversation broker's policy. The actor arbitrates parent and ordinary child decisions. Keep adapter validation and native response identity.
## 3. APIs and data model
Use a shared enum and controller-fenced actions. Store global and conversation preferences under the existing config lock. Publish effective state through shared IPC.
## 4. Algorithms and rules
Resolve override before default. Reconsider pending operations on policy change. Apply the same level resolver to the actor's separate history gate. Full bypasses only presentation of the review; retain the live controller, binding, run, record, field, expiry and paging checks. At decision time the broker can approve an identified ACP operation from the current callback alone in Full access. In Automatic and Manual it declines inconsistent evidence, including changed commands, search terms or file targets. This does not relax ownership, lifecycle or one-time option validation. Prefer reversible native review at turn boundaries. Without it Automatic requires exact harmless inspection evidence; ambiguous prompts stay manual. Pi gates actual calls through a private companion hook, not extension UI copy. Preserve review routing for live children across parent handoff without reassigning callback ownership. Never restart active work or revoke prior grants.
## 5. Fixed decisions and discretion
Use [ACP fallback](specs/acp-fallback.md) for the revised evidence and terminal rules. Keep explicit execution limits independent of approval under doco:execution-boundaries. Prefer verified native full mode when the next turn can safely narrow it. Do not leave an irrevocable process-wide bypass after a downgrade. Otherwise keep native review and broker one-time decisions. Preserve missing cwd evidence without synthesizing a workspace. UI presentation remains local.
## 6. Verification and documentation impact
Test migration, review routing and live switches; check workspace and update configuration, runtime and interaction specs.
