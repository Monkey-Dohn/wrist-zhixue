# 腕上智学网

适配 **小米手环 10 / 手环 11（Vela 快应用，212×520）** 的智学网「学情报告」小应用。

界面采用智学网官方白绿配色与官方猫头鹰 Ai 应用图标，只保留智学网里最有用的那一块：**学情报告**
（考试列表 → 考试报告：总分、排名、各科成绩、较上次趋势），并把**学生账户**固定放在首页最顶上。
在电脑 AstroBox 的配套插件里导入一次智学网登录状态，手环上就能直接打开真实考试报告；
**同步一次后，离开手机（断开 AstroBox）也能离线查看全部成绩**。

手环 10 与手环 11 分别提供一个安装包：

| 设备 | 系统 | 安装包 | 构建方式 |
| --- | --- | --- | --- |
| 小米手环 10 | Vela 4 | `dist\腕上智学网-手环10.build.rpk` | `npm run build:band10` |
| 小米手环 11 | Vela 5 | `dist\腕上智学网.build.rpk` | `npm run build` |

| 首页（学生账户置顶 + 学情报告） | 考试报告（较上次趋势） | 各科成绩（逐科涨跌） |
| --- | --- | --- |
| ![首页](docs/screenshots/01-home.png) | ![考试报告](docs/screenshots/02-report.png) | ![各科成绩](docs/screenshots/04-report-subjects.png) |

手环 10（Vela 4 模拟器）实际运行画面：

| 首页考试列表 | 考试报告 | 学生账户页 |
| --- | --- | --- |
| ![手环10首页](docs/screenshots/03-running-home.png) | ![手环10报告](docs/screenshots/03-running-report.png) | ![手环10学生账户](docs/screenshots/05-login-band10.png) |

> 没有账号也能体验：首页点「先看演示数据」（或学生账户页「用演示数据体验」），
> 会加载内置的虚构学生与 4 场示例考试，全程本地离线（演示数据也会显示较上次趋势与各科涨跌）。

---

## 功能

- **学生账户**（首页最顶部卡片）：头像、姓名、学校 · 班级；右上角「登录 / 切换」进入学生账户页。
- **学情报告**：考试卡片列表（不显示考试徽标，考试名最多 3 行尽量完整显示，日期 · 状态）→ 点开查看 **考试报告**：
  - 考试名称与日期
  - 总分 / 满分
  - 班级排名、年级排名（智学网接口直接返回排名时才显示）
  - **较上次**离线趋势卡：**每科各自和更早的「同科、同满分」考试比较**（22/60 不会去和 62/100 直接相减）；总分与班级名次只在更早一场的科目集合、总分满分都完全一致时才比较，并显示进步最大 / 退步最多科目
  - 各科成绩（科目色点、得分、满分，以及逐科 `↑3` / `↓2` / `持平` 涨跌标记）
- **离线优先（v1.2.0）**：
  - 同步时把学生信息、考试列表、**每场考试的报告**全量下载并写入手环本地存储（带 `syncedAt` 时间戳）；
  - 同步结果按考试 id 去重，最多保留最近 **20 场**；换账号或退出登录自动清空旧缓存；
  - 页面先读缓存秒开，插件在线时再后台刷新；离线时不报错，首页底部显示「离线 · 更新于 12-20 18:30」；
  - 首页在学生账户已登录且插件在线时自动后台同步（距上次同步超过 30 分钟才刷新，不是实时推送）。
- **学生账户页**：当前账户卡片、登录引导（在电脑 AstroBox 插件里导入 Cookie）、「刷新登录状态」、
  **「同步全部成绩」**（显示进度 `x/N`、上次同步时间、已缓存场数）、「用演示数据体验」、「退出登录」、插件连接状态。
- **三种数据来源**：
  - `guest` 未登录：学生账户显示「未登录」，提示登录方法；
  - `demo` 演示模式：内置 `src/common/mockData.js`，离线可用；
  - `online` 在线模式：通过 **AstroBox 插件「腕上智学网助手」** 代为访问智学网（手环本身没有 `@system.fetch`，不能直接联网）。

## 没有手机的住校生怎么用（离线优先）

手环本身不能联网，联网的是 **AstroBox 宿主（电脑或手机上的 AstroBox + 插件）**。所以「没有手机」的用法是：

1. 在有网络的电脑（或手机）上打开 AstroBox，装好「腕上智学网助手」并导入一次 Cookie；
2. 手环通过蓝牙连上这台 AstroBox，打开「腕上智学网」，首次登录后会**自动同步全部成绩**；
   也可以进学生账户页点「同步全部成绩」，看到「正在同步 x/N…」直到完成（上次同步时间会更新）；
3. **之后断开 AstroBox、不带手机**：首页显示「离线 · 更新于 MM-DD HH:mm」，考试列表、每场考试报告、
   较上次趋势、各科涨跌全部来自手环本地缓存，照常可看；
4. 下次再连上 AstroBox 时，手环会自动增量刷新（30 分钟内不重复拉取）；也可手动点「同步全部成绩」。

> 说明：数据是**上次同步时的快照**，不会实时更新；新出的考试成绩需要再连一次 AstroBox 同步。
> 退出登录或在插件里换账号后，旧账号缓存会被清空，避免看到别人的成绩。

## 在线模式怎么用（三步）

> 智学网学生端的账号密码登录走 `open.changyan.com` 的 SSO 并会触发极验验证码，
> 无法在硬件资源有限的手环侧完成；所以**登录在电脑上做一次**，手环只向插件要数据。

1. **电脑上准备插件**
   - 安装 [AstroBox](https://abox.run/)（实测 2.2.6）并让手环连上 AstroBox（真机）；
   - 安装配套插件：把 `plugin/dist/` 里的 `manifest.json`、`icon.png`、`wrist_zhixue_plugin.wasm`
     放进 `%APPDATA%\moe.astralsight.astrobox\plugins\腕上智学网助手\`，
     或直接把 `plugin/dist/WristZhixue-0.2.0.abp` 导入 AstroBox。
2. **在插件里导入智学网登录状态**
   - 打开 AstroBox 里「腕上智学网助手」插件页；
   - 点「打开智学网登录」，在浏览器里登录学生账号（可能需要过验证码）；
   - 按 F12 → Network，点任意一条 `zhixue.com` 请求 → 复制请求头里 `Cookie` 这一整行的值
     （或右键 → Copy → Copy as cURL 整段复制，插件会自动截取其中的 Cookie）；
   - 回到插件，把内容粘到输入框（或点「读取剪贴板」），点「导入并登录」，
     看到「已登录智学网：某某」即成功。
3. **回到手环**
   - 打开「腕上智学网」，首页学生账户会自动变成真实学生信息，并自动开始「同步全部成绩」；
   - 若没自动刷新：进学生账户页点「刷新登录状态」，登录成功后会接着自动同步全部成绩；
   - 同步完成后，首页列出全部考试；点任意一场考试即可看考试报告（离线也能看）；
   - 手动重同步：学生账户页点「同步全部成绩」。

> 退出：手环学生账户页点「退出登录」，或插件页点「退出登录」。
> 说明：AstroBox 插件接口（astrobox-ng-wit 0.3.1）没有浏览器 / Cookie 读取能力，无法替用户自动抓 Cookie，
> 所以仍需在电脑浏览器里登录一次并复制 Cookie 到插件。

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
│  │  ├─ zhixueService.js     状态机：guest / demo / online + 离线缓存 + 全量同步 + 离线趋势
│  │  └─ logo.png             应用图标
│  ├─ components/CompactKeyboard.ux   旧版登录页用的内置键盘（v1.1.0 起已弃用，保留备查）
│  └─ pages/
│     ├─ index/               首页：学生账户卡 + 学情报告考试列表 + 同步/离线状态
│     ├─ login/               学生账户页（当前账户 / 登录引导 / 刷新登录状态 / 同步全部成绩 / 演示 / 退出）
│     └─ report/              考试报告页（总分/排名/较上次趋势/各科成绩与逐科涨跌）
├─ scripts/build-rpk.cjs      一键构建脚本（aiot-toolkit）→ dist/腕上智学网.build.rpk / 腕上智学网-手环10.build.rpk
├─ plugin/                    AstroBox 插件（Rust / wasm32-wasip2）源码
│  ├─ src/lib.rs              WASI HTTP 访问智学网 + interconnect 协议 + 插件控制台界面
│  ├─ build.ps1               插件打包脚本（→ plugin/dist/*.wasm、*.abp）
│  ├─ manifest.json / Cargo.toml / icon.png
├─ docs/screenshots/          模拟器截图
├─ package.json / package-lock.json
└─ LICENSE (MIT)
```

## 构建快应用（.rpk）

要求：Node.js 18+（开发时使用 Node 22）。

```powershell
npm install
node scripts/build-rpk.cjs --mode build                  # 手环 11 / Vela 5 → dist\腕上智学网.build.rpk
node scripts/build-rpk.cjs --mode build --target band10  # 手环 10 / Vela 4 → dist\腕上智学网-手环10.build.rpk
# 或 npm run build / npm run build:band10
```

构建由小米官方 `aiot-toolkit` 完成。主工程 `manifest.json` 保持 `designWidth: 212`（手环 11 / Vela 5 口径）；
手环 10 构建目标会在临时目录里复制一份源码并把 `designWidth` 改为 `466`（实测 Vela 4 预置镜像以 466 为像素换算基准，
设 466 才能让 212×520 设计稿 1:1 呈现），不改动主工程 `src/`，因此两个安装包互不影响。

### 在模拟器里安装

用 AIoT-IDE（Vela 模拟器）新建 212×520 手环模拟器：

- 手环 11：Vela 5 镜像（皮肤 `xiaomi_band_10`，212×520 / 320dpi）；
- 手环 10：Vela 4 镜像（如 `vela-pre-4.0`，同样是 212×520 / 320dpi，`hw.device.flavor=band`）。

```powershell
# 手环 11 用标准包；手环 10 换用手环10包（同样 push 到 /data/app/com.wrist.zhixue.rpk）
adb push dist\腕上智学网.build.rpk /data/app/com.wrist.zhixue.rpk
adb shell pm install /data/app/com.wrist.zhixue.rpk     # onInstallResult: com.wrist.zhixue(success 0)
adb shell am start com.wrist.zhixue
```

> 手环 10 的 Vela 4 模拟器如遇 `msq open failed`（quickapp 服务没起来），检查 `/data/nobusiness` 是否存在：
> 存在时系统会跳过 miwear/quickapp，可先 `mv /data/nobusiness /data/nobusiness.bak` 再重启模拟器。
> Vela 4 模拟器约 3–4 秒无操作会自动熄屏，验证时可在 `am start` 后 1 秒内通过模拟器控制台
> `adb -s <serial> emu screenrecord screenshot <png>` 截帧，并用 `adb emu event mouse x y 0 1` / `0 0` 模拟点击。

> 模拟器里没有手机 / AstroBox 的 interconnect 通道，只能验证「未登录 / 演示数据 / 离线趋势与单科涨跌 /
> 学生账户页」；在线同步链路与离线缓存的逻辑用 Node 模拟 storage + 插件客户端跑过 10 组场景自测
> （全量同步、20 场上限、离线退回缓存、重启恢复、部分失败保留旧缓存、换账号清缓存、退出清缓存等）；
> 真实在线数据需要真机 + AstroBox 连接手环。

### 在真机（小米手环 10 / 11）上安装

`.rpk` 可以通过 AstroBox 的第三方应用安装能力（`thirdpartyapp`）或小米手环的快应用安装工具装进手环；
手环 11 装 `腕上智学网.build.rpk`，手环 10 装 `腕上智学网-手环10.build.rpk`。
装好后在手表应用列表里找到「腕上智学网」即可。插件页的「在手环上打开应用」按钮可以在装好后从电脑直接拉起。

## 在线模式：AstroBox 插件「腕上智学网助手」

手环（Vela）没有 `@system.fetch`，联网请求必须由手机/电脑上的 AstroBox 插件代为完成：

```
手环快应用（@system.interconnect）
        │  { v:1, type:"request", id, action, payload }
        ▼
AstroBox 插件 腕上智学网助手（WASM，WASI HTTP）
        │  带 Cookie + 鉴权头访问 zhixue.com 学情报告接口
        ▼
   { v:1, type:"response", id, ok:true, result } / { ok:false, error }
```

- 手环 → 插件支持 action：`ping` / `logout` / `status` / `exams` / `report`；
  `ping` 的响应里带 `loggedIn` 与 `student`（学生信息），所以手环首页每次显示时都能自动同步登录态。
- `login` 只由插件控制台调用（`payload.cookie`），手环端不再收集账号密码。
- 鉴权：按智学网学生端要求带 `authbizcode: 0001`、`authguid`（每次随机 uuid）、`authtimestamp`、
  `authtoken = md5(guid + timestamp + "iflytek!@#123student")`，并从 `/container/app/token/getToken` 取 `XToken`。
- 用到的接口：
  - `GET /container/container/student/account/` 学生信息（姓名、学校、班级）
  - `GET /zhixuebao/base/common/academicYear` 学年
  - `GET /zhixuebao/report/exam/getUserExamList` 考试列表（按学年分页）
  - `GET /zhixuebao/report/exam/getReportMain?examId=` 考试报告（总分、各科 `paperList`）
- 协议实现见 `src/common/zhixueClient.js` 与 `plugin/src/lib.rs`。

### 编译插件（需要 Rust）

> **工具链有坑**：AstroBox 2.2.6（api_level 3）只接受 `wasi:cli/exit@0.2.0 ~ 0.2.6`。
> 用 Rust 1.100（stable）编出来的组件会导入 `wasi:cli/exit@0.2.12`，加载时报
> `component imports instance wasi:cli/exit@0.2.12, but a matching implementation was not found in the linker`。
> 请固定用 **Rust 1.94.0** 构建；Windows 上没有 MSVC linker 时选 gnu 宿主工具链。

```powershell
rustup toolchain install 1.94.0-x86_64-pc-windows-gnu
rustup target add wasm32-wasip2 --toolchain 1.94.0-x86_64-pc-windows-gnu
powershell -ExecutionPolicy Bypass -File plugin\build.ps1
# 产物：plugin\dist\wrist_zhixue_plugin.wasm、WristZhixue-0.2.0.abp
```

插件开发注意：
- 插件控制台界面事件（`on_ui_event_v3`）里的网络等异步处理要像官方 BandTotp 插件那样用 `block_on` 同步完成后
  再返回 `FutureReader`，否则宿主在事件返回后不再驱动游离的 `spawn` 任务，点击按钮会毫无反应；
- 宿主传给事件处理函数的第一个参数是事件对象（`evt`），不要把带默认逻辑的方法直接绑到 `@click`。

### ⚠️ 已知限制与实测程度（请先读）

- **需要真实账号的 Cookie**：本项目没有内置任何账号；Cookie 失效后插件会提示
  「智学网响应不是合法 JSON（Cookie 可能已失效）」或「Cookie 无效或已过期」，重新登录再导入即可。
  Cookie 里缺 `loginUserName` 时插件会自动补 `uname = base64(loginUserName)`。
- **已实测**：
  - 插件在 AstroBox 2.2.6 中加载、实例化、`on_load` 正常；控制台按钮（打开登录页 / 导入并登录 / 退出登录 /
    刷新设备 / 读取剪贴板）事件均能触发并刷新界面；
  - 用假 Cookie 验证了完整链路：插件 → WASI HTTP → 智学网 → 解析失败提示「Cookie 可能已失效」（说明网络请求真的发出去了）；
  - 快应用端实测：
    - 手环 11（Vela 5，212×520 模拟器）：白绿 1.2.1 标准包首页完整渲染，官方猫头鹰 Ai 图标、学生账户置顶、演示徽标与考试卡片正常；
    - 手环 10（Vela 4，`vela-pre-4.0` 212×520 模拟器）：兼容包（`designWidth: 466`）首页、学生账户页、
      考试列表 → 考试报告、总分/排名/较上次趋势/各科成绩逐科涨跌全部 1:1 正常显示，无横向溢出；
    - 演示数据登录/退出、离线趋势与单科涨跌、重启恢复登录态与缓存；
  - 离线缓存与全量同步逻辑：Node 模拟 @system.storage + 插件客户端自测 10 组场景全部通过
    （首次同步 25 场截断为 20 场、缓存优先读、离线强制刷新退回缓存、杀进程重启恢复、部分报告失败容错、
    换账号清缓存、退出登录/插件退出清缓存、演示趋势与单科涨跌等）。
- **未经真实账号数据验证**：
  - 真机 + AstroBox 的 interconnect 在线链路（本机手环未连接，无法端到端验证真实成绩字段）；
  - 智学网接口字段名按公开的 `zhixuewang-python` 实现整理，解析函数（`find_string / find_f64`）为宽松匹配；
  - 排名：`getReportMain` 不直接返回班级/年级排名，zhixuewang 是用 `getLevelTrend/getSubjectDiagnosis`
    的百分位换算的（公式未完全确认），本项目**不做换算**——接口直接带排名字段才显示，否则手环上隐藏排名行。
- 「读取剪贴板」依赖 AstroBox 宿主剪贴板接口，个别环境读取失败时会提示手动粘贴到输入框。
- **不提供实时成绩推送**：成绩数据是上次同步时的本地快照，新考试 / 新成绩需要在连接 AstroBox 时再同步一次。
- **缓存容量**：手环本地存储只保留最近 20 场考试的报告（按考试 id 去重），更早的考试不会缓存。

## 版本记录

- **v1.2.3**（2026-12-23）：修复成绩对比——单科考试只沿用同科同满分上一场作为唯一基线（不再出现总分和单科各比一场）；
  跨满分考试不直接相减（如 22/60 与 62/100 不再算成 -40）；趋势标题保留考试名末尾并支持 2 行；单科变化标签改为「成绩」。
  手机端「腕上智学网助手」插件改为智学网白绿配色 + 官方猫头鹰图标，声明 `clipboard.read`，按钮分两行不再溢出；同步重建手环 10/11 包。
- **v1.2.2**（2026-12-23）：考试列表去掉圆形考试徽标，长考试名最多 3 行动态卡片高度；学生账户首页卡片与账户页字号放大并可滚动；
  手环应用图标换成圆角透明官方猫头鹰图标。
- **v1.2.1**（2026-12-22）：界面改为智学网官方白绿配色，应用图标换成官方猫头鹰 Ai 图标；
  新增手环 10（Vela 4）兼容构建目标：`npm run build:band10` 自动生成 `designWidth: 466` 的独立安装包
  `腕上智学网-手环10.build.rpk`，与手环 11 标准包并存；更新手环 10 / 11 模拟器实拍截图与构建说明。
- **v1.2.0**（2026-12-22）：离线优先改造——新增「同步全部成绩」：全量预下载学生信息、考试列表与每场报告并按考试 id 去重落盘
  （最多 20 场，带同步时间）；页面先读缓存再后台刷新，离线不报错并显示「离线 · 更新于 MM-DD HH:mm」；
  学生账户页新增同步入口、进度 `x/N` 与上次同步时间；首页首次登录自动同步（30 分钟节流）；
  换账号 / 退出登录清空旧缓存；新增「较上次」离线趋势卡与各科成绩逐科 ↑↓ 涨跌标记；更新截图。
- **v1.1.1**（2026-12-22）：修复演示数据两处错误——期中考试卡片误显示「期末」徽标；开学考列表日期与报告日期不一致（统一为 2026-09-03）；更新截图。
- **v1.1.0**（2026-12-22）：在线模式打通——插件重写为 Cookie 导入控制台（WASI HTTP 访问真实智学网接口），
  手环端改为「刷新登录状态 + 演示数据」的学生账户页，首页自动同步插件登录态。
- **v1.0.0**：初始版本（界面、演示数据、本地模拟器验证；在线模式仅有协议骨架）。

## 许可

[MIT](LICENSE)