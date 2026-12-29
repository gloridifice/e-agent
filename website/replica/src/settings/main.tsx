import { Fragment, useEffect, useEffectEvent, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { ChevronDown, ChevronRight, Keyboard, Mic, RotateCcw, Search, Settings2, X } from 'lucide-react'
import { DesktopReplica } from '../DesktopReplica'
import { themeStyle, type Theme } from '../theme'
import { categories, changedKeys, defaults, display, pages, presets, promptPage, properties, shortcuts, updates, voice, type Page, type Property } from './catalog'
import { PropertyGroup, PropertyRow } from './Controls'
import { useLocalFonts } from './FontPicker'
import { AttachmentPreview, SentAttachments } from './AttachmentPreview'
import { WorkspacePreview } from './Previews'
import { actions, matches, voiceAction } from './bindings'
import { Shortcuts, useShortcuts } from './Shortcuts'
import { ModelLibrary } from './Voice'
import { PromptActions, usePrompts } from './Prompts'
import { Setup } from './Setup'
import { LayoutReset } from './WorkspaceControls'
import { Updates, useUpdates } from './Updates'
import './settings.css'

function search(term: string): Page['rows'] {
  function matches(row: Property) {
    const options = row.control === 'themes' ? [...Object.values(presets), '深色', '浅色'] : row.options ?? []
    if (row.control === 'prompt') options.push('自定义提示词')
    return [row.label, row.help, row.initial, ...options].join(' ').toLowerCase().includes(term)
  }
  const results: Page['rows'] = []
  for (const category of categories) for (const page of category.pages) {
    const wholePage = `${category.name} ${page.name}`.toLowerCase().includes(term)
    for (const row of page.rows) {
      const match = 'initial' in row ? matches(row) : row.label.toLowerCase().includes(term)
      if (wholePage || match) results.push(row)
      else if ('children' in row) {
        const children = row.children.filter(matches)
        if (children.length) results.push({ ...row, children })
      }
    }
  }
  return results
}

function Preview() {
  const dialog = useRef<HTMLDialogElement>(null)
  const searchInput = useRef<HTMLInputElement>(null)
  const [open, setOpen] = useState(true)
  const [page, setPage] = useState(display)
  const [expanded, setExpanded] = useState(true)
  const [query, setQuery] = useState('')
  const [values, setValues] = useState(defaults)
  const [setup, setSetup] = useState<typeof defaults>()
  const layoutReset = useRef<() => void>(null)
  const [systemMotion, setSystemMotion] = useState(() => matchMedia('(prefers-reduced-motion: reduce)').matches)
  useEffect(() => {
    const media = matchMedia('(prefers-reduced-motion: reduce)')
    const sync = () => setSystemMotion(media.matches)
    media.addEventListener('change', sync)
    return () => media.removeEventListener('change', sync)
  }, [])
  const fonts = useLocalFonts()
  const editor = useShortcuts()
  const update = useUpdates()
  const theme = (setup ?? values).theme as Theme
  const reduced = systemMotion || !!values.motion
  const term = query.trim().toLowerCase()
  const rows = term ? search(term) : page.rows
  const hasPrompts = rows.some(row => row.id === 'inject')
  const prompts = usePrompts(values, open && hasPrompts)
  const keyResults = term ? actions.filter(action => shortcuts.name.includes(term) || matches(action, editor.active, term)) : []
  const leaves = properties(rows)
  const changed = changedKeys(leaves, values)
  const parent = categories.find(c => c.pages.length > 1 && c.pages.includes(page))
  const escape = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return
    event.preventDefault()
    if (event.repeat) return
    if (query) {
      setQuery('')
      searchInput.current?.focus()
    } else close()
  })
  useEffect(() => {
    if (!open) return
    dialog.current?.showModal()
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [open])

  function change(id: string, value: Property['initial']) {
    setValues(previous => ({ ...previous, [id]: value }))
  }
  function navigate(next: Page, action = '') {
    setSetup(undefined)
    prompts.confirm(false)
    if (next === shortcuts) editor.filter(action)
    setQuery('')
    setPage(next)
    setExpanded(true)
  }
  function close() {
    if (prompts.saving) return
    if (setup) return setSetup(undefined)
    if (!prompts.dirty) return dialog.current?.close()
    navigate(promptPage)
    prompts.confirm(!prompts.discard)
  }
  function reset(keys: string[]) {
    const next = { ...values }
    for (const key of keys) next[key] = defaults[key]
    setValues(next)
    if (term) searchInput.current?.focus()
  }

  return <>
    <WorkspacePreview values={values} reduced={reduced}>
      <DesktopReplica resetLayoutRef={layoutReset} theme={theme} language={values.language === 'English' ? 'en' : 'zh-CN'}
        maskPreviews={!!values.mask} onMaskChange={v => change('mask', v)} onThemeChange={v => change('theme', v)}
        showKeyHints={!!values.hints} galleryAttachments={<SentAttachments values={values} />}
        onOpenSettings={() => setOpen(true)} />
    </WorkspacePreview>
    {open && <dialog ref={dialog} onClose={() => setOpen(false)} aria-label="设置" style={themeStyle(theme)} data-theme={theme} data-static={reduced}
      onCancel={e => { e.preventDefault(); if (query) setQuery(''); else close() }}
      onKeyDown={e => {
        if (e.nativeEvent.isComposing || e.altKey || e.ctrlKey || e.metaKey) return
        if (setup || term || e.target instanceof HTMLSelectElement || e.target instanceof HTMLTextAreaElement || (e.target instanceof HTMLInputElement && e.target.type !== 'search')) return
        if (e.key === 'Enter' && page === updates && (e.target as Element).matches('nav [aria-current=true], dialog, .filter input')) {
          e.preventDefault()
          if (!e.repeat) update.primary.current?.click()
          return
        }
        if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
        e.preventDefault()
        const step = e.key === 'ArrowDown' ? 1 : -1
        navigate(pages[(pages.indexOf(page) + step + pages.length) % pages.length])
        requestAnimationFrame(() => dialog.current?.querySelector('nav [aria-current=true]')?.scrollIntoView({ block: 'nearest' }))
      }}>
      <aside>
        <h1>设置</h1>
        <label className="filter"><Search /><input ref={searchInput} type="search" aria-label="搜索设置" placeholder="搜索设置"
          value={query} onChange={e => { setSetup(undefined); prompts.confirm(false); setQuery(e.target.value) }} /></label>
        <nav aria-label="设置分类">{categories.map(category => {
          const active = !term && category.pages.includes(page)
          const nested = category.pages.length > 1
          const open = nested && active && expanded
          return <div key={category.name}>
            <button aria-current={active && !open} aria-expanded={nested ? open : undefined}
              onClick={() => nested && active ? setExpanded(!expanded) : navigate(category.pages[0])}>
              <category.icon />{category.name}{nested && (open ? <ChevronDown /> : <ChevronRight />)}
            </button>
            {open && category.pages.map(sub => <button key={sub.name} className="sub" aria-current={page === sub}
              onClick={() => navigate(sub)}>{sub.name}</button>)}
          </div>
        })}</nav>
        {values.hints && <footer><kbd>↑ ↓</kbd> 切换页面 <kbd>Esc</kbd> 关闭</footer>}
      </aside>
      <main>
        <header>
          <div className="trail">{setup ? page.name : !term && parent ? parent.name : '设置'}<ChevronRight /></div>
          <div className="title">
            <h2>{setup ? '初始设置' : term ? `搜索结果（${leaves.length + keyResults.length}）` : page.name}</h2>
            {!setup && !term && page === pages[0] && <button className="setup-button" disabled={prompts.saving} onClick={() => prompts.dirty ? close() : setSetup(values)}>
              <Settings2 />初始设置
            </button>}
            {!!changed.length && !prompts.discard && !setup && <button className="reset" disabled={hasPrompts && prompts.saving} onClick={() => reset(changed)} title="还原当前列表中的更改"
              aria-label={`还原 ${changed.length} 项更改`}>
              <span>已更改 {changed.length} 项</span><span><RotateCcw />还原 {changed.length} 项</span>
            </button>}
          </div>
        </header>
        {setup ? <Setup draft={setup} update={setSetup} cancel={() => setSetup(undefined)} save={() => {
          setValues(setup)
          setSetup(undefined)
        }} /> : prompts.discard ? <div className="discard-prompts" role="alert">
          <strong>放弃未保存的提示词修改？</strong>
          <button className="action" autoFocus onClick={() => prompts.confirm(false)}>继续编辑</button>
          <button className="action danger" onClick={() => {
            setValues({ ...values, ...prompts.saved })
            prompts.confirm(false)
            dialog.current?.close()
          }}>放弃修改</button>
        </div> : page === shortcuts && !term ? <Shortcuts editor={editor} /> : <section key={page.name + term}>
          {rows.map(row => {
            if (row.id === 'inject' && 'initial' in row) return prompts.loaded ? <Fragment key={row.id}>
              <fieldset className="prompt-editor" disabled={prompts.saving} aria-busy={prompts.saving}>
                <PropertyRow row={row} values={values} change={change} searching={!!term} />
              </fieldset>
              <PromptActions draft={prompts} />
            </Fragment> : <p key={row.id} role="status">正在读取…</p>
            if (row.id === 'updates' && 'children' in row) return <Updates key={row.id} fields={row.children} update={update}
              guardRestart={prompts.dirty || prompts.saving ? close : undefined} />
            if (row.id === 'layoutReset') return <LayoutReset key={row.id} reset={() => layoutReset.current?.()} />
            if (row.id === 'dictationKey') return <div key={row.id} className="property">
              <Mic /><span><strong>{row.label}</strong>{'help' in row && <small>{row.help}</small>}</span>
              <button className="action" onClick={() => navigate(shortcuts, 'toggle_voice')}>
                编辑快捷键 <kbd>{editor.active[voiceAction].join(' / ') || '已禁用'}</kbd><ChevronRight />
              </button>
            </div>
            return <Fragment key={row.id}>
              {page === voice && !term && row.id === 'holdSpace' && <h3 className="group-heading">听写</h3>}
              {'initial' in row
                ? <PropertyRow row={row} values={values} change={change} searching={!!term} systemMotion={systemMotion} />
                : <PropertyGroup group={row} fonts={fonts} values={values} change={change} reset={reset} searching={!!term} />}
            </Fragment>
          })}
          {rows.some(row => ['rotate', 'badges', 'thumbnails'].includes(row.id)) && <AttachmentPreview values={values} />}
          {!!keyResults.length && <h3 className="group-heading">键盘快捷键</h3>}
          {keyResults.map(action => <button key={action.id} className="property key-link" onClick={() => navigate(shortcuts, action.id)}>
            <Keyboard />{action.title} · {action.name}<kbd>{editor.active[action.id].join(' / ') || '已禁用'}</kbd><ChevronRight />
          </button>)}
          {!rows.length && !keyResults.length && <p>试试搜索「附件」或「快捷键」。</p>}
        </section>}
      </main>
      <button className="close" disabled={prompts.saving} aria-label="关闭设置" title="关闭设置 (Esc)" onClick={close}><X /></button>
    </dialog>}
  </>
}

createRoot(document.getElementById('root')!).render(<ModelLibrary><Preview /></ModelLibrary>)
