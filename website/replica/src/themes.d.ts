declare module 'desktop:themes' {
  interface Theme {
    diagrams: Record<string, string>
    colors: Record<string, string>
    radius: Record<string, number>
  }
  export const ferra: Theme
  export const dark: Theme
  export const light: Theme
  export const daylight: Theme
}
