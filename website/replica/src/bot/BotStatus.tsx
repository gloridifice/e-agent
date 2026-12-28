import { useState } from 'react'
import type { BotFile } from 'desktop:bot-files'
import { ChevronDown, Ellipsis, Maximize, Minimize, PanelRight } from 'lucide-react'
import type { ConversationProps } from '../Conversation'
import { AgentIcon, Divider, Status, useText } from '../controls'
import { defaultPreviewFraction, type Session } from '../simulation'
import type { Bot, Job } from './demo'
import './status-panel.css'

export function BotStatus({ row, bot, peers, jobs, open, change, full, setFull, width }: ConversationProps & {
  bot: Bot; peers: Session[]; jobs: Record<string, Job>; open: (id: string) => void; width: number
}) {
  const t = useText()
  const [view, setView] = useState<'Status' | 'Preview'>('Status')
  const [revealError, setRevealError] = useState('')
  const [groups, setGroups] = useState({ sessions: true, attachments: false })
  const [menu, setMenu] = useState(false)
  const sessions = peers.filter(peer => jobs[peer.id]?.owner === row.id || bot.messages.some(message => message.session === peer.id))
  const documents = [...bot.messages.flatMap(message => message.documents ?? []), ...(bot.statusFiles ?? [])]
    .filter((file, index, all) => all.findIndex(other => other.revealUrl === file.revealUrl) === index)

  async function reveal(file: BotFile) {
    setRevealError('')
    const response = await fetch(file.revealUrl, { method: 'POST', mode: 'same-origin' }).catch(() => null)
    if (response?.status !== 204) {
      setRevealError(`无法定位「${file.name}」，请检查本地预览服务和示例文件。`)
    }
  }

  const narrow = width < 520
  const expanded = full && !row.hidden
  const preferred = view === 'Status' && row.fraction === undefined
    ? Math.min(352, Math.max(260, width * 0.3))
    : width * (row.fraction ?? defaultPreviewFraction)
  const clampWidth = (value: number) => Math.min(width - 300, Math.max(218, value))
  const panel = expanded ? width : row.hidden || narrow ? 0 : clampWidth(preferred)
  const toggle = () => {
    setFull(narrow && !panel)
    change({ hidden: !!panel })
  }
  const tabs = (['Preview', 'Status'] as const).map(name => (
    <button key={name} aria-pressed={view === name} onClick={() => { setView(name); setMenu(false) }}>{name}</button>
  ))
  const group = (key: keyof typeof groups, count: number, render: () => React.ReactNode) => (
    <section>
      <button className="group-title" aria-expanded={groups[key]}
        onClick={() => setGroups(current => ({ ...current, [key]: !current[key] }))}>
        <ChevronDown />{t(key)}<small>{count}</small>
      </button>
      {groups[key] && render()}
    </section>
  )
  return <>
    {!expanded && <Divider name="调整侧栏宽度" collapsed={!panel} onToggle={toggle} onDelta={dx => {
      if (!narrow) change({ hidden: panel - dx < 160, fraction: clampWidth(panel - dx) / width })
    }} />}
    {panel > 0 && <section className="preview bot-panel" style={{ width: panel }}>
      {view === 'Status' ? <div className="status-scroll">
        {group('sessions', sessions.length, () => sessions.map(peer => (
          <button className="target-row" key={peer.id} onClick={() => open(peer.id)}>
            <AgentIcon agent={peer.agent} />
            <span className="item-text">
              <span>{jobs[peer.id]?.title ?? peer.title}</span>
              <small><span className="model-name">{peer.model ?? peer.agent}</span> · {peer.effort ?? 'default'} / {jobs[peer.id]?.branch ?? 'main'}</small>
            </span>
            <Status row={peer} />
          </button>
        )))}
        {group('attachments', documents.length, () => documents.map(doc => (
          <button className="file-row" key={doc.revealUrl} onClick={() => reveal(doc)}
            title={`打开文件所在位置 · ${doc.name}`} aria-label={`打开文件所在位置：${doc.name}`}>
            <span className="sheet-icon" aria-hidden="true" />
            <span className="item-text">{doc.name}</span>
            <small>{doc.size} B</small>
          </button>
        )))}
      </div> : <div className="bot-preview-empty">暂无工具输出</div>}
      {view === 'Status' && groups.attachments && revealError && <div className="reveal-error" role="alert">{revealError}</div>}
      <nav className="panel-tabs" aria-label="会话面板" onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setMenu(false) }} onKeyDown={event => { if (event.key === 'Escape') setMenu(false) }}>
        {panel >= 220 && tabs}<span className="grow" />
        <button className={panel < 220 ? 'compact-picker' : 'icon'} title="会话面板列表" aria-expanded={menu} onClick={() => setMenu(!menu)}>{panel < 220 && view}<Ellipsis /></button>
        {menu && <div className="panel-list">{tabs}</div>}
        {!narrow && <button className="icon" title={expanded ? '还原面板' : '最大化面板'} onClick={() => setFull(!expanded)}>{expanded ? <Minimize /> : <Maximize />}</button>}
        <button className="icon" title="折叠侧栏" onClick={toggle}><PanelRight /></button>
      </nav>
    </section>}
  </>
}
