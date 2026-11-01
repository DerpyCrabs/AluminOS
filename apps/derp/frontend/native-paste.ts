import { Effect, Schema } from 'effect'
import { apiSchemaEffect, postSchemaEffect } from '@/lib/api/client'
import { registerDesktopCloseHandler } from './close-handlers'
import type { DesktopBridge } from './bridge'

const snapshotSchema = Schema.Struct({
  paths: Schema.Array(Schema.String), generation: Schema.String, cut: Schema.Boolean,
})
const jobSchema = Schema.Struct({
  status: Schema.String, completed: Schema.Number, skipped: Schema.Number,
  errors: Schema.Array(Schema.Struct({ path: Schema.String, message: Schema.String })),
})
const native = <A>(call: () => Promise<A>) => Effect.tryPromise({
  try: call, catch: (error) => error instanceof Error ? error : new Error(String(error)),
})

/** Clipboard ownership stays native; host library jobs use ordinary app HTTP.
 * Keep the transfer in the existing close-flush set until actual completion. */
export function pasteDesktopFiles(bridge: DesktopBridge, directory: string, refresh: () => void): Promise<number> {
  if (!bridge.readFileClipboard || !bridge.completeFileClipboard) return bridge.paste(directory)
  const transfer = native(() => bridge.hasFileClipboard()).pipe(
    Effect.flatMap((hasFiles) => !hasFiles ? Effect.succeed(0) : native(() => bridge.readFileClipboard!()).pipe(
      Effect.flatMap(Schema.decodeUnknownEffect(snapshotSchema)),
      Effect.flatMap((snapshot) => {
        if (!snapshot.paths.length || snapshot.paths.length > 1024 || !/^[1-9][0-9]{0,19}$/.test(snapshot.generation))
          return Effect.fail(new Error('Invalid native file clipboard'))
        const wait = (id: string): Effect.Effect<number, unknown> => apiSchemaEffect(jobSchema, `/api/file-jobs/${encodeURIComponent(id)}`).pipe(
          Effect.flatMap((job) => {
            if (['queued', 'running', 'conflict'].includes(job.status))
              return Effect.sleep(250).pipe(Effect.andThen(Effect.suspend(() => wait(id))))
            if (job.status !== 'completed' || job.skipped !== 0 || job.errors.length)
              return Effect.fail(new Error(job.errors[0]?.message || `File transfer ${job.status}${job.skipped ? ' with skipped items' : ''}`))
            return Effect.succeed(snapshot.paths.length)
          }),
        )
        return postSchemaEffect(Schema.Struct({ id: Schema.String }), '/api/file-jobs', {
          operation: snapshot.cut ? 'move' : 'copy', paths: snapshot.paths, destination: directory,
        }).pipe(
          Effect.tap(() => Effect.sync(refresh)),
          Effect.flatMap(({ id }) => wait(id)),
          Effect.tapError(() => native(() => bridge.completeFileClipboard!(snapshot.generation, false)).pipe(
            Effect.catch(() => Effect.succeed(undefined)), // Keep the original transfer failure.
          )),
          // Native completion can reject a stale view. It is already the one
          // terminal acknowledgement; do not follow it with a second failure.
          Effect.tap(() => native(() => bridge.completeFileClipboard!(snapshot.generation, true))),
        )
      }),
    )),
  )
  const pending = Effect.runPromise(transfer)
  const stop = registerDesktopCloseHandler(() => native(() => pending).pipe(Effect.asVoid))
  return pending.finally(() => { stop?.(); refresh() })
}
