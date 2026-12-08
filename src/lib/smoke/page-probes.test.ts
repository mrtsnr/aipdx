import { afterEach, describe, expect, it, vi } from 'vitest'
import { IpcError, smokeInfo } from '../ipc'
import { cssSupportCheck, identityChecks } from './page-probes'

vi.mock('../ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../ipc')>()),
  smokeInfo: vi.fn(),
}))

const INFO = {
  webkit_version: '2.52.6',
  identifier: 'io.github.mrtsnr.aipdx.dev',
  data_dir: '/tmp/smoke/data/io.github.mrtsnr.aipdx.dev',
}

afterEach(() => {
  vi.mocked(smokeInfo).mockReset()
})

describe('identityChecks', () => {
  it('passes the debug identity and reports the engine version', async () => {
    vi.mocked(smokeInfo).mockResolvedValue(INFO)
    const rows = await identityChecks()
    expect(rows.map(({ id, status }) => [id, status])).toEqual([
      ['identity', 'pass'],
      ['webkit-version', 'info'],
      ['ipc-custom-protocol', 'fail'],
    ])
    expect(rows[1].facts).toEqual({ version: '2.52.6' })
  })

  it('fails a release identifier', async () => {
    vi.mocked(smokeInfo).mockResolvedValue({ ...INFO, identifier: 'io.github.mrtsnr.aipdx' })
    expect((await identityChecks())[0].status).toBe('fail')
  })

  it('marks the rows unavailable when the build has no smoke command, without throwing', async () => {
    vi.mocked(smokeInfo).mockRejectedValue(new IpcError('smoke_info', 'unknown'))
    const rows = await identityChecks()
    expect(rows.map(({ id, status }) => [id, status])).toEqual([
      ['identity', 'unavailable'],
      ['webkit-version', 'unavailable'],
      ['ipc-custom-protocol', 'fail'],
    ])
    expect(rows[0].facts).toEqual({ command: 'smoke_info', error: 'IpcError' })
  })

  it('counts IPC requests made with fetch and puts fetch back', async () => {
    const original = window.fetch
    vi.mocked(smokeInfo).mockImplementation(async () => {
      await window.fetch('ipc://localhost/smoke_info').catch(() => undefined)
      return INFO
    })
    window.fetch = vi.fn(async () => new Response())
    const fake = window.fetch
    try {
      const rows = await identityChecks()
      expect(rows[2]).toEqual({ id: 'ipc-custom-protocol', status: 'pass', facts: { ipcRequests: 1, failedRequests: 0 } })
      expect(window.fetch).toBe(fake)
    } finally {
      window.fetch = original
    }
  })

  it('fails when the IPC request failed and Tauri fell back to postMessage', async () => {
    const original = window.fetch
    window.fetch = vi.fn(async () => {
      throw new TypeError('refused')
    })
    vi.mocked(smokeInfo).mockImplementation(async () => {
      await window.fetch('ipc://localhost/smoke_info').catch(() => undefined)
      return INFO
    })
    try {
      const rows = await identityChecks()
      expect(rows[2].status).toBe('fail')
      expect(rows[2].facts).toEqual({ ipcRequests: 1, failedRequests: 1 })
    } finally {
      window.fetch = original
    }
  })
})

describe('cssSupportCheck', () => {
  it('requires :has() and records the guarded features', () => {
    const supports = vi.fn((query: string) => query.includes(':has'))
    vi.stubGlobal('CSS', { supports })
    expect(cssSupportCheck()).toEqual({
      id: 'css-supports',
      status: 'pass',
      facts: { contentVisibility: false, scrollbarColor: false, has: true },
    })
    supports.mockReturnValue(false)
    expect(cssSupportCheck().status).toBe('fail')
    vi.unstubAllGlobals()
  })
})
