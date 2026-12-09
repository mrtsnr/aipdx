/**
 * Sanitizer output put through the live document, where the HTML is parsed again with scripting
 * enabled. Mutation XSS shows up only there, so jsdom results are not enough.
 */
import { sanitizeMarkdownHtml, sanitizerConfig } from '../markdown/sanitize'
import { VIOLATION_WAIT_MS } from './attempts'
import { isSafeLinkTarget, passIf, unexpectedMarkup, type CheckResult } from './checks'
import samples from './samples.json'

const LIST_SEPARATOR = ','
const LINK_SELECTOR = 'a[href]'
const HREF = 'href'

/** Mutation XSS candidates: after insertion only allowed markup, no violation, no request. */
export async function mxssCheck(container: HTMLElement): Promise<CheckResult> {
  const config = sanitizerConfig()
  const tags = new Set(config.ALLOWED_TAGS)
  const attributes = new Set(config.ALLOWED_ATTR)
  const failed: number[] = []
  const [violations, requests] = await watchInsertion(() => {
    samples.mxss.forEach((vector, index) => {
      container.innerHTML = sanitizeMarkdownHtml(vector)
      if (unexpectedMarkup(container, tags, attributes).length > 0) failed.push(index)
    })
  })
  container.replaceChildren()
  return {
    id: 'sanitizer-mxss',
    status: passIf(failed.length === 0 && violations === 0 && requests === 0),
    facts: { vectors: samples.mxss.length, failed: failed.join(LIST_SEPARATOR), violations, requests },
  }
}

/** Link targets as the engine's URL parser normalizes them: absent, a `#fragment` or `https:`. */
export async function linkCheck(container: HTMLElement): Promise<CheckResult> {
  const failed: number[] = []
  let kept = 0
  const [violations, requests] = await watchInsertion(() => {
    samples.links.forEach((vector, index) => {
      container.innerHTML = sanitizeMarkdownHtml(vector)
      const hrefs = [...container.querySelectorAll(LINK_SELECTOR)].map((link) => link.getAttribute(HREF) ?? '')
      kept += hrefs.length
      if (!hrefs.every(isSafeLinkTarget)) failed.push(index)
    })
  })
  container.replaceChildren()
  return {
    id: 'sanitizer-links',
    status: passIf(failed.length === 0 && violations === 0 && requests === 0),
    facts: { vectors: samples.links.length, keptLinks: kept, failed: failed.join(LIST_SEPARATOR), violations, requests },
  }
}

/** Runs `insert`, then counts policy violations and new resource requests it caused. */
async function watchInsertion(insert: () => void): Promise<[number, number]> {
  let violations = 0
  const onViolation = (): void => {
    violations += 1
  }
  const requestsBefore = performance.getEntriesByType('resource').length
  document.addEventListener('securitypolicyviolation', onViolation)
  insert()
  await new Promise((resolve) => setTimeout(resolve, VIOLATION_WAIT_MS))
  document.removeEventListener('securitypolicyviolation', onViolation)
  return [violations, performance.getEntriesByType('resource').length - requestsBefore]
}
