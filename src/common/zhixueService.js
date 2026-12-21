/**
 * 腕上智学网 · 数据服务
 *
 * 三种模式：
 *   guest  —— 未登录（学生账户显示「未登录」）
 *   demo   —— 演示数据（内置的虚构学生与考试，可在模拟器 / 未装插件时体验）
 *   online —— 已通过 AstroBox 插件「腕上智学网助手」登录真实智学网账号
 *
 * 只保留「学情报告」相关数据：考试列表 -> 考试报告（总分、各科成绩）。
 */

import storage from '@system.storage';
import { createZhixueClient } from './zhixueClient.js';
import { DEMO_STUDENT, DEMO_EXAMS, DEMO_REPORTS, getSubjectColor } from './mockData.js';

const STORAGE_KEY = 'wrist_zhixue_session_v1';

function decorateReport(report) {
  const subjects = (report.subjects || []).map((item) => ({
    name: item.name,
    score: item.score,
    standardScore: item.standardScore,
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
              if (data && data.mode === 'online' && data.student) {
                state = Object.assign({}, state, {
                  mode: 'online',
                  student: data.student,
                  loginName: data.loginName || '',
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
      storage.set({
        key: STORAGE_KEY,
        value: JSON.stringify(data),
        complete: () => resolve(),
      });
    });
  }

  function init() {
    if (!initPromise) {
      initPromise = loadSession().then(() => {
        notify();
        // 后台探测一下 AstroBox 插件是否在线，不阻塞首屏
        checkPlugin();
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

  function checkPlugin() {
    return client.ping().then((ok) => {
      if (ok !== state.pluginOnline) patchState({ pluginOnline: ok });
      return ok;
    });
  }

  async function login(loginName, password) {
    const name = String(loginName || '').trim();
    if (!name) throw new Error('请输入智学网学生账号');
    if (!password) throw new Error('请输入密码');
    const online = await client.ping();
    if (!online) {
      throw new Error('未连接 AstroBox 插件「腕上智学网助手」');
    }
    const res = await client.request('login', { loginName: name, password });
    if (!res || !res.student) {
      throw new Error('登录失败，请检查账号或密码');
    }
    cachedExams = null;
    state = Object.assign({}, state, {
      mode: 'online',
      student: res.student,
      loginName: name,
      pluginOnline: true,
    });
    await saveSession();
    notify();
    return res.student;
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
      id: item.id,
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
    const res = await client.request('report', { examId });
    if (!res || !res.report) throw new Error('没有找到这场考试的学情报告');
    return decorateReport(res.report);
  }

  return {
    init,
    subscribe,
    getState,
    checkPlugin,
    login,
    loginDemo,
    logout,
    getExams,
    getReport,
  };
}