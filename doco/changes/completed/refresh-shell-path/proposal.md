<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2027-01-01T12:59:41Z completed-at=2027-01-01T13:09:37Z archived-at=- -->
# refresh-shell-path

## Purpose
A desktop-launched service can miss agent launchers and interpreters configured only in Bash's interactive startup file. A single slow or failed PATH probe can also leave a running service unable to find them until restart (#49).

## Scope and acceptance
On Linux, recover Bash's interactive non-login and login directories in that order, within one bounded sequential scan. Verify that real Bash finds an rc-only launcher and its interpreter while retaining login-only tools. Keep inherited directories first, known locations last, and synchronous lookup free of shell startup.

Replace once-per-process initialization with one shared scan at a time. Installed-agent scans refresh immediately; model queries may refresh stale results. Ordinary sessions and usage queries reuse successful scans. Retry degraded scans after a cooldown, keep usable paths through failures, and isolate concurrent waiters from cancellation. Verify recovery after editing shell configuration without restarting the host. Update the runtime contract. Do not import another client's environment, change the IPC protocol, or retry native agent launches.

## Result
Linux Bash now contributes both interactive and login paths. The host shares refreshes, retains each source through transient failures, and can recover without restarting. No client environment or protocol change was needed.

Verification: Linux container platform tests used real Bash and isolated startup files to check launcher and interpreter selection, refresh, cooldown and cancellation. A separate Linux IPC smoke check used one running `e-server` and a fixture Codex executable: a timed-out scan missed it, correcting `.bashrc` exposed it, a failed refresh retained it, and a successful removal cleared it. No scan ran the fixture. Windows platform, model discovery and server architecture tests passed.
