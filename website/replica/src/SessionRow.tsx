import type { Dispatch } from 'react'
import { GitBranch, Minus, RefreshCw, Square } from 'lucide-react'
import { Clock, Status, useText } from './controls'
import { busy, stopChild, type Action, type Session } from './simulation'

interface Props {
  row: Session
  selected: boolean
  open: () => void
  settle: () => void
  dispatch: Dispatch<Action>
}

export function SessionRow({ row, selected, open, settle, dispatch }: Props) {
  const t = useText()
  const working = busy(row)
  return (
    <div className={'session' + (selected ? ' selected' : '')}>
      <div className="session-main">
        <button title={row.title} onClick={open} aria-current={selected || undefined}>
          <Status row={row} />
          <span className="session-title">{row.title}</span>
          {row.worktree_count ? (
            <span className="worktrees" title={t('worktrees')}>
              <GitBranch />
              {row.worktree_count}
            </span>
          ) : working ? <Clock start={row.started} /> : null}
        </button>
        <button
          className={working ? 'stop-all' : undefined}
          title={working ? t('stopAll') : t('settle')}
          onClick={working ? () => dispatch({ type: 'stop', id: row.id, all: true }) : settle}
        >
          {working ? <Square /> : <Minus />}
        </button>
      </div>
      {row.children?.map((child) => (
        <div className="agent-row" key={child.task}>
          <span className="agent-name" title={child.label}>
            {child.label}
          </span>
          {child.retrying && <RefreshCw className="spin" aria-label={t('retrying')} />}
          <span className="agent-branch">{child.worktree_branch}</span>
          <button
            title={`${t('stopChild')}: ${child.label}`}
            onClick={() => dispatch({ type: 'change', id: row.id, patch: stopChild(row, child.task) })}
          >
            <Square />
          </button>
        </div>
      ))}
    </div>
  )
}
