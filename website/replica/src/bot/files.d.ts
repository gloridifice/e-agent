declare module 'desktop:bot-files' {
  export type BotFile = { name: string; size: number; url: string; revealUrl: string }
  export type BotDocument = BotFile & { text: string }
  export const documents: Record<'zh-CN' | 'en', BotDocument[]>
  export const statusFiles: Record<'zh-CN' | 'en', BotFile[]>
}
