import { describe, expect, it } from 'vitest'

/**
 * Only the IPC module may reach the Tauri runtime, so every call to the backend passes the one
 * wrapper that drops backend error text. Test files are exempt: they mock the Tauri packages.
 */
const BOUNDARY_MODULE = '/src/lib/ipc.ts'

const sources = import.meta.glob<string>(['/src/**/*.ts', '/src/**/*.svelte', '!/src/**/*.test.ts'], {
  query: '?raw',
  import: 'default',
  eager: true,
})

// An import of a Tauri package, or direct use of the globals the Tauri runtime injects.
const TAURI_ACCESS = /['"`]@tauri-apps\/|__TAURI(?:_INTERNALS)?__/

describe('Tauri boundary', () => {
  it('finds the modules to check', () => {
    expect(Object.keys(sources)).toEqual(expect.arrayContaining([BOUNDARY_MODULE, '/src/main.ts']))
  })

  it('lets only the IPC module reach the Tauri runtime', () => {
    const reaching = Object.entries(sources)
      .filter(([, source]) => TAURI_ACCESS.test(source))
      .map(([path]) => path)
    expect(reaching).toEqual([BOUNDARY_MODULE])
  })
})
