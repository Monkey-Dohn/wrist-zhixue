/**
 * 腕上智学网 · 通信客户端
 *
 * 小米手环（Vela 设备）不支持 @system.fetch 直接联网，
 * 因此手环端只负责界面与交互，真正的智学网请求由手机 / 电脑上的
 * AstroBox 插件「腕上智学网助手」代为完成，两者通过 @system.interconnect 通信。
 *
 * 协议（JSON）：
 *   手环 -> 插件：{ v: 1, type: 'request', id, action, payload }
 *   插件 -> 手环：{ v: 1, type: 'response', id, ok, result | error }
 */

import interconnect from '@system.interconnect';

const PROTOCOL_VERSION = 1;
const DEFAULT_TIMEOUT = 15000;

export function createZhixueClient() {
  let conn = null;
  let ready = false;
  let seq = 0;
  const pending = {};
  const statusListeners = [];

  function notify(online) {
    statusListeners.forEach((fn) => {
      try {
        fn(Boolean(online));
      } catch (e) {
        // 忽略单个监听器的异常
      }
    });
  }

  function setReady(value) {
    if (ready === value) return;
    ready = value;
    notify(value);
  }

  function subscribeStatus(fn) {
    if (typeof fn !== 'function') return () => {};
    statusListeners.push(fn);
    return () => {
      const idx = statusListeners.indexOf(fn);
      if (idx >= 0) statusListeners.splice(idx, 1);
    };
  }

  function failAllPending(message) {
    Object.keys(pending).forEach((id) => {
      const task = pending[id];
      delete pending[id];
      if (task.timer) clearTimeout(task.timer);
      task.reject(new Error(message));
    });
  }

  function onMessage(evt) {
    let msg = evt;
    if (msg && typeof msg === 'object' && Object.prototype.hasOwnProperty.call(msg, 'data')) {
      msg = msg.data;
    }
    if (typeof msg === 'string') {
      try {
        msg = JSON.parse(msg);
      } catch (e) {
        return;
      }
    }
    if (!msg || msg.v !== PROTOCOL_VERSION || msg.type !== 'response' || !msg.id) return;
    const task = pending[msg.id];
    if (!task) return;
    delete pending[msg.id];
    if (task.timer) clearTimeout(task.timer);
    if (msg.ok === true) {
      task.resolve(msg.result || {});
    } else {
      task.reject(new Error(String(msg.error || '插件处理失败')));
    }
  }

  function connect() {
    if (conn) return true;
    if (!interconnect || typeof interconnect.instance !== 'function') return false;
    try {
      conn = interconnect.instance();
      conn.onmessage = onMessage;
      conn.onopen = () => setReady(true);
      conn.onclose = () => {
        setReady(false);
        conn = null;
        failAllPending('与 AstroBox 插件的连接已断开');
      };
      conn.onerror = () => {
        ready = false;
      };
      if (typeof conn.getReadyState === 'function') {
        conn.getReadyState({
          success: (res) => {
            if (res && res.status === 1) setReady(true);
          },
          fail: () => {},
        });
      }
      return true;
    } catch (e) {
      conn = null;
      return false;
    }
  }

  function errorText(err, code) {
    if (typeof err === 'string' && err) return err;
    if (err && typeof err === 'object') {
      const msg = err.errMsg || err.message || err.data;
      if (typeof msg === 'string' && msg) return msg;
      if (typeof err.code !== 'undefined') return '错误码 ' + err.code;
    }
    if (typeof code !== 'undefined' && code !== null) return '错误码 ' + code;
    return '未连接手机 AstroBox';
  }

  function request(action, payload, timeoutMs) {
    const wait = typeof timeoutMs === 'number' ? timeoutMs : DEFAULT_TIMEOUT;
    if (!connect()) {
      return Promise.reject(new Error('当前设备不支持 Interconnect'));
    }
    return new Promise((resolve, reject) => {
      const id = 'zzx_' + Date.now() + '_' + (++seq);
      const timer = setTimeout(() => {
        if (pending[id]) {
          delete pending[id];
          reject(new Error('AstroBox 插件无响应，请确认已开启「腕上智学网助手」'));
        }
      }, wait);
      pending[id] = { resolve, reject, timer };
      try {
        conn.send({
          data: {
            v: PROTOCOL_VERSION,
            type: 'request',
            id,
            action,
            payload: payload || {},
          },
          fail: (err, code) => {
            if (pending[id]) {
              clearTimeout(pending[id].timer);
              delete pending[id];
              reject(new Error('蓝牙未就绪：' + errorText(err, code)));
            }
          },
        });
      } catch (e) {
        if (pending[id]) {
          clearTimeout(pending[id].timer);
          delete pending[id];
        }
        reject(e);
      }
    });
  }

  // 返回插件的 ping 响应（{ pong, version, loggedIn, student }）；插件离线 / 超时返回 null
  function ping() {
    return request('ping', {}, 1800)
      .then((res) => {
        const ok = Boolean(res && res.pong);
        setReady(ok);
        return ok ? res : null;
      })
      .catch(() => null);
  }

  return {
    request,
    ping,
    subscribeStatus,
    isConnected() {
      return ready;
    },
  };
}