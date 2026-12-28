import { documents, statusFiles, type BotDocument, type BotFile } from 'desktop:bot-files'
import train from '../../../../crates/e-desktop/assets/gallery/train.jpg'
import {
  initial, localizedRows, session, update,
  type Action, type Agent, type Item, type Workspace,
} from '../simulation'
import type { Appearance } from './avatars/Character'
import type { Mood } from './avatars/motion'
import { colors } from './colors'

export type Route = { agent: Agent; model: string; note: string; enabled: boolean }
const routes: Route[] = [
  { agent: 'codex', model: 'gpt-5.5', note: '代码实现、Rust 重构和复杂问题排查', enabled: true },
  { agent: 'pi', model: 'claude-sonnet-4-6', note: '文档撰写、需求整理和代码审查', enabled: true },
  { agent: 'pi', model: 'gpt-5.4', note: '运行测试、回归验证和小型修复', enabled: true },
  { agent: 'antigravity', model: 'gemini-3-pro', note: '界面设计、图片分析和视觉验收', enabled: false },
]
export const agentNames = { pi: 'Pi', codex: 'Codex', antigravity: 'Antigravity', dsh: 'DSH' }
export type Attachment = { name: string; url: string; image: boolean }
export type Message = {
  user?: boolean
  text: string
  time?: string
  files?: Attachment[]
  images?: Map<string, string>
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
  return { appearance: { shape: '花火原版', color: colors.玫瑰 }, messages: [], memory: [], files: [] }
}

export function start(): Demo {
  const now = Date.now()
  const demo = initial({ language: 'zh-CN', showDiff: false })
  const sample = (id: string) => demo.rows.find((s) => s.id === id)!
  const e = botSession(sample('render').cwd, now)
  const doco = botSession(sample('docs').cwd, now)
  const run = { ...sample('render'), model: 'gpt-5.5', effort: 'high', worktree_count: 1 }
  const chat = { ...emptyBot(), name: '花火 Bot', memory: ['测试报告用中文，先列结论，再列验证明细。', '流式渲染在独立工作树 ui/streaming 上验证。'] }
  const statusSamples = [
    ['layout', '窄窗口布局回归', 'codex', 'GPT-5.5', 'Working', '检查 1024 和 1280 两档窗口的布局。'],
    ['export', '导出耗时分析', 'pi', 'DeepSeek V4', 'Working', '复测批量导出，对比 100 份与 500 份报告。'],
    ['sign', 'Windows 安装包签名', 'pi', 'Opus 4.7', 'Blocked', '安装包和校验清单已就绪，等待审批。'],
    ['linux', 'Linux 字体回退', 'pi', 'Gemini 3.1 Pro', 'Idle', '三种缩放比例下的字体回退检查正常。'],
  ] as const
  const statusRows = statusSamples.map(([id, , agent, model, status]) => session({
    id: `status-${id}`, cwd: e.cwd, status,
    route: { backend: agent, model: { model, reasoning_effort: 'high' } },
  }, now))
  const statusJobs: Record<string, Job> = Object.fromEntries(statusSamples.map(([id, title, , , , text]) => [
    `status-${id}`, { owner: e.id, title, branch: 'main', items: [{ User: title }, { Answer: text }] },
  ]))
  chat.messages = [
    { user: true, text: '桌面端进展如何？发我测试报告和样图。' },
    {
      text: '### 桌面端测试进展\n\n会话搜索和图片预览已通过，**流式渲染**待回归。\n\n![列车样图](train.jpg)',
      time: '14:32',
      images: new Map([['train.jpg', train]]),
      documents,
    },
    { user: true, text: '给流式渲染单开一个会话跑回归，结束后告诉我。' },
    { text: '已交给 **Codex**。它会在 `ui/streaming` 工作树里跑测试，不影响你当前的分支。', time: '14:33', session: run.id },
  ]
  return {
    desk: {
      rows: [e, run, ...statusRows, sample('search'), sample('demo-gallery'), sample('scroll'), sample('demo-tools'),
        doco, sample('docs'), sample('link'), sample('theme')],
      tabs: [e.id, run.id, 'search'], active: e.id,
    },
    bots: {
      [e.id]: { ...chat, statusFiles },
      [doco.id]: {
        ...emptyBot(), appearance: { shape: '四叶', color: colors.成功 },
        messages: [
          { user: true, text: '文档检查的结果怎么样？' },
          { text: '两个会话都已完成。多文档库索引会优先显示当前项目，所有文档链接都有效。', time: '11:28', session: 'link' },
        ],
      },
    },
    jobs: {
      ...statusJobs,
      [run.id]: {
        owner: e.id, title: '流式渲染回归测试', branch: 'ui/streaming', finishAt: now + 90000,
        items: [
          { User: '在 ui/streaming 上验证流式渲染。检查连续追加消息、窗口缩放和长段落换行。' },
          ...(localizedRows([run], 'zh-CN')[0].items.slice(1)),
        ],
      },
    },
    routes,
  }
}

export function displayRows({ desk, jobs, bots }: Demo) {
  // Ordinary settled sessions remain searchable; hidden Bots return only through the folder menu.
  const rows = localizedRows(desk.rows.filter((s) => !s.settled || !bots[s.id]), 'zh-CN', jobs)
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

export function botActivity(bot: Bot, jobs: Job[]) {
  if (bot.replyAt) return { emoji: '🤔', progress: '正在输入…' }
  if (jobs.length > 1) return { emoji: '🛠️', progress: `正在等待 ${jobs.length} 个会话` }
  if (!jobs.length) return { emoji: '', progress: '' }
  return jobs[0].title.includes('测试')
    ? { emoji: '🧪', progress: '正在等待测试结果' }
    : { emoji: '🛠️', progress: '正在等待会话完成' }
}

// In the preview, literal words and adjacent Han characters stand in for model judgment.
function choose(routes: Route[], text: string) {
  const words = text.toLowerCase().match(/[a-z0-9-]{2,}/g) ?? []
  const terms = [...text.matchAll(/(?=(\p{Script=Han}{2}))/gu)].map((m) => m[1])
  const score = (r: Route) => [...terms, ...words]
    .filter((word) => `${r.agent} ${r.model} ${r.note}`.toLowerCase().includes(word)).length
  return routes.filter((r) => r.enabled).sort((a, b) => score(b) - score(a))[0]
}

function patchBot(state: Demo, id: string, patch: Partial<Bot>) {
  return { ...state, bots: { ...state.bots, [id]: { ...state.bots[id], ...patch } } }
}
function answer(state: Demo, id: string, text: string, now: number, linked?: string): Demo {
  const time = new Date(now).toTimeString().slice(0, 5)
  const messages = [...state.bots[id].messages, { text, time, session: linked }]
  const status = state.desk.active === id ? 'Idle' : 'Unread'
  const desk = update(state.desk, { type: 'change', id, patch: { status } })
  return patchBot({ ...state, desk }, id, { messages, target: undefined, replyAt: undefined })
}

function respond(state: Demo, id: string, now: number): Demo {
  const bot = state.bots[id]
  const { text, files } = bot.messages.findLast((m) => m.user)!
  const reply = (message: string, mood?: 'error' | 'wait') => {
    const delivered = answer(state, id, message, now)
    return mood ? patchBot(delivered, id, { reaction: { mood, until: now + 3400 } }) : delivered
  }
  if (!bot.target) {
    const fact = text.match(/^(?:请|帮我)?记住[：:，,\s]*(.+)/s)?.[1]
    if (fact) {
      const memory = [...new Set([...bot.memory, fact])]
      return patchBot(reply('记下了。你可以在右上角的「记忆」里查看或修改。'), id, { memory })
    }
    if (/进度|进展|情况|汇总|怎么样/.test(text)) {
      const own = Object.values(state.jobs).filter((job) => job.owner === id)
      return reply(own.length ? own.map((job) => `- ${job.title}：${job.finishAt ? '进行中' : '已结束'}`).join('\n') : '当前没有正在执行的委派任务。')
    }
    if (!/帮我|安排|委派|派给|新建|开个|实现|测试|检查|修复|优化|重构|整理|设计|写|验证|生成|开发|build|fix|test/i.test(text))
      return reply(files?.length ? '附件已添加到当前预览，不会上传。' : '我可以帮你查看进度，或把任务交给独立会话。试试「帮我写一份发布说明」。')
  }
  const workspace = state.desk.rows.find((s) => s.id === id)!.cwd
  const existing = bot.target && bot.target !== 'new'
    ? displayRows(state).find((s) => s.id === bot.target && s.cwd === workspace && !state.bots[s.id])
    : undefined
  if (bot.target && bot.target !== 'new' && !existing) return reply('这个会话已不可用，请重新选择。', 'error')
  if (existing?.status === 'Blocked') return reply('请先在目标会话里处理待确认的操作。', 'wait')
  const route = existing
    ? state.routes.find((r) => r.enabled && r.agent === existing.agent && r.model === existing.model)
    : choose(state.routes, text)
  if (!route) return reply('没有可用的委派模型。请在「委派模型」中启用相应的 Agent 和模型。', 'error')
  const key = existing?.id ?? `main-${state.desk.rows.length}`
  const title = existing?.title ?? (text.replace(/^(?:请|帮我|麻烦|安排|委派|新建会话)+/, '').trim().slice(0, 22) || '处理附件')
  const branch = state.jobs[key]?.branch ?? 'main'
  const { model, agent } = route
  const base = existing ?? session({ id: key, cwd: workspace, route: { backend: agent, model: { model } } }, now)
  const row = { ...base, status: 'Working' as const, settled: false, stopped: false, turns: [], started: now, preview: undefined }
  const items: Item[] = [
    ...(existing?.items ?? []),
    { User: [text, ...(files ?? []).map((f) => f.name)].filter(Boolean).join('\n') },
    { Answer: '我先检查工作区和相关文件，再整理结果。' },
    { Tool: { label: '运行 git status --short --branch', detail: `## ${branch}`, timing: { Finished: 85 } } },
    { Tool: { label: '读取项目文件', detail: 'AGENTS.md\nREADME.md\nCargo.toml', timing: 'Running' } },
  ]
  const job = { owner: id, title, branch, items, finishAt: now + 16000 }
  const rows = existing ? state.desk.rows.map((s) => s.id === key ? row : s) : [row, ...state.desk.rows]
  const next = { ...state, desk: { ...state.desk, rows }, jobs: { ...state.jobs, [key]: job } }
  return answer(next, id, existing ? '已把补充要求发到原会话。' : `已交给 **${agentNames[agent]}**，完成后我会在这里汇报。`, now, key)
}

function finish(state: Demo, key: string, now: number, stopped: boolean): Demo {
  const job = state.jobs[key]
  const result = stopped ? '已停止。' : key === 'render' ? '回归测试通过，连续追加、窗口缩放和长段落换行均正常。' : '模拟任务已完成，未修改实际文件。'
  const items: Item[] = job.items.map((item) => 'Tool' in item && item.Tool.timing === 'Running'
    ? { Tool: { ...item.Tool, timing: stopped ? undefined : { Finished: now - state.desk.rows.find((s) => s.id === key)!.started } } }
    : item)
  items.push({ Answer: result })
  const jobs = { ...state.jobs, [key]: { ...job, items, finishAt: undefined } }
  const status = stopped || state.desk.active === key ? 'Idle' : 'Unread'
  const desk = update(state.desk, { type: 'change', id: key, patch: { status } })
  const bot = state.bots[job.owner]
  const delivered = answer({ ...state, desk, jobs }, job.owner, `「${job.title}」${result}`, now)
  return patchBot(delivered, job.owner, {
    target: bot.target, replyAt: bot.replyAt,
    reaction: stopped || bot.replyAt ? undefined : { mood: 'done', until: now + 3000 },
  })
}

export function reduceDemo(state: Demo, action: DemoAction, now: number): Demo {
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
    const text = state.desk.rows.find((s) => s.id === action.id)!.draft.trim()
    if (bot.replyAt || (!text && !bot.files.length)) return state
    const messages = [...bot.messages, { user: true, text, files: bot.files }]
    const desk = update(state.desk, { type: 'change', id: action.id, patch: { draft: '', status: 'Working' } })
    return patchBot({ ...state, desk }, action.id, { messages, files: [], replyAt: now + 800, reaction: undefined })
  }
  if (action.type === 'stop') {
    if (state.jobs[action.id]?.finishAt) return finish(state, action.id, now, true)
    if (state.bots[action.id]) state = patchBot(state, action.id, { replyAt: undefined })
  }
  const desk = update(state.desk, action)
  if (action.type !== 'tick') return { ...state, desk }
  let next = state.desk.rows.some((s) => s.pending) ? { ...state, desk } : state
  for (const [id, bot] of Object.entries(state.bots)) {
    if (bot.reaction && bot.reaction.until <= now) next = patchBot(next, id, { reaction: undefined })
    if (bot.replyAt && bot.replyAt <= now) next = respond(next, id, now)
  }
  for (const [id, job] of Object.entries(next.jobs))
    if (job.finishAt && job.finishAt <= now) next = finish(next, id, now, false)
  return next
}
