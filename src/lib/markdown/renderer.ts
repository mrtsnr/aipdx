/**
 * Markdown to HTML for the worker. Raw HTML in the source stays text; the
 * output is still treated as untrusted and sanitized on the main thread.
 *
 * A block never waits for a grammar and never compiles one: code in a bundled language that is
 * not prepared yet stays plain and the language is reported as missing. The main thread then has
 * the worker prepare each such language in a request of its own and asks for the block again.
 */
import MarkdownIt from 'markdown-it'
import type { CodeHighlighter } from './highlighter'
import { isLanguageName, MAX_LANGUAGES_PER_MESSAGE, type WorkerErrorCode } from './protocol'

export interface RenderOutput {
  html: string
  /** Class rules for highlighted code blocks in `html`. */
  css: string
  errors: WorkerErrorCode[]
  /** Bundled languages left plain because their grammar is not prepared yet. */
  missingLanguages: string[]
}

/** Renders a block with the grammars prepared so far. */
export type MarkdownRenderer = (markdown: string) => RenderOutput

/** What one render collects while markdown-it calls the highlighter. */
interface RenderState {
  readonly css: string[]
  readonly errors: Set<WorkerErrorCode>
  readonly missing: Set<string>
}

/** Builds a renderer; without a highlighter code blocks stay plain, escaped text. */
export function createMarkdownRenderer(highlighter: CodeHighlighter | null): MarkdownRenderer {
  const md = new MarkdownIt({ html: false, linkify: true })
  md.linkify.set({ fuzzyEmail: false })

  return (markdown) => {
    const env = {}
    const tokens = md.parse(markdown, env)
    const state: RenderState = { css: [], errors: new Set(), missing: new Set() }
    if (highlighter !== null) {
      md.set({ highlight: (code, info) => highlightBlock(highlighter, code, info, state) })
    }
    const html = md.renderer.render(tokens, md.options, env)
    return {
      html,
      css: state.css.join(''),
      errors: [...state.errors],
      missingLanguages: [...state.missing],
    }
  }
}

// Returning '' makes markdown-it emit its own escaped <pre><code> block.
function highlightBlock(highlighter: CodeHighlighter, code: string, info: string, state: RenderState): string {
  const name = languageName(info)
  if (name === '') return ''
  const status = highlighter.languageStatus(name)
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

// A name the messages cannot carry (a non-Latin alias) just stays plain.
function noteMissing(name: string, state: RenderState): void {
  if (!isLanguageName(name) || state.missing.size >= MAX_LANGUAGES_PER_MESSAGE) return
  state.missing.add(name)
}

function languageName(info: string): string {
  return info.trim().split(/\s+/u)[0].toLowerCase()
}
