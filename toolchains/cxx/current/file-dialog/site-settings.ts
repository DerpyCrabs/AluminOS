import type { WebUIPort } from '../src/browser/webui-port';

export function observeSiteSettings(port: WebUIPort) {
    let current: HTMLDialogElement | undefined;
    document.addEventListener('WebUIMessage', event => {
        const { name, data } = (event as CustomEvent).detail;
        if (name !== 'derpbird.site-settings') return;
        current?.close();
        const dialog = document.createElement('dialog');
        const title = document.createElement('h2');
        title.textContent = data.origin;
        dialog.setAttribute('aria-label', 'Site settings');
        dialog.append(title);
        const status = document.createElement('output');
        if (!data.permissions.length) status.textContent = 'This site has no requested or saved permissions.';
        const autoplayLabel = document.createElement('label');
        autoplayLabel.textContent = 'Autoplay';
        const autoplay = document.createElement('select');
        const policies: Record<string, string> = {
            'allow-audio-and-video': 'Allow audio and video',
            'block-audio': 'Block audio',
            'block-audio-and-video': 'Block audio and video',
        };
        autoplay.add(new Option(`Default (${policies[data.defaultAutoplay]})`, 'default'));
        for (const [value, text] of Object.entries(policies)) autoplay.add(new Option(text, value));
        autoplay.value = data.autoplay;
        autoplay.onchange = async () => {
            autoplay.disabled = true;
            try {
                await port.devtoolsRequest({type:'site.autoplay', tab:data.tab, origin:data.origin, choice:autoplay.value});
                data.autoplay = autoplay.value;
            } catch (error) {
                autoplay.value = data.autoplay;
                status.textContent = String(error);
            } finally { autoplay.disabled = false; }
        };
        autoplayLabel.append(autoplay);
        const darkLabel = document.createElement('label');
        const dark = document.createElement('input');
        dark.type = 'checkbox';
        dark.checked = data.forceDark;
        dark.disabled = !data.canSetDark;
        dark.onchange = async () => {
            dark.disabled = true;
            try {
                await port.devtoolsRequest({type:'site.force-dark', tab:data.tab, origin:data.origin, enabled:dark.checked});
                data.forceDark = dark.checked;
            } catch (error) {
                dark.checked = data.forceDark;
                status.textContent = String(error);
            } finally { dark.disabled = false; }
        };
        darkLabel.append(dark, 'Force dark mode');
        dialog.append(autoplayLabel, darkLabel);
        const blocking = document.createElement('label');
        const toggle = document.createElement('input');
        toggle.type = 'checkbox';
        toggle.checked = data.blockingEnabled;
        toggle.disabled = !data.canToggleBlocking;
        toggle.onchange = async () => {
            toggle.disabled = true;
            try {
                await port.devtoolsRequest({type:'site.blocking', tab:data.tab, origin:data.origin, enabled:toggle.checked});
                dialog.close();
            } catch (error) {
                toggle.checked = data.blockingEnabled;
                toggle.disabled = false;
                status.textContent = String(error);
            }
        };
        blocking.append(toggle, 'Content blocking');
        dialog.append(blocking);
        if (data.blockingEnabled) {
            const details = document.createElement('details');
            const summary = document.createElement('summary');
            summary.textContent = `Blocked resources (${data.blockedResources.length})`;
            details.append(summary);
            for (const resource of data.blockedResources) {
                const entry = document.createElement('div');
                entry.textContent = `${resource.host} · ${resource.kind}`;
                details.append(entry);
            }
            dialog.append(details);
        }
        for (const row of data.permissions) {
            const label = document.createElement('label');
            label.textContent = row.name;
            const select = document.createElement('select');
            for (const [value, text] of [['ask','Ask'], ['once','Allow once'], ['allow','Allow'], ['block','Block']]) {
                if (value !== 'once' || row.allowOnce) select.add(new Option(text, value));
            }
            select.value = row.choice;
            select.onchange = async () => {
                select.disabled = true;
                try {
                    await port.devtoolsRequest({type:'site.permission', tab:data.tab, origin:data.origin, name:row.name, choice:select.value});
                    row.choice = select.value;
                    if (row.choice !== 'once') select.querySelector('option[value="once"]')?.remove();
                    status.textContent = '';
                } catch (error) {
                    select.value = row.choice;
                    status.textContent = String(error);
                } finally {
                    select.disabled = false;
                }
            };
            label.append(select);
            dialog.append(label);
        }
        for (const [label, section] of [['All site settings', 'permissions'], ['Filter lists', 'blocking']]) {
            const button = document.createElement('button');
            button.textContent = label;
            button.onclick = async () => {
                try {
                    await port.request({type:'tab.create', url:`about:settings#${section}`, private:data.private});
                    dialog.close();
                } catch (error) {
                    status.textContent = String(error);
                }
            };
            dialog.append(button);
        }
        const reset = document.createElement('button');
        reset.textContent = 'Reset permissions';
        reset.onclick = async () => {
            try {
                await port.devtoolsRequest({type:'site.reset', tab:data.tab, origin:data.origin});
                await port.request({type:'tab.site-settings', tabId:data.tab});
            } catch (error) {
                status.textContent = String(error);
            }
        };
        dialog.append(reset);
        const close = document.createElement('button');
        close.textContent = 'Done';
        close.onclick = () => dialog.close();
        dialog.append(status, close);
        dialog.onclose = () => {
            if (current === dialog) current = undefined;
            dialog.remove();
        };
        document.body.append(dialog);
        current = dialog;
        dialog.showModal();
    });
}
