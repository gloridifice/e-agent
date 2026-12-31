import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { AlignLeft, Check, ChevronRight, Gauge, Globe, Keyboard, ListCollapse, Lock, Palette, PanelLeft, Search, Settings, Type, Wrench, X, type LucideIcon } from 'lucide-react'
import { BotWorkspace } from './bot/BotWorkspace'
import type { ReplicaProps } from './DesktopReplica'
import { Locale } from './controls'
import { languageNames, languages, translate } from './i18n'
import { themeStyle } from './theme'
import { defaults } from './settings/catalog'
import { ActivityPreview, WorkspacePreview } from './settings/Previews'
import { ThemePicker } from './settings/ThemePicker'
import './settings/settings.css'
import './settings/workspace.css'
import './site-workspace.css'

export function SiteWorkspace(props: ReplicaProps) {
  const [open, setOpen] = useState(false)
  const [options, setOptions] = useState(defaults)
  const reset = useRef<() => void>(null)
  const values: typeof defaults = { ...options, language: languageNames[props.language], theme: props.theme, mask: props.maskPreviews }
  const reduced = !!values.motion || matchMedia('(prefers-reduced-motion: reduce)').matches
  return <WorkspacePreview values={values} reduced={reduced}>
    <BotWorkspace {...props} showKeyHints={!!values.hints} resetLayoutRef={reset} onOpenSettings={() => setOpen(true)} />
    {open && <SiteSettings {...props} values={values} reduced={reduced} reset={() => reset.current?.()}
      change={(id, value) => setOptions(old => ({ ...old, [id]: value }))} close={() => setOpen(false)} />}
  </WorkspacePreview>
}

function SiteSettings({ language, theme, onLanguageChange, onThemeChange, onMaskChange, values, change, close, reset, reduced }: ReplicaProps & {
  values: typeof defaults; change: (id: string, value: boolean | string | number) => void
  close: () => void; reset: () => void; reduced: boolean
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [page, setPage] = useState<'general' | 'appearance'>('appearance')
  const [query, setQuery] = useState('')
  const zh = language === 'zh-CN'
  const t = translate(language)
  const term = query.trim().toLowerCase()
  const pages = { general: t.copy("常规", "General"), appearance: t.copy("外观", "Appearance") }
  const compact = values.mode !== '标准'
  useLayoutEffect(() => {
    const el = dialog.current!
    el.showModal()
    return () => el.close()
  }, [])
  const matches = (group: keyof typeof pages, label: string) => term ? `${pages[group]} ${label}`.toLowerCase().includes(term) : page === group
  function property(Icon: LucideIcon, label: string, control: ReactNode, group: keyof typeof pages = 'appearance', keywords = '') {
    return matches(group, label + ' ' + keywords) && <div className="property"><Icon /><strong>{label}</strong>{control}</div>
  }
  function toggle(id: string, Icon: LucideIcon, label: string) {
    return property(Icon, label, <button role="switch" aria-label={label} aria-checked={!!values[id]}
      onClick={() => id === 'mask' ? onMaskChange(!values[id]) : change(id, !values[id])}>
      <span className="toggle"><i /></span>
    </button>, id === 'mask' ? 'general' : 'appearance')
  }
  const mode = t.copy("条目显示模式", "Activity display")
  const themeLabel = t.copy("主题", "Theme")
  return <dialog className="settings-dialog site-settings" ref={dialog} aria-label={t('settings')}
    style={themeStyle(theme)} data-theme={theme} data-static={reduced}
    onClick={event => {
      if (event.target !== event.currentTarget) return
      const rect = event.currentTarget.getBoundingClientRect()
      if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) close()
    }}
    onCancel={event => { event.preventDefault(); if (query) setQuery(''); else close() }}>
    <aside>
      <h1>{t('settings')}</h1>
      <label className="filter"><Search /><input type="search" value={query} placeholder={t.copy("搜索设置", "Search settings")}
        onChange={event => setQuery(event.target.value)} /></label>
      <nav>{(['general', 'appearance'] as const).map(key => <div key={key}>
        <button aria-current={!term && page === key} onClick={() => { setQuery(''); setPage(key) }}>
          {key === 'general' ? <Settings /> : <Palette />}{pages[key]}
        </button>
      </div>)}</nav>
      <footer>{t('demoData')}</footer>
    </aside>
    <main>
      <header><div className="trail">{t('settings')} <ChevronRight /></div>
        <h2>{term ? (t.copy("搜索结果", "Search results")) : pages[page]}</h2>
        <button className="close" title={t('close')} onClick={close}><X /></button>
      </header>
      <section key={term || page}>
        {property(Globe, t.copy("界面语言", "Language"), <div className="choices">{languages.map(code =>
          <button key={code} aria-pressed={code === language} onClick={() => onLanguageChange?.(code)}>
            <span><Check /></span>{languageNames[code]}
          </button>)}</div>, 'general', Object.values(languageNames).join(' '))}
        {toggle('mask', Lock, t('maskPreviews'))}
        {matches('appearance', themeLabel + ' Ferra Dark Light') && <ThemePicker label={themeLabel} value={theme} change={(_, theme) => onThemeChange(theme)} />}
        {property(Type, t.copy("会话字号", "Text size"), <div className="stepper">
          <button aria-label="−" disabled={Number(values.regularSize) <= 12} onClick={() => change('regularSize', Number(values.regularSize) - 1)}>−</button>
          {values.regularSize} px
          <button aria-label="+" disabled={Number(values.regularSize) >= 22} onClick={() => change('regularSize', Number(values.regularSize) + 1)}>+</button>
        </div>)}
        {toggle('hints', Keyboard, t.copy("显示快捷键提示栏", "Show shortcut hints"))}
        {matches('appearance', mode + ' 标准 精简 Standard Compact') && <div className="mode-group">
          <div className="property"><ListCollapse /><strong>{mode}</strong><div className="segments">
            <button aria-pressed={!compact} onClick={() => change('mode', '标准')}>{t.copy("标准", "Standard")}</button>
            <button aria-pressed={compact} onClick={() => change('mode', '精简（实验性）')}>{t.copy("精简", "Compact")}</button>
          </div></div>
          <Locale.Provider value={t}><ActivityPreview values={values} zh={zh} /></Locale.Provider>
        </div>}
        {!compact && toggle('icons', Wrench, t.copy("显示操作图标", "Show activity icons"))}
        {toggle('motion', Gauge, t.copy("减少动态效果", "Reduce motion"))}
        {toggle('align', AlignLeft, t.copy("侧边栏展开时左对齐会话", "Align chats to the sidebar"))}
        {property(PanelLeft, t('resetLayout'), <button className="restore-layout" onClick={() => { reset(); close() }}>{t('restore')}</button>)}
        <p className="no-results">{t.copy("没有匹配的设置", "No matching settings")}</p>
      </section>
    </main>
  </dialog>
}
