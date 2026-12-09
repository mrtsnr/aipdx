/**
 * The single home of user-facing text. Components never contain literal text;
 * they look strings up here by key, so a missing or misspelled key is a type error.
 * Only English ships for now; another locale has to provide every key of `en`.
 */

export const LOCALE = 'en'

/** Plural variants keyed by `Intl.PluralRules` category; `other` is always required. */
export type PluralForms = { readonly other: string } & {
  readonly [category in Exclude<Intl.LDMLPluralRule, 'other'>]?: string
}

export type Dictionary = Readonly<Record<string, string | PluralForms>>

/** Values substituted for `{name}` placeholders. Numbers are formatted for the locale. */
export type MessageParams = Readonly<Record<string, string | number>>

type TextKey<D extends Dictionary> = {
  [K in keyof D]: D[K] extends string ? K : never
}[keyof D] &
  string

type PluralKey<D extends Dictionary> = {
  [K in keyof D]: D[K] extends PluralForms ? K : never
}[keyof D] &
  string

export const en = {
  'route.days': 'Days',
  'route.projects': 'Projects',
  'route.session': 'Session',
  'route.search': 'Search',
  'route.usage': 'Usage',
  'route.settings': 'Settings',
  'route.notFound': 'Page not found',
} as const satisfies Dictionary

export type MessageKey = TextKey<typeof en>

const PLACEHOLDER = /\{(\w+)\}/g

export interface Translator<D extends Dictionary> {
  /** Text for `key` with its placeholders filled from `params`. */
  t(key: TextKey<D>, params?: MessageParams): string
  /** Plural variant of `key` for `count`; `{count}` is filled with the formatted number. */
  plural(key: PluralKey<D>, count: number, params?: MessageParams): string
}

/** Builds lookups bound to one dictionary and locale. */
export function createTranslator<D extends Dictionary>(dictionary: D, locale: string): Translator<D> {
  const pluralRules = new Intl.PluralRules(locale)
  const numberFormat = new Intl.NumberFormat(locale)
  const fill = (template: string, params: MessageParams): string =>
    template.replace(PLACEHOLDER, (placeholder, name: string) => {
      if (!Object.hasOwn(params, name)) return placeholder
      const value = params[name]
      return typeof value === 'number' ? numberFormat.format(value) : value
    })
  // Own-property lookup only: a key such as "constructor" must not reach Object.prototype.
  const entry = (key: string): string | PluralForms | undefined =>
    Object.hasOwn(dictionary, key) ? dictionary[key] : undefined

  return {
    t(key, params = {}) {
      const value = entry(key)
      return typeof value === 'string' ? fill(value, params) : key
    },
    plural(key, count, params = {}) {
      const value = entry(key)
      if (value === undefined || typeof value === 'string') return key
      const form = value[pluralRules.select(count)] ?? value.other
      return fill(form, { ...params, count })
    },
  }
}

export const { t } = createTranslator(en, LOCALE)
