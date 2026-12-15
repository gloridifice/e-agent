import {
  useCallback,
  useRef,
  useEffect,
  useLayoutEffect,
  useState,
  useReducer,
  useMemo,
  type CSSProperties,
  type MouseEvent,
} from 'react'
import {
  Check,
  ChevronDown,
  Ellipsis,
  Folder,
  Minus,
  PanelLeft,
  PanelRight,
  Plus,
  Search,
  Settings,
  Square,
  X,
} from 'lucide-react'
import * as themes from 'desktop:themes'
import logo from '../../../readme/logo.png'
import { initial, update, busy, translate, models, type Language, type Agent, type Session } from './simulation'
import { Palette } from './RichText'
import { AgentIcon, Clock, Divider, Locale, Menu, Status, useWidth, type Anchor, type Popup } from './controls'
import { Conversation } from './Conversation'
import './desktop.css'

function themeStyle(preset: keyof typeof themes) {
  const { colors, radius } = themes[preset]
  return Object.fromEntries([
    ...Object.entries(colors).map(([k, v]) => [`--${k}`, v]),
    ...Object.entries(radius).map(([k, v]) => [`--${k}`, `${v}px`]),
  ]) as CSSProperties
}
export function DesktopReplica({
  theme,
  language: lang,
  onLanguageChange: setLang,
  onThemeChange: setTheme,
  showDiff = false,
}: {
  theme: keyof typeof themes
  language: Language
  onThemeChange: (theme: keyof typeof themes) => void
  onLanguageChange: (language: Language) => void
  showDiff?: boolean
}) {
  const t = useMemo(() => translate(lang), [lang])
  const [state, dispatch] = useReducer(update, { language: lang, showDiff }, initial)
  const { rows, tabs, active } = state
  const current = rows.find((s) => s.id === active)
  const [query, setQuery] = useState('')
  const [collapsed, setCollapsed] = useState<string[]>([])
  const [sidebar, setSidebar] = useState<boolean>()
  const [sideWidth, setSideWidth] = useState<number>()
  const [popup, setPopup] = useState<Anchor>()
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
    Math.max(188, sideWidth ?? (width - 24) * 0.186),
    compact ? Math.min(width - 14, 300) : width - 380,
  )
  const scrolls = useRef(new Map<string, number>())
  const pending = rows.some((s) => s.pending)
  useEffect(() => {
    if (!pending) return
    const timer = setInterval(() => dispatch({ type: 'tick', time: new Date().toTimeString().slice(0, 5) }), 330)
    return () => clearInterval(timer)
  }, [pending])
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
  }, [active, show, query, width])
  const dismiss = useCallback(() => setPopup(undefined), [])
  useLayoutEffect(() => {
    if (!zoom && !popup) return
    const parent = root.current!
    return () => {
      if (document.activeElement === document.body) parent.focus({ preventScroll: true })
    }
  }, [popup, zoom])
  const change = (patch: Partial<Session>) => dispatch({ type: 'change', id: active, patch })
  function open(id: string) {
    dispatch({ type: 'open', id })
    setFull(false)
    dismiss()
    if (compact) setSidebar(false)
    const project = rows.find((s) => s.id === id)?.cwd
    setCollapsed((old) => old.filter((p) => p !== project))
  }
  const close = (id: string, settle = false) => {
    dispatch({ type: settle ? 'settle' : 'close', id })
    setFull(false)
    dismiss()
  }
  const create = (cwd = current?.cwd ?? '') => {
    setQuery('')
    setCollapsed((old) => old.filter((p) => p !== cwd))
    setFull(false)
    dispatch({ type: 'new', cwd, now: Date.now(), lang })
    if (compact) setSidebar(false)
  }
  const focusSearch = () => {
    setSidebar(true)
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
    settings: t('设置', 'Settings'),
    file: t('文件', 'File'),
    edit: t('编辑', 'Edit'),
    view: t('视图', 'View'),
    help: t('帮助', 'Help'),
  }
  const providers = Object.keys(models) as Agent[]
  function options(name: Popup) {
    switch (name) {
      case 'settings':
        return (
          <>
            {action('简体中文', () => setLang('zh-CN'), '', lang === 'zh-CN')}
            {action('English', () => setLang('en'), '', lang === 'en')}
            <hr />
            {action('Ferra', () => setTheme('ferra'), '', theme === 'ferra')}
            {action(t('浅色', 'Light'), () => setTheme('light'), '', theme === 'light')}
          </>
        )
      case 'file':
      case 'add':
        return (
          <>
            {action(t('新建会话', 'New conversation'), () => create())}
            {action(t('新建临时会话', 'New temporary conversation'), () => create(''))}
            {current && action(t('关闭标签页', 'Close tab'), () => close(active))}
          </>
        )
      case 'edit':
        return (
          <>
            {action(t('搜索会话', 'Search conversations'), focusSearch, 'Ctrl+K')}
            {current && action(t('清空输入', 'Clear draft'), () => change({ draft: '' }))}
          </>
        )
      case 'project':
        return (
          <>
            {action(t('搜索会话', 'Search conversations'), focusSearch, 'Ctrl+K')}
            {action(t('展开所有项目', 'Expand projects'), () => setCollapsed([]))}
            {action(t('折叠所有项目', 'Collapse projects'), () => setCollapsed(projects))}
          </>
        )
      case 'tabs':
        return tabs.map((id) =>
          action(rows.find((s) => s.id === id)!.title, () => open(id), '', active === id, id),
        )
      case 'view':
        return (
          <>
            {action(t('项目', 'Projects'), toggleSide, '', show)}
            {current && current.preview >= 0 && action(t('预览', 'Preview'), togglePreview, '', !current.hidden)}
            {action(t('恢复默认布局', 'Reset layout'), () => {
              setSidebar(undefined)
              setSideWidth(undefined)
              setFull(false)
              if (current) change({ hidden: false, fraction: 0.4 })
            })}
          </>
        )
      case 'help':
        return (
          <div className="guide">
            <b>e Desktop · {t('模拟数据', 'Demo data')}</b>
            <p>
              {t(
                '仅在此页面模拟回复，不会连接智能体。刷新页面可重置。',
                'Replies are simulated locally. Reload to reset.',
              )}
            </p>
            <p>
              Ctrl+K　{t('搜索会话', 'Search conversations')}
              <br />
              Ctrl+L　{t('选择模型', 'Choose model')}
              <br />
              Shift+Enter　{t('换行', 'New line')}
              <br />
              Esc　{t('返回 / 停止', 'Back / stop')}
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
                  model ?? t('默认', 'Default'),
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
  const projects = [...new Set(['', ...rows.map((s) => s.cwd)])]
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  const visible = rows.filter((s) =>
    terms.length ? terms.every((q) => `${s.title} ${s.cwd}`.toLowerCase().includes(q)) : !s.settled,
  )
  const topMenu = popup && Object.hasOwn(menus, popup.name)
  return (
    <Locale.Provider value={t}>
      <Palette.Provider value={theme}>
        <div
          ref={root}
          className="e-replica"
          lang={lang}
          data-theme={theme}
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
                  if (topMenu && popup?.name !== name) menu(name)(e)
                }}
                title={menus[name]}
                onClick={menu(name)}
              >
                {name === 'settings' ? <Settings /> : menus[name]}
              </button>
            ))}
            <small>{t('模拟数据', 'Demo data')}</small>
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
                  <button className="scrim" aria-label={t('关闭项目', 'Close projects')} onClick={toggleSide} />
                )}
                <aside className="dock sidebar" style={{ width: side }}>
                  <header>
                    <img src={logo} alt="e" />
                    <button title={t('隐藏项目', 'Hide projects')} onClick={toggleSide}>
                      <PanelLeft />
                    </button>
                    <button title={t('项目菜单', 'Project menu')} onClick={menu('project')}>
                      <Ellipsis />
                    </button>
                  </header>
                  <label className="search">
                    <Search />
                    <input
                      ref={search}
                      placeholder={t('搜索会话', side < 265 ? 'Search' : 'Search conversations')}
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                    />
                    {query ? (
                      <button title={t('清空', 'Clear')} onClick={() => setQuery('')}>
                        <X />
                      </button>
                    ) : (
                      <kbd>Ctrl+K</kbd>
                    )}
                  </label>
                  <div className="projects">
                    {t('项目', 'Projects')}
                    <button onClick={menu('project')} title={t('项目操作', 'Project actions')}>
                      <Folder />
                    </button>
                  </div>
                  <div className="tree">
                    {projects.map((cwd) => {
                      const group = visible.filter((s) => s.cwd === cwd)
                      if (!group.length && (cwd || terms.length)) return null
                      const folded = !terms.length && collapsed.includes(cwd)
                      return (
                        <section key={cwd}>
                          <div className="branch">
                            <button
                              aria-expanded={!folded}
                              title={cwd}
                              onClick={() =>
                                setCollapsed(folded ? collapsed.filter((c) => c !== cwd) : [...collapsed, cwd])
                              }
                            >
                              <ChevronDown />
                              <Folder />
                              <span>{cwd ? cwd.split(/[\\/]/).at(-1) : t('临时会话', 'Temporary sessions')}</span>
                            </button>
                            <button title={t('新建会话', 'New conversation')} onClick={() => create(cwd)}>
                              <Plus />
                            </button>
                          </div>
                          {!folded && group.length > 0 && (
                            <div className="leaves">
                              {group.map((s) => (
                                <div key={s.id} className={'session' + (active === s.id ? ' selected' : '')}>
                                  <button title={s.title} onClick={() => open(s.id)}>
                                    <Status row={s} />
                                    <span>{s.title}</span>
                                    {busy(s) && <Clock start={s.started} />}
                                  </button>
                                  <button
                                    title={t('收起会话', 'Settle conversation')}
                                    onClick={() => close(s.id, true)}
                                  >
                                    <Minus />
                                  </button>
                                </div>
                              ))}
                            </div>
                          )}
                        </section>
                      )
                    })}
                    {!visible.length && (
                      <p className="empty">{t('没有匹配的会话', 'No matching conversations')}</p>
                    )}
                  </div>
                </aside>
                {!compact && (
                  <Divider
                    name={t('调整项目栏', 'Resize projects')}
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
                  <button title={t('显示项目', 'Show projects')} onClick={toggleSide}>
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
                          <Status row={s} />
                          <span>{s.title}</span>
                        </button>
                        <button title={t('关闭标签页', 'Close tab')} onClick={() => close(id)}>
                          <X />
                        </button>
                      </div>
                    )
                  })}
                </div>
                <button title={t('新建会话', 'New conversation')} onClick={() => create()}>
                  <Plus />
                </button>
                <span className="grow" />
                <button
                  title={t('预览', 'Preview')}
                  disabled={!current || current.preview < 0}
                  onClick={togglePreview}
                >
                  <PanelRight />
                </button>
                <button title={t('标签页', 'Tabs')} disabled={!tabs.length} onClick={menu('tabs')}>
                  <Ellipsis />
                </button>
              </header>
              {current ? (
                <Conversation
                  key={active}
                  row={current}
                  change={change}
                  scrolls={scrolls.current}
                  menu={menu}
                  full={full}
                  setFull={setFull}
                  zoom={(url) => {
                    setScale(1)
                    setZoom(url)
                  }}
                  send={() => dispatch({ type: 'send', id: active, lang, now: Date.now() })}
                  stop={() => dispatch({ type: 'stop', id: active })}
                />
              ) : (
                <button className="empty" onClick={() => create()}>
                  <Plus />
                  {t('新建会话', 'New conversation')}
                </button>
              )}
            </main>
          </div>
          {popup && (
            <Menu anchor={popup} dismiss={dismiss}>
              {options(popup.name)}
            </Menu>
          )}
          {zoom && (
            <div
              className="viewer"
              role="dialog"
              aria-modal="true"
              onWheel={(e) => setScale((v) => Math.max(0.5, Math.min(6, v - e.deltaY * 0.002)))}
              onClick={() => setZoom(undefined)}
            >
              <button autoFocus className="icon" title={t('关闭', 'Close')} onClick={() => setZoom(undefined)}>
                <X />
              </button>
              <img
                src={zoom}
                className={scale > 1 ? 'magnified' : ''}
                alt={t('原图', 'Full image')}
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
