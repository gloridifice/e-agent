import { useEffect, useState, type ReactNode } from 'react'
import { ChevronRight } from 'lucide-react'
import { promptLimit as limit, templates } from 'desktop:settings'
import { defaults, prompts, type Property } from './catalog'
import './prompts.css'

const encoder = new TextEncoder()
const fields = [prompts, ...prompts.children]
function snapshot(values: typeof defaults) {
  return Object.fromEntries(fields.map(({ id }) => [id, values[id]]))
}
function problem(text: string) {
  if (text.includes('\0')) return '不能包含空字符'
  if (encoder.encode(text).length > limit) return `超过 ${limit.toLocaleString('zh-CN')} 个 UTF-8 字节`
}

export function usePrompts(values: typeof defaults, visible: boolean) {
  const [saved, setSaved] = useState(() => snapshot(defaults))
  const [loaded, setLoaded] = useState(false)
  const [pending, setPending] = useState<typeof saved>()
  useEffect(() => {
    if (!visible || loaded) return
    const timer = setTimeout(() => setLoaded(true), 180)
    return () => clearTimeout(timer)
  }, [visible, loaded])
  useEffect(() => {
    if (!pending) return
    const timer = setTimeout(() => {
      setSaved(pending)
      setPending(undefined)
    }, 350)
    return () => clearTimeout(timer)
  }, [pending])
  const [discard, confirm] = useState(false)
  const dirty = fields.some(({ id }) => saved[id] !== values[id])
  const invalid = fields.find(field => field.control === 'prompt' && problem(String(values[field.id])))
  const error = invalid && `${invalid.label}：${problem(String(values[invalid.id]))}`
  return { loaded, saved, saving: !!pending, save: () => setPending(snapshot(values)), dirty, error, discard, confirm }
}

export function PromptFields({ rows, values, change, render }: {
  rows: Property[]; values: typeof defaults; change: (id: string, value: string) => void; render: (row: Property) => ReactNode
}) {
  const custom = rows.filter(row => row.control === 'prompt')
  const builtin = rows.filter(row => row.control !== 'prompt')
  return <>
    {!!custom.length && <div className="prompt-fields">
      <h3 className="group-heading">自定义提示词</h3>
      {custom.map(({ id, label, help }) => {
        const text = String(values[id])
        const error = problem(text)
        return <label key={id}>
          <span>{label}<small>{help}</small><span className="byte-count" data-invalid={!!error}>
            {error && `${error} · `}{encoder.encode(text).length} / {limit} 字节
          </span></span>
          <textarea rows={3} aria-label={label} aria-invalid={!!error} spellCheck={false} value={text}
            placeholder={id === 'commonPrompt' ? '例如：默认用中文回答，保留代码和命令原文。' : '例如：修改界面后，附上关键页面的截图。'}
            onChange={e => change(id, e.target.value)} />
        </label>
      })}
    </div>}
    {!!builtin.length && <div className="builtin-fields">
      <h3 className="group-heading">内置提示词</h3>
      {builtin.map(render)}
    </div>}
  </>
}

export function PromptActions({ draft }: { draft: ReturnType<typeof usePrompts> }) {
  const [open, toggle] = useState(false)
  return <div className="prompt-actions">
    <div>
      <button className="action" aria-expanded={open} onClick={() => toggle(!open)}>
        <ChevronRight />{open ? '收起原文' : '查看内置原文'}
      </button>
      <span role="status" data-invalid={!!draft.error}>{draft.saving ? '' : draft.error || (draft.dirty ? '有未保存的更改' : '已保存于本次预览')}</span>
      <button className="action primary" disabled={draft.saving || !draft.dirty || !!draft.error} onClick={draft.save}>
        {draft.saving ? '保存中…' : '保存'}
      </button>
    </div>
    {open && <div className="prompt-templates">
      <small>按 Agent 能力选择，以下为原文示例。</small>
      {templates.map(text => <pre key={text}>{text}</pre>)}
    </div>}
  </div>
}
