import {
  createContext,
  useContext,
  useLayoutEffect,
  useEffect,
  useState,
  useRef,
  type ReactNode,
  type RefObject,
  type PointerEvent,
} from 'react'
import { Check, CircleAlert, CircleCheck, Copy, Hourglass, LoaderCircle, Pencil, X } from 'lucide-react'
import type { Session, Agent } from './simulation'
import { translate } from './i18n'

const marks = import.meta.glob('../../../crates/e-native-ui/assets/agents/*.svg', {
  eager: true,
  import: 'default',
}) as Record<string, string>
export function AgentIcon({ agent }: { agent: Agent | 'claude' | 'cursor' }) {
  return (
    <i
      className="agent"
      style={{ maskImage: `url("${marks[`../../../crates/e-native-ui/assets/agents/${agent}.svg`]}")` }}
    />
  )
}

export const Locale = createContext(translate('zh-CN'))
export const useText = () => useContext(Locale)
export function useWidth(ref: RefObject<HTMLElement | null>) {
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const el = ref.current!
    const resize = () => setWidth(el.clientWidth)
    resize()
    const observer = new ResizeObserver(resize)
    observer.observe(el)
    return () => observer.disconnect()
  }, [ref])
  return width
}
export function Status({ row }: { row: Session }) {
  return (
    <span className="status">
      {row.status === 'Blocked' ? (
        <CircleAlert className="error" />
      ) : row.status === 'Working' ? (
        <LoaderCircle className="spin" />
      ) : row.children?.length ? (
        <Hourglass className="hourglass" />
      ) : row.status === 'Unread' ? (
        <CircleCheck className="success" />
      ) : row.draft.trim() ? (
        <Pencil size={11} />
      ) : (
        <i />
      )}
    </span>
  )
}
// Mirror the desktop's format_duration_ms after adding the unrounded measurements.
export function duration(ms: number) {
  if (ms < 1000) return ms + 'ms'
  if (ms < 59950) return Math.round(ms / 100) / 10 + 's'
  const seconds = Math.round(ms / 1000)
  const hours = Math.floor(seconds / 3600)
  return (hours ? hours + 'h ' : '') + Math.floor(seconds / 60) % 60 + 'm ' + seconds % 60 + 's'
}

export function Clock({ start, label }: { start: number; label?: string }) {
  const [now, set] = useState(Date.now)
  useEffect(() => {
    const timer = setInterval(() => set(Date.now()), 1000)
    return () => clearInterval(timer)
  }, [])
  return <time>{label && label + ' '}{Math.max(0, Math.floor((now - start) / 1000))}s</time>
}
export function CopyButton({ text, image }: { text?: string; image?: string }) {
  const t = useText()
  const [result, set] = useState('')
  useEffect(() => {
    if (result) {
      const timer = setTimeout(() => set(''), 1500)
      return () => clearTimeout(timer)
    }
  }, [result])
  async function copy() {
    try {
      if (image) {
        const img = new Image()
        img.src = image
        await img.decode()
        const canvas = document.createElement('canvas')
        canvas.width = img.naturalWidth
        canvas.height = img.naturalHeight
        canvas.getContext('2d')!.drawImage(img, 0, 0)
        const blob = await new Promise<Blob>((ok, no) => canvas.toBlob((b) => (b ? ok(b) : no())))
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })])
      } else await navigator.clipboard.writeText(text ?? '')
      set('ok')
    } catch {
      set('error')
    }
  }
  return (
    <button
      className="copy icon"
      title={
        result === 'error'
          ? t('clipboard')
          : result
            ? t('copied')
            : t('copy')
      }
      onClick={copy}
    >
      {result === 'ok' ? <Check className="success" /> : result ? <X className="error" /> : <Copy />}
    </button>
  )
}

export function Divider({
  name,
  onDelta,
  onToggle,
  collapsed = false,
}: {
  name: string
  onDelta: (px: number) => void
  onToggle: () => void
  collapsed?: boolean
}) {
  const drag = useRef<{ x: number; changed: boolean; update: (n: number) => void }>(null)
  function move(e: PointerEvent) {
    if (!drag.current) return
    const d = drag.current,
      delta = e.clientX - d.x
    if (!d.changed && Math.abs(delta) < 3) return
    d.changed = true
    d.update(delta)
  }
  return (
    <button
      className={'divider' + (collapsed ? ' folded' : '')}
      title={name}
      onPointerDown={(e) => {
        if (e.button !== 0) return
        e.currentTarget.setPointerCapture(e.pointerId)
        drag.current = { x: e.clientX, changed: false, update: onDelta }
      }}
      onPointerMove={move}
      onLostPointerCapture={() => (drag.current = null)}
      onPointerUp={() => {
        if (drag.current && !drag.current.changed) onToggle()
        drag.current = null
      }}
      onClick={(e) => {
        if (!e.detail) onToggle()
      }}
      onKeyDown={(e) => {
        if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
          e.preventDefault()
          onDelta(e.key === 'ArrowLeft' ? -16 : 16)
        }
      }}
    />
  )
}

export type Popup =
  'settings' | 'file' | 'edit' | 'view' | 'help' | 'project' | 'tabs' | 'model' | 'effort' | 'add'
export type Anchor = { name: Popup; button: HTMLElement }
export type ContextAnchor = { name: 'context'; button: HTMLElement; x: number; y: number }
export function Menu({ anchor, dismiss, children }: {
  anchor: Anchor | ContextAnchor | { name: 'avatar' | 'target'; button: HTMLElement }
  dismiss: () => void
  children: ReactNode
}) {
  const menu = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = menu.current!,
      root = el.parentElement!
    const place = () => {
      const box = root.getBoundingClientRect(),
        b = anchor.button.getBoundingClientRect()
      const up = ['model', 'effort', 'add', 'target'].includes(anchor.name)
      const context = anchor.name === 'context'
      const x = context ? anchor.x : b.left
      const y = context ? anchor.y : up ? b.top - 5 - el.offsetHeight : b.bottom + 4
      const bottom = context ? Math.min(box.bottom, window.innerHeight) : box.bottom
      el.style.left = Math.max(5, Math.min(box.width - el.offsetWidth - 5, x - box.left)) + 'px'
      el.style.top = Math.max(5, Math.min(bottom - el.offsetHeight - 5, y) - box.top) + 'px'
    }
    const outside = (e: Event) => {
      if (el.contains(e.target as Node)) return
      if (anchor.name === 'context' || !anchor.button.contains(e.target as Node)) dismiss()
    }
    place()
    const observer = new ResizeObserver(place)
    observer.observe(el)
    observer.observe(root)
    if (anchor.name === 'context') observer.observe(document.documentElement)
    document.addEventListener('pointerdown', outside, true)
    return () => {
      observer.disconnect()
      document.removeEventListener('pointerdown', outside, true)
    }
  }, [anchor, dismiss])
  useLayoutEffect(() => {
    menu.current?.focus({ preventScroll: true })
  }, [anchor])
  return (
    <div
      className={anchor.name === 'context' ? 'popup context' : 'popup'}
      ref={menu}
      tabIndex={-1}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation()
          anchor.button.focus()
          dismiss()
          return
        }
        const buttons = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')]
        const i = buttons.indexOf(document.activeElement as HTMLButtonElement)
        const column = buttons[i]?.parentElement
        if (anchor.name === 'model' && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
          e.preventDefault()
          const selector = e.key === 'ArrowLeft' ? '.models .chosen' : '.models>div:last-child button'
          menu.current?.querySelector<HTMLButtonElement>(selector)?.focus()
        }
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          e.preventDefault()
          const list = column ? buttons.filter((b) => b.parentElement === column) : buttons
          const at = list.indexOf(buttons[i])
          const step = e.key === 'ArrowDown' ? 1 : at < 0 ? 0 : -1
          list[(at + step + list.length) % list.length]?.focus()
        }
      }}
    >
      {children}
    </div>
  )
}
