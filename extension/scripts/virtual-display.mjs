#!/usr/bin/env node
/**
 * Run a command that opens VS Code windows on a virtual X display.
 *
 * Usage: node scripts/virtual-display.mjs <command> [args...]
 *
 * The e2e suites launch real VS Code (Electron) windows. On Linux they go to
 * a throwaway Xvfb display, so a local run does not open windows on top of
 * the developer's desktop. WAYLAND_DISPLAY is dropped as well: Electron
 * prefers Wayland whenever that variable is set, and would then open on the
 * real session despite DISPLAY pointing at Xvfb.
 *
 * Set LANGCHECK_E2E_HEADED=1 to watch the windows instead. Outside Linux
 * there is no Xvfb, and the command runs as given.
 */
import { spawn, spawnSync } from 'node:child_process';
import process from 'node:process';

const [command, ...given] = process.argv.slice(2);
// `pnpm run test:e2e -- --label scope` hands the `--` on as an argument, and
// vscode-test then ignores `--label` and runs every suite. Directly after the
// command it is only ever pnpm's separator.
const args = given[0] === '--' ? given.slice(1) : given;
if (!command) {
    console.error('usage: virtual-display.mjs <command> [args...]');
    process.exit(2);
}

const headed = process.env.LANGCHECK_E2E_HEADED === '1' || process.platform !== 'linux';

function run(file, argv, env) {
    const child = spawn(file, argv, { stdio: 'inherit', env });
    for (const signal of ['SIGINT', 'SIGTERM']) {
        process.on(signal, () => child.kill(signal));
    }
    child.on('exit', (code, signal) => {
        process.exitCode = code ?? (signal ? 128 : 1);
    });
}

if (headed) {
    run(command, args, process.env);
} else {
    // eslint-disable-next-line sonarjs/no-os-command-from-path -- probing PATH for the user's own xvfb-run is the intended lookup
    if (spawnSync('xvfb-run', ['--help'], { stdio: 'ignore' }).error) {
        console.error(
            'xvfb-run was not found, so the e2e windows would open on your desktop.\n'
            + 'Install Xvfb (Arch: xorg-server-xvfb, Debian/Ubuntu: xvfb), or set\n'
            + 'LANGCHECK_E2E_HEADED=1 to run with visible windows.',
        );
        process.exit(127);
    }
    const env = { ...process.env, XDG_SESSION_TYPE: 'x11' };
    delete env.WAYLAND_DISPLAY;
    // The size is stated because xvfb-run's own default is not the same
    // everywhere: 640x480 on Arch, where VS Code's panes cover the panel under
    // test, and 1280x1024 on Ubuntu, where CI runs.
    run('xvfb-run', ['-a', '-s', '-screen 0 1280x1024x24', command, ...args], env);
}
