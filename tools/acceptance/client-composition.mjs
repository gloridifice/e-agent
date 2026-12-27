#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { parseArgs } from 'node:util';

const darwin = 'aarch64-apple-darwin';
const gpui = /^(?:yummy-gpui|gpui(?:-|$))/;
const adapter = /^(?:e-adapter-|e-agent-(?:acp|adapter)$)/;
const rules = {
  desktop: { root: 'e-desktop', target: darwin, deny: ['e-mobile', 'e-server', 'e-agent', adapter],
    forbidFeatures: { 'e-client': ['direct'] } },
  tui: { root: 'e-tui', target: darwin, deny: ['e-desktop', 'e-native-ui', gpui, adapter] },
  terminal: { root: 'e-agent', target: darwin, deny: ['e-desktop', 'e-native-ui', gpui] },
  'native-ui': { root: 'e-native-ui', target: darwin, require: 'e-frontend', deny: [
    'e-agent', 'e-agent-store', 'e-client', 'e-desktop', 'e-mobile', 'e-runtime', 'e-server', 'e-tui', 'e-visitor',
    'quinn', 'rusqlite', 'libsqlite3-sys', adapter,
  ] },
  mobile: { target: 'aarch64-apple-ios-sim', forbidFeatures: {
    'e-client': ['local', 'lan', 'local-catalog'], 'e-runtime': ['local'],
  }, deny: [
    'e-agent', 'e-agent-store', 'e-desktop', 'e-server', 'e-tui', 'rusqlite', 'libsqlite3-sys',
    'portable-pty', 'alacritty_terminal', adapter,
  ] },
};

const { values, positionals } = parseArgs({ allowPositionals: true, options: {
  package: { type: 'string' }, 'visitor-package': { type: 'string' },
  target: { type: 'string' }, features: { type: 'string' },
  'no-default-features': { type: 'boolean' }, 'graph-only': { type: 'boolean' },
  help: { type: 'boolean' },
} });
if (values.help) {
  console.log(`From the candidate checkout:
  node tools/acceptance/client-composition.mjs <desktop|tui|terminal|native-ui|mobile>
    [--package NAME] [--target TRIPLE] [--no-default-features] [--features LIST]
    [--visitor-package NAME] [--graph-only]

Checks resolved transitive normal dependencies, then builds one Cargo package for one target.
Use --package for the mobile Rust composition (required) or a differently named native UI.
For mobile, --visitor-package names the reviewed driver package (default: e-runtime).
To check the visitor without the app, use --package e-client --no-default-features --features direct.
--graph-only omits compilation. Mobile rejects local features; Desktop rejects direct dialing.
This gate does not launch an app or qualify Swift, device, or end-to-end behavior.`);
  process.exit(0);
}
const [kind] = positionals;
try {
  if (positionals.length !== 1 || !Object.hasOwn(rules, kind)) throw Error('Select one composition; see --help.');
  if (values.package !== undefined && !['mobile', 'native-ui'].includes(kind)) {
    throw Error('--package only applies to mobile and native-ui.');
  }
  if (values['visitor-package'] !== undefined && kind !== 'mobile') {
    throw Error('--visitor-package only applies to mobile.');
  }
  const rule = rules[kind];
  const required = kind === 'mobile' ? values['visitor-package'] ?? 'e-runtime' : rule.require;
  const pkg = values.package ?? rule.root;
  const packageName = /^[a-zA-Z0-9_-]+$/;
  if (!pkg || !packageName.test(pkg) || (required !== undefined && !packageName.test(required))) {
    throw Error('Provide a Cargo package name; see --help.');
  }
  const target = values.target ?? rule.target;
  const args = ['--locked', '-p', pkg, '--target', target];
  if (values['no-default-features']) args.push('--no-default-features');
  if (values.features !== undefined) args.push('--features', values.features);
  const tree = execFileSync('cargo', ['tree', ...args, '-e', 'normal', '--prefix', 'depth', '--format', '|{p}|{f}'], {
    encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 8 * 1024 * 1024,
  });
  const paths = new Map();
  const stack = [];
  const resolved = new Set();
  let foundRequired = false;
  let directClient = false;
  for (const [index, line] of tree.trimEnd().split('\n').entries()) {
    const row = /^(\d+)\|([a-zA-Z0-9_-]+) v[^|]*\|([^\s]*)(?: \(\*\))?$/.exec(line);
    if (!row) throw Error(`Unrecognized Cargo dependency row: ${line}`);
    const depth = Number(row[1]);
    const [, , name, features] = row;
    if (depth > stack.length || (index === 0 ? depth !== 0 || name !== pkg : depth === 0)) {
      throw Error(`Expected a single normal dependency tree for ${pkg}.`);
    }
    stack.length = depth;
    stack.push(name);
    if (name === required && (depth > 0 || kind === 'mobile')) foundRequired = true;
    if (depth === 0 || name === required || name === 'e-client' || name === 'e-runtime') {
      resolved.add(`${name}=[${features || 'none'}]`);
    }
    const enabled = features.split(',');
    if (name === 'e-client' && enabled.includes('direct')) directClient = true;
    for (const feature of rule.forbidFeatures?.[name] ?? []) {
      if (enabled.includes(feature)) {
        throw Error(`Forbidden feature ${name}/${feature} for ${kind}/${target}: ${stack.join(' -> ')}`);
      }
    }
    if (rule.deny.some(denied => typeof denied === 'string' ? denied === name : denied.test(name))) {
      if (!paths.has(name)) paths.set(name, stack.join(' -> '));
    }
  }
  if (paths.size) throw Error(`Forbidden normal dependencies for ${kind}/${target}:\n${[...paths.values()].join('\n')}`);
  if (required && !foundRequired) {
    throw Error(`Missing package ${required} in normal closure of ${pkg} for ${kind}/${target}`);
  }
  if (kind === 'mobile' && !directClient) throw Error('Mobile requires e-client/direct.');
  console.log(`PASS ${kind}: normal dependency closure of ${pkg} for ${target}`);
  console.log(`Resolved Cargo features: ${[...resolved].join(', ')}`);
  if (kind === 'mobile' && pkg === 'e-client') console.log('Visitor only; no mobile shell checked.');
  if (!values['graph-only']) {
    execFileSync('cargo', ['build', ...args], { stdio: 'inherit' });
    console.log(`PASS ${kind}: isolated Cargo build of ${pkg} for ${target}`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
