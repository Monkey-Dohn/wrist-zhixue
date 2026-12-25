/**
 * 旧版本曾把手环答题卡/错题图片缓存到 internal://files/zx/。
 * 小屏显示效果太差，新版本不再显示图片，这里只负责清理遗留图片文件，释放空间。
 */

import file from '@system.file';

const IMG_DIR = 'internal://files/zx/';
const TMP_DIR = 'internal://cache/zx/';

function listUris(dir) {
  return new Promise((resolve) => {
    try {
      file.list({
        uri: dir,
        success: (data) => {
          const list = data && Array.isArray(data.fileList) ? data.fileList : [];
          const uris = [];
          for (let i = 0; i < list.length; i++) {
            const item = list[i] || {};
            const raw = String(item.uri || '');
            if (!raw) continue;
            uris.push(raw.indexOf('internal://') === 0 ? raw : dir + raw.replace(/^\/+/, ''));
          }
          resolve(uris);
        },
        fail: () => resolve([]),
      });
    } catch (e) {
      resolve([]);
    }
  });
}

function deleteUri(uri) {
  return new Promise((resolve) => {
    try {
      file.delete({
        uri,
        success: () => resolve(),
        fail: () => resolve(),
      });
    } catch (e) {
      resolve();
    }
  });
}

async function clearDir(dir) {
  const uris = await listUris(dir);
  for (let i = 0; i < uris.length; i++) {
    await deleteUri(uris[i]);
  }
}

export async function clearImageCache() {
  await clearDir(IMG_DIR);
  await clearDir(TMP_DIR);
}