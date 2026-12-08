import { describe, expect, it } from 'vitest'
import { bundledLanguageLoader, STARTUP_LANGUAGES, startupLanguageLoaders } from './languages'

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
})
