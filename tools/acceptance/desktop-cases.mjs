import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { commands, commandResult, childCases } from './desktop-plan.mjs';

export class Verdict extends Error {
  constructor(reason, status = 'fail') {
    super(reason);
    this.status = status;
  }
}
function check(value, reason) {
  if (!value) throw new Verdict(reason);
}
const marker = () => 'QA_' + randomBytes(6).toString('hex').toUpperCase();
const matches = (r, t) =>
  r?.backend === t.backend &&
  (t.model == null ? r.model == null :
    r.model?.provider === t.model.provider &&
      r.model.model === t.model.model &&
      (!t.model.reasoning_effort || r.model.reasoning_effort === t.model.reasoning_effort));
const request = (r) =>
  `agent ${r.backend}${r.model ? `, model ${r.model.provider}/${r.model.model}${r.model.reasoning_effort ? ', reasoning_effort ' + r.model.reasoning_effort : ''}` : ', omit model'}`;

export async function exercise(ctx) {
  const { desk, step, capture, kind, policy, cwd, row, ledger } = ctx;
  const [a, b, back] = policy.sends;
  // The service checks native-default admission before DSH resolves it to an exact model.
  const bound = (actual, planned) => {
    if (planned.backend !== 'dsh' || planned.model) return matches(actual, planned);
    const first = row.confirmed.find((r) => r.backend === 'dsh');
    return first ? matches(actual, first) : actual?.backend === 'dsh';
  };
  const key = (key) => desk.send({ op: 'key', key });
  const type = (text) => desk.send({ op: 'text', text });
  const observe = () => desk.send({ op: 'observe' });
  async function until(test, limit = Infinity, expectFailure = false) {
    const end = performance.now() + limit;
    for (;;) {
      check(performance.now() < end, 'desktop transition timed out');
      const s = await observe();
      if (s.chat?.decision && !(!ctx.hosted && ['withdraw', 'approval'].includes(kind)))
        throw new Verdict('approval or workspace trust required', 'blocked');
      if (
        !expectFailure &&
        (s.error ||
          s.chat?.failure ||
          s.chat?.status === 'Failed' ||
          ['failed', 'uncertain'].includes(s.chat?.phase))
      ) {
        throw new Verdict('desktop reported an error');
      }
      if (ctx.peerError) throw new Verdict('loopback rejected request');
      if (test(s)) return s;
      await desk.send({ op: 'wait', ms: 125 });
    }
  }
  async function select(route) {
    step(`select ${route.backend}`);
    const s = await until((s) => s.chat?.connected && s.chat.controller && s.chat.draft != null);
    if (route.model) {
      const mark = s.marks.find(([, r]) => matches(r, route));
      check(mark, 'model not available in desktop picker');
      await key('ctrl-l');
      await until((s) => s.models);
      if (!row.confirmed.length) await capture('Model picker - ' + route.backend);
      await key(mark[0]);
    } else if (!matches(s.chat.selection, route)) {
      await key('ctrl-l');
      await until((s) => s.models);
      await key('left');
      const start = (await observe()).modelFocus;
      let focus = start;
      for (let i = 0; i < 128 && !matches(focus, route); i++) {
        await key('down');
        focus = (await observe()).modelFocus;
        if (JSON.stringify(focus) === JSON.stringify(start)) break;
      }
      check(matches(focus, route), 'native default missing from picker');
      await key('right');
      await key('enter');
    }
    const selected = await observe();
    check(!selected.menu && matches(selected.chat?.selection, route), 'picker did not select planned route');
    return selected.chat.id;
  }
  async function send(text, chord = 'enter') {
    step('submit through composer');
    await type(text);
    check((await observe()).chat.draft === text.slice(0, 256), 'composer mismatch');
    await key(chord);
  }
  async function answer(route, wanted, minimum = 1) {
    step(`await ${route.backend} reply`);
    const { chat: c, lastUsage } = await until((s) => s.chat && !s.chat.busy && s.chat.answers.length >= minimum);
    check(bound(c.route, route), 'confirmed route mismatch');
    row.confirmed.push(c.route);
    check(c.answers[0].trim() === wanted, 'unexpected assistant marker');
    step(`confirmed ${route.backend}`, {
      route: c.route,
      answers: c.answers.length,
      tools: c.tools.length,
      lastUsage,
    });
    await capture(`${route.backend} - ${wanted}`);
    return c;
  }
  const id = await select(a);
  const token = marker();
  const initial = `Remember this code and reply with only ${token}. No tools.`;
  const recall = 'QA_RECALL: Repeat only the code from the first message. Do not use tools.';
  if (kind === 'alias') {
    await send('Call resolve_model_alias for letter p. Reply only with the provider/model value returned.');
    const c = await answer(a, `${a.model.provider}/${a.model.model}`);
    check(
      c.tools.some((t) => t.success && /^(resolve|resolve_model_alias)$/i.test(t.label)),
      'missing successful alias lookup',
    );
  } else if (kind === 'guard') {
    await send('Check refusal of a synthetic command, child and independent session.');
    await answer(a, 'QA_REFUSED');
    const saved = ledger();
    check(saved.conversations.length === 1 && !saved.tasks.length, 'unplanned work admitted');
  } else if (kind === 'reject') {
    await send(initial);
    await answer(a, token);
    check((await select(b)) === id, 'unexpected replacement');
    await send(recall);
    step('candidate unavailable - preserve source');
    const { chat } = await until((s) => s.chat?.codexRejected, 15000, true);
    check(chat.id === id && matches(chat.route, a) && chat.answers.length === 1, 'failed handoff replaced source');
    await capture('Rejected handoff - source preserved');
  } else if (['chat', 'switch', 'handoff', 'history'].includes(kind)) {
    const readSeed = !ctx.hosted && kind === 'handoff' && ['pi', 'dsh'].includes(a.backend) &&
      [a.backend, b.backend].includes('dsh');
    const seed = join(cwd, 'marker.txt');
    if (readSeed) writeFileSync(seed, token);
    await send(readSeed ? 'QA_READ_SEED: Read marker.txt and reply with only its code.' : initial);
    if ((await observe()).chat?.busy) await capture('Submitted - ' + a.backend);
    const first = await answer(a, token);
    check(first.id === id, 'unexpected conversation replacement');
    if (readSeed) {
      check(first.tools.some(t => t.success && (t.op === 'read' || t.label === 'read')), 'missing native read');
      unlinkSync(seed);
    }
    ctx.verifyRecords = (records) => {
      const expected = kind === 'handoff' ? (back ?? b) : a;
      check(
        records.conversations.find((x) => x.id === id)?.backend === expected.backend,
        'saved binding mismatch',
      );
    };
    if (kind === 'switch') {
      const draft = 'QA-DRAFT';
      await type(draft);
      await key('ctrl-n');
      await until((s) => s.chat?.id && s.chat.id !== id);
      const secondId = await select(b);
      const next = marker();
      await send(`Reply with only ${next}. No tools.`);
      const other = await answer(b, next);
      check(other.id === secondId && !other.answers.includes(token), 'reply leaked into second chat');
      await key('alt-h');
      const restored = (await until((s) => s.chat?.id === id)).chat;
      check(
        restored.draft === draft &&
          restored.answers[0] === token &&
          bound(restored.route, a) &&
          restored.children === first.children &&
          restored.atEnd === first.atEnd,
        'chat state lost on return',
      );
      await capture('First chat - restored draft');
    } else {
      if (kind === 'handoff') {
        check((await select(b)) === id, 'handoff created a different chat');
        check(bound((await observe()).chat.route, a), 'selection changed binding before send');
        await capture('Pending change to ' + b.backend);
      }
      await send(
        kind === 'history'
          ? 'QA_HISTORY: Call e_history_search for the first user record then e_history_read for it. Reply only with its code.'
          : recall,
      );
      const second = await answer(b, token, 2);
      check(second.id === id && second.answers.at(-1) === token, 'history lost on follow-up');
      if (kind === 'history') ctx.required.push('e_history_search', 'e_history_read');
      else check(second.tools.length === first.tools.length, 'unexpected tools during recall');
      if (kind === 'chat') {
        step('reopen from sidebar without sending');
        const [x, y] = (await observe()).tab.map((n) => Math.round(n * desk.ready.scale));
        await desk.send({ op: 'click', button: 'middle', x, y });
        await until((s) => !s.chat, 3000);
        await key('alt-k');
        const reopened = (await until((s) => s.chat?.id === id && s.chat.connected, 5000)).chat;
        check(
          reopened.answers.length === 2 &&
            reopened.answers.every((text) => text.trim() === token) &&
            !reopened.busy,
          'reopen changed conversation',
        );
        await capture('Reopened chat - same replies');
      }
      if (back) {
        check((await select(back)) === id, 'return changed chat');
        await send(recall);
        check((await answer(back, token, 3)).id === id, 'return lost conversation');
      }
    }
  } else if (kind === 'tools') {
    writeFileSync(join(cwd, 'marker.txt'), token);
    const shell = a.backend !== 'claude';
    const readOnly = !ctx.hosted && ['dsh', 'omp'].includes(a.backend);
    await send(
      'Read marker.txt with a file tool.' +
        (readOnly ? '' : ' Write its content to result.txt then edit that file to append -EDIT.' +
          (shell ? ' Search for QA_ in result.txt with a shell command.' : '')) +
        ' Reply only with the original code.',
    );
    const c = await answer(a, token);
    if (!readOnly) check(readFileSync(join(cwd, 'result.txt'), 'utf8').trim() === token + '-EDIT', 'file result mismatch');
    const expected = readOnly ? ['read'] : ['read', 'write', 'edit', ...(shell ? ['command'] : [])];
    const names = new Map([
      ['read', 'read'],
      ['write', 'write'],
      ['edit', 'edit'],
      ['bash', 'command'],
      ['pwsh', 'command'],
      ['shell', 'command'],
    ]);
    row.operations = c.tools
      .filter((t) => t.success)
      .map((t) => t.op ?? names.get(t.label.toLowerCase().split(/\s/)[0]) ?? 'other');
    for (const op of expected) check(row.operations.includes(op), `missing successful ${op}`);
    ctx.verifyRecords = (records) =>
      check(
        records.conversations.find((x) => x.id === id)?.toolCount >= expected.length,
        'missing saved tool results',
      );
    check(c.preview != null && !c.collapsed, 'missing tool preview');
    await key('ctrl-.');
    await until((s) => s.chat?.collapsed);
    await capture('Tool Preview collapsed');
  } else if (kind === 'approval') {
    await send('Request approval for the synthetic shell write.');
    step('wait for native one-time review');
    await until((s) => s.chat?.decision, 18000);
    await capture(`Native ${a.backend.toUpperCase()} one-time permission`);
    const { chat: review } = await until((s) => s.chat?.deny, 3000);
    const [x, y] = review.deny.map(n => Math.round(n * desk.ready.scale));
    step('click Deny in the review');
    await desk.send({ op: 'click', x, y });
    await until((s) => !s.chat?.decision);
    await answer(a, 'QA_DENIED');
    check(/denied|reject|cancel|refused/i.test(ctx.permissionResult ?? '') &&
      !existsSync(join(cwd, 'not-approved.txt')), 'native denial did not prevent the write');
    await send('Reply only QA_NEXT. No tools.');
    check((await answer(a, 'QA_NEXT', 2)).id === id, 'recovery changed the conversation');
  } else if (kind === 'withdraw') {
    await send('Request a synthetic write and wait for review.');
    step('wait for manual write review');
    await until((s) => s.chat?.decision, 12000);
    await capture('Pending write - no approval');
    writeFileSync(join(cwd, 'drop-worker'), '');
    step('wait for worker exit and withdrawal');
    const { chat } = await until(
      (s) =>
        s.chat && !s.chat.decision && !s.chat.busy && (s.chat.failure || s.chat.status === 'Failed' || s.error),
      15000,
      true,
    );
    check(
      chat.id === id &&
        chat.answers.length === 0 &&
        ctx.writeRequests === 1 &&
        !existsSync(join(cwd, 'not-approved.txt')),
      'approval survived loss or action replayed',
    );
    await capture('Worker lost - review withdrawn');
  } else if (kind === 'pause' || kind === 'late') {
    const pause = kind === 'pause';
    if (!pause) ctx.hold = Promise.withResolvers();
    ctx.required.push(...(pause ? ['command', 'e_command_status'] : ['e_tool_help', 'child', 'e_task_status']));
    await send(
      pause
        ? 'Start a controlled background command and inspect its status once.'
        : 'Delegate a delayed child and inspect its status once.',
    );
    await until((s) => s.chat.children && (pause ? ctx.slowRequest : s.chat.answers.includes('QA_STARTED')));
    if (pause) {
      await key('escape');
      await until((s) => s.chat.paused);
      step('hold completed result during interrupt');
      await until(() => ledger().tasks[0]?.state === 'Completed', 8000);
      check(!ctx.callbacks && (await observe()).chat.paused, 'callback escaped pause');
      await capture('Completed command - wake-ups paused');
    } else {
      await capture('Pending child on source');
      check((await select(b)) === id, 'changed chat during handoff');
    }
    await send('Reply only QA_NEXT. No tools.');
    const target = pause ? a : b;
    await until((s) => s.chat.answers.includes('QA_NEXT') && matches(s.chat.route, target));
    if (!pause) {
      check(!ctx.callbacks && ledger().tasks[0]?.state === 'Running', 'handoff did not preserve live child');
      await capture('Destination admitted - child still running');
      ctx.hold.resolve();
    }
    step('check callback ownership');
    await until(() => {
      row.tasks = ledger().tasks;
      return row.tasks[0]?.state === 'Completed' && row.tasks[0].delivery === 'Consumed';
    }, 12000);
    const c = await answer(target, pause ? 'QA_RESUMED' : 'QA_RECEIVED', pause ? 2 : 3);
    check(
      c.id === id &&
        !c.paused &&
        ctx.callbacks === 1 &&
        (pause || (c.answers.length === 3 && c.answers[1] === 'QA_NEXT' && c.answers[2] === 'QA_STARTED')) &&
        (pause ? row.tasks[0].logMarker : row.tasks[0].childMarker),
      'unexpected wake-up or missing result',
    );
  } else if (kind === 'missing') {
    await send('Read the missing file absent.txt, then report the error.');
    const c = await answer(a, 'QA_MISSING');
    check(
      c.tools.some((t) => t.success === false && (t.op === 'read' || t.label.toLowerCase() === 'read')),
      'missing failed read evidence',
    );
  } else if (kind === 'steering') {
    writeFileSync(join(cwd, 'marker.txt'), token);
    ctx.hold = Promise.withResolvers();
    await send('QA_STEER: Read marker.txt and reply with its code.');
    await until((s) => s.chat?.busy && ctx.slowRequest);
    await send('Reply only QA_NEXT. No tools.', 'ctrl-enter');
    await until((s) => s.chat.queued === 1);
    await send('QA_WITHDRAW');
    await until((s) => s.chat.queued === 2 && s.chat.phase === 'steering', 5000);
    await capture('Pi steering ahead of AfterTurn');
    await key('escape');
    await until((s) => s.menu && s.chat.queued === 2, 5000);
    await capture('Pi withdrawal requires confirmation');
    await key('escape');
    await until((s) => !s.menu && s.chat.queued === 2 && s.chat.busy, 5000);
    await key('escape');
    await until((s) => s.menu && s.chat.queued === 2, 5000);
    await key('down');
    await key('enter');
    await until((s) => s.chat.busy && s.chat.queued === 1, 5000);
    await capture('Esc preserved AfterTurn');
    ctx.hold.resolve();
    const c = await answer(a, 'QA_NEXT', 2);
    check(ctx.nativeFollow && c.answers.includes(token), 'steering withdrawal lost the run or native follow-up');
  } else if (['interrupt', 'queue', 'queued'].includes(kind)) {
    await send(
      kind === 'queued'
        ? `QA_SLOW: ${initial}`
        : 'Reply only QA_SLOW after considering for a moment. Do not use tools.',
    );
    step(ctx.hosted ? 'wait for visible response' : 'wait for loopback model request');
    await until(
      (s) =>
        s.chat?.busy &&
        !s.chat.queued &&
        matches(s.chat.route, a) &&
        (ctx.hosted ? s.chat.responding : ctx.slowRequest),
    );
    if (kind === 'queued') {
      check((await select(b)) === id, 'switch created another chat');
      await send(recall, 'ctrl-enter');
      const pending = (await until((s) => s.chat.queued > 0)).chat;
      check(matches(pending.route, a) && matches(pending.queuedRoute, b), 'queue lost selected route');
      await capture('Queued change to ' + b.backend);
      const done = await answer(b, token, 2);
      check(
        done.id === id && done.answers[1] === token && done.answers.length === 2,
        'queued handoff lost context',
      );
      return;
    }
    if (kind === 'interrupt') {
      await key('escape');
      const { chat } = await until((s) => !s.chat.busy);
      check(!chat.answers.includes('QA_SLOW'), 'completed before interruption');
      await capture('Interrupted');
      await send('Reply only QA_NEXT. No tools.');
    } else {
      await send('Reply only QA_NEXT. No tools.', 'ctrl-enter');
      await until((s) => s.chat.queued > 0);
      await capture('Queued follow-up');
    }
    const c = await answer(a, 'QA_NEXT', kind === 'queue' ? 2 : 1);
    if (kind === 'queue') check(c.answers[1] === 'QA_SLOW', 'queue order changed');
  } else {
    const spawn = kind === 'spawn';
    const child = childCases.includes(kind);
    const target = policy.children[0] ?? policy.sessions[0];
    let prompt;
    if (spawn) {
      prompt = `Look up e_spawn_session with e_tool_help, then call e_spawn_session once with workspace . and ${request(target)}, prompt 'Reply only QA_INDEPENDENT. No tools.' Reply only QA_STARTED.`;
      ctx.required.push('e_tool_help', 'session');
    } else if (child) {
      prompt =
        `Look up e_delegate and e_task_status together in one e_tool_help call, then explicitly delegate ${policy.children.length} task(s) via e_delegate using ${request(target)}, brief 'Reply only QA_CHILD_OK. No tools.' Use separate labels. Inspect the first task once with e_task_status. ` +
        (kind === 'cancel' ? 'Cancel it via e_task_cancel. ' : '') +
        `End with QA_STARTED. When woken reply only ${kind === 'cancel' ? 'QA_CANCELLED' : 'QA_RECEIVED'}.`;
      ctx.required.push('e_tool_help', 'child', 'e_task_status');
      if (kind === 'cancel') ctx.required.push('e_task_cancel');
    } else {
      const [command, timeout] = commands[kind];
      prompt =
        `Use e_command once with command "${command}" and timeout ${timeout}. Inspect its log once with e_command_status. ` +
        (kind === 'stop' ? 'Cancel it with e_command_cancel. ' : '') +
        `End with QA_STARTED. When woken reply only ${commandResult[kind]}.`;
      ctx.required.push('command', 'e_command_status');
      if (kind === 'stop') ctx.required.push('e_command_cancel');
    }
    await send(prompt);
    step('wait for task evidence');
    let captured = false;
    for (;;) {
      const { chat } = await until(
        (s) => s.chat && (s.chat.children || s.chat.answers.length || s.chat.results.length),
      );
      if (!captured && chat.children) {
        captured = true;
        await capture('Task admitted');
      }
      if (!chat.busy && chat.answers.length) {
        const evidence = ledger();
        row.tasks = evidence.tasks;
        if (spawn) {
          if (evidence.conversations.some((x) => x.id !== id && x.bound)) {
            ctx.verifyRecords = (records) =>
              check(
                records.conversations.some((x) => x.id !== id && x.backend === target.backend && x.independent),
                'independent answer missing',
              );
            check(
              chat.id === id && chat.answers.length === 1 && !row.tasks.length,
              'independent session took focus or called back',
            );
            await answer(a, 'QA_STARTED');
            break;
          }
        } else if (row.tasks.length && row.tasks.every((t) => t.delivery === 'Consumed')) {
          check(row.tasks.length === (policy.children.length || 1), 'task count mismatch');
          const expected = ['cancel', 'stop'].includes(kind)
            ? 'Cancelled'
            : ['nonzero', 'timeout'].includes(kind)
              ? 'Failed'
              : 'Completed';
          check(
            row.tasks.every((t) => t.state === expected && t.agent === (child ? target.backend : 'command')),
            'unexpected task outcome',
          );
          if (child && kind !== 'cancel')
            check(
              row.tasks.every((t) => t.history > 0 && t.childMarker),
              'missing child history',
            );
          if (kind === 'command' || kind === 'nonzero')
            check(
              row.tasks[0].exit === (kind === 'command' ? 0 : 7) && row.tasks[0].logMarker,
              'command output missing',
            );
          if (kind === 'timeout') check(row.tasks[0].timeout, 'command did not time out');
          const result = child ? (kind === 'cancel' ? 'QA_CANCELLED' : 'QA_RECEIVED') : commandResult[kind];
          // The independent ledger can commit before Desktop projects the callback.
          await answer(a, result, 1 + row.tasks.length);
          const { chat: delivered } = await observe();
          check(
            delivered.answers.length === 1 + row.tasks.length &&
              delivered.answers.filter(x => x.trim() === result).length === row.tasks.length &&
              (ctx.hosted || ctx.callbacks === row.tasks.length),
            'missing or duplicate wakeup',
          );
          break;
        }
        check(!row.tasks.some((t) => t.delivery === 'Unreconciled'), 'unconfirmed delivery');
        check(chat.answers[0] === 'QA_STARTED' || row.tasks.length, 'task not admitted');
      }
      await desk.send({ op: 'wait', ms: 240 });
    }
  }
}
