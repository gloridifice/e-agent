import { useEffect, useRef, useState, type PointerEvent } from 'react'
import { ArrowUp, Zap } from 'lucide-react'
import { Popover } from './Popover'

export function SendButton({ working, ready, send, stop }: {
  working: boolean; ready: boolean; send: (afterTurn: boolean) => void; stop: () => void
}) {
  const hold = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const [menu, setMenu] = useState<HTMLElement>()
  function open(button: HTMLButtonElement) {
    cancel()
    setMenu(button.closest<HTMLElement>('.composer') ?? button)
  }
  const close = () => setMenu(undefined)
  function cancel() {
    clearTimeout(hold.current)
    hold.current = undefined
  }
  useEffect(() => {
    if (!working) close()
    return cancel
  }, [working])
  function press(event: PointerEvent<HTMLButtonElement>) {
    if (!working || !event.isPrimary || event.button !== 0) return
    const button = event.currentTarget
    button.setPointerCapture(event.pointerId)
    cancel()
    hold.current = setTimeout(() => open(button), 450)
  }
  return <>
    <button className="send" aria-label={working ? 'Steering' : 'Send'} disabled={!ready && !working}
      aria-haspopup={working ? 'dialog' : undefined} aria-expanded={working ? !!menu : undefined}
      onPointerDown={press} onPointerUp={cancel} onPointerCancel={cancel} onLostPointerCapture={cancel}
      onContextMenu={event => { if (working) { event.preventDefault(); open(event.currentTarget) } }}
      onKeyDown={event => { if (working && event.key === 'ArrowDown') { event.preventDefault(); open(event.currentTarget) } }}
      onClick={() => { if (!menu && ready) send(false) }}>
      {working ? <Zap /> : <ArrowUp />}
    </button>
    {working && menu && <Popover anchor={menu} label="Send options" close={close}>
      <div className="send-options">
        <button disabled={!ready} onClick={() => { close(); send(true) }}>AfterTurn</button>
        <button className="error" onClick={() => { close(); stop() }}>Stop</button>
      </div>
    </Popover>}
  </>
}
