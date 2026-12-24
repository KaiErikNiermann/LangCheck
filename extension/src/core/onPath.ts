import * as fs from 'fs';
import * as path from 'path';

/**
 * Whether a program called `name` is on the PATH.
 *
 * Looked up here rather than asked of a shell: `command -v` is no command of
 * Windows' shell, and starting one holds up the extension host.
 */
export function isOnPath(
    name: string,
    env: NodeJS.ProcessEnv = process.env,
    platform: NodeJS.Platform = process.platform,
): boolean {
    const windows = platform === 'win32';
    // On Windows the extension says what can be run, elsewhere the mode does.
    const names = windows ? (env['PATHEXT'] ?? '.COM;.EXE;.BAT;.CMD').split(';').map(ext => name + ext) : [name];
    return (env['PATH'] ?? '')
        .split(windows ? ';' : ':')
        .filter(dir => dir !== '')
        .some(dir => names.some(file => isRunnable(path.join(dir, file))));
}

function isRunnable(file: string): boolean {
    try {
        fs.accessSync(file, fs.constants.X_OK);
        return fs.statSync(file).isFile();
    } catch {
        return false;
    }
}
