import keys from 'desktop:keys'

const names: Record<string, string> = {
  print_help: '快捷键帮助', new_conversation: '新建会话', new_terminal: '新建会话终端', new_dock_terminal: '新建 Dock 终端',
  close_tab: '关闭标签页，隐藏空闲会话（临时会话直接删除）', search: '搜索会话', toggle_voice: '开始或停止听写',
  toggle_sidebar: '切换项目栏', previous_session: '项目栏上一个会话', next_session: '项目栏下一个会话',
  previous_tab: '左侧标签页', next_tab: '右侧标签页', toggle_preview: '切换预览', open_settings: '打开设置',
  zoom_in: '放大', zoom_out: '缩小', reset_zoom: '重置缩放', previous: '后退', next: '前进',
  choose_model: '选择模型', choose_effort: '选择推理强度', page_up: '向上翻页', page_down: '向下翻页',
  move_start: '跳到顶部', move_end: '跳到底部', new_line: '换行', cancel_or_interrupt: '取消排队或中断',
  send: '发送', send_asap: '插入', send_after_turn: '本轮结束后发送',
}
const aliases: Record<string, string> = {
  osmain: 'Ctrl', ctrl: 'Ctrl', alt: 'Alt', shift: 'Shift', super: 'Super', minus: '-', esc: 'Esc',
  enter: 'Enter', pageup: 'PageUp', pagedown: 'PageDown', home: 'Home', end: 'End', left: '←', right: '→', up: '↑', down: '↓',
}
function keycap(key: string) {
  return key.split('-').map(part => aliases[part] ?? part.toUpperCase()).join('+')
}

function group(scope: string, title: string, bindings: typeof keys.message | typeof keys.global) {
  return Object.entries(bindings).flatMap(([action, value]) => {
    if (typeof value !== 'string' && !Array.isArray(value)) return []
    return [{
      id: `${scope}.${action}`, scope, title, name: names[action] ?? action,
      keys: (Array.isArray(value) ? value : [value]).map(keycap),
    }]
  })
}
export const actions = [
  ...group('global', '全局', { ...keys.global, ...keys.desktop.global }),
  ...group('message', '会话', keys.message),
  ...group('message.idle', '空闲时', keys.desktop.message.idle),
  ...group('message.working', '处理时', keys.message.working),
]
export type Action = typeof actions[number]
export type Bindings = Record<string, string[]>
export const original: Bindings = Object.fromEntries(actions.map(row => [row.id, row.keys]))
export const voiceAction = 'global.toggle_voice'

export function matches(action: Action, bindings: Bindings, query: string) {
  return [action.name, action.title, action.id, ...bindings[action.id]].join(' ').toLowerCase().includes(query.trim().toLowerCase())
}

export function conflict(action: Action, keys: string[], bindings: Bindings) {
  if (new Set(keys).size !== keys.length) return '这个操作已绑定该快捷键。'
  for (const other of actions) {
    if (other.id === action.id) continue
    if (other.scope !== action.scope && other.scope.startsWith('message.') && action.scope.startsWith('message.')) continue
    const chord = keys.find(key => bindings[other.id].includes(key))
    if (chord) return `${chord} 已用于「${other.title} · ${other.name}」。请先移除原绑定。`
  }
}

export function record(event: KeyboardEvent) {
  const { key, ctrlKey: ctrl, shiftKey: shift, metaKey: meta, altKey: alt } = event
  if (event.repeat || event.isComposing || ['Control', 'Alt', 'Shift', 'Meta'].includes(key)) return
  const printable = [...key].length === 1 && !/\p{Cc}/u.test(key)
  const command = ctrl || meta || alt
  const reserved = (printable && (!command || (!alt && /^[acvxzy]$/i.test(key))))
    || ['Backspace', 'Delete', 'Insert', 'Tab'].includes(key)
    || (key.startsWith('Arrow') && !(alt && !ctrl && !meta && !shift))
    || (['Home', 'End'].includes(key) && (!command || shift))
    || (key === 'F4' && alt && !ctrl && !meta && !shift)
  const base = key === ' ' ? 'Space' : key === 'Escape' ? 'Esc' : printable ? key.replace(/[a-z]/, c => c.toUpperCase())
    : aliases[key.replace('Arrow', '').toLowerCase()] ?? (/^F([1-9]|1[0-2])$/.test(key) || reserved ? key : '')
  if (!base) return { error: `不支持该按键：${key}。` }
  const chord = [ctrl && 'Ctrl', alt && 'Alt', shift && 'Shift', meta && 'Super', base].filter(Boolean).join('+')
  if (reserved) return { error: `${chord} 是系统或文本编辑保留键，请换一个组合。` }
  return { chord }
}
