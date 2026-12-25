/**
 * 腕上智学网 · 数据服务（离线优先）
 *
 * 三种模式：
 *   guest  —— 未登录（学生账户显示「未登录」）
 *   demo   —— 演示数据（内置的虚构学生与考试，可在模拟器 / 未装插件时体验）
 *   online —— 已通过 AstroBox 插件「腕上智学网助手」登录真实智学网账号
 *
 * 离线优先：
 *   - 学生信息、考试列表、每场考试的报告都会缓存到 @system.storage；
 *   - 页面先用缓存渲染，插件在线时再后台刷新；
 *   - 没有手机时（插件离线）也能查看上次同步的全部成绩；
 *   - 「同步成绩」每批同步 10 场考试报告，按考试 id 去重，最多缓存 40 场，可继续下一批。
 */

import storage from '@system.storage';
import { createZhixueClient } from './zhixueClient.js';
import { clearImageCache } from './imageCache.js';
import {
  DEMO_STUDENT,
  DEMO_EXAMS,
  DEMO_REPORTS,
  getSubjectColor,
  getDemoChecksheet,
  getDemoErrorbook,
  getDemoHomeworks,
} from './mockData.js';

const STORAGE_KEY = 'wrist_zhixue_session_v1';
const CACHE_KEY = 'wrist_zhixue_cache_v1';
const CACHE_VERSION = 1;
const DETAIL_CACHE_VERSION = 2;
const ERRORBOOK_CACHE_VERSION = 1;
const PLUGIN_STATUS_TTL_MS = 8000;
const MAX_CACHED_EXAMS = 40;
const MAX_CACHED_DETAILS = 360;
const MAX_CACHE_CHARS = 420000;
const SYNC_STALE_MS = 30 * 60 * 1000;
// 每次同步最多处理 10 场考试（报告 + 该场小题分）；全部处理完后可由用户继续下一批，
// 避免一次请求几十个接口导致手环长时间干等。手环端不再下载或显示图片。
const SYNC_BATCH_EXAMS = 10;

function normalizeStudent(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const name = raw.name ? String(raw.name) : '';
  if (!name) return null;
  return {
    name,
    school: raw.school ? String(raw.school) : '',
    clazz: raw.clazz ? String(raw.clazz) : '',
    grade: raw.grade ? String(raw.grade) : '',
    code: raw.code ? String(raw.code) : '',
    loginName: raw.loginName ? String(raw.loginName) : '',
  };
}

function accountKey(stu) {
  if (!stu) return '';
  return stu.code || stu.loginName || (String(stu.name || '') + '|' + String(stu.clazz || ''));
}

function numOrNull(value) {
  return typeof value === 'number' && isFinite(value) ? value : null;
}

function numFrom(value) {
  if (typeof value === 'number' && isFinite(value)) return value;
  if (typeof value === 'string' && value.trim() !== '') {
    const parsed = Number(value);
    if (isFinite(parsed)) return parsed;
  }
  return null;
}

function normalizeExam(item) {
  const src = item || {};
  return {
    id: src.id !== undefined && src.id !== null ? String(src.id) : '',
    name: src.name ? String(src.name) : '未命名考试',
    date: src.date ? String(src.date) : '',
    status: src.status ? String(src.status) : '',
    isFinal: Boolean(src.isFinal),
  };
}

function normalizeExamList(rawList) {
  const out = [];
  const seen = {};
  const arr = Array.isArray(rawList) ? rawList : [];
  for (let i = 0; i < arr.length; i++) {
    const e = normalizeExam(arr[i]);
    if (!e.id || seen[e.id]) continue;
    seen[e.id] = true;
    out.push(e);
  }
  return out;
}

function normalizeReport(raw, fallback) {
  const src = raw || {};
  const fb = fallback || {};
  const examIdStr = String(src.examId || fb.id || '');
  const subjRaw = Array.isArray(src.subjects) ? src.subjects : [];
  const subjects = [];
  for (let i = 0; i < subjRaw.length; i++) {
    const s = subjRaw[i];
    if (!s || !s.name) continue;
    let paperId = s.paperId ? String(s.paperId) : '';
    if (!paperId && examIdStr.indexOf('demo-') === 0) {
      paperId = 'demo-' + examIdStr + '-' + String(s.name);
    }
    subjects.push({
      name: String(s.name),
      paperId,
      subjectCode: s.subjectCode ? String(s.subjectCode) : '',
      score: numOrNull(s.score),
      standardScore: numOrNull(s.standardScore),
      grade: s.grade ? String(s.grade) : '',
    });
  }
  return {
    examId: examIdStr,
    examName: String(src.examName || fb.name || ''),
    date: String(src.date || fb.date || ''),
    totalScore: numOrNull(src.totalScore),
    standardScore: numOrNull(src.standardScore),
    subjects,
  };
}

function decorateReport(report) {
  const src = report || {};
  const subjects = (src.subjects || []).map((item) => ({
    name: item.name,
    paperId: item.paperId || '',
    subjectCode: item.subjectCode || '',
    score: typeof item.score === 'number' && isFinite(item.score) ? item.score : '--',
    standardScore: typeof item.standardScore === 'number' && isFinite(item.standardScore) ? item.standardScore : '--',
    color: getSubjectColor(item.name),
    grade: item.grade || '',
  }));
  return {
    examId: src.examId || '',
    examName: src.examName || '',
    date: src.date || '',
    totalScore: typeof src.totalScore === 'number' && isFinite(src.totalScore) ? src.totalScore : null,
    standardScore: typeof src.standardScore === 'number' && isFinite(src.standardScore) ? src.standardScore : null,
    subjects,
  };
}

function normalizeImageUrl(raw) {
  const text = String(raw || '').trim();
  if (!text) return '';
  if (text.indexOf('//') === 0) return 'https:' + text;
  return text;
}

function normalizeChecksheet(raw, meta) {
  const src = raw || {};
  const m = meta || {};
  const topicRaw = Array.isArray(src.topics) ? src.topics : [];
  const topics = [];
  for (let i = 0; i < topicRaw.length; i++) {
    const item = topicRaw[i];
    if (!item || !item.title) continue;
    const subs = [];
    const subRaw = Array.isArray(item.subTopics) ? item.subTopics : [];
    for (let j = 0; j < subRaw.length; j++) {
      const sub = subRaw[j];
      if (!sub || !sub.title) continue;
      subs.push({
        title: String(sub.title),
        score: numFrom(sub.score),
        standardScore: numFrom(sub.standardScore),
      });
    }
    topics.push({
      title: String(item.title),
      score: numFrom(item.score),
      standardScore: numFrom(item.standardScore),
      subTopics: subs,
    });
  }
  // 纯文字版不需要在手环里保留图片 URL；只记录“有没有图”，避免缓存无谓膨胀。
  const imgRaw = Array.isArray(src.sheetImages) ? src.sheetImages : [];
  const sheetImages = [];
  return {
    examId: String(src.examId || m.examId || ''),
    paperId: String(src.paperId || m.paperId || ''),
    subjectName: String(src.subjectName || m.subjectName || ''),
    examName: String(src.examName || m.examName || ''),
    totalScore: numFrom(src.totalScore),
    standardScore: numFrom(src.standardScore),
    topics,
    sheetImages,
    hasSheetImg: imgRaw.length > 0,
    fetchedAt: numFrom(src.fetchedAt) || numFrom(m.fetchedAt) || Date.now(),
  };
}

function normalizeErrorbook(raw, meta) {
  const src = raw || {};
  const m = meta || {};
  const topicRaw = Array.isArray(src.topics) ? src.topics : [];
  const topics = [];
  for (let i = 0; i < topicRaw.length; i++) {
    const item = topicRaw[i];
    if (!item) continue;
    const answerImages = Array.isArray(item.answerImages) ? item.answerImages : [];
    const hasTopicImg = Boolean(normalizeImageUrl(item.topicImgUrl));
    const hasAnswerImg = Boolean(normalizeImageUrl(item.answerUrl)) || answerImages.length > 0;
    const hasAnalysisImg = Boolean(normalizeImageUrl(item.analysisImgUrl));
    topics.push({
      title: String(item.title || '第' + (i + 1) + '题'),
      score: numFrom(item.score),
      standardScore: numFrom(item.standardScore),
      content: String(item.content || ''),
      answer: String(item.answer || ''),
      analysis: String(item.analysis || ''),
      hasTopicImg,
      hasAnswerImg,
      hasAnalysisImg,
      isCorrect: Boolean(item.isCorrect),
      difficulty: numFrom(item.difficulty),
      classScoreRate: numFrom(item.classScoreRate),
      paperName: String(item.paperName || ''),
      subjectName: String(item.subjectName || ''),
    });
  }
  return {
    examId: String(src.examId || m.examId || ''),
    paperId: String(src.paperId || m.paperId || ''),
    subjectName: String(src.subjectName || m.subjectName || ''),
    examName: String(src.examName || m.examName || ''),
    notice: String(src.notice || ''),
    topics,
    // 1.2.12 起错题文本会由插件把 MathML/LaTeX 公式转成可读纯文本。
    // 旧缓存里公式丢失过，标记版本，打开时自动单科刷新一次。
    formulaVersion: ERRORBOOK_CACHE_VERSION,
    fetchedAt: numFrom(src.fetchedAt) || numFrom(m.fetchedAt) || Date.now(),
  };
}

function msFrom(value) {
  const n = numFrom(value);
  if (n === null || n <= 0) return 0;
  return n < 1000000000000 ? Math.round(n * 1000) : Math.round(n);
}

function normalizeHomeworkItem(raw, completed) {
  const src = raw || {};
  return {
    id: String(src.id || ''),
    title: String(src.title || '未命名作业'),
    typeName: String(src.typeName || '作业'),
    typeCode: src.typeCode !== undefined && src.typeCode !== null ? String(src.typeCode) : '',
    subject: String(src.subject || ''),
    beginTime: msFrom(src.beginTime),
    endTime: msFrom(src.endTime),
    createTime: msFrom(src.createTime),
    allowMakeup: Boolean(src.allowMakeup),
    completed: Boolean(completed || src.completed),
  };
}

function normalizeHomeworks(raw) {
  const src = raw || {};
  const pendingRaw = Array.isArray(src.pending) ? src.pending : [];
  const completedRaw = Array.isArray(src.completed) ? src.completed : [];
  const pending = [];
  const completed = [];
  for (let i = 0; i < pendingRaw.length; i++) {
    pending.push(normalizeHomeworkItem(pendingRaw[i], false));
  }
  for (let i = 0; i < completedRaw.length; i++) {
    completed.push(normalizeHomeworkItem(completedRaw[i], true));
  }
  return {
    pending,
    completed,
    fetchedAt: msFrom(src.fetchedAt) || Date.now(),
  };
}

function addLimitedDetail(map, key, value) {
  const out = Object.assign({}, map || {});
  out[key] = value;
  const keys = Object.keys(out);
  while (keys.length > MAX_CACHED_DETAILS) {
    const oldKey = keys.shift();
    delete out[oldKey];
  }
  return out;
}

export function createZhixueService() {
  const client = createZhixueClient();
  const listeners = [];
  let state = {
    mode: 'guest',
    student: null,
    loginName: '',
    pluginOnline: false,
    syncing: false,
    syncDone: 0,
    syncTotal: 0,
  };
  let cache = null;
  let syncPromise = null;
  let initPromise = null;
  let pluginStatusCache = null;
  let pluginStatusAt = 0;
  let pluginStatusPromise = null;

  function notify() {
    listeners.forEach((fn) => {
      try {
        fn();
      } catch (e) {
        // 忽略单个监听器异常
      }
    });
  }

  function patchState(patch) {
    state = Object.assign({}, state, patch);
    notify();
  }

  client.subscribeStatus((online) => {
    if (online !== state.pluginOnline) {
      patchState({ pluginOnline: online });
    }
  });

  function loadSession() {
    return new Promise((resolve) => {
      storage.get({
        key: STORAGE_KEY,
        default: '',
        success(raw) {
          if (raw) {
            try {
              const data = JSON.parse(raw);
              const stu = data && data.mode === 'online' ? normalizeStudent(data.student) : null;
              if (data && data.mode === 'online' && stu) {
                state = Object.assign({}, state, {
                  mode: 'online',
                  student: stu,
                  loginName: data.loginName || stu.loginName || '',
                });
              } else if (data && data.mode === 'demo') {
                state = Object.assign({}, state, { mode: 'demo', student: DEMO_STUDENT });
              }
            } catch (e) {
              // 缓存损坏时忽略，保持未登录状态
            }
          }
          resolve();
        },
        fail() {
          resolve();
        },
      });
    });
  }

  function saveSession() {
    const data = {
      mode: state.mode,
      student: state.student,
      loginName: state.loginName || '',
    };
    return new Promise((resolve) => {
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        resolve();
      };
      try {
        storage.set({
          key: STORAGE_KEY,
          value: JSON.stringify(data),
          success: finish,
          fail: finish,
          complete: finish,
        });
      } catch (e) {
        finish();
      }
      // 保底：个别机型 storage.set 回调不触发时也不卡住登录流程
      setTimeout(finish, 600);
    });
  }

  function loadCache() {
    return new Promise((resolve) => {
      try {
        storage.get({
          key: CACHE_KEY,
          default: '',
          success(raw) {
            if (raw) {
              try {
                const data = JSON.parse(raw);
                if (
                  data &&
                  data.v === CACHE_VERSION &&
                  Array.isArray(data.exams) &&
                  data.reports &&
                  typeof data.reports === 'object'
                ) {
                  cache = data;
                  // 兼容上一版 1.2.15 的分批缓存（syncBatch 没有 total，exams 仍保留了未同步的旧考试）：
                  // 只展示已经同步到手表的那一批，并补回远端总数供「继续同步」判断。
                  if (cache.syncBatch && Array.isArray(cache.syncBatch.done)) {
                    const allExams = Array.isArray(cache.exams) ? cache.exams : [];
                    const doneSet = {};
                    for (let i = 0; i < cache.syncBatch.done.length; i++) {
                      doneSet[String(cache.syncBatch.done[i])] = 1;
                    }
                    const rawTotal = Number(cache.syncBatch.total);
                    if (!isFinite(rawTotal) || rawTotal < allExams.length) {
                      cache = Object.assign({}, cache, {
                        syncBatch: Object.assign({}, cache.syncBatch, { total: allExams.length }),
                      });
                    }
                    cache = Object.assign({}, cache, {
                      exams: allExams.filter((e) => doneSet[String(e.id)]),
                    });
                  }
                  // 旧版缓存里的报告没有 paperId；在线时置为待同步，让首页自动刷新一次。
                  // 不直接清缓存，离线时旧成绩仍可查看，详情页会再按需补试卷 ID。
                  let missingPaper = false;
                  try {
                    const rids = Object.keys(data.reports || {});
                    for (let i = 0; i < rids.length && !missingPaper; i++) {
                      const rep = data.reports[rids[i]];
                      const subs = rep && Array.isArray(rep.subjects) ? rep.subjects : [];
                      for (let j = 0; j < subs.length; j++) {
                        if (subs[j] && !subs[j].paperId) {
                          missingPaper = true;
                          break;
                        }
                      }
                    }
                  } catch (e) {
                    missingPaper = true;
                  }
                  if (missingPaper) cache = Object.assign({}, cache, { syncedAt: 0 });
                }
              } catch (e) {
                // 缓存损坏时忽略
              }
            }
            resolve();
          },
          fail() {
            resolve();
          },
        });
      } catch (e) {
        resolve();
      }
    });
  }

  // 把主缓存压到安全体积内：超出时优先丢弃最旧的错题/小题分详情，
// 保留考试列表、报告、作业与最新详情，避免 storage.set 因单值过大静默失败。
  function trimCacheForStorage(data) {
    if (!data) return data;
    const copy = Object.assign({}, data, {
      checksheets: Object.assign({}, data.checksheets || {}),
      errorbooks: Object.assign({}, data.errorbooks || {}),
    });
    const raw = JSON.stringify(copy);
    if (raw.length <= MAX_CACHE_CHARS) return copy;
    const entries = [];
    const examOrder = {};
    const list = Array.isArray(copy.exams) ? copy.exams : [];
    for (let i = 0; i < list.length; i++) {
      if (list[i] && list[i].id !== undefined) examOrder[String(list[i].id)] = i;
    }
    const collect = (kind, map) => {
      Object.keys(map).forEach((key) => {
        const item = map[key];
        const examId = key.split('|')[0];
        entries.push({
          kind,
          key,
          order: typeof examOrder[examId] === 'number' ? examOrder[examId] : 999,
          fetchedAt: item && item.fetchedAt ? item.fetchedAt : 0,
          size: JSON.stringify(item || {}).length + key.length + 6,
        });
      });
    };
    collect('checksheets', copy.checksheets);
    collect('errorbooks', copy.errorbooks);
    // 最近用过的详情优先保留：同步预取时按考试新旧传入 fetchedAt，
    // 手动打开旧考试时用当前时间，因此旧考试也能留下来。
    entries.sort((a, b) => a.fetchedAt - b.fetchedAt || b.order - a.order);
    let size = raw.length;
    for (let i = 0; i < entries.length && size > MAX_CACHE_CHARS; i++) {
      const e = entries[i];
      delete copy[e.kind][e.key];
      size -= e.size;
    }
    return copy;
  }

  function saveCache() {
    cache = trimCacheForStorage(cache);
    const raw = cache ? JSON.stringify(cache) : '';
    return new Promise((resolve) => {
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        resolve();
      };
      try {
        storage.set({
          key: CACHE_KEY,
          value: raw,
          success: finish,
          fail: finish,
          complete: finish,
        });
      } catch (e) {
        finish();
      }
      setTimeout(finish, 600);
    });
  }

  async function clearCache() {
    cache = null;
    await saveCache();
  }

  function cachedExamList() {
    if (!cache || !Array.isArray(cache.exams)) return [];
    return cache.exams.map((e) => Object.assign({}, e));
  }

  function findCachedExam(id) {
    if (!cache || !Array.isArray(cache.exams)) return null;
    for (let i = 0; i < cache.exams.length; i++) {
      if (String(cache.exams[i].id) === String(id)) return cache.exams[i];
    }
    return null;
  }

  /** 用新考试列表更新缓存：保留仍在列表里的旧报告，去掉已消失的考试 */
  async function applyExamList(list) {
    const old = cache || {};
    const oldReports = old.reports || {};
    const reports = {};
    for (let i = 0; i < list.length; i++) {
      const id = list[i].id;
      if (oldReports[id]) reports[id] = oldReports[id];
    }
    let visible = list;
    let syncBatch = old.syncBatch || null;
    if (syncBatch && Array.isArray(syncBatch.done)) {
      const valid = {};
      const doneSet = {};
      for (let i = 0; i < list.length; i++) valid[String(list[i].id)] = 1;
      const done = [];
      for (let i = 0; i < syncBatch.done.length; i++) {
        const id = String(syncBatch.done[i]);
        if (valid[id] && !doneSet[id]) {
          doneSet[id] = 1;
          done.push(id);
        }
      }
      // 没同步到的旧考试不提前显示，只展示已同步到手表的那一批。
      visible = list.filter((e) => doneSet[String(e.id)]);
      syncBatch = {
        cycleAt: syncBatch.cycleAt || Date.now(),
        done,
        total: list.length,
      };
    }
    cache = {
      v: CACHE_VERSION,
      account: accountKey(state.student),
      syncedAt: old.syncedAt || 0,
      detailsVersion: old.detailsVersion || 0,
      examsAt: Date.now(),
      exams: visible,
      reports,
      checksheets: old.checksheets || {},
      errorbooks: {},
      detailSkip: old.detailSkip || {},
      homeworks: old.homeworks || null,
      // 刷新考试列表不能抹掉当前分批同步进度，否则「继续同步」会丢失。
      syncBatch,
    };
    await saveCache();
  }

  function init() {
    if (!initPromise) {
      initPromise = loadSession()
        .then(() => loadCache())
        .then(() => {
          notify();
          // 清理旧版本缓存在手环里的图片文件；新版本不再显示图片。
          clearImageCache().catch(() => {});
          // 后台探测一下 AstroBox 插件是否在线，不阻塞首屏
          refreshFromPlugin().catch(() => {});
        });
    }
    return initPromise;
  }

  function subscribe(fn) {
    if (typeof fn !== 'function') return () => {};
    listeners.push(fn);
    return () => {
      const idx = listeners.indexOf(fn);
      if (idx >= 0) listeners.splice(idx, 1);
    };
  }

  function getBatchInfo() {
    const examCount = cache && Array.isArray(cache.exams) ? cache.exams.length : 0;
    if (!cache || !cache.syncBatch || !Array.isArray(cache.syncBatch.done)) {
      return { started: false, total: examCount, done: 0, remaining: 0 };
    }
    const doneIds = cache.syncBatch.done;
    const seen = {};
    let done = 0;
    for (let i = 0; i < doneIds.length; i++) {
      const id = String(doneIds[i]);
      if (id && !seen[id]) {
        seen[id] = 1;
        done += 1;
      }
    }
    // 新版 syncBatch 带 total（远端考试总数）；兼容刚交付过的旧批次格式。
    const batchTotal = Number(cache.syncBatch.total);
    let total = isFinite(batchTotal) && batchTotal >= done ? batchTotal : Math.max(examCount, done);
    if (total < done) total = done;
    return {
      started: true,
      total,
      done,
      remaining: Math.max(0, total - done),
    };
  }

  function getState() {
    const batch = getBatchInfo();
    return {
      mode: state.mode,
      student: state.student,
      loginName: state.loginName,
      pluginOnline: state.pluginOnline,
      syncing: state.syncing,
      syncDone: state.syncDone,
      syncTotal: state.syncTotal,
      syncedAt: cache && cache.syncedAt ? cache.syncedAt : 0,
      cachedExamCount: cache && Array.isArray(cache.exams) ? cache.exams.length : 0,
      syncBatchStarted: batch.started,
      syncBatchDone: batch.done,
      syncBatchTotal: batch.total,
      syncRemaining: batch.remaining,
      syncBatchSize: SYNC_BATCH_EXAMS,
    };
  }

  /**
   * 向 AstroBox 插件查询登录状态：
   *   - 插件在线且已登录智学网 → 切到 online（用插件返回的学生信息刷新账户卡片）
   *   - 插件在线但未登录智学网 → 若本地还留着旧的 online 缓存就退回 guest 并清掉缓存
   *   - 插件离线 → 不改模式，只把 pluginOnline 置为 false（离线照常看缓存）
   * 返回 { online, loggedIn, student }
   */
  async function refreshFromPlugin(force) {
    const now = Date.now();
    if (!force && pluginStatusCache && now - pluginStatusAt < PLUGIN_STATUS_TTL_MS) {
      return pluginStatusCache;
    }
    if (pluginStatusPromise) return pluginStatusPromise;
    pluginStatusPromise = (async () => {
      const pong = await client.ping();
      if (!pong) {
        if (state.pluginOnline) patchState({ pluginOnline: false });
        pluginStatusCache = { online: false, loggedIn: state.mode === 'online', student: state.student };
        pluginStatusAt = Date.now();
        return pluginStatusCache;
      }
    const loggedIn = Boolean(pong.loggedIn);
    const student = loggedIn ? normalizeStudent(pong.student) : null;
    if (loggedIn && student) {
      // 换了账号：清掉旧账号的离线缓存
      if (cache && cache.account && accountKey(student) && cache.account !== accountKey(student)) {
        await clearCache();
      }
      const changed =
        state.mode !== 'online' ||
        !state.student ||
        state.student.name !== student.name ||
        state.student.clazz !== student.clazz ||
        state.student.school !== student.school;
      state = Object.assign({}, state, {
        mode: 'online',
        student,
        loginName: student.loginName || state.loginName || '',
        pluginOnline: true,
      });
      if (changed) {
        await saveSession();
      }
      notify();
      pluginStatusCache = { online: true, loggedIn: true, student };
      pluginStatusAt = Date.now();
      return pluginStatusCache;
    }
    if (!loggedIn) {
      if (state.mode === 'online') {
        state = Object.assign({}, state, { mode: 'guest', student: null, loginName: '' });
        await clearCache();
        await saveSession();
        notify();
      } else if (!state.pluginOnline) {
        patchState({ pluginOnline: true });
      }
    }
    pluginStatusCache = { online: true, loggedIn: false, student: null };
    pluginStatusAt = Date.now();
    return pluginStatusCache;
    })().finally(() => {
      pluginStatusPromise = null;
    });
    return pluginStatusPromise;
  }

  async function loginDemo() {
    state = Object.assign({}, state, { mode: 'demo', student: DEMO_STUDENT });
    await saveSession();
    notify();
    return DEMO_STUDENT;
  }

  async function logout() {
    if (state.mode === 'online') {
      try {
        await client.request('logout', {}, 4000);
      } catch (e) {
        // 插件离线时也允许本地退出
      }
    }
    await clearCache();
    pluginStatusCache = null;
    pluginStatusAt = 0;
    state = Object.assign({}, state, { mode: 'guest', student: null, loginName: '' });
    await saveSession();
    notify();
  }

  /** 是否需要自动同步：从未同步过，或距上次同步超过 30 分钟 */
  function needsSync() {
    if (state.mode !== 'online') return false;
    if (!cache || !cache.syncedAt) return true;
    // 旧版本只缓存了最近 1 场考试的文字详情，升级后自动补全其余考试。
    if (cache.detailsVersion !== DETAIL_CACHE_VERSION) return true;
    return Date.now() - cache.syncedAt > SYNC_STALE_MS;
  }

  /**
   * 分批同步成绩：每批最多 10 场，逐场拉报告与该场小题分并落盘。
   * 进度通过 state.syncing / syncDone / syncTotal 暴露，页面 subscribe 即可更新。
   * 返回 { total, ok, failed, remaining, doneInCycle, syncedAt }
   */
  function syncAll() {
    if (syncPromise) return syncPromise;
    if (state.mode !== 'online') return Promise.reject(new Error('请先登录学生账户'));
    syncPromise = (async () => {
      patchState({ syncing: true, syncDone: 0, syncTotal: 0 });
      const oldCacheSnapshot = cache;
      let completedInRun = 0;
      try {
        const res = await client.request('exams', {}, 25000);
        const list = normalizeExamList(res && res.exams).slice(0, MAX_CACHED_EXAMS);
        const old = cache || {};
        const oldReports = old.reports || {};
        const reports = {};
        for (let i = 0; i < list.length; i++) {
          const id = list[i].id;
          if (oldReports[id]) reports[id] = oldReports[id];
        }
        let previousDone = [];
        if (old.syncBatch && Array.isArray(old.syncBatch.done)) {
          const valid = {};
          for (let i = 0; i < list.length; i++) valid[String(list[i].id)] = 1;
          for (let i = 0; i < old.syncBatch.done.length; i++) {
            const id = String(old.syncBatch.done[i]);
            if (valid[id] && previousDone.indexOf(id) < 0) previousDone.push(id);
          }
        }
        // 已同步的考试一直保留并叠加；全部同步完后再次点击只刷新最近 10 场，不清空已有列表。
        const allSynced = list.length > 0 && previousDone.length >= list.length;
        const cycleAt = previousDone.length > 0 && old.syncBatch && old.syncBatch.cycleAt
          ? old.syncBatch.cycleAt
          : Date.now();
        const doneIds = previousDone.slice();
        const batchExams = [];
        if (allSynced) {
          for (let i = 0; i < list.length && batchExams.length < SYNC_BATCH_EXAMS; i++) {
            batchExams.push(list[i]);
          }
        } else {
          for (let i = 0; i < list.length && batchExams.length < SYNC_BATCH_EXAMS; i++) {
            if (doneIds.indexOf(String(list[i].id)) < 0) batchExams.push(list[i]);
          }
        }
        const doneSet0 = {};
        for (let i = 0; i < doneIds.length; i++) doneSet0[doneIds[i]] = 1;
        const visible0 = list.filter((e) => doneSet0[String(e.id)]);
        cache = {
          v: CACHE_VERSION,
          account: accountKey(state.student),
          syncedAt: old.syncedAt || 0,
          detailsVersion: old.detailsVersion || 0,
          examsAt: Date.now(),
          exams: visible0,
          reports,
          checksheets: old.checksheets || {},
          errorbooks: {},
          detailSkip: old.detailSkip || {},
          homeworks: old.homeworks || null,
          syncBatch: { cycleAt, done: doneIds.slice(), total: list.length },
        };
        patchState({ pluginOnline: true, syncDone: 0, syncTotal: batchExams.length });

        if (batchExams.length === 0) {
          const syncedAt = Date.now();
          cache = Object.assign({}, cache, {
            exams: [],
            syncedAt,
            syncBatch: { cycleAt, done: doneIds.slice(), total: list.length },
          });
          await saveCache();
          return {
            total: 0,
            ok: 0,
            failed: 0,
            batchTotal: list.length,
            doneInCycle: doneIds.length,
            remaining: 0,
            hasMore: false,
            homeworks: false,
            details: { total: 0, ok: 0, failed: 0, skipped: 0 },
            images: { total: 0, ok: 0, failed: 0, skipped: true },
            syncedAt,
          };
        }

        let ok = 0;
        let failed = 0;
        let detailTotal = 0;
        let detailOk = 0;
        let detailFailed = 0;
        let detailSkipped = 0;
        const prefetchBase = Date.now();
        const taskKeyOf = (kind, examId, paperId) => kind + '|' + String(examId) + '|' + String(paperId);
        let budgetWarned = false;

        const visibleExams = () => {
          const set = {};
          for (let i = 0; i < doneIds.length; i++) set[doneIds[i]] = 1;
          return list.filter((e) => set[String(e.id)]);
        };

        for (let i = 0; i < batchExams.length; i++) {
          const exam = batchExams[i];
          let rep = null;
          try {
            const r = await client.request(
              'report',
              { examId: exam.id, examName: exam.name, date: exam.date },
              20000
            );
            if (r && r.report) {
              rep = normalizeReport(r.report, exam);
              reports[exam.id] = rep;
              ok += 1;
            } else {
              failed += 1;
            }
          } catch (e) {
            if (isConnectionError(e)) {
              throw e;
            }
            failed += 1;
          }
          if (rep) {
            cache = Object.assign({}, cache, { reports });
            const subs = Array.isArray(rep.subjects) ? rep.subjects : [];
            for (let j = 0; j < subs.length; j++) {
              const subj = subs[j];
              if (!subj) continue;
              if (!subj.paperId) {
                try {
                  await ensureSubjectPaper(exam.id, subj);
                } catch (e) {
                  if (isConnectionError(e)) {
                    await saveCache();
                    throw e;
                  }
                }
              }
              if (!subj.paperId) continue;
              const key = String(exam.id) + '|' + String(subj.paperId);
              const sheetTaskKey = taskKeyOf('checksheet', exam.id, subj.paperId);
              const skipMap = (cache && cache.detailSkip) || {};
              if ((cache && cache.checksheets && cache.checksheets[key]) || skipMap[sheetTaskKey]) continue;
              detailTotal += 1;
              const meta = {
                subjectName: subj.name,
                examName: rep.examName || exam.name,
                fetchedAt: prefetchBase - i * 1000 - j,
              };
              const fetchOne = async () => {
                await getChecksheet(exam.id, subj.paperId, meta, true, true);
              };
              try {
                try {
                  await fetchOne();
                  detailOk += 1;
                } catch (e) {
                  if (isConnectionError(e)) {
                    await saveCache();
                    throw e;
                  }
                  // 偶发接口失败重试一次，尽量把离线文字缓存补齐
                  await fetchOne();
                  detailOk += 1;
                }
              } catch (e) {
                if (isConnectionError(e)) {
                  await saveCache();
                  throw e;
                }
                detailFailed += 1;
              }
            }
          }
          if (rep) {
            if (doneIds.indexOf(String(exam.id)) < 0) doneIds.push(String(exam.id));
            completedInRun += 1;
            cache = Object.assign({}, cache, {
              exams: visibleExams(),
              reports,
              syncBatch: { cycleAt, done: doneIds.slice(), total: list.length },
            });
            await saveCache();
          }
          patchState({ syncDone: i + 1 });

          if (!budgetWarned && i + 1 < batchExams.length) {
            const cacheLen = cache ? JSON.stringify(cache).length : 0;
            if (cacheLen > MAX_CACHE_CHARS * 0.9) {
              budgetWarned = true;
              const skip = Object.assign({}, (cache && cache.detailSkip) || {});
              for (let k = i + 1; k < batchExams.length; k++) {
                const ex = batchExams[k];
                const rp = reports[ex.id];
                if (!rp || !Array.isArray(rp.subjects)) continue;
                for (let m = 0; m < rp.subjects.length; m++) {
                  const s = rp.subjects[m];
                  if (!s || !s.paperId) continue;
                  const sk = taskKeyOf('checksheet', ex.id, s.paperId);
                  const itemKey = String(ex.id) + '|' + String(s.paperId);
                  if (!skip[sk] && !(cache && cache.checksheets && cache.checksheets[itemKey])) {
                    skip[sk] = 1;
                    detailSkipped += 1;
                  }
                }
              }
              cache = Object.assign({}, cache, { detailSkip: skip });
              await saveCache();
            }
          }
        }

        // 本批一场报告都没拿到（例如插件/接口临时失败）时保留同步前的列表，不能让可用缓存被清空。
        if (ok === 0 && failed > 0 && oldCacheSnapshot) {
          cache = oldCacheSnapshot;
          try { await saveCache(); } catch (e4) {}
          const oldBatch = oldCacheSnapshot.syncBatch || {};
          const oldDone = Array.isArray(oldBatch.done) ? oldBatch.done : [];
          const oldDoneSet = {};
          for (let i = 0; i < oldDone.length; i++) oldDoneSet[String(oldDone[i])] = 1;
          let oldRemaining = 0;
          for (let i = 0; i < list.length; i++) {
            if (!oldDoneSet[String(list[i].id)]) oldRemaining += 1;
          }
          return {
            total: batchExams.length,
            ok: 0,
            failed,
            batchTotal: list.length,
            doneInCycle: oldDone.length,
            remaining: oldRemaining,
            hasMore: oldRemaining > 0,
            homeworks: false,
            details: { total: detailTotal, ok: detailOk, failed: detailFailed, skipped: detailSkipped },
            images: { total: 0, ok: 0, failed: 0, skipped: true },
            syncedAt: oldCacheSnapshot.syncedAt || 0,
          };
        }

        // 在线作业列表随每批顺带刷新，离线时可以直接看。
        let homeworksOk = false;
        try {
          const hw = await client.request('homeworks', {}, 30000);
          if (cache) {
            cache = Object.assign({}, cache, { homeworks: normalizeHomeworks(hw) });
            await saveCache();
          }
          homeworksOk = true;
        } catch (e) {
          // 断连时中止同步，避免后面每个请求都卡超时
          if (isConnectionError(e)) throw e;
          // 作业拉取接口失败不影响成绩同步
        }

        const doneSet = {};
        for (let i = 0; i < doneIds.length; i++) doneSet[doneIds[i]] = 1;
        let remaining = 0;
        for (let i = 0; i < list.length; i++) {
          if (!doneSet[String(list[i].id)]) remaining += 1;
        }
        const syncedAt = Date.now();
        if (cache) {
          cache = Object.assign({}, cache, {
            exams: visibleExams(),
            syncedAt,
            detailsVersion: DETAIL_CACHE_VERSION,
            reports,
            syncBatch: { cycleAt, done: doneIds.slice(), total: list.length },
          });
          await saveCache();
        }
        return {
          total: batchExams.length,
          ok,
          failed,
          batchTotal: list.length,
          doneInCycle: doneIds.length,
          remaining,
          hasMore: remaining > 0,
          homeworks: homeworksOk,
          details: { total: detailTotal, ok: detailOk, failed: detailFailed, skipped: detailSkipped },
          images: { total: 0, ok: 0, failed: 0, skipped: true },
          syncedAt,
        };
      } catch (e) {
        // 还没完成任何一场就断连时恢复同步前的缓存，避免把原有离线列表清空。
        if (completedInRun === 0 && oldCacheSnapshot) cache = oldCacheSnapshot;
        if (cache) {
          try {
            await saveCache();
          } catch (e3) {
            // 忽略保存失败，保留原始错误
          }
        }
        throw connectionAwareError(e, '当前离线，暂不能同步；连接手机后再试');
      } finally {
        patchState({ syncing: false });
        syncPromise = null;
      }
    })();
    return syncPromise;
  }

  /**
   * 考试列表：
   *   - 不传 force：直接从缓存读（秒开，离线可用）；
   *   - force=true：向插件要最新列表并更新缓存；失败时有缓存则退回缓存。
   */
  async function getExams(force) {
    if (state.mode === 'guest') return [];
    if (state.mode === 'demo') {
      return DEMO_EXAMS.map((item) => Object.assign({}, item));
    }
    if (!force) return cachedExamList();
    try {
      const res = await client.request('exams', {}, 25000);
      const list = normalizeExamList(res && res.exams).slice(0, MAX_CACHED_EXAMS);
      await applyExamList(list);
      if (!state.pluginOnline) patchState({ pluginOnline: true });
      return cachedExamList();
    } catch (e) {
      const c = cachedExamList();
      if (c.length) return c;
      throw connectionAwareError(e, '当前离线，还没有缓存考试列表；连接手机同步一次即可');
    }
  }

  /** 取缓存里的报告（已装饰为可展示格式）；没有返回 null */
  function getCachedReport(examId) {
    if (!cache || !cache.reports) return null;
    const rep = cache.reports[String(examId)];
    return rep ? decorateReport(rep) : null;
  }

  /**
   * 考试报告：
   *   - force 不传且有缓存 → 直接返回缓存；
   *   - 否则向插件请求；成功写入缓存，失败时有缓存则退回缓存。
   */
  async function getReport(examId, force) {
    if (state.mode === 'guest') throw new Error('请先登录学生账户');
    if (state.mode === 'demo') {
      const demo = DEMO_REPORTS[examId];
      if (!demo) throw new Error('没有找到这场考试的学情报告');
      return decorateReport(normalizeReport(demo, { id: examId }));
    }
    const id = String(examId);
    const rawCached = cache && cache.reports ? cache.reports[id] : null;
    if (!force && rawCached) return decorateReport(rawCached);
    try {
      const exam = findCachedExam(id);
      const payload = { examId: id };
      if (exam) {
        payload.examName = exam.name;
        payload.date = exam.date;
      }
      const res = await client.request('report', payload);
      if (!res || !res.report) throw new Error('没有找到这场考试的学情报告');
      const rep = normalizeReport(res.report, exam || { id, name: payload.examName, date: payload.date });
      if (cache) {
        const reports = Object.assign({}, cache.reports || {});
        reports[id] = rep;
        cache = Object.assign({}, cache, { reports });
        await saveCache();
      }
      return decorateReport(rep);
    } catch (e) {
      if (rawCached) return decorateReport(rawCached);
      throw connectionAwareError(e, '当前离线，这场考试的报告还没缓存；连接手机同步一次即可');
    }
  }

  /**
   * 离线趋势：每科各自和「更早的、同科且同满分的上一场考试」比较
   * （22/60 不会去和 62/100 直接相减）；
   * 总分只有在更早的考试与当前考试科目完全一致、总分满分一致时才比较，
   * 避免拿 6 科总分去和单科周测比。
   * 没有任何可比数据时返回 null。
   * （demo 模式也用内置的 4 场演示考试计算，方便在模拟器里看效果）
   */
  function getTrend(examId) {
    const id = String(examId);
    if (state.mode === 'demo') {
      return buildTrend(DEMO_EXAMS, id, (eid) => DEMO_REPORTS[eid] || null);
    }
    if (state.mode !== 'online') return null;
    if (!cache || !Array.isArray(cache.exams) || !cache.reports) return null;
    return buildTrend(cache.exams, id, (eid) => cache.reports[eid] || null);
  }

  function subjectSetKey(raw) {
    const subs = Array.isArray(raw && raw.subjects) ? raw.subjects : [];
    const names = [];
    for (let i = 0; i < subs.length; i++) {
      const s = subs[i];
      if (s && s.name) names.push(String(s.name));
    }
    names.sort();
    return names.join('|');
  }

  // 满分相同（或双方都没有满分信息）才允许直接相减分数，
  // 避免 22/60 去和 62/100 比出 -40 这种跨分制的假差值。
  function fullCompatible(a, b) {
    const fa = numOrNull(a);
    const fb = numOrNull(b);
    if (fa === null || fb === null) return true;
    return Math.abs(fa - fb) < 0.01;
  }

  function buildTrend(exams, id, getRawReport) {
    let idx = -1;
    for (let i = 0; i < exams.length; i++) {
      if (String(exams[i].id) === id) {
        idx = i;
        break;
      }
    }
    if (idx < 0) return null;
    const cur = getRawReport(id);
    if (!cur) return null;
    const curSubs = Array.isArray(cur.subjects) ? cur.subjects : [];
    const trend = {
      prevName: '',
      prevDate: '',
      totalDelta: null,
      bestSub: null,
      worstSub: null,
      subjectDeltas: {},
      subCount: 0,
    };
    let singlePrevExam = null;

    // 1) 每科单独往上找：最近的、同科、同满分且有有效分数的一场考试
    for (let i = 0; i < curSubs.length; i++) {
      const s = curSubs[i];
      if (!s || !s.name) continue;
      const a = numOrNull(s.score);
      if (a === null) continue;
      for (let j = idx + 1; j < exams.length; j++) {
        const older = getRawReport(String(exams[j].id));
        if (!older) continue;
        const olderSubs = Array.isArray(older.subjects) ? older.subjects : [];
        let matchScore = null;
        for (let k = 0; k < olderSubs.length; k++) {
          const os = olderSubs[k];
          if (os && os.name === s.name && fullCompatible(s.standardScore, os.standardScore)) {
            const v = numOrNull(os.score);
            if (v !== null) {
              matchScore = v;
              break;
            }
          }
        }
        if (matchScore === null) continue;
        const d = Math.round((a - matchScore) * 10) / 10;
        trend.subCount += 1;
        trend.subjectDeltas[s.name] = d;
        if (!trend.bestSub || d > trend.bestSub.delta) trend.bestSub = { name: s.name, delta: d };
        if (!trend.worstSub || d < trend.worstSub.delta) trend.worstSub = { name: s.name, delta: d };
        // 单科考试：该科找到的上一场同科考试就是本次唯一基线
        if (curSubs.length === 1) {
          singlePrevExam = older;
          if (!trend.prevName) {
            trend.prevName = exams[j].name || '上次考试';
            trend.prevDate = exams[j].date || '';
          }
        }
        break;
      }
    }

    // 2) 总分：只和上一场「科目集合完全相同、且总分满分相同」的考试比；
    //    单科考试只沿用第 1 步找到的同一场基线，绝不另找一场导致总分与单科基线打架。
    const curKey = subjectSetKey(cur);
    if (curKey) {
      if (curSubs.length === 1) {
        const older = singlePrevExam;
        if (older && subjectSetKey(older) === curKey && fullCompatible(cur.standardScore, older.standardScore)) {
          const curTotal = numOrNull(cur.totalScore);
          const prevTotal = numOrNull(older.totalScore);
          if (curTotal !== null && prevTotal !== null) {
            trend.totalDelta = Math.round((curTotal - prevTotal) * 10) / 10;
          }
        }
      } else {
        for (let j = idx + 1; j < exams.length; j++) {
          const older = getRawReport(String(exams[j].id));
          if (!older) continue;
          if (subjectSetKey(older) !== curKey) continue;
          if (!fullCompatible(cur.standardScore, older.standardScore)) continue;
          trend.prevName = exams[j].name || '上次考试';
          trend.prevDate = exams[j].date || '';
          const curTotal = numOrNull(cur.totalScore);
          const prevTotal = numOrNull(older.totalScore);
          if (curTotal !== null && prevTotal !== null) {
            trend.totalDelta = Math.round((curTotal - prevTotal) * 10) / 10;
          }
          break;
        }
      }
    }
    return trend;
  }

  /**
   * 确保某科有试卷 ID（paperId）：
   *   - 旧缓存里没有 paperId 时，先走插件 papers（getExamData）补取；
   *   - 老版本插件不支持 papers 时，退回强制刷新整场报告。
   * 成功后会同时写回内存里的 subject 对象和离线报告缓存。
   */
  async function ensureSubjectPaper(examId, subject) {
    const id = String(examId || '');
    const sub = subject || {};
    if (sub.paperId) return String(sub.paperId);
    if (state.mode === 'demo') {
      const demo = DEMO_REPORTS[id];
      if (!demo) return '';
      const list = Array.isArray(demo.subjects) ? demo.subjects : [];
      const hit = list.find((s) => s && s.name === sub.name);
      if (hit) {
        const demoPid = 'demo-' + id + '-' + String(hit.name);
        sub.paperId = demoPid;
        return demoPid;
      }
      return '';
    }
    if (state.mode === 'guest') throw new Error('请先登录学生账户');
    if (!state.pluginOnline) return '';

    const name = sub.name ? String(sub.name) : '';
    const code = sub.subjectCode ? String(sub.subjectCode) : '';

    // 1) 新插件：直接按考试查询各科 topicSetId
    try {
      const res = await client.request('papers', { examId: id }, 20000);
      const list = res && Array.isArray(res.subjects) ? res.subjects : [];
      let hit = null;
      for (let i = 0; i < list.length; i++) {
        const p = list[i] || {};
        if (code && String(p.subjectCode || '') === code) {
          hit = p;
          break;
        }
      }
      if (!hit && name) {
        for (let i = 0; i < list.length; i++) {
          const p = list[i] || {};
          if (String(p.name || p.subjectName || '') === name) {
            hit = p;
            break;
          }
        }
      }
      if (hit && hit.paperId) {
        const pid = String(hit.paperId);
        sub.paperId = pid;
        if (!sub.subjectCode && (hit.subjectCode || hit.subjectCode === 0)) {
          sub.subjectCode = String(hit.subjectCode);
        }
        if (cache && cache.reports && cache.reports[id]) {
          const rep = cache.reports[id];
          const subs = Array.isArray(rep.subjects) ? rep.subjects : [];
          let touched = false;
          const nextSubs = subs.map((s) => {
            if (!s) return s;
            const same = s === sub || (code && s.subjectCode && String(s.subjectCode) === code) || (name && s.name === name);
            if (same && !s.paperId) {
              touched = true;
              return Object.assign({}, s, { paperId: pid, subjectCode: s.subjectCode || sub.subjectCode || '' });
            }
            return s;
          });
          if (touched) {
            cache = Object.assign({}, cache, {
              reports: Object.assign({}, cache.reports, {
                [id]: Object.assign({}, rep, { subjects: nextSubs }),
              }),
            });
            await saveCache();
          }
        }
        return pid;
      }
    } catch (e) {
      // 插件版本较旧 / 接口偶发失败，继续走整场报告刷新兜底
    }

    // 2) 兜底：强制刷新整场报告，看新返回里是否带上了 paperId
    try {
      const fresh = await getReport(id, true);
      const subs = fresh && Array.isArray(fresh.subjects) ? fresh.subjects : [];
      let hit = null;
      if (code) {
        hit = subs.find((s) => s && s.subjectCode && String(s.subjectCode) === code) || null;
      }
      if (!hit && name) hit = subs.find((s) => s && s.name === name) || null;
      if (hit && hit.paperId) {
        sub.paperId = String(hit.paperId);
        return sub.paperId;
      }
    } catch (e2) {
      // 离线或接口失败时保持空，由页面提示
    }
    return '';
  }

  function getCachedChecksheet(examId, paperId) {
    if (!cache || !cache.checksheets) return null;
    const key = String(examId) + '|' + String(paperId);
    return cache.checksheets[key] || null;
  }

  async function getChecksheet(examId, paperId, meta, force, deferSave) {
    const id = String(examId || '');
    let pid = String(paperId || '');
    const m = meta || {};
    if (state.mode === 'guest') throw new Error('请先登录学生账户');
    if (state.mode === 'demo') {
      return normalizeChecksheet(getDemoChecksheet(id, m.subjectName), {
        examId: id,
        paperId: pid,
        subjectName: m.subjectName,
        examName: m.examName,
      });
    }
    if (!pid) {
      pid = await ensureSubjectPaper(id, {
        name: m.subjectName || '',
        subjectCode: m.subjectCode || '',
        paperId: '',
      });
    }
    if (!pid) throw new Error('缺少试卷信息，请先回到首页同步这场考试的报告');
    const key = id + '|' + pid;
    const rawCached = cache && cache.checksheets ? cache.checksheets[key] : null;
    if (!force && rawCached) return rawCached;
    try {
      const res = await client.request(
        'checksheet',
        {
          examId: id,
          paperId: pid,
          subjectName: m.subjectName || '',
          examName: m.examName || '',
        },
        25000
      );
      const sheet = normalizeChecksheet(res, {
        examId: id,
        paperId: pid,
        subjectName: m.subjectName,
        examName: m.examName,
      });
      if (cache) {
        const checksheets = addLimitedDetail(cache.checksheets, key, sheet);
        cache = Object.assign({}, cache, { checksheets });
        if (!deferSave) await saveCache();
      }
      return sheet;
    } catch (e) {
      throw connectionAwareError(e, '当前离线，这科的小题分还没缓存；连接手机同步一次即可离线查看');
    }
  }

  function getCachedErrorbook(examId, paperId) {
    if (!cache || !cache.errorbooks) return null;
    const key = String(examId) + '|' + String(paperId);
    return cache.errorbooks[key] || null;
  }

  async function getErrorbook(examId, paperId, meta, force, deferSave) {
    const id = String(examId || '');
    let pid = String(paperId || '');
    const m = meta || {};
    if (state.mode === 'guest') throw new Error('请先登录学生账户');
    if (state.mode === 'demo') {
      return normalizeErrorbook(getDemoErrorbook(), {
        examId: id,
        paperId: pid,
        subjectName: m.subjectName,
        examName: m.examName,
      });
    }
    if (!pid) {
      pid = await ensureSubjectPaper(id, {
        name: m.subjectName || '',
        subjectCode: m.subjectCode || '',
        paperId: '',
      });
    }
    if (!pid) throw new Error('缺少试卷信息，请先回到首页同步这场考试的报告');
    const key = id + '|' + pid;
    const rawCached = cache && cache.errorbooks ? cache.errorbooks[key] : null;
    if (!force && rawCached) return rawCached;
    try {
      const res = await client.request(
        'errorbook',
        {
          examId: id,
          paperId: pid,
          subjectName: m.subjectName || '',
          examName: m.examName || '',
        },
        25000
      );
      const book = normalizeErrorbook(res, {
        examId: id,
        paperId: pid,
        subjectName: m.subjectName,
        examName: m.examName,
      });
      if (cache) {
        const errorbooks = addLimitedDetail(cache.errorbooks, key, book);
        cache = Object.assign({}, cache, { errorbooks });
        if (!deferSave) await saveCache();
      }
      return book;
    } catch (e) {
      throw connectionAwareError(e, '当前离线，这科错题还没缓存；连接手机同步一次即可离线查看');
    }
  }

  function getCachedHomeworks() {
    if (!cache || !cache.homeworks) return null;
    return cache.homeworks;
  }

  async function getHomeworks(force) {
    if (state.mode === 'guest') throw new Error('请先登录学生账户');
    if (state.mode === 'demo') return normalizeHomeworks(getDemoHomeworks());
    const rawCached = cache && cache.homeworks ? cache.homeworks : null;
    if (!force && rawCached) return rawCached;
    try {
      const res = await client.request('homeworks', {}, 30000);
      const data = normalizeHomeworks(res);
      if (cache) {
        cache = Object.assign({}, cache, { homeworks: data });
        await saveCache();
      }
      return data;
    } catch (e) {
      throw connectionAwareError(e, '当前离线，作业列表还没缓存；连接手机同步一次即可离线查看');
    }
  }

  function isConnectionError(err) {
    const msg = String((err && err.message) || err || '');
    return /连接|蓝牙|未就绪|无响应|Interconnect|断开|未连接/i.test(msg);
  }

  // 离线时若缓存缺失，不把「蓝牙未就绪」这类底层报错直接甩给用户。
  function connectionAwareError(err, friendlyMessage) {
    if (isConnectionError(err)) return new Error(friendlyMessage);
    return err;
  }

  return {
    init,
    subscribe,
    getState,
    refreshFromPlugin,
    loginDemo,
    logout,
    needsSync,
    syncAll,
    getExams,
    getCachedReport,
    getReport,
    getTrend,
    ensureSubjectPaper,
    getCachedChecksheet,
    getChecksheet,
    getCachedErrorbook,
    getErrorbook,
    getCachedHomeworks,
    getHomeworks,
  };
}