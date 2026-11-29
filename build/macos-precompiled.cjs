// Optional native build on a Mac with Command Line Tools but no Xcode 26.
// Supply previously compiled, trusted CodexAuth icon assets explicitly; the
// normal pack:mac command continues to compile the Icon Composer source.
const path = require('node:path');
const fs = require('node:fs/promises');
const base = require('../package.json').build;
const resources = process.env.CODEXAUTH_ICON_RESOURCES;
if (!resources || !path.isAbsolute(resources)) {
  throw new Error('Set CODEXAUTH_ICON_RESOURCES to an absolute directory containing CodexAuth Assets.car and icon.icns.');
}
module.exports = {
  ...base,
  mac: {
    ...base.mac,
    icon: path.join(resources, 'icon.icns'),
    extendInfo: { ...base.mac.extendInfo, CFBundleIconName: 'Icon' },
  },
  afterPack: async context => {
    if (context.electronPlatformName === 'darwin') {
      const target = path.join(context.appOutDir, `${context.packager.appInfo.productFilename}.app`, 'Contents/Resources');
      await fs.copyFile(path.join(resources, 'Assets.car'), path.join(target, 'Assets.car'));
    }
    // Keep all bundle, Finder rendering and artwork checks enabled.
    await require('../scripts/after-pack').default(context);
  },
};
