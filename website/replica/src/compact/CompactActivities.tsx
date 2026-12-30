import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  BookOpen, Brain, ChevronRight, FilePenLine, Image, LoaderCircle, Search, Terminal, TestTubeDiagonal, Wrench,
} from 'lucide-react'
import { Activities, ActivityGallery, CallRow, Label, type Call } from '../Activity'
import { Clock, duration } from '../controls'
import type { ActivityProps } from '../Conversation'
import { describe, editStats, shortName, timeline } from './summary'

export const modes = ['reference', 'track'] as const
export const Layout = createContext<{ mode: typeof modes[number]; zh: boolean }>({
  mode: 'track', zh: true,
})
export const activityIcons = {
  read: BookOpen, edit: FilePenLine, thought: Brain, command: Terminal,
  test: TestTubeDiagonal, image: Image, other: Wrench, search: Search,
  view: Image, custom: Wrench,
}

function EditStats({ entries }: { entries: Call[] }) {
  const { added, removed } = editStats(entries)
  if (!added && !removed) return null
  return <span className="stats"><span>+{added}</span> <span>−{removed}</span></span>
}

function useDisclosure() {
  const [expanded, setExpanded] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const anchor = useRef<number | null>(null)
  const keyboardToggle = useRef(false)

  useLayoutEffect(() => {
    const el = root.current!
    const top = anchor.current
    if (top === null) return
    const pane = el.closest('.transcript')!
    const restore = () => { pane.scrollTop += el.getBoundingClientRect().top - top }
    restore()
    anchor.current = null
    if (keyboardToggle.current) {
      el.querySelector<HTMLButtonElement>('button[aria-expanded]')?.focus({ preventScroll: true })
    }

    // A newly visible gallery resizes the bottom-anchored transcript after image decoding.
    const images = el.querySelectorAll<HTMLImageElement>('.gallery img')
    if (!images.length) return
    let canceled = false
    Promise.allSettled(Array.from(images, image => image.decode())).then(() => {
      requestAnimationFrame(() => { if (!canceled) restore() })
    })
    return () => { canceled = true }
  }, [expanded])

  function toggle() {
    anchor.current = root.current!.getBoundingClientRect().top
    keyboardToggle.current = !!root.current!.querySelector('button:focus-visible')
    setExpanded(!expanded)
  }

  return { root, expanded, toggle }
}

function Reference({ rows, selected, pick, zoom, closed, started, previewOpen }: ActivityProps) {
  const { zh } = useContext(Layout)
  const { root, expanded, toggle } = useDisclosure()
  const calls = rows.flat()
  const tools = calls.filter(c => !c.value.thinking)
  const running = tools.findLast(c => c.value.timing === 'Running')
  const current = !closed && tools.at(-1)
  const count = tools.length || calls.length
  const unit = tools.length
    ? (zh ? '工具调用' : count === 1 ? 'tool call' : 'tool calls')
    : (zh ? '个条目' : count === 1 ? 'entry' : 'entries')
  return (
    <div className="compact-group" ref={root}>
      {expanded ? (
        <div className="expanded-calls">
          <button className="disclose" aria-expanded="true" onClick={toggle} title={zh ? '收起' : 'Collapse'}>
            <ChevronRight className="disclosure" />
          </button>
          <Activities rows={rows} closed={false} selected={previewOpen ? selected : -1} pick={pick} zoom={zoom} />
        </div>
      ) : (
        <button className={'summary baseline' + (tools.length ? '' : ' thoughts')} aria-expanded="false" onClick={toggle}>
          {running ? <LoaderCircle className="spin" /> : <ChevronRight className="disclosure" />}
          <span className="clip">
            {current ? <Label value={current.value} /> : <>{tools.length ? <b>{count}</b> : count} {unit}</>}
          </span>
          {running && <Clock start={running.value.startedAt ?? started} />}
        </button>
      )}
    </div>
  )
}

type StepProps = ReturnType<typeof timeline>[number] &
  Pick<ActivityProps, 'selected' | 'pick' | 'zoom'> & { showImages: boolean }

function StepDuration({ entries, busy }: { entries: Call[]; busy: boolean }) {
  const { zh } = useContext(Layout)
  const [, tick] = useState(0)
  useEffect(() => {
    if (!busy) return
    const id = setInterval(() => tick(t => t + 1), 100)
    return () => clearInterval(id)
  }, [busy])
  const now = Date.now()
  let total = 0
  for (const { value: { timing, startedAt } } of entries) {
    if (!timing) return null
    if (timing === 'Running') {
      if (startedAt === undefined) return null
      total += Math.max(0, now - startedAt)
    } else {
      total += timing.Finished
    }
  }
  return <time title={zh ? '累计耗时' : 'Total duration'}>{duration(total)}</time>
}

function Step({ kind, entries, failures, selected, pick, zoom, showImages }: StepProps) {
  const { zh } = useContext(Layout)
  const { root, expanded, toggle } = useDisclosure()
  const first = entries[0]
  const label = describe(entries, zh)
  const Icon = activityIcons[kind]
  const picked = entries.some(c => c.index === selected)
  const running = entries.filter(c => c.value.timing === 'Running')
  const busy = running.length > 0
  const status = running.length > 1
    ? running.length + (zh ? ' 条运行中' : ' running')
    : (zh ? '运行中' : 'Running')
  const hint = kind === 'thought'
    ? first.value.detail
    : [...new Set((busy ? running : entries).map(c => shortName(c, zh)))].join(' · ')
  const showHint = kind !== 'image' && !label.includes(hint) && !(busy && expanded)
  const failure = failures ? failures + (zh ? ' 次失败' : ' failed') : ''
  return (
    <div className="step-item" ref={root}>
      <button
        className={'step step-' + kind}
        aria-expanded={expanded}
        data-running={busy || undefined}
        data-preview={picked || undefined}
        title={[label, busy && status, failure, showHint && hint].filter(Boolean).join(' · ')}
        onClick={toggle}
      >
        <i className="step-icon">
          <Icon />
          {busy && <LoaderCircle className="spin" aria-label={status} aria-hidden={false} role="img" />}
        </i>
        <span className="clip">{label}</span>
        {failure && <span className="trace-failed">{failure}</span>}
        {kind === 'edit' && <EditStats entries={entries} />}
        {showHint && <span className="clip hint">{hint}</span>}
        <ChevronRight className="disclosure" />
        {busy && !expanded && (running.length > 1 || running[0].value.startedAt === undefined) &&
          <span className="working">{status}</span>}
        <StepDuration entries={entries} busy={busy} />
      </button>
      {expanded && (
        <div className="activities step-details">
          {entries.map(entry => (
            <CallRow key={entry.index} row={[entry]} selected={selected} pick={pick} marker={false} />
          ))}
        </div>
      )}
      {(showImages || expanded) && <ActivityGallery calls={entries} zoom={zoom} />}
    </div>
  )
}

export function CompactActivities(props: ActivityProps) {
  const { mode } = useContext(Layout)
  if (mode === 'reference') return <Reference {...props} />
  const { rows, selected, pick, zoom, previewOpen, samplePreview, closed } = props
  const calls = rows.flat()
  const trace = calls[0].value.trace
  const showImages = !closed || calls.some(c => c.index === samplePreview)
  return (
    <div className="compact-group" id={trace && 'batch-' + trace.position}>
      <div className="track">
        {timeline(calls).map(step => (
          <Step key={step.entries[0].index} {...step} selected={previewOpen ? selected : -1}
            pick={pick} zoom={zoom} showImages={showImages} />
        ))}
      </div>
    </div>
  )
}
