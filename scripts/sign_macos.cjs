const { constants } = require('node:fs');
const { copyFile, readFile } = require('node:fs/promises');
const { createRequire } = require('node:module');
const path = require('node:path');

const builderRequire = createRequire(require.resolve('app-builder-lib/package.json'));
const { signAsync } = builderRequire('@electron/osx-sign');

module.exports = async function sign(options) {
    const backend = path.join(options.app, 'Contents', 'Resources', 'backend', 'soundbot-backend');
    const preview = await readFile(path.join(backend, 'rust-native-preview.json'), 'utf8').catch(error => {
        if (error.code === 'ENOENT') return null;
        throw error;
    });
    if (preview !== null) {
        const { runtime, protocol } = JSON.parse(preview);
        if (runtime !== 'rust-native-preview' || protocol !== 1) throw new Error('Invalid Rust preview marker');
    }
    const worker = path.join(backend, 'soundbot-vst-worker');
    const entitlements = path.resolve(__dirname, '../build/entitlements.vst-worker.mac.plist');

    // Only the plug-in process can load third-party plug-in binaries.
    if (preview === null) await copyFile(path.join(backend, 'soundbot-backend'), worker, constants.COPYFILE_EXCL);
    await signAsync({
        ...options,
        optionsForFile(file) {
            const standard = options.optionsForFile(file);
            return file === worker ? { ...standard, entitlements } : standard;
        }
    });
};
