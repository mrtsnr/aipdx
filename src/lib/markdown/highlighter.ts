/**
 * Shiki code highlighting for the Markdown worker. Colours become classes (the
 * sanitizer drops `style`), so both themes are always requested together.
 */
import { createHighlighterCore, type HighlighterCore, type RegexEngine } from 'shiki/core'
import { createJavaScriptRegexEngine } from 'shiki/engine/javascript'
import githubDark from 'shiki/themes/github-dark.mjs'
import githubLight from 'shiki/themes/github-light.mjs'
import { transformerStyleToClass } from '@shikijs/transformers'
import { bundledLanguageLoader, startupLanguageLoaders } from './languages'
// Tokenizing these lines once compiles a grammar's top-level patterns and those of the contexts most
// code opens (directive, class, block, generic, string, template, comment): most of its first-use cost.
import PREPARE_SAMPLE from './prepare-sample.txt?raw'

const THEMES = { light: 'github-light', dark: 'github-dark' } as const

/** Lines this long or longer are left untokenized so one minified line cannot stall the worker. */
export const MAX_TOKENIZED_LINE_LENGTH = 2000

export interface HighlightedCode {
  html: string
  /** Class rules for the colours used in `html`. */
  css: string
}

/**
 * `ready`: prepared, highlights at once; `pending`: a bundled grammar not prepared yet (loaded at
 * start or not); `unknown`: no grammar.
 */
export type LanguageStatus = 'ready' | 'pending' | 'unknown'

export interface CodeHighlighter {
  languageStatus(name: string): LanguageStatus
  /**
   * Loads a bundled grammar if needed and compiles its patterns by highlighting a short sample,
   * so the first-use cost is paid here, once, and never inside a block's render. False when no
   * bundled grammar has that name.
   */
  prepareLanguage(name: string): Promise<boolean>
  /** Highlights with a prepared grammar; null for any other language. */
  highlight(code: string, name: string): HighlightedCode | null
}

/**
 * The regex engine for every grammar. Forgiving: a pattern the JavaScript engine cannot
 * convert never matches instead of throwing, so one odd grammar cannot fail a whole block.
 */
export function createRegexEngine(): RegexEngine {
  return createJavaScriptRegexEngine({ forgiving: true })
}

/** Creates the highlighter with the startup grammars loaded; no grammar is prepared yet. */
export async function createShikiHighlighter(engine: RegexEngine = createRegexEngine()): Promise<CodeHighlighter> {
  const core = await createHighlighterCore({
    themes: [githubLight, githubDark],
    langs: startupLanguageLoaders(),
    engine,
  })
  const prepared = new Set<string>()
  return {
    languageStatus(name) {
      if (prepared.has(name)) return 'ready'
      return isLoaded(core, name) || bundledLanguageLoader(name) !== undefined ? 'pending' : 'unknown'
    },
    async prepareLanguage(name) {
      if (prepared.has(name)) return true
      if (!isLoaded(core, name)) {
        const loader = bundledLanguageLoader(name)
        if (loader === undefined) return false
        await core.loadLanguage(loader)
      }
      highlightWith(core, PREPARE_SAMPLE, name)
      prepared.add(name)
      return true
    },
    highlight(code, name) {
      return prepared.has(name) ? highlightWith(core, code, name) : null
    },
  }
}

function highlightWith(core: HighlighterCore, code: string, name: string): HighlightedCode {
  const styles = transformerStyleToClass()
  const html = core.codeToHtml(code, {
    lang: name,
    themes: THEMES,
    // Both themes as variables; the page picks one with light-dark(), like the design tokens.
    defaultColor: false,
    transformers: [styles],
    tokenizeMaxLineLength: MAX_TOKENIZED_LINE_LENGTH,
  })
  return { html, css: styles.getCSS() }
}

function isLoaded(core: HighlighterCore, name: string): boolean {
  return core.getLoadedLanguages().includes(name)
}
