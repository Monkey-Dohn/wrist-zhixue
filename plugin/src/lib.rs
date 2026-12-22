//! 腕上智学网助手 —— AstroBox 插件（WASM / wasm32-wasip2）
//!
//! 手环（Vela 快应用）没有外网能力，只能通过 @system.interconnect 把请求发给
//! 运行着 AstroBox 的电脑，由本插件用 WASI HTTP 代为访问智学网「学情报告」接口，
//! 再把结果按 JSON 回传给手环。
//!
//! 协议（与 src/common/zhixueClient.js 保持一致）：
//!   手环 -> 插件：{ v: 1, type: "request", id, action, payload }
//!   插件 -> 手环：{ v: 1, type: "response", id, ok, result | error }
//!
//! action 一览：
//!   ping    -> { pong: true, plugin, version, loggedIn, student }
//!   status  -> { loggedIn, student }
//!   login   -> payload { cookie }  -> { student: { name, school, clazz, grade, code, loginName } }
//!   logout  -> {}
//!   exams   -> {}                  -> { exams: [ { id, name, date, status, isFinal } ], student }
//!   report  -> { examId, examName?, date? }
//!              -> { report: { examId, examName, date, totalScore, standardScore,
//!                             classRank, gradeRank,
//!                             subjects: [ { name, score, standardScore, grade } ] } }
//!
//! 登录方式：智学网学生端的账号密码登录走 open.changyan.com 的 SSO + 极验验证码，
//! 无法在无浏览器的 WASI 插件里完成。因此在线模式采用「浏览器 Cookie」：
//! 在插件控制台（AstroBox 里的「腕上智学网助手」页面）点「打开智学网登录」，
//! 在浏览器里登录后把 Cookie 粘贴 / 从剪贴板读入，插件校验通过后即保持在线态。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use astrobox_ng_wit::astrobox::psys_host::interconnect;
use astrobox_ng_wit::astrobox::psys_host::register;
use astrobox_ng_wit::astrobox::psys_host::ui_v3::{self, Element, ElementType, Event, FlexDirection};
use astrobox_ng_wit::astrobox::psys_host::{clipboard, device, dialog, thirdpartyapp, timer};
use astrobox_ng_wit::export;
use astrobox_ng_wit::exports::astrobox::psys_plugin::event_v3::{EventType, Guest as EventGuest};
use astrobox_ng_wit::exports::astrobox::psys_plugin::lifecycle::Guest as LifecycleGuest;
use md5::{Digest, Md5};
use serde::Deserialize;
use serde_json::{Value, json};
use waki::{Client as HttpClient, Method as HttpMethod};

/// 手环端快应用的包名（与 src/manifest.json 的 package 一致）
const PACKAGE_NAME: &str = "com.wrist.zhixue";
const PROTOCOL_VERSION: u64 = 1;
const PLUGIN_VERSION: &str = "0.2.0";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// 智学网 Web 端固定的盐值：authtoken = md5(guid + timestamp + SALT)
const AUTH_SALT: &str = "iflytek!@#123student";
const ZHIXUE_ORIGIN: &str = "https://www.zhixue.com";
const ZHIXUE_LOGIN_PAGE: &str = "https://www.zhixue.com/wap_login.html";

// 插件控制台界面里的按钮事件 id
const EVT_COOKIE_INPUT: &str = "zx-cookie-input";
const EVT_CLIPBOARD: &str = "zx-clipboard";
const EVT_IMPORT: &str = "zx-import";
const EVT_LOGOUT: &str = "zx-logout";
const EVT_REFRESH: &str = "zx-refresh";
const EVT_OPEN_LOGIN_PAGE: &str = "zx-open-login";
const EVT_LAUNCH_APP: &str = "zx-launch";

struct Plugin;

#[derive(Default, Deserialize)]
struct UiPayload {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    checked: Option<bool>,
}

#[derive(Clone)]
struct Session {
    cookie: String,
    xtoken: String,
    xtoken_ms: u128,
    student: Value,
}

struct AppState {
    element_id: Option<String>,
    conn_status: String,
    last_action: String,
    handled: u64,
    notice: Option<(bool, String)>,
    cookie_input: String,
    session: Option<Session>,
    selected_device: Option<String>,
    device_count: usize,
    registered_count: usize,
    error: Option<String>,
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

fn state() -> &'static Mutex<AppState> {
    STATE.get_or_init(|| {
        Mutex::new(AppState {
            element_id: None,
            conn_status: "等待手环连接...".into(),
            last_action: "尚无请求".into(),
            handled: 0,
            notice: None,
            cookie_input: String::new(),
            session: None,
            selected_device: None,
            device_count: 0,
            registered_count: 0,
            error: None,
        })
    })
}

fn with_state<R>(f: impl FnOnce(&mut AppState) -> R) -> R {
    let mut guard = match state().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    f(&mut guard)
}

fn set_notice(ok: bool, text: impl Into<String>) {
    let text = text.into();
    with_state(|s| {
        s.notice = Some((ok, text));
        if ok {
            s.error = None;
        }
    });
}

// ---------------------------------------------------------------- 插件控制台界面

fn label(text: impl Into<String>, color: &str, size: u32) -> Element {
    let text = text.into();
    Element::new(ElementType::P, Some(&text))
        .text_color(color)
        .size(size)
}

fn button(text: &str, bg: &str, fg: &str) -> Element {
    Element::new(ElementType::Button, Some(text))
        .bg(bg)
        .text_color(fg)
        .size(13)
        .padding(9)
        .radius(10)
}

fn render_current() {
    let element_id = with_state(|s| s.element_id.clone());
    if let Some(id) = element_id {
        render(&id);
    }
}

fn render(element_id: &str) {
    let (conn_status, last_action, handled, notice, cookie_input, _device_count, registered_count) =
        with_state(|s| {
            (
                s.conn_status.clone(),
                s.last_action.clone(),
                s.handled,
                s.notice.clone(),
                s.cookie_input.clone(),
                s.device_count,
                s.registered_count,
            )
        });
    let session_info = with_state(|s| {
        s.session.as_ref().map(|sess| {
            let st = &sess.student;
            (
                st.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                st.get("school").and_then(Value::as_str).unwrap_or("").to_string(),
                st.get("clazz").and_then(Value::as_str).unwrap_or("").to_string(),
            )
        })
    });

    let header = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(3)
        .child(label("腕上智学网助手", "#0B5B55", 20))
        .child(label(
            "把智学网「学情报告」同步到小米手环上的「腕上智学网」",
            "#4E7378",
            12,
        ));

    let login_line = match &session_info {
        Some((name, school, clazz)) => {
            let mut s = format!("已登录：{name}");
            if !school.is_empty() || !clazz.is_empty() {
                s.push_str(&format!("（{school} · {clazz}）"));
            }
            s
        }
        None => "未登录：在下面导入智学网 Cookie 后即可在线读取".to_string(),
    };

    let status_card = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(4)
        .padding(12)
        .radius(14)
        .bg("#FFFFFF")
        .border(1, "#D3EDE8")
        .width_full()
        .child(label(format!("登录状态：{login_line}"), "#0B8F83", 14))
        .child(label(
            format!("手环通道：{conn_status} · 已注册 {registered_count} 个"),
            "#3F666C",
            12,
        ))
        .child(label(
            format!("手环请求：已处理 {handled} 次，最近一次 {last_action}"),
            "#3F666C",
            12,
        ));

    let tip_text = "使用步骤：① 点「打开智学网登录」，在手机浏览器里登录 zhixue.com；② 回到这里，点「读取剪贴板」或把 Cookie 粘贴到下面输入框；③ 点「导入并登录」。之后手环上重新打开「腕上智学网」即可显示真实学情报告。";

    let input_row = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .gap(8)
        .align_center()
        .width_full()
        .child(
            Element::new(ElementType::Input, None)
                .prop("placeholder", "在这里粘贴智学网 Cookie 或整段 cURL")
                .prop("value", &cookie_input)
                .flex_grow(1.0)
                .padding(10)
                .radius(10)
                .bg("#FFFFFF")
                .border(1, "#BEE9E2")
                .text_color("#12363C")
                .size(13)
                .on(Event::Input, EVT_COOKIE_INPUT),
        )
        .child(button("读取剪贴板", "#E2F8F4", "#0B7F73").on(Event::Click, EVT_CLIPBOARD))
        .child(button("导入并登录", "#05A99A", "#FFFFFF").on(Event::Click, EVT_IMPORT));

    let actions = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(8)
        .width_full()
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .gap(8)
                .align_center()
                .width_full()
                .child(
                    button("打开智学网登录", "#0B8F83", "#FFFFFF")
                        .on(Event::Click, EVT_OPEN_LOGIN_PAGE),
                )
                .child(
                    button("在手环上打开应用", "#E2F8F4", "#0B7F73")
                        .on(Event::Click, EVT_LAUNCH_APP),
                ),
        )
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .gap(8)
                .align_center()
                .width_full()
                .child(
                    button("刷新设备并重新注册", "#E2F8F4", "#0B7F73")
                        .on(Event::Click, EVT_REFRESH),
                )
                .child(button("退出登录", "#FCE9E9", "#B23A3A").on(Event::Click, EVT_LOGOUT)),
        );

    let mut root = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .min_height(260)
        .padding(16)
        .gap(10)
        .bg("#F0FAF8")
        .text_color("#12363C")
        .child(header)
        .child(status_card)
        .child(label("导入智学网 Cookie", "#0B5B55", 15))
        .child(label(tip_text, "#3F666C", 12))
        .child(input_row)
        .child(actions);

    if let Some((ok, text)) = notice {
        root = root.child(
            Element::new(ElementType::Div, Some(&text))
                .padding(10)
                .radius(10)
                .bg(if ok { "#DDF6EA" } else { "#FCE9E9" })
                .text_color(if ok { "#0B8A58" } else { "#B23A3A" })
                .width_full()
                .size(12),
        );
    }
    ui_v3::render(element_id, root);
}

// ---------------------------------------------------------------- interconnect 封包

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_utf8(hex: &str) -> Result<String, String> {
    let t = hex.trim();
    if t.is_empty() || t.len() % 2 != 0 {
        return Err("payloadHex 长度无效".into());
    }
    let bytes = t
        .as_bytes()
        .chunks_exact(2)
        .map(|p| {
            let hi = hex_nibble(p[0]).ok_or("payloadHex 含非法字符")?;
            let lo = hex_nibble(p[1]).ok_or("payloadHex 含非法字符")?;
            Ok((hi << 4) | lo)
        })
        .collect::<Result<Vec<u8>, &str>>()
        .map_err(|_| "payloadHex 解析失败".to_string())?;
    String::from_utf8(bytes).map_err(|_| "payloadHex 非 UTF-8".into())
}

/// AstroBox 送进来的事件 payload 可能是多层信封（addr/pkgName/payloadText/payloadHex...）
fn decode_envelope(payload: &str) -> Result<(Value, Option<String>, Option<String>), String> {
    let outer: Value = serde_json::from_str(payload).map_err(|_| "封包 JSON 无效".to_string())?;
    let addr = outer.get("addr").and_then(Value::as_str).map(str::to_string);
    let pkg = ["pkgName", "packageName", "package"]
        .iter()
        .find_map(|k| outer.get(k).and_then(Value::as_str))
        .map(str::to_string);

    let mut cur = outer;
    for _ in 0..4 {
        if cur.get("v").is_some() && cur.get("type").is_some() {
            return Ok((cur, addr, pkg));
        }
        if let Some(s) = cur.as_str() {
            cur = serde_json::from_str(s).map_err(|_| "内层 JSON 无效".to_string())?;
            continue;
        }
        if let Some(nested) = ["payloadText", "payload", "data"]
            .iter()
            .find_map(|k| cur.get(k).filter(|v| !v.is_null()))
        {
            cur = nested.clone();
            continue;
        }
        if let Some(hex) = cur.get("payloadHex").and_then(Value::as_str) {
            cur = Value::String(decode_hex_utf8(hex)?);
            continue;
        }
        break;
    }
    Err("缺少协议字段".into())
}

async fn send_qaic_with_retry(addr: &str, msg: &str) -> Result<(), String> {
    for attempt in 0..2 {
        if interconnect::send_qaic_message(addr, PACKAGE_NAME, msg)
            .await
            .is_ok()
        {
            return Ok(());
        }
        if attempt == 0 {
            let _ = register::register_interconnect_recv(addr, PACKAGE_NAME).await;
        }
    }
    Err("发送至手环失败".into())
}

// ---------------------------------------------------------------- 通用小工具

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn md5_hex(input: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

static UUID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 生成一个 v4 形态的随机 guid（用于 authguid，不涉及安全用途）
fn pseudo_uuid_v4() -> String {
    let c = UUID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let h = md5_hex(&format!("{}-{}-{}-{}", now_ms(), c, 0x5a17u32, 0x9e37u32));
    let mut s: Vec<char> = h.chars().collect();
    s[12] = '4';
    s[16] = match s[16] {
        '0' | '1' | '2' | '3' => '8',
        '4' | '5' | '6' | '7' => '9',
        '8' | '9' | 'a' | 'b' => 'a',
        _ => 'b',
    };
    let s: String = s.into_iter().collect();
    format!(
        "{}-{}-{}-{}-{}",
        &s[0..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    )
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn json_scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn num_json(f: f64) -> Value {
    let r = (f * 10.0).round() / 10.0;
    if (r.fract()).abs() < 1e-9 {
        json!(r as i64)
    } else {
        json!(r)
    }
}

/// 在任意嵌套的 JSON 里按候选键名递归找第一个字符串
fn find_string(v: &Value, keys: &[&str]) -> Option<String> {
    match v {
        Value::Object(map) => {
            for k in keys {
                if let Some(s) = map.get(*k) {
                    match s {
                        Value::String(t) if !t.is_empty() => return Some(t.clone()),
                        Value::Number(n) => return Some(n.to_string()),
                        _ => {}
                    }
                }
            }
            for (_, child) in map {
                if let Some(found) = find_string(child, keys) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(|c| find_string(c, keys)),
        _ => None,
    }
}

fn find_f64(v: &Value, keys: &[&str]) -> Option<f64> {
    match v {
        Value::Object(map) => {
            for k in keys {
                if let Some(s) = map.get(*k) {
                    match s {
                        Value::Number(n) => {
                            if let Some(f) = n.as_f64() {
                                return Some(f);
                            }
                        }
                        Value::String(t) => {
                            if let Ok(f) = t.trim().parse::<f64>() {
                                return Some(f);
                            }
                        }
                        _ => {}
                    }
                }
            }
            for (_, child) in map {
                if let Some(found) = find_f64(child, keys) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(|c| find_f64(c, keys)),
        _ => None,
    }
}

/// "2026-11-12 09:30:00" -> "2026-11-12"
fn short_date(s: &str) -> String {
    let t = s.trim();
    if let Some(idx) = t.find(' ') {
        return t[..idx].to_string();
    }
    if let Some(idx) = t.find('T') {
        return t[..idx].to_string();
    }
    t.to_string()
}

// ---------------------------------------------------------------- Cookie 清洗

/// 接受以下任意一种输入：
///   - `JSESSIONID=...; loginUserName=...; ...`（浏览器请求头里 Cookie 的整行值）
///   - `Cookie: JSESSIONID=...; ...`
///   - DevTools 「Copy as cURL」得到的整段 curl 命令
/// 统一整理成 `k=v; k=v` 形式，并按智学网网页端的习惯补一个 `uname=base64(loginUserName)`。
fn normalize_cookie(raw: &str) -> Result<String, String> {
    let mut text = raw.trim().to_string();
    if text.is_empty() {
        return Err("请先粘贴智学网 Cookie（或从剪贴板读取）".into());
    }
    let lower = text.to_lowercase();
    if let Some(idx) = lower.rfind("cookie:") {
        let rest = &text[idx + "cookie:".len()..];
        let end = rest
            .find(|c| c == '\n' || c == '\r' || c == '\'' || c == '"')
            .unwrap_or(rest.len());
        text = rest[..end].trim().to_string();
    }

    let mut pairs: Vec<String> = Vec::new();
    for seg in text.split(|c| c == ';' || c == '\n' || c == '\r') {
        let seg = seg.trim().trim_matches(|c| c == '\'' || c == '"').trim();
        if seg.is_empty() {
            continue;
        }
        if let Some(eq) = seg.find('=') {
            let key = seg[..eq].trim();
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                continue;
            }
            pairs.push(format!("{key}={}", seg[eq + 1..].trim()));
        }
    }
    if pairs.is_empty() {
        return Err("没有识别到 Cookie 键值对（应形如 JSESSIONID=...; loginUserName=...）".into());
    }

    let find_val = |name: &str| -> Option<String> {
        pairs.iter().find_map(|p| {
            let mut it = p.splitn(2, '=');
            let k = it.next()?;
            let v = it.next()?;
            if k.eq_ignore_ascii_case(name) {
                Some(v.to_string())
            } else {
                None
            }
        })
    };
    if find_val("uname").is_none() {
        if let Some(lname) = find_val("loginUserName") {
            if !lname.is_empty() {
                pairs.push(format!("uname={}", base64_encode(lname.as_bytes())));
            }
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for p in pairs {
        let key = p
            .splitn(2, '=')
            .next()
            .unwrap_or("")
            .to_lowercase();
        if seen.insert(key) {
            out.push(p);
        }
    }
    Ok(out.join("; "))
}

// ---------------------------------------------------------------- 智学网 HTTP

struct HttpText {
    body: String,
}

fn zhixue_get(path_and_query: &str, session: &Session, with_xtoken: bool) -> Result<HttpText, String> {
    let url = format!("{ZHIXUE_ORIGIN}{path_and_query}");
    let guid = pseudo_uuid_v4();
    let ts = now_ms().to_string();
    let authtoken = md5_hex(&format!("{guid}{ts}{AUTH_SALT}"));

    let mut req = HttpClient::new()
        .request(HttpMethod::Get, &url)
        .connect_timeout(Duration::from_secs(10))
        .header("User-Agent", UA)
        .header("Accept", "application/json, text/plain, */*")
        .header("Referer", "https://www.zhixue.com/")
        .header("Cookie", &session.cookie)
        .header("authbizcode", "0001")
        .header("authguid", &guid)
        .header("authtimestamp", &ts)
        .header("authtoken", &authtoken);
    if with_xtoken && !session.xtoken.is_empty() {
        req = req.header("XToken", &session.xtoken);
    }
    let resp = req.send().map_err(|e| format!("网络请求失败：{e}"))?;
    let status = resp.status_code();
    let bytes = resp.body().map_err(|e| format!("读取响应失败：{e}"))?;
    let body = String::from_utf8_lossy(&bytes).into_owned();
    if status >= 400 {
        return Err(format!("智学网返回 HTTP {status}（Cookie 可能已失效）"));
    }
    Ok(HttpText { body })
}

fn parse_json(body: &str) -> Result<Value, String> {
    serde_json::from_str(body)
        .map_err(|_| "智学网响应不是合法 JSON（Cookie 可能已失效）".to_string())
}

fn error_code(v: &Value) -> i64 {
    v.get("errorCode").and_then(Value::as_i64).unwrap_or(0)
}

/// 把智学网返回的 errorInfo 变成面向手环用户的提示
fn zhixue_error_message(v: &Value, default_msg: &str) -> String {
    let info = v
        .get("errorInfo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let code = error_code(v);
    let looks_unauthed = code == 3002
        || code == 3001
        || code == 401
        || info.contains("登录")
        || info.contains("登录失效");
    if looks_unauthed {
        return format!(
            "智学网登录已失效（{}），请在电脑 AstroBox 的「腕上智学网助手」重新导入 Cookie",
            if info.is_empty() { "未登录" } else { info.as_str() }
        );
    }
    if info.is_empty() {
        default_msg.to_string()
    } else {
        format!("{default_msg}：{info}")
    }
}

/// 取/续 XToken（学生端业务接口都要求 XToken 请求头）
fn ensure_xtoken(session: &mut Session) -> Result<(), String> {
    if !session.xtoken.is_empty() && now_ms().saturating_sub(session.xtoken_ms) < 500_000 {
        return Ok(());
    }
    let r = zhixue_get("/container/app/token/getToken", session, false)?;
    let v = parse_json(&r.body)?;
    let token = v
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if error_code(&v) != 0 || token.is_empty() {
        return Err(zhixue_error_message(
            &v,
            "无法获取智学网访问令牌（Cookie 可能已失效）",
        ));
    }
    session.xtoken = token;
    session.xtoken_ms = now_ms();
    Ok(())
}

/// 学生基本信息：
/// - 学生账号：/container/container/student/account/
/// - 家长账号/新版接口兜底：/zhixuebao/base/common/getUserInfo（返回绑定学生 secUserName）
fn fetch_student(session: &Session) -> Result<Value, String> {
    let r = zhixue_get("/container/container/student/account/", session, false)?;
    let v = parse_json(&r.body)?;
    if error_code(&v) != 0 {
        return Err(zhixue_error_message(&v, "读取智学网学生信息失败"));
    }
    let st = v.get("student").cloned().unwrap_or(Value::Null);
    let name = st
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if name.is_empty() {
        // 家长端账号或接口变更：/container/.../account/ 只返回积分字段，改从 getUserInfo 取绑定学生姓名
        let r2 = zhixue_get("/zhixuebao/base/common/getUserInfo", session, true)?;
        let v2 = parse_json(&r2.body)?;
        if error_code(&v2) != 0 {
            return Err(zhixue_error_message(&v2, "读取智学网账号信息失败"));
        }
        let info = v2.get("result").cloned().unwrap_or(Value::Null);
        let fallback_name = info
            .get("secUserName")
            .or_else(|| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if fallback_name.is_empty() {
            return Err("Cookie 无效或已过期：智学网没有返回学生信息".into());
        }
        let role = info.get("userType").and_then(Value::as_str).unwrap_or("");
        let (school, clazz) = if role.eq_ignore_ascii_case("PARENT") {
            ("智学网".to_string(), "家长账号".to_string())
        } else {
            (String::new(), String::new())
        };
        let code = info
            .get("curChildId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return Ok(json!({
            "name": fallback_name,
            "school": school,
            "clazz": clazz,
            "grade": "",
            "code": code,
            "loginName": "",
        }));
    }
    let school = st
        .pointer("/clazz/division/school/name")
        .and_then(Value::as_str)
        .or_else(|| st.get("schoolName").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let clazz = st
        .pointer("/clazz/name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let grade = st
        .pointer("/clazz/division/grade/name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let code = st.get("code").and_then(Value::as_str).unwrap_or("").to_string();
    let login_name = st
        .get("loginName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if clazz.is_empty() && school.is_empty() && grade.is_empty() {
        return Err("该账号不是学生账号（未绑定班级），腕上智学网目前只支持学生账号".into());
    }
    Ok(json!({
        "name": name,
        "school": school,
        "clazz": clazz,
        "grade": grade,
        "code": code,
        "loginName": login_name,
    }))
}

fn api_login(payload: &Value) -> Result<Value, String> {
    let raw = payload.get("cookie").and_then(Value::as_str).unwrap_or("");
    let cookie = normalize_cookie(raw)?;
    let mut session = Session {
        cookie,
        xtoken: String::new(),
        xtoken_ms: 0,
        student: Value::Null,
    };
    ensure_xtoken(&mut session)?;
    let student = fetch_student(&session)?;
    session.student = student.clone();
    let name = student.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    with_state(|s| {
        s.session = Some(session);
    });
    set_notice(true, format!("已登录智学网：{name}"));
    render_current();
    Ok(json!({ "student": student }))
}

fn api_logout() -> Result<Value, String> {
    with_state(|s| {
        s.session = None;
    });
    set_notice(true, "已退出登录，手环会回到未登录状态");
    render_current();
    Ok(json!({}))
}

fn api_status() -> Result<Value, String> {
    let (logged_in, student) = with_state(|s| match &s.session {
        Some(sess) => (true, sess.student.clone()),
        None => (false, Value::Null),
    });
    Ok(json!({ "loggedIn": logged_in, "student": student }))
}

fn fetch_academic_years(session: &Session) -> Result<Vec<(String, String)>, String> {
    let r = zhixue_get("/zhixuebao/base/common/academicYear", session, true)?;
    let v = parse_json(&r.body)?;
    if error_code(&v) != 0 {
        return Err(zhixue_error_message(&v, "获取智学网学年列表失败"));
    }
    let mut years: Vec<(String, String)> = Vec::new();
    if let Some(arr) = v.get("result").and_then(Value::as_array) {
        for y in arr {
            let begin = y.get("beginTime").map(json_scalar_to_string).unwrap_or_default();
            let end = y.get("endTime").map(json_scalar_to_string).unwrap_or_default();
            if !begin.is_empty() && !end.is_empty() {
                years.push((begin, end));
            }
        }
    }
    if years.is_empty() {
        return Err("智学网没有返回学年信息，请稍后重试".into());
    }
    Ok(years)
}

fn exam_item_to_json(item: &Value) -> Option<Value> {
    let id = item
        .get("examId")
        .or_else(|| item.get("examld"))
        .map(json_scalar_to_string)
        .unwrap_or_default();
    if id.is_empty() {
        return None;
    }
    let name = item
        .get("examName")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| find_string(item, &["name"]))
        .unwrap_or_else(|| "未命名考试".into());
    let raw_date = [
        "examCreateDateTime",
        "examDate",
        "startTime",
        "createTime",
        "examTime",
        "date",
    ]
    .iter()
    .find_map(|k| item.get(*k).map(json_scalar_to_string))
    .unwrap_or_default();
    let date = short_date(&raw_date);
    let status = ["examStatusName", "statusName", "stateName", "statusText"]
        .iter()
        .find_map(|k| item.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let is_final = name.contains("期末")
        || item
            .get("isFinal")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    Some(json!({
        "id": id,
        "name": name,
        "date": date,
        "status": status,
        "isFinal": is_final,
    }))
}

fn api_exams() -> Result<Value, String> {
    let mut session = with_state(|s| s.session.clone()).ok_or_else(|| {
        "尚未登录智学网，请先在电脑 AstroBox 的「腕上智学网助手」里导入 Cookie".to_string()
    })?;
    ensure_xtoken(&mut session)?;
    let years = fetch_academic_years(&session)?;

    let mut exams: Vec<Value> = Vec::new();
    let mut any_ok = false;
    let mut last_err: Option<String> = None;

    'outer: for (begin, end) in years.iter().take(4) {
        for page in 1..=6 {
            let path = format!(
                "/zhixuebao/report/exam/getUserExamList?pageIndex={page}&pageSize=10&startSchoolYear={}&endSchoolYear={}",
                url_encode(begin),
                url_encode(end)
            );
            let r = match zhixue_get(&path, &session, true) {
                Ok(r) => r,
                Err(e) => {
                    last_err = Some(e);
                    break;
                }
            };
            let v = match parse_json(&r.body) {
                Ok(v) => v,
                Err(e) => {
                    last_err = Some(e);
                    break;
                }
            };
            if error_code(&v) != 0 {
                last_err = Some(zhixue_error_message(&v, "获取智学网考试列表失败"));
                break;
            }
            any_ok = true;
            let result = v.get("result").cloned().unwrap_or(Value::Null);
            let list = result
                .get("examList")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for item in &list {
                if let Some(e) = exam_item_to_json(item) {
                    exams.push(e);
                }
                if exams.len() >= 40 {
                    break 'outer;
                }
            }
            let has_next = result
                .get("hasNextPage")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !has_next || list.is_empty() {
                break;
            }
        }
    }

    if !any_ok {
        return Err(last_err.unwrap_or_else(|| "获取智学网考试列表失败，请稍后重试".into()));
    }
    with_state(|s| {
        s.last_action = format!("exams（{} 场）", exams.len());
    });
    let student = with_state(|s| {
        s.session
            .as_ref()
            .map(|sess| sess.student.clone())
            .unwrap_or(Value::Null)
    });
    render_current();
    Ok(json!({ "exams": exams, "student": student }))
}

fn api_report(payload: &Value) -> Result<Value, String> {
    let exam_id = payload
        .get("examId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if exam_id.is_empty() {
        return Err("缺少 examId".into());
    }
    let fallback_name = payload
        .get("examName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let fallback_date = payload
        .get("date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let mut session = with_state(|s| s.session.clone()).ok_or_else(|| {
        "尚未登录智学网，请先在电脑 AstroBox 的「腕上智学网助手」里导入 Cookie".to_string()
    })?;
    ensure_xtoken(&mut session)?;
    let path = format!(
        "/zhixuebao/report/exam/getReportMain?examId={}",
        url_encode(&exam_id)
    );
    let r = zhixue_get(&path, &session, true)?;
    let v = parse_json(&r.body)?;
    if error_code(&v) != 0 {
        return Err(zhixue_error_message(
            &v,
            "智学网未返回这场考试的学情报告（成绩可能还未发布）",
        ));
    }
    let result = v.get("result").cloned().unwrap_or(Value::Null);

    // 各科成绩：result.paperList[]
    let mut subjects: Vec<Value> = Vec::new();
    if let Some(list) = result.get("paperList").and_then(Value::as_array) {
        for item in list {
            let name = item
                .get("subjectName")
                .and_then(Value::as_str)
                .or_else(|| item.get("paperName").and_then(Value::as_str))
                .or_else(|| item.get("name").and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let score = find_f64(item, &["userScore", "score", "getScore", "totalScore"]);
            let full = find_f64(item, &["standardScore", "fullScore", "manfen", "totalFullScore"]);
            let grade = find_string(item, &["grade", "level"]).unwrap_or_default();
            subjects.push(json!({
                "name": name,
                "score": score.map(num_json).unwrap_or(Value::Null),
                "standardScore": full.map(num_json).unwrap_or(Value::Null),
                "grade": grade,
            }));
        }
    }

    // 总分
    let mut total_score: Option<f64> = None;
    let mut standard_score: Option<f64> = None;
    let total_value = result.get("totalScore").cloned().unwrap_or(Value::Null);
    match &total_value {
        Value::Object(_) => {
            total_score = find_f64(&total_value, &["userScore", "score", "totalScore"]);
            standard_score = find_f64(&total_value, &["standardScore", "fullScore", "totalFullScore"]);
            if standard_score.is_none() {
                standard_score = result
                    .get("standardScore")
                    .and_then(|x| x.as_f64());
            }
        }
        Value::Number(n) => total_score = n.as_f64(),
        Value::String(s) => total_score = s.trim().parse::<f64>().ok(),
        _ => {}
    }
    if total_score.is_none() && !subjects.is_empty() {
        let mut sum = 0.0;
        let mut full_sum = 0.0;
        let mut have_full = true;
        for item in &subjects {
            if let Some(f) = item.get("score").and_then(Value::as_f64) {
                sum += f;
            }
            match item.get("standardScore").and_then(Value::as_f64) {
                Some(f) => full_sum += f,
                None => have_full = false,
            }
        }
        total_score = Some(sum);
        if have_full && full_sum > 0.0 {
            standard_score = Some(full_sum);
        }
    }

    // 考试名 / 日期
    let exam_name = [
        result.get("examName").and_then(Value::as_str).map(str::to_string),
        result
            .pointer("/examInfo/examName")
            .and_then(Value::as_str)
            .map(str::to_string),
        find_string(&result, &["examName"]),
        if fallback_name.is_empty() {
            None
        } else {
            Some(fallback_name.clone())
        },
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.trim().is_empty())
    .unwrap_or_else(|| "考试报告".to_string());

    let raw_date = find_string(
        &result,
        &["examCreateDateTime", "examDate", "startTime", "examTime", "createTime"],
    )
    .unwrap_or_default();
    let mut date = short_date(&raw_date);
    if date.is_empty() {
        date = fallback_date;
    }

    // 排名（只有接口直接返回排名时才展示，没有就留空由手环隐藏）
    let class_rank = find_f64(&result, &["classRank", "classRanking", "classOrder"]);
    let grade_rank = find_f64(&result, &["gradeRank", "gradeRanking", "schoolRank", "gradeOrder"]);

    with_state(|s| {
        s.last_action = "report".into();
    });
    render_current();

    Ok(json!({
        "report": {
            "examId": exam_id,
            "examName": exam_name,
            "date": date,
            "totalScore": total_score.map(num_json).unwrap_or(Value::Null),
            "standardScore": standard_score.map(num_json).unwrap_or(Value::Null),
            "classRank": class_rank.map(num_json).unwrap_or(Value::Null),
            "gradeRank": grade_rank.map(num_json).unwrap_or(Value::Null),
            "subjects": subjects,
        }
    }))
}

// ---------------------------------------------------------------- 消息分发

async fn send_response(addr: &str, id: &str, outcome: Result<Value, String>) {
    let resp_json = match outcome {
        Ok(result) => {
            json!({ "v": PROTOCOL_VERSION, "type": "response", "id": id, "ok": true, "result": result })
        }
        Err(err) => {
            json!({ "v": PROTOCOL_VERSION, "type": "response", "id": id, "ok": false, "error": err })
        }
    };
    let _ = send_qaic_with_retry(addr, &resp_json.to_string()).await;
    render_current();
}

async fn process_message(raw: &str) -> Result<(), String> {
    let (msg, env_addr, env_pkg) = decode_envelope(raw)?;
    if let Some(pkg) = env_pkg.as_deref() {
        if pkg != PACKAGE_NAME {
            return Ok(());
        }
    }
    if msg.get("v").and_then(Value::as_u64) != Some(PROTOCOL_VERSION) {
        return Ok(());
    }
    if msg.get("type").and_then(Value::as_str) != Some("request") {
        return Ok(());
    }
    let id = msg
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "请求缺少 id".to_string())?
        .to_string();
    let action = msg.get("action").and_then(Value::as_str).unwrap_or("").to_string();
    let payload = msg.get("payload").cloned().unwrap_or_else(|| json!({}));
    let addr = match env_addr {
        Some(a) => a,
        None => with_state(|s| s.selected_device.clone())
            .ok_or_else(|| "无法确定目标手环地址".to_string())?,
    };

    with_state(|s| {
        s.last_action = action.clone();
        s.handled += 1;
        s.error = None;
    });

    if action == "ping" {
        let (logged_in, student) = with_state(|s| match &s.session {
            Some(sess) => (true, sess.student.clone()),
            None => (false, Value::Null),
        });
        let pong = json!({
            "v": PROTOCOL_VERSION, "type": "response", "id": id, "ok": true,
            "result": {
                "pong": true,
                "plugin": "腕上智学网助手",
                "version": PLUGIN_VERSION,
                "loggedIn": logged_in,
                "student": student,
            }
        })
        .to_string();
        let _ = send_qaic_with_retry(&addr, &pong).await;
        render_current();
        return Ok(());
    }

    let outcome = match action.as_str() {
        "login" => api_login(&payload),
        "logout" => api_logout(),
        "status" => api_status(),
        "exams" => api_exams(),
        "report" => api_report(&payload),
        _ => Err(format!("未知 action：{action}")),
    };
    if let Err(err) = &outcome {
        with_state(|s| s.error = Some(err.clone()));
    }
    send_response(&addr, &id, outcome).await;
    Ok(())
}

// ---------------------------------------------------------------- 设备发现 & 生命周期

async fn refresh_devices(schedule_retry: bool) -> Result<(), String> {
    let devices = device::get_connected_device_list().await;
    let mut reg_count = 0usize;
    for d in &devices {
        if register::register_interconnect_recv(&d.addr, PACKAGE_NAME)
            .await
            .is_ok()
        {
            reg_count += 1;
        }
    }
    let first_addr = devices.first().map(|d| d.addr.clone());
    with_state(|s| {
        if s.selected_device.is_none() {
            s.selected_device = first_addr;
        }
        s.device_count = devices.len();
        s.registered_count = reg_count;
        s.conn_status = if devices.is_empty() {
            "等待手环连接...".into()
        } else if reg_count > 0 {
            format!("已就绪（{reg_count} 台设备）")
        } else {
            "设备已连接，通道注册失败".into()
        };
    });
    render_current();
    if schedule_retry && devices.is_empty() {
        let _ = timer::set_timeout(3_000, "wrist-zhixue-discovery").await;
    }
    Ok(())
}

impl LifecycleGuest for Plugin {
    fn on_load() {
        let _ = state();
        astrobox_ng_wit::spawn(async {
            let _ = refresh_devices(true).await;
        });
    }
}

// ---------------------------------------------------------------- 控制台界面事件

async fn ui_read_clipboard() {
    match clipboard::read_text().await {
        Ok(text) => {
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                set_notice(false, "剪贴板是空的：请先在浏览器里复制 Cookie");
                render_current();
                return;
            }
            with_state(|s| s.cookie_input = trimmed.clone());
            match api_login(&json!({ "cookie": trimmed })) {
                Ok(_) => {}
                Err(e) => {
                    set_notice(false, e);
                    render_current();
                }
            }
        }
        Err(_) => {
            set_notice(false, "读取剪贴板失败：请手动粘贴到输入框后点「导入并登录」");
            render_current();
        }
    }
}

async fn ui_import() {
    let cookie = with_state(|s| s.cookie_input.clone());
    if let Err(e) = api_login(&json!({ "cookie": cookie })) {
        set_notice(false, e);
        render_current();
    }
}

async fn ui_launch_app() {
    let addr = with_state(|s| s.selected_device.clone());
    let Some(addr) = addr else {
        set_notice(false, "没有已连接的手环：请先在 AstroBox 里连接手环");
        render_current();
        return;
    };
    match thirdpartyapp::get_thirdparty_app_list(&addr).await {
        Ok(list) => {
            if let Some(app) = list.iter().find(|a| a.package_name == PACKAGE_NAME) {
                match thirdpartyapp::launch_qa(&addr, app, "pages/index").await {
                    Ok(_) => set_notice(true, "已请求在手环上打开「腕上智学网」"),
                    Err(_) => set_notice(false, "打开失败：请确认手环已解锁并处于表盘界面"),
                }
            } else {
                set_notice(
                    false,
                    "手环上还没有安装「腕上智学网」快应用：请先在 AstroBox 的应用管理里安装 dist/腕上智学网.build.rpk",
                );
            }
        }
        Err(_) => set_notice(false, "读取手环已安装应用失败，请确认手环在线"),
    }
    render_current();
}

async fn handle_ui_event(event_id: &str, payload_raw: &str) {
    let payload: UiPayload = serde_json::from_str(payload_raw).unwrap_or_default();
    match event_id {
        EVT_COOKIE_INPUT => {
            let value = payload.value.unwrap_or_default();
            with_state(|s| s.cookie_input = value);
        }
        EVT_CLIPBOARD => {
            ui_read_clipboard().await;
        }
        EVT_IMPORT => {
            ui_import().await;
        }
        EVT_LOGOUT => {
            let _ = api_logout();
        }
        EVT_REFRESH => {
            match refresh_devices(true).await {
                Ok(_) => {
                    let (n, r) = with_state(|s| (s.device_count, s.registered_count));
                    set_notice(
                        true,
                        format!("已刷新：{n} 台设备在线，已重新注册 {r} 个手环通道"),
                    );
                }
                Err(e) => set_notice(false, e),
            }
            render_current();
        }
        EVT_OPEN_LOGIN_PAGE => {
            dialog::open_url(ZHIXUE_LOGIN_PAGE);
            set_notice(
                true,
                "已在浏览器打开智学网登录页：登录后复制 Cookie 回到这里导入",
            );
            render_current();
        }
        EVT_LAUNCH_APP => {
            ui_launch_app().await;
        }
        _ => {}
    }
}

impl EventGuest for Plugin {
    fn on_event(
        event_type: EventType,
        event_payload: String,
    ) -> astrobox_ng_wit::FutureReader<String> {
        let (writer, reader) = astrobox_ng_wit::wit_future::new::<String>(String::new);
        let res = astrobox_ng_wit::block_on(async move {
            match event_type {
                EventType::InterconnectMessage => process_message(&event_payload).await,
                EventType::DeviceAction => refresh_devices(true).await,
                EventType::Timer => refresh_devices(false).await,
                _ => Ok(()),
            }
        });
        if let Err(err) = res {
            eprintln!("[wrist-zhixue] event error: {err}");
            with_state(|s| s.error = Some(err));
            render_current();
        }
        astrobox_ng_wit::spawn(async move {
            let _ = writer.write(String::new()).await;
        });
        reader
    }

    fn on_ui_event_v3(
        event_id: String,
        _event: Event,
        event_payload: String,
    ) -> astrobox_ng_wit::FutureReader<String> {
        let (writer, reader) = astrobox_ng_wit::wit_future::new::<String>(String::new);
        // 注意：v3 里导出函数返回的 future 一旦 resolve，宿主就不再驱动本插件里
        // 游离的 spawn 任务（实测点击后无任何反应）。所以 UI 事件里的网络等异步
        // 处理必须像官方 BandTotp 插件那样在 block_on 里同步完成后再返回。
        astrobox_ng_wit::block_on(handle_ui_event(&event_id, &event_payload));
        astrobox_ng_wit::spawn(async move {
            let _ = writer.write(String::new()).await;
        });
        reader
    }

    fn on_ui_render(element_id: String) -> astrobox_ng_wit::FutureReader<()> {
        let (writer, reader) = astrobox_ng_wit::wit_future::new::<()>(|| ());
        with_state(|s| s.element_id = Some(element_id));
        render_current();
        let res = astrobox_ng_wit::block_on(refresh_devices(false));
        if let Err(err) = res {
            with_state(|s| s.error = Some(err));
            render_current();
        }
        astrobox_ng_wit::spawn(async move {
            let _ = writer.write(()).await;
        });
        reader
    }

    fn on_card_render(_card_id: String) -> astrobox_ng_wit::FutureReader<()> {
        let (writer, reader) = astrobox_ng_wit::wit_future::new::<()>(|| ());
        astrobox_ng_wit::spawn(async move {
            let _ = writer.write(()).await;
        });
        reader
    }
}

export!(Plugin);