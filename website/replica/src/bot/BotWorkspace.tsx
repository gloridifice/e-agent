import { useCallback, useMemo, useState } from 'react'
import { DesktopWindow, type BotView, type ReplicaProps } from '../DesktopReplica'
import { Menu, Status } from '../controls'
import { sampleLanguage, translate } from '../i18n'
import { botMood, displayRows, reduceDemo, relocalize, start, type DemoAction } from './demo'
import { BotChat } from './BotChat'
import { AvatarButton, AvatarPicker, Memory, ModelSettings, Profile } from './Settings'
import { Character } from './avatars/Character'
import { useGaze } from './avatars/motion'
import './bot.css'

type Sheet = { name: 'settings' } | { name: 'memory' | 'profile'; id: string } | { name: 'avatar'; id: string; button: HTMLElement }

export function BotWorkspace(props: ReplicaProps) {
  const { language, launch } = props
  const t = translate(language)
  const sample = sampleLanguage(language)
  const [sheet, setSheet] = useState<Sheet>()
  const [epoch] = useState(Date.now)
  const [seed, setSeed] = useState(() => ({ sample, demo: start(sample, epoch) }))
  const [state, set] = useState(seed.demo)
  if (seed.sample !== sample) {
    const demo = start(sample, epoch)
    setSeed({ sample, demo })
    set(relocalize(state, seed.demo, demo))
  }
  useGaze()
  const dispatch = useCallback((action: DemoAction) => {
    const now = Date.now()
    set(previous => reduceDemo(previous, action, now, language))
  }, [language])
  const close = useCallback(() => setSheet(undefined), [])
  const settings = () => setSheet({ name: 'settings' })
  const profile = (id: string) => setSheet({ name: 'profile', id })
  const rows = useMemo(() => displayRows(state, language), [state, language])
  const { active, tabs } = state.desk
  const projects = new Map<string, string | undefined>()
  for (const { cwd, id } of state.desk.rows) {
    if (state.bots[id]) projects.set(cwd, id)
  }
  for (const { cwd } of rows) {
    if (cwd && !projects.has(cwd)) projects.set(cwd, undefined)
  }
  const views = new Map<string, BotView>()
  const jobs = Object.values(state.jobs).filter(job => job.finishAt)
  for (const row of rows) {
    const { id, title, cwd } = row
    const bot = state.bots[id]
    if (!bot) continue
    const running = jobs.filter(j => j.owner === id)
    const progress = bot.replyAt ? t.copy('正在输入…', 'Typing…') : running.length
      ? t.copy('{n} 个会话进行中', running.length === 1 ? '{n} session running' : '{n} sessions running', { n: running.length })
      : ''
    const mood = botMood(bot, !!running.length, tabs.includes(id) || !!bot.unread)
    const avatar = (
      <AvatarButton appearance={bot.appearance} mood={mood} title={title} open={(button) => {
        setSheet(sheet?.name === 'avatar' && sheet.button === button ? undefined : { name: 'avatar', id, button })
      }} />
    )
    views.set(id, {
      icon: <i className="bot-face"><Character {...bot.appearance} pose={mood} /></i>,
      row: (selected, open, contextMenu) => (
        <div key={id} className={'session bot-row' + (selected ? ' selected' : '')}
          onContextMenu={event => { close(); contextMenu(event) }}>
          <span className="bot-mark">{avatar}{bot.unread > 0 && <b>{bot.unread > 99 ? '99+' : bot.unread}</b>}</span>
          <button title={title} onClick={open} aria-current={selected || undefined}>
            <strong>{title}</strong>
            <small title={progress}><Status row={running.length ? { ...row, status: 'Working' } : row} /></small>
          </button>
        </div>
      ),
      chat: (props, open) => (
        <BotChat key={id} {...props} bot={bot} avatar={avatar} progress={progress}
          peers={rows.filter(s => s.cwd === cwd && !state.bots[s.id])}
          jobs={state.jobs} dispatch={dispatch} open={open} profile={() => profile(id)} />
      ),
    })
  }
  const overlay = sheet?.name === 'avatar' ? (
    <Menu anchor={sheet} dismiss={close}>
      <AvatarPicker appearance={state.bots[sheet.id].appearance}
        select={appearance => dispatch({ type: 'bot', id: sheet.id, patch: { appearance } })} />
    </Menu>
  ) : sheet?.name === 'settings' ? (
    <ModelSettings routes={state.routes} close={close} save={routes => dispatch({ type: 'configure', routes })} />
  ) : sheet?.name === 'profile' ? (
    <Profile title={rows.find(s => s.id === sheet.id)!.title} appearance={state.bots[sheet.id].appearance} close={close}
      memory={() => setSheet({ name: 'memory', id: sheet.id })} models={settings}
      save={(name, appearance) => dispatch({ type: 'bot', id: sheet.id, patch: { name, appearance } })} />
  ) : sheet?.name === 'memory' ? (
    <Memory title={rows.find(s => s.id === sheet.id)!.title} memory={state.bots[sheet.id].memory} close={close}
      save={memory => dispatch({ type: 'bot', id: sheet.id, patch: { memory } })} />
  ) : null
  const primaryBot = seed.demo.desk.active
  const target = useMemo(() => launch?.session === 'workspace-bot' ? { session: primaryBot } : launch, [launch, primaryBot])
  return <DesktopWindow {...props} launch={target} rows={rows} active={active} tabs={tabs} dispatch={dispatch}
    bots={{ projects, views, profile, settings, overlay, create: cwd => dispatch({ type: 'createBot', cwd }),
      pending: jobs.length > 0 || Object.values(state.bots).some(b => b.replyAt || b.reaction) }} />
}
