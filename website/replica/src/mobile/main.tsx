import { useEffect, useState, type CSSProperties } from 'react'
import { createRoot } from 'react-dom/client'
import { Wifi } from 'lucide-react'
import { themeStyle } from '../theme'
import { Catalog } from './Catalog'
import { Chat } from './Chat'
import { Connect, Devices, sampleHost, type Host } from './Devices'
import { initialRoute, Picker } from './Picker'
import { conversations, finishWork, runningTools, tools, type Conversation, type Tool } from './samples'
import '../compact/compact.css'
import './phone.css'
import './workspace.css'

const scenes = {
  connect: '首次配对', devices: '设备', catalog: '会话列表', history: '隐藏会话', chat: '聊天',
  working: '工作中', approval: '等待审批', preview: '工具预览', models: '模型选择',
}
type Scene = keyof typeof scenes
const viewportScale = () => Math.min(1, (window.innerHeight - 48) / 852, (window.innerWidth - 36) / 393)

function App() {
  const [scale, setScale] = useState(viewportScale)
  const [hosts, setHosts] = useState<Host[]>([sampleHost])
  const [project, setProject] = useState(sampleHost.project)
  const [chats, setChats] = useState(conversations)
  const [id, setId] = useState('chat')
  const [defaultRoute, setDefaultRoute] = useState(initialRoute)
  const [page, setPage] = useState<'connect' | 'add' | 'devices' | 'catalog' | 'history' | 'chat'>('chat')
  const [preview, inspect] = useState<Tool>()
  const [choosing, setChoosing] = useState(false)
  const chat = chats.find(item => item.id === id)!
  const route = page === 'chat' && chat.route ? chat.route : defaultRoute
  function go(scene: Scene) {
    setChoosing(scene === 'models')
    inspect(scene === 'preview' ? tools[0] : undefined)
    if (scene === 'chat' || scene === 'preview' || scene === 'approval' || scene === 'working') {
      if (scene === 'approval' || scene === 'working') {
        const example = conversations.find(item => item.id === scene)!
        const turns = scene === 'working' ? [{ ...example.turns[0], tools: runningTools() }] : example.turns
        setChats(list => list.map(c => c.id === scene ? { ...example, turns } : c))
      }
      setId(scene === 'preview' ? 'chat' : scene)
      setProject(sampleHost.project)
      setPage('chat')
    } else setPage(scene === 'models' ? 'catalog' : scene)
  }
  useEffect(() => {
    function resize() { setScale(viewportScale()) }
    function jump() {
      const scene = location.hash.slice(1)
      go(Object.hasOwn(scenes, scene) ? scene as Scene : 'chat')
    }
    jump()
    window.addEventListener('resize', resize)
    window.addEventListener('hashchange', jump)
    return () => {
      window.removeEventListener('resize', resize)
      window.removeEventListener('hashchange', jump)
    }
  }, [])
  useEffect(() => {
    const next = Math.min(...chats.map(c => c.finishAt ?? Infinity))
    if (!Number.isFinite(next)) return
    const timer = setTimeout(() => {
      setChats(list => list.map(c => c.finishAt && c.finishAt <= Date.now() ? finishWork(c) : c))
    }, Math.max(0, next - Date.now()))
    return () => clearTimeout(timer)
  }, [chats])
  function update(item: Conversation, patch: Partial<Conversation>) {
    setChats(list => list.map(c => c.id === item.id ? { ...c, ...patch } : c))
  }
  function open(item?: Conversation) {
    if (item) update(item, { hidden: false, hiddenAt: undefined })
    else {
      item = { id: crypto.randomUUID(), title: 'Conversation', turns: [], project, route, updatedAt: Date.now() }
      setChats([item, ...chats])
    }
    setId(item.id)
    setPage('chat')
  }
  const pick = () => setChoosing(true)
  function screen() {
    switch (page) {
      case 'connect':
      case 'add':
        return <Connect adding={page === 'add'} back={() => go('devices')} pair={host => {
          setHosts(page === 'connect' ? [host] : [...hosts.filter(h => h.address !== host.address), host])
          go('devices')
        }} />
      case 'devices':
        return <Devices hosts={hosts} add={() => setPage('add')}
          update={list => { setHosts(list); if (!list.length) go('connect') }}
          open={host => { setProject(host.project); go('catalog') }} />
      case 'catalog':
      case 'history':
        return <Catalog project={project} items={chats.filter(c => c.project === project && c.turns.length)}
          route={route} pick={pick} back={() => go(page === 'history' ? 'catalog' : 'devices')}
          showHistory={page === 'catalog' ? () => go('history') : undefined} open={open} update={update} />
      case 'chat':
        return <Chat key={id} chat={chat} update={patch => update(chat, patch)} route={route} pick={pick}
          back={() => go('catalog')} preview={preview} inspect={inspect} />
    }
  }
  const current = choosing ? 'models' : preview ? 'preview' : page === 'add' ? 'connect' : page === 'chat' && chat.activity ? chat.activity : page
  return <main style={{ ...themeStyle('ferra'), '--scale': scale } as CSSProperties}>
    <nav lang="zh-CN" aria-label="预览场景">
      <strong>e Mobile</strong>
      {Object.entries(scenes).map(([key, label]) => <a key={key} href={`#${key}`} aria-current={current === key ? 'page' : undefined}
        onClick={e => { e.preventDefault(); history.replaceState(null, '', `#${key}`); go(key as Scene) }}>{label}</a>)}
      <small>iPhone 16 · {Math.round(scale * 100)}%<br />393 × 852 pt<br />模拟数据</small>
    </nav>
    <div className="phone">
      <div className="status" aria-hidden="true">9:41<span className="signal">••••</span><Wifi size={18} strokeWidth={3} /><span className="battery" /></div>
      <div className="screen" key={page}>
        {screen()}
        {choosing && <Picker route={route} choose={next => {
          if (page === 'chat') update(chat, { route: next })
          else setDefaultRoute(next)
          setChoosing(false)
        }} close={() => setChoosing(false)} />}
      </div>
    </div>
  </main>
}

createRoot(document.getElementById('root')!).render(<App />)
