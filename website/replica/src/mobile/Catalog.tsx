import { Fragment, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { duration } from '../controls'
import {
  ArrowLeft, ChevronUp, Ellipsis, Eye, EyeOff, GitBranch, LoaderCircle,
  MessageSquare, Plus, RefreshCw, RotateCcwClock, Search,
} from 'lucide-react'
import { agentName, Mark, type Route } from './Picker'
import { Popover } from './Popover'
import type { Conversation } from './samples'

function WorkTime({ start }: { start: number }) {
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000)
    return () => clearInterval(timer)
  }, [])
  const seconds = Math.max(0, Math.floor((now - start) / 1000))
  return <time dateTime={`PT${seconds}S`}>{seconds ? duration(seconds * 1000) : '0s'}</time>
}

function hiddenDay({ hiddenAt }: Conversation) {
  const date = new Date()
  const today = date.setHours(0, 0, 0, 0)
  if (!hiddenAt || hiddenAt < date.setDate(date.getDate() - 6)) return 'Older'
  if (hiddenAt >= today) return 'Today'
  return new Date(hiddenAt).toLocaleDateString('en', { month: 'short', day: 'numeric' })
}

export function Catalog({ project, items, open, update, route, pick, back, showHistory }: {
  project: string; items: Conversation[]; open: (item?: Conversation) => void
  update: (item: Conversation, patch: Partial<Conversation>) => void
  route: Route; pick: () => void; back: () => void; showHistory?: () => void
}) {
  const [menu, setMenu] = useState<{ anchor: HTMLButtonElement; item: Conversation }>()
  const history = !showHistory
  const [search, setSearch] = useState('')
  const query = search.trim().toLowerCase()
  const list = useRef<HTMLDivElement>(null)
  const visible = items.filter(item => (history ? item.hidden : query || !item.hidden) && item.title.toLowerCase().includes(query))
  visible.sort((a, b) => history ? (a.hiddenAt ?? 0) - (b.hiddenAt ?? 0) : a.updatedAt - b.updatedAt)
  useLayoutEffect(() => {
    const el = list.current!
    el.scrollTop = el.scrollHeight
  }, [query, project, history])
  function change(patch: Partial<Conversation>) {
    if (menu) update(menu.item, patch)
    setMenu(undefined)
  }
  return <section className="workspace stack">
    <header>
      <button className="icon-action" aria-label="Back" onClick={back}><ArrowLeft /></button><h2 className="truncate">{history ? 'Conversation history' : project}</h2>
      <button className="icon-action" aria-label="Refresh" onClick={e => e.currentTarget.firstElementChild?.animate({ transform: ['rotate(0deg)', 'rotate(360deg)'] }, 450)}><RefreshCw /></button>
    </header>
    <div ref={list} className={`catalog scroll${history ? ' history' : ''}`} onScroll={e => e.currentTarget.classList.toggle('scrolled', e.currentTarget.scrollTop > 16)}>
      {project === 'e-agent' && <small className="branch row"><GitBranch size={15} />main</small>}
      {!!visible.length && <div className="catalog-space" />}
      {visible.map((item, i) => <Fragment key={item.id}>
        {history && (!i || hiddenDay(item) !== hiddenDay(visible[i - 1])) && <h3 className="history-day">{hiddenDay(item)}</h3>}
        <div className="conversation row">
          <button className="grow" onClick={() => open(item)}>
            <span className="row-marker">
              {item.todo && <span className="todo-icon warning" role="img" aria-label="To do" />}
              {item.activity ? <LoaderCircle size={17} role="img" aria-hidden={false} aria-label={item.activity === 'approval' ? 'Approval needed' : 'Working'} className="spin" /> :
                !item.todo && (item.hidden && !history ? <EyeOff size={17} /> : <MessageSquare size={17} />)}
            </span>
            <span className="grow condensed">{item.title}</span>
            {item.startedAt !== undefined && <WorkTime start={item.startedAt} />}
            {history && <Plus size={20} className="restore" />}
          </button>
          {!history && <button className="icon-action" aria-label="Conversation actions" aria-haspopup="dialog" aria-expanded={menu?.item.id === item.id}
            onClick={e => setMenu({ item, anchor: e.currentTarget })}><Ellipsis /></button>}
        </div>
      </Fragment>)}
      {!visible.length && <div className="empty stack">
        {query ? <><Search size={28} /><h2>No matching titles</h2><small>Try another search in the loaded conversations.</small></> :
          history ? <><RotateCcwClock size={28} /><h2>No hidden conversations</h2><small>Conversations you hide in this project will appear here.</small></> :
          items.length ? <><EyeOff size={28} /><h2>Conversations hidden</h2><small>Search for a title to show it again.</small></> :
          <><MessageSquare size={28} /><h2>No conversations yet</h2><small>Conversations in this project will appear here.</small></>}
      </div>}
    </div>
    <footer className="stack">
      <div className="field row"><Search size={17} />
        <input type="search" placeholder={history ? 'Search hidden conversations' : 'Search titles, including hidden'} value={search} onChange={e => setSearch(e.target.value)} />
        {showHistory && <button className="icon-action" aria-label="Conversation history" onClick={showHistory}><RotateCcwClock size={18} /></button>}
      </div>
      <div className="create row">
        <button className="primary grow" onClick={() => open()}><Plus size={19} /><span className="truncate">New conversation</span></button>
        <button className="primary" aria-label="Choose a model" onClick={pick}><Mark agent={route.agent} size={18} /><span className={route.model ? 'truncate condensed' : 'truncate'}>{route.model ?? agentName(route.agent)}</span><ChevronUp size={15} /></button>
      </div>
    </footer>
    {menu && <Popover anchor={menu.anchor} label="Conversation actions" close={() => setMenu(undefined)}>
      <div className="menu stack"><small className="truncate">{menu.item.title}</small>
        <button className={menu.item.todo ? 'warning' : ''} onClick={() => change({ todo: !menu.item.todo })}>
          <span className="todo-icon" />{menu.item.todo ? 'Clear to-do' : 'Mark as to-do'}
        </button>
        <button onClick={() => change({ hidden: !menu.item.hidden, hiddenAt: menu.item.hidden ? undefined : Date.now() })}>
          {menu.item.hidden ? <Eye size={16} /> : <EyeOff size={16} />}{menu.item.hidden ? 'Show conversation' : 'Hide conversation'}
        </button>
      </div>
    </Popover>}
  </section>
}
