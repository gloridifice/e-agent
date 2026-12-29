import { useEffect, useState, type ReactNode } from 'react'
import { ChevronRight } from 'lucide-react'
import { promptLimit as limit, templates } from 'desktop:settings'
import { defaults, prompts, type Property } from './catalog'
import './prompts.css'

const encoder = new TextEncoder()
const fields = prompts.children.filter(row => row.control === 'prompt')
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
  const invalid = fields.find(field => problem(String(values[field.id])))
  const error = invalid && `${invalid.label}：${problem(String(values[invalid.id]))}`
  return { loaded, saved, saving: !!pending, save: () => setPending(snapshot(values)), dirty, error, discard, confirm }
}

export type PromptDraft = ReturnType<typeof usePrompts>

export function PromptFields({ rows, values, change, render, draft }: {
  draft: PromptDraft
  rows: Property[]; values: typeof defaults; change: (id: string, value: string) => void; render: (row: Property) => ReactNode
}) {
  const [open, toggle] = useState(false)
  const custom = rows.filter(row => row.control === 'prompt')
  const builtin = rows.filter(row => row.control !== 'prompt')
  return <>
    {!!custom.length && <div className="dependent-fields">
      <fieldset disabled={!values.inject} className="prompt-fields">
        {custom.map(({ id, label, help }) => {
          const text = String(values[id])
          const error = problem(text)
          return <label key={id}>
            <span className="prompt-label">{label}<small>{help}</small></span>
            <span className="prompt-input" data-invalid={!!error}>
              <textarea rows={3} aria-label={label} aria-invalid={!!error} spellCheck={false} value={text}
                placeholder={id === 'commonPrompt' ? '例如：用中文回答，保留代码原文。' : '例如：修改界面后，附上截图。'}
                onChange={e => change(id, e.target.value)} />
              <span className="byte-count">{encoder.encode(text).length} / {limit} 字节</span>
            </span>
          </label>
        })}
      </fieldset>
      <div className="prompt-actions">
        <button className="action" disabled={draft.saving || !draft.dirty || !!draft.error} onClick={draft.save}>
          {draft.saving ? '保存中…' : '保存'}
        </button>
        <span role="status" data-invalid={!!draft.error}>{draft.saving ? '' : draft.error || (draft.dirty ? '有未保存的更改' : '')}</span>
      </div>
    </div>}
    {!!builtin.length && <div className="dependent-fields">
      <fieldset className="builtin-fields" disabled={!values.inject}>{builtin.map(render)}</fieldset>
      <button className="prompt-disclosure" aria-expanded={open} onClick={() => toggle(!open)}>
        <ChevronRight />{open ? '收起原文' : '查看内置原文'}
      </button>
      {open && <div className="prompt-templates">
        <small>按 Agent 能力选择，以下为原文示例。</small>
        {templates.map(text => <pre key={text}>{text}</pre>)}
      </div>}
    </div>}
  </>
}
