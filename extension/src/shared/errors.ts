/**
 * What to tell a person about something thrown: an `Error`'s message without
 * the `Error: ` that `String()` puts before it, and anything else as text.
 */
export function errorMessage(thrown: unknown): string {
    return thrown instanceof Error ? thrown.message : String(thrown);
}
