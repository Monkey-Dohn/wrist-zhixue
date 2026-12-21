# 腕上智学网

适配 **小米手环 11（Vela 快应用，212×520）** 的智学网「学情报告」小应用。

只保留智学网里最有用的那一块：**学情报告**（考试列表 → 考试报告：总分、班级/年级排名、各科成绩），
并把**学生账户**固定放在首页最顶上。打开手环就能看考试报告。

| 首页（学生账户置顶 + 学情报告） | 考试报告 | 登录页 · 内置数字键盘 |
| --- | --- | --- |
| ![首页](docs/screenshots/01-home.png) | ![考试报告](docs/screenshots/02-report.png) | ![键盘](docs/screenshots/03-keyboard.png) |

> 没有账号也能体验：首页点「先看演示数据」（或登录页「用演示数据体验」），
> 会加载内置的虚构学生与 4 场示例考试，全程本地离线。

---

## 功能

- **学生账户**（首页最顶部卡片）：头像、姓名、学校 · 班级；右上角「登录 / 切换」进入学生账户页。
- **学情报告**：考试卡片列表（期末/考试徽标、考试名称、日期 · 状态）→ 点开查看 **考试报告**：
  - 考试名称与日期
  - 总分 / 满分
  - 班级排名、年级排名
  - 各科成绩（科目色点、得分、满分）
- **登录页**：账号 + 密码输入，自带 212px 宽三态键盘（数字 / 字母 / 符号），可切换演示模式、退出登录。
- **两种数据来源**：
  - `demo` 演示模式：内置 `src/common/mockData.js`，离线可用；
  - `online` 在线模式：通过 **AstroBox 插件「腕上智学网助手」** 代为访问智学网（手环本身没有 `@system.fetch`，不能直接联网）。

## 目录结构

```
腕上智学网/
├─ src/                       Vela 快应用源码（aiot-toolkit 工程）
│  ├─ manifest.json           包名 com.wrist.zhixue，入口 pages/index，屏幕设计宽度 212
│  ├─ app.ux                  全局服务单例（createZhixueService）
│  ├─ common/
│  │  ├─ app.css              公共样式（212×520，顶部/底部 56px 安全区）
│  │  ├─ mockData.js          演示数据
│  │  ├─ zhixueClient.js      @system.interconnect 客户端（JSON 请求/响应 + ping）
│  │  ├─ zhixueService.js     状态机：guest / demo / online，本地会话持久化
│  │  └─ logo.png             应用图标
│  ├─ components/CompactKeyboard.ux   212px 宽内置键盘（数字/字母/符号）
│  └─ pages/
│     ├─ index/               首页：学生账户卡 + 学情报告考试列表
│     ├─ login/               学生账户登录页（账号/密码/演示/退出）
│     └─ report/              考试报告页（总分/排名/各科成绩）
├─ scripts/build-rpk.cjs      一键构建脚本（aiot-toolkit）→ dist/腕上智学网.build.rpk
├─ plugin/                    AstroBox 插件（Rust / wasm32-wasip2）源码
├─ docs/screenshots/          模拟器截图
├─ package.json / package-lock.json
└─ LICENSE (MIT)
```

## 构建快应用（.rpk）

要求：Node.js 18+（开发时使用 Node 22）。

```powershell
npm install
node scripts/build-rpk.cjs --mode build     # 产物：dist\腕上智学网.build.rpk
```

构建由小米官方 `aiot-toolkit` 完成；`manifest.json` 里 `deviceTypeList: ["watch"]`、`designWidth: 212`。

### 在模拟器里安装

用 AIoT-IDE（Vela 模拟器）新建 212×520 手环模拟器（皮肤 `xiaomi_band_10`，同为 212×520 / 320dpi），然后：

```powershell
adb push dist\腕上智学网.build.rpk /data/app/com.wrist.zhixue.rpk
adb shell pm install /data/app/com.wrist.zhixue.rpk     # onInstallResult: com.wrist.zhixue(success 0)
adb shell am start com.wrist.zhixue
```

### 在真机（小米手环 11）上安装

`.rpk` 可以通过 AstroBox 的第三方应用安装能力（`thirdpartyapp`）或小米手环的快应用安装工具装进手环；
装好后在手表应用列表里找到「腕上智学网」即可。

## 在线模式：AstroBox 插件「腕上智学网助手」

手环（Vela）没有 `@system.fetch`，联网请求必须由手机/电脑上的 AstroBox 插件代为完成：

```
手环快应用（@system.interconnect）
        │  { v:1, type:"request", id, action, payload }
        ▼
AstroBox 插件 腕上智学网助手（WASM，waki WASI HTTP）
        │  访问 zhixue.com 学情报告接口
        ▼
   { v:1, type:"response", id, ok:true, result } / { ok:false, error }
```

支持 action：`ping` / `login` / `logout` / `exams` / `report`。
协议实现见 `src/common/zhixueClient.js` 与 `plugin/src/lib.rs`。

### 编译插件（需要 Rust）

```powershell
rustup target add wasm32-wasip2
powershell -ExecutionPolicy Bypass -File plugin\build.ps1
# 产物：plugin\dist\WristZhixue-0.1.0.abp（安装进 AstroBox 即可）
```

### ⚠️ 已知限制（请先读）

- **账号密码登录**：智学网学生端的账号密码登录走 `open.changyan.com` 的 SSO，并可能触发极验验证码，
  WASI 插件里无法完成。插件当前只接受 **浏览器 Cookie** 方式登录（`login` 的 `payload.cookie`），
  手环端登录页目前只收集账号/密码，所以**在线模式尚未与手环端界面打通**；
- 智学网接口的 JSON 字段名是按公开资料整理的（解析函数为宽松匹配），**未在真实账号上验证**，
  实际字段不同时调整 `plugin/src/lib.rs` 里的 `find_string / find_f64` 候选键即可；
- 快应用端（界面、演示数据、交互、滚动、登录页与键盘）已在 212×520 Vela 模拟器中完整实测。

## 许可

[MIT](LICENSE)