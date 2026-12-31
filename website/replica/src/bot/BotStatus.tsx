import { useState } from 'react'
import type { BotFile } from 'desktop:bot-files'
import { ChevronDown, Ellipsis, Maximize, Minimize, PanelRight, Square } from 'lucide-react'
import type { ConversationProps } from '../Conversation'
import { AgentIcon, Clock, Divider, Status, useText } from '../controls'
import { defaultPreviewFraction, type Session } from '../simulation'
import type { Bot, Job } from './demo'
import './status-panel.css'

export function BotStatus({ row, bot, peers, jobs, open, change, full, setFull, width, stopJob }: ConversationProps & {
  bot: Bot; peers: Session[]; jobs: Record<string, Job>; open: (id: string) => void; width: number; stopJob: (id: string) => void
}) {
  const t = useText()
  const local = import.meta.env.DEV && location.pathname.endsWith('/bot-demo.html')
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
    <button key={name} aria-pressed={view === name} onClick={() => { setView(name); setMenu(false) }}>{name === 'Preview' ? t('preview') : t.copy("状态", "Status")}</button>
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
    {!expanded && <Divider name={t('resizePreview')} collapsed={!panel} onToggle={toggle} onDelta={dx => {
      if (!narrow) change({ hidden: panel - dx < 160, fraction: clampWidth(panel - dx) / width })
    }} />}
    {panel > 0 && <section className="preview bot-panel" style={{ width: panel }}>
      {view === 'Status' ? <div className="status-scroll">
        {group('sessions', sessions.length, () => sessions.map(peer => (
          <div className="assignment" key={peer.id}>
            <button className="target-row" onClick={() => open(peer.id)} title={peer.title}>
              <AgentIcon agent={peer.agent} />
              <span className="item-text">
                <span>{peer.title}</span>
                <small><span className="model-name">{peer.model ?? peer.agent}</span> · {peer.effort ?? t('default')} / {jobs[peer.id]?.branch ?? 'main'}</small>
              </span>
              {peer.status === 'Working' && <Clock start={peer.started} />}
              <Status row={peer} />
            </button>
            {jobs[peer.id]?.finishAt && <button className="icon stop-job" title={`${t('stop')}: ${peer.title}`} onClick={() => stopJob(peer.id)}><Square /></button>}
          </div>
        )))}
        {group('attachments', documents.length, () => documents.map(doc => (
          <a className="file-row" key={doc.name} href={doc.url} download={doc.name}
            onClick={event => { if (local) { event.preventDefault(); void reveal(doc) } }}
            title={`${local ? '打开文件所在位置' : t.copy("下载", "Download")} · ${doc.name}`}>
            <span className="sheet-icon" aria-hidden="true" />
            <span className="item-text">{doc.name}</span>
            <small>{doc.size} B</small>
          </a>
        )))}
      </div> : <div className="bot-preview-empty">{t.copy("暂无工具输出", "No tool output")}</div>}
      {view === 'Status' && groups.attachments && revealError && <div className="reveal-error" role="alert">{revealError}</div>}
      <nav className="panel-tabs" aria-label={t.copy("会话面板", "Session panels")} onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setMenu(false) }} onKeyDown={event => { if (event.key === 'Escape') setMenu(false) }}>
        {panel >= 220 && tabs}<span className="grow" />
        <button className={panel < 220 ? 'compact-picker' : 'icon'} title={t.copy("会话面板列表", "Session panels")} aria-expanded={menu} onClick={() => setMenu(!menu)}>{panel < 220 && (view === 'Preview' ? t('preview') : t.copy('状态', 'Status'))}<Ellipsis /></button>
        {menu && <div className="panel-list">{tabs}</div>}
        {!narrow && <button className="icon" title={expanded ? t('restore') : t('maximize')} onClick={() => setFull(!expanded)}>{expanded ? <Minimize /> : <Maximize />}</button>}
        <button className="icon" title={t('collapse')} onClick={toggle}><PanelRight /></button>
      </nav>
    </section>}
  </>
}
