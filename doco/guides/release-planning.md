# Release planning

> Status: Current
> Authority: Version scheduling, feature integration and maintenance fixes. See [Release](development.md#release) for build, signing and publication instructions.

Plan several releases in GitHub Milestones, but integrate work on one trunk, `master`. A milestone records what the maintainer intends to ship. The published Git tag identifies what actually shipped. Planning a version does not require a branch, a pull request or a GitHub Project.

## Plan a version

Normally maintain one **Stable** release line for fixes and one **Current** release in development. **Next** and **Future** milestones can hold work that starts early. Issues without a target version form the **Backlog**. These are planning terms, not additional labels or branches.

Under **Issues → Milestones**, use the exact intended tag as the title, for example `v0.6.0`. Use `vMAJOR.MINOR.PATCH`: reserve major releases for major product milestones or compatibility changes, minor releases for features and substantial improvements, and patches for fixes and necessary stabilization. Set the optional due date only when there is a target date.

Keep the description short. The assigned issues are the scope list. For example:

```markdown
## Goal

Let users find and resume a previous session from the desktop sidebar.

## Release criteria

- No release blockers remain.
- Users can find a session, reopen it and continue the conversation after a restart.
- The release candidate passes the required checks and upgrade rehearsal.
```

## Schedule work

Use one issue for each feature, defect or improvement that can be accepted or deferred independently. Reuse existing issues. Routine cleanup and implementation steps do not need separate issues just to count progress.

- Assign the issue to its intended release. Leave it unassigned to a milestone if the version is undecided.
- Reuse type labels such as `bug` and `enhancement`. Add `refactor` or area labels only when useful.
- When prioritizing, use `P0` for a release blocker, `P1` for a core commitment, `P2` for deferrable work and `P3` for low-priority or exploratory work.
- Keep the expected outcome in the issue. Link any relevant Doco change by ID for design, implementation tasks and acceptance details. Follow the [change policy](../../AGENTS.md#change-policy) independently of issue status.

Close a delivered issue after integration and acceptance. To reschedule unfinished work, move the open issue to another milestone or clear its milestone. Keep the same issue and branch. If the code has already landed, verify that the release build excludes the deferred behavior or revert it before shipping. Moving the issue alone does not change the build.

## Develop in parallel

Use topic branches such as `feat/session-search`, `fix/session-restore` and `refactor/history-store`. Leave versions out of their names so a schedule change does not require a rename. Prefer separate worktrees for concurrent tasks. Use `preview/*` for temporary integration checks, not as a base for new work.

Keep future work on its topic branch until it belongs in the current release, unless a verified feature gate keeps it out of the stable build. Sync from `master` when a dependency changes, when resuming stale work or before integration if the branches have diverged. There is no need to update every topic after every fix.

For example, if `feat/session-search` branched before a fix shipped in `v0.3.0` and targets `v0.4.0`, first confirm the fix is on `master`. Merge `master` into the topic and check both the fix and the feature together. When the feature is in scope and accepted, merge it into `master`. Prefer `git merge --no-ff feat/session-search` for a distinct feature boundary. A fast-forward is not required. Rebase only private work that nobody else depends on.

## Freeze and publish

1. Review open issues. Resolve blockers and explicitly decide whether to defer any unfinished commitments. Move nonblocking work out of scope rather than holding the release for it.
2. Freeze the candidate. Push the exact commit to `release/X.Y.Z` for rehearsal. Once the candidate is isolated, `master` can accept the next release's features. Limit the release branch to fixes and release preparation.
3. Check the candidate against the milestone criteria and [release validation requirements](testing.md#release-assets-and-package-archives). GitHub's completion percentage is not a release check.
4. Follow the [binary release procedure](development.md#github-binary-releases). Require a successful rehearsal and preflight before tagging the verified commit. Close the milestone only after Stable publication succeeds. Retire the branch when support ends and keep the published tags.

## Carry fixes forward

For a defect affecting Stable and `master`, start a `fix/*` branch from the oldest affected supported line. If no maintenance branch exists, start from the affected Stable tag. Merge the fix separately into the maintenance line and `master`, then verify the affected behavior on both. Keep release-only version bumps and packaging changes off the shared fix branch.

If the fix landed on `master` first, backport just the required fix to the maintenance line. Never merge unrelated features into Stable. CI may flag missing fixes or conflicts, but do not cascade automatic merges across version branches. Resolve conflicts explicitly and repeat the relevant checks.

## Agent permissions

Check the relevant issue, milestone and Doco change when planning work. Leave an unknown target version undecided. Implementation alone does not authorize early integration, changes to the release plan, public GitHub writes, release branch creation, tagging or publication. Obtain the maintainer's authorization for those actions.
