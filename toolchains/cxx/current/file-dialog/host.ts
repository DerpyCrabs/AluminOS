import type { WebUIPort } from '../src/browser/webui-port';

export function observeFileDialog(webui: WebUIPort) {
    let close: (() => void) | undefined;
    document.addEventListener('WebUIMessage', event => {
        const { name, data } = (event as CustomEvent).detail;
        if (name !== 'derpbird.file-dialog') return;
        close?.();
        if (!data?.ticket) return;
        const ticket = String(data.ticket);
        const dialog = document.createElement('dialog');
        const frame = document.createElement('iframe');
        frame.title = data.spec.title;
        frame.setAttribute('sandbox', 'allow-scripts');
        frame.style.cssText = 'display:block;width:min(42rem,80vw);height:min(34rem,80vh);border:0';
        const channel = new MessageChannel();
        close = () => {
            channel.port1.close();
            dialog.remove();
            close = undefined;
        };
        channel.port1.onmessage = async ({ data: request }) => {
            try {
                const value = request.method === 'dialog' ? data :
                    await webui.devtoolsRequest({ type: 'dialog.action', ticket, args: request.args });
                channel.port1.postMessage({ reply: request.id, value });
            } catch (error) {
                channel.port1.postMessage({ reply: request.id, error: String(error) });
            }
        };
        frame.addEventListener('load', () => {
            frame.contentWindow?.postMessage('derpbird.file-dialog', '*', [channel.port2]);
        }, { once: true });
        frame.src = 'resource://ladybird/about-pages/derpbird-chooser.html';
        dialog.addEventListener('cancel', event => {
            event.preventDefault();
            void webui.devtoolsRequest({ type: 'dialog.action', ticket, args: { permission: ticket, choice: null } });
        });
        dialog.append(frame);
        document.body.append(dialog);
        dialog.showModal();
    });
    window.addEventListener('pagehide', () => close?.(), { once: true });
}
