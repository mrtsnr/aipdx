/**
 * The only way the UI talks to the Rust side, and the only error path of the UI.
 * There is no fallback transport: outside the app window every command fails.
 */

import { invoke, type InvokeArgs } from '@tauri-apps/api/core'

/** Kind given to failures whose payload does not carry a usable kind. */
export const UNKNOWN_ERROR_KIND = 'unknown'

/** Replaces a report field that is not a short identifier, so free text never gets stored. */
export const INVALID_REPORT_FIELD = 'invalid'

const MAX_STORED_REPORTS = 100

// Codes, components and error kinds are identifiers; anything else may hold user content.
const IDENTIFIER = /^[A-Za-z0-9_.:-]{1,64}$/

/** A failed command. Keeps the command name and the error kind; the backend message is dropped. */
export class IpcError extends Error {
  readonly command: string
  readonly kind: string

  constructor(command: string, kind: string) {
    super(`${command}: ${kind}`)
    this.name = 'IpcError'
    this.command = command
    this.kind = kind
  }
}

/** What the UI may record about an error: which error and where, never its text. */
export interface ErrorReport {
  readonly code: string
  readonly component: string
}

const reports: ErrorReport[] = []

/** Runs a backend command; a rejection becomes an `IpcError` carrying only its kind. */
export async function invokeCommand<T>(command: string, args?: InvokeArgs): Promise<T> {
  try {
    return await invoke<T>(command, args)
  } catch (error) {
    throw new IpcError(command, errorKind(error))
  }
}

/**
 * Records an error by code and component. Other properties of the argument are ignored.
 * Kept in memory until the backend has a command to receive reports.
 */
export function reportError(report: ErrorReport): void {
  reports.push({ code: identifierOrInvalid(report.code), component: identifierOrInvalid(report.component) })
  if (reports.length > MAX_STORED_REPORTS) reports.shift()
}

/** The most recent reports, oldest first. */
export function reportedErrors(): readonly ErrorReport[] {
  return [...reports]
}

function errorKind(error: unknown): string {
  if (typeof error !== 'object' || error === null || !Object.hasOwn(error, 'kind')) {
    return UNKNOWN_ERROR_KIND
  }
  const { kind } = error as { readonly kind: unknown }
  return typeof kind === 'string' && IDENTIFIER.test(kind) ? kind : UNKNOWN_ERROR_KIND
}

function identifierOrInvalid(value: unknown): string {
  return typeof value === 'string' && IDENTIFIER.test(value) ? value : INVALID_REPORT_FIELD
}
