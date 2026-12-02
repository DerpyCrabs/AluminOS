import { sessionRequest } from './session';

export async function viewFile(ticket: string, title: string, mime: string, size: number) {
    document.title = title;
    const main = document.querySelector('main')!;
    const heading = document.createElement('h2');
    heading.textContent = title;
    const close = document.createElement('button');
    close.textContent = 'Close';
    close.onclick = () => void sessionRequest('action', { permission: ticket, choice: null });
    const output = document.createElement('section');
    main.replaceChildren(heading, output, close);
    close.focus();

    try {
        await renderFile(output, title, mime, size);
    } catch (error) {
        output.setAttribute('role', 'alert');
        output.textContent = String(error);
    }
}

async function renderFile(output: HTMLElement, title: string, mime: string, size: number) {
    const read = async () => {
        const chunk = await sessionRequest<string>('action', { read: true });
        return Uint8Array.from(atob(chunk), char => char.charCodeAt(0));
    };
    if (mime.startsWith('text/') || mime === 'application/json' || mime.endsWith('+xml') || mime === 'application/xml') {
        const text = document.createElement('pre');
        const next = document.createElement('button');
        const decoder = new TextDecoder();
        let consumed = 0;
        next.textContent = 'Next page';
        const showPage = async () => {
            next.disabled = true;
            const bytes = await read();
            consumed += bytes.byteLength;
            text.textContent = decoder.decode(bytes, { stream: consumed < size && bytes.byteLength > 0 });
            next.disabled = consumed >= size || bytes.byteLength === 0;
            output.scrollTop = 0;
        };
        next.onclick = () => void showPage().catch(error => { text.textContent = String(error); });
        output.append(text, next);
        await showPage();
        return;
    }
    if (!/^(image|audio|video)\//.test(mime)) {
        const preview = document.createElement('pre');
        const bytes = (await read()).subarray(0, 512);
        preview.textContent = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join(' ');
        output.append(document.createTextNode(`${mime} · ${size} bytes`), preview);
        return;
    }
    const chunks: ArrayBuffer[] = [];
    for (;;) {
        const bytes = await read();
        if (!bytes.byteLength) break;
        chunks.push(bytes.buffer);
    }
    const blob = new Blob(chunks, { type: mime });
    chunks.length = 0;
    const url = URL.createObjectURL(blob);
    window.addEventListener('pagehide', () => URL.revokeObjectURL(url), { once: true });
    if (mime.startsWith('image/')) {
        const image = new Image();
        image.alt = title;
        image.src = url;
        output.append(image);
    } else {
        const player = document.createElement(mime.startsWith('audio/') ? 'audio' : 'video');
        player.controls = true;
        player.src = url;
        output.append(player);
    }
}
