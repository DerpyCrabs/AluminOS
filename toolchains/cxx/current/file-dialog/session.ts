const pending = new Map<number, { resolve(value: unknown): void; reject(error: Error): void }>();
const channel = new Promise<MessagePort>(resolve => {
    function connect(event: MessageEvent) {
        if (event.source !== parent || event.data !== 'derpbird.file-dialog' || event.ports.length !== 1) return;
        window.removeEventListener('message', connect);
        const port = event.ports[0];
        port.onmessage = ({ data }) => {
            const request = pending.get(data.reply);
            if (!request) return;
            pending.delete(data.reply);
            if ('error' in data) request.reject(Error(data.error));
            else request.resolve(data.value);
        };
        resolve(port);
    }
    window.addEventListener('message', connect);
});

let sequence = 0;
export async function sessionRequest<T = unknown>(method: string, args: unknown): Promise<T> {
    const port = await channel;
    if (pending.size >= 128) throw Error('Too many outstanding desktop requests');
    const id = ++sequence;
    return new Promise<T>((resolve, reject) => {
        pending.set(id, { resolve: value => resolve(value as T), reject });
        port.postMessage({ id, method, args });
    });
}
