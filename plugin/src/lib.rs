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
//!                             subjects: [ { name, paperId, subjectCode, score, standardScore, grade } ] } }
//!   checksheet -> { examId, paperId, subjectName? } -> { topics, sheetImages, ... }
//!   errorbook  -> { examId, paperId, subjectName? } -> { topics, notice? }
//!   papers     -> { examId } -> { subjects: [ { name, paperId, subjectCode } ] }
//!   homeworks  -> {} -> { pending: [...], completed: [...], fetchedAt }
//!
//! 登录方式：插件控制台直接输入智学网账号密码，通过网页登录接口 + SSO 换到
//! 登录 Cookie 后保持在线态；登录成功后自动读取学生信息，手环同步即可使用。
//! interconnect 的 login 动作仍保留直接传 cookie 的兼容入口。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use astrobox_ng_wit::astrobox::psys_host::interconnect;
use astrobox_ng_wit::astrobox::psys_host::register;
use astrobox_ng_wit::astrobox::psys_host::ui_v3::{self, Element, ElementType, Event, FlexDirection};
use astrobox_ng_wit::astrobox::psys_host::{device, thirdpartyapp, timer};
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
const PLUGIN_VERSION: &str = "0.3.10";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// 智学网 Web 端固定的盐值：authtoken = md5(guid + timestamp + SALT)
const AUTH_SALT: &str = "iflytek!@#123student";
const ZHIXUE_ORIGIN: &str = "https://www.zhixue.com";
/// 智学网当前线上统一登录（CAS/SSO）入口；网页 /edition/login 已被极验验证码拦截。
const SSO_BASE: &str = "https://sso.zhixue.com/sso_alpha";
const SSO_SERVICE: &str = "https://www.zhixue.com:443/ssoservice.jsp";
const SSO_REFERER: &str = "https://www.zhixue.com/wap_login.html";

// 插件控制台界面里的按钮/输入事件 id
const EVT_ACCOUNT_INPUT: &str = "zx-account-input";
const EVT_PASSWORD_INPUT: &str = "zx-password-input";
const EVT_CAPTCHA_INPUT: &str = "zx-captcha-input";
const EVT_REFRESH_CAPTCHA: &str = "zx-refresh-captcha";
const EVT_PASSWORD_LOGIN: &str = "zx-password-login";
const EVT_LOGOUT: &str = "zx-logout";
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
    account_input: String,
    password_input: String,
    captcha_input: String,
    captcha_id: String,
    captcha_url: String,
    captcha_cookie: String,
    device_id: String,
    session: Option<Session>,
    selected_device: Option<String>,
    device_count: usize,
    registered_count: usize,
    render_width: u32,
    render_height: u32,
    sheet_title: String,
    sheet_images: Vec<String>,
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
            account_input: String::new(),
            password_input: String::new(),
            captcha_input: String::new(),
            captcha_id: String::new(),
            captcha_url: String::new(),
            captcha_cookie: String::new(),
            device_id: String::new(),
            session: None,
            selected_device: None,
            device_count: 0,
            registered_count: 0,
            render_width: 360,
            render_height: 760,
            sheet_title: String::new(),
            sheet_images: Vec::new(),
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

// 复用 AstroBox 自身的主题变量：系统切到浅色/深色时 --color-bg、--color-text、
// --color-card-bg 等会跟着变，插件无需轮询或额外 API。
const C_BG: &str = "var(--color-bg)";
const C_TEXT: &str = "var(--color-text)";
const C_CARD_BG: &str = "var(--color-card-bg)";
const C_INPUT_BG: &str = "var(--color-card-bg-deep)";
const C_BORDER: &str = "color-mix(in srgb, var(--color-text) 20%, transparent)";
const C_BODY: &str = "color-mix(in srgb, var(--color-text) 78%, transparent)";
const C_MUTED: &str = "color-mix(in srgb, var(--color-text) 64%, transparent)";
const C_SUBTLE: &str = "color-mix(in srgb, var(--color-text) 50%, transparent)";
const C_ACCENT: &str = "color-mix(in srgb, #0FA596 68%, var(--color-text))";
const C_SOFT_BG: &str = "color-mix(in srgb, var(--color-text) 10%, transparent)";
const C_CARD_BORDER: &str = "color-mix(in srgb, #0FA596 42%, transparent)";
const C_OK_BG: &str = "color-mix(in srgb, #16A34A 16%, transparent)";
const C_OK_FG: &str = "color-mix(in srgb, #16A34A 64%, var(--color-text))";
const C_DANGER_BG: &str = "var(--color-danger-bg)";
const C_DANGER_FG: &str = "var(--color-danger-text)";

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
        .size(15)
        .padding(12)
        .radius(12)
}

fn render_current() {
    let element_id = with_state(|s| s.element_id.clone());
    if let Some(id) = element_id {
        render(&id);
    }
}

fn render(element_id: &str) {
    // 未登录且还没取过验证码时先取一张图形验证码（阻塞很短，只在首次打开/退出登录后发生）。
    let need_captcha = with_state(|s| {
        s.session.is_none() && s.captcha_id.is_empty() && s.captcha_url.is_empty()
    });
    if need_captcha {
        let _ = refresh_captcha_inner();
    }
    let (conn_status, last_action, handled, notice, registered_count) = with_state(|s| {
        (
            s.conn_status.clone(),
            s.last_action.clone(),
            s.handled,
            s.notice.clone(),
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

    let (account_input, password_input, captcha_input, captcha_url) =
        with_state(|s| (s.account_input.clone(), s.password_input.clone(), s.captcha_input.clone(), s.captcha_url.clone()));
    let (sheet_title, sheet_images) =
        with_state(|s| (s.sheet_title.clone(), s.sheet_images.clone()));

    // 输入框用非受控的 default-value：前端 input 渲染器只有在插件重新 render 时才更新
    // value，受控 value 会让每次按键立刻被重置成空串，表现为「输不进去」。
    let account_box = Element::new(ElementType::Input, None)
        .prop("placeholder", "智学网账号（手机号 / 准考证号）")
        .prop("default-value", &account_input)
        .height(58)
        .padding_left(14)
        .padding_right(14)
        .radius(14)
        .bg(C_INPUT_BG)
        .border(1, C_BORDER)
        .text_color(C_TEXT)
        .size(16)
        .width_full()
        .on(Event::Input, EVT_ACCOUNT_INPUT);

    let password_box = Element::new(ElementType::Input, None)
        .prop("placeholder", "智学网密码")
        .prop("type", "password")
        .prop("default-value", &password_input)
        .height(58)
        .padding_left(14)
        .padding_right(14)
        .radius(14)
        .bg(C_INPUT_BG)
        .border(1, C_BORDER)
        .text_color(C_TEXT)
        .size(16)
        .width_full()
        .on(Event::Input, EVT_PASSWORD_INPUT);

    let captcha_box = Element::new(ElementType::Input, None)
        .prop("placeholder", "图形验证码")
        .prop("default-value", &captcha_input)
        .height(58)
        .padding_left(10)
        .padding_right(10)
        .radius(14)
        .bg(C_INPUT_BG)
        .border(1, C_BORDER)
        .text_color(C_TEXT)
        .size(15)
        .flex_grow(1.0)
        .on(Event::Input, EVT_CAPTCHA_INPUT);

    let captcha_image = if captcha_url.is_empty() {
        Element::new(ElementType::Div, Some("点右侧刷新"))
            .height(42)
            .width(126)
            .flex()
            .align_center()
            .justify_center()
            .radius(8)
            .bg(C_CARD_BG)
            .text_color(C_ACCENT)
            .size(12)
    } else {
        Element::new(ElementType::Image, Some(&captcha_url))
            .prop("src", &captcha_url)
            .prop("alt", "图形验证码")
            .height(42)
            .width(126)
            .radius(8)
            .bg("#FFFFFF")
    };
    let captcha_row = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .align_center()
        .gap(8)
        .width_full()
        .child(captcha_box)
        .child(captcha_image)
        .child(
            button("换一张", C_SOFT_BG, C_ACCENT)
                .height(50)
                .padding(8)
                .size(13)
                .on(Event::Click, EVT_REFRESH_CAPTCHA),
        );

    let login_form = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(12)
        .width_full()
        .child(label("智学网账号登录", C_ACCENT, 19))
        .child(label("输入账号密码和图形验证码登录，手环即可同步学情报告、小题分、答题卡、错题本和作业", C_MUTED, 12))
        .child(account_box)
        .child(password_box)
        .child(captcha_row)
        .child(
            button("登录并自动配置", "#0FA596", "#FFFFFF")
                .height(50)
                .width_full()
                .on(Event::Click, EVT_PASSWORD_LOGIN),
        );

    let header = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(4)
        .child(label("腕上智学网助手", C_ACCENT, 22))
        .child(label(
            "把智学网学情报告、小题分、答题卡、错题本和作业同步到小米手环上的「腕上智学网」",
            C_MUTED,
            12,
        ))
        .child(label(
            "此插件不会收集你的任何信息，作者对你的成绩没有任何兴趣💩",
            C_SUBTLE,
            11,
        ));

    let login_line = match &session_info {
        Some((name, school, clazz)) => {
            let mut s = format!("已登录：{name}");
            if !school.is_empty() || !clazz.is_empty() {
                s.push_str(&format!("（{school} · {clazz}）"));
            }
            s
        }
        None => "未登录：输入上方账号、密码和图形验证码登录".to_string(),
    };

    let status_card = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(6)
        .padding(14)
        .radius(16)
        .bg(C_CARD_BG)
        .border(1, C_CARD_BORDER)
        .width_full()
        .child(label(format!("登录状态：{login_line}"), C_ACCENT, 15))
        .child(label(
            format!("手环通道：{conn_status} · 已注册 {registered_count} 个"),
            C_BODY,
            13,
        ))
        .child(label(
            format!("手环请求：已处理 {handled} 次，最近一次 {last_action}"),
            C_BODY,
            13,
        ));

    let action_row = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .gap(10)
        .width_full()
        .child(
            button("在手环上打开应用", C_SOFT_BG, C_ACCENT)
                .flex_grow(1.0)
                .on(Event::Click, EVT_LAUNCH_APP),
        )
        .child(
            button("退出登录", C_DANGER_BG, C_DANGER_FG)
                .flex_grow(1.0)
                .on(Event::Click, EVT_LOGOUT),
        );

    let (render_w, render_h) = with_state(|s| {
        (
            if s.render_width > 0 { s.render_width } else { 360 },
            if s.render_height > 0 { s.render_height } else { 760 },
        )
    });

    // 背景与文字直接继承 AstroBox 主题变量：系统切浅色变白底黑字，切深色变黑底白字。
    // 仍保留 bleed 铺满和左右对称内边距，避免浅色模式下边缘露出底色或右侧留白。
    let bleed = 16u32;
    let mut root = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width(render_w + 68)
        .min_height(render_h + bleed)
        .relative()
        .bottom(bleed)
        .padding_left(4)
        .padding_right(4)
        .padding_top(bleed + 18)
        .padding_bottom(24)
        .gap(16)
        .bg(C_BG)
        .text_color(C_TEXT)
        .child(header);
    if session_info.is_none() {
        root = root.child(login_form);
    }
    root = root.child(status_card);
    if session_info.is_some() {
        root = root.child(action_row);
    }

    if session_info.is_some() && !sheet_images.is_empty() {
        let shown = sheet_images.len().min(6);
        let mut sheet_card = Element::new(ElementType::Div, None)
            .flex()
            .flex_direction(FlexDirection::Column)
            .gap(8)
            .padding(14)
            .radius(16)
            .bg(C_CARD_BG)
            .border(1, C_CARD_BORDER)
            .width_full()
            .child(label("最近查看的答题卡", C_ACCENT, 15))
            .child(label(
                format!(
                    "{} · 共 {} 页{}",
                    if sheet_title.is_empty() { "答题卡" } else { sheet_title.as_str() },
                    sheet_images.len(),
                    if sheet_images.len() > shown { "（显示前 6 页）" } else { "" }
                ),
                C_MUTED,
                12,
            ));
        for (idx, url) in sheet_images.iter().take(shown).enumerate() {
            let alt = format!("答题卡第 {} 页", idx + 1);
            sheet_card = sheet_card
                .child(label(format!("第 {} 页", idx + 1), C_BODY, 12))
                .child(
                    Element::new(ElementType::Image, Some(url))
                        .prop("src", url)
                        .prop("alt", &alt)
                        .width_full()
                        .height(480)
                        .radius(12)
                        .border(1, C_BORDER)
                        .bg("#FFFFFF"),
                );
        }
        root = root.child(sheet_card);
    }

    if let Some((ok, text)) = notice {
        root = root.child(
            Element::new(ElementType::Div, Some(&text))
                .padding(12)
                .radius(12)
                .bg(if ok { C_OK_BG } else { C_DANGER_BG })
                .text_color(if ok { C_OK_FG } else { C_DANGER_FG })
                .width_full()
                .size(13),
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

fn direct_string(v: &Value, keys: &[&str]) -> Option<String> {
    let map = v.as_object()?;
    for key in keys {
        if let Some(val) = map.get(*key) {
            let text = json_scalar_to_string(val);
            if !text.trim().is_empty() {
                return Some(text.trim().to_string());
            }
        }
    }
    None
}

fn direct_f64(v: &Value, keys: &[&str]) -> Option<f64> {
    let map = v.as_object()?;
    for key in keys {
        if let Some(val) = map.get(*key) {
            match val {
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
    None
}

fn direct_bool(v: &Value, keys: &[&str]) -> Option<bool> {
    let map = v.as_object()?;
    for key in keys {
        if let Some(val) = map.get(*key) {
            match val {
                Value::Bool(b) => return Some(*b),
                Value::Number(n) => return Some(n.as_i64().unwrap_or(0) != 0),
                Value::String(s) => {
                    let t = s.trim().to_ascii_lowercase();
                    if t == "true" || t == "1" {
                        return Some(true);
                    }
                    if t == "false" || t == "0" {
                        return Some(false);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// 智学网有些字段把 JSON 再序列化成字符串（sheetDatas / sheetImages / imageAnswer 等）。
fn parse_embedded_json(v: &Value) -> Value {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Value::Null
            } else if t.starts_with('{') || t.starts_with('[') {
                serde_json::from_str(t).unwrap_or(Value::Null)
            } else {
                Value::String(t.to_string())
            }
        }
        other => other.clone(),
    }
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// 把题目/解析里常见的 HTML 片段变成手环能直接显示的纯文本。
fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            tag.clear();
            continue;
        }
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let low = tag.to_ascii_lowercase();
                let is_block = low.starts_with("br")
                    || low.starts_with("p")
                    || low.starts_with("/p")
                    || low.starts_with("div")
                    || low.starts_with("/div")
                    || low.starts_with("li")
                    || low.starts_with("/li")
                    || low.starts_with("tr")
                    || low.starts_with("/tr");
                if is_block && !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                tag.clear();
            } else if tag.len() < 64 {
                tag.push(ch);
            }
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    let decoded = decode_basic_entities(&out);
    let mut lines: Vec<String> = Vec::new();
    for line in decoded.lines() {
        let t = line.trim();
        if !t.is_empty() {
            lines.push(t.to_string());
        }
    }
    lines.join("\n")
}

fn normalize_img_url(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.starts_with("//") {
        format!("https:{t}")
    } else if t.starts_with("http://") || t.starts_with("https://") {
        t.to_string()
    } else {
        String::new()
    }
}

fn collect_image_urls(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.starts_with('[') || t.starts_with('{') {
                if let Ok(parsed) = serde_json::from_str::<Value>(t) {
                    collect_image_urls(&parsed, out);
                    return;
                }
            }
            let url = normalize_img_url(t);
            if !url.is_empty() && !out.contains(&url) {
                out.push(url);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_image_urls(item, out);
            }
        }
        Value::Object(map) => {
            for key in ["url", "imageUrl", "path", "imgUrl"] {
                if let Some(val) = map.get(key) {
                    collect_image_urls(val, out);
                }
            }
        }
        _ => {}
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

// ---------------------------------------------------------------- 账号密码直登（网页端 SSO）

#[derive(Default, Clone)]
struct CookieJar {
    pairs: Vec<(String, String)>,
}

impl CookieJar {
    fn store_response(&mut self, resp: &waki::Response) {
        for val in resp.headers().get_all("set-cookie").iter() {
            let Ok(s) = val.to_str() else { continue };
            let first = s.split(';').next().unwrap_or("").trim();
            let Some((k, v)) = first.split_once('=') else { continue };
            let k = k.trim();
            let v = v.trim();
            if k.is_empty() {
                continue;
            }
            if let Some(p) = self.pairs.iter_mut().find(|(name, _)| name == k) {
                p.1 = v.to_string();
            } else {
                self.pairs.push((k.to_string(), v.to_string()));
            }
        }
    }

    fn header(&self) -> String {
        self.pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn from_header(raw: &str) -> Self {
        let mut jar = CookieJar::default();
        for seg in raw.split(';') {
            let seg = seg.trim();
            if let Some((k, v)) = seg.split_once('=') {
                let k = k.trim();
                if !k.is_empty() {
                    jar.pairs.push((k.to_string(), v.trim().to_string()));
                }
            }
        }
        jar
    }

    fn get(&self, key: &str) -> String {
        self.pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }
}

fn encode_pairs(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn resolve_redirect_url(base: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("https://{rest}");
    }
    if loc.starts_with('/') {
        if let Some(p) = base.find("://") {
            let after = &base[p + 3..];
            if let Some(q) = after.find('/') {
                return format!("{}{}", &base[..p + 3 + q], loc);
            }
            return format!("{}{}", base.trim_end_matches('/'), loc);
        }
    }
    loc.to_string()
}

fn http_text(
    method: HttpMethod,
    url: &str,
    jar: &mut CookieJar,
    referer: &str,
    form: Option<Vec<(&str, String)>>,
) -> Result<(u16, String), String> {
    // 智学网部分接口（如 /v1/getCaptcha）会先 302 到 open.changyan.com，
    // AstroBox 的 WASI HTTP 不会自动跟随重定向，这里手动跟随并保留每一步的 Set-Cookie。
    let mut cur_url = url.to_string();
    let mut cur_method = method;
    let mut cur_form = form;
    for _hop in 0..4 {
        let ck = jar.header();
        let mut req = HttpClient::new()
            .request(cur_method.clone(), &cur_url)
            .connect_timeout(Duration::from_secs(15))
            .header("User-Agent", UA)
            .header("Accept", "*/*")
            .header("Referer", referer);
        if !ck.is_empty() {
            req = req.header("Cookie", &ck);
        }
        if let Some(f) = &cur_form {
            req = req.form(f.clone());
        }
        let resp = req.send().map_err(|e| format!("网络请求失败：{e}"))?;
        jar.store_response(&resp);
        let status = resp.status_code();
        let loc = resp
            .headers()
            .get_all("location")
            .iter()
            .next()
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let bytes = resp.body().map_err(|e| format!("读取响应失败：{e}"))?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(l) = loc {
                if !l.is_empty() {
                    cur_url = resolve_redirect_url(&cur_url, &l);
                    if matches!(status, 301 | 302 | 303) {
                        cur_method = HttpMethod::Get;
                        cur_form = None;
                    }
                    continue;
                }
            }
        }
        return Ok((status, String::from_utf8_lossy(&bytes).into_owned()));
    }
    Err("网络请求重定向次数过多".into())
}

fn parse_clean_json(body: &str) -> Result<Value, String> {
    let start = body.find('{').ok_or_else(|| "登录接口返回内容异常".to_string())?;
    let end = body.rfind('}').ok_or_else(|| "登录接口返回内容异常".to_string())?;
    if end <= start {
        return Err("登录接口返回内容异常".into());
    }
    let raw = body[start..=end]
        .replace("\\\r\n", " ")
        .replace("\\\n", " ")
        .replace("\\\r", " ");
    serde_json::from_str(&raw).map_err(|_| "登录接口返回 JSON 解析失败".to_string())
}

fn rc4_hex(key: &str, plain: &str) -> String {
    let mut s: Vec<u8> = (0..=255u8).collect();
    let kb = key.as_bytes();
    let mut j = 0usize;
    for i in 0..256usize {
        j = (j + s[i] as usize + kb[i % kb.len()] as usize) % 256;
        s.swap(i, j);
    }
    let mut i = 0usize;
    j = 0usize;
    let mut out = String::new();
    for b in plain.as_bytes() {
        i = (i + 1) % 256;
        j = (j + s[i] as usize) % 256;
        s.swap(i, j);
        let idx = (s[i] as usize + s[j] as usize) % 256;
        let c = *b ^ s[idx];
        out.push_str(&format!("{c:02x}"));
    }
    out
}

const RSA_PUB_N_HEX: &str = "ccd806a03c7391ee8f884f5902102d95f6d534d597ac42219dd8a79b1465e186c0162a6771b55e7be7422c4af494ba0112ede4eb00fc751723f2c235ca419876e7103ea904c29522b72d754f66ff1958098396f17c6cd2c9446e8c2bb5f4000a9c1c6577236a57e270bef07e7fe7bbec1f0e8993734c8bd4750e01feb21b6dc9";

/// 与智学网登录页 RSAUtils 相同的 PKCS#1 v1.5 公钥加密（返回小写 hex）
fn rsa_encrypt_hex(plain: &str) -> Result<String, String> {
    use num_bigint::BigUint;
    use num_traits::Num;
    let n = BigUint::from_str_radix(RSA_PUB_N_HEX, 16).map_err(|_| "RSA 公钥无效".to_string())?;
    let k = (n.bits() as usize + 7) / 8;
    // 智学网页端 RSAUtils.encryptedString 把明文字符按小端顺序塞进 PKCS#1 块，
    // 服务端解密后得到的是倒序明文再反转；所以这里必须同样把明文按字节反转，
    // 否则账号密码校验会一直返回 1002「您提供的凭证有误」。
    let rev: Vec<u8> = plain.as_bytes().iter().rev().copied().collect();
    let msg = &rev[..];
    if msg.len() + 11 > k {
        return Err("密码过长".into());
    }
    let need = k - msg.len() - 3;
    let mut rng = pseudo_uuid_v4();
    let mut ps: Vec<u8> = Vec::with_capacity(need + 32);
    while ps.len() < need {
        for b in md5_hex(&rng).into_bytes() {
            if b != 0 {
                ps.push(b);
            }
        }
        rng = md5_hex(&format!("{rng}:{}", now_ms()));
    }
    ps.truncate(need);
    let mut em = Vec::with_capacity(k);
    em.push(0x00);
    em.push(0x02);
    em.extend_from_slice(&ps);
    em.push(0x00);
    em.extend_from_slice(msg);
    let m = BigUint::from_bytes_be(&em);
    let c = m.modpow(&BigUint::from(65537u32), &n);
    let bytes = c.to_bytes_be();
    let mut padded = vec![0u8; k.saturating_sub(bytes.len())];
    padded.extend_from_slice(&bytes);
    let mut hex = String::with_capacity(k * 2);
    for b in padded {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

fn sso_failure_message(code: i64, msg: &str, data: &str) -> String {
    let detail = if !data.trim().is_empty() { data.trim() } else { msg.trim() };
    match code {
        1000 => "登录会话已失效，请点「换一张」后重试".into(),
        1002 => {
            if detail.is_empty() || detail == "login failed" {
                "账号或密码错误".into()
            } else {
                format!("登录失败：{detail}")
            }
        }
        2002 => {
            if detail.is_empty() || detail == "login failed" {
                "尝试次数过多，请稍后再试".into()
            } else {
                format!("登录失败：{detail}")
            }
        }
        2019 => "账号存在风险，请先在浏览器完成安全验证".into(),
        2020 => "密码强度较弱，请先修改密码".into(),
        2021 => "图形验证码错误，请重新输入".into(),
        2022 => "验证码已失效，请点「换一张」后重试".into(),
        2027 => "账号已被冻结，请先在智学网解冻".into(),
        _ if !detail.is_empty() && detail != "login failed" => format!("登录失败：{detail}"),
        _ => "登录失败，请检查账号和密码".into(),
    }
}

fn refresh_captcha_inner() -> Result<(), String> {
    let device_id = with_state(|s| {
        if s.device_id.is_empty() {
            s.device_id = pseudo_uuid_v4();
        }
        s.device_id.clone()
    });
    let mut jar = CookieJar::default();
    let ext = format!("{{\"deviceId\":\"{device_id}\"}}");
    let cap_cfg = "{\"width\":180,\"height\":60,\"textLength\":4,\"textChars\":\"\",\"fontSize\":32,\"fontColor\":\"#000\"}";
    let query = encode_pairs(&[
        ("appId", "zx-container-client".to_string()),
        ("client", "web".to_string()),
        ("service", SSO_SERVICE.to_string()),
        ("mac", String::new()),
        ("extInfo", ext),
        ("captchaCustomConfig", cap_cfg.to_string()),
        ("disableSetCookie", "true".to_string()),
        ("callback", "cb".to_string()),
    ]);
    let url = format!("{SSO_BASE}/v1/getCaptcha?{query}");
    let (status, body) = http_text(HttpMethod::Get, &url, &mut jar, SSO_REFERER, None)?;
    if status >= 400 {
        return Err(format!("获取图形验证码失败：HTTP {status}"));
    }
    let v = parse_clean_json(&body)?;
    let id = v
        .pointer("/data/captchaId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut cap_url = v
        .pointer("/data/captchaUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if id.is_empty() || cap_url.is_empty() {
        return Err("获取图形验证码失败，请稍后重试".into());
    }
    if cap_url.starts_with("//") {
        cap_url = format!("https:{cap_url}");
    } else if cap_url.starts_with("http://") {
        cap_url = cap_url.replacen("http://", "https://", 1);
    }
    let cookie = jar.header();
    with_state(|s| {
        s.captcha_id = id;
        s.captcha_url = cap_url;
        s.captcha_cookie = cookie;
        s.captcha_input.clear();
    });
    Ok(())
}

fn api_login_password(payload: &Value) -> Result<Value, String> {
    let account = payload
        .get("account")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let password = payload
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let captcha_code = payload
        .get("captchaCode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let captcha_id = payload
        .get("captchaId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let captcha_cookie = payload
        .get("captchaCookie")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut device_id = payload
        .get("deviceId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if account.is_empty() {
        return Err("请输入智学网账号（手机号 / 准考证号 / 账号）".into());
    }
    if password.is_empty() {
        return Err("请输入智学网密码".into());
    }
    if captcha_code.is_empty() {
        return Err("请输入图形验证码".into());
    }
    if captcha_id.is_empty() || captcha_cookie.is_empty() {
        return Err("图形验证码已失效，请点「换一张」后重试".into());
    }
    if device_id.is_empty() {
        device_id = pseudo_uuid_v4();
    }

    // 0. 官方网页登录第一步：带图形验证码 POST /edition/login，拿 userId 和智学网会话 Cookie。
    let mut zx = CookieJar::default();
    let _ = http_text(HttpMethod::Get, "https://www.zhixue.com/wap_login.html", &mut zx, SSO_REFERER, None);
    let enc_pw = rc4_hex("iflytzhixueweb", &password);
    let (_, edition_body) = http_text(
        HttpMethod::Post,
        "https://www.zhixue.com/edition/login?from=web_login",
        &mut zx,
        "https://www.zhixue.com/login.html",
        Some(vec![
            ("loginName", account.clone()),
            ("password", enc_pw),
            ("description", "encrypt".to_string()),
            ("appId", "zx-container-client".to_string()),
            ("captchaType", "pic".to_string()),
            ("deviceName", "web".to_string()),
            ("client", "web".to_string()),
            ("deviceId", device_id.clone()),
            ("captchaId", captcha_id.clone()),
            ("captchaCode", captcha_code.clone()),
        ]),
    )?;
    let edition = parse_clean_json(&edition_body)?;
    if edition.get("result").and_then(Value::as_str) != Some("success") {
        let msg = edition
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let friendly = if msg.contains("验证码") {
            "图形验证码错误或已失效，请点「换一张」后重试".to_string()
        } else if msg.contains("密码") || msg.contains("凭证") || msg.contains("账号") {
            "账号或密码错误".to_string()
        } else if msg.is_empty() {
            "登录失败，请稍后重试".to_string()
        } else {
            msg
        };
        return Err(friendly);
    }
    let user_id = edition
        .pointer("/data/userId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    // 1. 官方网页登录第二步：用图形验证码会话初始化 SSO，再用 RSA 加密密码提交 loginByNormal 拿 st。
    let mut sso = CookieJar::from_header(&captcha_cookie);
    let sso_sid = sso.get("SSO_R_SESSION_ID");
    if sso_sid.is_empty() {
        return Err("验证码会话缺失，请点「换一张」后重试".into());
    }
    let init_query = encode_pairs(&[
        ("service", SSO_SERVICE.to_string()),
        ("disableSetCookie", "true".to_string()),
        ("SSO_R_SESSION_ID", sso_sid.clone()),
    ]);
    let init_url = format!("{SSO_BASE}/login?{init_query}");
    let (_, init_body) = http_text(HttpMethod::Get, &init_url, &mut sso, SSO_REFERER, None)?;
    let init = parse_clean_json(&init_body)?;
    let init_code = init.get("code").and_then(Value::as_i64).unwrap_or(0);
    let lt = init.pointer("/data/lt").and_then(Value::as_str).unwrap_or("").to_string();
    let execution = init
        .pointer("/data/execution")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if lt.is_empty() || execution.is_empty() {
        let data = init.get("data").and_then(Value::as_str).unwrap_or("");
        return Err(sso_failure_message(init_code, "获取登录票据失败", data));
    }

    let rsa_pw = rsa_encrypt_hex(&format!("LT/{lt}/{password}"))?;
    let ext = format!("{{\"deviceId\":\"{device_id}\"}}");
    let pairs: Vec<(&str, String)> = vec![
        ("service", SSO_SERVICE.to_string()),
        ("disableSetCookie", "true".to_string()),
        ("SSO_R_SESSION_ID", sso_sid),
        ("captchaId", captcha_id),
        ("captchaType", "pic".to_string()),
        ("captchaCode", captcha_code),
        ("version", "v2".to_string()),
        ("encode", "true".to_string()),
        ("sourceappname", "tkyh,tkyh".to_string()),
        ("_eventId", "submit".to_string()),
        ("appId", "zx-container-client".to_string()),
        ("client", "web".to_string()),
        ("type", "loginByNormal".to_string()),
        ("key", "auto".to_string()),
        ("lt", lt),
        ("execution", execution),
        ("customLogoutUrl", "//www.zhixue.com".to_string()),
        ("ncetAppId", "QLIqXrxyxFsURfFhp4Hmeyh09v6aYTq1".to_string()),
        ("sysCode", String::new()),
        ("behaviorCheckInPc", "true".to_string()),
        ("needBehaviorCheck", "true".to_string()),
        ("customConfig", "{\"redirectUrl\":\"https://www.zhixue.com\",\"needSsoLogin\":\"false\"}".to_string()),
        ("extInfo", ext),
        ("username", account.clone()),
        ("encodeType", "R2/P/LT".to_string()),
        ("password", rsa_pw),
        ("useAreaExamNo", "true".to_string()),
        ("areaCode", String::new()),
        ("personalName", String::new()),
    ];
    let submit_url = format!("{SSO_BASE}/login?{}", encode_pairs(&pairs));
    let (_, sso_body) = http_text(HttpMethod::Get, &submit_url, &mut sso, SSO_REFERER, None)?;
    let sv = parse_clean_json(&sso_body)?;
    let code = sv.get("code").and_then(Value::as_i64).unwrap_or(0);
    let sso_msg = sv.get("message").and_then(Value::as_str).unwrap_or("");
    let sso_data = sv
        .get("data")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if code != 1001 {
        return Err(sso_failure_message(code, sso_msg, &sso_data));
    }
    let st = sv.pointer("/data/st").and_then(Value::as_str).unwrap_or("").to_string();
    if st.is_empty() {
        return Err(sso_failure_message(code, sso_msg, &sso_data));
    }

    // 2. 用 ticket 在智学网侧完成登录，沿用上一步 /edition/login 的会话 Cookie 拿 JSESSIONID 等
    let (_, ticket_body) = http_text(
        HttpMethod::Post,
        SSO_SERVICE,
        &mut zx,
        SSO_REFERER,
        Some(vec![("action", "login".to_string()), ("ticket", st)]),
    )?;
    // 用 /edition/login 返回的 userId 调 loginSuccess；缺失时再从响应兜底找
    let user_id = if user_id.is_empty() {
        find_string(&sv, &["userId"])
            .or_else(|| parse_clean_json(&ticket_body).ok().and_then(|v| find_string(&v, &["userId"])))
            .unwrap_or_default()
    } else {
        user_id
    };
    if !user_id.is_empty() {
        let _ = http_text(
            HttpMethod::Post,
            "https://www.zhixue.com/loginSuccess/",
            &mut zx,
            SSO_REFERER,
            Some(vec![("userId", user_id)]),
        );
    }
    let mut raw_cookie = zx.header();
    if !raw_cookie.is_empty() {
        raw_cookie.push_str("; ");
    }
    raw_cookie.push_str(&format!(
        "loginUserName={}; uname={}",
        account,
        base64_encode(account.as_bytes())
    ));
    let cookie = normalize_cookie(&raw_cookie)?;
    let mut session = Session {
        cookie,
        xtoken: String::new(),
        xtoken_ms: 0,
        student: Value::Null,
    };
    if let Err(e) = ensure_xtoken(&mut session) {
        return Err(format!("账号密码校验通过，但读取会话失败：{e}"));
    }
    let student = match fetch_student(&session) {
        Ok(s) => s,
        Err(e) => return Err(format!("读取学生信息失败：{e}")),
    };
    session.student = student.clone();
    let name = student.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    with_state(|s| {
        s.session = Some(session);
        s.password_input.clear();
        s.captcha_input.clear();
        s.captcha_id.clear();
        s.captcha_url.clear();
        s.captcha_cookie.clear();
        s.sheet_title.clear();
        s.sheet_images.clear();
    });
    set_notice(true, format!("已登录智学网：{name}"));
    render_current();
    Ok(json!({ "student": student }))
}

// ---------------------------------------------------------------- 智学网 HTTP

struct HttpText {
    body: String,
}

fn zhixue_get_abs(
    url: &str,
    session: &Session,
    with_xtoken: bool,
    referer: &str,
) -> Result<HttpText, String> {
    let guid = pseudo_uuid_v4();
    let ts = now_ms().to_string();
    let authtoken = md5_hex(&format!("{guid}{ts}{AUTH_SALT}"));

    let mut req = HttpClient::new()
        .request(HttpMethod::Get, url)
        .connect_timeout(Duration::from_secs(10))
        .header("User-Agent", UA)
        .header("Accept", "application/json, text/plain, */*")
        .header("Referer", referer)
        .header("Cookie", &session.cookie)
        .header("authbizcode", "0001")
        .header("authguid", &guid)
        .header("authtimestamp", &ts)
        .header("authtoken", &authtoken);
    if with_xtoken && !session.xtoken.is_empty() {
        req = req.header("XToken", &session.xtoken);
    }
    // 作业服务（mhw.zhixue.com）除了 token 参数外，还会校验学生端应用头。
    if url.contains("mhw.zhixue.com") && !session.xtoken.is_empty() {
        req = req
            .header("appName", "com.zhixue.student")
            .header("sucOriginAppKey", "zhixue_student")
            .header("sucUserToken", &session.xtoken);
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

fn zhixue_get(path_and_query: &str, session: &Session, with_xtoken: bool) -> Result<HttpText, String> {
    let url = format!("{ZHIXUE_ORIGIN}{path_and_query}");
    zhixue_get_abs(&url, session, with_xtoken, "https://www.zhixue.com/")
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
            "智学网登录已失效（{}），请在 AstroBox 的「腕上智学网助手」重新登录",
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
        s.sheet_title.clear();
        s.sheet_images.clear();
    });
    set_notice(true, format!("已登录智学网：{name}"));
    render_current();
    Ok(json!({ "student": student }))
}

fn api_logout() -> Result<Value, String> {
    with_state(|s| {
        s.session = None;
        s.password_input.clear();
        s.captcha_input.clear();
        s.captcha_id.clear();
        s.captcha_url.clear();
        s.captcha_cookie.clear();
        s.sheet_title.clear();
        s.sheet_images.clear();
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
        "尚未登录智学网，请先在 AstroBox 的「腕上智学网助手」里输入账号密码登录".to_string()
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

/// 通过 getExamData 取各科试卷 ID（topicSetId），用于补全旧报告或兼容
/// getReportMain 未直接返回 paperId 的账号。
fn fetch_exam_papers(session: &Session, exam_id: &str) -> Result<Vec<Value>, String> {
    let path = format!(
        "/zhixuebao/report/exam/getExamData?examId={}",
        url_encode(exam_id)
    );
    let r = zhixue_get(&path, session, true)?;
    let v = parse_json(&r.body)?;
    if error_code(&v) != 0 {
        return Err(zhixue_error_message(&v, "获取考试试卷信息失败"));
    }
    let result = v.get("result").cloned().unwrap_or(Value::Null);
    let list = result
        .get("subjects")
        .and_then(Value::as_array)
        .or_else(|| result.get("subjectList").and_then(Value::as_array))
        .or_else(|| result.get("list").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    let mut out: Vec<Value> = Vec::new();
    for item in &list {
        if !item.is_object() {
            continue;
        }
        let paper_id =
            direct_string(item, &["topicSetId", "paperId", "paperSetId"]).unwrap_or_default();
        if paper_id.is_empty() {
            continue;
        }
        out.push(json!({
            "name": direct_string(item, &["subjectName", "paperName", "name"]).unwrap_or_default(),
            "subjectCode": direct_string(item, &["subjectCode", "courseCode"]).unwrap_or_default(),
            "paperId": paper_id,
        }));
    }
    Ok(out)
}

fn fill_subject_papers(session: &Session, exam_id: &str, subjects: &mut [Value]) {
    let missing = subjects.iter().any(|s| {
        s.get("paperId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .is_empty()
    });
    if !missing {
        return;
    }
    let papers = match fetch_exam_papers(session, exam_id) {
        Ok(p) => p,
        Err(_) => return,
    };
    for subject in subjects.iter_mut() {
        let has_paper = !subject
            .get("paperId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .is_empty();
        if has_paper {
            continue;
        }
        let name = subject
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let code = subject
            .get("subjectCode")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let found = papers.iter().find(|p| {
            let pcode = p.get("subjectCode").and_then(Value::as_str).unwrap_or("");
            !code.is_empty() && pcode == code
        }).or_else(|| {
            papers.iter().find(|p| {
                let pname = p.get("name").and_then(Value::as_str).unwrap_or("");
                !name.is_empty() && pname == name
            })
        });
        if let Some(paper) = found {
            if let Some(obj) = subject.as_object_mut() {
                obj.insert(
                    "paperId".into(),
                    paper.get("paperId").cloned().unwrap_or(Value::Null),
                );
                let has_code = !obj
                    .get("subjectCode")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .is_empty();
                if !has_code {
                    if let Some(c) = paper.get("subjectCode").cloned() {
                        obj.insert("subjectCode".into(), c);
                    }
                }
            }
        }
    }
}

fn api_papers(payload: &Value) -> Result<Value, String> {
    let exam_id = payload_id(payload, "examId")?;
    let mut session = with_state(|s| s.session.clone()).ok_or_else(|| {
        "尚未登录智学网，请先在 AstroBox 的「腕上智学网助手」里输入账号密码登录".to_string()
    })?;
    ensure_xtoken(&mut session)?;
    let subjects = fetch_exam_papers(&session, &exam_id)?;
    with_state(|s| {
        s.last_action = format!("papers（{} 科）", subjects.len());
    });
    render_current();
    Ok(json!({ "subjects": subjects }))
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
        "尚未登录智学网，请先在 AstroBox 的「腕上智学网助手」里输入账号密码登录".to_string()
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
            let paper_id =
                direct_string(item, &["paperId", "topicSetId", "paperSetId"]).unwrap_or_default();
            let subject_code =
                direct_string(item, &["subjectCode", "courseCode", "subjectId"]).unwrap_or_default();
            subjects.push(json!({
                "name": name,
                "paperId": paper_id,
                "subjectCode": subject_code,
                "score": score.map(num_json).unwrap_or(Value::Null),
                "standardScore": full.map(num_json).unwrap_or(Value::Null),
                "grade": grade,
            }));
        }
    }

    // 个别账号的 getReportMain 不直接给 paperId，用 getExamData 的 topicSetId 补全
    fill_subject_papers(&session, &exam_id, &mut subjects);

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

// ---------------------------------------------------------------- 小题分 / 答题卡 / 错题本 / 在线作业

fn payload_id(payload: &Value, key: &str) -> Result<String, String> {
    let val = direct_string(payload, &[key]).unwrap_or_default();
    if val.is_empty() {
        Err(format!("缺少 {key}"))
    } else {
        Ok(val)
    }
}

fn api_checksheet(payload: &Value) -> Result<Value, String> {
    let exam_id = payload_id(payload, "examId")?;
    let paper_id = payload_id(payload, "paperId")?;
    let subject_name =
        direct_string(payload, &["subjectName", "subject"]).unwrap_or_default();
    let exam_name = direct_string(payload, &["examName"]).unwrap_or_default();

    let mut session = with_state(|s| s.session.clone()).ok_or_else(|| {
        "尚未登录智学网，请先在 AstroBox 的「腕上智学网助手」里输入账号密码登录".to_string()
    })?;
    ensure_xtoken(&mut session)?;
    let path = format!(
        "/zhixuebao/report/checksheet/?examId={}&paperId={}",
        url_encode(&exam_id),
        url_encode(&paper_id)
    );
    let r = zhixue_get(&path, &session, true)?;
    let v = parse_json(&r.body)?;
    if error_code(&v) != 0 {
        return Err(zhixue_error_message(
            &v,
            "智学网未返回这场考试的小题分/答题卡（成绩可能还未发布）",
        ));
    }
    let result = v.get("result").cloned().unwrap_or(Value::Null);

    let mut sheet_images: Vec<String> = Vec::new();
    if let Some(raw) = result.get("sheetImages") {
        collect_image_urls(&parse_embedded_json(raw), &mut sheet_images);
    }
    let sheet_datas = result
        .get("sheetDatas")
        .map(parse_embedded_json)
        .unwrap_or(Value::Null);
    let record = sheet_datas
        .get("userAnswerRecordDTO")
        .unwrap_or(&sheet_datas);

    let detail_list: Vec<Value> = record
        .get("answerRecordDetails")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| sheet_datas.as_array().cloned())
        .or_else(|| result.get("answerRecordDetails").and_then(Value::as_array).cloned())
        .unwrap_or_default();

    let mut topics: Vec<Value> = Vec::new();
    for (idx, item) in detail_list.iter().enumerate() {
        if !item.is_object() {
            continue;
        }
        let title = direct_string(item, &["dispTitle", "title", "topicNumber", "number"])
            .unwrap_or_else(|| format!("第{}题", idx + 1));
        let score = direct_f64(item, &["score", "userScore"]);
        let full = direct_f64(item, &["standardScore", "fullScore"]);
        let mut subs: Vec<Value> = Vec::new();
        if let Some(sub_arr) = item.get("subTopics").and_then(Value::as_array) {
            for (sub_idx, sub) in sub_arr.iter().enumerate() {
                if !sub.is_object() {
                    continue;
                }
                let sub_title = direct_string(
                    sub,
                    &["dispTitle", "title", "subTopicNumber", "topicNumber", "number"],
                )
                .unwrap_or_else(|| format!("({})", sub_idx + 1));
                let sub_score = direct_f64(sub, &["score", "userScore"]);
                let sub_full = direct_f64(sub, &["standardScore", "fullScore"]);
                subs.push(json!({
                    "title": sub_title,
                    "score": sub_score.map(num_json).unwrap_or(Value::Null),
                    "standardScore": sub_full.map(num_json).unwrap_or(Value::Null),
                }));
            }
        }
        topics.push(json!({
            "title": title,
            "score": score.map(num_json).unwrap_or(Value::Null),
            "standardScore": full.map(num_json).unwrap_or(Value::Null),
            "subTopics": subs,
        }));
    }

    let mut total_score = direct_f64(record, &["totalScore", "userScore", "score"]);
    let mut standard_score = direct_f64(record, &["standardScore", "fullScore"]);
    if total_score.is_none() && !topics.is_empty() {
        let mut sum = 0.0;
        let mut any = false;
        for t in &topics {
            if let Some(s) = t.get("score").and_then(Value::as_f64) {
                sum += s;
                any = true;
            }
        }
        if any {
            total_score = Some(sum);
        }
    }
    if standard_score.is_none() && !topics.is_empty() {
        let mut sum = 0.0;
        let mut all = true;
        for t in &topics {
            match t.get("standardScore").and_then(Value::as_f64) {
                Some(s) => sum += s,
                None => {
                    all = false;
                    break;
                }
            }
        }
        if all {
            standard_score = Some(sum);
        }
    }

    with_state(|s| {
        s.last_action = format!("checksheet（{} 题 / {} 页）", topics.len(), sheet_images.len());
        if !sheet_images.is_empty() {
            let title = if !subject_name.is_empty() {
                subject_name.clone()
            } else if !exam_name.is_empty() {
                exam_name.clone()
            } else {
                "答题卡".to_string()
            };
            s.sheet_title = title;
            s.sheet_images = sheet_images.clone();
        }
    });
    render_current();

    Ok(json!({
        "topics": topics,
        "sheetImages": sheet_images,
        "totalScore": total_score.map(num_json).unwrap_or(Value::Null),
        "standardScore": standard_score.map(num_json).unwrap_or(Value::Null),
    }))
}

fn api_errorbook(payload: &Value) -> Result<Value, String> {
    let exam_id = payload_id(payload, "examId")?;
    let paper_id = payload_id(payload, "paperId")?;

    let mut session = with_state(|s| s.session.clone()).ok_or_else(|| {
        "尚未登录智学网，请先在 AstroBox 的「腕上智学网助手」里输入账号密码登录".to_string()
    })?;
    ensure_xtoken(&mut session)?;
    let path = format!(
        "/zhixuebao/report/paper/getLostTopicAndAnalysis?examId={}&paperId={}",
        url_encode(&exam_id),
        url_encode(&paper_id)
    );
    let r = zhixue_get(&path, &session, true)?;
    let v = parse_json(&r.body)?;
    let code = error_code(&v);
    let info = v
        .get("errorInfo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if code == 40217 || info.contains("未收集到") {
        with_state(|s| {
            s.last_action = "errorbook（暂无错题信息）".into();
        });
        render_current();
        return Ok(json!({
            "topics": [],
            "notice": if info.is_empty() { "这场考试暂无错题信息".to_string() } else { info },
        }));
    }
    if code != 0 {
        return Err(zhixue_error_message(&v, "获取 AI 错题本失败"));
    }

    let result = v.get("result").cloned().unwrap_or(Value::Null);
    let topic_list = result
        .pointer("/wrongTopicAnalysis/topicList")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| result.get("topicList").and_then(Value::as_array).cloned())
        .unwrap_or_default();

    let mut topics: Vec<Value> = Vec::new();
    for (idx, item) in topic_list.iter().enumerate() {
        if !item.is_object() {
            continue;
        }
        let title =
            direct_string(item, &["disTitleNumber", "titleNumber", "topicNumber", "number"])
                .unwrap_or_else(|| format!("第{}题", idx + 1));
        let content_html = direct_string(item, &["contentHtml", "content"]).unwrap_or_default();
        let content = html_to_text(&content_html);
        let answer_html = direct_string(item, &["answerHtml"]).unwrap_or_default();
        let mut answer = html_to_text(&answer_html);
        let standard_answer =
            direct_string(item, &["standardAnswer"]).unwrap_or_default();
        let mut answer_url = normalize_img_url(&standard_answer);
        if answer.is_empty() && answer_url.is_empty() && !standard_answer.is_empty() {
            answer = html_to_text(&standard_answer);
        }
        let analysis_html = direct_string(item, &["analysisHtml", "analysis"]).unwrap_or_default();
        let analysis = html_to_text(&analysis_html);
        let topic_img_url = normalize_img_url(
            &direct_string(item, &["topicImgUrl", "topicImg"]).unwrap_or_default(),
        );
        let analysis_img_url = normalize_img_url(
            &direct_string(item, &["topicAnalysisImgUrl", "analysisImgUrl"]).unwrap_or_default(),
        );
        let mut answer_images: Vec<String> = Vec::new();
        if let Some(raw) = item.get("imageAnswer") {
            collect_image_urls(&parse_embedded_json(raw), &mut answer_images);
        }
        if answer_url.is_empty() && answer_images.len() == 1 {
            answer_url = answer_images[0].clone();
        }
        let score = direct_f64(item, &["score", "userScore"]);
        let full = direct_f64(item, &["standardScore", "fullScore"]);
        let is_correct = direct_bool(item, &["beCorrect", "isCorrect"]);
        topics.push(json!({
            "title": title,
            "score": score.map(num_json).unwrap_or(Value::Null),
            "standardScore": full.map(num_json).unwrap_or(Value::Null),
            "content": content,
            "answer": answer,
            "analysis": analysis,
            "answerUrl": answer_url,
            "answerImages": answer_images,
            "topicImgUrl": topic_img_url,
            "analysisImgUrl": analysis_img_url,
            "isCorrect": is_correct.unwrap_or(false),
            "paperName": direct_string(item, &["paperName", "topicSourcePaperName"]).unwrap_or_default(),
            "subjectName": direct_string(item, &["subjectName"]).unwrap_or_default(),
            "difficulty": direct_f64(item, &["difficultyValue", "difficulty"]).map(num_json).unwrap_or(Value::Null),
            "classScoreRate": direct_f64(item, &["classScoreRate"]).map(num_json).unwrap_or(Value::Null),
        }));
    }

    with_state(|s| {
        s.last_action = format!("errorbook（{} 题）", topics.len());
    });
    render_current();
    Ok(json!({ "topics": topics }))
}

fn normalize_ms(value: Option<f64>) -> Value {
    match value {
        Some(v) if v > 0.0 => {
            let ms = if v < 1_000_000_000_000.0 {
                (v * 1000.0).round()
            } else {
                v.round()
            };
            json!(ms as u64)
        }
        _ => Value::Null,
    }
}

fn homework_item_to_json(item: &Value, completed: bool) -> Option<Value> {
    if !item.is_object() {
        return None;
    }
    let id = direct_string(item, &["hwId", "id", "stuHwId"]).unwrap_or_default();
    let title =
        direct_string(item, &["hwTitle", "title", "name"]).unwrap_or_else(|| "未命名作业".into());
    if id.is_empty() && title.is_empty() {
        return None;
    }
    let type_dto = item
        .get("homeWorkTypeDTO")
        .or_else(|| item.get("homeworkTypeDTO"))
        .or_else(|| item.get("typeDTO"));
    let type_name = type_dto
        .and_then(|t| direct_string(t, &["typeName", "name"]))
        .or_else(|| direct_string(item, &["homeworkTypeName", "typeName"]))
        .unwrap_or_else(|| "作业".into());
    let type_code = type_dto
        .and_then(|t| direct_string(t, &["typeCode", "code"]))
        .or_else(|| direct_string(item, &["homeworkTypeCode", "typeCode"]))
        .unwrap_or_default();
    let subject = direct_string(item, &["subjectName", "courseName", "subject"]).or_else(|| {
        item.get("subject")
            .and_then(|s| direct_string(s, &["name", "subjectName"]))
    });
    Some(json!({
        "id": id,
        "title": title,
        "typeName": type_name,
        "typeCode": type_code,
        "subject": subject.unwrap_or_default(),
        "beginTime": normalize_ms(direct_f64(item, &["beginTime", "startTime"])),
        "endTime": normalize_ms(direct_f64(item, &["endTime", "deadline", "expireTime"])),
        "createTime": normalize_ms(direct_f64(item, &["createTime"])),
        "allowMakeup": direct_bool(item, &["isAllowMakeup", "allowMakeup"]).unwrap_or(false),
        "classId": direct_string(item, &["classId"]).unwrap_or_default(),
        "stuHwId": direct_string(item, &["stuHwId"]).unwrap_or_default(),
        "completed": completed,
    }))
}

fn mhw_code(v: &Value) -> i64 {
    let raw = v.get("code").or_else(|| v.get("errorCode"));
    match raw {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(-1),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(-1),
        _ => 0,
    }
}

fn fetch_homework_page(session: &Session, completed: bool, page_index: u32) -> Result<Vec<Value>, String> {
    // 新版学生端作业接口：pageIndex 从 2 起，createTime 传当前毫秒时间戳，
    // 成功响应为 {"code":200,"info":"操作成功","result":{...}}。
    let url = format!(
        "https://mhw.zhixue.com/homework_middle_service/stuapp/getStudentHomeWorkList?pageIndex={}&completeStatus={}&pageSize=30&subjectCode=-1&token={}&createTime={}",
        page_index,
        if completed { 1 } else { 0 },
        url_encode(&session.xtoken),
        now_ms()
    );
    let r = zhixue_get_abs(&url, session, true, "https://mhw.zhixue.com/")?;
    let v = parse_json(&r.body).map_err(|_| "在线作业接口返回异常（可能尚未开放或登录已失效）".to_string())?;
    let code = mhw_code(&v);
    if code != 0 && code != 200 {
        let info = v
            .get("info")
            .or_else(|| v.get("errorInfo"))
            .or_else(|| v.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let looks_unauthed = code == 3001
            || code == 3002
            || code == 401
            || info.contains("token")
            || info.contains("登录");
        if looks_unauthed {
            return Err(format!(
                "智学网登录已失效（{}），请在 AstroBox 的「腕上智学网助手」重新登录",
                if info.is_empty() { "token 过期" } else { info.as_str() }
            ));
        }
        return Err(format!(
            "获取在线作业失败（{}）",
            if info.is_empty() { format!("错误码 {code}") } else { info }
        ));
    }
    let result = v.get("result").cloned().unwrap_or(Value::Null);
    let list = result
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(list
        .iter()
        .filter_map(|item| homework_item_to_json(item, completed))
        .collect())
}

fn fetch_homework_list(session: &Session, completed: bool) -> Result<Vec<Value>, String> {
    fetch_homework_page(session, completed, 2)
}

fn api_homeworks() -> Result<Value, String> {
    let mut session = with_state(|s| s.session.clone()).ok_or_else(|| {
        "尚未登录智学网，请先在 AstroBox 的「腕上智学网助手」里输入账号密码登录".to_string()
    })?;
    ensure_xtoken(&mut session)?;
    let pending = fetch_homework_list(&session, false)?;
    let completed = fetch_homework_list(&session, true).unwrap_or_default();
    with_state(|s| {
        s.last_action = format!("homeworks（{} 未完成 / {} 已完成）", pending.len(), completed.len());
    });
    render_current();
    Ok(json!({
        "pending": pending,
        "completed": completed,
        "fetchedAt": now_ms() as u64,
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
        "papers" => api_papers(&payload),
        "checksheet" => api_checksheet(&payload),
        "errorbook" => api_errorbook(&payload),
        "homeworks" => api_homeworks(),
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
                    "手环上还没有安装「腕上智学网」快应用：请先在 AstroBox 的应用管理里安装 dist/腕上智学网.rpk",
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
        EVT_ACCOUNT_INPUT => {
            let value = payload.value.unwrap_or_default();
            with_state(|s| s.account_input = value);
        }
        EVT_PASSWORD_INPUT => {
            let value = payload.value.unwrap_or_default();
            with_state(|s| s.password_input = value);
        }
        EVT_CAPTCHA_INPUT => {
            let value = payload.value.unwrap_or_default();
            with_state(|s| s.captcha_input = value);
        }
        EVT_REFRESH_CAPTCHA => {
            match refresh_captcha_inner() {
                Ok(()) => with_state(|s| s.notice = None),
                Err(e) => set_notice(false, e),
            }
            render_current();
        }
        EVT_PASSWORD_LOGIN => {
            let (account, password, captcha_code, captcha_id, captcha_cookie, device_id) = with_state(|s| {
                (
                    s.account_input.clone(),
                    s.password_input.clone(),
                    s.captcha_input.clone(),
                    s.captcha_id.clone(),
                    s.captcha_cookie.clone(),
                    s.device_id.clone(),
                )
            });
            let submitted_server = !account.trim().is_empty()
                && !password.is_empty()
                && !captcha_code.trim().is_empty()
                && !captcha_id.is_empty()
                && !captcha_cookie.is_empty();
            if let Err(e) = api_login_password(&json!({
                "account": account,
                "password": password,
                "captchaCode": captcha_code,
                "captchaId": captcha_id,
                "captchaCookie": captcha_cookie,
                "deviceId": device_id,
            })) {
                set_notice(false, e);
                if submitted_server {
                    let _ = refresh_captcha_inner();
                }
                render_current();
            }
        }
        EVT_LOGOUT => {
            let _ = api_logout();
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
        // 取实际渲染区尺寸，让白色页面铺满整页而不是缩成内容高度的一小块。
        let size = astrobox_ng_wit::block_on(std::future::IntoFuture::into_future(
            ui_v3::get_render_size(),
        ));
        with_state(|s| {
            if size.width > 0 {
                s.render_width = size.width;
            }
            if size.height > 0 {
                s.render_height = size.height;
            }
        });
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