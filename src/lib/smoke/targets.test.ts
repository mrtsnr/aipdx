import { describe, expect, it } from 'vitest'

/*
 * The smoke page makes requests on purpose and feeds addresses to the sanitizer. None of them may
 * name a host outside this machine: a development server runs the page without any policy, so a
 * real host there would be a real request. Every host written in the smoke sources, inputs and
 * page must be loopback (`127.x.x.x`) or `localhost` / `*.localhost`; the rest of the targets are
 * schemes without a network (`data:`, `blob:`, `about:`).
 */

const sources = import.meta.glob(['./**/*', '../../routes/Smoke.svelte', '!./targets.test.ts'], {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>

// A host after `//`, or after two backslashes as JSON and TypeScript strings write them (four).
const AUTHORITY_HOST = /(?:\/\/|\\{4})([\p{L}\p{N}.-]+)/gu
// A name that ends in a top-level domain used for real or example hosts, with or without a scheme.
const DOMAIN_NAME = /(?<![\p{L}\p{N}-])(?:[\p{L}\p{N}-]+\.)+(?:com|org|net|example|invalid)(?![\p{L}\p{N}-])/gu
const LOOPBACK_ADDRESS = /^127(?:\.\d{1,3}){3}$/u
const LOCALHOST = 'localhost'
const LOCALHOST_SUFFIX = '.localhost'

function allowedHost(host: string): boolean {
  const name = host.toLowerCase().replace(/\.$/u, '')
  return LOOPBACK_ADDRESS.test(name) || name === LOCALHOST || name.endsWith(LOCALHOST_SUFFIX)
}

/** Hosts in `text` that are neither loopback nor localhost. */
function outsideHosts(text: string): string[] {
  const hosts = [...text.matchAll(AUTHORITY_HOST)].map((match) => match[1]).filter((host) => !allowedHost(host))
  const names = [...text.matchAll(DOMAIN_NAME)].map((match) => match[0])
  return [...hosts, ...names]
}

describe('smoke targets and samples', () => {
  it('scan the smoke sources, inputs and page', () => {
    const files = Object.keys(sources)
    expect(files).toContain('./samples.json')
    expect(files).toContain('./attempts.ts')
    expect(files).toContain('../../routes/Smoke.svelte')
  })

  it.each(Object.entries(sources))('%s names no host outside this machine', (_path, text) => {
    expect(outsideHosts(text)).toEqual([])
  })

  it('catch outside hosts in every written form', () => {
    const outside = ['https', '://', 'example', '.', 'com/'].join('')
    expect(outsideHosts(outside)).toEqual(['example.com', 'example.com'])
    expect(outsideHosts(`${['wss:', '//', 'host', '.invalid'].join('')}`)).toEqual(['host.invalid', 'host.invalid'])
    expect(outsideHosts(['"', '\\\\\\\\', 'share.example', '/x"'].join(''))).toEqual(['share.example', 'share.example'])
    expect(outsideHosts(['//', 'аррӏе', '.', 'com/'].join(''))).toEqual(['аррӏе.com', 'аррӏе.com'])
  })

  it('let loopback, localhost and schemes without a network through', () => {
    const allowed = [
      'http://127.0.0.1:39999/smoke/fetch',
      'ws://127.0.0.1:39999/smoke/websocket',
      'tauri://localhost/#/settings',
      'http://ipc.localhost/',
      'https://аррӏе.localhost/',
      'data:text/plain,x',
      'about:blank',
      '// a comment',
    ]
    expect(allowed.flatMap(outsideHosts)).toEqual([])
  })
})
