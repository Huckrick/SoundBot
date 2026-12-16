/* Localize initial document labels and re-render stateful UI on language changes. */
(() => {
    const locale = window.SoundBotLocale;
    const storageKey = 'soundbot_language';
    const params = new URLSearchParams(location.search);
    const routeLocale = params.get('locale');
    const savedLocale = localStorage.getItem(storageKey);
    const systemLocale = params.get('systemLocale');
    const browserLocales = Array.isArray(navigator.languages) && navigator.languages.length
        ? navigator.languages
        : [navigator.language];
    const initialLocale = locale.normalize(routeLocale)
        || locale.normalize(savedLocale)
        || locale.normalize(systemLocale)
        || locale.resolve(browserLocales);
    let formatter = locale.create(initialLocale);
    const labels = [];
    const stateLabels = new WeakMap();
    const t = (key, args) => formatter.t(key, args);

    function remember(node, attribute, raw) {
        const key = raw.trim();
        if (locale.has(key)) labels.push({ node, attribute, raw, key });
    }

    function apply() {
        document.documentElement.lang = formatter.locale;
        for (const { node, attribute, raw, key } of labels) {
            if (!node.isConnected) continue;
            const translated = raw.replace(key, () => t(key));
            if (attribute) node.setAttribute(attribute, translated);
            else node.nodeValue = translated;
        }
        for (const node of document.querySelectorAll('[data-locale-message]')) {
            const render = stateLabels.get(node);
            if (render) node.textContent = render();
        }
    }

    function setText(node, render) {
        node.toggleAttribute('data-locale-message', typeof render === 'function');
        if (typeof render === 'function') {
            stateLabels.set(node, render);
            node.textContent = render();
        } else {
            stateLabels.delete(node);
            node.textContent = render ?? '';
        }
    }

    function setLanguage(value) {
        const next = locale.normalize(value);
        if (!next || next === formatter.locale) return;
        formatter = locale.create(next);
        localStorage.setItem(storageKey, next);
        apply();
        window.dispatchEvent(new Event('soundbot-language'));
    }

    const errorCodes = Object.freeze({
        DIALOG_BUSY: '已有文件选择窗口正在打开',
        WINDOW_UNAVAILABLE: '窗口不可用',
        BACKEND_NOT_READY: '后端未就绪',
        REQUEST_FAILED: '请求失败',
        SOURCE_UNAVAILABLE: 'AudioMesh 的源音频无法读取。',
        SOURCE_CHANGED: 'AudioMesh 中的源音频已更改，请刷新工程后重新选择。',
        SOURCE_HASH_MISMATCH: '源音频内容与 AudioMesh 工程记录不一致。',
        AAPI_SOURCE_UNSUPPORTED: '请使用支持源音频读取的 AudioMesh Studio 版本。',
        AAPI_INVALID_RESPONSE: 'AudioMesh 返回了无效的工程数据，请重新连接。',
        AAPI_INVALID_CONNECTION: '请输入 AudioMesh Studio 中显示的本机 AAPI 地址和令牌。',
        STALE_REVISION: 'AudioMesh 工程已更新，请重新连接后再试。',
        OBJECT_NOT_FOUND: 'AudioMesh 中找不到此目标，请重新连接后再试。',
        BANK_REQUIRED: '选择 SoundBank',
        INVALID_NAME: '素材名称无效，请检查后重试。',
        EMPTY_AUDIO: '音频为空，无法交付。',
        INPUT_TOO_LARGE: '交付音频超出支持的大小，请缩短混音。',
        WRITE_FORBIDDEN: 'AudioMesh 授予了只读权限，无法交付素材。',
        READ_ONLY: 'AudioMesh 授予了只读权限，无法交付素材。',
        SESSION_REVOKED: 'Studio 工程会话已结束，请重新连接。',
        project_not_found: '音效库不存在',
        file_not_found: '素材不存在',
        invalid_relocation: '请选择素材或来源目录的新位置',
        artwork_unavailable: '无法读取封面',
        metadata_unavailable: '无法读取源文件信息',
        artifact_expired: '音频预览已过期，请重新生成',
        presentation_expired: '音频预览已过期，请重新生成',
        automation_unauthorized: '自动化访问已停用或授权已撤销',
        library_unavailable: '音效库不存在',
        invalid_directory: '请选择有效的工程素材目录',
        source_changed: '源文件在渲染期间发生变化'
    });

    function describeError(error) {
        const message = error?.message ?? error;
        if (locale.has(message)) return t(message);
        if (typeof message === 'string' && /^WAAPI 查询失败 \([^)]*\)$/.test(message)) return t('WAAPI 查询失败');
        const code = Object.hasOwn(errorCodes, error?.code) ? error.code : message;
        const key = Object.hasOwn(errorCodes, code) ? errorCodes[code] : null;
        return t(key || '操作未完成。请重试或打开日志。');
    }

    document.addEventListener('DOMContentLoaded', () => {
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
            const text = walker.currentNode;
            if (!text.parentElement.closest('script,style')) remember(text, null, text.nodeValue);
        }
        for (const attribute of ['title', 'placeholder', 'aria-label', 'alt']) {
            for (const node of document.querySelectorAll(`[${attribute}]`)) remember(node, attribute, node.getAttribute(attribute));
        }
        apply();
    });

    window.SoundBotI18n = Object.freeze({
        t, describeError, setText, setLanguage, languages: locale.languages,
        number: (n, options) => formatter.number(n, options),
        date: value => formatter.date(value),
        get language() { return formatter.locale; }
    });
})();
