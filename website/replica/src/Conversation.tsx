import { useLayoutEffect, useRef, useState, type MouseEvent } from 'react'
import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  LoaderCircle,
  Maximize,
  Mic,
  Minimize,
  Plus,
  Square,
  X,
} from 'lucide-react'
import { Activities, groups, Label } from './Activity'
import { AgentIcon, Clock, CopyButton, Divider, useText, useWidth, type Popup } from './controls'
import { activity, type Session } from './simulation'
import { Answer, Source } from './RichText'
import './conversation.css'

interface Props {
  row: Session
  change: (patch: Partial<Session>) => void
  zoom: (url: string) => void
  scrolls: Map<string, number>
  menu: (name: Popup) => (event: MouseEvent<HTMLElement>) => void
  full: boolean
  setFull: (value: boolean) => void
  send: () => void
  stop: () => void
}
function Composer({ row: s, menu, change, send, stop }: Pick<Props, 'row' | 'menu' | 'change' | 'send' | 'stop'>) {
  const t = useText(),
    working = s.status === 'Working',
    blocked = s.status === 'Blocked'
  const input = useRef<HTMLTextAreaElement>(null)
  useLayoutEffect(() => {
    const el = input.current!
    el.style.height = 'auto'
    el.style.height = el.scrollHeight + 'px'
  }, [s.draft])
  return (
    <div className="footer">
      {s.children?.map((child) => (
        <div className="child task" key={child.task}>
          <LoaderCircle className="spin" />
          <span className="task-label">{child.label}</span>
          <span className="task-model">{child.model || `${child.backend} · ${t('默认', 'Default')}`}</span>
          <Clock start={s.started} />
          <span>{child.retrying ? t('重试中', 'Retrying') : t('运行中', 'Running')}</span>
          <button
            className="icon"
            title={`${t('停止子代理', 'Stop child agent')}: ${child.label}`}
            onClick={() => change({ children: s.children?.filter((c) => c.task !== child.task) })}
          >
            <Square />
          </button>
        </div>
      ))}
      {blocked && (
        <div className="child error">
          {t('等待操作', 'Needs attention')}
          <button onClick={stop}>{t('结束等待', 'Dismiss')}</button>
        </div>
      )}
      <div className="composer">
        <textarea
          ref={input}
          rows={1}
          aria-label={t('消息', 'Message')}
          value={s.draft}
          placeholder={t(
            'Enter / Ctrl+Enter 发送 · Shift+Enter 换行',
            'Enter / Ctrl+Enter to send · Shift+Enter for a new line',
          )}
          onChange={(e) => change({ draft: e.target.value })}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault()
              if (!e.repeat) send()
            }
          }}
        />
        <div className="toolbar">
          <button className="icon" title={t('新建', 'New')} onClick={menu('add')}>
            <Plus />
          </button>
          <i />
          <button className="pick-model" title={t('选择模型', 'Select model')} onClick={menu('model')}>
            <AgentIcon agent={s.agent} />
            <span>{s.model ?? s.agent}</span>
            <ChevronDown />
          </button>
          {s.model && (
            <button onClick={menu('effort')}>
              {s.effort ?? 'high'}
              <ChevronDown />
            </button>
          )}
          <span className="grow" />
          {s.context && <small>{s.context}</small>}
          <button className="icon mic" disabled title={t('模拟模式不使用麦克风', 'Microphone disabled in demo')}>
            <Mic />
          </button>
          <button
            className="send"
            title={working ? t('停止', 'Stop') : t('发送', 'Send')}
            onClick={() => {
              if (working) stop()
              else send()
              input.current?.focus()
            }}
            disabled={blocked}
          >
            {working ? <Square fill="currentColor" /> : <ArrowUp />}
          </button>
        </div>
      </div>
    </div>
  )
}
export function Conversation(props: Props) {
  const { row: s, change, zoom, full, setFull, scrolls } = props
  const t = useText()
  const body = useRef<HTMLDivElement>(null),
    scroller = useRef<HTMLDivElement>(null)
  const width = useWidth(body)
  const [back, setBack] = useState(false)
  const selected = s.items[s.preview] && activity(s.items[s.preview])
  const narrow = width < 520
  const expanded = !!selected && !s.hidden && full
  const previewWidth =
    !selected || s.hidden
      ? 0
      : expanded
        ? width
        : narrow
          ? 0
          : Math.max(160, Math.min(width - 360, s.fraction * width))
  const toggle = () => {
    setFull(narrow && !previewWidth)
    change({ hidden: !!previewWidth })
  }
  useLayoutEffect(() => {
    const el = scroller.current!
    // The reversed scroll container anchors the tail at zero, including during image loads.
    el.scrollTop = scrolls.get(s.id) ?? 0
    setBack(scrolls.has(s.id))
  }, [s.id, scrolls])
  useLayoutEffect(() => {
    if (s.pending?.length === 4) scroller.current!.scrollTop = 0
  }, [s.pending])
  return (
    <div className="body" ref={body}>
      <div className="pane" style={expanded ? { display: 'none' } : undefined}>
        <div
          className="transcript"
          ref={scroller}
          onScroll={(e) => {
            const el = e.currentTarget
            if (!el.clientHeight) return
            const away = el.scrollTop < -24
            if (away) scrolls.set(s.id, el.scrollTop)
            else scrolls.delete(s.id)
            setBack(away)
          }}
        >
          <div className="flow">
            {groups(s.items).map((group) => {
              if ('rows' in group)
                return (
                  <Activities
                    key={group.index}
                    rows={group.rows}
                    closed={group.closed}
                    selected={s.preview}
                    pick={(preview, expand) => {
                      change({ preview, hidden: false })
                      setFull(narrow || expand)
                    }}
                    zoom={zoom}
                  />
                )
              const m = group.message
              if ('User' in m)
                return (
                  <div
                    className={s.pending && group.index === s.items.length - 2 ? 'bubble new' : 'bubble'}
                    key={group.index}
                  >
                    {m.User}
                  </div>
                )
              if (!('Answer' in m)) return null
              const answer = typeof m.Answer === 'string' ? { text: m.Answer } : m.Answer
              const streaming = s.pending && group.index === s.items.length - 1
              if (!answer.text)
                return streaming ? (
                  <div key={group.index} className="child">
                    <LoaderCircle className="spin" />
                    {t('正在回复…', 'Responding…')}
                  </div>
                ) : null
              const more = s.items[group.index + 1]
              return (
                <div className="reply" key={group.index}>
                  <Answer text={answer.text} />
                  {!streaming && (!more || 'User' in more) && (
                    <div className="meta">
                      <CopyButton text={answer.text} />
                      <time>{answer.completed}</time>
                    </div>
                  )}
                </div>
              )
            })}
            <Composer {...props} />
          </div>
        </div>
        {back && (
          <button
            className="bottom"
            title={t('回到底部', 'Jump to bottom')}
            onClick={() =>
              scroller.current?.scrollTo({
                top: 0,
                behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
              })
            }
          >
            <ArrowDown />
          </button>
        )}
      </div>
      {selected && !expanded && (
        <Divider
          collapsed={!previewWidth}
          name={t('调整预览', 'Resize preview')}
          onToggle={toggle}
          onDelta={(dx) => {
            if (!narrow) {
              const w = previewWidth - dx
              change(w < 160 ? { hidden: true } : { hidden: false, fraction: Math.min(width - 360, w) / width })
            }
          }}
        />
      )}
      {selected && previewWidth > 0 && (
        <section className="preview" style={{ width: previewWidth }}>
          <div className="preview-head">
            <span>{selected.thinking ? t('思考过程', 'Thinking') : <Label value={selected} />}</span>
            <CopyButton text={selected.detail} />
            <button
              className="icon"
              title={expanded ? t('还原', 'Restore') : t('最大化', 'Maximize')}
              onClick={() => (narrow ? toggle() : setFull(!full))}
            >
              {expanded ? <Minimize /> : <Maximize />}
            </button>
            {narrow && (
              <button className="icon" title={t('关闭', 'Close')} onClick={toggle}>
                <X />
              </button>
            )}
          </div>
          <div className="snapshot" key={s.preview}>
            {selected.thinking ? (
              <Answer text={selected.detail} />
            ) : (
              <Source text={selected.detail} language={/\.rs\b/.test(selected.label) ? 'rust' : 'text'} />
            )}
          </div>
        </section>
      )}
    </div>
  )
}
