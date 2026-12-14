/**
 * dsh-tui-bridge — WebSocket bridge for the dsh-tui terminal client.
 *
 * Host-composition plugin: registers one WebSocket upgrade route on the DSH
 * webServer and forwards session events / agent status to connected TUI
 * clients, while accepting user input, slash commands, and interrupts.
 *
 * Protocol: JSON, one message per frame; both directions carry `type`.
 * The complete roster and payload shapes live only in
 * `bridge/protocol-contract.json` and generated `doco/specs/wire-protocol.md`; dispatcher
 * and frame conformance tests consume generated samples from that contract.
 *
 * Module layout (index.js keeps only the socket/session lifecycle):
 *   trim.js    — payload trimming (pure)
 *   compose.js — harness-home paths and session metadata
 *   model-selection.js — public DSH model-selection compatibility adapter
 *   session-list.js — progressive resume catalog/title projection
 *   command.js — DSH command directory/result wire projection
 *   login.js   — the /login fields and their file/credentials seams
 */
import { randomBytes } from 'node:crypto'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { WebSocket, WebSocketServer } from 'ws'
import { BlockAssembler, createUserMessage } from '@deepseek-ai/dsh-llm'
import { buildToolNames, trimToolResultEvent } from './trim.js'
import {
  dshHome,
  latestTitle,
  sessionPresetOf,
} from './compose.js'
import { shapeModelFrame } from './model.js'
import { createSessionModelAdapter } from './session-model.js'
import { createSessionPromptAdapter } from './session-prompt.js'
import {
  shapeSkillsFrame,
  watchSkillChanges,
} from './skill.js'
import { createSkillInjector } from './skill-injection.js'
import { ConnectionRegistry } from './connection.js'
import { createHostPort } from './host.js'
import { createHistoryStore } from './history.js'
import { installQuestionRelay } from './question.js'
import { createSessionService } from './session.js'
import { createModelSelectionAdapter } from './model-selection.js'
import { createSessionLister, titleFromObservation } from './session-list.js'
import { createClientDispatcher } from './dispatcher.js'
import { createPendingPrompts } from './pending-prompts.js'
import { createSharedInput, sharedInputCapability } from './shared-input.js'
import { createCompactionModels } from './compaction.js'
import { createCompactionStore } from './compaction-store.js'
import { createResourceReload } from './reload.js'
import { shapeCommandsFrame, watchCommandChanges } from './command.js'
import { encodeBoundedFrame, shapeWelcomeFrame } from './frame.js'
import {
  MAX_FRAME_BYTES,
  PROTOCOL_VERSION,
  SNAPSHOT_CAP,
  SNAPSHOT_SURFACE,
} from './protocol.js'

const name = 'tui-bridge'
const inject = ['webServer']

function apply(ctx, config = {}) {
  const host = createHostPort(ctx)
  host.assertCore()
  const routePath = config.path ?? '/dsh-tui'
  const tokenFile = config.tokenFile ?? join(dshHome(), 'dsh-tui.token')

  // ---- connection token (D15) ----
  let token = null
  try {
    if (existsSync(tokenFile)) token = readFileSync(tokenFile, 'utf8').trim()
  } catch {}
  if (!token) {
    token = randomBytes(24).toString('hex')
    try {
      writeFileSync(tokenFile, `${token}\n`, 'utf8')
    } catch (error) {
      console.warn(`[dsh-tui] cannot persist token at ${tokenFile}: ${error.message}`)
    }
  }

  const wss = new WebSocketServer({ noServer: true })
  /** @type {Set<{ws: WebSocket, agent: object, abort: AbortController, off: () => void}>} */
  const conns = new ConnectionRegistry()
  /**
   * agentId → the mutable `{ current, assembled }` pair installModelSelection
   * closed over. `/model` mutates `.current` so the next turn's assembly (and
   * request routing) use the newly selected provider/model.
   */
  const modelSelections = new Map()
  const modelSelection = createModelSelectionAdapter()
  const sessionModel = createSessionModelAdapter(() => host.apiProxy())
  const sessionPrompt = createSessionPromptAdapter(() => host.apiProxy())
  const compactionModels = createCompactionModels({ ctx, host, sessionModel, store: createCompactionStore() })
  const reloadResources = createResourceReload({ host })

  // ---- user questions (ask_user_question) ----
  // The host's web UI owns the single userQuestions provider slot, so the
  // bridge does not register one. Instead it subscribes to the apiproxy mux
  // (the same broadcast the browser consumes) and relays question frames to
  // the TUI attached to that session; answers go back through apiProxy.respond.
  // Both UIs can answer — the host settles the first claimant.
  /** rpcId -> sessionId, for answer routing even if the conn re-attaches. */
  const questionSessions = new Map()

  const send = (ws, message) => {
    if (ws.readyState === WebSocket.OPEN) {
      ws.send(encodeBoundedFrame(message, MAX_FRAME_BYTES))
    }
  }

  const pendingPrompts = createPendingPrompts({ send, isCurrent: (conn) => conns.has(conn) })
  const sharedInput = createSharedInput({ send, createUserMessage })

  /** Project the effective, agent-scoped DSH command registry to one TUI. */
  function sendCommands(conn) {
    if (!conn || !conns.has(conn)) return
    try {
      const descriptors = host.commands()?.list(conn.agent) ?? []
      send(conn.ws, shapeCommandsFrame(descriptors))
    } catch (error) {
      ctx.logger?.warn?.(`[dsh-tui] command discovery failed: ${String(error?.message ?? error)}`)
      // A transient list() failure must not wipe the client's open plugin
      // directory — keep the previous roster and let the next commands/change
      // or attach refresh it.
    }
  }

  /** Project the cwd/scope-sensitive user-invocable skill roster. */
  async function sendSkills(conn) {
    if (!conn || !conns.has(conn)) return
    const current = conn
    const refresh = ++current.skillRefresh
    const skills = host.skills()
    if (!skills) {
      send(current.ws, shapeSkillsFrame([]))
      return
    }
    try {
      const summaries = await skills.list({
        cwd: current.agent.session?.header?.cwd,
        signal: current.abort.signal,
        scope: current.agent,
      })
      if (!conns.has(current) || current.skillRefresh !== refresh) return
      send(current.ws, shapeSkillsFrame(summaries))
    } catch (error) {
      if (!conns.has(current) || current.skillRefresh !== refresh) return
      ctx.logger?.warn?.(`[dsh-tui] skill discovery failed: ${String(error?.message ?? error)}`)
      // Preserve the previous roster after transient provider failures.
    }
  }

  /**
   * Push the model catalog (provider groups with reasoning metadata) plus the
   * current selection to one socket. The catalog comes from the host-scoped
   * `llm.models` (which does not install the Host's lazy per-session selection
   * waterfall); the current selection comes from the bridge's installed
   * model-selection pair — that is what the next prompt assembly actually
   * routes — hydrated on resume and reconciled on every selectModel success.
   * When the catalog API is unavailable, fall back to an empty catalog.
   */
  async function sendModel(ws, agent, isCurrent = () => true) {
    let groups = []
    try {
      const catalog = await sessionModel.catalogModels()
      groups = catalog.groups ?? []
    } catch (error) {
      // A catalog read failure must not silently empty the /model and /effort
      // pickers. Surface the same frame the dispatcher uses for an explicit
      // /model so the client can explain why the picker is empty.
      if (isCurrent()) send(ws, { type: 'error', code: 'model-failed', message: String(error?.message ?? error) })
      return false
    }
    if (!isCurrent()) return false
    const current = modelSelections.get(agent.id)?.current
      ?? (agent.options?.provider !== undefined && agent.options?.model !== undefined
        ? { provider: agent.options.provider, model: agent.options.model }
        : undefined)
    send(ws, { type: 'model', ...shapeModelFrame(groups, current) })
    return true
  }

  // ---- snapshot / lazy history paging ----
  // Event roster and capacities come from protocol-contract.json, shared
  // with the Rust build; this module only owns filtering/caching behavior.
  const trimEvent = (event, toolNames) =>
    trimToolResultEvent(compactionModels.project(event), toolNames, SNAPSHOT_SURFACE)

  const historyStore = createHistoryStore({
    host,
    surfaceTypes: SNAPSHOT_SURFACE,
    trimEvent,
    buildToolNames,
    snapshotCap: SNAPSHOT_CAP,
  })
  const { historyEvents, sendSnapshot } = historyStore

  const injectSkill = createSkillInjector({ host, conns, send, createUserMessage })

  /** Bind one authenticated socket to a live agent session. */
  function attach(ws, agent, clientCwd) {
    const conn = {
      ws,
      agent,
      abort: new AbortController(),
      off: () => {},
      /** approval id -> resolve(outcome) */
      pending: new Map(),
      /** Per-execution controllers for interruptible DSH/plugin commands. */
      commandAborts: new Set(),
      /** persisted log cache (non-live sessions only) */
      log: null,
      /** cached surface list (non-live sessions only) */
      surface: null,
      /** callId -> tool name (payload trimming) */
      toolNames: buildToolNames(agent.session?.events ?? []),
      /** Monotonic guard against out-of-order async skill-list refreshes. */
      skillRefresh: 0,
      /** the TUI's launch directory (hello.cwd), for /new workspace claims */
      clientCwd,
    }
    conns.add(conn)

    // Welcome owns the attached session's authoritative initial page state.
    // In particular, mode cannot be reconstructed from a new session's
    // snapshot because its initial preset lives in the frozen header. The
    // installed model selection is the effective provider/model even before
    // the user opens /model or changes the selection.
    send(ws, {
      ...shapeWelcomeFrame(agent, PROTOCOL_VERSION, MAX_FRAME_BYTES, modelSelections.get(agent.id)?.current),
      inputAdmission: sharedInputCapability(agent),
      inputSettlement: false,
    })
    // The authoritative current selection (including reasoning effort) is
    // resolved per-session by `session.models`; push it right after welcome so
    // the status bar reflects the session's own triple, not the deployment
    // default used for a freshly resumed agent.
    void sendModel(conn.ws, agent, () => conns.has(conn)).catch(() => {})
    sendSnapshot(conn, send)
    // DSH/plugin commands are effective per agent (scoped definitions may
    // shadow globals), so discover them after every attach/session switch.
    sendCommands(conn)
    // User-invocable skills are cwd/scope-sensitive, so refresh them on every
    // attach/session switch just like the effective command directory.
    void sendSkills(conn)
    // Agent-preset roster for the client's `/new <mode>` suggestion popup.
    // Sent on every attach (hello, `/new`, picker) because the roster is
    // re-discovered on demand and edits to presets should reach the popup.
    void (async () => {
      try {
        const agentPresets = host.presets()
        const roster = agentPresets ? await agentPresets.list() : []
        send(ws, {
          type: 'presets',
          presets: roster.map((p) => ({
            id: p.id,
            ...(p.name !== undefined ? { name: p.name } : {}),
            ...(p.description !== undefined ? { description: p.description } : {}),
            ...(p.order !== undefined ? { order: p.order } : {}),
            ...(p.broken !== undefined ? { broken: p.broken } : {}),
          })),
        })
      } catch {
        send(ws, { type: 'presets', presets: [] })
      }
    })()
    // Cold-resumed sessions have their log on disk, not in memory: the
    // welcome title is absent then. Fetch the title snapshot (the same
    // cheap projection read the session picker uses) and push a `title`
    // frame — guarded so a reconnect/session switch in between cannot
    // stamp another session's title on this socket.
    void (async () => {
      try {
        if (latestTitle(agent.session?.events) !== undefined) return
        const query = host.sessionQuery()
        if (query === undefined) return
        const snapshots = await query.readTitleSnapshots([agent.id])
        const title = titleFromObservation(snapshots?.[0], agent.id).title
        if (typeof title !== 'string' || title === '') return
        if (!conns.has(conn) || conn.agent.id !== agent.id) return
        send(ws, { type: 'title', title })
      } catch {}
    })()

    const offEvent = ctx.on('session/event', function (session, event) {
      if (session.id !== agent.id) return
      if (event.type === 'tool/call' && event.data?.callId) {
        conn.toolNames.set(event.data.callId, event.data?.name)
      }
      // Trim huge tool results on the wire too — the TUI never renders them.
      send(ws, { type: 'event', event: trimEvent(event, conn.toolNames) })
    })
    const offStatus = ctx.on('agent/status', function (payload) {
      if (payload.agent.id === agent.id) send(ws, { type: 'status', status: payload.status })
    })
    const offPending = pendingPrompts.watch(ctx, conn)
    const offShared = sharedInput.watch(ctx, conn)
    conn.off = () => { offEvent(); offStatus(); offPending(); offShared() }
    return conn
  }

  /**
   * Unbind a connection. `keepSocket` keeps the underlying WebSocket open —
   * used when the socket is immediately re-attached to another session
   * (`/new`, picker attach). Otherwise the socket is closed so the client
   * knows the connection is gone.
   */
  function detach(conn, options) {
    conns.detach(conn, options)
  }

  const sessionService = createSessionService({
    host,
    ctx,
    modelSelections,
    modelSelection,
    sessionModel,
    attach,
    detach,
    isCurrent: (conn) => conns.has(conn),
  })
  const listSessions = createSessionLister(host)

  wss.on('connection', (ws) => {
    const dispatcher = createClientDispatcher({
      BlockAssembler,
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
      apiProxy: host.apiProxy,
      questionSessions,
      sendModel,
      modelSelections,
      sessionModel,
      sessionPrompt,
      pendingPrompts,
      compactionModels,
      reloadResources,
      createUserMessage,
      submitSharedInput: sharedInput.submit,
    })
    ws.on('message', dispatcher.handle)
    ws.on('close', dispatcher.close)
    ws.on('error', () => {})
  })


  // Approval answerer (design §4.4): a connected TUI answers for its own
  // agent; without one the waterfall delegates to the next answerer.
  let approvalSeq = 0
  ctx.on('approval/request', (req, next) => {
    const conn = conns.findAgent(req.agent.id)
    if (!conn) return next()
    const id = `approval-${++approvalSeq}`
    send(conn.ws, {
      type: 'approval',
      id,
      toolName: req.toolName,
      reason: req.reason ?? '',
      callId: req.callId,
    })
    return new Promise((resolve) => {
      let settled = false
      const done = (outcome) => {
        if (settled) return
        settled = true
        conn.pending.delete(id)
        resolve(outcome)
      }
      conn.pending.set(id, done)
      req.signal?.addEventListener('abort', () => done('cancelled'), { once: true })
    })
  })

  installQuestionRelay(ctx, { conns, send, questionSessions })

  // Registrations can change at runtime (plugin reload or agent-scoped
  // composition). DSH emits one unfiltered notification; recompute each
  // attached agent's effective view instead of trying to patch it locally.
  ctx.effect(
    () => watchCommandChanges(ctx, conns, sendCommands),
    'dsh-tui: command directory updates',
  )
  ctx.effect(
    () => watchSkillChanges(ctx, conns, (conn) => { void sendSkills(conn) }),
    'dsh-tui: skill directory updates',
  )
  // The model/effort catalog invalidates when adapters or settings change
  // (the same owner events the web model selector listens to). Re-push the
  // model frame to every attached connection so the status bar and /effort
  // page reflect the new reasoning metadata without a manual /model.
  const refreshModel = () => {
    for (const conn of [...conns]) void sendModel(conn.ws, conn.agent, () => conns.has(conn)).catch(() => {})
  }
  const offAdapters = ctx.on('llm/adapters-updated', refreshModel)
  const offSettings = ctx.on('settings/document-updated', refreshModel)
  ctx.effect(() => () => { offAdapters(); offSettings() }, 'dsh-tui: model catalog updates')

  ctx.effect(() => {
    const disposeRoute = ctx.webServer.registerUpgrade({
      path: routePath,
      handler: (req, socket, head) => {
        wss.handleUpgrade(req, socket, head, (ws) => wss.emit('connection', ws, req))
      },
    })
    return () => {
      disposeRoute()
      for (const conn of [...conns]) detach(conn)
      wss.close()
    }
  })
}

export {
  apply,
  inject,
  name,
  trimToolResultEvent as _trimToolResultEvent,
  latestTitle as _latestTitle,
  sessionPresetOf as _sessionPresetOf,
}
