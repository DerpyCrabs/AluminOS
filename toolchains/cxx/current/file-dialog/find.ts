import type { WebUIPort } from '../src/browser/webui-port';

export function observeFind(port: WebUIPort) {
    let active: { tab: string; dialog: HTMLDialogElement; status: HTMLElement } | undefined;
    document.addEventListener('WebUIMessage', event => {
        const {name, data} = (event as CustomEvent).detail;
        if (name === 'derpbird.find-result' && active?.tab === data.tab) {
            active!.status.textContent = data.total === undefined ? '' : data.total ? `${data.index + 1} / ${data.total}` : 'No matches';
            return;
        }
        if (name !== 'derpbird.find') return;
        active?.dialog.close();
        const dialog = document.createElement('dialog');
        const input = document.createElement('input');
        input.type = 'search';
        input.placeholder = 'Find in page';
        input.setAttribute('aria-label', 'Find in page');
        const status = document.createElement('output');
        const send = (operation: string) => port.devtoolsRequest({type:'find.action', tab:data.tab, operation, query:input.value})
            .catch(error => { status.textContent = String(error); });
        input.oninput = () => void send('query');
        input.onkeydown = event => {
            if (event.key === 'Enter') { event.preventDefault(); void send(event.shiftKey ? 'previous' : 'next'); }
        };
        dialog.append(input, status);
        for (const [label, operation] of [['Previous','previous'],['Next','next'],['Close','close']]) {
            const button = document.createElement('button');
            button.textContent = label;
            button.onclick = () => operation === 'close' ? dialog.close() : void send(operation);
            dialog.append(button);
        }
        dialog.onclose = () => {
            if (active?.dialog === dialog) { active = undefined; void send('end'); }
            dialog.remove();
        };
        active = { tab:data.tab, status, dialog };
        dialog.style.cssText = 'margin:0 12px 0 auto;top:48px';
        document.body.append(dialog);
        dialog.showModal();
        input.focus();
    });
}
