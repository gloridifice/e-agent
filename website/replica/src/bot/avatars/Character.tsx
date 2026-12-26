import { ink } from '../colors'
import { useBlink, type Mood } from './motion'
import './character.css'

const outlines = {
  花火原版: 'M48 30C44 2 77 -4 80 30C100 6 125 32 98 48C131 45 133 81 99 79C124 103 95 124 79 98C82 132 45 132 48 98C25 123 3 95 30 79C-4 82 -4 46 30 48C4 26 32 4 48 30Z',
  圆瓣: 'M42 33C43 0 85 0 86 33C118 21 132 63 100 75C122 104 84 129 64 102C44 129 6 104 28 75C-4 63 10 21 42 33Z',
  四叶: 'M64 26C32 -9 -9 32 26 64C-9 96 32 137 64 102C96 137 137 96 102 64C137 32 96 -9 64 26Z',
  涟漪: 'M64 9C71 9 72 18 78 20S91 15 96 20S97 31 101 37S114 40 116 47S110 57 110 64S118 74 116 81S105 85 101 91S102 104 96 108S85 106 78 108S71 119 64 119S56 110 50 108S37 113 32 108S31 97 27 91S14 88 12 81S18 71 18 64S10 54 12 47S23 43 27 37S26 24 32 20S43 22 50 20S57 9 64 9Z',
  星芒: 'M53 15Q64 -3 75 15L86 33Q88 37 93 38L113 43Q131 47 119 61L104 78Q101 81 101 86L102 105Q103 122 86 115L68 107Q64 105 60 107L42 115Q25 122 26 105L27 86Q27 81 24 78L9 61Q-3 47 15 43L35 38Q40 37 42 33Z',
}
export const bloomShapes = Object.keys(outlines) as (keyof typeof outlines)[]
export type Appearance = { shape: keyof typeof outlines; color: string }
type Pose = Mood | 'poke'

// All features share two cubic segments so a change can morph from the current frame.
const open = 'M-3.4 0C-3.4 -8.2 3.4 -8.2 3.4 0C3.4 8.2 -3.4 8.2 -3.4 0'
const wide = 'M-4.6 0C-4.6 -9.6 4.6 -9.6 4.6 0C4.6 9.6 -4.6 9.6 -4.6 0'
const focus = 'M-4.5 -3C-1 -2 1 -2 4.5 -1C4.5 7 -4.5 7 -4.5 -3'
const happy = 'M-6 3C-3 -5 3 -5 6 3C3 -6 -3 -6 -6 3'
const pinch = 'M-5 -6C-2 -4 2 -2 5 0C2 2 -2 4 -5 6'
const closed = 'M-6 0C-3 5 3 5 6 0C3 5 -3 5 -6 0'
const faces: Record<Pose, { left: string; right?: string; mouth: string }> = {
  idle: { left: open, mouth: 'M-8 -2C-4 5 4 5 8 -2C4 5 -4 5 -8 -2' },
  think: {
    left: 'M-4 0C-4 -2 4 -2 4 0C4 5 -4 5 -4 0', right: 'M-3.3 -3C-3.3 -11 3.3 -11 3.3 -3C3.3 5 -3.3 5 -3.3 -3',
    mouth: 'M-2 0C0 -2 5 1 8 -2C5 1 0 -2 -2 0',
  },
  work: { left: focus, mouth: 'M-8 -1C-4 3 4 3 8 -2C4 3 -4 3 -8 -1' },
  wait: { left: wide, mouth: 'M-3 1C-3 -5 3 -5 3 1C3 7 -3 7 -3 1' },
  done: { left: happy, mouth: 'M-10 -4C-4 -3 4 -3 10 -4C9 11 -9 11 -10 -4' },
  error: { left: pinch, mouth: 'M-8 3C-5 -4 5 -4 8 3C5 -4 -5 -4 -8 3' },
  sleep: { left: closed, mouth: 'M-3 0C-2 2 2 2 3 0C2 2 -2 2 -3 0' },
  poke: { left: open, right: happy, mouth: 'M-9 -1C-4 2 4 2 9 -4C8 7 -5 8 -9 -1' },
}

export function Character({ shape, color, pose = 'idle', live = false }: Appearance & { pose?: Pose; live?: boolean }) {
  const { left, right, mouth } = faces[pose]
  const eyes = useBlink(live && pose !== 'poke' ? pose : undefined)
  return (
    <svg className="character" viewBox="0 0 128 128" data-pose={pose} data-live={live || undefined} aria-hidden>
      <g className="gesture">
        <g className="bloom">
          <path d={outlines[shape]} fill={color} />
          <g className="face" fill={ink} stroke={ink}>
            <g className="gaze">
              <g className="eyes" ref={eyes}>
                <g transform="translate(49 58)"><path d={left} /></g>
                <g transform="translate(79 58) scale(-1 1)"><path d={right ?? left} /></g>
              </g>
              <path transform="translate(64 75)" d={mouth} />
            </g>
          </g>
        </g>
      </g>
    </svg>
  )
}
