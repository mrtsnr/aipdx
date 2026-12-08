/**
 * Markdown to HTML for the worker. Raw HTML in the source stays text; the
 * output is still treated as untrusted and sanitized on the main thread.
 */
import MarkdownIt, { type MarkdownIt as MarkdownParser, type Token } from 'markdown-it'
import type { CodeHighlighter } from './highlighter'
import type { WorkerErrorCode } from './protocol'

export interface RenderOutput {
  html: string
  /** Class rules for highlighted code blocks in `html`. */
  css: string
  errors: WorkerErrorCode[]
}

export type MarkdownRenderer = (markdown: string) => Promise<RenderOutput>

/** Builds a renderer; without a highlighter code blocks stay plain, escaped text. */
export function createMarkdownRenderer(highlighter: CodeHighlighter | null): MarkdownRenderer {
  const md = new MarkdownIt({ html: false, linkify: true })
  md.linkify.set({ fuzzyEmail: false })

  return async (markdown) => {
    const env = {}
    const tokens = md.parse(markdown, env)
    const errors = new Set<WorkerErrorCode>()
    const css: string[] = []
    if (highlighter !== null) {
      await loadFenceLanguages(md, tokens, highlighter, errors)
      md.set({ highlight: (code, info) => highlightBlock(highlighter, code, info, css, errors) })
    }
    const html = md.renderer.render(tokens, md.options, env)
    return { html, css: css.join(''), errors: [...errors] }
  }
}

async function loadFenceLanguages(
  md: MarkdownParser,
  tokens: Token[],
  highlighter: CodeHighlighter,
  errors: Set<WorkerErrorCode>,
): Promise<void> {
  const names = new Set(
    tokens
      .filter((token) => token.type === 'fence')
      .map((token) => languageName(md.utils.unescapeAll(token.info)))
      .filter((name) => name !== ''),
  )
  for (const name of names) {
    try {
      await highlighter.ensureLanguage(name)
    } catch {
      errors.add('language_load_failed')
    }
  }
}

// Returning '' makes markdown-it emit its own escaped <pre><code> block.
function highlightBlock(
  highlighter: CodeHighlighter,
  code: string,
  info: string,
  css: string[],
  errors: Set<WorkerErrorCode>,
): string {
  const name = languageName(info)
  if (name === '') return ''
  try {
    const result = highlighter.highlight(code, name)
    if (result === null) return ''
    css.push(result.css)
    return result.html
  } catch {
    errors.add('highlight_failed')
    return ''
  }
}

function languageName(info: string): string {
  return info.trim().split(/\s+/u)[0].toLowerCase()
}
