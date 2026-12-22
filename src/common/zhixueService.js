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
 *   - 「同步全部成绩」一次把所有考试报告下载并落盘（按考试 id 去重，最多 20 场）。
 */

import storage from '@system.storage';
import { createZhixueClient } from './zhixueClient.js';
import { DEMO_STUDENT, DEMO_EXAMS, DEMO_REPORTS, getSubjectColor } from './mockData.js';

const STORAGE_KEY = 'wrist_zhixue_session_v1';
const CACHE_KEY = 'wrist_zhixue_cache_v1';
const CACHE_VERSION = 1;
const MAX_CACHED_EXAMS = 20;
const SYNC_STALE_MS = 30 * 60 * 1000;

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
  const subjRaw = Array.isArray(src.subjects) ? src.subjects : [];
  const subjects = [];
  for (let i = 0; i < subjRaw.length; i++) {
    const s = subjRaw[i];
    if (!s || !s.name) continue;
    subjects.push({
      name: String(s.name),
      score: numOrNull(s.score),
      standardScore: numOrNull(s.standardScore),
      grade: s.grade ? String(s.grade) : '',
    });
  }
  const cRank = typeof src.classRank === 'number' && isFinite(src.classRank) ? src.classRank : 0;
  const gRank = typeof src.gradeRank === 'number' && isFinite(src.gradeRank) ? src.gradeRank : 0;
  return {
    examId: String(src.examId || fb.id || ''),
    examName: String(src.examName || fb.name || ''),
    date: String(src.date || fb.date || ''),
    totalScore: numOrNull(src.totalScore),
    standardScore: numOrNull(src.standardScore),
    classRank: cRank,
    gradeRank: gRank,
    subjects,
  };
}

function decorateReport(report) {
  const src = report || {};
  const subjects = (src.subjects || []).map((item) => ({
    name: item.name,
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
    classRank: typeof src.classRank === 'number' ? src.classRank : 0,
    gradeRank: typeof src.gradeRank === 'number' ? src.gradeRank : 0,
    subjects,
  };
}

/** 考试名缩写：去掉学年前缀，过长时取结尾 */
export function shortExamName(name) {
  let text = String(name || '').trim();
  text = text.replace(/^\d{4}\s*[-–—~至]\s*\d{4}\s*学年/, '');
  if (text.length > 12) text = text.slice(text.length - 12);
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

  function saveCache() {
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
    const oldReports = cache && cache.reports ? cache.reports : {};
    const reports = {};
    for (let i = 0; i < list.length; i++) {
      const id = list[i].id;
      if (oldReports[id]) reports[id] = oldReports[id];
    }
    cache = {
      v: CACHE_VERSION,
      account: accountKey(state.student),
      syncedAt: (cache && cache.syncedAt) || 0,
      examsAt: Date.now(),
      exams: list,
      reports,
    };
    await saveCache();
  }

  function init() {
    if (!initPromise) {
      initPromise = loadSession()
        .then(() => loadCache())
        .then(() => {
          notify();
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

  function getState() {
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
    };
  }

  /**
   * 向 AstroBox 插件查询登录状态：
   *   - 插件在线且已导入 Cookie → 切到 online（用插件返回的学生信息刷新账户卡片）
   *   - 插件在线但未导入 Cookie → 若本地还留着旧的 online 缓存就退回 guest 并清掉缓存
   *   - 插件离线 → 不改模式，只把 pluginOnline 置为 false（离线照常看缓存）
   * 返回 { online, loggedIn, student }
   */
  async function refreshFromPlugin() {
    const pong = await client.ping();
    if (!pong) {
      if (state.pluginOnline) patchState({ pluginOnline: false });
      return { online: false, loggedIn: state.mode === 'online', student: state.student };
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
      return { online: true, loggedIn: true, student };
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
    return { online: true, loggedIn: false, student: null };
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
    state = Object.assign({}, state, { mode: 'guest', student: null, loginName: '' });
    await saveSession();
    notify();
  }

  /** 是否需要自动同步：从未同步过，或距上次同步超过 30 分钟 */
  function needsSync() {
    if (state.mode !== 'online') return false;
    if (!cache || !cache.syncedAt) return true;
    return Date.now() - cache.syncedAt > SYNC_STALE_MS;
  }

  /**
   * 同步全部成绩：拉考试列表，再逐场拉报告并落盘。
   * 进度通过 state.syncing / syncDone / syncTotal 暴露，页面 subscribe 即可更新。
   * 返回 { total, ok, failed, syncedAt }
   */
  function syncAll() {
    if (syncPromise) return syncPromise;
    if (state.mode !== 'online') return Promise.reject(new Error('请先登录学生账户'));
    syncPromise = (async () => {
      patchState({ syncing: true, syncDone: 0, syncTotal: 0 });
      try {
        const res = await client.request('exams', {}, 25000);
        const list = normalizeExamList(res && res.exams).slice(0, MAX_CACHED_EXAMS);
        const oldReports = cache && cache.reports ? cache.reports : {};
        const reports = {};
        for (let i = 0; i < list.length; i++) {
          const id = list[i].id;
          if (oldReports[id]) reports[id] = oldReports[id];
        }
        cache = {
          v: CACHE_VERSION,
          account: accountKey(state.student),
          syncedAt: (cache && cache.syncedAt) || 0,
          examsAt: Date.now(),
          exams: list,
          reports,
        };
        await saveCache();
        patchState({ pluginOnline: true, syncDone: 0, syncTotal: list.length });
        let ok = 0;
        let failed = 0;
        for (let i = 0; i < list.length; i++) {
          const exam = list[i];
          try {
            const r = await client.request(
              'report',
              { examId: exam.id, examName: exam.name, date: exam.date },
              20000
            );
            if (r && r.report) {
              reports[exam.id] = normalizeReport(r.report, exam);
              ok += 1;
            } else {
              failed += 1;
            }
          } catch (e) {
            failed += 1;
          }
          if (cache) {
            cache = Object.assign({}, cache, { reports });
            await saveCache();
          }
          patchState({ syncDone: i + 1 });
        }
        const syncedAt = Date.now();
        if (cache) {
          cache = Object.assign({}, cache, { syncedAt, reports });
          await saveCache();
        }
        return { total: list.length, ok, failed, syncedAt };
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
      throw e;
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
      throw e;
    }
  }

  /**
   * 离线趋势：与缓存里「上一场（更早一场）考试」比较。
   * 没有上一场或两边报告不全时返回 null。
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

  function buildTrend(exams, id, getRawReport) {
    let idx = -1;
    for (let i = 0; i < exams.length; i++) {
      if (String(exams[i].id) === id) {
        idx = i;
        break;
      }
    }
    if (idx < 0 || idx + 1 >= exams.length) return null;
    const prevExam = exams[idx + 1];
    const cur = getRawReport(id);
    const prev = getRawReport(String(prevExam.id));
    if (!cur || !prev) return null;
    const trend = {
      prevName: prevExam.name || '上次考试',
      prevDate: prevExam.date || '',
      totalDelta: null,
      rankDelta: null,
      gradeRankDelta: null,
      bestSub: null,
      worstSub: null,
      subjectDeltas: {},
      subCount: 0,
    };
    const curTotal = numOrNull(cur.totalScore);
    const prevTotal = numOrNull(prev.totalScore);
    if (curTotal !== null && prevTotal !== null) {
      trend.totalDelta = Math.round((curTotal - prevTotal) * 10) / 10;
    }
    if (numOrNull(cur.classRank) && numOrNull(prev.classRank)) {
      trend.rankDelta = prev.classRank - cur.classRank; // 正数 = 名次前进
    }
    if (numOrNull(cur.gradeRank) && numOrNull(prev.gradeRank)) {
      trend.gradeRankDelta = prev.gradeRank - cur.gradeRank;
    }
    const prevMap = {};
    const prevSubs = Array.isArray(prev.subjects) ? prev.subjects : [];
    for (let i = 0; i < prevSubs.length; i++) {
      const s = prevSubs[i];
      if (s && s.name) prevMap[s.name] = numOrNull(s.score);
    }
    const curSubs = Array.isArray(cur.subjects) ? cur.subjects : [];
    for (let i = 0; i < curSubs.length; i++) {
      const s = curSubs[i];
      if (!s || !s.name) continue;
      const a = numOrNull(s.score);
      const b = prevMap[s.name];
      if (a === null || typeof b !== 'number') continue;
      const d = Math.round((a - b) * 10) / 10;
      trend.subCount += 1;
      trend.subjectDeltas[s.name] = d;
      if (!trend.bestSub || d > trend.bestSub.delta) trend.bestSub = { name: s.name, delta: d };
      if (!trend.worstSub || d < trend.worstSub.delta) trend.worstSub = { name: s.name, delta: d };
    }
    return trend;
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
  };
}