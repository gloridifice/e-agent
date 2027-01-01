import {
  AlignLeft, AppWindow, AudioLines, BookOpen, ChartColumn, Cloud, FileText, Folder, Gauge, Globe,
  Image, Keyboard, Layers, List, ListCollapse, Lock, Mic, Monitor, Palette, PanelLeft,
  Paperclip, Radar, RefreshCw, RotateCw, Settings, ShieldCheck, Sparkles, SquareTerminal,
  Type, Wrench, ZoomIn, type LucideIcon,
} from 'lucide-react'
import { version } from 'desktop:settings'
import { languageNames } from '../i18n'
import type { ComponentProps } from 'react'
import type { AgentIcon } from '../controls'
import type { Theme } from '../theme'

export const presets = { ferra: 'Ferra', dark: 'Dark', daylight: 'Light' } satisfies Partial<Record<Theme, string>>
const agents = { pi: 'Pi', dsh: 'DSH', codex: 'Codex', antigravity: 'Antigravity', claude: 'Claude Code', cursor: 'Cursor' }
const fonts = ['Inter', 'JetBrains Mono', 'Microsoft YaHei UI', 'Segoe UI', 'Consolas', 'Arial']

export interface Property {
  id: string
  icon: LucideIcon | ComponentProps<typeof AgentIcon>['agent']
  label: string
  help?: string
  initial: string | boolean | number
  options?: string[]
  control?: 'themes' | 'segments' | 'paste' | 'font' | 'zoom' | 'engine' | 'rules' | 'select' | 'prompt' | 'path' | 'args'
}

export interface Group {
  id: string
  icon: LucideIcon
  label: string
  children: Property[]
}

export interface Parent extends Property {
  children: Property[]
  activeWhen?: Property['initial']
  inactive: 'hide' | 'disable'
}

export interface Page {
  name: string
  rows: (Property | Parent | Group)[]
}

export function properties(rows: Page['rows']): Property[] {
  return rows.flatMap(row => {
    if (!('children' in row)) return [row]
    return 'initial' in row ? [row, ...row.children] : row.children
  })
}

export const typography: Group = {
  id: 'typography', icon: Type, label: '字体与缩放',
  children: [
    { id: 'regular', icon: Type, label: '常规字体', initial: 'Inter', options: fonts, control: 'font' },
    { id: 'regularFallback', icon: Type, label: '常规备用字体', initial: '系统默认', options: ['系统默认', ...fonts] },
    { id: 'mono', icon: SquareTerminal, label: '等宽字体', initial: 'JetBrains Mono', options: fonts, control: 'font' },
    { id: 'monoFallback', icon: SquareTerminal, label: '等宽备用字体', initial: '系统默认', options: ['系统默认', ...fonts] },
    { id: 'zoom', icon: ZoomIn, label: '全局缩放', initial: 100, control: 'zoom' },
    { id: 'chatZoom', icon: ZoomIn, label: '会话缩放', initial: 100, control: 'zoom' },
    { id: 'previewZoom', icon: ZoomIn, label: '预览缩放', initial: 100, control: 'zoom' },
    { id: 'codeZoom', icon: ZoomIn, label: '代码块缩放', initial: 100, control: 'zoom' },
  ],
}

export const display: Page = {
  name: '界面与布局',
  rows: [
    { id: 'theme', icon: Palette, label: '主题', initial: 'ferra', control: 'themes' },
    typography,
    {
      id: 'mode', icon: ListCollapse, label: '条目显示模式', help: '显示全部条目，长分组结束后折叠中间部分。',
      initial: '标准', options: ['标准', '精简（实验性）'], control: 'segments',
      activeWhen: '标准', inactive: 'hide', children: [
        { id: 'icons', icon: Wrench, label: '显示操作图标', initial: false },
        { id: 'overview', icon: FileText, label: '显示本轮文件变更（仅 Edit 类工具）', initial: false },
      ],
    },
    { id: 'hints', icon: Keyboard, label: '显示快捷键提示栏', initial: true },
    { id: 'motion', icon: Gauge, label: '减少动态效果', initial: false },
    { id: 'align', icon: AlignLeft, label: '侧边栏展开时左对齐会话', initial: true },
    { id: 'layoutReset', icon: PanelLeft, label: '工作区布局', help: '恢复默认布局', initial: '' },
  ],
}

const attachments: Page = {
  name: '附件',
  rows: [
    { id: 'rotate', icon: RotateCw, label: '旋转附件卡片', initial: true },
    { id: 'badges', icon: Paperclip, label: '水平对齐附件编号', initial: true },
    { id: 'thumbnails', icon: Image, label: '显示图片缩略图', help: '仅桌面端', initial: true },
  ],
}

interface Category {
  icon: LucideIcon
  name: string
  pages: Page[]
}

function category(icon: LucideIcon, name: string, rows: Page['rows']): Category {
  return { icon, name, pages: [{ name, rows }] }
}

export const shortcuts: Page = {
  name: '键盘快捷键', rows: [],
}

const whisperModels = { Tiny: 78, Base: 148, Small: 488 }
export const models = { ...whisperModels, 'SenseVoice Small': 240 }
export const voice: Page = {
  name: '语音输入',
  rows: [
    {
      id: 'engine', icon: AudioLines, label: '识别引擎', initial: 'Whisper', options: ['Whisper', 'SenseVoice', '云端 API'], control: 'engine',
      inactive: 'hide', children: [
        { id: 'whisper', icon: AudioLines, label: 'Whisper 模型', initial: 'Base', options: Object.keys(whisperModels) },
        { id: 'sense', icon: AudioLines, label: 'SenseVoice 模型', initial: 'SenseVoice Small' },
        { id: 'mirror', icon: Globe, label: 'HTTPS 镜像前缀（可选）', initial: '', help: '留空使用官方源。镜像前缀后会追加完整的原始 URL。' },
        { id: 'endpoint', icon: Cloud, label: '转录接口完整地址', initial: 'https://api.openai.com/v1/audio/transcriptions' },
        { id: 'cloudModel', icon: Cloud, label: '模型', initial: 'whisper-1' },
        { id: 'keyEnv', icon: Lock, label: 'API 密钥环境变量', initial: 'OPENAI_API_KEY' },
      ],
    },
    { id: 'holdSpace', icon: Keyboard, label: '输入框内长按空格说话', initial: true },
    { id: 'dictationKey', icon: Mic, label: '开始或停止听写', help: '使用系统默认麦克风，每次最多录制 2 分钟。', initial: '' },
    { id: 'vocabulary', icon: BookOpen, label: '自定义词典', help: '用逗号分隔', initial: '' },
    {
      id: 'correction', icon: Sparkles, label: '识别后校正', initial: '无', options: ['无', 'DeepSeek'], control: 'select',
      activeWhen: 'DeepSeek', inactive: 'hide', children: [
        { id: 'context', icon: FileText, label: '使用近期对话和草稿', initial: true, help: '发送最近三轮已完成的对话和光标附近的草稿作为参考，不含摘要、工具结果或推理。' },
        { id: 'rules', icon: FileText, label: '校正规则（可选）', initial: '', control: 'rules' },
      ],
    },
  ],
}

export const prompts: Parent = {
  id: 'inject', icon: FileText, label: '启用提示词注入', help: '从下一条普通消息起生效，不中断当前任务。', initial: true,
  activeWhen: true, inactive: 'disable', children: [
    { id: 'commonPrompt', icon: FileText, label: '通用提示词', help: '桌面端与终端共用', initial: '', control: 'prompt' },
    { id: 'desktopPrompt', icon: FileText, label: '桌面端提示词', help: '仅桌面端', initial: '', control: 'prompt' },
    { id: 'delegate', icon: Layers, label: '子代理指导', initial: true },
    { id: 'background', icon: List, label: '后台工具指导', initial: true },
    { id: 'chart', icon: ChartColumn, label: '图表指导', initial: true },
  ],
}
export const promptPage: Page = { name: '提示词注入', rows: [prompts] }

export const agentRows: Property[] = Object.entries(agents).map(([id, label]) => ({ id, icon: id as keyof typeof agents, label, initial: true }))
export const language: Property = { id: 'language', icon: Globe, label: '语言', initial: '简体中文', options: Object.values(languageNames), control: 'select' }

export const updates: Page = {
  name: '更新',
  rows: [{
    id: 'updates', icon: RefreshCw, label: 'e Desktop', children: [
      { id: 'build', icon: AppWindow, label: '当前构建', initial: `v${version} · Release`, help: 'Debug · Preview' },
      { id: 'source', icon: Folder, label: '安装来源', initial: 'Windows 便携版', help: '本地构建 · Cargo · Windows 安装程序 · WinGet · 未识别' },
      { id: 'advice', icon: RefreshCw, label: '更新建议', help: '检查更新 · 查看发布版本 · 下载更新 · 复制更新 · 选择重启方式', initial: '' },
    ],
  }],
}

export const categories: Category[] = [
  category(Settings, '常规', [
    language,
    { id: 'mask', icon: Lock, label: '隐私内容遮蔽', help: '遮蔽标记为敏感的工具预览。单击可查看，切换预览后重新遮蔽。', initial: true },
    { id: 'memory', icon: BookOpen, label: '项目记忆', help: '同一工作区中的不同会话共享项目记忆。', initial: true },
    { id: 'paste', icon: FileText, label: '转为文本文件的阈值（字节）', help: '超过此 UTF-8 字节数的粘贴内容会保存为临时文本文件。0 表示关闭。', initial: '4096', control: 'paste' },
    { id: 'temp', icon: Folder, label: '临时会话目录', help: '仅影响以后新建的临时会话。', initial: '默认：e 缓存目录 / temporary-sessions' },
    { id: 'permission', icon: ShieldCheck, label: '默认权限', help: '默认值与终端共用，可按会话更改。已授予的权限不会撤销。', initial: '完全访问', options: ['完全访问', '自动审批（实验性）', '手动审批（实验性）'], control: 'segments' },
    {
      id: 'alerts', icon: Radar, label: '通知', initial: '系统提示', options: ['系统提示', '仅声音提示', '关闭'],
      control: 'segments', inactive: 'hide', children: [
        { id: 'completed', label: '任务完成', icon: Radar, initial: true },
        { id: 'failed', label: '任务失败', icon: Radar, initial: true },
        { id: 'approval', label: '等待审批', icon: Radar, initial: true },
        { id: 'question', label: '等待回答', icon: Radar, initial: true },
      ],
    },
    { id: 'service', icon: Monitor, label: '服务', initial: '模拟数据，不连接 e-server' },
  ]),
  { icon: Palette, name: '外观', pages: [display, attachments] },
  { icon: Keyboard, name: shortcuts.name, pages: [shortcuts] },
  { icon: Mic, name: voice.name, pages: [voice] },
  category(SquareTerminal, '终端', [
    {
      id: 'shell', icon: SquareTerminal, label: '默认 Shell', help: '仅对新终端生效。自动检测依次尝试 PowerShell 7、Windows PowerShell 和 CMD。',
      initial: '自动检测', options: ['自动检测', 'PowerShell 7', 'Windows PowerShell', 'CMD', 'Git Bash', 'WSL', '自定义'], control: 'select',
      activeWhen: '自定义', inactive: 'hide', children: [
        { id: 'executable', icon: Folder, label: '可执行文件路径', initial: '', control: 'path' },
        { id: 'args', icon: List, label: '启动参数（每行一个）', initial: '', control: 'args' },
      ],
    },
  ]),
  category(PanelLeft, 'Agents', agentRows),
  { icon: FileText, name: promptPage.name, pages: [promptPage] },
  { icon: RefreshCw, name: updates.name, pages: [updates] },
]

export const pages = categories.flatMap(category => category.pages)
export const defaults: Record<string, Property['initial']> = {
  ...Object.fromEntries(pages.flatMap(page => properties(page.rows).map(row => [row.id, row.initial]))),
  regularSize: 15,
  monoSize: 13,
}

export function changedKeys(rows: Property[], values: typeof defaults) {
  return rows.flatMap(row => row.control === 'font' ? [row.id, row.id + 'Size'] : [row.id])
    .filter(key => values[key] !== defaults[key])
}
