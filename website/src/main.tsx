import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { createRoot } from 'react-dom/client'
import { ArrowUpRight, Download } from 'lucide-react'
import * as themes from 'desktop:themes'
import { DesktopReplica } from '../replica/src/DesktopReplica'
import { translate, type Language } from '../replica/src/simulation'
import { InstallDialog, repository } from './InstallDialog'
import './home.css'

function preference(key: string) {
  try {
    return localStorage.getItem(`e-site:${key}`)
  } catch {
    return null
  }
}
function remember(key: string, value: string) {
  try {
    localStorage.setItem(`e-site:${key}`, value)
  } catch {
    // The workspace also works when the browser blocks storage.
  }
}
function initialLanguage(): Language {
  const saved = preference('language')
  if (saved === 'zh-CN' || saved === 'en') return saved
  const preferred = navigator.languages.find((code) => /^(zh|en)(-|$)/i.test(code)) ?? navigator.language
  return /^zh\b/i.test(preferred) ? 'zh-CN' : 'en'
}

function Home() {
  const [language, setLanguage] = useState(initialLanguage)
  const [theme, setTheme] = useState<keyof typeof themes>(() =>
    preference('theme') === 'light' ? 'light' : 'ferra',
  )
  const install = useRef<HTMLDialogElement>(null)
  const frame = useRef<HTMLDivElement>(null)
  const t = translate(language)
  const c = themes[theme].colors
  const colors = {
    '--page': theme === 'ferra' ? c.panel : c.surface,
    '--ink': c.text,
    '--secondary': c.text_secondary,
    '--primary': c.accent,
    '--on-primary': theme === 'ferra' ? c.background : c.panel,
    '--line': c.border,
    '--raised': c.surface,
    '--window': c.background,
    '--inside': c.panel,
  } as CSSProperties
  useLayoutEffect(() => {
    document.documentElement.lang = language
  }, [language])
  useLayoutEffect(() => {
    frame.current?.querySelector<HTMLElement>('.e-replica')?.focus({ preventScroll: true })
  }, [])

  return (
    <div className="home" data-theme={theme} style={colors}>
      <div className="product" ref={frame}>
        <DesktopReplica
          showDiff
          theme={theme}
          language={language}
          onLanguageChange={(value) => {
            setLanguage(value)
            remember('language', value)
          }}
          onThemeChange={(value) => {
            setTheme(value)
            remember('theme', value)
          }}
        />
      </div>
      <div className="actions">
        <button type="button" aria-haspopup="dialog" onClick={() => install.current?.showModal()}>
          <Download aria-hidden size={17} />
          {t('安装方式', 'Install')}
        </button>
        <a href={repository} target="_blank" rel="noopener noreferrer">
          GitHub <ArrowUpRight aria-hidden size={17} />
        </a>
      </div>
      <InstallDialog dialog={install} t={t} />
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<Home />)
