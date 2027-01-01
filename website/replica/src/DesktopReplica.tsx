import {
  useCallback,
  useImperativeHandle,
  useRef,
  type Ref,
  useEffect,
  useLayoutEffect,
  useState,
  useReducer,
  useMemo,
  type MouseEvent,
  type Dispatch,
  type ReactNode,
} from 'react'
import {
  Check,
  ChevronDown,
  Ellipsis,
  Folder,
  Globe,
  Minus,
  PanelLeft,
  PanelRight,
  Plus,
  Search,
  Settings,
  Square,
  X,
} from 'lucide-react'
import { themeStyle, type Theme } from './theme'
import logo from '../../../readme/logo.png'
import { initial, localizedRows, update, models, type Action, type Agent, type Fixture, type Session } from './simulation'
import { languages, languageNames, translate, type Language } from './i18n'
import { Palette } from './RichText'
import { AgentIcon, Divider, Locale, Menu, Status, useWidth, type Anchor, type ContextAnchor, type Popup } from './controls'
import { SessionRow } from './SessionRow'
import { Conversation, type ConversationProps } from './Conversation'
import './desktop.css'

export { themeStyle }

export interface ReplicaProps extends Pick<ConversationProps, 'galleryAttachments' | 'showKeyHints'> {
  theme: Theme
  language: Language
  onThemeChange: (theme: Theme) => void
  onLanguageChange?: (language: Language) => void
  maskPreviews: boolean
  onMaskChange: (enabled: boolean) => void
  onOpenSettings?: () => void
  onOpenDevices?: () => void
  resetLayoutRef?: Ref<() => void>
  showDiff?: boolean
  initialTabs?: string[]
  samples?: Fixture[]
  toolbar?: (current: Session | undefined, change: (patch: Partial<Session>) => void) => ReactNode
  launch?: { session?: string; image?: string }
}

export function DesktopReplica(props: ReplicaProps) {
  const { language, showDiff = false, initialTabs, samples } = props
  const [state, dispatch] = useReducer(update, { language, showDiff, initialTabs, samples }, initial)
  const examples = useMemo(() => samples && Object.fromEntries(samples.map((s) => [s.id, s])), [samples])
  const rows = useMemo(() => localizedRows(state.rows, language, examples), [state.rows, language, examples])
  return <DesktopWindow {...props} {...state} rows={rows} dispatch={dispatch} />
}

export interface BotView {
  icon: ReactNode
  row: (selected: boolean, open: () => void, contextMenu: (event: MouseEvent<HTMLElement>) => void) => ReactNode
  chat: (props: ConversationProps, open: (id: string) => void) => ReactNode
}

type TreeMenu = ContextAnchor & { cwd: string; botRow: boolean }

interface WindowProps extends ReplicaProps {
  tabs: string[]
  active: string
  rows: Session[]
  dispatch: Dispatch<Action>
  bots?: {
    projects: Map<string, string | undefined>
    views: Map<string, BotView>
    profile: (id: string) => void
    settings: () => void
    create: (cwd: string) => void
    overlay: ReactNode
    pending: boolean
  }
}

export function DesktopWindow({
  theme, language: lang, onLanguageChange: setLang, onThemeChange: setTheme, maskPreviews,
  onMaskChange, onOpenSettings, onOpenDevices, resetLayoutRef, galleryAttachments, showKeyHints, launch, tabs, active, rows, dispatch, bots, toolbar,
}: WindowProps) {
  const t = useMemo(() => translate(lang), [lang])
  const current = rows.find((s) => s.id === active)
  const [query, setQuery] = useState('')
  const [searching, setSearching] = useState(false)
  const [collapsed, setCollapsed] = useState<string[]>([])
  const [sidebar, setSidebar] = useState<boolean>()
  const [sideWidth, setSideWidth] = useState<number>()
  const [popup, setPopup] = useState<Anchor | TreeMenu>()
  const [provider, setProvider] = useState<Agent>('codex')
  const [zoom, setZoom] = useState<string>()
  const [scale, setScale] = useState(1)
  const [full, setFull] = useState(false)
  const search = useRef<HTMLInputElement>(null),
    root = useRef<HTMLDivElement>(null)
  const width = useWidth(root)
  const compact = width < 700
  useLayoutEffect(() => setSidebar(undefined), [compact])
  const show = sidebar ?? !compact
  const side = Math.min(
    Math.max(188, sideWidth ?? Math.max(236, (width - 24) * 0.186)),
    compact ? Math.min(width - 14, 300) : width - 380,
  )
  const scrolls = useRef(new Map<string, number>())
  const pending = bots?.pending || rows.some((s) => s.pending)
  useEffect(() => {
    if (!pending) return
    const timer = setInterval(() => dispatch({ type: 'tick', time: new Date().toTimeString().slice(0, 5) }), 330)
    return () => clearInterval(timer)
  }, [pending, dispatch])
  useLayoutEffect(() => {
    const tab = root.current?.querySelector<HTMLElement>('.tab.selected')
    const tree = root.current?.querySelector<HTMLElement>('.tree')
    const selected = tree?.querySelector<HTMLElement>('.session.selected')
    if (tab && tab.parentElement) {
      const strip = tab.parentElement,
        dx = tab.getBoundingClientRect().left - strip.getBoundingClientRect().left
      strip.scrollLeft += dx < 0 ? dx : Math.max(0, dx + tab.offsetWidth - strip.clientWidth)
    }
    if (tree && selected && !query) {
      const dy = selected.getBoundingClientRect().top - tree.getBoundingClientRect().top
      tree.scrollTop += dy < 0 ? dy : Math.max(0, dy + selected.offsetHeight - tree.clientHeight)
    }
  }, [active, show, query, width, lang])
  const dismiss = useCallback(() => setPopup(undefined), [])
  useLayoutEffect(() => {
    if (!zoom && !popup) return
    const parent = root.current!
    return () => {
      if (document.activeElement === document.body) parent.focus({ preventScroll: true })
    }
  }, [popup, zoom])
  const change = (patch: Partial<Session>) => dispatch({ type: 'change', id: active, patch })
  function resetLayout() {
    setSidebar(undefined)
    setSideWidth(undefined)
    setFull(false)
    if (current) change({ hidden: false, fraction: undefined })
  }
  useImperativeHandle(resetLayoutRef, () => resetLayout)
  function open(id: string) {
    dispatch({ type: 'open', id })
    setFull(false)
    dismiss()
    if (compact) setSidebar(false)
    const project = rows.find((s) => s.id === id)?.cwd
    setCollapsed((old) => old.filter((p) => p !== project))
  }
  useLayoutEffect(() => {
    if (!launch?.session) return
    const row = rows.find((s) => s.id === launch.session)
    const project = bots && [...bots.projects].find(([, id]) => id === launch.session)?.[0]
    if (project) {
      revealProject(project)
      open(launch.session)
      dispatch({ type: 'change', id: launch.session, patch: { hidden: false } })
      return
    }
    if (!row) return
    setQuery('')
    setScale(1)
    setZoom(launch.image)
    open(row.id)
    const diff = row.items.findIndex((item) => 'Tool' in item && item.Tool.detail.startsWith('diff --git'))
    if (diff >= 0) {
      dispatch({ type: 'change', id: row.id, patch: { preview: diff, hidden: false } })
      setFull(true)
    }
  }, [launch])
  const close = (id: string, settle = false) => {
    dispatch({ type: settle ? 'settle' : 'close', id })
    setFull(false)
    dismiss()
  }
  const revealProject = (cwd: string) => {
    setQuery('')
    setCollapsed((old) => old.filter((p) => p !== cwd))
    setFull(false)
    if (compact) setSidebar(false)
  }
  const create = (cwd = current?.cwd ?? '') => {
    revealProject(cwd)
    dispatch({ type: 'new', cwd, now: Date.now() })
  }
  const focusSearch = () => {
    setSidebar(true)
    setSearching(true)
    requestAnimationFrame(() => search.current?.focus())
  }
  const toggleSide = () => setSidebar(!show)
  const togglePreview = () => {
    if (current) {
      const dockWidth = root.current?.querySelector('.body')?.clientWidth ?? 0
      if (dockWidth < 520) {
        change({ hidden: full })
        setFull(!full)
      } else {
        change({ hidden: !current.hidden })
        setFull(false)
      }
    }
  }
  const menu = (name: Popup) => (event: MouseEvent<HTMLElement>) => {
    if (name === 'model') setProvider(current?.agent ?? 'codex')
    setPopup(popup?.name === name ? undefined : { name, button: event.currentTarget })
  }
  const treeMenu = (cwd: string, botRow = false) => (event: MouseEvent<HTMLElement>) => {
    event.preventDefault()
    const button = (event.target as Element).closest('button') ?? event.currentTarget.querySelector('button')!
    setPopup({ name: 'context', button, x: event.clientX, y: event.clientY, cwd, botRow })
  }
  function action(label: string, run: () => void, hint = '', checked = false, key = label) {
    return (
      <button
        key={key}
        onClick={() => {
          dismiss()
          run()
        }}
      >
        <span>{label}</span>
        {checked ? <Check /> : hint && <kbd>{hint}</kbd>}
      </button>
    )
  }
  const menus = {
    settings: t('settings'),
    file: t('file'),
    edit: t('edit'),
    view: t('view'),
    help: t('help'),
  }
  const providers = Object.keys(models) as Agent[]
  function options(anchor: Anchor | TreeMenu) {
    switch (anchor.name) {
      case 'context': {
        if (!bots) return
        const { cwd, botRow } = anchor
        const id = bots.projects.get(cwd)
        return (
          <>
            {botRow && id ? (
              <>
                {action(t.copy("打开 Bot", "Open Bot"), () => open(id))}
                {action(t.copy("Bot 资料…", "Bot profile…"), () => bots.profile(id))}
              </>
            ) : action(t('newChat'), () => create(cwd))}
            {id && bots.views.has(id)
              ? action(t.copy("隐藏 Bot", "Hide Bot"), () => dispatch({ type: 'settle', id }))
              : action(id ? (t.copy("显示 Bot", "Show Bot")) : (t.copy("添加 Bot", "Add Bot")), () => {
                  revealProject(cwd)
                  if (id) dispatch({ type: 'open', id })
                  else bots.create(cwd)
                })}
          </>
        )
      }
      case 'settings':
        return (
          <>
            {bots && action(t.copy("Bot 委派模型…", "Assignment models…"), bots.settings)}
            {setLang && languages.map((code) => action(languageNames[code], () => setLang(code), '', lang === code))}
            <hr />
            {action('Ferra', () => setTheme('ferra'), '', theme === 'ferra')}
            {action(t('light'), () => setTheme('light'), '', theme === 'light')}
            <hr />
            {action(t('maskPreviews'), () => onMaskChange(!maskPreviews), '', maskPreviews)}
          </>
        )
      case 'file':
      case 'add':
        return (
          <>
            {action(t('newChat'), () => create())}
            {action(t('newTemporary'), () => create(''))}
            {current && action(t('closeTab'), () => close(active))}
          </>
        )
      case 'edit':
        return (
          <>
            {action(t('searchChats'), focusSearch, 'Ctrl+K')}
            {current && action(t('clearDraft'), () => change({ draft: '' }))}
          </>
        )
      case 'project':
        return (
          <>
            {action(t('searchChats'), focusSearch, 'Ctrl+K')}
            {action(t('expandProjects'), () => setCollapsed([]))}
            {action(t('collapseProjects'), () => setCollapsed(projects))}
          </>
        )
      case 'tabs':
        return tabs.map((id) =>
          action(rows.find((s) => s.id === id)!.title, () => open(id), '', active === id, id),
        )
      case 'view':
        return (
          <>
            {action(t('projects'), toggleSide, '', show)}
            {current && current.preview >= 0 && action(t('preview'), togglePreview, '', !current.hidden)}
            {action(t('resetLayout'), resetLayout)}
          </>
        )
      case 'help':
        return (
          <div className="guide">
            <b>e Desktop · {t('demoData')}</b>
            <p>{t('local')}</p>
            <p>
              Ctrl+K　{t('searchChats')}
              <br />
              Ctrl+L　{t('chooseModel')}
              <br />
              Shift+Enter　{t('newLine')}
              <br />
              Esc　{t('backStop')}
            </p>
          </div>
        )
      case 'model':
        return (
          <div className="models">
            <div>
              {providers.map((agent) => (
                <button
                  key={agent}
                  className={agent === provider ? 'chosen' : ''}
                  onClick={() => setProvider(agent)}
                  onMouseEnter={() => setProvider(agent)}
                  onFocus={() => setProvider(agent)}
                >
                  <AgentIcon agent={agent} />
                  {agent}
                </button>
              ))}
            </div>
            <div>
              {[undefined, ...models[provider]].map((model) =>
                action(
                  model ?? t('default'),
                  () => change({ agent: provider, model, effort: model ? 'high' : undefined }),
                  '',
                  current?.agent === provider && current.model === model,
                ),
              )}
            </div>
          </div>
        )
      case 'effort':
        return ['low', 'medium', 'high', 'xhigh'].map((e) =>
          action(e, () => change({ effort: e }), '', current?.effort === e),
        )
    }
  }
  const projects = bots ? ['', ...bots.projects.keys()] : [...new Set(['', ...rows.map((s) => s.cwd)])]
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  const matches = (text: string) => terms.every((q) => text.toLowerCase().includes(q))
  const visible = rows.filter((s) => terms.length ? matches(`${s.title} ${s.cwd}`) : !s.settled)
  const topMenu = popup && Object.hasOwn(menus, popup.name)
  const conversation: ConversationProps | undefined = current && {
    row: current, maskPreviews, galleryAttachments, showKeyHints, change, scrolls: scrolls.current, menu, full, setFull,
    zoom: (url) => { setScale(1); setZoom(url) },
    send: () => dispatch({ type: 'send', id: active, now: Date.now() }),
    stop: () => dispatch({ type: 'stop', id: active }),
  }
  return (
    <Locale.Provider value={t}>
      <Palette.Provider value={theme}>
        {toolbar?.(current, change)}
        <div
          ref={root}
          className={bots ? 'e-replica bot-workspace' : 'e-replica'}
          lang={lang}
          data-theme={theme === 'daylight' ? 'light' : theme}
          style={themeStyle(theme)}
          tabIndex={-1}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return
            if (e.key === 'Escape') {
              if (zoom) setZoom(undefined)
              else if (popup) {
                popup.button.focus()
                dismiss()
              } else if (full) setFull(false)
              else if (e.target === search.current) {
                setQuery('')
                setSearching(false)
                root.current?.focus()
              } else if (compact && show) setSidebar(false)
              else if (current?.status === 'Working') dispatch({ type: 'stop', id: active })
              else return
            } else if (zoom) return
            else if (e.ctrlKey && e.key.toLowerCase() === 'k') {
              dismiss()
              focusSearch()
            } else if (e.ctrlKey && e.key.toLowerCase() === 'l' && current)
              root.current?.querySelector<HTMLButtonElement>('.pick-model')?.click()
            else if (e.altKey && ['h', 'l', 'j', 'k'].includes(e.key)) {
              const ids = ['h', 'l'].includes(e.key) ? tabs : visible.map((s) => s.id)
              const id = ids[ids.indexOf(active) + (['h', 'k'].includes(e.key) ? -1 : 1)]
              if (id) open(id)
            } else return
            e.preventDefault()
            e.stopPropagation()
          }}
        >
          <div className="titlebar" inert={!!zoom}>
            {(Object.keys(menus) as (keyof typeof menus)[]).map((name) => (
              <button
                key={name}
                className={popup?.name === name ? 'chosen' : ''}
                onMouseEnter={(e) => {
                  if (name === 'settings' && onOpenSettings) return
                  if (topMenu && popup?.name !== name) menu(name)(e)
                }}
                title={menus[name]}
                onClick={name === 'settings' && onOpenSettings ? () => {
                  dismiss()
                  onOpenSettings()
                } : menu(name)}
              >
                {name === 'settings' ? <Settings /> : menus[name]}
              </button>
            ))}
            <small>{t('demoData')}</small>
            <div className="window-icons" aria-hidden>
              <Minus />
              <Square />
              <X />
            </div>
          </div>
          <div className="workspace" inert={!!zoom}>
            {show && (
              <>
                {compact && (
                  <button className="scrim" aria-label={t('closeProjects')} onClick={toggleSide} />
                )}
                <aside className="dock sidebar" style={{ width: side }}>
                  <header>
                    <img src={logo} alt="e" />
                    <button title={t('searchChats')} onClick={focusSearch}><Search /></button>
                    <button title={t('hideProjects')} onClick={toggleSide}>
                      <PanelLeft />
                    </button>
                    <button title={t('projectMenu')} onClick={menu('project')}>
                      <Ellipsis />
                    </button>
                  </header>
                  {(searching || query) && <label className="search">
                    <Search />
                    <input
                      ref={search}
                      onBlur={() => setSearching(false)}
                      placeholder={t(side < 265 ? 'search' : 'searchChats')}
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                    />
                    {query ? (
                      <button title={t('clear')} onClick={() => setQuery('')}>
                        <X />
                      </button>
                    ) : (
                      <kbd>Ctrl+K</kbd>
                    )}
                  </label>}
                  <div className="projects">
                    {t('projects')}
                    {onOpenDevices && <button onClick={onOpenDevices} title={t.copy('局域网', 'LAN')}><Globe /></button>}
                    <button onClick={menu('project')} title={t('projectActions')}>
                      <Folder />
                    </button>
                  </div>
                  <div className="tree">
                    {projects.map((cwd) => {
                      const group = visible.filter((s) => s.cwd === cwd)
                      const keepFolder = cwd ? bots && matches(cwd) : !terms.length
                      if (!group.length && !keepFolder) return null
                      const folded = !terms.length && collapsed.includes(cwd)
                      return (
                        <section key={cwd}>
                          <div className="branch" onContextMenu={bots && cwd ? treeMenu(cwd) : undefined}>
                            <button
                              aria-expanded={!folded}
                              title={cwd}
                              onClick={() =>
                                setCollapsed(folded ? collapsed.filter((c) => c !== cwd) : [...collapsed, cwd])
                              }
                            >
                              <ChevronDown />
                              <Folder />
                              <span>{cwd ? cwd.split(/[\\/]/).at(-1) : t('temporary')}</span>
                            </button>
                            <button title={t('newChat')} onClick={() => create(cwd)}>
                              <Plus />
                            </button>
                          </div>
                          {!folded && group.length > 0 && (
                            <div className="leaves">
                              {group.map((s) => bots?.views.get(s.id)?.row(
                                active === s.id, () => open(s.id), treeMenu(cwd, true),
                              ) ?? (
                                <SessionRow
                                  key={s.id}
                                  row={s}
                                  selected={active === s.id}
                                  open={() => open(s.id)}
                                  settle={() => close(s.id, true)}
                                  dispatch={dispatch}
                                />
                              ))}
                            </div>
                          )}
                        </section>
                      )
                    })}
                    {!visible.length && (
                      <p className="empty">{t('noMatches')}</p>
                    )}
                  </div>
                </aside>
                {!compact && (
                  <Divider
                    name={t('resizeProjects')}
                    onToggle={toggleSide}
                    onDelta={(dx) => {
                      setSidebar(side + dx >= 150)
                      setSideWidth(side + dx)
                    }}
                  />
                )}
              </>
            )}
            <main className="dock center">
              <header>
                {!show && (
                  <button title={t('showProjects')} onClick={toggleSide}>
                    <PanelLeft />
                  </button>
                )}
                <div
                  className="tabs"
                  onWheel={(e) => {
                    e.currentTarget.scrollLeft += e.deltaY
                  }}
                >
                  {tabs.map((id) => {
                    const s = rows.find((row) => row.id === id)!
                    return (
                      <div key={id} className={'tab' + (id === active ? ' selected' : '')}>
                        <button onClick={() => open(id)}>
                          {bots?.views.get(s.id)?.icon ?? <Status row={s} />}
                          <span>{s.title}</span>
                        </button>
                        <button title={t('closeTab')} onClick={() => close(id)}>
                          <X />
                        </button>
                      </div>
                    )
                  })}
                </div>
                <button title={t('newChat')} onClick={() => create()}>
                  <Plus />
                </button>
                <span className="grow" />
                <button
                  title={bots?.views.has(active) ? (t.copy("状态", "Status")) : t('preview')}
                  disabled={!current || (!bots?.views.has(active) && current.preview < 0)}
                  onClick={togglePreview}
                >
                  <PanelRight />
                </button>
                <button title={t('tabs')} disabled={!tabs.length} onClick={menu('tabs')}>
                  <Ellipsis />
                </button>
              </header>
              {conversation ? (
                bots?.views.get(active)?.chat(conversation, open) ?? <Conversation key={active} {...conversation} />
              ) : (
                <button className="empty" onClick={() => create()}>
                  <Plus />
                  {t('newChat')}
                </button>
              )}
            </main>
          </div>
          {showKeyHints && <div className="key-hints"><kbd>Ctrl K</kbd>{t('searchChats')}<kbd>Ctrl L</kbd>{t('chooseModel')}<span className="grow" /><kbd>Shift Enter</kbd>{t('newLine')}</div>}
          {popup && (
            <Menu anchor={popup} dismiss={dismiss}>
              {options(popup)}
            </Menu>
          )}
          {bots?.overlay}
          {zoom && (
            <div
              className="viewer"
              role="dialog"
              aria-modal="true"
              onWheel={(e) => setScale((v) => Math.max(0.5, Math.min(6, v - e.deltaY * 0.002)))}
              onClick={() => setZoom(undefined)}
            >
              <button autoFocus className="icon" title={t('close')} onClick={() => setZoom(undefined)}>
                <X />
              </button>
              <img
                src={zoom}
                className={scale > 1 ? 'magnified' : ''}
                alt={t('fullImage')}
                style={{ transform: `scale(${scale})` }}
                onClick={(e) => {
                  e.stopPropagation()
                  setScale(scale === 1 ? 2 : 1)
                }}
              />
            </div>
          )}
        </div>
      </Palette.Provider>
    </Locale.Provider>
  )
}
