import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  COMMAND_NOT_FOUND_KIND,
  invokeCommand,
  IpcError,
  NOT_ALLOWED_KIND,
  smokeInfo,
  UNKNOWN_ERROR_KIND,
} from '../ipc'
import {
  cssSupportCheck,
  identityChecks,
  navigationResult,
  smokeInfoFailureStatus,
  windowOpenFromClick,
  windowOpenResult,
} from './page-probes'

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
    const rows = await identityChecks(true)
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

  it('fails the rows on any command error in a build that registers the command', async () => {
    vi.mocked(smokeInfo).mockRejectedValue(new IpcError('smoke_info', COMMAND_NOT_FOUND_KIND))
    const rows = await identityChecks(true)
    expect(rows.map(({ id, status }) => [id, status])).toEqual([
      ['identity', 'fail'],
      ['webkit-version', 'fail'],
      ['ipc-custom-protocol', 'fail'],
    ])
    expect(rows[0].facts).toEqual({
      command: 'smoke_info',
      error: 'IpcError',
      kind: COMMAND_NOT_FOUND_KIND,
      commandExpected: true,
    })
  })

  it('marks the rows unavailable only where the command is missing on purpose, without throwing', async () => {
    vi.mocked(smokeInfo).mockRejectedValue(new IpcError('smoke_info', COMMAND_NOT_FOUND_KIND))
    const rows = await identityChecks(false)
    expect(rows.map(({ id, status }) => [id, status])).toEqual([
      ['identity', 'unavailable'],
      ['webkit-version', 'unavailable'],
      ['ipc-custom-protocol', 'fail'],
    ])
  })

  it('fails the rows on a page with no Tauri runtime behind it', async () => {
    // The real command call, from the module instance this file and page-probes were loaded with:
    // a fresh import after a module reset would throw another IpcError class.
    vi.mocked(smokeInfo).mockImplementation(() => invokeCommand('smoke_info'))
    expect('__TAURI_INTERNALS__' in window).toBe(false)
    const rows = await identityChecks(false)
    expect(rows.map(({ id, status }) => [id, status])).toEqual([
      ['identity', 'fail'],
      ['webkit-version', 'fail'],
      ['ipc-custom-protocol', 'fail'],
    ])
    expect(rows[0].facts).toMatchObject({ error: 'IpcError', kind: UNKNOWN_ERROR_KIND, commandExpected: false })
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

describe('smokeInfoFailureStatus', () => {
  it('fails every error where the command must exist', () => {
    expect(smokeInfoFailureStatus(new IpcError('smoke_info', COMMAND_NOT_FOUND_KIND), true)).toBe('fail')
    expect(smokeInfoFailureStatus(new IpcError('smoke_info', 'unknown'), true)).toBe('fail')
    expect(smokeInfoFailureStatus(new TypeError('x'), true)).toBe('fail')
  })

  it('accepts only a missing command where the command is missing on purpose', () => {
    expect(smokeInfoFailureStatus(new IpcError('smoke_info', COMMAND_NOT_FOUND_KIND), false)).toBe('unavailable')
    expect(smokeInfoFailureStatus(new IpcError('smoke_info', NOT_ALLOWED_KIND), false)).toBe('fail')
    expect(smokeInfoFailureStatus(new IpcError('smoke_info', 'unknown'), false)).toBe('fail')
    expect(smokeInfoFailureStatus(new IpcError('smoke_info', 'io'), false)).toBe('fail')
    expect(smokeInfoFailureStatus(new TypeError('x'), false)).toBe('fail')
  })
})

describe('SMOKE_COMMAND_EXPECTED', () => {
  afterEach(() => {
    vi.unstubAllEnvs()
    vi.resetModules()
  })

  it('follows the debug flag Tauri builds the frontend with', async () => {
    vi.stubEnv('TAURI_ENV_DEBUG', 'true')
    vi.resetModules()
    expect((await import('./page-probes')).SMOKE_COMMAND_EXPECTED).toBe(true)
    vi.stubEnv('TAURI_ENV_DEBUG', 'false')
    vi.resetModules()
    expect((await import('./page-probes')).SMOKE_COMMAND_EXPECTED).toBe(false)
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

describe('windowOpenResult', () => {
  it('passes a click with user activation that got no window', () => {
    expect(windowOpenResult({ activation: true, returnedWindow: false })).toEqual({
      id: 'window-open',
      status: 'pass',
      facts: { trustedClick: true, userActivation: 'true', returnedWindow: false },
    })
    expect(windowOpenResult({ activation: null, returnedWindow: false }).status).toBe('pass')
  })

  it('fails a window that opened, and a click the engine says had no user activation', () => {
    expect(windowOpenResult({ activation: true, returnedWindow: true }).status).toBe('fail')
    expect(windowOpenResult({ activation: false, returnedWindow: false }).status).toBe('fail')
  })
})

describe('windowOpenFromClick', () => {
  const trustedClick = { isTrusted: true } as MouseEvent

  it('ignores a click the user did not make and opens nothing', () => {
    const open = vi.spyOn(window, 'open')
    expect(windowOpenFromClick(new MouseEvent('click'))).toBeNull()
    expect(open).not.toHaveBeenCalled()
  })

  it('asks for about:blank and closes a window it was given', () => {
    const close = vi.fn()
    const open = vi.spyOn(window, 'open').mockReturnValue({ close } as unknown as Window)
    expect(windowOpenFromClick(trustedClick)?.status).toBe('fail')
    expect(open).toHaveBeenCalledWith('about:blank', '_blank')
    expect(close).toHaveBeenCalledOnce()
    open.mockReturnValue(null)
    expect(windowOpenFromClick(trustedClick)?.status).toBe('pass')
  })
})

describe('navigationResult', () => {
  const HERE = 'tauri://localhost/#/__smoke'

  it('passes when the address held and the page was never hidden', () => {
    expect(navigationResult(HERE, HERE, false)).toEqual({
      id: 'cross-origin-navigation',
      status: 'pass',
      facts: { stayed: true, pageHidden: false, target: 'about:blank', heldMs: 2_000 },
    })
  })

  it('fails when the address changed or the page was hidden', () => {
    expect(navigationResult(HERE, 'about:blank', false).status).toBe('fail')
    expect(navigationResult(HERE, HERE, true).status).toBe('fail')
  })
})
