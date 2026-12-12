import {expect, test} from 'bun:test';
import {chromium} from 'playwright';
import type {DecisionView} from './decisions';

test('decision actions use the current revision and respect connection and busy state', async () => {
    const fixture = await Bun.build({
        entrypoints: ['./decision-fixture.tsx'],
        files: {'./decision-fixture.tsx': `
            import {useState} from 'react';
            import {createRoot} from 'react-dom/client';
            import {SessionDecisions} from './frontend/src/decisions';
            function Fixture() {
                const [busy, setBusy] = useState(false);
                const [connected, setConnected] = useState(true);
                const [selection, setSelection] = useState();
                return <>
                    <label><input type="checkbox" checked={busy} onChange={e => setBusy(e.target.checked)}/>Busy</label>
                    <label><input type="checkbox" checked={!connected} onChange={e => setConnected(!e.target.checked)}/>Offline</label>
                    <SessionDecisions session="test/session" revision="1" busy={busy} connected={connected}
                        selection={selection} onReply={setSelection} onClear={() => setSelection(undefined)}
                        onError={message => { throw Error(message); }}/>
                    <input id="prompt"/>
                </>;
            }
            createRoot(document.getElementById('root')).render(<Fixture/>);
        `},
        target: 'browser',
    });
    const script = await fixture.outputs[0].text();
    const server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
        if (new URL(request.url).pathname === '/fixture.js') {
            return new Response(script, {headers: {'Content-Type': 'text/javascript'}});
        }
        return new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>', {
            headers: {'Content-Type': 'text/html'},
        });
    }});
    let browser: Awaited<ReturnType<typeof chromium.launch>> | undefined;
    try {
        browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
        const page = await browser.newPage({reducedMotion: 'reduce'});
        page.setDefaultTimeout(5000);
        let decision: DecisionView = {
            decisionId: 'decision-1', revision: 7, questionRevision: 3, question: 'Proceed?',
            state: 'pending', origin: {promptId: 'origin'}, replies: [], queuedReplies: [],
        };
        await page.route('**/api/sessions/test%2Fsession/decisions', async route => {
            if (route.request().method() === 'POST') {
                const {type} = route.request().postDataJSON();
                const nextState: Record<string, string> = {'decision.defer': 'deferred', 'decision.reopen': 'pending', 'decision.cancel': 'cancelled'};
                const state = nextState[type];
                decision = {...decision, state: state ?? decision.state, revision: decision.revision + 1};
                await route.fulfill({json: {}});
                return;
            }
            await route.fulfill({json: {sessionId: 'test/session', decisions: [decision], omittedTerminal: 0}});
        });
        await page.goto(server.url.href);
        const disclosure = page.getByRole('button', {name: 'Decisions: 1 open'});
        await disclosure.click();
        const reply = page.getByRole('button', {name: 'Reply to Proceed?'});
        const defer = page.getByRole('button', {name: 'Defer Proceed?'});
        const reopen = page.getByRole('button', {name: 'Reopen Proceed?'});
        const cancel = page.getByRole('button', {name: 'Cancel decision: Proceed?'});

        const act = async (button: typeof defer, type: string, expectedRevision: number) => {
            const [request] = await Promise.all([
                page.waitForRequest(r => r.method() === 'POST' && r.url().endsWith('/decisions')),
                button.press('Enter'),
            ]);
            expect(request.postDataJSON()).toMatchObject({decisionId: 'decision-1', type, expectedRevision});
        };

        await reply.press('Enter');
        expect(await page.locator('#prompt').evaluate(node => node === document.activeElement)).toBe(true);
        await act(defer, 'decision.defer', 7);
        await reopen.waitFor();
        expect(await reopen.evaluate(node => node === document.activeElement)).toBe(true);

        for (const name of ['Offline', 'Busy']) {
            const guard = page.getByRole('checkbox', {name});
            await guard.check();
            for (const action of [reply, reopen, cancel, page.getByRole('button', {name: 'Refresh decisions'})]) {
                expect(await action.isDisabled()).toBe(true);
            }
            expect(await page.getByRole('link', {name: 'View origin for Proceed?'}).isVisible()).toBe(true);
            await guard.uncheck();
        }
        await act(reopen, 'decision.reopen', 8);
        await defer.waitFor();
        await act(cancel, 'decision.cancel', 9);
        await page.getByRole('listitem').waitFor({state: 'hidden'});
    } finally {
        await browser?.close();
        server.stop(true);
    }
});
