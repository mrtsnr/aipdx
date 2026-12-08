import { describe, expect, it } from 'vitest'
import { createTranslator, en, LOCALE, t, type Dictionary } from './messages'

const fixture = {
  greeting: 'Hello, {name}!',
  total: 'Total: {amount}',
  repeated: '{name} and {name}',
  unfilled: 'Missing {nothing}',
  named: 'Open {fileName} in {dir_2}',
  sessions: { one: '{count} session', other: '{count} sessions' },
  results: { other: '{count} results for {query}' },
} as const satisfies Dictionary

const fixtureTranslator = createTranslator(fixture, LOCALE)

describe('t', () => {
  it('returns the English text for a key', () => {
    expect(t('route.usage')).toBe(en['route.usage'])
    expect(t('route.notFound')).toBe('Page not found')
  })

  it('fills every placeholder and formats numbers for the locale', () => {
    expect(fixtureTranslator.t('greeting', { name: 'Ada' })).toBe('Hello, Ada!')
    expect(fixtureTranslator.t('total', { amount: 1234567 })).toBe('Total: 1,234,567')
    expect(fixtureTranslator.t('repeated', { name: 'x' })).toBe('x and x')
  })

  it('fills placeholders whose names hold capitals, digits and underscores', () => {
    expect(fixtureTranslator.t('named', { fileName: 'a.md', dir_2: 'b' })).toBe('Open a.md in b')
  })

  it('keeps a placeholder that has no value, so the gap stays visible', () => {
    expect(fixtureTranslator.t('unfilled')).toBe('Missing {nothing}')
  })

  it('does not take placeholder values from the prototype', () => {
    expect(fixtureTranslator.t('unfilled', Object.create({ nothing: 'leak' }))).toBe('Missing {nothing}')
  })

  it('returns the key itself for a key that is not in the dictionary', () => {
    const lookup = fixtureTranslator.t as (key: string) => string
    expect(lookup('no.such.key')).toBe('no.such.key')
    expect(lookup('constructor')).toBe('constructor')
    expect(lookup('toString')).toBe('toString')
  })
})

describe('plural', () => {
  it('picks the form for the count with Intl.PluralRules', () => {
    expect(fixtureTranslator.plural('sessions', 1)).toBe('1 session')
    expect(fixtureTranslator.plural('sessions', 0)).toBe('0 sessions')
    expect(fixtureTranslator.plural('sessions', 2)).toBe('2 sessions')
    expect(fixtureTranslator.plural('sessions', 12345)).toBe('12,345 sessions')
  })

  it('fills {count} with the count even when the params hold another count', () => {
    expect(fixtureTranslator.plural('sessions', 2, { count: 99 })).toBe('2 sessions')
  })

  it('falls back to the other form when a category is missing', () => {
    expect(fixtureTranslator.plural('results', 1, { query: 'grep' })).toBe('1 results for grep')
  })

  it('returns the key itself for a plural key that is not in the dictionary', () => {
    const lookup = fixtureTranslator.plural as (key: string, count: number) => string
    expect(lookup('no.such.key', 2)).toBe('no.such.key')
    expect(lookup('constructor', 2)).toBe('constructor')
    expect(lookup('greeting', 2)).toBe('greeting')
  })

  it('uses the rules of the given locale', () => {
    const forms = { items: { one: 'one', few: 'few', many: 'many', other: 'other' } } as const
    const polish = createTranslator(forms, 'pl')
    expect([1, 3, 5, 1.5].map((count) => polish.plural('items', count))).toEqual([
      'one',
      'few',
      'many',
      'other',
    ])
  })
})

describe('en dictionary', () => {
  it('only holds non-empty English text', () => {
    for (const [key, value] of Object.entries(en)) {
      expect(value, key).toMatch(/\S/)
    }
  })
})
