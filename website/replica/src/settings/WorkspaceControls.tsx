import { useState } from 'react'
import { FolderOpen, PanelsTopLeft, RotateCcw } from 'lucide-react'
import { defaults } from './catalog'
import './workspace.css'

export function DirectoryPicker({ value, choose }: { value: string; choose: (value: string) => void }) {
  const [editing, edit] = useState(false)
  const [path, setPath] = useState('')
  if (editing) return <form className="row-actions" onSubmit={e => {
    e.preventDefault()
    if (path.trim()) { choose(path.trim()); edit(false) }
  }}>
    <input className="path-input" aria-label="临时会话目录路径" value={path} autoFocus autoComplete="off"
      placeholder="输入模拟目录，不会读写磁盘" list="demo-paths" onChange={e => setPath(e.target.value)}
      onKeyDown={e => {
        if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); edit(false) }
      }} />
    <datalist id="demo-paths"><option value="D:\Projects\temporary-sessions" /><option value="C:\Workspace\Temp" /></datalist>
    <button className="action primary" disabled={!path.trim()}>确定</button>
    <button type="button" className="action" onClick={() => edit(false)}>取消</button>
  </form>
  return <div className="row-actions">
    <span className="folder-path" title={value}>{value}</span>
    <button className="action" onClick={() => { setPath(value === defaults.temp ? '' : value); edit(true) }}><FolderOpen />选择目录</button>
    {value !== defaults.temp && <button className="action ghost" onClick={() => choose(String(defaults.temp))}>恢复默认</button>}
  </div>
}

export function LayoutReset({ reset }: { reset: () => void }) {
  const [done, setDone] = useState(false)
  return <div className="property"><PanelsTopLeft /><strong>工作区布局</strong>
    <div className="row-actions">
      {done && <small role="status">已恢复默认布局</small>}
      <button className="action" onClick={() => { reset(); setDone(true) }}><RotateCcw />恢复默认布局</button>
    </div>
  </div>
}
