import { documents, statusFiles, type BotDocument, type BotFile } from 'desktop:bot-files'
import { initial, localizedRows, session, update, type Action, type Agent, type Item, type Workspace } from '../simulation'
import type { Language, sampleLanguage } from '../i18n'
import type { Appearance } from './avatars/Character'
import type { Mood } from './avatars/motion'
import { colors } from './colors'

export type Route = { agent: Agent; model: string; note: string; enabled: boolean }
export const agentNames = { pi: 'Pi', codex: 'Codex', antigravity: 'Antigravity', dsh: 'DSH' }
export type Attachment = { name: string; url: string; image: boolean }
export type Message = {
  user?: boolean
  text: string
  time?: string
  files?: Attachment[]
  documents?: BotDocument[]
  session?: string
}
export type Bot = {
  name?: string
  appearance: Appearance
  reaction?: { mood: 'done' | 'wait' | 'error'; until: number }
  messages: Message[]
  memory: string[]
  files: Attachment[]
  statusFiles?: BotFile[]
  target?: string
  replyAt?: number
  unread: number
}
export type Job = { owner: string; title: string; branch: string; items: Item[]; finishAt?: number }
export type Demo = {
  desk: Workspace
  bots: Record<string, Bot>
  jobs: Record<string, Job>
  routes: Route[]
}
export type DemoAction = Action
  | { type: 'configure'; routes: Route[] }
  | { type: 'bot'; id: string; patch: Partial<Bot> }
  | { type: 'createBot'; cwd: string }

function botSession(cwd: string, now: number) {
  return session({ id: `bot:${cwd}`, cwd, route: { backend: 'pi', model: { model: 'gpt-5.4', reasoning_effort: 'high' } } }, now)
}

function emptyBot(): Bot {
  return { appearance: { shape: '花火原版', color: colors.玫瑰 }, messages: [], memory: [], files: [], unread: 0 }
}

export function start(language: ReturnType<typeof sampleLanguage>, now: number): Demo {
  const zh = language === 'zh-CN'
  const demo = initial({ language, showDiff: false })
  const sample = (id: string) => demo.rows.find(s => s.id === id)!
  const run = sample('render')
  run.model = 'gpt-5.5'
  run.effort = 'high'
  run.worktree_count = 1
  const e = botSession(run.cwd, now)
  const doco = botSession(sample('docs').cwd, now)
  const statusSamples = [
    ['layout', zh ? '窄窗口布局回归' : 'Narrow window layout', 'codex', 'GPT-5.5', 'Working', zh ? '检查 1024 和 1280 两档窗口的布局。' : 'Checking the layout at 1024 and 1280 pixels.'],
    ['export', zh ? '导出耗时分析' : 'Export benchmarks', 'pi', 'DeepSeek V4', 'Working', zh ? '复测批量导出，对比 100 份与 500 份报告。' : 'Comparing batches of 100 and 500 reports.'],
    ['sign', zh ? 'Windows 安装包签名' : 'Windows code signing', 'pi', 'Opus 4.7', 'Blocked', zh ? '安装包和校验清单已就绪，等待审批。' : 'The installer and checksums are ready for review.'],
    ['linux', zh ? 'Linux 字体回退' : 'Linux font fallback', 'pi', 'Gemini 3.1 Pro', 'Idle', zh ? '三种缩放比例下的字体回退检查正常。' : 'Fallback fonts work at all three scales.'],
  ] as const
  const jobs: Demo['jobs'] = {
    [run.id]: {
      owner: e.id, title: zh ? '流式渲染回归测试' : 'Streaming regression tests', branch: 'ui/streaming', finishAt: now + 90000,
      items: localizedRows([run], language)[0].items,
    },
  }
  const extra = statusSamples.map(([key, title, agent, model, status, text]) => {
    const id = `status-${key}`
    jobs[id] = { owner: e.id, title, branch: 'main', items: [{ User: title }, { Answer: text }],
      finishAt: status === 'Working' ? now + (key === 'layout' ? 45000 : 70000) : undefined }
    const row = session({ id, cwd: e.cwd, status, route: { backend: agent, model: { model, reasoning_effort: 'high' } } }, now)
    return { ...row, settled: true }
  })
  return {
    desk: {
      rows: [e, doco, ...demo.rows, ...extra],
      tabs: [e.id, run.id, 'search'], active: e.id,
    },
    bots: {
      [e.id]: {
        ...emptyBot(), name: zh ? '花火 Bot' : 'Bloom Bot',
        statusFiles: statusFiles[language],
        memory: zh ? ['测试报告先列结论，再列验证明细。', '流式渲染在独立工作树 ui/streaming 上验证。']
          : ['Lead with test results, then list the checks.', 'Test streaming in the ui/streaming worktree.'],
        messages: [
          { user: true, text: zh ? '桌面端测试到哪了？把剩下的回归测试交给 Codex。' : 'How did testing go? Give Codex the remaining checks.' },
          {
            text: zh ? '会话搜索和图片预览已通过。**Codex** 正在 `ui/streaming` 工作树里跑流式渲染回归，结束后我会在这里汇报。' : 'Search and image preview passed. **Codex** is testing streaming in the `ui/streaming` worktree. I’ll report back here.',
            time: '14:33', session: run.id, documents: documents[language],
          },
        ],
      },
      [doco.id]: {
        ...emptyBot(), appearance: { shape: '四叶', color: colors.成功 },
        messages: [
          { user: true, text: zh ? '文档检查的结果怎么样？' : 'Did the documentation checks pass?' },
          { text: zh ? '索引会优先显示当前项目，所有文档链接都有效。' : 'The index lists this project first. All documentation links work.', time: '11:28', session: 'link' },
        ],
      },
    },
    jobs,
    routes: [
      { agent: 'codex', model: 'gpt-5.5', note: zh ? '代码实现、Rust 重构和复杂问题排查' : 'Implementation, Rust refactoring and debugging', enabled: true },
      { agent: 'pi', model: 'claude-sonnet-4-6', note: zh ? '文档撰写、需求整理和代码审查' : 'Documentation, requirements and code review', enabled: true },
      { agent: 'pi', model: 'gpt-5.4', note: zh ? '运行测试、回归验证和小型修复' : 'Tests, regression checks and small fixes', enabled: true },
      { agent: 'antigravity', model: 'gemini-3-pro', note: zh ? '界面设计、图片分析和视觉验收' : 'UI design and visual checks', enabled: false },
    ],
  }
}

// Replace only untouched fixture values. Visitor input, edits and running work survive a locale switch.
export function relocalize(state: Demo, before: Demo, after: Demo): Demo {
  const bots = { ...state.bots }
  const jobs = { ...state.jobs }
  for (const [id, sample] of Object.entries(before.bots)) {
    const bot = bots[id], next = after.bots[id]
    bots[id] = { ...bot, name: bot.name === sample.name ? next.name : bot.name,
      memory: bot.memory === sample.memory ? next.memory : bot.memory, statusFiles: next.statusFiles,
      messages: [...next.messages, ...bot.messages.slice(sample.messages.length)] }
  }
  for (const [id, job] of Object.entries(before.jobs)) {
    if (jobs[id] === job) jobs[id] = after.jobs[id]
  }
  const routes = state.routes.map((route, i) => route.note === before.routes[i].note ? { ...route, note: after.routes[i].note } : route)
  return { ...state, bots, jobs, routes }
}

export function displayRows({ desk, jobs, bots }: Demo, language: Language) {
  const rows = localizedRows(desk.rows.filter(s => !s.settled || !bots[s.id]), language, jobs)
  for (const row of rows) {
    if (bots[row.id]) row.title = bots[row.id].name || `${row.cwd.split('/').at(-1)?.replace(/-tui$/, '')} Bot`
  }
  return rows.sort((a, b) => Number(!!bots[b.id]) - Number(!!bots[a.id]))
}

export function botMood(bot: Bot, running: boolean, awake: boolean): Mood {
  if (bot.replyAt) return 'think'
  if (bot.target) return 'wait'
  if (bot.reaction) return bot.reaction.mood
  if (running) return 'work'
  return awake ? 'idle' : 'sleep'
}

function choose(routes: Route[], text: string) {
  const words = text.toLowerCase().match(/[a-z0-9-]{2,}/g) ?? []
  const terms = [...text.matchAll(/(?=(\p{Script=Han}{2}))/gu)].map(m => m[1])
  const score = (r: Route) => [...terms, ...words].filter(word => `${r.agent} ${r.model} ${r.note}`.toLowerCase().includes(word)).length
  return routes.filter(r => r.enabled).sort((a, b) => score(b) - score(a))[0]
}

function patchBot(state: Demo, id: string, patch: Partial<Bot>) {
  return { ...state, bots: { ...state.bots, [id]: { ...state.bots[id], ...patch } } }
}
function answer(state: Demo, id: string, text: string, now: number, linked?: string): Demo {
  const time = new Date(now).toTimeString().slice(0, 5)
  const bot = state.bots[id]
  const messages = [...bot.messages, { text, time, session: linked }]
  const unread = state.desk.active === id ? 0 : bot.unread + 1
  const desk = update(state.desk, { type: 'change', id, patch: { status: unread ? 'Unread' : 'Idle' } })
  return patchBot({ ...state, desk }, id, { messages, unread, target: undefined, replyAt: undefined })
}

function respond(state: Demo, id: string, now: number, language: Language): Demo {
  const zh = language === 'zh-CN'
  const bot = state.bots[id]
  const { text, files } = bot.messages.findLast(m => m.user)!
  const reply = (message: string, mood?: 'error' | 'wait') => {
    const delivered = answer(state, id, message, now)
    return mood ? patchBot(delivered, id, { reaction: { mood, until: now + 3400 } }) : delivered
  }
  if (!bot.target) {
    const fact = text.match(/^(?:(?:请|帮我)?记住|remember\b)[：:，,\s]*(.+)/is)?.[1]
    if (fact) {
      const memory = [...new Set([...bot.memory, fact])]
      return patchBot(reply(zh ? '记下了。你可以在 Bot 资料的「记忆」里修改。' : 'Saved. You can edit it in Bot profile → Memory.'), id, { memory })
    }
    if (/进度|进展|情况|汇总|怎么样|progress|status|summary/i.test(text)) {
      const rows = displayRows(state, language).filter(s => state.jobs[s.id]?.owner === id)
      return reply(rows.length ? rows.map(row => `- ${row.title}: ${row.status === 'Working' ? (zh ? '进行中' : 'Running') : row.status === 'Blocked' ? (zh ? '待确认' : 'Needs approval') : (zh ? '已结束' : 'Finished')}`).join('\n') : zh ? '当前没有委派任务。' : 'No assignments yet.')
    }
    if (!/帮我|安排|委派|派给|新建|开个|实现|测试|检查|修复|优化|重构|整理|设计|写|验证|生成|开发|build|fix|test|run|write|review|check|create|delegate|implement|design|refactor/i.test(text))
      return reply(files?.length ? (zh ? '附件已添加到当前预览，不会上传。' : 'Your attachments stay in this preview.') : zh ? '我可以帮你查看进度，或把任务交给独立会话。试试「帮我写一份发布说明」。' : 'Ask for a status update, or try “Write release notes” to start a session.')
  }
  const cwd = state.desk.rows.find(s => s.id === id)!.cwd
  const existing = displayRows(state, language).find(s => s.id === bot.target && s.cwd === cwd && !state.bots[s.id])
  if (bot.target && bot.target !== 'new' && (!existing || existing.status === 'Working' || existing.status === 'Blocked'))
    return reply(zh ? '目标会话不可用，请重新选择。' : 'That session is unavailable. Choose another.', 'wait')
  const route = existing ? state.routes.find(r => r.enabled && r.agent === existing.agent && (!existing.model || r.model === existing.model)) : choose(state.routes, text)
  if (!route) return reply(zh ? '没有可用的委派模型。请在「委派模型」中启用相应的模型。' : 'Enable a matching model in Bot profile → Assignment models.', 'error')
  const key = existing?.id ?? `main-${state.desk.rows.length}`
  const title = existing?.title ?? (text.replace(/^(?:请|帮我|麻烦|安排|委派|新建会话)+/, '').trim().slice(0, 36) || (zh ? '处理附件' : 'Review attachments'))
  const branch = state.jobs[key]?.branch ?? 'main'
  const { model, agent } = route
  const base = state.desk.rows.find(s => s.id === key) ?? session({ id: key, cwd, route: { backend: agent, model: { model } } }, now)
  const row = { ...base, status: 'Working' as const, settled: existing?.settled ?? true, stopped: false, turns: [], started: now, preview: undefined }
  const items: Item[] = [
    ...(existing?.items ?? []),
    { User: [text, ...(files ?? []).map(f => f.name)].filter(Boolean).join('\n') },
    { Answer: zh ? '我先检查工作区和相关文件，再整理结果。' : 'I’ll check the workspace and relevant files first.' },
    { Tool: { label: 'bash git status --short --branch', detail: `## ${branch}`, timing: { Finished: 85 } } },
    { Tool: { label: zh ? '读取项目文件' : 'Read project files', detail: 'AGENTS.md\nREADME.md\nCargo.toml', timing: 'Running' } },
  ]
  const job = { owner: id, title, branch, items, finishAt: now + 16000 }
  const rows = existing ? state.desk.rows.map(s => s.id === key ? row : s) : [row, ...state.desk.rows]
  const next = { ...state, desk: { ...state.desk, rows }, jobs: { ...state.jobs, [key]: job } }
  return answer(next, id, existing ? (zh ? '已把补充要求发到原会话。' : 'Sent your follow-up to the same session.') : zh ? `已交给 **${agentNames[agent]}**，完成后我会在这里汇报。` : `Assigned to **${agentNames[agent]}**. I’ll report back here.`, now, key)
}

function finish(state: Demo, key: string, now: number, stopped: boolean, zh: boolean): Demo {
  const job = state.jobs[key]
  const result = stopped ? (zh ? '已停止。' : 'Stopped.') : key === 'render' ? (zh ? '回归测试通过，连续追加、窗口缩放和长段落换行均正常。' : 'Streaming, resizing and wrapping passed.') : (zh ? '模拟任务已完成，未修改实际文件。' : 'Demo task complete. No files changed.')
  const items: Item[] = job.items.map(item => 'Tool' in item && item.Tool.timing === 'Running'
    ? { Tool: { ...item.Tool, timing: stopped ? undefined : { Finished: now - state.desk.rows.find(s => s.id === key)!.started } } }
    : item)
  items.push({ Answer: result })
  const jobs = { ...state.jobs, [key]: { ...job, items, finishAt: undefined } }
  const status = stopped || state.desk.active === key ? 'Idle' : 'Unread'
  const desk = update(state.desk, { type: 'change', id: key, patch: { status } })
  const bot = state.bots[job.owner]
  const delivered = answer({ ...state, desk, jobs }, job.owner, `${job.title}: ${result}`, now, key)
  return patchBot(delivered, job.owner, {
    target: bot.target, replyAt: bot.replyAt,
    reaction: stopped || bot.replyAt ? undefined : { mood: 'done', until: now + 3000 },
  })
}

export function reduceDemo(state: Demo, action: DemoAction, now: number, language: Language): Demo {
  if (action.type === 'configure') return { ...state, routes: action.routes }
  if (action.type === 'bot') return patchBot(state, action.id, action.patch)
  if (action.type === 'createBot') {
    const row = botSession(action.cwd, now)
    if (!action.cwd || state.bots[row.id]) return state
    const desk = { ...state.desk, rows: [...state.desk.rows, row] }
    return { ...state, desk: update(desk, { type: 'open', id: row.id }), bots: { ...state.bots, [row.id]: emptyBot() } }
  }
  if (action.type === 'send' && state.bots[action.id]) {
    const bot = state.bots[action.id]
    const text = state.desk.rows.find(s => s.id === action.id)!.draft.trim()
    if (bot.replyAt || (!text && !bot.files.length)) return state
    const messages = [...bot.messages, { user: true, text, files: bot.files }]
    const desk = update(state.desk, { type: 'change', id: action.id, patch: { draft: '', status: 'Working' } })
    return patchBot({ ...state, desk }, action.id, { messages, files: [], replyAt: now + 800, reaction: undefined })
  }
  if (action.type === 'stop') {
    if (state.jobs[action.id]?.finishAt) return finish(state, action.id, now, true, language === 'zh-CN')
    if (state.bots[action.id]) state = patchBot(state, action.id, { replyAt: undefined })
  }
  const desk = update(state.desk, action)
  if (action.type !== 'tick') {
    const next = { ...state, desk }
    return state.bots[desk.active]?.unread ? patchBot(next, desk.active, { unread: 0 }) : next
  }
  let next = state.desk.rows.some(s => s.pending) ? { ...state, desk } : state
  for (const [id, bot] of Object.entries(state.bots)) {
    if (bot.reaction && bot.reaction.until <= now) next = patchBot(next, id, { reaction: undefined })
    if (bot.replyAt && bot.replyAt <= now) next = respond(next, id, now, language)
  }
  for (const [id, job] of Object.entries(next.jobs))
    if (job.finishAt && job.finishAt <= now) next = finish(next, id, now, false, language === 'zh-CN')
  return next
}
