import { createProxy, deleteProxy, sendLogin, setProviderApiKey } from './login.js'
import { shapeCommandResultFrame } from './command.js'
import { parseSkillCommand } from './skill.js'
import { HISTORY_CAP, PROTOCOL_VERSION } from './protocol.js'
import { normalizeCommandImages, normalizePromptContent } from './session-prompt.js'
import { createPendingPrompts } from './pending-prompts.js'

/** Per-socket client-message router. It owns mutable attachment/login state;
 * the bridge composition root only wires lifecycle effects and host adapters. */
export function createClientDispatcher({
  ws,
  token,
  ctx,
  host,
  send,
  conns,
  attach,
  detach,
  sessionService,
  injectSkill,
  historyEvents,
  listSessions,
  apiProxy,
  questionSessions,
  sendModel,
  modelSelections,
  sessionModel,
  sessionPrompt,
  pendingPrompts,
  compactionModels,
  reloadResources,
  createUserMessage,
  submitSharedInput,
  BlockAssembler,
}) {
  let conn = null
  let helloStarted = false
  let clientProtocol = 0
  let modelUpdates = null
  const promptQueue = pendingPrompts ?? createPendingPrompts({ send, isCurrent: (current) => conns.isCurrent(current, conn) })

  const samples = new Set()
  async function generate(current, { id, instruction, text, maxTokens }) {
    if (!current || !Number.isSafeInteger(id) || id < 1 || samples.has(id)) return
    const result = { type: 'generated-text', id }
    const publish = () => { if (conns.isCurrent(current, conn)) send(ws, result) }
    if (samples.size >= 3 || typeof instruction !== 'string' || instruction.length > 1024 ||
        typeof text !== 'string' || text.length > 8192 || !Number.isInteger(maxTokens) || maxTokens < 1 || maxTokens > 2048) return publish()
    samples.add(id)
    try {
      const { agent, abort } = current
      const { provider, model } = modelSelections.get(agent.id)?.current ?? agent.options
      if (!provider || !model) return
      const signal = AbortSignal.any([abort.signal, AbortSignal.timeout(10000)])
      const messages = [createUserMessage({ content: [{ type: 'text', text }], source: { kind: 'plugin', plugin: 'dsh-tui-bridge' } })]
      const assembler = new BlockAssembler()
      for await (const chunk of host.llm().stream({ provider, model, system: instruction, messages, maxTokens, signal })) {
        signal.throwIfAborted()
        assembler.push(chunk)
      }
      const blocks = assembler.blocks()
      if (signal.aborted || assembler.finish?.kind !== 'stop' || blocks.some(b => b.type === 'tool-call')) return
      const output = blocks.filter(b => b.type === 'text').map(b => b.text).join('').trim()
      if (output && Buffer.byteLength(output) <= 16384) result.text = output
    } catch {
      // Do not expose a provider error or echo private input into session traffic.
    } finally {
      samples.delete(id)
      publish()
    }
  }

  async function hello(msg) {
    if (msg.token !== token) {
      send(ws, { type: 'error', code: 'bad-token', message: 'token rejected' })
      ws.close(4003)
      return
    }
    if (typeof msg.protocolVersion === 'number' && msg.protocolVersion > PROTOCOL_VERSION) {
      send(ws, { type: 'error', code: 'protocol-newer', message: `client protocol ${msg.protocolVersion} is newer than bridge protocol ${PROTOCOL_VERSION}` })
      ws.close(4002)
      return
    }
    if (helloStarted) return
    helloStarted = true
    clientProtocol = msg.protocolVersion
    const clientCwd = typeof msg.cwd === 'string' && msg.cwd.trim() !== '' ? msg.cwd.trim() : undefined
    try {
      let agent
      if (typeof msg.resumeSessionId === 'string' && msg.resumeSessionId !== '') {
        agent = host.agents()?.get(msg.resumeSessionId)
          ?? await sessionService.resumePersistedSession(msg.resumeSessionId)
      }
      conn = agent !== undefined
        ? attach(ws, agent, clientCwd)
        : await sessionService.createNewSession(ws, null, msg.mode, { clientCwd, fallbackStandard: true })
    } catch (error) {
      send(ws, { type: 'error', code: 'hello-failed', message: String(error?.message ?? error) })
      ws.close(4001)
    }
  }

  async function sharedInput(msg) {
    const current = conn
    if (clientProtocol !== PROTOCOL_VERSION || !current || !submitSharedInput) return
    if (modelUpdates) await modelUpdates
    if (!conns.isCurrent(current, conn)) return
    try {
      submitSharedInput(current, msg)
    } catch (error) {
      // An exception need not mean the inbox mutation failed to commit.
      send(ws, { type: 'error', code: 'shared-input-unconfirmed', message: String(error?.message ?? error) })
    }
  }

  function clientPromptContent(msg) {
    return msg.content === undefined && typeof msg.text === 'string'
      ? [{ type: 'text', text: msg.text }]
      : msg.content
  }

  async function newInput(msg) {
    if (!conn || typeof msg.mode !== 'string') return
    const mode = msg.mode.trim()
    let content
    try {
      content = normalizePromptContent(clientPromptContent(msg))
    } catch (error) {
      send(ws, { type: 'error', code: 'new-failed', message: String(error?.message ?? error) })
      return
    }
    if (mode === '' || mode.split(/\s+/).length !== 1) {
      send(ws, { type: 'error', code: 'new-failed', message: 'invalid new conversation input' })
      return
    }
    const current = conn
    if (modelUpdates) await modelUpdates
    if (!conns.isCurrent(current, conn)) return
    let next
    try {
      next = await sessionService.createNewSession(ws, current, mode)
    } catch (error) {
      if (conns.isCurrent(current, conn)) {
        send(ws, { type: 'error', code: 'new-failed', message: String(error?.message ?? error) })
      }
      return
    }
    if (next === undefined || !(conn === current || !conns.has(current))) return
    conn = next
    const skill = content.length === 1 && content[0].type === 'text'
      ? parseSkillCommand(content[0].text)
      : undefined
    try {
      if (content.some((part) => part.type === 'image')) {
        await sessionPrompt.prompt(next.agent.id, content)
      } else if (skill !== undefined) {
        await injectSkill(ws, next, skill.name, skill.prompt)
      } else {
        next.agent.followup(createUserMessage({
          content,
          source: { kind: 'user' },
        }))
      }
    } catch (error) {
      if (conns.isCurrent(next, conn)) {
        send(ws, { type: 'error', code: 'new-input-failed', message: String(error?.message ?? error) })
      }
    }
  }

  async function input(msg) {
    if (!conn) return
    const current = conn
    const mode = msg.mode ?? 'queue'
    if (mode === 'steer') {
      const precedingModels = modelUpdates
      await promptQueue.submit(current, async () => {
        if (precedingModels) await precedingModels
        if (!conns.isCurrent(current, conn)) return
        const content = normalizePromptContent(clientPromptContent(msg))
        if (content.some((part) => part.type === 'image')) {
          await sessionPrompt.prompt(current.agent.id, content, mode)
        } else {
          current.agent.steer(createUserMessage({ content, source: { kind: 'user' } }))
        }
      })
      return
    }
    if (modelUpdates) await modelUpdates
    if (!conns.isCurrent(current, conn)) return
    let content
    try {
      if (mode !== 'queue' && mode !== 'steer') throw new Error('invalid input mode')
      content = normalizePromptContent(clientPromptContent(msg))
      if (content.some((part) => part.type === 'image')) {
        await sessionPrompt.prompt(current.agent.id, content, mode)
      } else {
        const message = createUserMessage({ content, source: { kind: 'user' } })
        if (mode === 'steer') current.agent.steer(message)
        else current.agent.followup(message)
      }
    } catch (error) {
      if (conns.isCurrent(current, conn)) {
        const code = Array.isArray(msg.content) && msg.content.some((part) => part?.type === 'image')
          ? 'image-input-failed'
          : 'input-failed'
        send(ws, { type: 'error', code, message: String(error?.message ?? error) })
      }
    }
  }

  /**
   * Serialize one bridge-owned command behind pending model updates. Every such
   * command shares the abort registration, the staleness rule, and the error
   * frame mapping; only the command body differs.
   */
  function queueCommand(ws, current, { code, timeoutMs }, run) {
    const isCurrent = () => conns.isCurrent(current, conn)
    const controller = new AbortController()
    current.commandAborts ??= new Set()
    current.commandAborts.add(controller)
    const signals = [current.abort.signal, controller.signal]
    if (timeoutMs !== undefined) signals.push(AbortSignal.timeout(timeoutMs))
    const signal = AbortSignal.any(signals)
    const update = Promise.resolve(modelUpdates).then(async () => {
      if (!isCurrent()) return
      await run(signal, isCurrent)
    }).catch(error => {
      if (isCurrent()) send(ws, { type: 'error', code, message: String(error?.message ?? error) })
    }).finally(() => current.commandAborts.delete(controller))
    modelUpdates = update
    void update.finally(() => { if (modelUpdates === update) modelUpdates = null })
  }

  function command(msg) {
    if (!conn || typeof msg.line !== 'string') return
    let images
    try {
      images = normalizeCommandImages(msg.images)
    } catch (error) {
      send(ws, { type: 'error', code: 'command-failed', message: String(error?.message ?? error) })
      return
    }
    const trimmed = msg.line.trim()
    if (trimmed === '/reload') {
      const current = conn
      queueCommand(ws, current, { code: 'reload-failed', timeoutMs: 15_000 }, async (signal, isCurrent) => {
        if (images.length) throw new Error('/reload does not accept images')
        if (!reloadResources) throw new Error('DSH resource reload unavailable')
        const frames = await reloadResources(current, signal)
        if (!isCurrent()) return
        signal.throwIfAborted()
        for (const frame of frames) send(ws, frame)
        if (await sendModel(ws, current.agent, () => isCurrent() && !signal.aborted) === false) {
          throw new Error('DSH model catalog refresh failed')
        }
        signal.throwIfAborted()
        if (isCurrent()) send(ws, { type: 'command-result', commandId: 'reload', kind: 'success', text: 'DSH skills and catalogs reloaded' })
      })
      return
    }
    if (/^\/compact\s+(set-model|unset-model)(?:\s|$)/.test(trimmed)) {
      const current = conn
      queueCommand(ws, current, { code: 'compaction-model-failed' }, async (_signal, isCurrent) => {
        if (images.length) throw new Error('/compact model configuration does not accept images')
        if (!compactionModels) throw new Error('Compaction model routing unavailable')
        const text = await compactionModels.configure(current.agent, trimmed.replace(/^\/compact\s+/, ''), isCurrent)
        if (isCurrent()) send(ws, { type: 'command-result', commandId: 'compaction-model', kind: 'success', text })
      })
      return
    }
    if (trimmed === '/new' || trimmed.startsWith('/new ')) {
      if (images.length > 0) {
        send(ws, { type: 'error', code: 'command-failed', message: '/new does not accept images' })
        return
      }
      const tokens = trimmed.slice(4).trim().split(/\s+/).filter(Boolean)
      if (tokens.length > 1) {
        send(ws, { type: 'error', code: 'new-failed', message: '用法: /new 或 /new <模式>' })
        return
      }
      const current = conn
      sessionService.createNewSession(ws, current, tokens[0])
        .then((next) => {
          if (next !== undefined && (conn === current || !conns.has(current))) conn = next
        })
        .catch((error) => send(ws, { type: 'error', code: 'new-failed', message: String(error?.message ?? error) }))
      return
    }
    const skill = parseSkillCommand(msg.line)
    if (skill !== undefined) {
      if (images.length > 0) {
        send(ws, { type: 'error', code: 'command-failed', message: '/skill does not accept images' })
        return
      }
      const current = conn
      if (modelUpdates) {
        void modelUpdates.then(() => {
          if (conns.isCurrent(current, conn)) return injectSkill(ws, current, skill.name, skill.prompt)
        })
      } else {
        void injectSkill(ws, current, skill.name, skill.prompt)
      }
      return
    }
    const commands = host.commands()
    if (!commands) {
      send(ws, { type: 'error', code: 'no-commands', message: 'commands service unavailable' })
      return
    }
    // DSH execution is async and the same socket closure can be re-attached
    // meanwhile. Never deliver one session's direct command result to the
    // next session occupying that socket. Each execution gets its own abort
    // controller so Esc can cancel commands without detaching the session.
    const current = conn
    const publishStatus = () => {
      if (typeof current.agent.status !== 'string') return
      const queued = current.agent.inbox?.hasPending === true
      send(ws, { type: 'status', status: queued ? 'running' : current.agent.status })
    }
    const commandAbort = new AbortController()
    current.commandAborts ??= new Set()
    current.commandAborts.add(commandAbort)
    const abortOnDetach = () => commandAbort.abort()
    current.abort.signal.addEventListener?.('abort', abortOnDetach, { once: true })
    Promise.resolve(modelUpdates)
      // DSH admits encoded command images through the command service while
      // preserving the direct-command abort signal in its final position.
      .then(() => conns.isCurrent(current, conn) && !commandAbort.signal.aborted
        ? commands.execute(current.agent, msg.line, images, commandAbort.signal) : undefined)
      .then((execution) => {
        if (!conns.isCurrent(current, conn)) return
        publishStatus()
        if (commandAbort.signal.aborted) {
          send(ws, { type: 'error', code: 'command-cancelled', message: 'command cancelled' })
          return
        }
        if (execution === undefined) {
          send(ws, { type: 'error', code: 'command-unknown', message: `unknown command: ${trimmed}` })
          return
        }
        const frame = shapeCommandResultFrame(execution)
        if (frame === undefined) {
          send(ws, { type: 'error', code: 'command-invalid-result', message: `command returned an invalid result: ${trimmed}` })
          return
        }
        send(ws, frame)
      })
      .catch((error) => {
        if (!conns.isCurrent(current, conn)) return
        publishStatus()
        if (commandAbort.signal.aborted) {
          send(ws, { type: 'error', code: 'command-cancelled', message: 'command cancelled' })
        } else {
          send(ws, { type: 'error', code: 'command-failed', message: String(error?.message ?? error) })
        }
      })
      .finally(() => {
        current.commandAborts.delete(commandAbort)
        current.abort.signal.removeEventListener?.('abort', abortOnDetach)
      })
  }

  async function attachSession(msg) {
    const current = conn
    if (!current || typeof msg.sessionId !== 'string') return
    try {
      const nextAgent = host.agents()?.get(msg.sessionId)
        ?? await sessionService.resumePersistedSession(msg.sessionId)
      if (!nextAgent) {
        send(ws, { type: 'error', code: 'no-live-session', message: `no live agent ${msg.sessionId}` })
        return
      }
      if (!conns.isCurrent(current, conn)) return
      const clientCwd = current.clientCwd
      detach(current, { keepSocket: true })
      conn = attach(ws, nextAgent, clientCwd)
    } catch (error) {
      send(ws, { type: 'error', code: 'attach-failed', message: String(error?.message ?? error) })
    }
  }

  function answerQuestions(msg, cancelled) {
    const currentApiProxy = typeof apiProxy === 'function' ? apiProxy() : apiProxy
    if (!conn || !currentApiProxy || typeof msg.rpcId !== 'string') return
    const sessionId = questionSessions.get(msg.rpcId)
    if (sessionId === undefined) {
      if (!cancelled) send(ws, { type: 'error', code: 'answer-failed', message: 'question no longer pending' })
      return
    }
    const result = cancelled
      ? { ok: false, error: { code: 'cancelled', message: 'the user cancelled ask_user_question', details: {} } }
      : { ok: true, value: { sessionId, answer: { answers: msg.answers } } }
    currentApiProxy.respond({ type: 'client-response', rpcId: msg.rpcId, result }, conn.abort.signal).then(
      (receipt) => {
        if (!cancelled && !receipt.accepted) {
          send(ws, { type: 'error', code: 'answer-failed', message: receipt.reason ?? 'rejected' })
        }
      },
      () => {},
    )
  }

  async function setApiKey(msg) {
    try {
      await setProviderApiKey(ctx, msg.provider, msg.value)
      await sendLogin(ctx, send, ws)
    } catch (error) {
      await sendLogin(ctx, send, ws, String(error?.message ?? error))
    }
  }

  async function saveProxy(msg) {
    try {
      createProxy({
        baseUrl: msg.baseUrl,
        apiKey: typeof msg.apiKey === 'string' ? msg.apiKey : '',
        protocol: typeof msg.protocol === 'string' ? msg.protocol : '',
        model: typeof msg.model === 'string' ? msg.model : '',
      })
      await sendLogin(ctx, send, ws)
    } catch (error) {
      await sendLogin(ctx, send, ws, String(error?.message ?? error))
    }
  }

  async function removeProxy(msg) {
    try {
      deleteProxy(msg.id)
      await sendLogin(ctx, send, ws)
    } catch (error) {
      await sendLogin(ctx, send, ws, String(error?.message ?? error))
    }
  }

  async function setModel(msg, current) {
    if (!current || !conns.isCurrent(current, conn) || typeof msg.provider !== 'string' || typeof msg.model !== 'string') return
    const reasoningEffort = typeof msg.reasoningEffort === 'string' && msg.reasoningEffort !== ''
      ? msg.reasoningEffort
      : undefined
    try {
      const { selected } = await sessionModel.selectModel({
        sessionId: current.agent.id,
        provider: msg.provider,
        model: msg.model,
        ...(reasoningEffort === undefined ? {} : { reasoningEffort }),
      })
      // Only mutate on success so a rejected effort/model never leaves a stale
      // selection that the next prompt assembly would use.
      if (!conns.isCurrent(current, conn)) return
      const selection = modelSelections.get(current.agent.id)
      if (selection && selected) selection.current = { ...selected }
      try {
        current.agent.options = { ...(current.agent.options ?? {}), provider: selected.provider, model: selected.model }
      } catch {}
      await sendModel(ws, current.agent, () => conns.isCurrent(current, conn))
    } catch (error) {
      if (!conns.isCurrent(current, conn)) return
      send(ws, { type: 'error', code: 'model-failed', message: String(error?.message ?? error) })
    }
  }

  function handle(data) {
    let msg
    try { msg = JSON.parse(data.toString()) } catch { return false }
    switch (msg?.type) {
      case 'hello': void hello(msg); break
      case 'input': void input(msg); break
      case 'shared-input': void sharedInput(msg); break
      case 'clear-asap': if (conn) void promptQueue.clear(conn); break
      case 'new-input': void newInput(msg); break
      case 'command': command(msg); break
      case 'attach': void attachSession(msg); break
      case 'history':
        if (conn && typeof msg.beforeSeq === 'number' && typeof msg.limit === 'number') {
          const limit = Math.min(Math.max(1, msg.limit | 0), HISTORY_CAP)
          const { events, hasMore } = historyEvents(conn, msg.beforeSeq, limit)
          send(ws, { type: 'history', events, hasMore })
        }
        break
      case 'list-sessions': {
        const current = conn
        if (!current) break
        const sendSessions = (sessions, titlesPending = false) => {
          if (conns.isCurrent(current, conn)) send(ws, {
            type: 'sessions', sessions, ...(titlesPending ? { titlesPending: true } : {}),
          })
        }
        listSessions((sessions) => sendSessions(sessions, true)).then(
          sendSessions,
          (error) => {
            if (conns.isCurrent(current, conn)) {
              send(ws, { type: 'error', code: 'sessions-failed', message: String(error?.message ?? error) })
            }
          },
        )
        break
      }
      case 'approval-answer': {
        const done = conn?.pending.get(msg.id)
        if (done) done(msg.allow ? 'allowed-once' : 'rejected')
        break
      }
      case 'answer-questions':
        if (Array.isArray(msg.answers)) answerQuestions(msg, false)
        break
      case 'cancel-questions': answerQuestions(msg, true); break
      case 'login-get': if (conn) sendLogin(ctx, send, ws).catch(() => {}); break
      case 'login-set-api-key':
        if (conn && typeof msg.provider === 'string' && typeof msg.value === 'string') void setApiKey(msg)
        break
      case 'login-proxy-create': if (conn && typeof msg.baseUrl === 'string') void saveProxy(msg); break
      case 'login-proxy-delete': if (conn && typeof msg.id === 'string') void removeProxy(msg); break
      case 'generate-text': void generate(conn, msg); break
      case 'model-get':
        if (conn) {
          const current = conn
          queueCommand(ws, current, { code: 'model-failed' }, async (_signal, isCurrent) => {
            await sendModel(ws, current.agent, isCurrent)
          })
        }
        break
      case 'model-set': {
        const current = conn
        const update = (modelUpdates ?? Promise.resolve()).then(() => setModel(msg, current))
        modelUpdates = update
        void update.finally(() => {
          if (modelUpdates === update) modelUpdates = null
        })
        break
      }
      case 'interrupt':
        if (conn) {
          for (const commandAbort of conn.commandAborts ?? []) commandAbort.abort()
          conn.agent.cancel({ kind: 'user' })
        }
        break
      case 'ping': {
        const current = conn
        if (!current) { send(ws, { type: 'pong' }); break }
        const update = Promise.resolve(modelUpdates).then(async () => {
          const isCurrent = () => conns.isCurrent(current, conn)
          if (!isCurrent()) return
          try {
            if (await sendModel(ws, current.agent, isCurrent) === false) throw new Error('Model state refresh failed')
          } catch (error) {
            if (isCurrent()) send(ws, { type: 'error', code: 'model-failed', message: String(error?.message ?? error) })
          }
          if (isCurrent()) {
            if (typeof current.agent.status === 'string') {
              send(ws, { type: 'status', status: current.agent.inbox?.hasPending ? 'running' : current.agent.status })
            }
            send(ws, { type: 'pong' })
          }
        })
        modelUpdates = update
        void update.finally(() => { if (modelUpdates === update) modelUpdates = null })
        break
      }
      default: return false
    }
    return true
  }

  function close() {
    if (conn) detach(conn)
    conn = null
  }

  return Object.freeze({ handle, close, connection: () => conn })
}
