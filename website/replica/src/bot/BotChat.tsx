import { memo, useEffect, useLayoutEffect, useRef, useState, type Dispatch, type ReactNode } from 'react'
import type { BotDocument } from 'desktop:bot-files'
import {
  ArrowUpRight, Check, ChevronDown, ChevronRight, Download, Ellipsis, FileText, LoaderCircle,
  Plus, Workflow, X,
} from 'lucide-react'
import { Composer, UserMessage, type ConversationProps } from '../Conversation'
import { CopyButton, Menu, Status, useText, useWidth } from '../controls'
import { Answer } from '../RichText'
import type { Session } from '../simulation'
import type { Attachment, Bot, DemoAction, Job } from './demo'
import './output.css'
import { BotStatus } from './BotStatus'

function Files({ files, zoom, remove }: {
  files: Attachment[]
  zoom: (url: string) => void
  remove?: (file: Attachment) => void
}) {
  const zh = useText().language === 'zh-CN'
  if (!files.length) return null
  return (
    <div className="bot-files">
      {files.map((file) => (
        <div key={file.url}>
          {file.image ? (
            <button title={`${zh ? '预览' : 'Preview'} ${file.name}`} onClick={() => zoom(file.url)}>
              <img src={file.url} alt="" /><span>{file.name}</span>
            </button>
          ) : (
            <a href={file.url} download={file.name} title={`${zh ? '下载' : 'Download'} ${file.name}`}>
              <FileText /><span>{file.name}</span><Download />
            </a>
          )}
          {remove && <button title={`${zh ? '移除' : 'Remove'} ${file.name}`} onClick={() => remove(file)}><X /></button>}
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
  const t = useText()
  const zh = t.language === 'zh-CN'
  return (
    <div className="bot-document">
      <button className="bot-document-open" aria-haspopup="dialog" title={`${zh ? '打开' : 'Open'} ${file.name}`}
        onClick={() => reader.current?.showModal()}>
        <span className="bot-paper" aria-hidden="true">{file.name.split('.').at(-1)?.toUpperCase()}</span>
        <span className="bot-document-info">
          <strong>{file.name}</strong>
          <small>{file.size} B</small>
        </span>
        <ArrowUpRight />
      </button>
      <button className="icon" aria-expanded={expanded} title={zh ? '更多操作' : 'More'} aria-label={`${file.name} · ${zh ? '更多操作' : 'More'}`}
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
            <button className="icon" title={t('close')} onClick={() => reader.current?.close()}><X /></button>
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
  const t = useText()
  const zh = t.language === 'zh-CN'
  const body = useRef<HTMLDivElement>(null)
  const width = useWidth(body)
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
      setFeedback({ file, message: t('copied') })
    } catch {
      setFeedback({ file, message: t('clipboard') })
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
  return (
    <div className="body" ref={body}>
      <div ref={pane} className="pane bot-chat" style={props.full && !row.hidden ? { display: 'none' } : undefined}>
        <div className="bot-head">
          {avatar}
          <button className="bot-name" title={zh ? '编辑 Bot 资料' : 'Bot profile'} onClick={props.profile}>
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
              <div className="bot-greeting">{zh ? '我可以帮你整理工作区进展，或安排独立会话处理任务。' : 'Ask me to summarize progress or assign a task to a separate session.'}</div>
            )}
            {bot.messages.map((m, i) => {
              const files = m.files && <Files files={m.files} zoom={zoom} />
              return m.user ? (
                <UserMessage key={i}>{m.text}{files}</UserMessage>
              ) : (
                <div className="reply" key={i}>
                  <Answer text={m.text} />
                  {m.documents && (
                    <div className="bot-documents">
                      {m.documents.map((file) => (
                        <DocumentCard key={file.name} file={file} expanded={documentMenu?.file === file}
                          setMenu={setDocumentMenu} feedback={feedback?.file === file ? feedback.message : undefined} />
                      ))}
                    </div>
                  )}
                  {m.session && peers.filter(s => s.id === m.session).map(peer => (
                    <button className="session-link" key={peer.id} onClick={() => open(peer.id)}>
                      <Status row={peer} /><span>{peer.title}</span><ArrowUpRight />
                    </button>
                  ))}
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
            placeholder={target ? (zh ? `追加指令给「${target.title}」` : `Follow up: ${target.title}`) : bot.target === 'new' ? (zh ? '描述要交给新会话的任务…' : 'Describe the new task…') : (zh ? `发消息给 ${row.title}…` : `Message ${row.title}…`)}
            attach={() => input.current?.click()}
            attachments={<Files files={bot.files} zoom={zoom} remove={(f) => {
              URL.revokeObjectURL(f.url)
              patch({ files: bot.files.filter((file) => file !== f) })
            }} />}
            actions={
              <button className={'bot-target' + (bot.target ? ' chosen' : '')} title={zh ? '选择委派方式' : 'Assignment target'}
                disabled={!!bot.replyAt} onClick={(e) => setPicker(picker ? undefined : e.currentTarget)}>
                <Workflow /><span>{target?.title ?? (bot.target === 'new' ? t('newChat') : zh ? '自动委派' : 'Auto')}</span><ChevronDown />
              </button>
            }
          />
        </div>
        {documentMenu && (
          <Menu anchor={documentMenu} dismiss={() => setDocumentMenu(undefined)}>
            <button onClick={() => copyDocument('name')}>{zh ? '复制文件名' : 'Copy filename'}</button>
            <button onClick={() => copyDocument('text')}>{zh ? '复制内容' : 'Copy contents'}</button>
            <a className="download-file" download={documentMenu.file.name} href={documentMenu.file.url} onClick={() => setDocumentMenu(undefined)}>{zh ? '下载文件' : 'Download file'}</a>
          </Menu>
        )}
        {picker && (
          <Menu anchor={{ name: 'target', button: picker }} dismiss={() => setPicker(undefined)}>
            <div className="bot-options">
              <button onClick={() => select()}><Workflow /><span>{zh ? '自动判断' : 'Auto'}</span>{!bot.target && <Check />}</button>
              <button onClick={() => select('new')}><Plus /><span>{t('newChat')}</span>{bot.target === 'new' && <Check />}</button>
              <hr />
              <small>{zh ? '追加到已有会话' : 'Follow up in a session'}</small>
              {peers.filter((s) => !s.gallery && !s.settled).map((s) => (
                <button key={s.id} title={s.title} onClick={() => select(s.id)} disabled={s.status === 'Working' || s.status === 'Blocked'}>
                  <Status row={s} /><span>{s.title}</span>{target === s && <Check />}
                </button>
              ))}
            </div>
          </Menu>
        )}
      </div>
      <BotStatus {...props} stopJob={id => dispatch({ type: 'stop', id })} width={width} peers={peers} jobs={jobs} open={open} />
    </div>
  )
}
