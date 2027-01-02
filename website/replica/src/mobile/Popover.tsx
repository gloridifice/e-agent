import { useLayoutEffect, useRef, type ReactNode } from 'react'

export function Popover({ anchor, label, close, children }: {
  anchor: HTMLElement; label: string; close: () => void; children: ReactNode
}) {
  const card = useRef<HTMLDivElement>(null)
  const pressedOutside = useRef(false)
  useLayoutEffect(() => {
    const el = card.current!
    const layer = el.parentElement!
    function place() {
      const frame = layer.getBoundingClientRect()
      const target = anchor.getBoundingClientRect()
      // Desktop previews scale the whole phone, but layout uses logical pixels.
      const scale = frame.width / layer.clientWidth
      const above = (target.top - frame.top) / scale - 8
      const below = (frame.bottom - target.bottom) / scale - 8
      const up = above >= el.scrollHeight || above > below
      el.style.maxHeight = `${Math.max(0, (up ? above : below) - 6)}px`
      el.style.top = up ? 'auto' : `${layer.clientHeight - below}px`
      el.style.bottom = up ? `${layer.clientHeight - above}px` : 'auto'
      el.style.right = `${Math.max(12, (frame.right - target.right) / scale)}px`
      el.style.transformOrigin = up ? 'bottom right' : 'top right'
    }
    const resize = new ResizeObserver(place)
    resize.observe(layer)
    resize.observe(anchor)
    place()
    function dismiss(event: KeyboardEvent) {
      if (event.key === 'Escape') { close(); anchor.focus({ preventScroll: true }) }
    }
    function outside(event: PointerEvent) {
      if (!layer.contains(event.target as Node)) close()
    }
    document.addEventListener('keydown', dismiss)
    document.addEventListener('pointerdown', outside)
    return () => {
      resize.disconnect()
      document.removeEventListener('keydown', dismiss)
      document.removeEventListener('pointerdown', outside)
    }
  }, [anchor, close])
  // The release of a long press can generate a click over the newly opened layer.
  return <div className="popover-layer"
    onPointerDown={event => { pressedOutside.current = event.currentTarget === event.target }}
    onClick={event => { if (pressedOutside.current && event.target === event.currentTarget) close() }}>
    <div ref={card} className="popover" role="dialog" aria-label={label}>{children}</div>
  </div>
}
