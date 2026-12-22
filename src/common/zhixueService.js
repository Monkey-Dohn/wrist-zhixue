/**
 * 腕上智学网 · 数据服务
 *
 * 三种模式：
 *   guest  —— 未登录（学生账户显示「未登录」）
 *   demo   —— 演示数据（内置的虚构学生与考试，可在模拟器 / 未装插件时体验）
 *   online —— 已通过 AstroBox 插件「腕上智学网助手」登录真实智学网账号
 *
 * 在线模式的登录在电脑端完成：在 AstroBox 打开「腕上智学网助手」，
 * 用浏览器登录智学网后把 Cookie 导入插件；手环端只负责向插件要数据。
 *
 * 只保留「学情报告」相关数据：考试列表 -> 考试报告（总分、各科成绩）。
 */

import storage from '@system.storage';
import { createZhixueClient } from './zhixueClient.js';
import { DEMO_STUDENT, DEMO_EXAMS, DEMO_REPORTS, getSubjectColor } from './mockData.js';

const STORAGE_KEY = 'wrist_zhixue_session_v1';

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

function scoreOrDash(value) {
  return typeof value === 'number' && isFinite(value) ? value : '--';
}

function decorateReport(report) {
  const subjects = (report.subjects || []).map((item) => ({
    name: item.name,
    score: scoreOrDash(item.score),
    standardScore: scoreOrDash(item.standardScore),
    color: getSubjectColor(item.name),
    grade: item.grade || '',
  }));
  return {
    examId: report.examId || '',
    examName: report.examName || '',
    date: report.date || '',
    totalScore: typeof report.totalScore === 'number' ? report.totalScore : null,
    standardScore: typeof report.standardScore === 'number' ? report.standardScore : null,
    classRank: typeof report.classRank === 'number' ? report.classRank : 0,
    gradeRank: typeof report.gradeRank === 'number' ? report.gradeRank : 0,
    subjects,
  };
}

export function createZhixueService() {
  const client = createZhixueClient();
  const listeners = [];
  let state = {
    mode: 'guest',
    student: null,
    loginName: '',
    pluginOnline: false,
  };
  let cachedExams = null;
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

  function init() {
    if (!initPromise) {
      initPromise = loadSession().then(() => {
        notify();
        // 后台探测一下 AstroBox 插件是否在线，不阻塞首屏
        refreshFromPlugin();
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
    };
  }

  /**
   * 向 AstroBox 插件查询登录状态：
   *   - 插件在线且已导入 Cookie → 切到 online（用插件返回的学生信息刷新账户卡片）
   *   - 插件在线但未导入 Cookie → 若本地还留着旧的 online 缓存就退回 guest
   *   - 插件离线 → 不改模式，只把 pluginOnline 置为 false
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
      const changed =
        state.mode !== 'online' ||
        !state.student ||
        state.student.name !== student.name ||
        state.student.clazz !== student.clazz ||
        state.student.school !== student.school;
      cachedExams = null;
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
        cachedExams = null;
        state = Object.assign({}, state, { mode: 'guest', student: null, loginName: '' });
        await saveSession();
        notify();
      } else if (!state.pluginOnline) {
        patchState({ pluginOnline: true });
      }
    }
    return { online: true, loggedIn: false, student: null };
  }

  function checkPlugin() {
    return refreshFromPlugin().then((res) => Boolean(res && res.online));
  }

  async function loginDemo() {
    cachedExams = null;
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
    cachedExams = null;
    state = Object.assign({}, state, { mode: 'guest', student: null, loginName: '' });
    await saveSession();
    notify();
  }

  async function getExams(force) {
    if (state.mode === 'guest') return [];
    if (state.mode === 'demo') {
      return DEMO_EXAMS.map((item) => Object.assign({}, item));
    }
    if (cachedExams && !force) return cachedExams;
    const res = await client.request('exams', {});
    const list = (res && res.exams) || [];
    cachedExams = list.map((item) => ({
      id: String(item.id),
      name: item.name || '未命名考试',
      date: item.date || '',
      status: item.status || '',
      isFinal: Boolean(item.isFinal),
    }));
    return cachedExams;
  }

  async function getReport(examId) {
    if (state.mode === 'guest') throw new Error('请先登录学生账户');
    if (state.mode === 'demo') {
      const demo = DEMO_REPORTS[examId];
      if (!demo) throw new Error('没有找到这场考试的学情报告');
      return decorateReport(demo);
    }
    const payload = { examId: String(examId) };
    if (cachedExams) {
      const hit = cachedExams.filter((x) => x.id === String(examId))[0];
      if (hit) {
        payload.examName = hit.name;
        payload.date = hit.date;
      }
    }
    const res = await client.request('report', payload);
    if (!res || !res.report) throw new Error('没有找到这场考试的学情报告');
    return decorateReport(res.report);
  }

  return {
    init,
    subscribe,
    getState,
    refreshFromPlugin,
    checkPlugin,
    loginDemo,
    logout,
    getExams,
    getReport,
  };
}