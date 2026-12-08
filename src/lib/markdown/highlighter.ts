/**
 * Shiki code highlighting for the Markdown worker. Colours become classes (the
 * sanitizer drops `style`), so both themes are always requested together.
 */
import { createHighlighterCore, type HighlighterCore } from 'shiki/core'
import { createJavaScriptRegexEngine } from 'shiki/engine/javascript'
import githubDark from 'shiki/themes/github-dark.mjs'
import githubLight from 'shiki/themes/github-light.mjs'
import { transformerStyleToClass } from '@shikijs/transformers'
import { bundledLanguageLoader, startupLanguageLoaders } from './languages'

const THEMES = { light: 'github-light', dark: 'github-dark' } as const

// Longer lines are left untokenized so one minified line cannot stall the worker.
const MAX_TOKENIZED_LINE_LENGTH = 2000

export interface HighlightedCode {
  html: string
  /** Class rules for the colours used in `html`. */
  css: string
}

export interface CodeHighlighter {
  /** Loads a bundled grammar on first use; false when no bundled grammar has that name. */
  ensureLanguage(name: string): Promise<boolean>
  /** Highlights with a loaded grammar; null when the language is not loaded. */
  highlight(code: string, name: string): HighlightedCode | null
}

/** Creates the highlighter with the startup languages already loaded. */
export async function createShikiHighlighter(): Promise<CodeHighlighter> {
  const core = await createHighlighterCore({
    themes: [githubLight, githubDark],
    langs: startupLanguageLoaders(),
    // Grammars that the JavaScript engine cannot convert are skipped instead of throwing.
    engine: createJavaScriptRegexEngine({ forgiving: true }),
  })
  return {
    async ensureLanguage(name) {
      if (isLoaded(core, name)) return true
      const loader = bundledLanguageLoader(name)
      if (loader === undefined) return false
      await core.loadLanguage(loader)
      return true
    },
    highlight(code, name) {
      if (!isLoaded(core, name)) return null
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
    },
  }
}

function isLoaded(core: HighlighterCore, name: string): boolean {
  return core.getLoadedLanguages().includes(name)
}
