import { Fragment, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  ArrowLeft, Check, ChevronUp, ClipboardPaste, Copy, Image, LoaderCircle,
  MessageSquare, Paperclip, Plus, ShieldCheck, X,
} from 'lucide-react'
import Markdown from 'react-markdown'
import { Mark, modelName, Sheet, type Route } from './Picker'
import { finishWork, type Conversation, type Tool, type Turn } from './samples'
import { CompactActivities } from '../compact/CompactActivities'
import { Locale } from '../controls'
import { translate } from '../i18n'
import { SendButton } from './SendButton'

const english = translate('en')

function CompactTools({ tools, inspect }: { tools: Tool[]; inspect: (tool: Tool) => void }) {
  const calls = tools.map((value, index) => ({ value, index }))
    .filter(({ value }) => !value.thinking || (value.timing === 'Running' && value.detail.trim()))
  if (!calls.length) return null
  return <Locale.Provider value={english}>
    <div className="e-replica mobile-tools">
      <CompactActivities rows={[calls]} selected={-1} previewOpen={false} started={0}
        closed={!calls.some(call => call.value.timing === 'Running')} pick={index => inspect(tools[index])}
        zoom={src => inspect(tools.find(tool => tool.image === src)!)} />
    </div>
  </Locale.Provider>
}

function CopyText({ text, time }: { text: string; time?: string }) {
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 1500)
    return () => clearTimeout(timer)
  }, [copied])
  return <button className="icon-action copy" aria-label={copied ? 'Copied' : 'Copy'} onClick={async () => {
    await navigator.clipboard.writeText(text)
    setCopied(true)
  }}>
    {copied ? <Check size={16} /> : <Copy size={16} />}
    {time ? <time>{time}</time> : copied && 'Copied'}
  </button>
}

function Exchange({ turn, inspect }: { turn: Turn; inspect: (tool: Tool) => void }) {
  const [actions, showActions] = useState(false)
  const { prompt, tools, answer, time } = turn
  return <Fragment>
    <div className="outgoing stack">
      <button className="bubble" aria-expanded={actions} onClick={() => showActions(!actions)}>{prompt}</button>
      {actions && <CopyText text={prompt} />}
    </div>
    {tools && <CompactTools tools={tools} inspect={inspect} />}
    {answer && <div className="reply"><Markdown>{answer}</Markdown><CopyText text={answer} time={time} /></div>}
  </Fragment>
}

function Preview({ tool, close }: { tool: Tool; close: () => void }) {
  return <section className="preview stack">
    <header><button className="icon-action" aria-label="Back" onClick={close}><ArrowLeft /></button><h2>Preview</h2><CopyText text={tool.detail} /></header>
    {tool.image ? <img src={tool.image} alt={tool.label} /> : <pre className="scroll">{tool.detail}</pre>}
    <footer><button className="raised" onClick={close}><ArrowLeft size={18} />Back</button></footer>
  </section>
}

const attachmentChoices = [
  ['Image', Image],
  ['Clipboard image', ClipboardPaste],
  ['File', Paperclip],
] as const

function Attachments({ files, update, close }: { files: string[]; update: (files: string[]) => void; close: () => void }) {
  return <Sheet title="Attachments" close={close}>
    <div className="attachments stack">
      <small>Files upload only when you send the message.</small>
      <div className="attachment-choices">
        {attachmentChoices.map(([label, Icon]) => <button key={label} onClick={() => update([...files, label])}>
          <span><Icon size={32} /></span>{label}
        </button>)}
      </div>
      {!!files.length && <div className="rule">Attached to this draft</div>}
      {files.map((name, i) => <div className="row" key={i}><small className="grow">{name} #{i + 1} · 128 B</small>
        <button className="danger" onClick={() => update(files.filter((_, index) => index !== i))}>Remove</button>
      </div>)}
    </div>
  </Sheet>
}

export function Chat({ chat, update, route, pick, back, preview, inspect }: {
  chat: Conversation; update: (patch: Partial<Conversation>) => void; route: Route
  pick: () => void; back: () => void; preview?: Tool; inspect: (tool?: Tool) => void
}) {
  const [attachments, attach] = useState(false)
  const [files, setFiles] = useState<string[]>([])
  const [stopping, stop] = useState(false)
  const transcript = useRef<HTMLDivElement>(null)
  const { turns, title, activity, todo, observing, draft = '' } = chat
  useLayoutEffect(() => {
    const list = transcript.current!
    list.scrollTop = list.scrollHeight
  }, [turns.length, activity])
  const working = activity === 'working'
  useEffect(() => { if (!working) stop(false) }, [working])
  function send(afterTurn: boolean) {
    if (!draft.trim()) return
    const now = Date.now()
    const submitted = { draft: '', todo: false, updatedAt: now, startedAt: chat.startedAt ?? now, finishAt: chat.finishAt ?? now + 8000 }
    if (afterTurn) {
      update({ ...submitted, queue: [...(chat.queue ?? []), draft] })
    } else {
      const turn: Turn = { prompt: draft, answer: '', time: '' }
      if (!working) turn.tools = [{ label: 'Bash git status --short', detail: '$ git status --short', timing: 'Running', startedAt: Date.now() }]
      update({ ...submitted, title: turns.length ? title : draft.trim(), turns: [...turns, turn], activity: 'working' })
    }
    setFiles([])
  }
  return <section className="workspace stack">
    <header>
      <button className="icon-action" aria-label="Back" onClick={back}><ArrowLeft /></button>
      <h2 className="truncate">{title}</h2>
      {activity && <LoaderCircle size={17} className="spin" role="img" aria-label={working ? 'Working' : 'Approval needed'} aria-hidden={false} />}
      {!attachments && <button className={todo ? 'icon-action warning' : 'icon-action'} aria-label={todo ? 'Clear to-do' : 'Mark as to-do'} onClick={() => update({ todo: !todo })} aria-pressed={!!todo}>
        <span className="todo-icon" />
      </button>}
    </header>
    <div className="transcript scroll" ref={transcript} onScroll={e => e.currentTarget.classList.toggle('scrolled', e.currentTarget.scrollTop > 16)}>
      {!turns.length && <div className="empty stack"><MessageSquare size={28} /><h2>Start a conversation</h2><small>Ask a question or describe a task.</small></div>}
      {turns.map((turn, i) => <Exchange key={i} turn={turn} inspect={inspect} />)}
    </div>
    {observing ? <div className="observe row"><small>Observing</small><button className="primary" onClick={() => update({ observing: false })}>Take control</button></div>
      : <div className="dock">
        {activity === 'approval' ? <div className="approval stack">
          <h2 className="row"><ShieldCheck size={19} className="accent" />Grant permission once</h2>
          <p>Hidden on this device. Review on the host before approving.</p>
          <div className="row">
            <button className="danger" onClick={() => update(finishWork(chat, 'Permission denied.'))}>Deny</button>
            <button className="primary" onClick={() => update(finishWork(chat, 'Permission granted once.'))}>Allow once</button>
          </div>
        </div> : working && stopping ? <div className="confirm stack">
          <h2>Stop this conversation?</h2>Interrupt the current task and its subtasks, and cancel queued messages.
          <div className="row"><button className="danger" onClick={() => {
            update(finishWork({ ...chat, queue: [] }, 'Stopped'))
            stop(false)
          }}>Stop all</button><button className="raised" onClick={() => stop(false)}>Keep running</button></div>
        </div> : <>
        {chat.queue?.map((prompt, i) => <div className="queued row" key={i}>
          <small>AfterTurn</small><span className="grow truncate">{prompt}</span>
          <button className="icon-action" aria-label="Withdraw" onClick={() => update({ queue: chat.queue?.filter((_, n) => n !== i) })}><X size={16} /></button>
        </div>)}
        <div className="composer">
          <textarea rows={1} value={draft} aria-label="Message" placeholder="Message · @ for project files" onChange={e => update({ draft: e.target.value })} />
          <div className="row">
            <button className="icon-action" aria-label="Attachments" onClick={() => attach(true)}><Plus />{files.length || ''}</button>
            <button className="choose" aria-label="Choose a model" onClick={pick}>
              <Mark agent={route.agent} size={17} /><span className={route.model ? 'truncate condensed' : 'truncate'}>{modelName(route)}</span><ChevronUp size={15} />
            </button>
            <SendButton working={working} ready={!!draft.trim()} send={send} stop={() => stop(true)} />
          </div>
        </div>
        </>}
      </div>}
    {attachments && <Attachments files={files} update={setFiles} close={() => attach(false)} />}
    {preview && <Preview tool={preview} close={() => inspect(undefined)} />}
  </section>
}
