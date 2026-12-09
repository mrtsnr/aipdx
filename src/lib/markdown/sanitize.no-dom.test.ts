// @vitest-environment node
import { expect, it } from 'vitest'

it('refuses to load without a DOM instead of passing HTML through unchanged', async () => {
  expect(typeof document).toBe('undefined')
  await expect(import('./sanitize')).rejects.toThrow('Markdown sanitizer needs a DOM')
})
