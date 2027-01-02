import type { Route } from './Picker'
import type { Activity } from '../simulation'

export type Tool = Activity
export type Turn = { prompt: string; tools?: Tool[]; answer: string; time: string }
export type Conversation = {
  id: string; project: string; title: string; turns: Turn[]; updatedAt: number; draft?: string; todo?: boolean
  hidden?: boolean; hiddenAt?: number; observing?: boolean; activity?: 'approval' | 'working'; route?: Route
  queue?: string[]; startedAt?: number; finishAt?: number
}

export const tools: Tool[] = [
  { label: 'Read navigation.rs', timing: { Finished: 112 }, detail: 'crates/e-mobile/src/app/navigation.rs\n\nimpl Page {\n    fn parent(self, has_hosts: bool) -> Option<Self> {\n        match self {\n            Self::Devices => None,\n            Self::Connect => has_hosts.then_some(Self::Devices),\n            Self::PairingDetail => Some(Self::Connect),\n            Self::Catalog => Some(Self::Devices),\n            Self::Chat => Some(Self::Catalog),\n            Self::Preview => Some(Self::Chat),\n        }\n    }\n}' },
  { label: 'Read workspace.rs', timing: { Finished: 72 }, detail: 'crates/e-mobile/src/app/reader/workspace.rs\n\nconst READING_WIDTH: f32 = 760.;\n\nlet mut header = row()\n    .flex_shrink_0()\n    .px(px(4.))\n    .h(px(50.))\n    .border_b_1()\n    .border_color(rgb(c.surface));' },
  { label: 'Bash git status --short', timing: { Finished: 36 }, detail: '$ git status --short\n\n M crates/e-mobile/src/app/navigation.rs' },
]

export function finishWork(chat: Conversation, result = '模拟任务已完成。'): Conversation {
  const now = Date.now()
  const time = new Date(now).toTimeString().slice(0, 5)
  const turns = chat.turns.map((turn, i) => {
    const last = i === chat.turns.length - 1
    if (!last && !turn.tools?.some(tool => tool.timing === 'Running')) return turn
    const tools = turn.tools?.map(tool => tool.timing !== 'Running' ? tool : {
      ...tool, timing: { Finished: now - (tool.startedAt ?? now) }, detail: tool.detail.replace('Running tests…', result),
    })
    return last ? { ...turn, tools, answer: result, time } : { ...turn, tools }
  })
  for (const prompt of chat.queue ?? []) turns.push({ prompt, answer: '已在上一轮结束后处理这条模拟消息。', time })
  return { ...chat, turns, updatedAt: now, activity: undefined, queue: undefined, startedAt: undefined, finishAt: undefined }
}

export function runningTools(): Tool[] {
  return [...tools, { label: 'Bash cargo test -p e-client', detail: '$ cargo test -p e-client\n\nRunning tests…', timing: 'Running', startedAt: Date.now() }]
}

// Fixtures are listed from most recent to oldest.
const now = Date.now()
const examples: Omit<Conversation, 'project' | 'updatedAt'>[] = [
  { id: 'chat', title: 'iOS 侧滑返回手势', turns: [
    { prompt: '从聊天页侧滑返回时，能不能让上一页跟着手指一起出现？', tools, time: '14:21',
      answer: '可以。从左边缘右滑，聊天页会跟着手指移动，露出底下的会话列表。往回拖再松手，草稿和阅读位置都会保留。' },
    { prompt: '模型选择器里也支持吗？', tools: tools.slice(0, 2), time: '14:23',
      answer: '支持。在**思考强度**页右滑会回到模型列表，再滑一次回到供应商列表。只有在最外层右滑，才会关闭选择器。\n\n返回不会更改当前模型。' },
  ] },
  { id: 'working', title: '检查工作区并运行测试', activity: 'working', startedAt: now - 74000, turns: [
    { prompt: '检查最近的修改，运行相关测试。', tools: runningTools(), answer: '', time: '' },
  ] },
  { id: 'approval', title: 'Check the workspace and show me the result.', activity: 'approval', startedAt: now - 18000,
    route: { agent: 'pi', provider: 'fixture', model: 'alternate' }, turns: [
    { prompt: 'Check the workspace and show me the result.', answer: 'checking workspace', time: '',
      tools: [{ label: 'Bash echo sample', detail: '$ echo sample\nsample output', timing: { Finished: 12 } }] },
  ] },
  { id: 'preview', title: '工具调用的 Preview 交互', observing: true, todo: true, turns: [
    { prompt: '怎么查看折叠的工具调用？', tools, time: '13:48', answer: '点开某一步，再点一行工具调用就能查看详情。用底部的 Back 回到原来的阅读位置。' },
  ] },
  { id: 'network', title: '局域网配对与自动重连', observing: true, turns: [
    { prompt: '断开连接以后还要重新输入配对码吗？', time: '12:30', answer: '临时连接需要重新配对。配对前勾选 **Remember this host**，下次就能在设备列表里尝试重新连接。' },
  ] },
  { id: 'catalog', title: '会话列表搜索和隐藏逻辑', turns: [
    { prompt: '隐藏之后还能搜到吗？', time: '11:05', answer: '能。搜索会匹配已经加载的所有会话标题，包括隐藏的会话。' },
  ] },
  { id: 'markdown', title: 'Markdown 代码块换行', turns: [
    { prompt: '给我一段 Rust 示例。', time: '10:42', answer: '可以用 `lines()` 逐行遍历文本：\n\n```rust\nfor line in text.lines() {\n    println!("{line}");\n}\n```' },
  ] },
  { id: 'icons', title: '工具调用图标与耗时', hidden: true, hiddenAt: now - 300000, turns: [
    { prompt: '同类工具的耗时如何显示？', time: '10:32', answer: '同一步中的调用耗时相加，显示在最右边。' },
  ] },
  { id: 'spacing', title: '会话列表的行距调整', hidden: true, hiddenAt: now - 600000, turns: [
    { prompt: '列表里的状态要占一整行吗？', time: '10:15', answer: '不用。工作指示放在标题左边，待办标记放在右边。' },
  ] },
  { id: 'draft', title: '输入框草稿恢复', hidden: true, turns: [
    { prompt: '切换会话会清空草稿吗？', time: '09:30', answer: '不会。每个会话都保留各自的草稿。' },
  ] },
]
export const conversations: Conversation[] = examples.map((item, i) => ({
  ...item, project: 'e-agent', updatedAt: now - (i + 1) * 60000,
}))
