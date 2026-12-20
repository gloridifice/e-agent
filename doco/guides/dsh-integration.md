# DSH integration

> Status: Current
> Authority: Windows Desktop ACP prerequisites and [WebSocket bridge deployment](../specs/dsh-bridge.md#deployment).

## Windows Desktop

Install a DSH CLI with the `acp` profile and configure native DSH authentication. The tested combination is Node.js 24.21.0 and `npm install --global @deepseek-ai/dsh@0.2.2-rc.5`. Check `where.exe dsh` and `dsh --version` if multiple Node installations are present. To select a specific launcher, set `EAGENT_DSH_ACP_EXECUTABLE` to its absolute `.cmd` or `.exe` path before starting `e-server`. Restart the service after changing its environment.

Select DSH's native default in the current chat and send ordinary text. Desktop uses `dsh --profile acp` without `e dsh setup`, a WebSocket service or an experimental setting. An incompatible CLI fails without trying the bridge. A previous bridge conversation is not converted to ACP.

## WebSocket bridge

The remaining instructions apply to the default terminal route and non-Windows Desktop.

The DSH module in `e-server` embeds the production bridge package and canonical protocol contract at build time. The bridge runs inside a dedicated DSH profile named `e`; replacing files in the repository does not update that deployed copy or a running DSH service.

## DSH home and profiles

A non-empty `DSH_HOME` selects the DSH home. When it is unset, empty, or whitespace-only, setup and launcher behavior fall back to the platform user home joined with `.dsh`.

The relevant profiles are:

- `e` — the profile provisioned and launched by `e --agent dsh`.
- `web` — an optional development profile supported by the mount script.
- `dshe` — the legacy dedicated profile name.

On setup, if `profiles\e` is absent and `profiles\dshe` exists, the legacy directory is moved to `profiles\e` before normal provisioning. Stop DSH around this migration. If `e` already exists, setup does not merge or remove the legacy tree.

## Packaged setup and updates

The normal source-install and update flow is:

```powershell
node tools/sync-release-assets.mjs   # required after changing bridge/
cargo dev
e dsh setup
```

`e dsh setup` checks that pnpm is executable before modifying the profile, materializes the embedded bridge, registers it in the profile, runs the DSH plugin installer, validates the installation, and only then records successful setup. Restart any running DSH service after setup so it loads the new bridge.

Use this packaged flow when validating the bridge embedded in the executable. It does not depend on the source checkout after installation.

## Development mount

For faster bridge iteration without rebuilding `e`, mirror the checkout into a selected profile:

```powershell
.\tools\mount-bridge.ps1 -Profile e    # or: -Profile web
dsh plugin --profile e install          # use the same selected profile
```

Restart the selected DSH service after the copy and plugin installation. The script creates the profile skeleton when needed and mirrors the physical bridge package; a junction is not suitable because package resolution must occur under the profile's module tree.

Keep `tools/mount-bridge.ps1` compatible with Windows PowerShell 5.1. PowerShell variable names are case-insensitive, an empty `DSH_HOME` must retain the user-home fallback, and Node JSON files must be written as UTF-8 without a BOM.

## Setup readiness

Successful setup is recorded at `%DSH_HOME%\profiles\e\.dshe-setup.json`. The record identifies the setup schema, profile, embedded bridge digest, and wire protocol. On the first eligible send, `e-server` checks that the record matches the executable and that the required profile structure exists before acquiring DSH. Opening and closing a detached DSH pane does not check the setup or start DSH.

A missing, outdated, malformed, or structurally damaged setup is repaired by rerunning:

```powershell
e dsh setup
```

Then restart DSH. Do not hand-edit the setup record.

## Shared sessions

Interactive DSH runs through `e-server`; there is no in-process fallback. Set `DSH_HOME` and any `DSH_PERMISSION_MODE` override before starting the service. A frontend joining a running service does not replace its environment. `e dsh setup` and `e dsh clean` do not require `e-server`.

With the current host, DSH can confirm inbox admission but not settlement of that exact input. `e-server` therefore does not send a second prompt or replay the first in that binding. The [session contract](../specs/interaction-and-sessions.md#session-lifecycle) describes what remains available on reattach and after worker retirement.

## Upgrade verification

After changing DSH compatibility metadata or making a compatibility-sensitive bridge change, deploy and restart first, then run the deployed-copy gate described in [testing](testing.md). Testing only `bridge/src` does not prove that the selected profile contains the current package.
