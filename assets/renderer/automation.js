/* Unified MCP & API Hub: live client presence, instant auto-stage, folder scope, and universal client setup. */
(() => {
    const w = window.SoundBotWorkspace;
    const { $, api, desktop, state, el, button, attempt, say } = w;
    const { t } = window.SoundBotI18n;
    const base = '/api/v1/automation/admin';
    const directories = new Set();

    let selectedClientId = null;
    let configKey = null;
    let clientKey = null;
    let refreshId = 0;
    let folderRequest = 0;
    let activityKey = null;
    let reviewKey = null;
    let accessPending = false;
    let liveData = null;
    let reviews = [];
    let pollTimer = null;
    let workspaceSyncTimer = null;
    let polling = false;
    let initializedLive = false;
    let lastPresentationSeq = 0;
    let lastCatalogRevision = 0;
    let selectedFormat = localStorage.getItem('soundbot-mcp-format') || 'json';
    let autoStage = localStorage.getItem('soundbot-mcp-autostage') !== 'false';
    let folderScopeMode = '__follow__';
    let customExportDir = localStorage.getItem('soundbot-mcp-export-dir') || null;
    let cachedFoldersLibrary = null;
    let cachedFolders = [];

    const formats = () => [...document.querySelectorAll('#mcpFormatTabs button')];

    function activeClient() {
        return liveData?.clients?.find(c => c.id === selectedClientId);
    }

    function selectFormat(value) {
        selectedFormat = value;
        localStorage.setItem('soundbot-mcp-format', value);
        renderHub();
    }

    function cleanAgentLabel(client) {
        const raw = String(client?.agent || client?.name || '').trim();
        const stripped = raw.replace(/\s+v?\d+(?:\.\d+)+(?:[-+][\w.-]+)?$/i, '').trim();
        return stripped || 'MCP';
    }

    function scopedFolder() {
        if (folderScopeMode === '__all__') return null;
        if (folderScopeMode === '__follow__') return state.filter.folder || null;
        return folderScopeMode;
    }

    function folderLeaf(path) {
        return String(path || '').split(/[/\\]/).filter(Boolean).at(-1) || String(path || '');
    }

    function syncWorkspaceToBackend() {
        clearTimeout(workspaceSyncTimer);
        workspaceSyncTimer = setTimeout(() => {
            if (!state.library) return;
            const selectedIds = state.selectedIds.size
                ? [...state.selectedIds]
                : (state.selected?.id && !state.selected.automation_result ? [state.selected.id] : []);
            api.put(`${base}/workspace`, {
                library_id: state.library.id,
                folder: scopedFolder(),
                search: state.search || '',
                tag: state.filter.tag || null,
                group: state.filter.group || null,
                selected_ids: selectedIds,
                export_directory: customExportDir,
                auto_stage: autoStage
            }).catch(() => {});
        }, 150);
    }

    async function refreshFolderScopeOptions(force = false) {
        const select = $('mcpFolderScope');
        if (!select) return;
        const libraryId = state.library?.id;
        if (cachedFoldersLibrary !== libraryId) {
            cachedFolders = [];
            if (folderScopeMode !== '__all__') folderScopeMode = '__follow__';
        }
        if (libraryId && (force || cachedFoldersLibrary !== libraryId)) {
            try {
                const request = ++folderRequest;
                const folders = await api.get(`/api/v1/projects/${encodeURIComponent(libraryId)}/folders`);
                if (request !== folderRequest || state.library?.id !== libraryId) return;
                cachedFoldersLibrary = libraryId;
                cachedFolders = Array.isArray(folders) ? folders : [];
            } catch {
                cachedFolders = [];
            }
        }
        const activeFolder = state.filter.folder;
        const followLabel = activeFolder
            ? `${t('跟随当前目录')} · ${folderLeaf(activeFolder)}`
            : t('跟随当前目录');
        const options = [
            Object.assign(el('option', followLabel), { value: '__follow__' }),
            Object.assign(el('option', t('全部目录')), { value: '__all__' })
        ];
        const seen = new Set();
        const addFolderOption = path => {
            if (!path || seen.has(path)) return;
            seen.add(path);
            const opt = el('option', folderLeaf(path));
            opt.value = path;
            opt.title = path;
            options.push(opt);
        };
        if (activeFolder) addFolderOption(activeFolder);
        for (const entry of cachedFolders) addFolderOption(entry.path);
        if (folderScopeMode !== '__follow__' && folderScopeMode !== '__all__' && !seen.has(folderScopeMode)) {
            folderScopeMode = '__follow__';
        }
        select.replaceChildren(...options);
        select.value = folderScopeMode;
    }

    async function renderConfigPreview() {
        const box = $('mcpConfigBox');
        const preview = $('mcpConfigPreview');
        if (!box || box.classList.contains('hidden') || !preview) return;
        const client = activeClient();
        const key = client && client.id + '/' + selectedFormat;
        if (!key) {
            configKey = null;
            preview.textContent = t('请先在客户端管理中授权。');
            return;
        }
        if (key === configKey) return;
        configKey = key;
        preview.textContent = '';
        try {
            const value = await desktop.automation.configuration(client.id, false, selectedFormat);
            if (configKey === key) preview.textContent = value;
        } catch (error) {
            if (configKey === key) {
                configKey = null;
                preview.textContent = error?.message || t('无法生成 MCP 配置');
            }
        }
    }

    function renderHub() {
        const enabled = Boolean(liveData?.enabled);
        const clients = liveData?.clients || [];
        const onlineClients = clients.filter(c => c.online);
        const primaryOnline = enabled && onlineClients[0];
        const choices = $('mcpConfigClient');
        if (!activeClient()) selectedClientId = clients[0]?.id || null;
        const key = JSON.stringify(clients.map(c => [c.id, c.name]));
        if (choices.dataset.clients !== key) {
            choices.dataset.clients = key;
            choices.replaceChildren(...clients.map(c => Object.assign(el('option', c.name), { value: c.id })));
        }
        choices.value = selectedClientId || '';
        choices.hidden = !clients.length;
        $('mcpCopyConfig').disabled = !activeClient();
        $('automationEnabled').classList.toggle('on', enabled);
        $('automationEnabled').setAttribute('aria-checked', String(enabled));
        $('automationDot').classList.toggle('online', Boolean(primaryOnline));
        $('automationStatus').textContent = !enabled ? t('MCP 未开启') : primaryOnline ? t('MCP 已连接') : t('MCP 就绪');
        $('automationDefaultPath').textContent = liveData?.default_export_directory || customExportDir || '—';
        $('automationResetDir').hidden = !customExportDir;
        renderClients(clients, enabled);
        const stateKind = !enabled ? 'off' : primaryOnline ? 'online' : 'ready';

        // Topbar MCP connection status pill
        const topPill = $('mcpStatusPill');
        const topLabel = $('mcpTopLabel');
        if (topPill && topLabel) {
            topPill.classList.toggle('ready', stateKind === 'ready');
            topPill.classList.toggle('online', stateKind === 'online');
            if (stateKind === 'online') {
                const label = cleanAgentLabel(primaryOnline);
                topLabel.textContent = label === 'MCP' ? 'MCP' : `MCP · ${label}`;
            } else if (stateKind === 'ready') {
                topLabel.textContent = t('MCP 就绪');
            } else {
                topLabel.textContent = 'MCP';
            }
        }

        // Right-panel MCP Hub header & controls
        const hubDot = $('mcpHubDot');
        const hubStatus = $('mcpHubStatus');
        const hubSub = $('mcpHubSub');
        const toggle = $('mcpQuickToggle');
        if (hubDot && hubStatus && toggle) {
            hubDot.classList.toggle('ready', stateKind === 'ready');
            hubDot.classList.toggle('online', stateKind === 'online');
            toggle.classList.toggle('on', enabled);
            toggle.setAttribute('aria-checked', String(enabled));
            if (stateKind === 'online') {
                const agentName = cleanAgentLabel(primaryOnline);
                hubStatus.textContent = `${t('MCP 已连接')} · ${agentName}`;
                if (hubSub) {
                    const extra = onlineClients.length > 1 ? ` (+${onlineClients.length - 1})` : '';
                    hubSub.textContent = `${t('支持检索、片段试听、混音回听与导出。')}${extra}`;
                }
            } else if (stateKind === 'ready') {
                hubStatus.textContent = t('MCP 已就绪');
                if (hubSub) {
                    hubSub.textContent = clients.length
                        ? t('等待外部 AI 客户端接入（点击「连接配置」一键复制）')
                        : t('请先在客户端管理中授权。');
                }
            } else {
                hubStatus.textContent = t('MCP 未开启');
                if (hubSub) {
                    hubSub.textContent = clients.length ? t('已暂停访问，保留现有授权。') : t('首次快捷启用将共享全部音效库。可在设置中单独授权。');
                }
            }
        }

        const autoBtn = $('mcpAutoStage');
        if (autoBtn) {
            autoBtn.classList.toggle('on', autoStage);
            autoBtn.setAttribute('aria-pressed', String(autoStage));
        }

        const exportBtn = $('mcpExportDirBtn');
        if (exportBtn) {
            const activeDir = liveData?.default_export_directory || customExportDir;
            exportBtn.textContent = activeDir ? `${t('导出')} · ${folderLeaf(activeDir)}` : t('导出目录');
            exportBtn.title = activeDir
                ? `${t('AI 默认导出目录')}：${activeDir}`
                : t('设置 AI 默认导出目录');
        }

        for (const tab of document.querySelectorAll('#mcpFormatTabs button')) {
            tab.classList.toggle('on', tab.dataset.fmt === selectedFormat);
            tab.setAttribute('aria-selected', String(tab.dataset.fmt === selectedFormat));
            tab.setAttribute('role', 'tab');
        }
        for (const select of document.querySelectorAll('.automation-client-actions select')) select.value = selectedFormat;
        void renderConfigPreview();

        // Live MCP Activity Strip
        const activityBox = $('mcpActivityBox');
        const activities = liveData?.activities || [];
        const nextActivity = JSON.stringify(activities.slice(-5));
        if (activityBox && activityKey !== nextActivity) {
            activityKey = nextActivity;
            if (!activities.length) {
                activityBox.classList.add('hidden');
                activityBox.replaceChildren();
            } else {
                activityBox.classList.remove('hidden');
                const recent = [...activities].reverse().slice(0, 5).map(item => {
                    const row = el('div', null, 'mcp-act-row');
                    const text = el('span', `${item.client_name ? `${item.client_name} · ` : ''}${item.summary || item.tool}`, 'mcp-act-text');
                    text.title = text.textContent;
                    row.append(text);
                    if (item.presentation_id) {
                        row.append(button(t('展示'), async () => {
                            const details = await api.get(`${base}/presentations/${item.presentation_id}`);
                            await w.showAutomationPresentation(details);
                        }));
                    } else if (item.export_path) {
                        row.append(button(t('定位'), () => desktop.revealFile(item.export_path)));
                    }
                    return row;
                });
                activityBox.replaceChildren(...recent);
            }
        }
    }

    function renderDirectories() {
        $('automationDirectories').replaceChildren(...[...directories].map(path => {
            const row = el('div', null, 'automation-entry');
            const name = el('span', path); name.title = path;
            row.append(name, button(t('移除'), () => { directories.delete(path); renderDirectories(); }));
            return row;
        }));
    }

    function describeClientLibraries(client) {
        const ids = client.library_ids || [];
        if (ids.includes('*')) return t('全部音效库（含新建库）');
        return ids.map(id => w.libraryName(state.libraries.find(item => item.id === id))).filter(Boolean).join(' · ');
    }

    function setForm(open) {
        $('automationForm').classList.toggle('hidden', !open);
        $('automationAddClient').setAttribute('aria-expanded', String(open));
        $('automationAddClient').textContent = open ? t('取消') : t('新增客户端');
        if (open) {
            renderLibraries(true);
            const names = new Set(liveData?.clients?.map(client => client.name));
            let name = 'SoundBot MCP';
            for (let n = 2; names.has(name); n++) name = 'SoundBot MCP ' + n;
            $('automationClientName').value = name;
            $('automationClientName').select();
            $('automationForm').scrollIntoView({ block: 'nearest' });
        } else {
            directories.clear();
            renderDirectories();
        }
    }

    function renderLibraries(reset = false) {
        const list = $('automationLibraries');
        const checked = new Set(!reset && list.childElementCount
            ? [...list.querySelectorAll('input:checked')].map(node => node.value)
            : [state.library?.id]);
        const entries = [['*', t('全部音效库（含新建库）')], ...state.libraries.map(lib => [lib.id, w.libraryName(lib)])];
        list.replaceChildren(...entries.map(([id, name]) => {
            const row = el('label', null, 'automation-library');
            const input = Object.assign(el('input'), { type: 'checkbox', value: id, checked: checked.has(id) });
            input.onchange = () => {
                if (input.checked) {
                    for (const other of list.querySelectorAll('input')) {
                        if ((other.value === '*') !== (id === '*')) other.checked = false;
                    }
                }
            };
            row.append(input, el('span', name));
            return row;
        }));
    }

    function renderClients(clients, enabled) {
        const key = JSON.stringify([enabled, clients.map(c => [c.id,c.name,c.agent,c.online,c.library_ids,c.directories,describeClientLibraries(c)])]);
        if (key === clientKey) return;
        clientKey = key;
        const rows = clients.map(client => {
            const row = el('div', null, 'automation-client');
            const head = el('div', null, 'automation-entry');
            const online = enabled && client.online;
            const status = el('span', null, 'automation-state');
            status.append(el('i', null, online ? 'mcp-dot online' : 'mcp-dot'),
                el('span', !enabled ? t('MCP 未开启') : online ? [client.agent, t('在线')].filter(Boolean).join(' · ') : t('等待连接')));
            head.append(el('strong', client.name), status);
            row.append(head, el('p', describeClientLibraries(client) || t('暂无可用音效库'), 'sub'));
            for (const dir of client.directories || []) row.append(el('p', dir.path, 'sub'));
            const actions = el('div', null, 'automation-client-actions');
            const format = el('select');
            format.setAttribute('aria-label', t('MCP 客户端配置格式'));
            for (const tab of formats()) format.append(Object.assign(el('option', tab.textContent), { value: tab.dataset.fmt }));
            format.value = selectedFormat;
            format.onchange = () => selectFormat(format.value);
            actions.append(format, button(t('复制配置'), async () => {
                await desktop.automation.configuration(client.id, true, format.value);
                selectedClientId = client.id;
                renderHub();
                say(t('已复制'));
            }), button(t('撤销授权'), async () => {
                if (!await w.confirm(t('撤销「{name}」的访问权限并取消其进行中的任务？', { name: client.name }))) return;
                await api.delete(base + '/clients/' + client.id);
                await settings();
            }));
            row.append(actions);
            return row;
        });
        if (!rows.length && $('automationForm').classList.contains('hidden')) rows.push(el('p', t('暂无授权客户端'), 'sub'));
        $('automationClients').replaceChildren(...rows);
    }

    async function settings() {
        const request = ++refreshId;
        const data = await api.get(base + '/live');
        if (request !== refreshId) return;
        liveData = data;
        reviews = data.presentations || [];
        if (!initializedLive) {
            initializedLive = true;
            lastPresentationSeq = reviews.reduce((seq, item) => Math.max(seq, Number(item.seq) || 0), 0);
            lastCatalogRevision = Number(data.catalog_revision) || 0;
        }
        renderLibraries();
        renderDirectories();
        renderHub();
        renderReviews();
        schedule();
    }

    function renderReviews() {
        $('automationNotice').hidden = autoStage || !reviews.length;
        const key = JSON.stringify(reviews);
        if (key === reviewKey) return;
        reviewKey = key;
        $('automationReviews').replaceChildren(...(reviews.length ? [...reviews].reverse().map(item => {
            const row = el('div', null, 'automation-entry');
            const label = item.note || `${item.client_name} · ${t(item.result_id ? '自动化渲染' : '检索结果')}`;
            row.append(el('span', label), button(t('查看'), async () => {
                const details = await api.get(`${base}/presentations/${item.id}`);
                w.modal('ovSettings', false);
                await w.showAutomationPresentation(details);
            }));
            return row;
        }) : [el('p', t('暂无待查看结果'), 'sub')]));
    }

    async function poll() {
        if (polling || document.hidden || accessPending) return;
        const request = refreshId;
        polling = true;
        try {
            const data = await api.get(`${base}/live`);
            if (request !== refreshId) return;
            liveData = data;
            reviews = data.presentations || [];

            const maxPresSeq = reviews.reduce((max, item) => Math.max(max, Number(item.seq) || 0), 0);
            const catRev = Number(data.catalog_revision) || 0;
            if (!initializedLive) {
                initializedLive = true;
                lastPresentationSeq = maxPresSeq;
                lastCatalogRevision = catRev;
            } else {
                // Instant catalog refresh whenever AI organizes tags/groups/favorites/metadata/libraries.
                if (catRev > lastCatalogRevision) {
                    lastCatalogRevision = catRev;
                    await Promise.all([
                        w.loadLibraries(state.library?.id),
                        w.renderTree(),
                        !state.aiStage && w.loadItems(true),
                        refreshFolderScopeOptions(true)
                    ]);
                    renderLibraries();
                }
                // Instant live auto-stage whenever AI calls show_in_soundbot (no manual click needed!).
                const latestNew = reviews.filter(item => (Number(item.seq) || 0) > lastPresentationSeq).at(-1);
                if (latestNew) {
                    lastPresentationSeq = Math.max(lastPresentationSeq, Number(latestNew.seq) || 0);
                    if (autoStage) {
                        const details = await api.get(`${base}/presentations/${latestNew.id}`);
                        await w.showAutomationPresentation(details);
                        say(details.note || t('AI 已更新主界面视图'));
                    }
                }
            }
            renderReviews();
            renderHub();
            schedule();
        } catch {
            if (request === refreshId && liveData) {
                for (const client of liveData.clients || []) client.online = false;
                renderHub();
            }
        } finally {
            polling = false;
        }
    }

    function schedule() {
        clearInterval(pollTimer);
        const interval = liveData?.enabled ? 1200 : 5000;
        pollTimer = setInterval(() => void poll(), interval);
    }

    document.addEventListener('DOMContentLoaded', () => {
        $('mcpStatusPill')?.addEventListener('click', () => attempt(async () => {
            if (state.workspace !== 'library') await w.switchWorkspace('library');
            $('tabAi').click();
            await poll();
        }));

        async function toggleAccess(quick) {
            if (accessPending) return;
            accessPending = true;
            $('automationEnabled').disabled = $('mcpQuickToggle').disabled = true;
            try {
                const next = !liveData?.enabled;
                if (next && !liveData?.clients?.length && quick) {
                    if (!await w.confirm(t('允许此客户端访问全部现有和新建音效库？试听片段可能发送给云端模型。'))) return;
                    const created = await api.post(base + '/quick-enable', { enabled: true });
                    selectedClientId = created.active_client_id;
                } else {
                    await api.put(base + '/settings', { enabled: next });
                }
                await settings();
                if (next && quick) {
                    $('mcpConfigBox').classList.remove('hidden');
                    $('mcpConfigToggle').setAttribute('aria-expanded', 'true');
                    await renderConfigPreview();
                } else if (next && !liveData.clients.length) setForm(true);
            } finally {
                accessPending = false;
                $('automationEnabled').disabled = $('mcpQuickToggle').disabled = false;
            }
        }
        $('mcpQuickToggle').onclick = () => attempt(() => toggleAccess(true));
        $('automationEnabled').onclick = () => attempt(() => toggleAccess(false));
        $('mcpConfigClient').onchange = e => {
            selectedClientId = e.target.value;
            renderHub();
        };

        $('mcpAutoStage')?.addEventListener('click', () => {
            autoStage = !autoStage;
            localStorage.setItem('soundbot-mcp-autostage', String(autoStage));
            renderHub();
            renderReviews();
            syncWorkspaceToBackend();
        });

        $('mcpConfigToggle')?.addEventListener('click', () => attempt(async () => {
            const box = $('mcpConfigBox');
            if (!box) return;
            const opening = box.classList.contains('hidden');
            box.classList.toggle('hidden', !opening);
            $('mcpConfigToggle').setAttribute('aria-expanded', String(opening));
            if (opening) await renderConfigPreview();
        }));

        for (const tab of document.querySelectorAll('#mcpFormatTabs button')) {
            tab.addEventListener('click', () => {
                selectFormat(tab.dataset.fmt);
            });
        }

        $('mcpCopyConfig')?.addEventListener('click', () => attempt(async () => {
            const client = activeClient();
            if (!client) return;
            await desktop.automation.configuration(client.id, true, selectedFormat);
            await renderConfigPreview();
            say(t('已复制'));
        }));

        $('mcpManageClients')?.addEventListener('click', () => {
            w.modal('ovSettings');
            document.querySelector('[data-settings="automation"]').click();
        });

        $('btnAiApiSettings')?.addEventListener('click', () => {
            w.modal('ovSettings');
            document.querySelector('[data-settings="ai"]').click();
        });

        async function setDirectory(reset) {
            const chosen = reset ? null : await desktop.automation.chooseDirectory();
            if (!reset && !chosen) return;
            await api.put(base + '/workspace', { export_directory: chosen });
            customExportDir = chosen;
            if (chosen) localStorage.setItem('soundbot-mcp-export-dir', chosen);
            else localStorage.removeItem('soundbot-mcp-export-dir');
            await settings();
            say(t('已更新 AI 默认导出目录'));
        }
        $('mcpExportDirBtn').onclick = $('automationChooseDir').onclick = () => attempt(() => setDirectory(false));
        $('automationResetDir').onclick = () => attempt(() => setDirectory(true));

        $('mcpFolderScope')?.addEventListener('change', event => {
            folderScopeMode = event.target.value;
            syncWorkspaceToBackend();
            if (folderScopeMode !== '__follow__' && folderScopeMode !== '__all__') {
                attempt(() => w.setFilter({ ...state.filter, folder: folderScopeMode }));
            } else if (folderScopeMode === '__all__' && state.filter.folder) {
                const next = { ...state.filter };
                delete next.folder;
                attempt(() => w.setFilter(next));
            }
        });

        $('automationAddClient').onclick = () => {
            setForm($('automationForm').classList.contains('hidden'));
            clientKey = null;
            renderHub();
        };
        $('automationAddDirectory').onclick = () => attempt(async () => {
            const path = await desktop.automation.chooseDirectory();
            if (path) directories.add(path);
            renderDirectories();
        });
        $('automationCreate').onclick = () => attempt(async () => {
            const library_ids = [...$('automationLibraries').querySelectorAll('input:checked')].map(node => node.value);
            if (!library_ids.length || !$('automationClientName').value.trim()) {
                return say(t('请选择音效库并填写客户端名称'));
            }
            $('automationCreate').disabled = true;
            try {
                const client = await api.post(`${base}/clients`, {
                    name: $('automationClientName').value.trim(),
                    library_ids,
                    directories: [...directories]
                });
                selectedClientId = client.id;
                setForm(false);
                await settings();
            } finally {
                $('automationCreate').disabled = false;
            }
        });
        $('automationNotice').onclick = () => {
            w.modal('ovSettings');
            document.querySelector('[data-settings="automation"]').click();
            $('automationHistory').open = true;
            $('automationHistory').scrollIntoView({ block: 'nearest' });
        };
    });

    window.addEventListener('soundbot-ready', () => attempt(async () => {
        schedule();
        await api.put(base + '/workspace', { export_directory: customExportDir, auto_stage: autoStage });
        await Promise.all([refreshFolderScopeOptions(true), settings()]);
        syncWorkspaceToBackend();
    }));
    window.addEventListener('soundbot-workspace-change', () => {
        void refreshFolderScopeOptions(false);
        syncWorkspaceToBackend();
    });
    window.addEventListener('soundbot-language', () => {
        renderDirectories();
        void refreshFolderScopeOptions(false);
        clientKey = reviewKey = activityKey = null;
        renderLibraries();
        renderReviews();
        renderHub();
        $('automationAddClient').textContent = $('automationForm').classList.contains('hidden') ? t('新增客户端') : t('取消');
    });
    document.addEventListener('visibilitychange', () => {
        if (!document.hidden) void poll();
    });
    window.addEventListener('beforeunload', () => clearInterval(pollTimer));
    window.SoundBotAutomation = { settings, poll, scopedFolder };
})();
