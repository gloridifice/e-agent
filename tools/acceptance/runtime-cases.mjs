import { adapters } from './desktop-plan.mjs';

export const contracts = {
  A01: 'registration and launch', A02: 'conversation lifecycle', A03: 'queue, stop and recovery',
  A04: 'prompt injection and context', A05: 'native tools and permission review', A06: 'side questions',
  A07: 'context compaction', A08: 'history and capability tools', A09: 'orchestration tools',
  A10: 'capability disclosure and isolation', A11: 'long-turn progress', A12: 'inspectable thinking',
  A13: 'startup', A14: 'settlement', A15: 'tool semantics', A16: 'permissions',
  A17: 'presentation and history', A18: 'recovery', A19: 'protocol fidelity', A20: 'performance',
};

const cargo = (pkg, test, ...args) => ({ cargo: ['test', '-p', pkg, '--test', test, ...(args.length ? ['--', ...args] : [])] });
const rust = (pkg, test, ...args) => ({ cargo: ['test', '-p', pkg, ...args, test, '--', '--nocapture'], test });
const terminal = name => ({ terminal: name });
const desktop = (id, mode = 'offline') => ({ desktop: id, desktopMode: mode });
const scenario = (id, mode, adapter, contracts, description, run, options = {}) =>
  ({ id, mode, adapter, contracts: contracts.split(' '), description, ...run, ...options });
const fixture = (...args) => scenario(args[0], 'fixtures', ...args.slice(1));
const native = (...args) => scenario(args[0], 'native', ...args.slice(1));
const rendered = (id, adapter, contracts, description, mode) =>
  scenario(id, 'rendered', adapter, contracts, description, desktop(id, mode), { frontend: 'desktop' });
const dsh = (...args) => cargo('e-server', 'dsh_acp', ...args);
const pi = (...args) => cargo('e-agent', 'pi_shared', ...args);
const codex = (...args) => cargo('e-agent', 'codex_native', ...args);
const asPty = { frontend: 'tui' };

export const cases = [
  fixture('module-boundaries', 'shared', 'A10', 'Server and adapter production module cycles',
    rust('e-server', 'server_', '--test', 'architecture')),
  fixture('tui-boundary', 'shared', 'A10', 'TUI module cycles and leaf boundaries',
    rust('e-server', 'tui_production_modules_are_acyclic', '--test', 'architecture')),
  fixture('pi-queue', 'pi', 'A03 A14', 'Queue delivery and server scheduling', pi('queue')),
  fixture('pi-receipts', 'pi', 'A09 A14 A18', 'Owned child, bounded launch and callback receipts', pi('receipts')),
  fixture('pi-callback-delegation', 'pi', 'A09 A14', 'Entered Pi callbacks may delegate without a new user turn', pi('callback-delegation')),
  fixture('pi-side', 'pi', 'A06', 'Fresh side worker and parent queue isolation', pi('btw')),
  fixture('pi-compaction', 'pi', 'A04 A07', 'Bounded checkpoint and handoff projection', pi('checkpoints')),
  fixture('codex-operations', 'codex', 'A02 A05 A09 A12 A14 A16', 'Native item, approval, callback delegation, progress and completion correlation', codex()),
  fixture('codex-handoff-failure', 'codex', 'A04 A18', 'Rejected candidate does not dispatch or replace the source', codex('failed-handoff')),
  fixture('antigravity-shared', 'antigravity', 'A02 A05 A11 A14 A16', 'ACP stream, manual reviews and background-work hold', cargo('e-agent', 'antigravity_native', 'shared')),
  fixture('claude-stream', 'claude', 'A01 A02 A11 A12 A13 A14 A16 A18', 'Claude stream-json launch, owned turns, restrictions and diagnostics', cargo('e-agent', 'claude_native')),
  fixture('cursor-acp', 'cursor', 'A01 A02 A04 A05 A13 A14 A16 A18', 'Cursor trust, exact routes, turns and uncertain recovery', cargo('e-agent', 'cursor_native')),
  fixture('dsh-acp', 'dsh', 'A01 A02 A04 A05 A10 A13 A14 A16 A18', 'DSH startup, reviews, handoff and unconfirmed work', dsh()),
  fixture('dsh-slow-start', 'dsh', 'A13', '32 s ACP initialize reaches service dispatch and settles', dsh('--slow-start')),
  fixture('cursor-slow-start', 'cursor', 'A13', 'Delayed Cursor initialization survives both launch budgets', dsh('--slow-cursor-start')),
  fixture('kernel-behavior', 'shared', 'A13 A14 A18', 'Startup, stop, settlement and cleanup invariants', cargo('e-agent-kernel', 'behavior')),
  scenario('dsh-read-replay', 'replay', 'dsh', 'A02 A14 A15 A19', 'Scrubbed DSH 0.2.2-rc.5 other-kind read, sparse completion and follow-up', dsh('--replay-tools'), { captureVersion: '0.2.2-rc.5' }),
  native('pi-route', 'pi', 'A01 A07 A08 A17', 'Exact temporary route, closure, checkpoint and two-page snapshot in a real PTY', terminal('pi-route'), asPty),
  native('pi-command', 'pi', 'A09 A14 A17', 'Installed Pi command input and result in a real PTY', terminal('pi-command'), asPty),
  native('codex-turns', 'codex', 'A02 A17', 'Two Responses API turns in a real PTY', terminal('codex'), asPty),
  native('dsh-terminal', 'dsh', 'A02 A17', 'Real DSH ACP loopback renders contextual turns', terminal('dsh-native-tui'), asPty),
  native('dsh-tools', 'dsh', 'A02 A14 A15 A19', 'Real DSH read effect, scoped result and second model request', dsh('--native-tools'), { requires: 'dsh-launcher' }),
  native('dsh-models', 'dsh', 'A01 A13', 'Detached directory, exact model and effort on real requests', dsh('--native-models'), { requires: 'dsh-launcher' }),
  native('dsh-parity', 'dsh', 'A06 A07 A08', 'Native isolated side question, compaction and history retrieval', dsh('--native-parity'), { requires: 'dsh-launcher' }),
  native('dsh-lifecycle', 'dsh', 'A02 A09 A14 A16 A18', 'Native descendant settlement and cancellation or explicit hold', dsh('--native'), { requires: 'dsh-launcher' }),
  native('claude-loopback', 'claude', 'A01 A02 A05 A06 A08 A09 A14 A16', 'Version-dependent native Messages suite; app tools only on supported versions',
    cargo('e-agent', 'claude_native', '--real-claude'), { requires: 'claude-executable' }),
  native('antigravity-loopback', 'antigravity', 'A19', 'No isolated native success driver', {}, { unavailable: true }),
  native('cursor-loopback', 'cursor', 'A19', 'No isolated native success driver', {}, { unavailable: true }),
  rendered('preview-privacy', 'shared', 'A17', 'Masking and selection; fixture only', 'fixture'),
  rendered('sidebar-agents', 'shared', 'A17', 'Chat and task label placement; fixture only', 'fixture'),
  rendered('chat-pi', 'pi', 'A02 A17', 'Native chat and reopen'),
  rendered('chat-codex', 'codex', 'A02 A17', 'Native chat and reopen'),
  rendered('chat-dsh', 'dsh', 'A02 A17', 'Native chat and reopen'),
  rendered('handoff-pi-codex', 'pi', 'A04 A17', 'Directed native handoff and return'),
  rendered('handoff-codex-dsh', 'codex', 'A04 A17', 'Directed native handoff and return'),
  rendered('handoff-dsh-pi', 'dsh', 'A04 A17', 'Directed native handoff and return'),
  rendered('history-dsh', 'dsh', 'A08 A17', 'Native MCP history lookup'),
  rendered('approval-dsh', 'dsh', 'A05 A16 A17', 'Native denial and rendered review'),
  rendered('tools-pi', 'pi', 'A05 A15 A17', 'Native read, write, edit and command Preview'),
  rendered('tools-dsh', 'dsh', 'A05 A15 A17', 'Native file read, filename and Preview, distinct from MCP history'),
  scenario('scrollback', 'performance', 'shared', 'A20', 'Deterministic projection order, bounded work and suffix count',
    rust('e-client', 'scrollback_stream_and_tool_workload_v1', '--lib'), { metric: 'projection' }),
  scenario('terminal-attach', 'performance', 'shared', 'A20', 'Cold attach and reconnect workload',
    rust('e-agent', 'session_trace_v1', '--bin', 'e'), { metric: 'session' }),
  scenario('tui-frames', 'performance', 'shared', 'A20', 'Release ANSI frame counters and timing baseline; no wall-clock threshold',
    { cargo: ['run', '--release', '-p', 'e-agent', '--example', 'timing_frames'] }, { frontend: 'tui', metric: 'frames', timings: true }),
];

// Full admission is stricter than a scoped observation. An empty lane means
// no complete end-to-end scenario exists yet, not "not applicable".
export const admission = adapters.flatMap(adapter => Object.keys(contracts).filter(id => id !== 'A20').flatMap(contract => {
  const layers = Number(contract.slice(1)) <= 12 ? ['native', 'tui', 'desktop']
    : contract === 'A17' ? ['tui', 'desktop'] : contract === 'A19' ? ['replay', 'native'] : ['native'];
  return layers.map(layer => {
    const relevant = cases.filter(s => s.adapter === adapter && s.contracts.includes(contract) &&
      (layer === s.mode || layer === s.frontend || (layer === 'native' && s.desktopMode === 'offline')));
    const requires = relevant.map(s => s.id);
    const missing = contract === 'A19' && adapter === 'dsh'
      ? 'Negotiated capabilities and permission callbacks are not covered by the read capture'
      : requires.length ? 'Partial coverage only; full contract evidence is outstanding' : 'No qualifying scenario in this lane';
    return { adapter, contract, layer, requires, missing };
  });
}));

admission.push({ adapter: 'shared', contract: 'A20', layer: 'performance',
  requires: ['scrollback', 'terminal-attach', 'tui-frames'],
  missing: 'No comparable multi-sample cold launch, streaming, peak memory and repeated-teardown baseline',
});