import data from '../../../crates/e-desktop/src/demo.json'

export type Language = 'zh-CN' | 'en'
export type Translate = (zh: string, en: string) => string
export const translate =
  (lang: Language): Translate =>
  (zh, en) =>
    lang === 'en' ? en : zh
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
}
export type Item =
  | { User: string }
  | { Thinking: string }
  | { Tool: Activity }
  | { Answer: string | { text: string; completed?: string } }
export type Fixture = {
  id: string
  cwd: string
  title: string
  gallery?: boolean
  context?: string
  route: { backend: Agent; model: null | { model: string; reasoning_effort?: string } }
  items?: Item[]
  status?: 'Working' | 'Blocked' | 'Idle' | 'Unread'
  children?: { label: string; task: string; backend: string; model?: string | null; retrying?: boolean }[]
}
export interface Session extends Fixture {
  items: Item[]
  draft: string
  settled: boolean
  preview: number
  hidden: boolean
  fraction: number
  started: number
  pending?: string[]
  effort?: string
  model?: string
  agent: Agent
}
export const activity = (item: Item): Activity | undefined =>
  'Tool' in item
    ? item.Tool
    : 'Thinking' in item
      ? { label: '', detail: item.Thinking, thinking: true }
      : undefined
export const busy = (s: Session) => s.status === 'Working' || !!s.children?.length

function gallery(input: string, t: Translate): Item[] {
  const read = (name: string): Item => ({ Tool: { label: `Read ${name}`, detail: name, image: samples[name] } })
  const help = t(
    '发送 **1–6** 切换图片数量，发送 **异常** 测试跳过缺失或超限的图片，发送 **卸载** 追加长消息。',
    'Send **1–6** to choose a count, **errors** for missing and oversized files, or **unload** to append a long message.',
  )
  if (input === '异常' || input === 'errors')
    return [
      read('missing.png'),
      read(photos[0]),
      read('oversized.jpg'),
      {
        Answer: t(
          '三次读取中，只有 **train.jpg** 应显示预览。',
          'Only **train.jpg** should be visible after these three reads.',
        ),
      },
    ]
  if (input === '卸载' || input === 'unload') {
    const report = Array.from(
      { length: 144 },
      (_, i) => `${String(i + 1).padStart(3, '0')}  ${photos[i % photos.length].padEnd(12)}  OK`,
    ).join('\n')
    return [
      {
        Answer:
          '```text\n' +
          report +
          '\n```\n\n' +
          t(
            '较远的图片已卸载，只保留读取记录。发送 **6** 可重新读图。',
            'Older photos were unloaded. Send **6** to read them again.',
          ),
      },
    ]
  }
  if (!/^[1-6]$/.test(input)) return [{ Answer: help }]
  return [
    ...photos.slice(0, Number(input)).map(read),
    {
      Answer:
        t('点击图片放大，悬停后可复制原图。', 'Click to zoom or hover to copy the full image.') + '\n\n' + help,
    },
  ]
}
function session(row: Fixture, t: Translate, now: number): Session {
  const items =
    row.gallery && !row.items?.length
      ? [
          { User: t('把这组旅行插画排在一起，看看效果。', 'Show the travel illustrations together.') },
          ...gallery('6', t),
        ]
      : (row.items ?? [])
  return {
    ...row,
    items,
    started: now,
    agent: row.route.backend,
    model: row.route.model?.model,
    effort: row.route.model?.reasoning_effort,
    draft: '',
    settled: false,
    preview: items.findLastIndex((i) => !!activity(i)),
    hidden: false,
    fraction: 0.4,
  }
}
export function initial({ language, showDiff }: { language: Language; showDiff: boolean }) {
  const rows = (data as Fixture[]).map((row) => session(row, translate(language), Date.now()))
  const tabs = rows.slice(0, 2).map((s) => s.id)
  if (showDiff) {
    for (const row of rows) {
      const index = row.items.findIndex((item) => 'Tool' in item && item.Tool.detail.startsWith('diff --git'))
      if (index < 0) continue
      row.preview = index
      return { rows, tabs: [row.id, ...tabs.filter((id) => id !== row.id)], active: row.id }
    }
  }
  return { rows, tabs, active: rows[0].id }
}
type Workspace = ReturnType<typeof initial>
export type Action =
  | { type: 'open' | 'close' | 'settle' | 'stop'; id: string }
  | { type: 'change'; id: string; patch: Partial<Session> }
  | { type: 'new'; cwd: string; lang: Language; now: number }
  | { type: 'send'; id: string; lang: Language; now: number }
  | { type: 'tick'; time: string }

function send(s: Session, t: Translate, now: number): Session {
  const input = s.draft.trim()
  if (!input || s.status === 'Working' || s.status === 'Blocked') return s
  const items = [...s.items, { User: input }]
  const next = { ...s, draft: '', title: s.items.length ? s.title : input.slice(0, 40), started: now }
  if (s.gallery) {
    if (input === '卸载' || input === 'unload')
      items.forEach((item, i) => {
        if ('Tool' in item && item.Tool.image) items[i] = { Tool: { ...item.Tool, image: undefined } }
      })
    items.push(...gallery(input, t))
    return { ...next, items, preview: items.findLastIndex((i) => !!activity(i)) }
  }
  const pending = [
    t('已收到。', 'Received. '),
    t('这是模拟回复，', 'This demo reply lets you test '),
    t('可用于检查流式显示、', 'streaming, session switching, '),
    t('切换会话和后台完成提示。', 'and background completion notifications.'),
  ]
  return { ...next, items: [...items, { Answer: '' }], status: 'Working', pending }
}

function advance(s: Session, active: string, time: string): Session {
  if (!s.pending) return s
  const [chunk, ...remaining] = s.pending
  const tail = s.items.at(-1)!
  const text = ('Answer' in tail ? tail.Answer : '') + chunk
  const answer = remaining.length ? text : { text, completed: time }
  return {
    ...s,
    items: [...s.items.slice(0, -1), { Answer: answer }],
    pending: remaining.length ? remaining : undefined,
    status: remaining.length ? 'Working' : active === s.id ? 'Idle' : 'Unread',
  }
}

export function update(state: Workspace, a: Action): Workspace {
  const { rows, tabs, active } = state
  switch (a.type) {
    case 'new': {
      const id = `new-${rows.length}`
      const t = translate(a.lang)
      const row = session(
        { id, cwd: a.cwd, title: t('新会话', 'New conversation'), route: { backend: 'codex', model: null } },
        t,
        a.now,
      )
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
      return { ...state, rows: rows.map((s) => (s.id === a.id ? send(s, translate(a.lang), a.now) : s)) }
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
                items: s.items.map((item) =>
                  'Tool' in item && item.Tool.timing === 'Running'
                    ? { Tool: { ...item.Tool, timing: undefined } }
                    : item,
                ),
              },
        ),
      }
  }
}
