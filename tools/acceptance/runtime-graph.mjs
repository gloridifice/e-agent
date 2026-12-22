import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { adapters } from './desktop-plan.mjs';

const runtime = 'e-runtime';
const kernel = 'e-agent-kernel';
const sdk = 'e-agent-adapter';
const acp = 'e-agent-acp';
const server = 'e-server';
const concrete = adapters.map(name => `e-adapter-${name}`);
const frontends = new Set(['e-agent', 'e-client', 'e-desktop', 'e-frontend', 'e-mobile', 'e-native-ui', 'e-tui']);
const uiLibrary = /^(?:yummy-gpui|gpui(?:-.*)?|ratatui|crossterm|arboard)$/;

export function readRuntimeGraph(cwd) {
  // Use declarations, not the current feature/target selection: even dormant production edges matter.
  const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--offline', '--locked', '--no-deps', '--format-version', '1'], {
    cwd, encoding: 'utf8', timeout: 30_000, maxBuffer: 8 << 20, windowsHide: true,
  }));
  return checkRuntimeGraph(metadata);
}

export function checkRuntimeGraph(metadata) {
  const members = new Set(metadata.workspace_members);
  const workspace = new Map(metadata.packages.filter(pkg => members.has(pkg.id)).map(pkg => [pkg.name, pkg]));
  const issues = [];
  const edges = {};
  for (const [name, pkg] of workspace) {
    const dependencies = pkg.dependencies.filter(dep => dep.kind !== 'dev');
    // Keep renamed and platform-specific dependencies under their real package names.
    edges[name] = [...new Set(dependencies.map(dep => dep.name))].sort();
    for (const dep of dependencies) {
      const member = workspace.get(dep.name);
      if (member && (!dep.path || resolve(dep.path, 'Cargo.toml') !== resolve(member.manifest_path)))
        issues.push(`${name} -> ${dep.name}: not the workspace package`);
    }
  }
  const required = [runtime, kernel, sdk, acp, server, ...concrete];
  for (const name of required) if (!workspace.has(name)) issues.push(`Missing workspace member: ${name}`);
  const normal = (from, to) => workspace.get(from)?.dependencies.some(dep =>
    dep.kind == null && !dep.optional && !dep.target && dep.name === to);
  for (const name of [kernel, server]) if (workspace.has(name) && !normal(name, runtime))
    issues.push(`${name} must directly depend on ${runtime} in production`);
  for (const name of [kernel, ...concrete]) {
    if (workspace.has(name) && workspace.has(server) && !normal(server, name))
      issues.push(`${server} must compose ${name} as an unconditional normal dependency`);
  }
  for (const name of edges[runtime] ?? []) if (workspace.has(name)) issues.push(`${runtime} -> ${name} is forbidden`);
  for (const root of [kernel, sdk, acp, ...concrete]) {
    const queue = [[root]];
    const seen = new Set([root]);
    for (const chain of queue) for (const next of edges[chain.at(-1)] ?? []) {
      if (seen.has(next)) continue;
      seen.add(next);
      const path = [...chain, next];
      if (frontends.has(next) || next === server || next.startsWith('e-adapter-') || uiLibrary.test(next) ||
          (root === kernel && [sdk, acp].includes(next))) issues.push(`Forbidden dependency: ${path.join(' -> ')}`);
      if (workspace.has(next)) queue.push(path);
    }
  }
  return { ok: issues.length === 0, issues, edges };
}
