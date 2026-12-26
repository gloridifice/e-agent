import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { ArrowUpRight, Check, Plus, Trash2, X } from 'lucide-react'
import { AgentIcon } from '../controls'
import { bloomShapes, Character, type Appearance } from './avatars/Character'
import { useReaction, type Mood } from './avatars/motion'
import { colors, ink } from './colors'
import { agentNames, type Route } from './demo'

export function AvatarButton({ appearance, mood, title, open }: {
  appearance: Appearance; mood: Mood; title: string; open: (button: HTMLElement) => void
}) {
  const [pose, poke] = useReaction(mood)
  return (
    <button className="avatar-button" title={`更换 ${title} 的头像`} onClick={(event) => {
      poke()
      open(event.currentTarget)
    }}>
      <i className="bot-face"><Character {...appearance} pose={pose} live /></i>
    </button>
  )
}

export function AvatarPicker({ appearance, select }: { appearance: Appearance; select: (value: Appearance) => void }) {
  return (
    <div className="bot-picker">
      <div className="bot-shapes" role="group" aria-label="头像造型">
        {bloomShapes.map((shape) => (
          <button key={shape} type="button" aria-pressed={shape === appearance.shape}
            onClick={() => select({ ...appearance, shape })}>
            <Character shape={shape} color={appearance.color} />{shape}
          </button>
        ))}
      </div>
      <div className="bot-colors" role="group" aria-label="头像颜色">
        {Object.entries(colors).map(([name, color]) => (
          <button key={color} type="button" title={name} aria-pressed={color === appearance.color}
            onClick={() => select({ ...appearance, color })}>
            <i style={{ background: color }}>{color === appearance.color && <Check color={ink} />}</i>
          </button>
        ))}
      </div>
      <a href="./bot-avatars.html#bloom" target="_blank" rel="noopener">头像实验室 <ArrowUpRight /></a>
    </div>
  )
}

function Sheet({ title, description, children, close, save }: {
  title: string
  description: string
  children: ReactNode
  close: () => void
  save: () => void
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useLayoutEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    return () => dialog.close()
  }, [])
  return (
    <dialog
      className="bot-sheet"
      aria-label={title}
      ref={ref}
      onCancel={close}
      onClick={(e) => { if (e.target === e.currentTarget) close() }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <form onSubmit={(e) => { e.preventDefault(); save(); close() }}>
        <div className="sheet-title">
          <strong>{title}</strong>
          <button type="button" className="icon" title="关闭" onClick={close}><X /></button>
        </div>
        <p>{description}</p>
        <div className="sheet-content">{children}</div>
        <div className="sheet-buttons">
          <button type="button" onClick={close}>取消</button>
          <button type="submit">保存</button>
        </div>
      </form>
    </dialog>
  )
}

export function Profile({ title, appearance, save, close }: {
  title: string
  appearance: Appearance
  save: (name: string, appearance: Appearance) => void
  close: () => void
}) {
  const [name, rename] = useState(title)
  const [look, pick] = useState(appearance)
  return (
    <Sheet title="Bot 资料" description="名称和头像会同步到这个项目的所有工作树。" close={close}
      save={() => save(name.trim() || title, look)}>
      <div className="bot-profile">
        <i className="bot-face"><Character {...look} /></i>
        <input aria-label="Bot 名称" value={name} maxLength={30} onChange={(e) => rename(e.target.value)} />
        <AvatarPicker appearance={look} select={pick} />
      </div>
    </Sheet>
  )
}

export function ModelSettings({ routes, save, close }: {
  routes: Route[]
  save: (value: Route[]) => void
  close: () => void
}) {
  const [draft, set] = useState(routes)
  const change = (i: number, patch: Partial<Route>) => set(draft.map((r, n) => i === n ? { ...r, ...patch } : r))
  return (
    <Sheet
      title="Bot 委派模型"
      description="所有工作区的 Bot 共用此设置。派发任务时，Bot 会参考备注，从已启用的模型中选择。"
      close={close}
      save={() => save(draft)}
    >
      {draft.map(({ agent, model, enabled, note }, i) => (
        <div className="bot-route" key={agent + model}>
          <button
            type="button" role="switch" aria-checked={enabled}
            onClick={() => change(i, { enabled: !enabled })}
          >
            <AgentIcon agent={agent} /> {agentNames[agent]} <span>{model}</span>
            <i className="route-toggle" />
          </button>
          <input aria-label={`${model} 备注`} placeholder="备注，例如：适合排查复杂问题" value={note}
            onChange={(e) => change(i, { note: e.target.value })} />
        </div>
      ))}
      {!draft.some((r) => r.enabled) && <p className="error">全部关闭后，Bot 将无法派发任务。</p>}
    </Sheet>
  )
}

export function Memory({ title, memory, save, close }: {
  title: string
  memory: string[]
  save: (value: string[]) => void
  close: () => void
}) {
  const [draft, set] = useState(memory)
  return (
    <Sheet title={`${title} 的记忆`} description="同一仓库的工作树共享这些记忆。忘记一条记忆不会删除聊天记录。"
      close={close} save={() => save(draft.map((s) => s.trim()).filter(Boolean))}>
      {draft.map((fact, i) => (
        <div className="bot-fact" key={i}>
          <input aria-label={`记忆 ${i + 1}`} placeholder="要记住的偏好或项目约定" value={fact}
            onChange={(e) => set(draft.with(i, e.target.value))} />
          <button className="icon" title="忘记" type="button" onClick={() => set(draft.filter((_, n) => n !== i))}>
            <Trash2 />
          </button>
        </div>
      ))}
      <button className="add-fact" type="button" onClick={() => set([...draft, ''])}><Plus /> 添加记忆</button>
    </Sheet>
  )
}
