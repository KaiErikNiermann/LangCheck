import type { AddressInfo } from 'node:net';
import { createServer } from 'node:http';
import { WebSocket, WebSocketServer } from 'ws';

const REAL = 'vscode-file://vscode-app';
const SHOWN = 'http://vscode-app';

/**
 * A DevTools proxy that shows VS Code's own URL scheme as http.
 *
 * Bombadil 0.9.0 acts only on pages at http, https and file URLs, and drops
 * every action on any other. VS Code's window is at vscode-file.
 */
export async function startProxy(debuggingPort: number): Promise<{ url: string; close: () => void }> {
    const target = `127.0.0.1:${String(debuggingPort)}`;
    const server = createServer((request, response) => {
        void (async () => {
            try {
                const answer = await fetch(`http://${target}${request.url ?? '/'}`, { method: request.method ?? 'GET' });
                const own = `127.0.0.1:${String((server.address() as AddressInfo).port)}`;
                const body = (await answer.text()).replaceAll(REAL, SHOWN).replaceAll(target, own);
                response.writeHead(answer.status, { 'content-type': 'application/json' }).end(body);
            } catch (error) {
                response.writeHead(502).end(String(error));
            }
        })();
    });
    const sockets = new WebSocketServer({ server });
    sockets.on('connection', (client, request) => {
        const browser = new WebSocket(`ws://${target}${request.url ?? ''}`, { maxPayload: 0 });
        const early: string[] = [];
        client.on('message', data => {
            const message = String(data).replaceAll(SHOWN, REAL);
            if (browser.readyState === WebSocket.OPEN) browser.send(message);
            else early.push(message);
        });
        browser.on('open', () => { for (const message of early.splice(0)) browser.send(message); });
        browser.on('message', data => { client.send(String(data).replaceAll(REAL, SHOWN)); });
        for (const [one, other] of [[client, browser], [browser, client]] as const) {
            one.on('close', () => { other.close(); });
            one.on('error', () => { other.close(); });
        }
    });
    await new Promise<void>(resolve => { server.listen(0, '127.0.0.1', resolve); });
    return {
        url: `http://127.0.0.1:${String((server.address() as AddressInfo).port)}`,
        close: () => {
            for (const client of sockets.clients) client.terminate();
            server.close();
        },
    };
}
