import { useEffect, useRef, useState, useSyncExternalStore } from 'react'

export const moods = {
  idle: { label: '待机', dwell: 3400 },
  think: { label: '思考', dwell: 2400 },
  work: { label: '执行', dwell: 3600 },
  wait: { label: '待确认', dwell: 2500 },
  done: { label: '完成', dwell: 2000 },
  error: { label: '出错', dwell: 2000 },
  sleep: { label: '休眠', dwell: 3100 },
}
export type Mood = keyof typeof moods
export function rowLabel(mood: Mood) {
  return mood === 'idle' ? '空闲' : moods[mood].label
}

const reduced = matchMedia('(prefers-reduced-motion: reduce)')
function subscribe(notify: () => void) {
  reduced.addEventListener('change', notify)
  return () => reduced.removeEventListener('change', notify)
}
function useReducedMotion() {
  return useSyncExternalStore(subscribe, () => reduced.matches)
}

export function useGaze(enabled = true) {
  const reduce = useReducedMotion()
  useEffect(() => {
    if (reduce || !enabled) return
    const faces = () => document.querySelectorAll<SVGSVGElement>('.character[data-live]')
    let frame = 0
    function reset() {
      cancelAnimationFrame(frame)
      faces().forEach((face) => {
        face.style.removeProperty('--x')
        face.style.removeProperty('--y')
      })
    }
    function move({ clientX, clientY, pointerType }: PointerEvent) {
      if (pointerType === 'touch') return
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(() => {
        const targets = Array.from(faces(), (face) => ({ face, box: face.getBoundingClientRect() }))
        for (const { face, box } of targets) {
          const dx = clientX - box.left - box.width / 2
          const dy = clientY - box.top - box.height / 2
          const radius = Math.max(92, box.width, Math.hypot(dx, dy))
          face.style.setProperty('--x', String(dx / radius))
          face.style.setProperty('--y', String(dy / radius))
        }
      })
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('blur', reset)
    document.documentElement.addEventListener('pointerleave', reset)
    return () => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('blur', reset)
      document.documentElement.removeEventListener('pointerleave', reset)
      reset()
    }
  }, [enabled, reduce])
  return reduce
}

export function useBlink(mood?: Mood) {
  const eyes = useRef<SVGGElement>(null)
  const reduce = useReducedMotion()
  useEffect(() => {
    if (reduce || !mood || !['idle', 'think', 'wait', 'work'].includes(mood)) return
    let blink: Animation | undefined
    const schedule = () => window.setTimeout(() => {
      if (!document.hidden) {
        blink = eyes.current?.animate([
          { transform: 'scale(1)', easing: 'ease-in' },
          { transform: 'scale(1.1, .23)', offset: .28 },
          { transform: 'scale(1.1, .23)', offset: .37, easing: 'ease-out' },
          { transform: 'scale(1)' },
        ], 240)
      }
      timer = schedule()
    }, (mood === 'work' ? 4200 : 2400) + Math.random() * 3400)
    let timer = schedule()
    return () => {
      clearTimeout(timer)
      blink?.cancel()
    }
  }, [mood, reduce])
  return eyes
}

export function useReaction(mood: Mood) {
  const [tap, setTap] = useState<{ mood: Mood }>()
  useEffect(() => {
    if (!tap) return
    const timer = window.setTimeout(() => setTap(undefined), 680)
    return () => clearTimeout(timer)
  }, [tap])
  return [tap?.mood === mood ? 'poke' : mood, () => setTap({ mood })] as const
}
