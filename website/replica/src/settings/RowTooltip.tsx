import { useEffect, useRef, type RefObject } from 'react'

export function RowTooltip({ owner }: { owner: RefObject<HTMLDialogElement | null> }) {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const root = owner.current!
    const tip = ref.current!
    const selector = '.property[aria-description], [data-tip]'
    let active: HTMLElement | null = null
    let timer: number | undefined
    function hide() {
      clearTimeout(timer)
      active = null
      tip.hidden = true
    }
    function show(e: Event) {
      const target = e.target as Element
      const row = target.closest<HTMLElement>(selector)
      if (row === active) return
      hide()
      if (!row || (e.type === 'focusin' && !target.matches(':focus-visible'))) return
      active = row
      timer = window.setTimeout(() => {
        if (!row.isConnected) return hide()
        const bounds = row.getBoundingClientRect()
        tip.textContent = row.dataset.tip ?? row.getAttribute('aria-description')
        tip.hidden = false
        const x = e instanceof PointerEvent ? e.clientX : bounds.left
        const y = e instanceof PointerEvent ? e.clientY + 16 : bounds.bottom + 4
        tip.style.left = `${Math.max(8, Math.min(x, innerWidth - tip.offsetWidth - 8))}px`
        tip.style.top = `${y + tip.offsetHeight > innerHeight - 8 ? Math.max(8, bounds.top - tip.offsetHeight - 4) : y}px`
      }, e.type === 'focusin' ? 0 : 500)
    }
    function browse(e: KeyboardEvent) {
      if (!['ArrowLeft', 'ArrowRight'].includes(e.key) || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return
      if ((e.target as Element).closest('input,textarea,select,[role=menu],.segments,.choices')) return
      const rows = [...root.querySelectorAll<HTMLElement>(selector)].filter(el => el.getClientRects().length && !el.matches(':disabled'))
      if (!rows.length) return
      e.preventDefault()
      const index = rows.indexOf(active ?? document.activeElement as HTMLElement)
      const next = e.key === 'ArrowRight' ? index + 1 : index <= 0 ? rows.length - 1 : index - 1
      const row = rows[next % rows.length]
      if (row.tabIndex < 0) row.tabIndex = -1
      row.scrollIntoView({ block: 'nearest' })
      row.focus({ preventScroll: true })
    }
    const controller = new AbortController()
    const { signal } = controller
    root.addEventListener('pointerover', show, { signal })
    root.addEventListener('focusin', show, { signal })
    root.addEventListener('keydown', browse, { signal })
    for (const name of ['pointerdown', 'pointerleave', 'focusout']) root.addEventListener(name, hide, { signal })
    root.addEventListener('scroll', hide, { capture: true, signal })
    window.addEventListener('resize', hide, { signal })
    return () => { controller.abort(); hide() }
  }, [owner])
  return <div className="row-tooltip" role="tooltip" hidden ref={ref} />
}
