/**
 * 腕上智学网 · 轻量格式化工具
 *
 * 单独成模块（无任何依赖），页面只 import 这里的小函数，
 * 避免把整个 zhixueService（含 mockData、zhixueClient）重复打进每个页面包，导致 rpk 变大。
 */

/** 考试名缩写：去掉学年前缀，过长时取结尾 */
export function shortExamName(name) {
  let text = String(name || '').trim();
  text = text.replace(/^\d{4}\s*[-–—~至]\s*\d{4}\s*学年/, '');
  text = text.replace(/^第[一二三四]学期/, '');
  if (text.length > 18) text = '…' + text.slice(text.length - 17);
  return text || String(name || '');
}

/** 把毫秒时间戳格式化成「12-20 18:30」 */
export function formatSyncedAt(ms) {
  if (!ms) return '';
  try {
    const d = new Date(ms);
    const pad = (n) => (n < 10 ? '0' + n : '' + n);
    return pad(d.getMonth() + 1) + '-' + pad(d.getDate()) + ' ' + pad(d.getHours()) + ':' + pad(d.getMinutes());
  } catch (e) {
    return '';
  }
}