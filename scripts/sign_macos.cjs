const { constants } = require('node:fs');
const { copyFile, readFile } = require('node:fs/promises');
const { createRequire } = require('node:module');
const path = require('node:path');

const builderRequire = createRequire(require.resolve('app-builder-lib/package.json'));
const { signAsync } = builderRequire('@electron/osx-sign');

module.exports = async function sign(options) {
    const backend = path.join(options.app, 'Contents', 'Resources', 'backend', 'soundbot-backend');
    let native = false;
    for (const name of ['rust-native', 'rust-native-preview']) {
        const marker = await readFile(path.join(backend, `${name}.json`), 'utf8').catch(error => {
            if (error.code === 'ENOENT') return null;
            throw error;
        });
        if (marker !== null) {
            const { runtime, protocol } = JSON.parse(marker);
            if (native || runtime !== name || protocol !== 1) throw new Error('Invalid Rust runtime marker');
            native = true;
        }
    }
    const worker = path.join(backend, 'soundbot-vst-worker');
    const entitlements = path.resolve(__dirname, '../build/entitlements.vst-worker.mac.plist');

    // Only the plug-in process can load third-party plug-in binaries.
    if (!native) await copyFile(path.join(backend, 'soundbot-backend'), worker, constants.COPYFILE_EXCL);
    await signAsync({
        ...options,
        optionsForFile(file) {
            const standard = options.optionsForFile(file);
            return file === worker ? { ...standard, entitlements } : standard;
        }
    });
};
