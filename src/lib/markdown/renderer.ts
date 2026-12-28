/**
 * Markdown to HTML for the worker. Raw HTML in the source stays text; the
 * output is still treated as untrusted and sanitized on the main thread.
 *
 * A block never waits for a grammar and never compiles one: code in a bundled language that is
 * not prepared yet stays plain and the language is reported as missing. The main thread then has
 * the worker prepare each such language in a request of its own and asks for the block again.
 *
 * Highlighting time grows with the amount of code, so a render highlights at most the code its
 * limit allows; code blocks past it stay plain and are never tokenized. A source longer than its
 * own limit is cut, and only its first part is parsed and rendered.
 */
import MarkdownIt from 'markdown-it'
import type { CodeHighlighter } from './highlighter'
import {
  isLanguageName,
  MAX_LANGUAGES_PER_MESSAGE,
  NO_HIGHLIGHT_LIMIT,
  type HighlightLimit,
  type WorkerErrorCode,
} from './protocol'
import { addMarkdownRules } from './rules'
import { parsePiece } from './split'

export interface RenderOutput {
  html: string
  /** Class rules for highlighted code blocks in `html`. */
  css: string
  errors: WorkerErrorCode[]
  /** Bundled languages left plain because their grammar is not prepared yet. */
  missingLanguages: string[]
  /** Code blocks in a known language left plain because they would go past the highlight limit. */
  oversizedCode: number
  /** Where the part of the source not rendered begins; null when all of it was. */
  restStart: number | null
  /** What to put before that part to render it. */
  restPrefix: string
}

/** How a render reads its source. */
export interface SourceOptions {
  /** Length of the source to render, in UTF-16 code units; the whole source when left out. */
  readonly sourceLimit?: number
  /** Shows a single line break in a paragraph as one; as a space when left out. */
  readonly lineBreaks?: boolean
}

/** Renders a block with the grammars prepared so far, highlighting at most `limit` of its code. */
export type MarkdownRenderer = (markdown: string, limit?: HighlightLimit, options?: SourceOptions) => RenderOutput

/** What one render collects while markdown-it calls the highlighter. */
interface RenderState {
  readonly css: string[]
  readonly errors: Set<WorkerErrorCode>
  readonly missing: Set<string>
  readonly limit: HighlightLimit
  /** Code taken so far against the limit, highlighted now or once its grammar is prepared. */
  lines: number
  length: number
  oversized: number
}

const LINE_BREAK = '\n'

/** Builds a renderer; without a highlighter code blocks stay plain, escaped text. */
export function createMarkdownRenderer(highlighter: CodeHighlighter | null): MarkdownRenderer {
  const md = new MarkdownIt({ html: false, linkify: true })
  md.linkify.set({ fuzzyEmail: false })
  addMarkdownRules(md)

  return (markdown, limit = NO_HIGHLIGHT_LIMIT, { sourceLimit = markdown.length, lineBreaks = false } = {}) => {
    md.set({ breaks: lineBreaks })
    const env = {}
    const { tokens, restStart, restPrefix } = parsePiece(md, markdown, sourceLimit, env)
    const state: RenderState = { css: [], errors: new Set(), missing: new Set(), limit, lines: 0, length: 0, oversized: 0 }
    if (highlighter !== null) {
      md.set({ highlight: (code, info) => highlightBlock(highlighter, code, info, state) })
    }
    const html = md.renderer.render(tokens, md.options, env)
    return {
      html,
      css: state.css.join(''),
      errors: [...state.errors],
      missingLanguages: [...state.missing],
      oversizedCode: state.oversized,
      restStart,
      restPrefix,
    }
  }
}

// Returning '' makes markdown-it emit its own escaped <pre><code> block.
function highlightBlock(highlighter: CodeHighlighter, code: string, info: string, state: RenderState): string {
  const name = languageName(info)
  if (name === '') return ''
  const status = highlighter.languageStatus(name)
  if (status === 'unknown' || !withinLimit(code, state)) return ''
  if (status === 'pending') noteMissing(name, state)
  if (status !== 'ready') return ''
  try {
    const result = highlighter.highlight(code, name)
    if (result === null) return ''
    state.css.push(result.css)
    return result.html
  } catch {
    state.errors.add('highlight_failed')
    return ''
  }
}

// Code in a pending language counts too, so its render once prepared stops at the same block.
function withinLimit(code: string, state: RenderState): boolean {
  const lines = lineCount(code)
  if (state.lines + lines > state.limit.lines || state.length + code.length > state.limit.length) {
    state.oversized += 1
    return false
  }
  state.lines += lines
  state.length += code.length
  return true
}

// markdown-it ends the content of a fenced block with a line break.
function lineCount(code: string): number {
  const breaks = code.split(LINE_BREAK).length - 1
  return code.endsWith(LINE_BREAK) ? breaks : breaks + 1
}

// A name the messages cannot carry (a non-Latin alias) just stays plain.
function noteMissing(name: string, state: RenderState): void {
  if (!isLanguageName(name) || state.missing.size >= MAX_LANGUAGES_PER_MESSAGE) return
  state.missing.add(name)
}

function languageName(info: string): string {
  return info.trim().split(/\s+/u)[0].toLowerCase()
}
