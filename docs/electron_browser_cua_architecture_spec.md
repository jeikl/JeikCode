# JeikCode Electron 桌面壳升级、双模内置浏览器与跨平台 CUA 融合架构方案

> **基线对齐**：本文基于 `beta` 分支（`36cafa335`，`v7.6.0`，日期 `2026-12-15`）编写，综合吸收 **Antigravity (AGY)**、**DeepSeek Harness (DSH)**、**OpenMausBot**、**Codex** 与 **OpenCode** 五套架构的工程经验。
>
> **范围声明**：本文为架构规范与分期实施路线图（当前仓库尚未落码）；涉及的用户配置项、命令行入口与界面文案均须在落地时同步遵循项目多语言与安全边界规范。

---

## 一、设计目标与核心原则

1. **核心能力最大化，CLI 体积最小化**
   - 浏览器协议栈（CDP 客户端、Accessibility Tree 压缩与 Diff、Origin 策略、Screencast 中继）与 CUA 调度仲裁层全部以**纯 Rust** 下沉进 `jeikcode-cli` / `jeikcode-daemon`。
   - 主二进制体积增量严格控制在 **`1 ~ 2.5 MB`** 以内，确保 [Cargo.toml](../Cargo.toml) 与 [platforms.json](../scripts/platforms.json) 中的 `linux-x64` / `linux-arm64`（`*-unknown-linux-musl`）保持全静态单文件、零 GUI 动态库依赖，兼容 256MB–512MB 路由器、树莓派与无头服务器。

2. **双模统一内置浏览器（Electron 原生 + CLI/WebUI 通用）**
   - **Electron 桌面端**：在现有右侧面板 [RightInspectorPanel.tsx](../webui/src/components/RightInspectorPanel.tsx) 新增 `browser` 标签页，通过主进程 `WebContentsView` 提供 120Hz 原生渲染、持久 Cookies/登录态、多标签、地址栏、刷新/前进后退、原生中文 IME/右键、鼠标穿透的独立蓝色虚拟光标、本地串行连点（`A → B → C` 无卡顿），以及随时一键人工接管。
   - **纯 CLI / Linux / `--host` / 远程 WebUI**：由 Rust `jeikcode-daemon` 托管 `--headless=new` 本机 Chrome + CDP Screencast WebSocket 投流，在同一个右侧面板画布实现 90%–95% 对等能力（无视 `X-Frame-Options` / CSP、可实时预览与接管、物理鼠标 100% 隔离）。

3. **跨平台动态能力探测（按环境自动开关）**
   - 进程启动与工具挂载阶段自动探测操作系统、图形会话类型、桌面壳受信任注入环境变量、可用内存与本地 Chromium/Helper 状态，动态决定暴露 `browser_*` 与 `cua_*`。不可用能力直接不进入模型 Tool Schema，既节省上下文 Token 也避免模型无效尝试。

4. **安全隔离、人工优先与语言边界纯净**
   - **强分流与黑名单**：CUA 硬禁密码管理器、终端、IDE、系统授权窗口以及**所有主流浏览器**，网页操作强制走受 Origin 策略管控的 Browser Use。
   - **后台优先与人工熔断**：CUA 默认通过 `pid` / `window_id` + Accessibility 引用后台操作，不抢物理鼠标；一旦用户手动输入或点击接管，立即触发 `USER_TAKEOVER` 熔断。
   - **人机边界隔离（遵循项目规范）**：系统提示词（[prompts/](../crates/jeikcode-coding/assets/prompts/)）、工具 JSON Schema 与工具返回给模型的报文严格保持**纯英文**；所有人类可见界面（Electron 托盘/菜单/启动页、WebUI 右侧浏览器栏/接管条/提示卡、CLI 配置提示）必须完整覆盖全部 **11 种语言**（`en`、`vi`、`zh`/`zh_CN`、`zh-TW`/`zh_TW`、`ja`、`ko`、`ru`、`fr`、`es`、`de`、`ar`），禁止硬编码或通配符回退。

---

## 二、竞品能力吸收矩阵

| 参考架构 | 核心采纳（吸收其长处） | 明确规避（不引入其短板） |
| :--- | :--- | :--- |
| **Antigravity (AGY)** | `--remote-debugging-pipe` 无端口直连（POSIX）；AX 树增量 Diff；单次调用多步串行动作（`A → B → C` 无停顿）；CUA 硬禁浏览器强分流；人工动鼠即 `USER_TAKEOVER` 熔断 | Windows CUA 尚未就绪与重型 Go 后端 |
| **OpenMausBot** | Electron `WebContentsView` + `contents.debugger.attach("1.3")`；`input-event` 回声过滤仲裁人机输入；隐藏 `parking` 窗口保活；`Page.startScreencast` 动态降质画布流；`cua-driver` 独立蓝色虚拟光标与后台 `pid` 优先 | Node 后端常驻内存与运行时开销 |
| **DeepSeek Harness (DSH)** | 外置原生 CUA Helper（Win/Mac 双端可用）解耦主二进制；Electron `session.fromPartition` 隔离租约模型；远期共享纹理投屏演进路线 | Cordis 前端框架强绑定与 React 19 耦合 |
| **Codex** | 企业级权限治理 Schema：macOS `bundle_ids`、Windows `aumids` 与签名维度（`publisher_name`/`product_name`/`binary_name`）白名单；Origin 级 `access`/`downloads`/`uploads`/`full_cdp_access` 与 `turn`/`thread` 授权生命周期 | 将全部能力外包给外部封闭运行时 |
| **OpenCode** | 紧凑 `@eN` Accessibility 引用规范；Web 远程二进制隧道鉴权思路（ticket + 一次性升级握手） | 将完整 CEF 引擎编译打包进二进制带来的巨大构建与体积负担 |

---

## 三、总体分层架构

```mermaid
flowchart TD
    subgraph L4["L4 Electron 桌面壳层 (替换 desktop/src-tauri)"]
        Shell["Electron 主进程 (托盘/自启/快捷键/更新/exit 75)"]
        WCV["WebContentsView 多标签与持久 Partition 管理"]
        Overlay["独立蓝色虚拟光标与人工接管悬浮条"]
        Shell --> WCV
        Shell --> Overlay
    end

    subgraph L3["L3 统一 WebUI 前端层 (webui/ Preact)"]
        Panel["RightInspectorPanel.tsx 新增 browser 标签页"]
        NativeSlot["Electron 原生矩形占位 (上报 Bounds 贴合 WebContentsView)"]
        CanvasSlot["通用 Canvas 投流渲染 (Screencast + WS 输入回传)"]
        Panel --> NativeSlot
        Panel --> CanvasSlot
    end

    subgraph L1["L0/L1 纯 Rust 核心层 (jeikcode-cli / jeikcode-daemon)"]
        Probe["CapabilityProbe (OS / 内存 / 桌面环境变量探测)"]
        BrowserCore["crates/jeikcode-browser (CDP 客户端 / AX @eN Diff / 批量动作 / Origin 策略)"]
        CuaCore["crates/jeikcode-cua (Helper 监管 / 硬禁列表 / Takeover 状态机)"]
        DaemonWS["jeikcode-daemon HTTP/WS 路由 (auth_token 鉴权)"]
        Probe --> BrowserCore
        Probe --> CuaCore
        BrowserCore --> DaemonWS
        CuaCore --> DaemonWS
    end

    subgraph L2["L2 平台执行层 (按需外置，零侵入 musl CLI)"]
        HeadlessChrome["系统 Chrome/Chromium (--headless=new)"]
        CuaHelper["外置 CUA Helper (cua-driver 或自研 Win32/Swift Helper)"]
    end

    Shell -- "注入受信任环境变量 + IPC 桥接" --> DaemonWS
    NativeSlot -- "IPC 坐标同步与标签控制" --> WCV
    CanvasSlot -- "WebSocket 帧流与输入事件" --> DaemonWS
    BrowserCore -- "桌面模式走本地 IPC CDP" --> WCV
    BrowserCore -- "CLI/远程模式走 pipe/loopback CDP" --> HeadlessChrome
    CuaCore -- "JSON-lines 协议" --> CuaHelper
```

### 四层职责边界

1. **L0/L1 纯 Rust 核心层**（编入 `jeikcode` 主二进制，不链接任何 OS GUI 库）
   - **`crates/jeikcode-browser/`（新建）**：定义统一 `BrowserBackend` trait，提供三种实现：
     - `ElectronBridgeBackend`：通过桌面壳本地 IPC 桥操作 `WebContentsView` 的 `debugger`；
     - `HeadlessChromeBackend`：拉起本机 Chrome/Chromium/Edge 并直连 CDP；
     - `RemoteCdpBackend`：按需接入外部配置好的 `JEIKCODE_BROWSER_CDP_URL`（供低配路由器借用局域网远端浏览器）。
     - 内置 AX 树 `@eN` 压缩器与基线 Diff 引擎、批量动作串行执行器、Origin 策略检查器与 Screencast 帧转发器。
   - **`crates/jeikcode-cua/`（新建）**：监管外置 CUA Helper 子进程、维护 JSON-lines 会话心跳、强制校验硬拒绝名单与允许的应用白名单、仲裁后台 `pid` 优先与 `USER_TAKEOVER` 熔断状态机。
   - **`crates/jeikcode-capabilities/`**：在 [tools/mod.rs](../crates/jeikcode-capabilities/src/tools/mod.rs) 扩展能力注册入口，依据 `CapabilityProbe` 探测结果动态决定挂载 `browser_*` 与 `cua_*`。
   - **`crates/jeikcode-daemon/`**：沿用 [live_api.rs](../crates/jeikcode-daemon/src/live_api.rs)、[terminal_session.rs](../crates/jeikcode-daemon/src/terminal_session.rs) 与 [auth_token.rs](../crates/jeikcode-daemon/src/auth_token.rs) 鉴权体系，新增 `/api/browser/*` 与 `/api/cua/*` 路由。

2. **L2 平台原生执行层**
   - **浏览器引擎**：桌面模式直接复用 Electron 自带 Chromium；CLI/服务器模式按需发现宿主 Chrome/Chromium。
   - **CUA Helper**：通过统一标准接口实现可插拔：
     - **一期快速落地**：封装兼容 `@trycua/cua-driver`（Rust 原生二进制，自带 Win/Mac/Linux X11+Hyprland 独立蓝色鼠标与后台 `pid` 操控）；
     - **二期自研瘦身（可选）**：借鉴 DSH 设计，分别提供 Rust `windows` crate 原生 UIA Helper 与 Swift 原生 AX Helper（约 `3 ~ 8 MB`）。

3. **L3 统一 WebUI 前端层**
   - 在 [RightInspectorPanel.tsx](../webui/src/components/RightInspectorPanel.tsx) 的 `RIGHT_PANEL_TABS` 中扩展为 `['questions', 'git', 'terminal', 'preview', 'browser']`。
   - 自动识别当前宿主环境：在 Electron 壳内通过 `ResizeObserver` 上报面板容器物理矩形给主进程贴合原生 `WebContentsView`；在普通浏览器/远程 WebUI 访问时自动渲染 `<canvas>` 接收后端 Screencast 帧流并叠加蓝色虚拟光标。

4. **L4 Electron 桌面壳层**
   - 完整继承现有 [desktop/src-tauri/src/main.rs](../desktop/src-tauri/src/main.rs) 的宿主契约：就地拉起同级 `jeikcode webui`、退出码 `75` 显式重启、系统托盘、开机自启、全局快捷键、自动更新、危险外链协议拦截与 [shell-compat.json](../desktop/shell-compat.json) 版本校验。
   - 增量承担原生 `WebContentsView` 多标签生命周期、CDP 桥接、鼠标穿透蓝色虚拟光标层与人工接管悬浮条。

---

## 四、跨平台环境动态探测与工具自动挂载规范

### 4.1 桌面壳受信任环境变量契约

Electron 桌面壳启动后端进程时，注入以下只读环境上下文（`token` 为每次启动随机生成的 256-bit 秘密值，防同机未授权进程冒充）：

- `JEIKCODE_DESKTOP_SHELL=electron`
- `JEIKCODE_DESKTOP_BRIDGE_ADDR=<named-pipe / unix-socket / 127.0.0.1:port>`
- `JEIKCODE_DESKTOP_BRIDGE_TOKEN=<ephemeral-secret>`
- `JEIKCODE_CUA_HELPER_PATH=<bundled-helper-abs-path>`（若随桌面包携带）

### 4.2 跨平台动态挂载决策表

| 运行环境 | 探测条件 | `browser_*` 挂载策略 | `cua_*` 挂载策略 |
| :--- | :--- | :--- | :--- |
| **Windows / macOS 桌面端** | 存在有效 `JEIKCODE_DESKTOP_SHELL=electron` + 握手校验通过 | **原生 `WebContentsView` 模式** | **自动解锁**（随桌面包 Helper 或已安装 Helper） |
| **Linux 桌面端（X11 / Hyprland）** | 桌面壳注入 + `XDG_SESSION_TYPE=x11` 或活跃 Hyprland 独立 seat 插件 | **原生 `WebContentsView` 模式** | **自动解锁** |
| **Linux 桌面端（普通 Wayland）** | GNOME/KDE Wayland（无独立 seat 隔离） | **原生 `WebContentsView` 模式** | **默认关闭**（防抢焦点与弹窗风暴；允许用户显式配置开启） |
| **Windows / macOS 本机 CLI** | 交互式桌面会话 + 存在可用 Chrome 与 Helper | **Headless Chrome 模式**（支持 WebUI 右侧接管） | **自动解锁**（按需下载/定位 Helper） |
| **Linux 桌面 CLI（X11 / Hyprland）** | 非 SSH 无头会话且具备 X11 / Hyprland 能力 + 内存达标 | **Headless Chrome 模式** | **条件自动解锁**（需 Helper 就绪且用户未禁用） |
| **Linux 无头服务器 / SSH / 树莓派（`>= 1GB RAM`）** | 无图形会话但本机检测到 `chromium`/`chrome` 且总内存 `>= 1024 MiB` | **Headless Chrome 模式**（纯 WebUI 右侧预览与接管） | **不挂载**（工具列表零暴露） |
| **小内存路由器 / 嵌入式 Linux（`< 1GB RAM` 或无 Chrome）** | `/proc/meminfo` 总内存 `< 1024 MiB` 或未发现 Chromium | **默认不挂载**（保留轻量 `web_fetch` / `web_search`）；若显式设置 `JEIKCODE_BROWSER_CDP_URL` 则挂载远程借壳模式 | **不挂载** |

### 4.3 低内存设备与闲置资源守卫

1. **严格懒启动**：无论 CLI 还是桌面端，进程启动时不预启 Headless Chrome 或 CUA Helper；仅在首次调用相关工具或用户打开右侧浏览器标签时初始化。
2. **闲置自动回收**：
   - Headless Chrome 超过默认 **5 分钟**无工具调用且无活跃 WebUI 观看者时自动退出（Profile 目录持久化在磁盘，下次拉起保留全部登录态）。
   - Electron `WebContentsView` 超过配置上限（单会话最多 8 个活跃标签）或长期闲置时销毁底层 `webContents` 释放 Renderer 内存，仅保留标签元信息与分区 Cookie。
3. **小内存兜底**：Linux `/proc/meminfo` `MemTotal < 1024 MiB` 时默认跳过本地浏览器挂载，绝不在 256MB/512MB 设备上拉起 Chromium 引发 OOM。

---

## 五、双模内置浏览器详细设计

```mermaid
sequenceDiagram
    participant Model as "Agent 模型"
    participant Rust as "jeikcode-browser (Rust)"
    participant Backend as "Electron WCV / Headless Chrome"
    participant UI as "WebUI 右侧 browser 面板"

    Model->>Rust: "browser_actions([click(@e12), type(@e15, text), click(@e18)])"
    Rust->>Rust: "校验 Origin 策略 & 是否处于人工接管态"
    loop "本地连续串行 (间隔 15~50ms，无大模型往返)"
        Rust->>Backend: "解析 @eN 坐标并发送 Input.dispatchMouseEvent / KeyEvent"
        Rust-->>UI: "推送虚拟蓝色光标坐标 (x, y, phase)"
        UI-->>UI: "80~160ms 平滑插值移动蓝色光标并显示点击涟漪"
    end
    Backend-->>Rust: "返回末态 AX Diff + 可选单次截图"
    Rust-->>Model: "一次性返回整批结果与最新增量树"

    Note over UI,Backend: "人工接管流程"
    UI->>Backend: "用户直接点击原生页面 (或画布触发 takeOver)"
    Backend-->>Rust: "input-event 回声过滤判定为人工输入 -> 锁定为 USER_HOLD"
    Rust-->>Model: "暂停后续自动化动作，提示等待人工交还"
```

### 5.1 Electron 原生模式（`WebContentsView`）核心体验

1. **持久会话与登录态留存**：使用 `session.fromPartition("persist:jeikcode-browser-" + workspaceId)`，Cookies、LocalStorage、IndexedDB 与 Session 自动落盘；UI 提供清理当前工作区浏览器缓存入口。
2. **完整原生工具栏与多标签**：地址栏（仅放行 `http:` / `https:` / `about:blank`，拦截危险本地协议）、后退、前进、刷新/停止、多标签切换与关闭、下载目录隔离保存、用户真实点击触发的 OAuth 登录子窗放行（Agent 触发的 `window.open` 则一律转为新标签）。
3. **主窗隐藏保活**：可选开启 `parking` 隐藏宿主窗口（仅当有后台保活任务且应用未退出时），避免用户关闭主窗口时中断正在进行的网页登录或抓取任务。
4. **蓝色虚拟光标与回声过滤**：
   - 在 `WebContentsView` 之上叠加鼠标穿透（`setIgnoreMouseEvents(true)`）的透明提示层（或页面内受控覆盖层），绘制平滑移动的独立蓝色光标与操作呼吸圈。
   - 借鉴 OpenMausBot `echoes` 机制：CDP 下发输入前登记预期事件签名，`webContents.on("input-event")` 精准剔除 Agent 自身回声；只要捕获到真实人工点击/按键，立刻切为「人工接管中」并挂起 Agent。

### 5.2 CLI / WebUI 通用模式（Headless Chrome + CDP Screencast）

1. **进程启动参数**：
   - POSIX 平台优先 `--headless=new --remote-debugging-pipe`（fd 3/4 无端口管道通信）；Windows 平台兼容受保护 loopback 随机端口并绑定独立 `--user-data-dir`。
   - 注入 `--disable-blink-features=AutomationControlled`、`--no-first-run`、`--no-default-browser-check`，并根据端侧 DPR 同步 `--force-device-scale-factor`。
2. **WS 实时流与反向控制**：
   - `jeikcode-daemon` 通过 `/api/browser/stream` 向 WebUI 推送 `Page.startScreencast` JPEG 帧（滚动/动画期自动降分辨率与质量保证帧率，静止 200ms 后补全清晰静帧）以及虚拟光标轨迹点。
   - 人工点击「接管」后，WebUI 将画布坐标鼠标、滚轮、快捷键、中文 IME 组合文本以及文件上传/JS 弹窗响应通过 WebSocket 回传给 Rust 后端注入 CDP。

### 5.3 串行快速点击（`A → B → C` 无卡顿）与 Token 优化

- **核心工具集**（全部暴露英文 Schema）：
  - `browser_tabs`：列出/切换/关闭标签；
  - `browser_navigate`：打开或跳转 URL；
  - `browser_snapshot`：拉取紧凑可交互 Accessibility Tree（输出 `@e1 [button] "Submit"` 形式，开启基线缓存时仅返回 `ADD / CHANGE / REMOVE` 增量 Diff）；
  - `browser_actions`：**支持单次传入有序动作数组**（`click`、`double_click`、`type`、`press_key`、`scroll`、`wait_ms`、`wait_idle`），Rust 层在本地按 15–50ms 间隔连续派发 CDP 指令并同步推送虚拟光标路径，彻底消除逐跳请求大模型造成的数秒卡顿；遇到页面跳转、导航错误或元素失效立即中断并带回当前快照；
  - `browser_screenshot`：仅在视觉校验必需时显式截屏。

---

## 六、跨平台 Desktop CUA 详细设计

### 6.1 后台优先与异步独立光标

1. **默认后台操控**：所有点击/输入工具优先要求目标 `pid` 与 `window_id`（通过 `cua_list_apps` / `cua_list_windows` / `cua_snapshot` 获取 `element_token`），直接向目标进程 Accessibility 树和窗口队列投递动作——**不移动系统物理鼠标、不切走用户正在使用的前台窗口、用户切屏也不会丢失操控上下文**。
2. **独立蓝色虚拟鼠标**：由 CUA Helper 覆盖层渲染独立蓝色光标并带平滑运动轨迹，清晰标示 Agent 正在操作哪一个窗口控件。
3. **前台操作门控与 Takeover 熔断**：对必须占前台的动作（如跨窗口拖拽、无 `pid` 坐标点击），前置空闲检查与权限审批；系统监控到真实物理鼠标/键盘抢占时立即返回 `USER_TAKEOVER` 中止本轮自动化。

### 6.2 硬安全围栏与 `config.toml` 配置草案

1. **不可绕过的硬拒绝列表（借鉴 AGY）**：
   - 密码与凭据管理器（如 1Password、Bitwarden、macOS Keychain/Passwords、Windows 凭据管理）；
   - 所有终端模拟器和命令行窗口；
   - 所有代码编辑器 / IDE 与 JeikCode 自身窗口；
   - 系统设置、UAC / 授权提示窗口；
   - **所有浏览器进程**（Chrome、Edge、Firefox、Safari、Brave 等）——强迫网页任务走受 Origin 管控的 `browser_*`。

2. **用户可配置字段草案（未来落地时须同步更新 [teaches/](../crates/jeikcode-capabilities/assets/teaches/) 中英双语文档）**：

```toml
[browser]
mode = "auto" # "auto" | "on" | "off"
persist_profile = true
max_active_tabs = 8
idle_shutdown_secs = 300
remote_cdp_url = "" # 可选：低配设备或路由器借用远端 Chrome CDP

[browser.origins]
default_access = "ask" # "allow" | "ask" | "deny"
# 示例："https://github.com" = { access = "allow", downloads = "allow", uploads = "ask" }

[computer_use]
mode = "auto" # "auto" | "on" | "off"
helper_path = "" # 可选：自定义外部 CUA Helper 路径
allow_foreground_input = true
foreground_idle_secs = 30

[computer_use.windows]
# 允许的应用白名单（按 AUMID 或 EXE 签名/二进制维度）
allowed_aumids = []

[computer_use.macos]
allowed_bundle_ids = []
```

---

## 七、打包体积、内存预算与发布流水线变更

### 7.1 体积与内存量化预算

| 交付形态 / 指标 | 当前状态（Tauri 2） | 升级后目标预算 | 说明 |
| :--- | :--- | :--- | :--- |
| **`jeikcode` CLI 单二进制增量** | 基线 | **`+1 ~ 2.5 MB`** | 纯 Rust CDP + AX Diff + CUA 调度，保持 `linux-musl` 全静态零依赖 |
| **外置 CUA Helper**（Win/Mac 按需） | 无 | **`3 ~ 8 MB`**（自研）或 **`15 ~ 25 MB`**（`cua-driver`） | 不打入 Linux 服务器 / 路由器 CLI 包 |
| **Desktop 安装包体积** | `~15 ~ 25 MB` | **`~100 ~ 130 MB`** | Electron 运行时自带 Chromium（打包时剔除冗余 locale 仅保留 11 种语言） |
| **Desktop 空载常驻内存** | `~80 ~ 160 MB` | **`~200 ~ 350 MB`** | Preact UI + Rust 后端极轻，无节点式 V8 后端开销 |
| **Desktop 开启 1–3 个右侧网页内存** | `~450 ~ 800 MB`（需另起 Chrome） | **`~350 ~ 650 MB`** | UI 与右侧 `WebContentsView` 共享同一套 Chromium/GPU/Network 进程 |

### 7.2 打包流水线与多语言同步清单

1. **CLI 矩阵保持不变**：[platforms.json](../scripts/platforms.json) 中的 6 个 CLI 目标（`darwin-arm64`、`darwin-x64`、`linux-arm64`、`linux-x64`、`windows-arm64`、`windows-x64`）与 npm 平台包流程完全兼容。
2. **桌面壳构建切换**：[build.yml](../.github/workflows/build.yml) 与 [platforms.json](../scripts/platforms.json) 的 `desktopBuilds` 从 Tauri 切换为 `electron-builder`（产出 Win NSIS、macOS arm64/x64 DMG+ZIP、Linux x64 AppImage/DEB），继续保持“将同版本 `jeikcode` CLI 就地打入安装包”的单一来源启动方式，并同步更新 [shell-compat.json](../desktop/shell-compat.json) 的 `min_shell_version`。
3. **11 语言国际化强制同步**：
   - 前端标签、地址栏占位提示、接管横幅、下载与弹窗提示：同步写入 [webui/src/i18n.ts](../webui/src/i18n.ts)、[webui/src/vi.ts](../webui/src/vi.ts) 与 [webui/src/locales/](../webui/src/locales/)；
   - Rust 配置引导与 CLI 提示：同步写入 [crates/jeikcode-config/src/i18n/](../crates/jeikcode-config/src/i18n/)；
   - Electron 主进程托盘/菜单/启动页：保留原 Tauri 11 语言启动检查与过渡文案，补全浏览器与接管菜单本地化。

---

## 八、分期实施路线图与验收标准

| 阶段 | 核心交付内容 | 关键验收标准（DoD） |
| :--- | :--- | :--- |
| **Phase 1：纯 Rust 浏览器底座 + WebUI 右侧 `browser` Tab** | 新建 `crates/jeikcode-browser/`、`jeikcode-daemon` WS/HTTP 路由、`CapabilityProbe`（含 Linux 内存探测）、[RightInspectorPanel.tsx](../webui/src/components/RightInspectorPanel.tsx) 新增 `browser` 标签与 Screencast 接管画布 | 1. Linux/Win/Mac CLI 下可用 WebUI 右侧打开任意网页并保留登录 Cookies；<br>2. `browser_actions` 连续执行 `A → B → C` 无大模型轮次停顿；<br>3. `< 1GB` Linux 环境自动静默降级，`linux-musl` 静态编译绿灯 |
| **Phase 2：Electron 壳替换 Tauri + 原生 `WebContentsView`** | `desktop/` 迁至 Electron（完整承接托盘/自启/快捷键/自动更新/退出码 `75`/外链拦截）、`WebContentsView` 多标签管理器、`ElectronBridgeBackend`、蓝色穿透光标层、11 语言与 CI 打包切换 | 1. 桌面端右侧呈现 120Hz 原生网页、多标签、IME 与右键体验；<br>2. 人工点击页面立即暂停 Agent 接管，交还后继续；<br>3. 远程 WebUI 访问同一 `--host` 自动无缝切回画布流观看 |
| **Phase 3：跨平台 Desktop CUA 接入与安全围栏** | 新建 `crates/jeikcode-cua/`、按环境自动挂载门控、接入外置 CUA Helper（独立蓝鼠 + 后台 `pid`）、硬禁列表与 Codex 风格应用白名单、Takeover 熔断 | 1. Win/Mac 自动解锁 CUA，切窗异步操作不抢物理鼠标；<br>2. Linux X11/Hyprland 可解锁，无头服务器保持零暴露；<br>3. 试图通过 CUA 操控浏览器或密码管理器被硬拒绝 |
| **Phase 4：高阶体验精磨（可选）** | CUA 被控窗口低延迟投屏进右侧面板；自研极致瘦身 Win/Swift Helper 替代第三方二进制；路由器 `JEIKCODE_BROWSER_CDP_URL` 远端借壳联调 | 1. 右侧面板可同时预览并接管非浏览器桌面应用；<br>2. 小内存路由器通过远端 CDP 零内存开销稳定操控浏览器 |

---

## 九、主要风险与规避对策

| 风险项 | 潜在影响 | 工程规避对策 |
| :--- | :--- | :--- |
| **Windows 上 `--remote-debugging-pipe` 跨进程兼容性** | 子进程继承 fd 3/4 在 Windows 句柄传递下不稳定 | POSIX 优先走 pipe；Windows Headless 模式默认走本地随机 loopback 端口 + 一次性启动鉴权隔离 |
| **Tauri 存量桌面用户向 Electron 平滑升级** | 安装包格式/更新器机制切换导致老版本无法静默原地自更 | 通过 [shell-compat.json](../desktop/shell-compat.json) 提升最低壳版本阈值，老壳提示用户引导下载新版安装包完成一次性换壳，之后全面接入 `electron-updater` 增量更新 |
| **站点登录风控与人机验证码拦截** | 自动化标志导致被拒绝登录或卡在验证码 | 同步真实 Chromium UA 与 `userAgentData` Client Hints，禁用 `AutomationControlled`；遇到验证码或 2FA 自动暂停挂起，提示用户在右侧面板一键接管手工通过 |
| **Linux `musl` 交叉编译被 GUI 依赖破坏** | 主 CLI 编译失败或体积暴涨 | 架构硬约束：`jeikcode-cli` / `jeikcode-daemon` 严禁直接依赖 X11/Wayland/CEF/Win32 GUI crate，所有原生窗口交互留在外置 Helper 或 Electron 主进程 |
| **长程运行多标签与 Screencast 内存泄漏** | 长期挂机导致桌面端或服务器内存持续上涨 | 强制单会话活跃 Tab 上限（默认 8 个）+ 闲置定时销毁；Screencast 采用背压 ACK 控制，前端未确认时自动限流丢帧 |
