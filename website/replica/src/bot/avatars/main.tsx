import { useEffect, useRef, useState, type ReactNode } from 'react'
import { createRoot } from 'react-dom/client'
import {
  ArrowUpRight, Check, ChevronDown, ChevronRight, Eye, Folder, Maximize2, MessageCircle, Moon,
  MousePointerClick, PanelLeft, Pause, Play, Sun, type LucideIcon,
} from 'lucide-react'
import logo from '../../../../../readme/logo.png'
import { themeStyle, type Theme } from '../../theme'
import '../../desktop.css'
import '../bot.css'
import { colors, ink } from '../colors'
import { bloomShapes, Character, type Appearance } from './Character'
import { moods, rowLabel, useGaze, useReaction, type Mood } from './motion'
import './lab.css'

type View = 'large' | 'chat' | 'sidebar'
const views: [View, string, LucideIcon][] = [
  ['large', '放大预览', Maximize2], ['chat', '聊天顶部', MessageCircle], ['sidebar', '侧边栏', PanelLeft],
]
const sequence = Object.keys(moods) as Mood[]

function Paint({ tone, change }: { tone: string; change: (value: string) => void }) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  function close() {
    setOpen(false)
    trigger.current?.focus({ preventScroll: true })
  }
  return (
    <div className="paint" onBlur={(event) => {
      if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false)
    }} onKeyDown={(event) => { if (event.key === 'Escape') close() }}>
      <button ref={trigger} title="更换全部花火的颜色" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span>统一配色</span><i style={{ background: tone }} /><ChevronDown />
      </button>
      {open && <div className="paint-menu" role="group" aria-label="头像颜色">
        {Object.entries(colors).map(([label, color]) => (
          <button key={color} title={label} aria-pressed={tone === color} onClick={() => { change(color); close() }}>
            <i style={{ background: color }}>{tone === color && <Check color={ink} />}</i>
          </button>
        ))}
      </div>}
    </div>
  )
}

function Sample({ view, mood, children }: { view: View; mood: Mood; children: ReactNode }) {
  if (view === 'large') return <span className="portrait">{children}</span>
  const face = <span className="bot-face">{children}</span>
  const working = mood === 'work' || mood === 'think'
  return (
    <span className="e-replica sample">
      {view === 'chat' ? (
        <span className="bot-head">
          {face}
          <span className="bot-name"><strong>e-agent Bot</strong><ChevronRight /></span>
        </span>
      ) : (
        <span className="sample-tree">
          <span className="branch"><ChevronDown /><Folder /> e-agent-tui</span>
          <span className="session bot-row selected">
            <span className="avatar-button">{face}</span>
            <strong>e-agent Bot</strong>
            <small>{working ? <span className="bot-working">{mood === 'work' ? '🛠️' : '🤔'}<i /><i /><i /></span>
              : rowLabel(mood)}</small>
          </span>
          <span className="session-main"><span className="status"><i /></span>优化会话搜索</span>
        </span>
      )}
    </span>
  )
}

function Stage({ shape, color, mood, view }: Appearance & { mood: Mood; view: View }) {
  const [pose, poke] = useReaction(mood)
  return (
    <button className="stage" onClick={poke} aria-label={`戳一下${shape}`}>
      <Sample view={view} mood={mood}>
        <Character shape={shape} color={color} pose={pose} live />
      </Sample>
      <span className="caption">{shape}</span>
    </button>
  )
}

function Lab() {
  const [theme, setTheme] = useState<Theme>('ferra')
  const [view, setView] = useState<View>('large')
  const [tone, setTone] = useState(colors.玫瑰)
  const [tracking, setTracking] = useState(true)
  const reduced = useGaze(tracking)
  const [index, select] = useState(0)
  const [playing, play] = useState(false)
  const mood = sequence[index]
  const { label, dwell } = moods[mood]
  function next() { select((n) => (n + 1) % sequence.length) }
  useEffect(() => {
    if (!playing) return
    const timer = window.setTimeout(next, dwell)
    return () => clearTimeout(timer)
  }, [playing, index, dwell])
  return (
    <div id="bloom" className="avatar-lab" data-view={view} data-theme={theme} style={themeStyle(theme)}>
      <header>
        <img src={logo} alt="e" />
        <h1>Bot 头像实验室</h1>
        <button title={theme === 'ferra' ? '切换浅色' : '切换深色'} onClick={() => setTheme(theme === 'ferra' ? 'light' : 'ferra')}>
          {theme === 'ferra' ? <Sun /> : <Moon />}
        </button>
        <a href="./bot-demo.html">Bot 预览 <ArrowUpRight /></a>
      </header>
      <main>
        <div className="lab-toolbar">
          <div className="sizes" role="group" aria-label="预览尺寸">
            {views.map(([key, title, Icon]) => (
              <button key={key} aria-pressed={view === key} onClick={() => setView(key)}><Icon />{title}</button>
            ))}
          </div>
          <Paint tone={tone} change={setTone} />
          <button className="tracking" role="switch" aria-checked={!reduced && tracking} aria-label="视线跟随"
            disabled={reduced} onClick={() => setTracking(!tracking)}>
            <Eye /><span>视线跟随</span><i />
          </button>
        </div>
        <div className="cast" role="group" aria-label={`${label}表情对比`}>
          {bloomShapes.map((shape) => <Stage key={shape} shape={shape} color={tone} view={view} mood={mood} />)}
        </div>
        <div className="transport">
          <div className="moods" role="group" aria-label="同步表情">
            {sequence.map((key, i) => (
              <button key={key} aria-pressed={index === i} onClick={() => { play(false); select(i) }}>
                <Character shape="花火原版" color={tone} pose={key} />{moods[key].label}
              </button>
            ))}
          </div>
          <button className="play" aria-pressed={playing} onClick={() => { if (!playing) next(); play(!playing) }}>
            {playing ? <Pause /> : <Play />}{playing ? '暂停演示' : '自动演示'}
          </button>
        </div>
        <p><MousePointerClick />{reduced ? '已减少动态效果。' : tracking ? '移动指针，让视线跟随。' : ''}点击头像，眨眼回应。</p>
      </main>
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<Lab />)
