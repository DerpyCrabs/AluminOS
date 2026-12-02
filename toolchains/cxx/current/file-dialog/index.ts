import { fileChooser } from './file-chooser';
import { sessionRequest } from './session';
import { viewFile } from './view-file';
import './chooser.css';

async function openChooser() {
    type Spec = Parameters<typeof fileChooser>[0];
    const { ticket, spec } = await sessionRequest<{ ticket: string; spec: Spec | { mode: "view"; title: string; mime: string; size: number } }>('dialog', {});
    if (spec.mode === "view") return viewFile(ticket, spec.title, spec.mime, spec.size);
    fileChooser(spec, new URLSearchParams({ viewId: ticket }));
}

void openChooser().catch(error => {
    const main = document.querySelector('main')!;
    main.setAttribute('role', 'alert');
    main.textContent = String(error);
});
