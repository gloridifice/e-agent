import { fixtures, type Activity, type Fixture, type Item } from '../simulation'
import { duration } from '../controls'
import { inspection, implementation } from './samples'

const screenshots = import.meta.glob<string>('./screens/*/*.png', { eager: true, import: 'default' })

type Text = [string, string]

const captions = {
  read: ['查看', 'View'],
  edit: ['编辑', 'Edit'],
  command: ['执行', 'Run'],
  custom: ['调用', 'Call'],
  search: ['搜索', 'Search'],
}

export function offset(ms: number) {
  const seconds = Math.floor(ms / 1000)
  return Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0')
}

function sample(zh: boolean, id: string, groups: typeof inspection, title: Text, messages: Text[]): Fixture {
  const col = zh ? 0 : 1
  const items: Item[] = [{ User: messages[0][col] }]
  let position = 0
  for (const [i, group] of groups.entries()) {
    items.push({ Answer: messages[i + 1][col] })
    for (const [operation, name, startMs, endMs, failed = false] of group) {
      const label = captions[operation][col] + ' ' + name
      const detail = [label, offset(startMs), duration(endMs - startMs)].join(' · ')
      const Tool: Activity = {
        label, detail, timing: { Finished: endMs - startMs },
        image: operation === 'read' ? screenshots[`./screens/${id}/${name}`] : undefined,
        trace: { operation, startMs, failed, position: ++position },
      }
      items.push({ Tool })
    }
  }
  items.push({ Answer: messages.at(-1)![col] })
  return {
    id, items, title: title[col] + ' · ' + position,
    cwd: zh ? '本次会话' : 'This conversation',
    route: { backend: 'codex', model: null },
  }
}

export function withTraces(zh: boolean) {
  const build = sample(zh, 'build-trace', implementation, ['仿真页开发', 'Build the demo'], [
    ['在独立工作树里用网站仿真应用做几版精简外观，方便一起比较。', 'Compare several compact styles in a separate worktree using the website replica.'],
    ['先检查网站结构和已有改动，避免影响其他页面。', 'Check the website structure and existing changes first.'],
    ['可以复用网站的桌面仿真组件，在独立页面里对照不同样式。', 'Reuse the desktop replica to compare designs on a separate page.'],
    ['不同样式共用一份工具记录和右侧预览，切换时保留会话和草稿。', 'Share the tool history and preview, keeping the conversation and draft when switching.'],
    ['对照页已能打开。接下来检查窄窗和展开后的滚动位置。', 'The comparison is available. Check narrow windows and scrolling after expansion.'],
    ['已收紧工具条目的间距。再核对草稿、预览选择和图片交互。', 'Spacing is tighter. Check drafts, preview selection and image interactions.'],
    ['独立预览页可以切换样式，原生桌面端保持不变。', 'The separate page supports switching views. The native desktop is unchanged.'],
  ])
  const inspect = sample(zh, 'review-trace', inspection, ['桌面外观评估', 'Review the desktop'], [
    ['打开桌面 Demo，看看精简外观的实际效果，再参考其他 Agent 软件给建议。', 'Review the compact desktop demo and compare it with other agent apps.'],
    ['先确认桌面端的设计约定，再启动隔离的演示窗口。', 'Check the desktop guidelines and start an isolated demo.'],
    ['精简模式会折叠工具和思考记录。用同一段对话对比两种外观。', 'Compare compact and standard activity on the same conversation.'],
    ['收起后只剩很暗的调用次数，右栏却在显示具体命令。再看看浅色主题。', 'A faint count remains beside a specific command in Preview. Check the light theme too.'],
    ['浅色主题也有相同的问题，准备做一份交互对照稿。', 'The light theme has the same issue. Prepare an interactive comparison.'],
    ['图片预览尤其明显。六张图片全部藏在调用次数下面。', 'The gallery hides all six images behind a count.'],
    ['试过展开、选中文件、再收起。最后核对字号和窄窗效果。', 'After trying selection and collapse, check typography and narrow layouts.'],
    ['建议提高摘要对比度，保留动作名称、图片提示和当前预览的关联。', 'Increase contrast and retain action labels, image hints and the link to Preview.'],
  ])
  const examples = fixtures[zh ? 'zh-CN' : 'en'].map((row): Fixture => {
    if (row.gallery) return { ...row, gallery: 'staged' }
    if (row.id !== 'demo-tools') return row
    // Simulated per-call measurements for the untimed desktop example only.
    const times = [326, 76, 108, 242, 55, 39, 295, 81, 3146]
    const items = row.items?.map(item => {
      if (!('Tool' in item)) return item
      const ms = times.shift()
      return ms === undefined ? item : { Tool: { ...item.Tool, timing: { Finished: ms } } }
    })
    return { ...row, items }
  })
  return [build, inspect, ...examples]
}
