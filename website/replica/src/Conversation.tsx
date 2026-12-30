import {
  createContext, Fragment, useContext, useLayoutEffect, useRef, useState,
  type ComponentProps, type ComponentType, type MouseEvent, type ReactNode,
} from 'react'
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
import { activity, defaultPreviewFraction, protectedDetail, stopChild, type Activity, type Session } from './simulation'
import { Answer, Source } from './RichText'
import { Failure } from './Failure'
import './conversation.css'

export type ActivityProps = ComponentProps<typeof Activities> & {
  started: number
  previewOpen: boolean
  samplePreview?: number
}
export const ActivityView = createContext<ComponentType<ActivityProps>>(Activities)
export const TraceView = createContext<ComponentType<{
  value: Activity
  zoom: (url: string) => void
  close: () => void
}> | null>(null)

export interface ConversationProps {
  row: Session
  maskPreviews: boolean
  showKeyHints?: boolean
  galleryAttachments?: ReactNode
  change: (patch: Partial<Session>) => void
  zoom: (url: string) => void
  scrolls: Map<string, number>
  menu: (name: Popup) => (event: MouseEvent<HTMLElement>) => void
  full: boolean
  setFull: (value: boolean) => void
  send: () => void
  stop: () => void
}

export function UserMessage({ children, isNew }: { children: ReactNode; isNew?: boolean }) {
  return <div className={isNew ? 'bubble new' : 'bubble'}>{children}</div>
}

interface ComposerProps extends Pick<ConversationProps, 'row' | 'menu' | 'change' | 'send' | 'stop'> {
  placeholder?: string
  attach?: () => void
  attachments?: ReactNode
  actions?: ReactNode
}
export function Composer({ row: s, menu, change, send, stop, placeholder, attach, attachments, actions }: ComposerProps) {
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
          <span className="task-model">{child.model || `${child.backend} · ${t('default')}`}</span>
          <Clock start={s.started} />
          <span>{child.retrying ? t('retrying') : t('running')}</span>
          <button
            className="icon"
            title={`${t('stopChild')}: ${child.label}`}
            onClick={() => change(stopChild(s, child.task))}
          >
            <Square />
          </button>
        </div>
      ))}
      {blocked && (
        <div className="child error">
          {t('attention')}
          <button onClick={stop}>{t('dismiss')}</button>
        </div>
      )}
      <div className="composer">
        {attachments}
        <textarea
          ref={input}
          rows={1}
          aria-label={t('message')}
          value={s.draft}
          placeholder={placeholder ?? t('sendHint')}
          onChange={(e) => change({ draft: e.target.value })}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault()
              if (!e.repeat) send()
            }
          }}
        />
        <div className="toolbar">
          <button className="icon" title={attach ? t('attachments') : t('new')} onClick={attach ?? menu('add')}>
            <Plus />
          </button>
          <i />
          <button className="pick-model" title={t('chooseModel')} onClick={menu('model')}>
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
          {actions}
          <span className="grow" />
          {s.context && <small>{s.context}</small>}
          <button className="icon mic" disabled title={t('noMic')}>
            <Mic />
          </button>
          <button
            className="send"
            title={working ? t('stop') : t('send')}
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

function Preview({ selected, mask, children }: { selected: Activity; mask: boolean; children: React.ReactNode }) {
  const t = useText()
  const [revealed, setRevealed] = useState(false)
  const masked = mask && !revealed && selected.label.includes(protectedDetail)
  const reveal = () => setRevealed(true)
  return (
    <>
      <div className="preview-head">
        {masked ? (
          <button className="reveal" onClick={reveal}>
            <span>{t('revealPreview')}</span>
          </button>
        ) : (
          <>
            <span>{selected.thinking ? t('thinking') : <Label value={selected} />}</span>
            <CopyButton text={selected.detail} />
          </>
        )}
        {children}
      </div>
      <div className="snapshot">
        {masked ? (
          <button className="masked-lines" aria-label={t('revealPreview')} onClick={reveal}>
            {selected.detail.split('\n').map((line, i) => {
              const text = line.trimStart()
              const indent = Math.min(16, line.length - text.length)
              return <i key={i} style={{ marginLeft: `${indent}ch`, width: `${text.length}ch` }} />
            })}
          </button>
        ) : selected.thinking ? (
          <Answer text={selected.detail} />
        ) : (
          <Source text={selected.detail} language={/\.rs\b/.test(selected.label) ? 'rust' : 'text'} />
        )}
      </div>
    </>
  )
}

export function Conversation(props: ConversationProps) {
  const ActivityList = useContext(ActivityView)
  const Trace = useContext(TraceView)
  const { row: s, change, zoom, full, setFull, scrolls } = props
  const t = useText()
  const body = useRef<HTMLDivElement>(null),
    scroller = useRef<HTMLDivElement>(null)
  const width = useWidth(body)
  const [back, setBack] = useState(false)
  const selected = s.items[s.preview] && activity(s.items[s.preview])
  const samplePreview = s.gallery ? s.preview : s.samplePreview
  const narrow = width < 520
  const expanded = !!selected && !s.hidden && full
  const previewWidth =
    !selected || s.hidden
      ? 0
      : expanded
        ? width
        : narrow
          ? 0
          : Math.max(160, Math.min(width - 360, (s.fraction ?? defaultPreviewFraction) * width))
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
    if (s.pending && !s.turns.at(-1)?.chunks) scroller.current!.scrollTop = 0
  }, [s.pending, s.turns])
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
                  <ActivityList
                    key={group.index}
                    started={s.started}
                    previewOpen={previewWidth > 0}
                    samplePreview={s.turns.length ? undefined : samplePreview}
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
                  <Fragment key={group.index}>
                    {s.gallery && group.index === 0 && props.galleryAttachments}
                    <UserMessage isNew={s.pending && group.index === s.items.length - 2}>{m.User}</UserMessage>
                  </Fragment>
                )
              if ('Failure' in m) return <Failure key={`${s.id}:${group.index}`} diagnostic={m.Failure} />
              if (!('Answer' in m)) return null
              const answer = typeof m.Answer === 'string' ? { text: m.Answer } : m.Answer
              const streaming = s.pending && group.index === s.items.length - 1
              if (!answer.text)
                return streaming && !back ? (
                  <div key={group.index} className="responding" role="status">
                    <LoaderCircle className="spin" />
                    {t('responding')}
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
            <Composer {...props} placeholder={props.showKeyHints === false ? '' : undefined} />
          </div>
        </div>
        {back && (
          <button
            className="bottom"
            title={t('jumpBottom')}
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
          name={t('resizePreview')}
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
          {Trace && (selected.trace || selected.image) ? (
            <Trace key={s.preview} value={selected} close={toggle} zoom={zoom} />
          ) : (
            <Preview
              key={`${s.preview}:${props.maskPreviews}`}
              selected={selected}
              mask={props.maskPreviews}
            >
              <button
                className="icon"
                title={expanded ? t('restore') : t('maximize')}
                onClick={() => (narrow ? toggle() : setFull(!full))}
              >
                {expanded ? <Minimize /> : <Maximize />}
              </button>
              {narrow && (
                <button className="icon" title={t('close')} onClick={toggle}>
                  <X />
                </button>
              )}
            </Preview>
          )}
        </section>
      )}
    </div>
  )
}
