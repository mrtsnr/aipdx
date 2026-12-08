import type { RegexEngine } from 'shiki/core'
import { beforeAll, describe, expect, it } from 'vitest'
import { createRegexEngine, createShikiHighlighter, MAX_TOKENIZED_LINE_LENGTH, type CodeHighlighter } from './highlighter'

// A callout: valid Oniguruma that the JavaScript engine cannot convert.
const UNCONVERTIBLE_PATTERN = '(?{callout})'
const STATEMENT = 'let a = 1; '
const NO_FIND_OPTIONS = 0

let highlighter: CodeHighlighter

beforeAll(async () => {
  highlighter = await createShikiHighlighter()
  await highlighter.prepareLanguage('typescript')
})

/** A regex engine that counts the pattern lists it compiles. */
function countingEngine(): { engine: RegexEngine; scanners: () => number } {
  const inner = createRegexEngine()
  let scanners = 0
  const engine: RegexEngine = {
    createScanner(patterns) {
      scanners += 1
      return inner.createScanner(patterns)
    },
    createString: (text) => inner.createString(text),
  }
  return { engine, scanners: () => scanners }
}

/** Token spans in the highlighted HTML of a single line. */
function tokenCount(line: string): number {
  const result = highlighter.highlight(line, 'typescript')
  if (result === null) throw new Error('typescript is prepared before the tests')
  return result.html.match(/<span class="__shiki_/gu)?.length ?? 0
}

function lineOf(length: number): string {
  return STATEMENT.repeat(Math.ceil(length / STATEMENT.length)).slice(0, length)
}

describe('line length limit', () => {
  it('tokenizes a line shorter than the limit', () => {
    expect(tokenCount(lineOf(MAX_TOKENIZED_LINE_LENGTH - 1))).toBeGreaterThan(1)
  })

  it('leaves a line of the limit or longer as one untokenized span', () => {
    expect(tokenCount(lineOf(MAX_TOKENIZED_LINE_LENGTH))).toBe(1)
    expect(tokenCount(lineOf(MAX_TOKENIZED_LINE_LENGTH * 2))).toBe(1)
  })
})

describe('regex engine', () => {
  it('skips a pattern it cannot convert instead of throwing', () => {
    const scanner = createRegexEngine().createScanner([UNCONVERTIBLE_PATTERN, 'b'])
    expect(scanner.findNextMatchSync('abc', 0, NO_FIND_OPTIONS)?.index).toBe(1)
  })
})

describe('language status', () => {
  it('tells prepared, not yet prepared and unknown languages apart', async () => {
    const fresh = await createShikiHighlighter()
    // Startup grammars are loaded, but not compiled until they are prepared.
    expect(fresh.languageStatus('typescript')).toBe('pending')
    expect(fresh.languageStatus('erlang')).toBe('pending')
    expect(fresh.languageStatus('constructor')).toBe('unknown')
    expect(fresh.languageStatus('no-such-language')).toBe('unknown')
    expect(await fresh.prepareLanguage('typescript')).toBe(true)
    expect(await fresh.prepareLanguage('erlang')).toBe(true)
    expect(fresh.languageStatus('typescript')).toBe('ready')
    expect(fresh.languageStatus('erlang')).toBe('ready')
    // An alias is prepared on its own; its grammar is compiled already, so that is quick.
    expect(fresh.languageStatus('ts')).toBe('pending')
  })

  it('has no grammar to prepare for an unknown name', async () => {
    const fresh = await createShikiHighlighter()
    expect(await fresh.prepareLanguage('constructor')).toBe(false)
    expect(await fresh.prepareLanguage('no-such-language')).toBe(false)
    expect(fresh.languageStatus('constructor')).toBe('unknown')
  })
})

describe('preparing a grammar', () => {
  it('never highlights with a grammar that is not prepared, startup grammars included', async () => {
    const fresh = await createShikiHighlighter()
    expect(fresh.highlight('let a = 1', 'typescript')).toBeNull()
    expect(fresh.highlight('const x = 1;', 'zig')).toBeNull()
  })

  it('compiles the grammar while preparing, so a block highlighted afterwards does not', async () => {
    const { engine, scanners } = countingEngine()
    const fresh = await createShikiHighlighter(engine)
    expect(scanners()).toBe(0)
    await fresh.prepareLanguage('cpp')
    const compiled = scanners()
    expect(compiled).toBeGreaterThan(0)
    expect(fresh.highlight('y=g("t",2)//d', 'cpp')).not.toBeNull()
    expect(scanners()).toBe(compiled)
  })
})
