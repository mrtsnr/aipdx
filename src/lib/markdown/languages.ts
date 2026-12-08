/**
 * Code block languages. The startup set is loaded when the Markdown worker starts;
 * any other bundled grammar is loaded on first use from its own chunk.
 */
import { bundledLanguages, type BundledLanguage } from 'shiki/langs'
import type { LanguageInput } from 'shiki/core'

export const STARTUP_LANGUAGES = [
  'typescript',
  'tsx',
  'javascript',
  'jsx',
  'json',
  'bash',
  'python',
  'rust',
  'go',
  'java',
  'c',
  'cpp',
  'html',
  'css',
  'markdown',
  'yaml',
  'toml',
  'sql',
  'diff',
] as const satisfies readonly BundledLanguage[]

/**
 * Returns the grammar loader for a bundled language name or alias.
 * The name comes from transcript text, so only own keys count (never `constructor` and friends).
 */
export function bundledLanguageLoader(name: string): LanguageInput | undefined {
  return Object.hasOwn(bundledLanguages, name) ? bundledLanguages[name as BundledLanguage] : undefined
}

/** Grammar loaders for the startup set, in list order. */
export function startupLanguageLoaders(): LanguageInput[] {
  return STARTUP_LANGUAGES.map((name) => bundledLanguages[name])
}
