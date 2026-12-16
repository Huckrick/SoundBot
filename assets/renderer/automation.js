/* Unified MCP & API Hub: live client presence, instant auto-stage, folder scope, and universal client setup. */
(() => {
    const w = window.SoundBotWorkspace;
    const { $, api, desktop, state, el, button, attempt, say } = w;
    const { t } = window.SoundBotI18n;
    const base = '/api/v1/automation/admin';
    const directories = new Set();

    let settingsData = null;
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

    function activeClient() {
        const clients = liveData?.clients || settingsData?.clients || [];
        return clients.find(c => c.online) || clients[0] || null;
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
        if (libraryId && (force || cachedFoldersLibrary !== libraryId)) {
            try {
                const folders = await api.get(`/api/v1/projects/${encodeURIComponent(libraryId)}/folders`);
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
        if (!client) {
            preview.textContent = t('开启上方开关后将自动生成通用 MCP 客户端配置。');
            return;
        }
        try {
            preview.textContent = await desktop.automation.configuration(client.id, false, selectedFormat);
        } catch (error) {
            preview.textContent = error?.message || t('无法生成 MCP 配置');
        }
    }

    function renderHub() {
        const enabled = Boolean(liveData?.enabled ?? settingsData?.enabled);
        const clients = liveData?.clients || settingsData?.clients || [];
        const onlineClients = clients.filter(c => c.online);
        const primaryOnline = onlineClients[0];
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
                    hubSub.textContent = `${t('已放权：可自主检索、整理分类、主界面展示与安全导出')}${extra}`;
                }
            } else if (stateKind === 'ready') {
                hubStatus.textContent = t('MCP 已就绪');
                if (hubSub) {
                    hubSub.textContent = clients.length
                        ? t('等待外部 AI 客户端接入（点击「连接配置」一键复制）')
                        : t('点击「连接配置」或上方开关创建通用 MCP 接入');
                }
            } else {
                hubStatus.textContent = t('MCP 未开启');
                if (hubSub) {
                    hubSub.textContent = t('一键开启后，支持 Claude、Cursor、Codex、Antigravity 等任意 MCP 客户端直接接管检索、分类与导出。');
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
            const activeDir = customExportDir || liveData?.default_export_directory;
            exportBtn.textContent = activeDir ? `${t('导出')} · ${folderLeaf(activeDir)}` : t('导出目录');
            exportBtn.title = activeDir
                ? `${t('AI 默认导出目录')}：${activeDir}`
                : t('设置 AI 默认导出目录');
        }

        for (const tab of document.querySelectorAll('#mcpFormatTabs button')) {
            tab.classList.toggle('on', tab.dataset.fmt === selectedFormat);
        }
        void renderConfigPreview();

        // Live MCP Activity Strip
        const activityBox = $('mcpActivityBox');
        const activities = liveData?.activities || [];
        if (activityBox) {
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

    async function settings() {
        const data = await api.get(`${base}/live`).catch(() => api.get(`${base}/settings`));
        settingsData = data;
        if (data.activities) liveData = data;
        $('automationEnabled').checked = Boolean(data.enabled);
        const existingChecks = [...$('automationLibraries').querySelectorAll('input:checked')].map(node => node.value);
        const checked = new Set(existingChecks.length ? existingChecks : ['*']);
        const allRow = el('label', null, 'automation-library');
        const allInput = el('input');
        allInput.type = 'checkbox';
        allInput.value = '*';
        allInput.checked = checked.has('*');
        allRow.append(allInput, el('span', t('全部音效库（含新建库）')));
        const libraryRows = state.libraries.map(library => {
            const row = el('label', null, 'automation-library');
            const input = el('input');
            input.type = 'checkbox';
            input.value = library.id;
            input.checked = checked.has(library.id);
            row.append(input, el('span', w.libraryName(library)));
            return row;
        });
        $('automationLibraries').replaceChildren(allRow, ...libraryRows);

        const clients = (data.clients || []).map(client => {
            const row = el('div', null, 'automation-client');
            const head = el('div', null, 'automation-entry');
            const statusText = client.online ? ` · ${t('在线')}` : '';
            head.append(el('strong', client.name), el('span', `${client.agent ? `${client.agent}` : ''}${statusText}`, 'sub'));
            row.append(head, el('p', describeClientLibraries(client), 'sub'));
            for (const directory of client.directories || []) row.append(el('p', directory.path, 'sub automation-path'));
            const showSnippet = async format => {
                const text = await desktop.automation.configuration(client.id, true, format);
                const config = el('pre', text, 'automation-config');
                row.querySelector('pre')?.remove();
                row.append(config);
                say(t('已复制'));
            };
            const actions = el('div', null, 'set-row');
            actions.append(
                button(t('复制通用 JSON'), () => showSnippet('json')),
                button(t('复制 Claude Code'), () => showSnippet('claude_code')),
                button(t('复制 Codex 配置'), () => showSnippet('toml')),
                button(t('撤销授权'), async () => {
                    await api.delete(`${base}/clients/${client.id}`);
                    await settings();
                })
            );
            row.append(actions);
            return row;
        });
        $('automationClients').replaceChildren(...(clients.length ? clients : [el('p', t('暂无授权客户端'), 'sub')]));
        renderHub();
        schedule();
        await poll();
    }

    function renderReviews() {
        $('automationNotice').hidden = autoStage || !reviews.length;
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
        if (polling || document.hidden) return;
        polling = true;
        try {
            const data = await api.get(`${base}/live`);
            liveData = data;
            settingsData = data;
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
            // Keep polling quiet during backend restarts.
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

        $('mcpQuickToggle')?.addEventListener('click', () => attempt(async () => {
            const currentlyOn = Boolean(liveData?.enabled ?? settingsData?.enabled);
            const next = !currentlyOn;
            $('mcpQuickToggle').disabled = true;
            try {
                if (next) {
                    const result = await api.post(`${base}/quick-enable`, { enabled: true });
                    liveData = result;
                    settingsData = result;
                    renderHub();
                    const box = $('mcpConfigBox');
                    if (box && box.classList.contains('hidden')) {
                        box.classList.remove('hidden');
                        $('mcpConfigToggle')?.setAttribute('aria-expanded', 'true');
                    }
                    await renderConfigPreview();
                    say(t('MCP 已启用，复制配置即可接入任意 AI 客户端'));
                } else {
                    await api.put(`${base}/settings`, { enabled: false });
                    await poll();
                    say(t('MCP 已关闭'));
                }
                schedule();
            } finally {
                $('mcpQuickToggle').disabled = false;
            }
        }));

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
            if (opening) {
                if (!(liveData?.clients?.length)) {
                    const result = await api.post(`${base}/quick-enable`, { enabled: true });
                    liveData = result;
                    settingsData = result;
                    renderHub();
                    schedule();
                }
                await renderConfigPreview();
            }
        }));

        for (const tab of document.querySelectorAll('#mcpFormatTabs button')) {
            tab.addEventListener('click', () => {
                selectedFormat = tab.dataset.fmt || 'json';
                localStorage.setItem('soundbot-mcp-format', selectedFormat);
                renderHub();
            });
        }

        $('mcpCopyConfig')?.addEventListener('click', () => attempt(async () => {
            let client = activeClient();
            if (!client) {
                const result = await api.post(`${base}/quick-enable`, { enabled: true });
                liveData = result;
                settingsData = result;
                client = activeClient();
                renderHub();
            }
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

        $('mcpExportDirBtn')?.addEventListener('click', () => attempt(async () => {
            const chosen = await desktop.automation.chooseDirectory();
            if (!chosen) return;
            customExportDir = chosen;
            localStorage.setItem('soundbot-mcp-export-dir', chosen);
            renderHub();
            syncWorkspaceToBackend();
            say(t('已更新 AI 默认导出目录'));
        }));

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

        $('automationEnabled').onchange = () => attempt(async () => {
            await api.put(`${base}/settings`, { enabled: $('automationEnabled').checked });
            await settings();
        });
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
                await api.post(`${base}/clients`, {
                    name: $('automationClientName').value.trim(),
                    library_ids,
                    directories: [...directories]
                });
                await settings();
            } finally {
                $('automationCreate').disabled = false;
            }
        });
        $('automationNotice').onclick = () => {
            w.modal('ovSettings');
            document.querySelector('[data-settings="automation"]').click();
        };
    });

    window.addEventListener('soundbot-ready', () => attempt(async () => {
        await refreshFolderScopeOptions(true);
        await settings();
        syncWorkspaceToBackend();
    }));
    window.addEventListener('soundbot-workspace-change', () => {
        void refreshFolderScopeOptions(false);
        syncWorkspaceToBackend();
    });
    window.addEventListener('soundbot-language', () => {
        renderDirectories();
        void refreshFolderScopeOptions(false);
        renderHub();
        if (settingsData && !$('settings-automation').classList.contains('hidden')) attempt(settings);
    });
    document.addEventListener('visibilitychange', () => {
        if (!document.hidden) void poll();
    });
    window.addEventListener('beforeunload', () => clearInterval(pollTimer));
    window.SoundBotAutomation = { settings, poll, scopedFolder };
})();
