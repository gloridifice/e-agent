import de from './locales/de.json'
import es from './locales/es.json'
import fr from './locales/fr.json'
import ja from './locales/ja.json'
import ko from './locales/ko.json'

export const languages = ['zh-CN', 'en', 'fr', 'ja', 'de', 'es', 'ko'] as const
export type Language = (typeof languages)[number]
export const languageNames = {
  'zh-CN': '简体中文', en: 'English', fr: 'Français', ja: '日本語', de: 'Deutsch', es: 'Español', ko: '한국어',
} satisfies Record<Language, string>

const translations: Record<Exclude<Language, 'zh-CN' | 'en'>, Record<string, string>> = { de, es, fr, ja, ko }

export function initialLanguage(saved: string | null, preferred = navigator.languages): Language {
  const selected = languages.find(code => code === saved)
  if (selected) return selected
  for (const tag of preferred) {
    const base = tag.toLowerCase().split('-')[0]
    const code = languages.find(code => code.split('-')[0] === base)
    if (code) return code
  }
  return 'en'
}

export function sampleLanguage(language: Language) {
  return language === 'zh-CN' ? 'zh-CN' : 'en'
}

export function localText(language: Language, zh: string, en: string, values?: Record<string, string | number>) {
  const catalog = language === 'zh-CN' || language === 'en' ? undefined : translations[language]
  const text = language === 'zh-CN' ? zh : catalog && Object.hasOwn(catalog, en) ? catalog[en] : en
  return values ? text.replace(/\{(\w+)\}/g, (placeholder, name) => String(values[name] ?? placeholder)) : text
}
