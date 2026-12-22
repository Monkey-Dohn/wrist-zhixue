'use strict';

/**
 * 腕上智学网 · 打包脚本
 * 使用 aiot-toolkit 把 src/ 编译成 Vela 快应用安装包（.rpk）。
 *
 * 用法：
 *   node scripts/build-rpk.cjs --mode build                 # 手环 11 / Vela 5 调试包
 *   node scripts/build-rpk.cjs --mode release               # 手环 11 / Vela 5 发布包
 *   node scripts/build-rpk.cjs --mode build --target band10 # 手环 10 / Vela 4 调试包
 *   node scripts/build-rpk.cjs --mode release --target band10
 *
 * 手环 10（Vela 4）与手环 11（Vela 5）的差异：
 *   两者同为 212×520 @ DPR 2.0。实测手环 10 使用的 Vela 4 预置镜像以
 *   466 为像素换算基准，manifest 的 designWidth 需设为 466 才能 1:1
 *   呈现 212×520 设计稿上的尺寸；盒模型与 Vela 5 一致（border-box）。
 *   因此 band10 目标只在临时目录里复制 src、把 designWidth 改为 466，
 *   不改动主工程 src，从而不影响手环 11 的标准包。
 */

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const rootDir = path.resolve(__dirname, '..');

function findToolkit(baseDir = rootDir) {
  const toolkit = path.join(baseDir, 'node_modules', 'aiot-toolkit', 'lib', 'bin.js');
  if (!fs.existsSync(toolkit)) {
    throw new Error('未找到 aiot-toolkit，请先在项目目录执行 npm install');
  }
  return toolkit;
}

function newestRpk(dir, since) {
  if (!fs.existsSync(dir)) return null;
  const list = fs
    .readdirSync(dir)
    .filter((f) => f.endsWith('.rpk'))
    .map((f) => ({ file: path.join(dir, f), time: fs.statSync(path.join(dir, f)).mtimeMs }))
    .filter((x) => x.time >= since)
    .sort((a, b) => b.time - a.time);
  return list.length ? list[0].file : null;
}

function copyDirManual(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const from = path.join(src, entry.name);
    const to = path.join(dst, entry.name);
    if (entry.isDirectory()) copyDirManual(from, to);
    else if (entry.isFile()) fs.copyFileSync(from, to);
  }
}

function prepareVela4Stage(stageDir) {
  fs.mkdirSync(stageDir, { recursive: true });
  fs.copyFileSync(path.join(rootDir, 'package.json'), path.join(stageDir, 'package.json'));
  // 注意：Windows 下 Node 22 的 fs.cpSync 在含中文源路径上可能发生原生崩溃，这里改为逐文件复制。
  copyDirManual(path.join(rootDir, 'src'), path.join(stageDir, 'src'));

  const srcDir = path.join(stageDir, 'src');

  // 实测：Vela 4 pre 镜像按内置的 466 设计宽度换算，manifest 里设 424 会把所有尺寸放大 466/424≈1.099 倍。
  // Vela 4 的盒模型与 Vela 5 一致（border-box），因此手环 10 包只需把 designWidth 设为 466，样式无需改宽高。
  const manifestPath = path.join(srcDir, 'manifest.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  manifest.config = manifest.config || {};
  manifest.config.designWidth = 466;
  fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + '\n', 'utf8');

  const nodeModulesLink = path.join(stageDir, 'node_modules');
  fs.symlinkSync(path.join(rootDir, 'node_modules'), nodeModulesLink, 'junction');
  return { nodeModulesLink };
}

function runToolkit(cwd, mode, baseDir = rootDir) {
  const toolkit = findToolkit(baseDir);
  const cliArgs = [toolkit, mode];
  if (mode === 'release') cliArgs.push('--enable-jsc');
  const started = Date.now() - 1000;
  const res = spawnSync(process.execPath, cliArgs, { cwd, stdio: 'inherit', env: process.env });
  if (res.status !== 0) {
    throw new Error('aiot-toolkit ' + mode + ' 退出码：' + res.status);
  }
  const produced = newestRpk(path.join(cwd, 'dist'), started);
  if (!produced) {
    throw new Error('没有在 ' + path.join(cwd, 'dist') + ' 找到新生成的 .rpk 文件');
  }
  return produced;
}

function buildRpk({ mode = 'release', target = 'band11', outPath } = {}) {
  if (!['build', 'release'].includes(mode)) {
    throw new Error('用法：node scripts/build-rpk.cjs --mode build|release [--target band11|band10]');
  }
  if (!['band11', 'band10'].includes(target)) {
    throw new Error('未知目标：' + target + '（支持 band11 / band10）');
  }
  const distDir = path.join(rootDir, 'dist');
  fs.mkdirSync(distDir, { recursive: true });

  if (target === 'band11') {
    const produced = runToolkit(rootDir, mode);
    const finalPath = outPath || path.join(distDir, '腕上智学网.' + mode + '.rpk');
    if (path.resolve(produced) !== path.resolve(finalPath)) {
      fs.copyFileSync(produced, finalPath);
      fs.rmSync(produced, { force: true });
    }
    const sizeKB = (fs.statSync(finalPath).size / 1024).toFixed(1);
    console.log('已生成：' + finalPath + '（' + sizeKB + ' KB）');
    return finalPath;
  }

  const stageDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zx-band10-build-'));
  let link;
  try {
    ({ nodeModulesLink: link } = prepareVela4Stage(stageDir));
    const produced = runToolkit(stageDir, mode, stageDir);
    const finalPath = outPath || path.join(distDir, '腕上智学网-手环10.' + mode + '.rpk');
    fs.copyFileSync(produced, finalPath);
    const sizeKB = (fs.statSync(finalPath).size / 1024).toFixed(1);
    console.log('已生成：' + finalPath + '（' + sizeKB + ' KB）');
    return finalPath;
  } finally {
    try {
      if (link) fs.unlinkSync(link);
    } catch (_) {
      try { if (link) fs.rmdirSync(link); } catch (_) { /* ignore */ }
    }
    try { fs.rmSync(stageDir, { recursive: true, force: true }); } catch (_) { /* ignore */ }
  }
}

if (require.main === module) {
  const args = process.argv.slice(2);
  let mode = 'release';
  let target = 'band11';
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--mode' && args[i + 1]) mode = args[i + 1];
    if (args[i] === '--target' && args[i + 1]) target = args[i + 1];
  }
  buildRpk({ mode, target });
}

module.exports = { buildRpk };


