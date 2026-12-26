import { memo, useEffect, useLayoutEffect, useRef, useState, type Dispatch, type ReactNode } from 'react'
import {
  ArrowUpRight, Check, ChevronDown, ChevronRight, Download, Ellipsis, FileText, GitBranch, LoaderCircle,
  MessageSquarePlus, Plus, Square, Workflow, X,
} from 'lucide-react'
import { Composer, UserMessage, type ConversationProps } from '../Conversation'
import { AgentIcon, CopyButton, Menu, Status } from '../controls'
import { Answer } from '../RichText'
import type { Session } from '../simulation'
import type { Attachment, Bot, BotDocument, DemoAction, Job } from './demo'
import './output.css'

function Files({ files, zoom, remove }: {
  files: Attachment[]
  zoom: (url: string) => void
  remove?: (file: Attachment) => void
}) {
  if (!files.length) return null
  return (
    <div className="bot-files">
      {files.map((file) => (
        <div key={file.url}>
          {file.image ? (
            <button title={`预览 ${file.name}`} onClick={() => zoom(file.url)}>
              <img src={file.url} alt="" /><span>{file.name}</span>
            </button>
          ) : (
            <a href={file.url} download={file.name} title={`下载 ${file.name}`}>
              <FileText /><span>{file.name}</span><Download />
            </a>
          )}
          {remove && <button title={`移除 ${file.name}`} onClick={() => remove(file)}><X /></button>}
        </div>
      ))}
    </div>
  )
}

type DocumentMenu = { name: 'file'; button: HTMLButtonElement; file: BotDocument }

const DocumentCard = memo(function DocumentCard({ file, expanded, setMenu, feedback }: {
  file: BotDocument
  expanded: boolean
  setMenu: (menu?: DocumentMenu) => void
  feedback?: string
}) {
  const reader = useRef<HTMLDialogElement>(null)
  return (
    <div className="bot-document">
      <button className="bot-document-open" aria-haspopup="dialog" title={`打开 ${file.name}`}
        onClick={() => reader.current?.showModal()}>
        <span className="bot-paper" aria-hidden="true">{file.name.split('.').at(-1)?.toUpperCase()}</span>
        <span className="bot-document-info">
          <strong>{file.name}</strong>
          <small>{new Blob([file.text]).size} B</small>
        </span>
        <ArrowUpRight />
      </button>
      <button className="icon" aria-expanded={expanded} title="更多操作" aria-label={`${file.name} 的更多操作`}
        onClick={(e) => setMenu(expanded ? undefined : { name: 'file', button: e.currentTarget, file })}>
        <Ellipsis />
      </button>
      <span role="status">{feedback}</span>
      <dialog className="bot-sheet bot-reader" aria-label={file.name} ref={reader}
        onKeyDown={(e) => e.stopPropagation()}
        onClick={(e) => { if (e.target === e.currentTarget) e.currentTarget.close() }}>
        <div>
          <div className="sheet-title">
            {file.name}
            <button className="icon" title="关闭" onClick={() => reader.current?.close()}><X /></button>
          </div>
          <div className="sheet-content" tabIndex={0}><Answer text={file.text} /></div>
        </div>
      </dialog>
    </div>
  )
})

interface Props extends ConversationProps {
  bot: Bot
  progress: string
  avatar: ReactNode
  peers: Session[]
  jobs: Record<string, Job>
  open: (id: string) => void
  dispatch: Dispatch<DemoAction>
  profile: () => void
}

export function BotChat(props: Props) {
  const { row, bot, peers, dispatch, jobs, avatar, progress, open, zoom, scrolls } = props
  const input = useRef<HTMLInputElement>(null)
  const pane = useRef<HTMLDivElement>(null)
  const log = useRef<HTMLDivElement>(null)
  const [picker, setPicker] = useState<HTMLElement>()
  const [documentMenu, setDocumentMenu] = useState<DocumentMenu>()
  const [feedback, setFeedback] = useState<{ file: BotDocument; message: string }>()
  useEffect(() => {
    if (!feedback) return
    const timer = setTimeout(() => setFeedback(undefined), 1500)
    return () => clearTimeout(timer)
  }, [feedback])
  async function copyDocument(field: 'name' | 'text') {
    if (!documentMenu) return
    const { button, file } = documentMenu
    setDocumentMenu(undefined)
    button.focus({ preventScroll: true })
    try {
      await navigator.clipboard.writeText(file[field])
      setFeedback({ file, message: field === 'name' ? '已复制文件名' : '已复制内容' })
    } catch {
      setFeedback({ file, message: '请允许访问剪贴板' })
    }
  }
  const patch = (patch: Partial<Bot>) => dispatch({ type: 'bot', id: row.id, patch })
  const target = peers.find((s) => s.id === bot.target)
  function select(target?: string) {
    setPicker(undefined)
    patch({ target })
    pane.current?.querySelector('textarea')?.focus()
  }
  useLayoutEffect(() => {
    log.current!.scrollTop = scrolls.get(row.id) ?? 0
  }, [row.id, scrolls])
  useLayoutEffect(() => {
    if (bot.replyAt) log.current!.scrollTop = 0
  }, [bot.replyAt])
  function reference(peer: Session) {
    const job = jobs[peer.id]
    return (
      <div className="bot-reference">
        <button title={`打开会话：${peer.title}`} onClick={() => open(peer.id)}>
          <AgentIcon agent={peer.agent} />
          <span className="ref-info">
            <strong>{peer.title}<ArrowUpRight /></strong>
            <small>{peer.model ?? peer.agent} {job && <><GitBranch />{job.branch}</>}</small>
          </span>
          {job?.finishAt && <span className="ref-working"><LoaderCircle className="spin" />运行中</span>}
        </button>
        <button className="icon" title="追加指令" disabled={!!bot.replyAt} onClick={() => select(peer.id)}>
          <MessageSquarePlus />
        </button>
        {job?.finishAt && (
          <button className="icon" title="停止任务" onClick={() => dispatch({ type: 'stop', id: peer.id })}>
            <Square />
          </button>
        )}
      </div>
    )
  }
  return (
    <div className="body">
      <div ref={pane} className="pane bot-chat">
        <div className="bot-head">
          {avatar}
          <button className="bot-name" title="编辑 Bot 资料" onClick={props.profile}>
            <strong>{row.title}</strong><ChevronRight />
          </button>
        </div>
        <div className="transcript" ref={log} onScroll={(e) => {
          if (documentMenu) setDocumentMenu(undefined)
          const y = e.currentTarget.scrollTop
          if (y < -24) scrolls.set(row.id, y)
          else scrolls.delete(row.id)
        }}>
          <div className="flow">
            {!bot.messages.length && (
              <div className="bot-greeting">我是 {row.title}。我可以帮你整理工作区进展，或安排独立会话处理任务。</div>
            )}
            {bot.messages.map((m, i) => {
              const peer = m.session && peers.find((s) => s.id === m.session)
              const files = m.files && <Files files={m.files} zoom={zoom} />
              return m.user ? (
                <UserMessage key={i}>{m.text}{files}</UserMessage>
              ) : (
                <div className="reply" key={i}>
                  <Answer text={m.text} image={m.images && (({ src, alt }) => {
                    const url = typeof src === 'string' && m.images?.get(src)
                    return url ? (
                      <button className="bot-inline-image" title={`放大 ${alt}`} onClick={() => zoom(url)}>
                        <img src={url} alt={alt} />
                      </button>
                    ) : null
                  })} />
                  {m.documents && (
                    <div className="bot-documents">
                      {m.documents.map((file) => (
                        <DocumentCard key={file.name} file={file} expanded={documentMenu?.file === file}
                          setMenu={setDocumentMenu} feedback={feedback?.file === file ? feedback.message : undefined} />
                      ))}
                    </div>
                  )}
                  {peer && reference(peer)}
                  <div className="meta"><CopyButton text={m.text} /><time>{m.time}</time></div>
                </div>
              )
            })}
          </div>
        </div>
        <div className="bot-foot">
          {progress && <div className="bot-progress" role="status"><LoaderCircle className="spin" />{progress}</div>}
          <input type="file" hidden multiple ref={input} onChange={(e) => {
            const files = Array.from(e.target.files ?? [], (file) => ({
              name: file.name, image: file.type.startsWith('image/'), url: URL.createObjectURL(file),
            }))
            patch({ files: [...bot.files, ...files] })
            e.target.value = ''
          }} />
          <Composer
            {...props}
            placeholder={target ? `追加指令给「${target.title}」` : bot.target === 'new' ? '描述要交给新会话的任务…' : `发消息给 ${row.title}…`}
            attach={() => input.current?.click()}
            attachments={<Files files={bot.files} zoom={zoom} remove={(f) => {
              URL.revokeObjectURL(f.url)
              patch({ files: bot.files.filter((file) => file !== f) })
            }} />}
            actions={
              <button className={'bot-target' + (bot.target ? ' chosen' : '')} title="选择委派方式"
                disabled={!!bot.replyAt} onClick={(e) => setPicker(picker ? undefined : e.currentTarget)}>
                <Workflow /><span>{target?.title ?? (bot.target === 'new' ? '新建主会话' : '自动委派')}</span><ChevronDown />
              </button>
            }
          />
        </div>
        {documentMenu && (
          <Menu anchor={documentMenu} dismiss={() => setDocumentMenu(undefined)}>
            <button onClick={() => copyDocument('name')}>复制文件名</button>
            <button onClick={() => copyDocument('text')}>复制内容</button>
          </Menu>
        )}
        {picker && (
          <Menu anchor={{ name: 'target', button: picker }} dismiss={() => setPicker(undefined)}>
            <div className="bot-options">
              <button onClick={() => select()}><Workflow /><span>自动判断</span>{!bot.target && <Check />}</button>
              <button onClick={() => select('new')}><Plus /><span>新建主会话</span>{bot.target === 'new' && <Check />}</button>
              <hr />
              <small>追加到已有会话</small>
              {peers.filter((s) => !s.gallery && !s.settled).map((s) => (
                <button key={s.id} title={s.title} onClick={() => select(s.id)} disabled={s.pending || s.status === 'Blocked'}>
                  <Status row={s} /><span>{s.title}</span>{target === s && <Check />}
                </button>
              ))}
            </div>
          </Menu>
        )}
      </div>
    </div>
  )
}
