//! 腕上智学网助手 —— AstroBox 插件（WASM / wasm32-wasip2）
//!
//! 手环（Vela 快应用）没有 @system.fetch，拿不到外网，只能通过
//! @system.interconnect 把请求发给电脑/手机上运行着的 AstroBox，
//! 由本插件用 WASI HTTP 代为访问智学网「学情报告」接口，再把结果按 JSON 回传给手环。
//!
//! 协议（与 src/common/zhixueClient.js 保持一致）：
//!   手环 -> 插件：{ v: 1, type: "request", id, action, payload }
//!   插件 -> 手环：{ v: 1, type: "response", id, ok, result | error }
//!
//! action 一览：
//!   ping    -> { pong: true }
//!   login   -> payload { loginName, password } 或 { cookie }
//!              -> { student: { name, school, clazz, loginName } }
//!   logout  -> {}
//!   exams   -> {} -> { exams: [ { id, name, date, status, isFinal } ] }
//!   report  -> { examId } -> { report: { examId, examName, date, totalScore,
//!                                      standardScore, classRank, gradeRank,
//!                                      subjects: [ { name, score, standardScore } ] } }
//!
//! ⚠️ 说明：智学网学生端的账号密码登录走 open.changyan.com 的 SSO + 极验验证码，
//!    在无浏览器、无人工交互的 WASI 插件里无法可靠完成。因此在线模式采用
//!    「浏览器 Cookie」方式：在电脑浏览器登录 zhixue.com 后，把 Cookie 交给插件
//!    （payload.cookie）。接口的 JSON 字段名以实际抓包为准，个别字段名不同时
//!    只需调整下方 `pick_*` 系列函数的候选键即可。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use astrobox_ng_wit::astrobox::psys_host::interconnect;
use astrobox_ng_wit::astrobox::psys_host::register;
use astrobox_ng_wit::astrobox::psys_host::ui_v3::{self, Element, ElementType, FlexDirection};
use astrobox_ng_wit::export;
use astrobox_ng_wit::exports::astrobox::psys_plugin::event_v3::{EventType, Guest as EventGuest};
use astrobox_ng_wit::exports::astrobox::psys_plugin::lifecycle::Guest as LifecycleGuest;
use md5::{Digest, Md5};
use serde_json::{Value, json};
use waki::{Client as HttpClient, Method as HttpMethod};

/// 手环端快应用的包名（与 src/manifest.json 的 package 一致）
const PACKAGE_NAME: &str = "com.wrist.zhixue";
const PROTOCOL_VERSION: u64 = 1;
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// 智学网 Web 端固定的盐值：authtoken = md5(guid + timestamp + SALT)
const AUTH_SALT: &str = "iflytek!@#123student";
const ZHIXUE_ORIGIN: &str = "https://www.zhixue.com";

struct Plugin;

#[derive(Default, Clone)]
struct Session {
    cookie: String,
    guid: String,
    xtoken: String,
    student: Option<Value>,
}

#[derive(Default)]
struct AppState {
    element_id: Option<String>,
    student: Option<Value>,
    status: String,
    last_action: String,
    error: Option<String>,
    session: Option<Session>,
    selected_device: Option<String>,
    handled: u64,
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

fn state() -> &'static Mutex<AppState> {
    STATE.get_or_init(|| {
        Mutex::new(AppState {
            status: "等待手环「腕上智学网」连接...".into(),
            last_action: "尚无请求".into(),
            ..Default::default()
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

// ---------------------------------------------------------------- 插件控制台小界面

fn label(text: impl Into<String>, color: &str, size: u32) -> Element {
    let text = text.into();
    Element::new(ElementType::P, Some(&text))
        .text_color(color)
        .size(size)
}

fn render_current() {
    let element_id = with_state(|s| s.element_id.clone());
    if let Some(id) = element_id {
        render(&id);
    }
}

fn render(element_id: &str) {
    let (status, last, error, handled) = with_state(|s| {
        (s.status.clone(), s.last_action.clone(), s.error.clone(), s.handled)
    });

    let header = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(4)
        .child(label("腕上智学网助手", "#FFFFFF", 18))
        .child(label(
            "把智学网「学情报告」下发给小米手环上的腕上智学网快应用",
            "#94A3B8",
            12,
        ));

    let card = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .gap(4)
        .padding(10)
        .radius(8)
        .bg("#131C2E")
        .width_full()
        .child(label(format!("状态：{status}"), "#38BDF8", 13))
        .child(label(format!("最近请求：{last}"), "#94A3B8", 12))
        .child(label(format!("已处理请求：{handled}"), "#94A3B8", 12));

    let mut root = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .min_height(240)
        .padding(12)
        .gap(10)
        .bg("#0B1120")
        .text_color("#F8FAFC")
        .child(header)
        .child(card);

    if let Some(err) = error {
        root = root.child(
            Element::new(ElementType::Div, Some(&err))
                .padding(10)
                .radius(6)
                .bg("#3B1522")
                .text_color("#FDA4AF")
                .width_full(),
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

// ---------------------------------------------------------------- 通用 JSON 取值助手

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
                        Value::Number(n) => return n.as_f64(),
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

/// 递归找第一个「包含指定键」的对象数组（智学网的列表字段名在不同接口里叫法不一）
fn find_object_array<'a>(v: &'a Value, required_key: &str) -> Option<&'a Vec<Value>> {
    match v {
        Value::Object(map) => {
            for (_, child) in map {
                if let Some(found) = find_object_array(child, required_key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            if arr.iter().any(|item| item.get(required_key).is_some()) {
                return Some(arr);
            }
            arr.iter().find_map(|c| find_object_array(c, required_key))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- 智学网 HTTP

struct HttpText {
    status: u16,
    body: String,
}

fn zhixue_get(path_and_query: &str, session: &Session) -> Result<HttpText, String> {
    let url = format!("{ZHIXUE_ORIGIN}{path_and_query}");
    let ts = now_ms().to_string();
    let authtoken = md5_hex(&format!("{}{}{}", session.guid, ts, AUTH_SALT));

    let mut req = HttpClient::new()
        .request(HttpMethod::Get, &url)
        .connect_timeout(Duration::from_secs(10))
        .header("User-Agent", UA)
        .header("Accept", "application/json, text/plain, */*")
        .header("Referer", "https://www.zhixue.com/")
        .header("Cookie", &session.cookie)
        .header("authbizcode", "1002")
        .header("authguid", &session.guid)
        .header("authtimestamp", &ts)
        .header("authtoken", &authtoken);
    if !session.xtoken.is_empty() {
        req = req.header("XToken", &session.xtoken);
    }

    let resp = req.send().map_err(|e| format!("网络请求失败：{e}"))?;
    let status = resp.status_code();
    let bytes = resp.body().map_err(|e| format!("读取响应失败：{e}"))?;
    let body = String::from_utf8_lossy(&bytes).into_owned();
    if status >= 400 {
        return Err(format!("智学网返回 HTTP {status}（Cookie 可能已失效）"));
    }
    Ok(HttpText { status, body })
}

fn parse_json(body: &str) -> Result<Value, String> {
    serde_json::from_str(body).map_err(|_| "智学网响应不是合法 JSON（Cookie 可能已失效）".to_string())
}

/// 拿到 XToken（失败不致命，后续请求仍可带 Cookie 尝试）
fn fetch_xtoken(session: &Session) -> Option<String> {
    let r = zhixue_get("/container/app/token/getToken", session).ok()?;
    let v = parse_json(&r.body).ok()?;
    find_string(&v, &["token", "XToken", "xtoken", "data"])
}

fn fetch_student(session: &Session) -> Result<Value, String> {
    let r = zhixue_get("/container/container/student/account/", session)?;
    let v = parse_json(&r.body)?;
    let name = find_string(&v, &["name", "realName", "userName"]).unwrap_or_default();
    if name.is_empty() {
        return Err("无法从智学网账号接口读取学生信息（Cookie 可能已失效）".into());
    }
    let school = find_string(&v, &["schoolName", "school_name", "school"]).unwrap_or_default();
    let clazz = find_string(&v, &["className", "class_name", "clazz", "class"]).unwrap_or_default();
    Ok(json!({ "name": name, "school": school, "clazz": clazz }))
}

fn api_login(payload: &Value) -> Result<Value, String> {
    let cookie = payload
        .get("cookie")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if cookie.is_empty() {
        return Err("智学网账号密码登录需要过极验验证码，插件无法直接完成；请在电脑浏览器登录 zhixue.com 后把 Cookie 交给插件（login 请求的 payload.cookie）".into());
    }
    let guid = payload
        .get("guid")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            // 没有现成 guid 时用时间戳生成的确定性串，保持同一会话稳定
            md5_hex(&format!("zhixue-guid-{}", now_ms()))
        });

    let mut session = Session {
        cookie,
        guid,
        xtoken: String::new(),
        student: None,
    };
    if let Some(t) = fetch_xtoken(&session) {
        session.xtoken = t;
    }
    let student = fetch_student(&session)?;
    let name = student.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    session.student = Some(student.clone());
    with_state(|s| {
        s.session = Some(session);
        s.student = Some(student.clone());
        s.status = format!("已登录：{name}");
    });
    Ok(json!({ "student": student }))
}

fn api_logout() -> Result<Value, String> {
    with_state(|s| {
        s.session = None;
        s.student = None;
        s.status = "已退出登录".into();
    });
    Ok(json!({}))
}

fn api_exams() -> Result<Value, String> {
    let session = with_state(|s| s.session.clone())
        .ok_or_else(|| "尚未登录智学网".to_string())?;
    let r = zhixue_get(
        "/zhixuebao/report/exam/getUserExamList?pageIndex=1&pageSize=30&startSchoolYear=&endSchoolYear=",
        &session,
    )?;
    let v = parse_json(&r.body)?;
    let arr = find_object_array(&v, "examId").ok_or_else(|| "智学网返回的考试列表为空".to_string())?;

    let mut exams = Vec::new();
    for item in arr {
        let id = item
            .get("examId")
            .map(|x| match x {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
            .unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let name = find_string(item, &["examName", "name"]).unwrap_or_else(|| "未命名考试".into());
        let date = find_string(item, &["startTime", "examDate", "createTime", "date"]).unwrap_or_default();
        let date = short_date(&date);
        let status = find_string(item, &["statusName", "status", "stateName"]).unwrap_or_default();
        let name_lower = name.to_lowercase();
        let is_final = name.contains("期末") || name_lower.contains("final");
        exams.push(json!({
            "id": id,
            "name": name,
            "date": date,
            "status": status,
            "isFinal": is_final,
        }));
    }
    with_state(|s| {
        s.status = format!("已下发 {} 场考试", exams.len());
    });
    Ok(json!({ "exams": exams }))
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
    let session = with_state(|s| s.session.clone())
        .ok_or_else(|| "尚未登录智学网".to_string())?;
    let r = zhixue_get(
        &format!("/zhixuebao/report/exam/getReportMain?examId={exam_id}"),
        &session,
    )?;
    let v = parse_json(&r.body)?;

    let exam_name = find_string(&v, &["examName", "name"]).unwrap_or_default();
    let date = short_date(&find_string(&v, &["startTime", "examDate", "date"]).unwrap_or_default());
    let total_score = find_f64(&v, &["totalScore", "score"]);
    let standard_score = find_f64(&v, &["standardScore", "fullScore", "totalFullScore"]);
    let class_rank = find_f64(&v, &["classRank", "classRanking"]).unwrap_or(0.0);
    let grade_rank = find_f64(&v, &["gradeRank", "schoolRank", "gradeRanking"]).unwrap_or(0.0);

    let mut subjects = Vec::new();
    let subject_list = find_object_array(&v, "standardScore")
        .or_else(|| find_object_array(&v, "subjectName"))
        .or_else(|| find_object_array(&v, "paperName"));
    if let Some(list) = subject_list {
        for item in list {
            let name = find_string(item, &["subjectName", "paperName", "name"]).unwrap_or_default();
            let score = find_f64(item, &["score", "totalScore", "getScore"]).unwrap_or(0.0);
            let full = find_f64(item, &["standardScore", "fullScore", "totalFullScore"]).unwrap_or(0.0);
            let grade = find_string(item, &["grade", "level"]).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            subjects.push(json!({
                "name": name,
                "score": score,
                "standardScore": full,
                "grade": grade,
            }));
        }
    }

    with_state(|s| {
        s.status = format!("已下发送达报告：{exam_name}");
    });

    Ok(json!({
        "report": {
            "examId": exam_id,
            "examName": exam_name,
            "date": date,
            "totalScore": total_score,
            "standardScore": standard_score,
            "classRank": class_rank,
            "gradeRank": grade_rank,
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
        let pong = json!({
            "v": PROTOCOL_VERSION, "type": "response", "id": id, "ok": true,
            "result": { "pong": true, "plugin": "腕上智学网助手" }
        })
        .to_string();
        let _ = send_qaic_with_retry(&addr, &pong).await;
        return Ok(());
    }

    let outcome = match action.as_str() {
        "login" => api_login(&payload),
        "logout" => api_logout(),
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
    let devices = astrobox_ng_wit::astrobox::psys_host::device::get_connected_device_list().await;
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
        s.status = if devices.is_empty() {
            "等待手环连接...".into()
        } else if reg_count > 0 {
            format!("已就绪（{reg_count} 台设备）")
        } else {
            "设备已连接，通道注册失败".into()
        };
    });
    render_current();
    if schedule_retry && devices.is_empty() {
        let _ = astrobox_ng_wit::astrobox::psys_host::timer::set_timeout(
            3_000,
            "wrist-zhixue-discovery",
        )
        .await;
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
            with_state(|s| s.error = Some(err));
            render_current();
        }
        astrobox_ng_wit::spawn(async move {
            let _ = writer.write(String::new()).await;
        });
        reader
    }

    fn on_ui_event_v3(
        _event_id: String,
        _event: astrobox_ng_wit::astrobox::psys_host::ui_v3::Event,
        _event_payload: String,
    ) -> astrobox_ng_wit::FutureReader<String> {
        let (writer, reader) = astrobox_ng_wit::wit_future::new::<String>(String::new);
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