declare module 'desktop:settings' {
  export const templates: string[]
  export const promptLimit: number
  export const version: string
}

declare module 'desktop:keys' {
  type Bindings = Record<string, string | string[]>
  const defaults: {
    global: Bindings
    message: { working: Bindings; [key: string]: string | string[] | Bindings }
    desktop: { global: Bindings; message: { idle: Bindings } }
  }
  export default defaults
}
