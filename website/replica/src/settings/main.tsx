import { Fragment, useEffect, useEffectEvent, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { ChevronDown, ChevronRight, Image, Mic, Search, Settings2, X, type LucideIcon } from 'lucide-react'
import { DesktopReplica } from '../DesktopReplica'
import { themeStyle, type Theme } from '../theme'
import { categories, defaults, pages, presets, promptPage, shortcuts, updates, voice, type Page, type Property } from './catalog'
import { languageNames, languages } from '../i18n'
import { Devices, devicePage } from './Devices'
import { RowTooltip } from './RowTooltip'
import { PropertyGroup, PropertyRow } from './Controls'
import { useLocalFonts } from './FontPicker'
import { AttachmentPreview, SentAttachments } from './AttachmentPreview'
import { WorkspacePreview } from './Previews'
import { actions, matches, voiceAction, type Bindings } from './bindings'
import { Shortcuts, useShortcuts } from './Shortcuts'
import { ModelLibrary } from './Voice'
import { usePrompts } from './Prompts'
import { Setup } from './Setup'
import { LayoutReset } from './WorkspaceControls'
import { Updates, useUpdates } from './Updates'
import './settings.css'
import './native.css'

type Hit = { page: Page; icon: LucideIcon; label: string; group?: string; shortcut?: string }

function search(term: string, keys: Bindings) {
  const hits: Hit[] = []
  const contains = (text: string) => text.toLowerCase().includes(term)
  for (const category of categories) for (const page of category.pages) {
    const icon = page.name === '附件' ? Image : category.icon
    if (contains(`${category.name} ${page.name}`)) hits.push({ page, icon, label: page.name })
    for (const row of page.rows) {
      const fields = [row, ...('children' in row ? row.children : [])]
      for (const field of fields) {
        const words = 'initial' in field ? [field.help, field.initial, ...field.options ?? []] : []
        if (field.id === 'theme') words.push(...Object.values(presets), '深色', '浅色')
        if (field.id === 'language') words.push('初始设置')
        if (field.id === 'alerts') words.push('声音', '提示音', '音量')
        if (contains([field.label, ...words].join(' '))) hits.push({ page, icon, label: field.label, group: row.id })
      }
    }
    if (page === shortcuts) for (const action of actions) {
      if (matches(action, keys, term)) hits.push({ page, icon, shortcut: action.id, label: `${action.title} · ${action.name}  ${keys[action.id].join(' / ')}` })
    }
  }
  return hits
}

function Preview() {
  const dialog = useRef<HTMLDialogElement>(null)
  const searchInput = useRef<HTMLInputElement>(null)
  const [open, setOpen] = useState(true)
  const [page, setPage] = useState(pages[0])
  const [hash, setHash] = useState(location.hash)
  const lan = devicePage(hash)
  useEffect(() => {
    function route() {
      setHash(location.hash)
      setOpen(true)
    }
    window.addEventListener('hashchange', route)
    return () => window.removeEventListener('hashchange', route)
  }, [])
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
  const rows = page.rows
  const prompts = usePrompts(values, open && !lan && page === promptPage)
  const results = term ? search(term, editor.active) : []
  const [cursor, setCursor] = useState(0)
  const language = languages.find(code => languageNames[code] === values.language) ?? 'zh-CN'
  const escape = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || dialog.current?.querySelector('dialog[open]')) return
    event.preventDefault()
    if (event.repeat) return
    if (lan) return dialog.current?.close()
    if (query) {
      setQuery('')
      searchInput.current?.focus()
    } else close()
  })
  useEffect(() => {
    if (!open) return
    dialog.current?.showModal()
    dialog.current?.focus({ preventScroll: true })
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [open])

  function show(hash: string) {
    history.replaceState(null, '', location.pathname + location.search + hash)
    setHash(hash)
    setOpen(true)
  }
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
  function openResult(hit: Hit) {
    navigate(hit.page, hit.shortcut)
    requestAnimationFrame(() => {
      const group = hit.group && dialog.current?.querySelector<HTMLElement>(`[data-group="${hit.group}"], [data-row="${hit.group}"]`)
      if (group instanceof HTMLDetailsElement) group.open = true
      if (group) group.scrollIntoView({ block: 'nearest' })
      dialog.current?.focus({ preventScroll: true })
    })
  }
  function close() {
    if (lan) return dialog.current?.close()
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
      <DesktopReplica resetLayoutRef={layoutReset} theme={theme} language={language}
        maskPreviews={!!values.mask} onMaskChange={v => change('mask', v)} onThemeChange={v => change('theme', v)}
        showKeyHints={!open && !!values.hints} galleryAttachments={<SentAttachments values={values} />}
        onOpenSettings={() => show('')} onOpenDevices={() => show('#connect')} />
    </WorkspacePreview>
    {open && !lan && !!values.hints && <div className="settings-hints" style={themeStyle(theme)}>
      设置 <kbd>↑↓</kbd> 切换页面 <kbd>←→</kbd> 帮助 <kbd>Esc</kbd> 关闭
    </div>}
    {open && <dialog className="settings-dialog native-settings" ref={dialog} onClose={() => setOpen(false)} aria-label={lan ? '局域网' : '设置'}
      style={themeStyle(theme)} data-theme={theme} data-static={reduced} data-page={lan ?? (term ? 'search' : page === pages[0] ? 'general' : page.name)}
      data-hints={!lan && !!values.hints}
      onMouseDown={e => {
        if (e.target !== e.currentTarget) return
        const b = e.currentTarget.getBoundingClientRect()
        if (e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom) close()
      }}
      onCancel={e => { e.preventDefault(); if (query) setQuery(''); else close() }}
      onKeyDown={e => {
        if (lan || e.nativeEvent.isComposing || e.altKey || e.ctrlKey || e.metaKey) return
        if (term && e.target === searchInput.current && results.length) {
          if (e.key === 'Enter') { e.preventDefault(); openResult(results[cursor] ?? results[0]); return }
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault()
            const next = (cursor + (e.key === 'ArrowDown' ? 1 : -1) + results.length) % results.length
            setCursor(next)
            dialog.current?.querySelectorAll('.search-hit')[next]?.scrollIntoView({ block: 'nearest' })
          }
        }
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
      <RowTooltip owner={dialog} />
      {lan ? <Devices page={lan} request={hash === '#request'} navigate={next => show('#' + next)} close={close} /> : <>
      <aside>
        <h1>设置</h1>
        <label className="filter"><Search /><input ref={searchInput} type="search" aria-label="搜索设置" placeholder="搜索设置"
          value={query} onChange={e => { setSetup(undefined); prompts.confirm(false); setCursor(0); setQuery(e.target.value) }} /></label>
        <nav aria-label="设置分类">{categories.map(category => {
          const active = !term && category.pages.includes(page)
          const nested = category.pages.length > 1
          const open = nested && active && expanded
          return <div key={category.name}>
            <button aria-label={category.name} title={category.name} aria-current={active && !open} aria-expanded={nested ? open : undefined}
              onClick={() => nested && active ? setExpanded(!expanded) : navigate(category.pages[0])}>
              <category.icon />{category.name}{nested && (open ? <ChevronDown /> : <ChevronRight />)}
            </button>
            {open && category.pages.map(sub => <button key={sub.name} className="sub" aria-label={sub.name} title={sub.name} aria-current={page === sub}
              onClick={() => navigate(sub)}>{sub.name === '附件' ? <Image /> : <category.icon />}{sub.name}</button>)}
          </div>
        })}</nav>
      </aside>
      <main>
        <header>
          <div className="title">
            <h2>{setup ? '初始设置' : term ? '搜索结果' : page.name}</h2>
            {!setup && !term && page === pages[0] && <button className="setup-button" disabled={prompts.saving} onClick={() => prompts.dirty ? close() : setSetup(values)}>
              <Settings2 />初始设置
            </button>}
            <button className="close" disabled={prompts.saving} aria-label="关闭设置" title="关闭设置 (Esc)" onClick={close}><X /></button>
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
        </div> : term ? <section key={term}>
          {results.map((hit, index) => <button className="property search-hit" key={index} aria-current={index === cursor} onClick={() => openResult(hit)}>
            <hit.icon /><span>{hit.label}{hit.label !== hit.page.name && <small>{hit.page.name}</small>}</span><ChevronRight />
          </button>)}
          {!results.length && <p>未找到匹配的设置</p>}
        </section> : page === shortcuts ? <Shortcuts editor={editor} /> : <section key={page.name}>
          {rows.map(row => {
            if (row.id === 'inject' && 'initial' in row) return prompts.loaded ? <fieldset key={row.id} className="prompt-editor" disabled={prompts.saving} aria-busy={prompts.saving}>
              <PropertyRow row={row} values={values} change={change} promptDraft={prompts} />
            </fieldset> : <p key={row.id} role="status">正在读取…</p>
            if (row.id === 'updates' && 'children' in row) return <Updates key={row.id} fields={row.children} update={update}
              guardRestart={prompts.dirty || prompts.saving ? close : undefined} />
            if (row.id === 'layoutReset') return <LayoutReset key={row.id} reset={() => layoutReset.current?.()} />
            if (row.id === 'dictationKey') return <div key={row.id} className="property" tabIndex={0} aria-description={'help' in row ? row.help : undefined}>
              <Mic /><strong>{row.label}</strong>
              <button className="action" onClick={() => navigate(shortcuts, 'toggle_voice')}>
                编辑快捷键 <kbd>{editor.active[voiceAction].join(' / ') || '已禁用'}</kbd><ChevronRight />
              </button>
            </div>
            return <Fragment key={row.id}>
              {row.id === 'permission' && <h3 className="group-heading">权限与通知</h3>}
              {page === voice && row.id === 'holdSpace' && <h3 className="group-heading">听写</h3>}
              {'initial' in row
                ? <PropertyRow row={row} values={values} change={change} systemMotion={systemMotion} />
                : <PropertyGroup group={row} fonts={fonts} values={values} change={change} reset={reset} />}
            </Fragment>
          })}
          {rows.some(row => ['rotate', 'badges', 'thumbnails'].includes(row.id)) && <AttachmentPreview values={values} />}
        </section>}
      </main>
      </>}
    </dialog>}
  </>
}

createRoot(document.getElementById('root')!).render(<ModelLibrary><Preview /></ModelLibrary>)
