import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { createRoot } from 'react-dom/client'
import { ArrowDown, ArrowUp } from 'lucide-react'
import { Tide } from '../ferra/Tide'
import * as themes from 'desktop:themes'
import { SiteWorkspace } from '../replica/src/SiteWorkspace'
import { Downloads } from './Downloads'
import { initialLanguage, LanguagePicker, replicaLanguage, siteText, type Language } from './language'
import { GitHubLink, InstallLink } from './links'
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

function scrollsInsideDemo(target: Element, delta: number) {
  const product = target.closest('.product')
  if (!product) return false
  if (target.closest('.tabs, .viewer, .popup, textarea, input')) return true
  for (let el: Element | null = target; el && el !== product; el = el.parentElement) {
    if (el.scrollHeight <= el.clientHeight) continue
    const style = getComputedStyle(el)
    if (style.overflowY !== 'auto' && style.overflowY !== 'scroll') continue
    // The transcript is bottom-anchored, with negative scrollTop above the tail.
    const top = style.flexDirection === 'column-reverse' ? el.clientHeight - el.scrollHeight : 0
    const position = el.scrollTop - top
    if (delta < 0 ? position > 1 : position < el.scrollHeight - el.clientHeight - 1) return true
  }
  return false
}

function Home() {
  const [language, setLanguage] = useState(() => initialLanguage(preference('language')))
  function changeLanguage(value: Language) {
    setLanguage(value)
    remember('language', value)
  }
  const picker = <LanguagePicker language={language} change={changeLanguage} />
  const [theme, setTheme] = useState<keyof typeof themes>(() =>
    preference('theme') === 'light' ? 'daylight' : preference('theme') === 'dark' ? 'dark' : 'ferra',
  )
  const [maskPreviews, setMaskPreviews] = useState(() => preference('maskPreviews') !== 'false')
  const swipe = useRef<React.Touch | null>(null)
  const [scene, setScene] = useState<'cover' | 'demo' | 'details'>('cover')
  const previous = useRef<'cover' | 'demo'>('cover')
  const wheel = useRef({ last: 0, distance: 0, captured: false })
  const [launch, setLaunch] = useState<{ session?: string; image?: string }>()
  const home = useRef<HTMLDivElement>(null)
  const opener = useRef<HTMLElement | null>(null)
  const demo = scene === 'demo'
  function openDemo(session?: string, image?: string) {
    if (scene === 'cover') opener.current = home.current?.querySelector('.scroll-cue:focus') ?? null
    setLaunch({ session, image })
    setScene('demo')
  }
  function openDetails() {
    previous.current = demo ? 'demo' : 'cover'
    if (!demo) opener.current = document.activeElement as HTMLElement
    setScene('details')
  }
  function turnPage(distance: number) {
    if (demo) {
      if (distance > 0) openDetails()
      else setScene('cover')
    } else if (scene === 'cover' ? distance > 0 : distance < 0) openDemo()
  }
  const t = siteText(language)
  const light = theme === 'daylight'
  const c = themes[theme].colors
  const colors = {
    '--page': light ? c.surface : c.panel,
    '--ink': c.text,
    '--secondary': c.text_secondary,
    '--primary': c.accent,
    '--on-primary': light ? c.panel : c.background,
    '--line': c.border,
    '--raised': c.surface,
    '--window': c.background,
  } as CSSProperties
  useLayoutEffect(() => {
    document.documentElement.lang = language
  }, [language])
  useLayoutEffect(() => {
    const target = demo ? '.e-replica' : scene === 'details' ? '.feature-index .index-toggle' : null
    const element = target ? home.current?.querySelector<HTMLElement>(target) : opener.current
    element?.focus({ preventScroll: true })
  }, [demo, scene])

  useLayoutEffect(() => {
    const root = home.current!
    const gesture = wheel.current
    function navigate(event: WheelEvent) {
      const { deltaMode, deltaX, deltaY, timeStamp } = event
      if (
        root.querySelector('dialog[open]') ||
        event.target instanceof HTMLSelectElement ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey ||
        Math.abs(deltaX) >= Math.abs(deltaY)
      )
        return
      if (timeStamp - gesture.last > 160 || gesture.distance * deltaY <= 0) {
        gesture.distance = 0
        gesture.captured = demo && scrollsInsideDemo(event.target as Element, deltaY)
      }
      gesture.last = timeStamp
      gesture.distance += deltaY * (deltaMode === 1 ? 16 : deltaMode === 2 ? innerHeight : 1)
      if (gesture.captured || Math.abs(gesture.distance) < 28) return
      // Keep trackpad momentum from advancing through both scenes in one swipe.
      gesture.captured = true
      event.preventDefault()
      turnPage(gesture.distance)
    }
    // Read the pane position before native scrolling, not after a wheel step reaches the top.
    root.addEventListener('wheel', navigate, { passive: false })
    return () => root.removeEventListener('wheel', navigate)
  }, [scene])

  return (
    <div
      className="home"
      data-theme={light ? 'light' : theme}
      style={colors}
      ref={home}
      onTouchStart={(event) => {
        swipe.current =
          event.touches.length === 1 && !(event.target as Element).closest('.product, dialog')
            ? event.touches[0]
            : null
      }}
      onTouchEnd={(event) => {
        const start = swipe.current
        swipe.current = null
        if (!start) return
        const end = event.changedTouches[0]
        const distance = start.clientY - end.clientY
        if (Math.abs(distance) > Math.max(50, Math.abs(start.clientX - end.clientX))) turnPage(distance)
      }}
      onKeyDown={(event) => {
        if ((event.target as Element).closest('dialog')) return
        if (event.key === 'Escape' && !event.nativeEvent.isComposing && !document.fullscreenElement)
          setScene(scene === 'details' ? previous.current : 'cover')
      }}
    >
      <Downloads t={t}>
      <Tide
        t={t}
        language={replicaLanguage(language)}
        picker={picker}
        active={scene === 'cover'}
        showDetails={scene === 'details'}
        onDetails={openDetails}
        onClose={() => setScene(previous.current)}
        onDemo={openDemo}
      />
      <section className="scene demo" inert={!demo} aria-label={t('demo')}>
        <div className="demo-stage">
          {picker}
          <div className="product">
            {launch && (
              <SiteWorkspace
                launch={launch}
                theme={theme}
                language={replicaLanguage(language)}
                onLanguageChange={changeLanguage}
                maskPreviews={maskPreviews}
                onMaskChange={(enabled) => {
                  setMaskPreviews(enabled)
                  remember('maskPreviews', String(enabled))
                }}
                onThemeChange={(value) => {
                  setTheme(value)
                  remember('theme', value === 'daylight' ? 'light' : value)
                }}
              />
            )}
          </div>
        </div>
        <div className="actions">
          <button type="button" className="back" onClick={() => setScene('cover')} aria-label={t('back')}>
            <ArrowUp aria-hidden size={17} />
            <span>{t('home')}</span>
          </button>
          <InstallLink t={t} />
          <GitHubLink />
          <button type="button" className="next" onClick={openDetails} aria-label={t('product')}>
            <span>{t('details')}</span>
            <ArrowDown aria-hidden size={17} />
          </button>
        </div>
      </section>
      </Downloads>
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<Home />)
