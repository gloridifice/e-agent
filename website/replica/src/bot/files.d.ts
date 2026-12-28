declare module 'desktop:bot-files' {
  export type BotFile = { name: string; size: number; revealUrl: string }
  export type BotDocument = BotFile & { text: string }
  export const documents: BotDocument[]
  export const statusFiles: BotFile[]
}
