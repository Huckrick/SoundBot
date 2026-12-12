/* Desktop-only grants and explicit review actions for local MCP clients. */
(() => {
    const w = window.SoundBotWorkspace;
    const { $, api, desktop, state, el, button, attempt, say } = w;
    const { t } = window.SoundBotI18n;
    const base = '/api/v1/automation/admin';
    const directories = new Set();
    let settingsData, reviews = [], timer, polling = false;

    function renderDirectories() {
        $('automationDirectories').replaceChildren(...[...directories].map(path => {
            const row = el('div', null, 'automation-entry');
            const name = el('span', path); name.title = path;
            row.append(name, button(t('移除'), () => { directories.delete(path); renderDirectories(); }));
            return row;
        }));
    }

    async function settings() {
        settingsData = await api.get(`${base}/settings`);
        $('automationEnabled').checked = settingsData.enabled;
        const checked = new Set([...$('automationLibraries').querySelectorAll('input:checked')].map(node => node.value));
        $('automationLibraries').replaceChildren(...state.libraries.map(library => {
            const row = el('label', null, 'automation-library');
            const input = el('input'); input.type = 'checkbox'; input.value = library.id; input.checked = checked.has(library.id);
            row.append(input, el('span', w.libraryName(library))); return row;
        }));
        const clients = settingsData.clients.map(client => {
            const row = el('div', null, 'automation-client');
            row.append(el('strong', client.name), el('p', client.library_ids.map(id => w.libraryName(state.libraries.find(item => item.id === id))).filter(Boolean).join(' · '), 'sub'));
            for (const directory of client.directories) row.append(el('p', directory.path, 'sub automation-path'));
            const actions = el('div', null, 'set-row');
            actions.append(button(t('复制 Codex 配置'), async () => {
                const text = await desktop.automation.configuration(client.id, true);
                const config = el('pre', text, 'automation-config');
                row.querySelector('pre')?.remove(); row.append(config); say(t('已复制'));
            }), button(t('撤销授权'), async () => {
                await api.delete(`${base}/clients/${client.id}`); await settings();
            }));
            row.append(actions); return row;
        });
        $('automationClients').replaceChildren(...(clients.length ? clients : [el('p', t('暂无授权客户端'), 'sub')]));
        schedule();
        await poll();
    }

    function renderReviews() {
        $('automationNotice').hidden = !reviews.length;
        $('automationReviews').replaceChildren(...(reviews.length ? [...reviews].reverse().map(item => {
            const row = el('div', null, 'automation-entry');
            row.append(el('span', `${item.client_name} · ${t(item.result_id ? '自动化渲染' : '检索结果')}`), button(t('查看'), async () => {
                const details = await api.get(`${base}/presentations/${item.id}`);
                w.modal('ovSettings', false);
                await w.showAutomationPresentation(details);
            }));
            return row;
        }) : [el('p', t('暂无待查看结果'), 'sub')]));
    }

    async function poll() {
        if (!settingsData?.enabled || polling || document.hidden) return;
        polling = true;
        try { reviews = (await api.get(`${base}/presentations`)).items; renderReviews(); }
        finally { polling = false; }
    }

    function schedule() {
        clearInterval(timer);
        if (settingsData.enabled && settingsData.clients.length) timer = setInterval(() => attempt(poll), 4000);
    }

    document.addEventListener('DOMContentLoaded', () => {
        $('automationEnabled').onchange = () => attempt(async () => {
            await api.put(`${base}/settings`, { enabled: $('automationEnabled').checked }); await settings();
        });
        $('automationAddDirectory').onclick = () => attempt(async () => {
            const path = await desktop.automation.chooseDirectory();
            if (path) directories.add(path); renderDirectories();
        });
        $('automationCreate').onclick = () => attempt(async () => {
            const library_ids = [...$('automationLibraries').querySelectorAll('input:checked')].map(node => node.value);
            if (!library_ids.length || !directories.size || !$('automationClientName').value.trim()) return say(t('请选择音效库和导出目录，并填写客户端名称'));
            $('automationCreate').disabled = true;
            try {
                await api.post(`${base}/clients`, { name: $('automationClientName').value.trim(), library_ids, directories: [...directories] });
                await settings();
            } finally { $('automationCreate').disabled = false; }
        });
        $('automationNotice').onclick = () => {
            w.modal('ovSettings');
            document.querySelector('[data-settings="automation"]').click();
        };
    });
    window.addEventListener('soundbot-ready', () => attempt(settings));
    window.addEventListener('soundbot-language', () => {
        renderDirectories();
        if (settingsData && !$('settings-automation').classList.contains('hidden')) attempt(settings);
    });
    window.addEventListener('beforeunload', () => clearInterval(timer));
    window.SoundBotAutomation = { settings };
})();
