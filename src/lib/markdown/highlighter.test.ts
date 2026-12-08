import { beforeAll, describe, expect, it } from 'vitest'
import { createRegexEngine, createShikiHighlighter, MAX_TOKENIZED_LINE_LENGTH, type CodeHighlighter } from './highlighter'

// A callout: valid Oniguruma that the JavaScript engine cannot convert.
const UNCONVERTIBLE_PATTERN = '(?{callout})'
const STATEMENT = 'let a = 1; '
const NO_FIND_OPTIONS = 0

let highlighter: CodeHighlighter

beforeAll(async () => {
  highlighter = await createShikiHighlighter()
})

/** Token spans in the highlighted HTML of a single line. */
function tokenCount(line: string): number {
  const result = highlighter.highlight(line, 'typescript')
  if (result === null) throw new Error('typescript is a startup language')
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
  it('tells loaded, lazily loaded and unknown languages apart', async () => {
    expect(highlighter.languageStatus('typescript')).toBe('loaded')
    expect(highlighter.languageStatus('ts')).toBe('loaded')
    expect(highlighter.languageStatus('constructor')).toBe('unknown')
    expect(highlighter.languageStatus('no-such-language')).toBe('unknown')
    expect(highlighter.languageStatus('erlang')).toBe('lazy')
    await highlighter.ensureLanguage('erlang')
    expect(highlighter.languageStatus('erlang')).toBe('loaded')
  })
})
