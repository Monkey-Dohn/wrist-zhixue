'use strict';

/**
 * 腕上智学网 · 打包脚本
 * 使用 aiot-toolkit 把 src/ 编译成 Vela 快应用安装包（.rpk）。
 *
 * 用法：
 *   node scripts/build-rpk.cjs --mode build     # 调试包
 *   node scripts/build-rpk.cjs --mode release   # 发布包
 */

const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const rootDir = path.resolve(__dirname, '..');

function findToolkit() {
  const toolkit = path.join(rootDir, 'node_modules', 'aiot-toolkit', 'lib', 'bin.js');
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

function buildRpk({ mode = 'release', outPath } = {}) {
  if (!['build', 'release'].includes(mode)) {
    throw new Error('用法：node scripts/build-rpk.cjs --mode build|release');
  }
  const toolkit = findToolkit();
  const cliArgs = [toolkit, mode];
  if (mode === 'release') cliArgs.push('--enable-jsc');

  const started = Date.now() - 1000;
  const res = spawnSync(process.execPath, cliArgs, { cwd: rootDir, stdio: 'inherit', env: process.env });
  if (res.status !== 0) {
    throw new Error('aiot-toolkit ' + mode + ' 退出码：' + res.status);
  }

  const distDir = path.join(rootDir, 'dist');
  const produced = newestRpk(distDir, started);
  if (!produced) {
    throw new Error('没有在 ' + distDir + ' 找到新生成的 .rpk 文件');
  }
  const finalPath = outPath || path.join(distDir, '腕上智学网.' + mode + '.rpk');
  if (path.resolve(produced) !== path.resolve(finalPath)) {
    fs.copyFileSync(produced, finalPath);
    fs.rmSync(produced, { force: true });
  }
  const sizeKB = (fs.statSync(finalPath).size / 1024).toFixed(1);
  console.log('已生成：' + finalPath + '（' + sizeKB + ' KB）');
  return finalPath;
}

if (require.main === module) {
  const args = process.argv.slice(2);
  let mode = 'release';
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--mode' && args[i + 1]) mode = args[i + 1];
  }
  buildRpk({ mode });
}

module.exports = { buildRpk };