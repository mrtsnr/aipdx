import { describe, expect, it } from 'vitest'
import { bundledLanguages } from 'shiki/langs'
import { bundledLanguageLoader, STARTUP_LANGUAGES, startupLanguageLoaders } from './languages'
import { isLanguageName } from './protocol'

describe('startup languages', () => {
  it('is the fixed list of 19 grammars', () => {
    expect(STARTUP_LANGUAGES).toEqual([
      'typescript', 'tsx', 'javascript', 'jsx', 'json', 'bash', 'python', 'rust', 'go', 'java',
      'c', 'cpp', 'html', 'css', 'markdown', 'yaml', 'toml', 'sql', 'diff',
    ])
    expect(startupLanguageLoaders()).toHaveLength(19)
    expect(startupLanguageLoaders().every((loader) => typeof loader === 'function')).toBe(true)
  })
})

describe('bundledLanguageLoader', () => {
  it('finds languages and aliases', () => {
    expect(bundledLanguageLoader('zig')).toBeTypeOf('function')
    expect(bundledLanguageLoader('ts')).toBe(bundledLanguageLoader('typescript'))
  })

  it.each(['constructor', '__proto__', 'toString', 'hasOwnProperty', 'valueOf', '', 'TypeScript'])(
    'has no loader for %j',
    (name) => {
      expect(bundledLanguageLoader(name)).toBeUndefined()
    },
  )

  // Names outside that form (a non-Latin alias) stay plain; the grammar must still be reachable.
  it('can name every bundled grammar in a form the worker messages accept', () => {
    const loaders = new Set(Object.values(bundledLanguages))
    const reachable = new Set(
      Object.entries(bundledLanguages)
        .filter(([name]) => isLanguageName(name))
        .map(([, loader]) => loader),
    )
    expect(loaders.size).toBeGreaterThan(STARTUP_LANGUAGES.length)
    expect(reachable).toEqual(loaders)
  })
})
