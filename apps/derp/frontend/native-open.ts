import { Effect, Schema } from 'effect'
import { postSchemaEffect } from '@/lib/api/client'
import type { DesktopBridge } from './bridge'
const resolvedTarget = Schema.Struct({
  path: Schema.String,
  isDirectory: Schema.Boolean,
  mediaType: Schema.String,
})
/** Host metadata is ordinary app HTTP. Window creation remains a direct typed
 * native call; the frontend never sends native lifecycle commands over HTTP. */
export function openDesktopTarget(bridge: DesktopBridge, path: string, reader = false): Promise<void> {
  if (!bridge.openResolved) return bridge.open(path, reader)
  return Effect.runPromise(
    postSchemaEffect(resolvedTarget, '/api/desktop/resolve', { path, absolute: false }).pipe(
      Effect.flatMap((target) => Effect.tryPromise({
        try: () => bridge.openResolved!({ ...target, reader }),
        catch: (error) => error instanceof Error ? error : new Error(String(error)),
      })),
    ),
  )
}
