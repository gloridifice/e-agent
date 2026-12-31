import type { Call } from '../Activity'
import type { Translate } from '../i18n'
import { protectedDetail } from '../simulation'

type Kind = 'thought' | 'image' | 'read' | 'edit' | 'search' | 'test' | 'command' | 'other' | 'view' | 'custom'

export function classify({ value }: Call): Kind {
  if (value.trace) return value.trace.operation === 'read' ? 'view' : value.trace.operation
  if (value.thinking) return 'thought'
  if (value.image) return 'image'
  if (/^(read|读取) /i.test(value.label)) return 'read'
  if (/^(edit|编辑) /i.test(value.label)) return 'edit'
  if (/^(bash|运行) rg /i.test(value.label)) return 'search'
  if (/^(bash|运行) cargo test\b/i.test(value.label)) return 'test'
  if (/^(bash|运行) /i.test(value.label)) return 'command'
  return 'other'
}

export function shortName({ value }: Call, t: Translate) {
  if (value.thinking) return t('thinking')
  if (value.trace) return value.label.slice(value.label.indexOf(' ') + 1)
  if (value.label.includes(protectedDetail)) return t.copy('已遮蔽', 'Masked')
  const text = value.label.replace(/^(read|edit|bash|读取|编辑|运行) /i, '')
  if (/^cargo (test|check)\b/.test(text)) return text.split(' ').slice(0, 2).join(' ')
  if (text.startsWith('rg ')) return 'rg'
  return text.split(/[\\/]/).at(-1) || text
}

export function describe(calls: Call[], t: Translate) {
  const kind = classify(calls[0])
  const n = calls.length
  const name = shortName(calls[0], t)
  const count = (zh: string, one: string, many = one) => t.copy(zh, n === 1 ? one : many, { n })
  switch (kind) {
    case 'view': return count('查看 {n} 张截图', '{n} screenshot', '{n} screenshots')
    case 'custom':
    case 'other': return count('调用 {n} 次', '{n} tool call', '{n} tool calls')
    case 'thought': return t.copy('思考过程', 'Reasoning')
    case 'image': return count('{n} 张图片', '{n} image', '{n} images')
    case 'read':
      if (n === 1) return t.copy('读取 {name}', 'Read {name}', { name })
      return n === new Set(calls.map(c => c.value.label)).size
        ? count('读取 {n} 个文件', 'Read {n} files')
        : count('读取文件 {n} 次', '{n} file reads')
    case 'edit':
      return n === 1 ? t.copy('编辑 {name}', 'Edited {name}', { name }) : count('编辑 {n} 次', '{n} edits')
    case 'search': return count('搜索 {n} 次', '{n} search', '{n} searches')
    case 'test': return n === 1 ? t.copy('运行测试', 'Run tests') : count('运行 {n} 次测试', '{n} test runs')
    case 'command': return count('运行 {n} 条命令', '{n} command', '{n} commands')
  }
}

export function timeline(calls: Call[]) {
  const steps: { kind: Kind; entries: Call[]; failures: number }[] = []
  for (const call of calls) {
    const kind = classify(call)
    const last = steps.at(-1)
    const failed = call.value.trace?.failed ? 1 : 0
    if (last?.kind === kind) {
      last.entries.push(call)
      last.failures += failed
    } else {
      steps.push({ kind, entries: [call], failures: failed })
    }
  }
  return steps
}

export function editStats(entries: Call[]) {
  const lines = entries.flatMap(c => c.value.detail.split('\n'))
  const added = lines.filter(l => l.startsWith('+') && !l.startsWith('+++')).length
  const removed = lines.filter(l => l.startsWith('-') && !l.startsWith('---')).length
  return { added, removed }
}
