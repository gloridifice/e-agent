import { useEffect, useMemo, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { Languages, Moon, Sun } from 'lucide-react'
import { DesktopReplica, themeStyle } from '../DesktopReplica'
import { ActivityView, TraceView } from '../Conversation'
import { groups } from '../Activity'
import { TracePreview } from './TracePreview'
import { withTraces } from './traces'
import { newRun, RunControls, runningSample, runStatus, type Run } from './running'
import type { Language } from '../i18n'
import type { Theme } from '../theme'
import { CompactActivities, Layout, modes } from './CompactActivities'
import './compact.css'
import './trace.css'

const titles = {
  reference: ['原版', 'Original'],
  track: ['关键步骤', 'Timeline'],
}
function readMode() {
  return modes.find((m) => m === location.hash.slice(1)) ?? 'track'
}
const params = new URLSearchParams(location.search)
const traces = ['build-trace', 'review-trace']
if (params.get('turn') === '52') traces.reverse()
const tabs = [...traces, 'search', 'demo-tools', 'render', 'demo-gallery']
const initialTab = params.get('turn') === 'running' ? 'render' : params.get('turn') === 'tools' ? 'demo-tools' : null
if (initialTab) tabs.unshift(...tabs.splice(tabs.indexOf(initialTab), 1))
const initialGroup = Number(params.get('group'))

function examples(zh: boolean, run: Run) {
  const samples = withTraces(zh).map(s => s.id === 'render' ? runningSample(s, zh, run) : s)
  if (!initialGroup) return samples
  const first = samples.find(s => s.id === tabs[0])!
  const batches = groups(first.items!).flatMap(g => 'rows' in g ? [g.rows.flat()] : [])
  const calls = batches[initialGroup - 1]
  if (calls) {
    first.samplePreview = (calls.find(c => c.value.trace?.failed) ?? calls[0]).index
  }
  return samples
}

function App() {
  const [language, setLanguage] = useState<Language>('zh-CN')
  const [theme, setTheme] = useState<Theme>('ferra')
  const [mask, setMask] = useState(true)
  const [mode, setMode] = useState(readMode)
  const zh = language === 'zh-CN'
  const [run, setRun] = useState(() => newRun())
  const samples = useMemo(() => examples(zh, run), [zh, run])
  useEffect(() => {
    const target = document.querySelectorAll('.compact-group')[initialGroup - 1]
    if (target) {
      const images = target.querySelectorAll<HTMLImageElement>('.gallery img')
      Promise.allSettled(Array.from(images, image => image.decode())).then(() => {
        requestAnimationFrame(() => {
          const item = target.querySelector('.track .step[data-preview]') ?? target.querySelector('.track .step') ?? target
          item.scrollIntoView({ block: images.length ? 'start' : 'center' })
        })
      })
    }
    const sync = () => setMode(readMode())
    window.addEventListener('hashchange', sync)
    return () => window.removeEventListener('hashchange', sync)
  }, [])
  useEffect(() => {
    document.documentElement.lang = language
    document.title = (zh ? '精简外观' : 'Compact activity') + ' · e Desktop'
  }, [zh, language])
  return (
    <div className="compact-lab" style={themeStyle(theme)}>
      <Layout.Provider value={{ mode, zh }}>
        <ActivityView.Provider value={CompactActivities}>
          <TraceView.Provider value={TracePreview}>
            <DesktopReplica
              language={language}
              onLanguageChange={setLanguage}
              theme={theme}
              onThemeChange={setTheme}
              maskPreviews={mask}
              onMaskChange={setMask}
              initialTabs={tabs}
              samples={samples}
              toolbar={(current, change) => (
                <nav aria-label={zh ? '精简外观' : 'Compact activity'}>
                  <div className="lab-title">
                    <strong>{zh ? '精简外观' : 'Compact activity'}</strong>
                    {current?.id === 'render' && !current.turns.length && (
                      <RunControls zh={zh} run={run} stopped={!!current.stopped} update={next => {
                        setRun(next)
                        change({ status: runStatus(next.stage), stopped: false, started: next.origin })
                      }} />
                    )}
                  </div>
                  <div className="styles">
                    {modes.map(m => (
                      <a key={m} href={'#' + m} aria-current={mode === m ? 'page' : undefined}>
                        {titles[m][zh ? 0 : 1]}
                      </a>
                    ))}
                  </div>
                  <div className="options">
                    <button title={zh ? 'English' : '简体中文'} onClick={() => setLanguage(zh ? 'en' : 'zh-CN')}>
                      <Languages />
                    </button>
                    <button title={theme === 'ferra' ? (zh ? '浅色' : 'Light') : 'Ferra'}
                      onClick={() => setTheme(theme === 'ferra' ? 'light' : 'ferra')}>
                      {theme === 'ferra' ? <Sun /> : <Moon />}
                    </button>
                  </div>
                </nav>
              )}
            />
          </TraceView.Provider>
        </ActivityView.Provider>
      </Layout.Provider>
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<App />)
