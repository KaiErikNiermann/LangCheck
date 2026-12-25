/**
 * What the checking pipeline needs of the core, and nothing more.
 *
 * The Checker and the diagnostic actions only ever ask whether the core is
 * up, why it is not, and send it a request. Typing them against this rather
 * than the stdio LanguageClient is what lets the same pipeline run in the web
 * extension, whose core sits behind a native messaging port.
 */
import type { languagecheck } from '../proto/checker';

export interface CoreTransport {
    readonly isRunning: boolean;
    readonly lastFailure: string | null;
    sendRequest(request: languagecheck.Request.$Properties): Promise<languagecheck.Response>;
}

/**
 * Why a request to a core that was stopped on purpose has no answer: a
 * restart, a new binary, the window closing. Not a failure to report, and
 * whatever stopped the core sees to it that the text is checked again.
 */
export class CoreStoppedError extends Error {
    constructor(message = 'The core was stopped') {
        super(message);
    }
}

/**
 * Why a request to a core that died on its own has no answer. The client
 * restarts it, so the check it was running is made again like one a deliberate
 * stop cut off; the class of its own lets a text that keeps killing the core be
 * told apart. A core that stays dead is reported by the client's giving up.
 */
export class CoreCrashedError extends CoreStoppedError {
    constructor() {
        super('Process exited unexpectedly');
    }
}

/** Where the transport is found: it is replaced when the core restarts. */
export interface CoreHandle {
    readonly client: CoreTransport | null;
    /**
     * Whether a process is up, or on its way up, that has yet to answer its
     * Initialize. A check sent now would be answered without the dictionary.
     * Absent where the transport holds requests back itself (the web).
     */
    readonly starting?: boolean;
}
