import { useCallback, useMemo, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { BookOpen, SlidersHorizontal } from 'lucide-react'
import { DesktopWindow, type BotView } from '../DesktopReplica'
import { Menu } from '../controls'
import type { Theme } from '../theme'
import { botActivity, botMood, displayRows, reduceDemo, start, type DemoAction } from './demo'
import { BotChat } from './BotChat'
import { AvatarButton, AvatarPicker, Memory, ModelSettings, Profile } from './Settings'
import { Character } from './avatars/Character'
import { rowLabel, useGaze } from './avatars/motion'
import './bot.css'

type Sheet = { name: 'settings' } | { name: 'memory' | 'profile'; id: string } | { name: 'avatar'; id: string; button: HTMLElement }

function BotPreview() {
  const [theme, setTheme] = useState<Theme>('ferra')
  const [mask, setMask] = useState(true)
  const [sheet, setSheet] = useState<Sheet>()
  const [state, set] = useState(start)
  useGaze()
  const dispatch = useCallback((action: DemoAction) => {
    const now = Date.now()
    set((previous) => reduceDemo(previous, action, now))
  }, [])
  const close = useCallback(() => setSheet(undefined), [])
  const settings = () => setSheet({ name: 'settings' })
  const profile = (id: string) => setSheet({ name: 'profile', id })
  const rows = useMemo(() => displayRows(state), [state])
  const { active, tabs } = state.desk
  const projects = new Map<string, string | undefined>()
  for (const { cwd, id } of state.desk.rows) {
    if (state.bots[id]) projects.set(cwd, id)
  }
  for (const { cwd } of rows) {
    if (cwd && !projects.has(cwd)) projects.set(cwd, undefined)
  }
  const views = new Map<string, BotView>()
  const jobs = Object.values(state.jobs).filter((job) => job.finishAt)
  for (const { id, title, cwd, status } of rows) {
    const bot = state.bots[id]
    if (!bot) continue
    const running = jobs.filter((j) => j.owner === id)
    const { emoji, progress } = botActivity(bot, running)
    const unread = status === 'Unread' ? '有新消息' : ''
    const hint = [unread, progress, ...running.map((job) => job.title)].filter(Boolean).join('\n')
    const mood = botMood(bot, !!running.length, tabs.includes(id) || !!unread)
    const avatar = (
      <AvatarButton appearance={bot.appearance} mood={mood} title={title} open={(button) => {
        setSheet(sheet?.name === 'avatar' && sheet.button === button ? undefined : { name: 'avatar', id, button })
      }} />
    )
    views.set(id, {
      icon: <i className="bot-face"><Character {...bot.appearance} pose={mood} /></i>,
      tools: (
        <div className="bot-tools">
          <button onClick={() => setSheet({ name: 'memory', id })} title="工作区记忆"><BookOpen /><span>记忆</span></button>
          <button onClick={settings} title="Bot 委派模型"><SlidersHorizontal /><span>委派模型</span></button>
        </div>
      ),
      row: (selected, open, contextMenu) => (
        <div
          key={id}
          className={'session bot-row' + (selected ? ' selected' : '')}
          onContextMenu={(event) => { close(); contextMenu(event) }}
        >
          {avatar}
          <button title={title} onClick={open} aria-current={selected || undefined}>
            <strong>{title}</strong>
            <small className={unread ? 'success' : ''}>
              {emoji ? (
                <span className="bot-working" role="img" title={hint} aria-label={hint}>
                  {emoji}<i /><i /><i />
                </span>
              ) : unread || rowLabel(mood)}
            </small>
          </button>
        </div>
      ),
      chat: (props, open) => (
        <BotChat
          key={id} {...props} bot={bot} avatar={avatar} progress={progress}
          peers={rows.filter((s) => s.cwd === cwd && !state.bots[s.id])}
          jobs={state.jobs} dispatch={dispatch} open={open} profile={() => profile(id)}
        />
      ),
    })
  }
  const overlay = sheet?.name === 'avatar' ? (
    <Menu anchor={sheet} dismiss={close}>
      <AvatarPicker appearance={state.bots[sheet.id].appearance}
        select={(appearance) => dispatch({ type: 'bot', id: sheet.id, patch: { appearance } })} />
    </Menu>
  ) : sheet?.name === 'settings' ? (
    <ModelSettings routes={state.routes} close={close} save={(routes) => dispatch({ type: 'configure', routes })} />
  ) : sheet?.name === 'profile' ? (
    <Profile title={rows.find((s) => s.id === sheet.id)!.title} appearance={state.bots[sheet.id].appearance} close={close}
      save={(name, appearance) => dispatch({ type: 'bot', id: sheet.id, patch: { name, appearance } })} />
  ) : sheet?.name === 'memory' ? (
    <Memory title={rows.find((s) => s.id === sheet.id)!.title} memory={state.bots[sheet.id].memory} close={close}
      save={(memory) => dispatch({ type: 'bot', id: sheet.id, patch: { memory } })} />
  ) : null
  return (
    <DesktopWindow
      theme={theme} onThemeChange={setTheme} language="zh-CN" maskPreviews={mask} onMaskChange={setMask}
      rows={rows} active={active} tabs={tabs} dispatch={dispatch}
      bots={{
        projects, views, profile, settings, overlay, create: (cwd) => dispatch({ type: 'createBot', cwd }),
        pending: jobs.length > 0 || Object.values(state.bots).some((b) => b.replyAt || b.reaction),
      }}
    />
  )
}

createRoot(document.getElementById('root')!).render(<BotPreview />)
