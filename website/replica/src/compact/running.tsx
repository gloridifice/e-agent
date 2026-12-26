import { useEffect } from 'react'
import { ChevronDown, Pause, Play } from 'lucide-react'
import type { Fixture, Item } from '../simulation'

const stages = {
  single: ['单条运行', 'One running'],
  parallel: ['并行运行', 'Parallel'],
  mixed: ['运行中有失败', 'Running with failure'],
  success: ['全部成功', 'All succeeded'],
  failed: ['部分失败', 'Partial failure'],
}
type Stage = keyof typeof stages
export type Run = { stage: Stage; origin: number; playing: boolean }

export function runStatus(stage: Stage) {
  return stage === 'success' || stage === 'failed' ? 'Idle' : 'Working'
}

export function newRun(stage: Stage = 'single', playing = false): Run {
  const elapsed = stage === 'mixed' ? 18000 : runStatus(stage) === 'Idle' ? 24000 : 12000
  return { stage, origin: Date.now() - elapsed, playing }
}

// All offsets are relative to the start of this simulation, including overlapping checks.
export function runningSample(base: Fixture, zh: boolean, { stage, origin }: Run): Fixture {
  const failed = stage === 'mixed' || stage === 'failed'
  const status = runStatus(stage)
  const checkEnd = stage === 'parallel' ? undefined : failed ? 18000 : 7200
  const commands: [string, number, number?, boolean?][] = [
    ['git status', 0, 300],
    ['git diff --stat', 400, 900],
    ['cargo fmt --check', 1000, 2200],
    ['cargo check -p e-desktop', 3000, checkEnd, failed],
    ['cargo test -p e-tui streaming', 8000, status === 'Idle' ? 24000 : undefined],
  ]
  const items = base.items!.filter(item => !('Tool' in item && item.Tool.timing === 'Running'))
  const checks = commands.map(([label, startMs, endMs, failed = false], i): Item => ({
    Tool: {
      label: (zh ? '运行 ' : 'bash ') + label,
      detail: label,
      startedAt: origin + startMs,
      timing: endMs === undefined ? 'Running' : { Finished: endMs - startMs },
      trace: { operation: 'command', startMs, failed, position: i + 1 },
    },
  }))
  return { ...base, items: [...items, ...checks], started: origin, status }
}

export function RunControls({ zh, run, update, stopped }: {
  zh: boolean
  run: Run
  update: (next: Run) => void
  stopped: boolean
}) {
  const playing = run.playing && !stopped
  useEffect(() => {
    if (!playing) return
    const parallel = run.stage === 'parallel'
    const delay = run.origin + (parallel ? 18000 : 24000) - Date.now()
    const timer = setTimeout(() => {
      update({ ...run, stage: parallel ? 'mixed' : 'failed', playing: parallel })
    }, delay)
    return () => clearTimeout(timer)
  }, [run, playing, update])

  const action = playing ? (zh ? '保持当前状态' : 'Hold this state') : (zh ? '播放状态变化' : 'Play transitions')
  return (
    <div className="run-controls">
      <label>
        <select aria-label={zh ? '演示状态' : 'Demo state'} value={stopped ? '' : run.stage}
          onChange={e => update(newRun(e.target.value as Stage))}>
          {stopped && <option disabled value="">{zh ? '已停止' : 'Stopped'}</option>}
          {Object.entries(stages).map(([id, text]) => <option key={id} value={id}>{text[zh ? 0 : 1]}</option>)}
        </select>
        <ChevronDown />
      </label>
      <button type="button" title={action} aria-label={action}
        onClick={() => update(playing ? { ...run, playing: false } : newRun('parallel', true))}>
        {playing ? <Pause /> : <Play />}
      </button>
    </div>
  )
}
