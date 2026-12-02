import type { WebUIPort } from '../src/browser/webui-port';
import { decodeSnapshot } from '../src/browser/protocol';

export function observeQualification(port: WebUIPort) {
    document.addEventListener('WebUIMessage', async event => {
        if ((event as CustomEvent).detail?.name !== 'derpbird.qualify-split') return;
        const snapshot = async () => decodeSnapshot(await port.snapshot());
        const initial = await snapshot();
        const original = initial.tabs.find(tab => tab.id === initial.activeTabId);
        if (!original || new URL(original.url).hostname !== 'aluminos.test')
            throw Error('Expected the runner HTTPS page');
        const origin = new URL(original.url).origin;
        const create = async (url = 'about:newtab') => {
            await port.request({type:'tab.create', private:false, url});
            const id = (await snapshot()).activeTabId;
            if (!id) throw Error('Missing new tab');
            return id;
        };
        const home = initial.workspaces?.active;
        if (!home) throw Error('Missing initial workspace');
        const tree = await create();
        await port.request({type:'tab.new-child', tabId:tree});
        const child = (await snapshot()).activeTabId;
        if (!child) throw Error('Missing child tab');
        const left = await create('https://derpbird-pane.test/system-runner-pane-left');
        const right = await create();
        await port.request({type:'tab.split', tabId:right, targetId:left, edge:'right'});
        const name = 'DerpBird qualification';
        const previous = initial.workspaces?.items.find(item =>
            item.id !== home && item.name === name && item.icon === 'code' && item.color === 'blue');
        if (previous) await port.request({type:'workspace.switch', id:previous.id});
        else await port.request({type:'workspace.create', name, icon:'code', color:'blue'});
        const other = await snapshot();
        if (!other.workspaces || other.workspaces.active === home || other.tabs.length !== 1 ||
            other.tabs.some(tab => tab.id === original.id)) throw Error('Invalid new workspace');
        await port.request({type:'workspace.switch', id:home});
        const restored = await snapshot();
        if (restored.workspaces?.active !== home || restored.tabs.length < 5 ||
            restored.tabs.find(tab => tab.id === child)?.parentId !== tree ||
            !restored.splits?.some(pair => pair.firstTabId === left && pair.secondTabId === right))
            throw Error('Workspace switch did not restore the split and tab tree');
        await port.request({type:'tab.close-group', tabId:tree});
        const closed = await snapshot();
        if (closed.tabs.length !== restored.tabs.length - 2 ||
            closed.tabs.some(tab => tab.id === tree || tab.id === child))
            throw Error('Closing a tab group did not remove both tabs');
        await port.request({type:'tab.activate', tabId:right});
        const page = origin + '/system-runner-pane-right';
        const waitTitle = async (pattern: RegExp) => {
            const deadline = performance.now() + 30000;
            while (performance.now() < deadline) {
                const state = await snapshot();
                const match = pattern.exec(state.tabs.find(tab => tab.id === right)?.title ?? '');
                if (match) return match[1];
                await new Promise(resolve => setTimeout(resolve, 200));
            }
            throw Error('Timed out waiting for the split page resource check');
        };
        await port.request({type:'tab.navigate', tabId:right, url:page + '?control'});
        const nonce = await waitTitle(/^control ([0-9a-f]{32})$/);
        const rules = initial.dynamicRules ?? '';
        const rule = 'aluminos.test derpbird-pane.test * block';
        try {
            await port.request({type:'blocking.dynamic-save', rules:[rules.trimEnd(),rule].filter(Boolean).join('\n')});
            await port.request({type:'blocking.log', visible:true});
            await port.request({type:'tab.navigate', tabId:right, url:page});
            const blocked = await waitTitle(/^right ([0-9a-f]{32})$/);
            if (blocked !== nonce) throw Error('Resource check belongs to another boot');
            const tracker = `https://derpbird-pane.test/system-runner-tracker-blocked.js?nonce=${nonce}`;
            const deadline = performance.now() + 30000;
            for (;;) {
                const log = (await snapshot()).blockingLog;
                if (log?.tabId === right && log.entries.some(entry =>
                    entry.url === tracker && entry.rule === `dynamic: ${rule}`)) break;
                if (performance.now() >= deadline) throw Error('Missing matching adblock rule in the request log');
                await new Promise(resolve => setTimeout(resolve, 200));
            }
        } finally {
            try {
                await port.request({type:'blocking.dynamic-save', rules});
            } finally {
                await port.request({type:'blocking.log', visible:!!initial.blockingLog});
            }
        }
        const until = performance.now() + 30000;
        while (performance.now() < until) {
            const current = await snapshot();
            if (current.downloads?.some(file => file.name === `derpbird-${nonce}.txt` && file.status === 'Finished')) {
                await port.request({type:'tab.inspect', tabId:right});
                return;
            }
            await new Promise(resolve => setTimeout(resolve, 200));
        }
        throw Error('Timed out waiting for the completed fixture download');
    });
}
