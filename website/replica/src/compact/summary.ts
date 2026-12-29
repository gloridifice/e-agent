import type { Call } from '../Activity'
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

export function shortName({ value }: Call, zh: boolean) {
  if (value.thinking) return zh ? '思考' : 'Thinking'
  if (value.trace) return value.label.slice(value.label.indexOf(' ') + 1)
  if (value.label.includes(protectedDetail)) return zh ? '已遮蔽' : 'Masked'
  const text = value.label.replace(/^(read|edit|bash|读取|编辑|运行) /i, '')
  if (/^cargo (test|check)\b/.test(text)) return text.split(' ').slice(0, 2).join(' ')
  if (text.startsWith('rg ')) return 'rg'
  return text.split(/[\\/]/).at(-1) || text
}

export function describe(calls: Call[], zh: boolean) {
  const kind = classify(calls[0])
  const n = calls.length
  const name = shortName(calls[0], zh)
  const plural = (word: string) => n + ' ' + word + (n === 1 ? '' : 's')
  switch (kind) {
    case 'view': return zh ? '查看 ' + n + ' 张截图' : plural('screenshot')
    case 'custom': return zh ? '调用 ' + n + ' 次' : plural('tool call')
    case 'thought': return zh ? '思考过程' : 'Reasoning'
    case 'image': return zh ? n + ' 张图片' : plural('image')
    case 'read':
      if (n === 1) return (zh ? '读取 ' : 'Read ') + name
      return n === new Set(calls.map(c => c.value.label)).size
        ? (zh ? '读取 ' + n + ' 个文件' : 'Read ' + plural('file'))
        : (zh ? '读取文件 ' + n + ' 次' : plural('file read'))
    case 'edit':
      if (n === 1) return (zh ? '编辑 ' : 'Edited ') + name
      return zh ? '编辑 ' + n + ' 次' : plural('edit')
    case 'search': return zh ? '搜索 ' + n + ' 次' : n + (n === 1 ? ' search' : ' searches')
    case 'test':
      if (n === 1) return zh ? '运行测试' : 'Run tests'
      return zh ? '运行 ' + n + ' 次测试' : plural('test run')
    case 'command': return zh ? '运行 ' + n + ' 条命令' : plural('command')
    case 'other': return zh ? n + ' 次调用' : plural('tool call')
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
