import { useEffect, useRef, useState } from 'react'
import { Ban, Ellipsis, Keyboard, Plus, RefreshCw, RotateCcw, Search, X } from 'lucide-react'
import { actions, conflict, matches, original, record, type Action } from './bindings'
import './shortcuts.css'

export function useShortcuts() {
  const [active, apply] = useState(original)
  const [draft, stage] = useState(original)
  const [query, filter] = useState('')
  const [pending, setPending] = useState<typeof original>()
  useEffect(() => {
    if (!pending) return
    const timer = setTimeout(() => {
      apply(pending)
      setPending(undefined)
    }, 350)
    return () => clearTimeout(timer)
  }, [pending])
  return { active, draft, stage, query, filter, saving: !!pending, save: () => setPending(draft) }
}

type Capture = { action: Action; index: number }

export function Shortcuts({ editor }: { editor: ReturnType<typeof useShortcuts> }) {
  const { active, draft, stage, query, filter, saving, save } = editor
  const trigger = useRef<HTMLButtonElement | null>(null)
  const [error, setError] = useState('')
  const [capture, setCapture] = useState<Capture>()
  const [menu, setMenu] = useState<{ id: string; above: boolean }>()
  const list = useRef<HTMLDivElement>(null)
  const exact = actions.find(action => action.id === query.trim().toLowerCase())
  const rows = exact ? [exact] : actions.filter(action => matches(action, draft, query))
  const changed = (action: Action) => draft[action.id].join(' ') !== active[action.id].join(' ')
  const dirty = actions.some(changed)
  function restoreFocus() {
    const button = trigger.current
    requestAnimationFrame(() => {
      if (button?.isConnected) button.focus()
      else list.current?.focus()
    })
  }
  function update(action: Action, keys: string[]) {
    if (menu) restoreFocus()
    setMenu(undefined)
    const problem = conflict(action, keys, draft)
    setError(problem ?? '')
    if (!problem) stage({ ...draft, [action.id]: keys })
  }
  function discard() {
    stage(active)
    setError('')
  }
  function start(action: Action, index: number) {
    trigger.current = document.activeElement as HTMLButtonElement
    setError('')
    setCapture({ action, index })
  }
  return <div className="key-editor">
    <div className="key-tools">
      <label className="filter"><Search /><input type="search" placeholder="搜索操作或快捷键" aria-label="搜索操作或快捷键"
        value={query} onChange={e => filter(e.target.value)} onKeyDown={e => {
          if (e.key === 'Escape' && query) { e.preventDefault(); filter('') }
          if (e.key !== 'Escape' || query) e.stopPropagation()
        }} /></label>
      <button title="重新加载" aria-label="重新加载" disabled={saving} onClick={discard}><RefreshCw /></button>
    </div>
    <div className="key-list" ref={list} key={query} tabIndex={-1} inert={saving}>
      {!rows.length && <p>未找到匹配的操作</p>}
      {rows.map((action, i) => {
        const { id, name, title } = action
        const keys = draft[id]
        const open = menu?.id === id
        return <div key={id}>
          {rows[i - 1]?.scope !== action.scope && <h3 className="group-heading">{title}</h3>}
          <div className="key-row" data-changed={changed(action)} role="group" aria-label={name}>
            <span>{name}</span>
            <div className="keycaps">
              {!keys.length && <span>已禁用</span>}
              {keys.map((key, index) => <button key={key} title="点击替换快捷键" onClick={() => start(action, index)}><kbd>{key}</kbd></button>)}
            </div>
            <div className="key-actions" onBlur={e => {
              if (!e.currentTarget.contains(e.relatedTarget)) setMenu(undefined)
            }} onKeyDown={e => {
              if (!open) return
              const items = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role=menuitem]')]
              if (e.key === 'Escape') {
                e.preventDefault(); setMenu(undefined); restoreFocus()
              } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
                e.preventDefault()
                const next = items.indexOf(e.target as HTMLButtonElement) + (e.key === 'ArrowUp' ? -1 : 1)
                items[(next + items.length) % items.length].focus()
              }
              e.stopPropagation()
            }}>
              <button title="添加快捷键" aria-label="添加快捷键" onClick={() => start(action, keys.length)}><Plus /></button>
              <button title="更多操作" aria-label="更多操作" aria-expanded={open} onClick={e => {
                trigger.current = e.currentTarget
                const remaining = list.current!.getBoundingClientRect().bottom - e.currentTarget.getBoundingClientRect().bottom
                setMenu(open ? undefined : { id, above: remaining < (keys.length + 2) * 40 + 16 })
              }}><Ellipsis /></button>
              {open && <div className="key-menu" role="menu" data-above={menu.above}>
                <button role="menuitem" autoFocus onClick={() => update(action, action.keys)}><RotateCcw />重置</button>
                <button role="menuitem" onClick={() => update(action, [])}><Ban />禁用</button>
                {keys.map((key, index) => <button role="menuitem" key={key} onClick={() => update(action, keys.filter((_, j) => index !== j))}>
                  <X />移除快捷键<kbd>{key}</kbd>
                </button>)}
              </div>}
            </div>
          </div>
        </div>
      })}
    </div>
    <div className="key-save">
      <span role="status" data-dirty={dirty}>{saving ? '正在保存…' : dirty ? '有未保存的更改' : '已应用'}</span>
      {error && <span role="alert">{error}</span>}
      {dirty && <button className="action" disabled={saving} onClick={discard}>放弃更改</button>}
      <button className="action primary" disabled={!dirty || saving} onClick={() => { save(); setError('') }}>保存更改</button>
    </div>
    {capture && <div className="record-shade" onMouseDown={e => e.preventDefault()} onBlur={() => setCapture(undefined)} onKeyDown={e => {
      e.preventDefault(); e.stopPropagation()
      const result = record(e.nativeEvent)
      if (!result) return
      setCapture(undefined)
      restoreFocus()
      if (result.error) { setError(`${capture.action.name}：${result.error}`); return }
      const keys = [...draft[capture.action.id]]
      keys[capture.index] = result.chord!
      update(capture.action, keys)
    }}>
      <div role="dialog" aria-label="录入快捷键">
        <strong><Keyboard />{capture.action.name}</strong>
        <p>请按下组合键。Esc 也会被录入。</p>
        <button className="action" autoFocus onClick={() => { setCapture(undefined); restoreFocus() }}>取消录入</button>
      </div>
    </div>}
  </div>
}
