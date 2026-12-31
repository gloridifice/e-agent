import chinese from '../../../crates/e-desktop/src/demo.json'
import english from '../../../tools/record-desktop/demo.en.json'

import { sampleLanguage, translate, type Language, type Translate } from './i18n'

const files = import.meta.glob('../../../crates/e-desktop/assets/gallery/*', {
  eager: true,
  import: 'default',
}) as Record<string, string>
const samples = Object.fromEntries(Object.entries(files).map(([path, url]) => [path.split('/').at(-1)!, url]))
const photos = ['train.jpg', 'beacon.webp', 'moon.png', 'tower.jpg', 'sail.gif', 'cabin.webp']
export const models = {
  pi: ['gpt-5.4', 'claude-sonnet-4-6'],
  codex: ['gpt-5.5', 'gpt-5.4', 'gpt-5.3-codex'],
  antigravity: ['gemini-3-pro'],
  dsh: [],
}
export type Agent = keyof typeof models
export type Activity = {
  label: string
  detail: string
  image?: string
  thinking?: boolean
  timing?: 'Running' | { Finished: number }
  startedAt?: number
  trace?: {
    operation: 'command' | 'edit' | 'read' | 'search' | 'custom'
    position: number
    startMs: number
    failed: boolean
  }
}
export type Diagnostic = { text: string; code?: string }
export type Item =
  | { User: string }
  | { Thinking: string | { text: string; timing: Activity['timing']; startedAt?: number } }
  | { Tool: Activity }
  | { Failure: Diagnostic }
  | { Answer: string | { text: string; completed?: string } }
export type Fixture = {
  id: string
  cwd: string
  title: string
  gallery?: boolean | 'staged'
  context?: string
  route: { backend: Agent; model: null | { model: string; reasoning_effort?: string } }
  items?: Item[]
  samplePreview?: number
  started?: number
  status?: 'Working' | 'Blocked' | 'Idle' | 'Unread'
  worktree_count?: number
  children?: {
    label: string
    task: string
    backend: string
    model?: string | null
    retrying?: boolean
    worktree_branch?: string
  }[]
}
export const protectedDetail = '(Sensitive information protected)'

// The browser demo uses only fictitious credentials and workspace names.
function withAgentExamples(rows: Fixture[]): Fixture[] {
  return rows.map((row) => {
    if (row.id !== 'demo-children') return row
    const branches: Record<string, string> = { layout: 'ui/layout', keyboard: 'fix/keyboard' }
    const items = [...(row.items ?? [])]
    items.splice(
      1, 0,
      {
        Tool: {
          label: 'bash git worktree list',
          detail: Object.entries(branches).map(([dir, branch]) => `../${dir}  [${branch}]`).join('\n'),
          timing: { Finished: 56 },
        },
      },
      {
        Tool: {
          label: `bash ${protectedDetail}`,
          detail: '$ cat .env.example\n\n# Demo only\nAPI_HOST=https://example.invalid\nAPI_KEY=example-not-a-real-key\n\n[checks]\n    layout = true\n    keyboard = true',
          timing: { Finished: 105 },
        },
      },
    )
    return {
      ...row,
      items,
      worktree_count: Object.keys(branches).length,
      children: row.children?.map((child) => ({ ...child, worktree_branch: branches[child.task] })),
    }
  })
}
export const fixtures: Record<ReturnType<typeof sampleLanguage>, Fixture[]> = {
  'zh-CN': withAgentExamples(chinese.filter((row) => !row.questions) as Fixture[]),
  en: withAgentExamples(english as Fixture[]),
}
const reply = ['received', 'demoReply', 'streaming', 'notifications'] as const
type Turn = { input: string; chunks: number; completed?: string }
export const defaultPreviewFraction = 0.4
interface SessionState extends Omit<Fixture, 'title' | 'items' | 'children'> {
  turns: Turn[]
  tasks?: string[]
  stopped?: boolean
  draft: string
  settled: boolean
  preview?: number
  hidden: boolean
  fraction?: number
  started: number
  pending?: boolean
  effort?: string
  model?: string
  agent: Agent
}
export interface Session extends SessionState {
  title: string
  children?: Fixture['children']
  items: Item[]
  preview: number
}
export function activity(item: Item): Activity | undefined {
  if ('Tool' in item) return item.Tool
  if (!('Thinking' in item)) return
  const thought = item.Thinking
  if (typeof thought === 'string') return { label: '', detail: thought, thinking: true }
  return { label: '', detail: thought.text, thinking: true, timing: thought.timing, startedAt: thought.startedAt }
}
export const busy = (s: Session) => s.status === 'Working' || !!s.children?.length
export const stopChild = (s: Session, id: string) => ({ tasks: s.tasks?.filter((task) => task !== id) })

const unload = (input: string) => input === '卸载' || input === 'unload'
const report = Array.from(
  { length: 144 },
  (_, i) => `${String(i + 1).padStart(3, '0')}  ${photos[i % photos.length].padEnd(12)}  OK`,
).join('\n')
function gallery(input: string, t: Translate, showImages: boolean): Item[] {
  const read = (name: string): Item => ({
    Tool: { label: `${t('read')} ${name}`, detail: name, image: showImages ? samples[name] : undefined },
  })
  const help = t('galleryHelp')
  if (input === '异常' || input === 'errors')
    return [
      read('missing.png'),
      read(photos[0]),
      read('oversized.jpg'),
      {
        Answer: t('onlyTrain'),
      },
    ]
  if (unload(input)) return [{ Answer: '```text\n' + report + '\n```\n\n' + t('unloaded') }]
  if (!/^[1-6]$/.test(input)) return [{ Answer: help }]
  return [
    ...photos.slice(0, Number(input)).map(read),
    {
      Answer: t('zoomHint') + '\n\n' + help,
    },
  ]
}
// Keep user input and stream progress independent of the displayed language.
export function localizedRows(
  rows: SessionState[],
  language: Language,
  samples?: Record<string, Pick<Fixture, 'title' | 'items' | 'children'>>,
): Session[] {
  const t = translate(language)
  const examples = new Map(fixtures[sampleLanguage(language)].map((row) => [row.id, row]))
  return rows.map((s) => {
    const example = samples?.[s.id] ?? examples.get(s.id)
    const items: Item[] = (example?.items ?? []).map((item) =>
      s.stopped && 'Tool' in item && item.Tool.timing === 'Running'
        ? { Tool: { ...item.Tool, timing: undefined } }
        : item,
    )
    const lastUnload = s.gallery ? s.turns.findLastIndex(({ input }) => unload(input)) : -1
    if (s.gallery && !items.length)
      items.push({ User: t('showIllustrations') }, ...gallery('6', t, lastUnload < 0))
    for (const [index, turn] of s.turns.entries()) {
      items.push({ User: turn.input })
      if (s.gallery) {
        const result = gallery(turn.input, t, index > lastUnload)
        if (s.pending && index === s.turns.length - 1) result.pop()
        items.push(...result)
      } else {
        const text = reply.slice(0, turn.chunks).map(t).join('')
        items.push({ Answer: { text, completed: turn.completed } })
      }
    }
    return {
      ...s,
      title: example?.title ?? s.turns[0]?.input.slice(0, 40) ?? t('untitled'),
      children: example?.children?.filter((child) => s.tasks?.includes(child.task)),
      items,
      preview: s.preview ?? items.findLastIndex((item) => !!activity(item)),
    }
  })
}

export function session(row: Omit<Fixture, 'title'>, now: number): SessionState {
  return {
    id: row.id,
    cwd: row.cwd,
    route: row.route,
    context: row.context,
    status: row.status,
    worktree_count: row.worktree_count,
    gallery: row.gallery,
    tasks: row.children?.map((child) => child.task),
    turns: [],
    started: row.started ?? now,
    agent: row.route.backend,
    model: row.route.model?.model,
    effort: row.route.model?.reasoning_effort,
    draft: '',
    settled: false,
    samplePreview: row.samplePreview,
    preview: row.samplePreview,
    hidden: false,
  }
}
export function initial({ language, showDiff, initialTabs, samples }: {
  language: Language
  showDiff: boolean
  initialTabs?: string[]
  samples?: Fixture[]
}) {
  const examples = samples ?? fixtures[sampleLanguage(language)]
  const rows = examples.map((row) => session(row, Date.now()))
  const tabs = initialTabs ?? rows.slice(0, 2).map((s) => s.id)
  if (showDiff) {
    for (const [i, row] of rows.entries()) {
      const index = examples[i].items?.findIndex(
        (item) => 'Tool' in item && item.Tool.detail.startsWith('diff --git'),
      )
      if (index == null || index < 0) continue
      row.preview = index
      return { rows, tabs: [row.id, ...tabs.filter((id) => id !== row.id)], active: row.id }
    }
  }
  return { rows, tabs, active: tabs[0] }
}
export type Workspace = ReturnType<typeof initial>
export type Action =
  | { type: 'open' | 'close' | 'settle'; id: string }
  | { type: 'stop'; id: string; all?: boolean }
  | { type: 'change'; id: string; patch: Partial<SessionState> }
  | { type: 'new'; cwd: string; now: number }
  | { type: 'send'; id: string; now: number }
  | { type: 'tick'; time: string }

function send(s: SessionState, now: number): SessionState {
  const input = s.draft.trim()
  if (!input || s.status === 'Working' || s.status === 'Blocked') return s
  const turns = [...s.turns, { input, chunks: 0 }]
  const next = { ...s, turns, draft: '', started: now }
  if (s.gallery) {
    const images = { ...next, preview: undefined }
    if (s.gallery !== 'staged' || !/^[1-6]$/.test(input)) return images
    return { ...images, status: 'Working', pending: true }
  }
  return { ...next, status: 'Working', pending: true }
}

function advance(s: SessionState, active: string, time: string): SessionState {
  if (!s.pending) return s
  const tail = s.turns.at(-1)!
  const chunks = tail.chunks + 1
  const pending = chunks < reply.length
  const turn = { ...tail, chunks, completed: pending ? undefined : time }
  return {
    ...s,
    turns: [...s.turns.slice(0, -1), turn],
    pending,
    status: pending ? 'Working' : active === s.id ? 'Idle' : 'Unread',
  }
}

export function update(state: Workspace, a: Action): Workspace {
  const { rows, tabs, active } = state
  switch (a.type) {
    case 'new': {
      const id = `new-${rows.length}`
      const row = session({ id, cwd: a.cwd, route: { backend: 'codex', model: null } }, a.now)
      return { rows: [row, ...rows], tabs: [...tabs, id], active: id }
    }
    case 'open':
      return {
        active: a.id,
        tabs: tabs.includes(a.id) ? tabs : [...tabs, a.id],
        rows: rows.map((s) =>
          s.id === a.id ? { ...s, settled: false, status: s.status === 'Unread' ? 'Idle' : s.status } : s,
        ),
      }
    case 'settle':
    case 'close': {
      const rest = tabs.filter((id) => id !== a.id)
      const next = active === a.id ? (rest[tabs.indexOf(active)] ?? rest.at(-1) ?? '') : active
      return {
        active: next,
        tabs: rest,
        rows: rows.map((s) =>
          s.id === a.id && a.type === 'settle'
            ? { ...s, settled: true }
            : s.id === next && s.status === 'Unread'
              ? { ...s, status: 'Idle' }
              : s,
        ),
      }
    }
    case 'tick':
      return { ...state, rows: rows.map((s) => advance(s, active, a.time)) }
    case 'change':
      return { ...state, rows: rows.map((s) => (s.id === a.id ? { ...s, ...a.patch } : s)) }
    case 'send':
      return { ...state, rows: rows.map((s) => (s.id === a.id ? send(s, a.now) : s)) }
    case 'stop':
      return {
        ...state,
        rows: rows.map((s) =>
          s.id !== a.id
            ? s
            : {
                ...s,
                status: 'Idle',
                pending: undefined,
                stopped: true,
                tasks: a.all ? [] : s.tasks,
              },
        ),
      }
  }
}
