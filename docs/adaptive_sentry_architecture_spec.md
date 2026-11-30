# 《Adaptive-Sentry 2.0：基于现代操作系统中断模型、代际封盘与双重状态投射的 Coding Agent 长程调度与并发仲裁架构方案》

> **基线对齐**：已对齐最新 `origin/beta`（`dee2eadd4`，含 `v7.5.5` 全量改动），文中全部源码行号锚点均已在 `dee2eadd4` 上实查校验。

---

## 一、 项目背景与四大底层工程痛点（Background & Pain Points）

在自主编程智能体（AI Coding Agent）步入大型、高复杂度工业级生产工程的过程中，**“长程终端命令管理（Long-Horizon Bash Management）”** 与 **“多源异步事件并发（Concurrent Async Events）”** 构成了整个系统鲁棒性的核心生命线。

经过对 **Claude Desktop（Cowork/微虚拟机）**、**Google Antigravity（状态机/Reactive 唤醒）** 以及 **JeikCode (`beta-dev` 纯 Rust 原生引擎)** 的深入逆向解构与对比，我们发现在长程工程调度中普遍存在以下四大根本性痛点：

### 1.1 固有代码死循环的“伪长任务”盲区（Heuristic Blind Spot）
* **痛点根因**：传统启发式调度将 $\text{CPU 忙碌} \implies \text{自动升级为长任务}$。
* **致命后果**：当用户或 Agent 编写的代码存在逻辑死循环（如 `while(true)`、递归未收敛、无休止重试）时，进程树持续占用单核 100% CPU。内核将其误判为“高负载重型编译任务”而强行挂起并持久化白名单，使死循环任务一直耗满数十分钟超时。**这彻底蒙蔽了模型的诊断视野**，错失了在第 15~20 秒识别代码 Bug、单步调试的黄金时机。

### 1.2 智能体急躁综合征与盲目强杀（Agent Impatience & Panic-Kill）
* **痛点根因**：在非流式或无实时输出的长任务（如重型构建、大测试集）中，大模型普遍存在 RLHF 强化的“行动偏好（Bias for Action）”。
* **致命后果**：大模型把“终端静默（stdout 为空）”错误脑补为“程序卡死/挂起”。为了表现出能动性，Agent 会自作主张发起 `kill` 并盲目重启，陷入**“编译 2 分钟 $\rightarrow$ 误杀 $\rightarrow$ 重新编译 $\rightarrow$ 再次误杀”**的无限死循环。

### 1.3 阻塞窗口与并发事件风暴（The Event Storm Deadlock）
* **极限场景**：前台某工具正在阻塞转圈（尚未交权），此时**后台同时有多个长任务跑完退出**，且**人类用户在 WebUI 上连续点击了多张 Steer（转向/插话）卡片**。
* **致命后果**：若每个完成信号都分别叫醒一次模型，会触发瞬间高频调用，导致 API 429 报错与上下文割裂；前台工具还在傻等固定超时，后台就绪结果无法实时打通。

### 1.4 LLM 协议层的 ToolCall 孤儿死结（Orphaned ToolCall Violation）
* **底层红线**：OpenAI、Anthropic、Gemini 底层通信协议规定：**每一个发起的 `tool_call_id` 必须且只能在后续对应一条闭合的 `ToolResponse`（Strict 1:1 Pairing）**。
* **致命后果**：若在工具执行中途粗暴中止回合以响应中断，通信历史中会留下一条“有调用却无返回值”的残废工具记录，导致下一次 API 请求直接报 `HTTP 400 Invalid Tool Call Pairing` 导致整个会话崩塌。

---

## 二、 体系结构设计哲学：计算机组成原理与现代 OS 深度映射

本方案抛弃应用层“猜时间”的脆弱做法，直接复刻**现代计算机硬件体系结构与操作系统内核经过数十年检验的经典设计**：

```mermaid
flowchart TD
    subgraph Computer_Architecture["计算机体系结构与现代操作系统原型"]
        HW1["中断请求寄存器 (IRR / APIC)<br/>• 多个外部设备同时发起中断<br/>• 硬件总线互斥锁存"]
        HW2["陷阱门与上下文保存 (Trap / Context Switch)<br/>• 收到中断时不丢弃现行进程<br/>• 快速转储现场寄存器与状态到 PCB"]
        HW3["中断聚合与屏蔽 (Interrupt Coalescing)<br/>• 网卡/磁盘防止每包中断 CPU<br/>• 汇聚微小时间片内的所有脉冲"]
        HW4["软中断分层处理 (Top-Half / Bottom-Half)<br/>• 上半部 (快速响应): 寄存器收尾<br/>• 下半部 (延后处理): 执行耗时业务逻辑"]
    end

    subgraph Adaptive_Sentry["Adaptive-Sentry 智能体长程调度体系"]
        AG1["并发写入锁中断池 (InterruptPool)<br/>• 后台多个任务完成时原子获取写锁<br/>• 信号有序入池，杜绝竞争丢事件"]
        AG2["前台工具提前交权闭环 (Tool Detach Output)<br/>• 不杀死前台工具，提前生成交权摘要<br/>• 合法闭环 tool_call_id，保全 API 协议"]
        AG3["代际瞬时封盘抽干 (Epoch Drain Latch)<br/>• 交权瞬间 drain() 清空信箱<br/>• 有几个拿几个，零等待、防惊群"]
        AG4["离散消息序列分层与活跃轮次压缩免疫<br/>• 硬中断 (机器任务结果) 先前置入队<br/>• 活跃轮次受到神圣保护，免疫压缩截断"]
    end

    HW1 <===> AG1
    HW2 <===> AG2
    HW3 <===> AG3
    HW4 <===> AG4
```

---

## 三、 前端与人机交互架构：双重状态投射模型与 50/50 常驻控制看板

长程任务不仅需要底层内核的严密调度，更需要一套兼顾**“因果历史归档”**与**“实时物理操控”**的一流人机交互界面（UI/UX）。

### 3.1 核心交互哲学：双重状态投射模型（Dual-Representation Model）

长程任务的生命周期在 UI 上必须严格划分为两处独立的视觉载体：

```
┌────────────────────────────────────────────────────────┐
│  聊天消息流 (Chat Stream) -> 【代表因果历史事实 (History)】  │
│  • 0~20s: 正在执行 (转圈中)                              │
│  • 20s一到: 立即闭合！状态变为【🔵 前台可控后台 / ⚡️ 已转入】   │
│    (显式 background:true 启动时则直接闭合为【🟣 常驻后台】)    │
└──────────────────────────┬─────────────────────────────┘
                           │ 进程生命周期“移交”
                           ▼
┌────────────────────────────────────────────────────────┐
│  底部状态看板 (Status Dock) -> 【代表实时物理生命 (Living)】  │
│  • 右侧分区展示【前台任务(最多60分钟)】与【后台任务（主动停止）】│
└────────────────────────────────────────────────────────┘
```

#### 为什么聊天流内的 Tool 卡片必须闭合为后台状态？
1. **LLM 协议层必须闭环交卷**：大模型发起了一个 `tool_call_id`，它必须在当前轮次拿到合法的 `ToolResponse` 才能交卷。如果聊天流里的卡片无限“转圈未完成”，协议层就卡死了，大模型无法继续推进其他并行工具，或由内核透明接管挂起当前 Turn；
2. **视觉心智解脱**：用户看到聊天流里的卡片变成 **`[🔵 已转入后台 · job_01HXYZ89]`** 或 **`[🟣 后台常驻 · job_02DEV]`**，就知道“这道指令的工具等待已告一段落”，绝不会误以为 Agent 卡死；
3. **现场历史快照留存**：卡片折叠后包含经过先导净化裁切的前导现场日志与调度指引，作为会话因果链条的永久证据。

#### 工具卡片六态规范（蓝色可控前台态 & 紫色主动常驻态）

为了杜绝视觉与心智歧义，前端工具状态机按六态规范设计，并与右侧监控看板颜色严格一一对应：

| 状态枚举 (Status) | 视觉色彩与标识 | 触发时机与业务含义 | 流内卡片交互 |
| :--- | :--- | :--- | :--- |
| **1. 运行中 (Running)** | ⚪️/🔄 灰蓝微光 + Spinner | 前台 0 ~ 20 秒内正在执行管道 | 展开/转圈，前台正在阻塞等待 |
| **2. 完成 (Completed)** | 🟢 **绿色** + `✓` 标记 | 20 秒内执行完毕且 `Exit Code 0` | 正常收折，标记成功 |
| **3. 失败 (Failed)** | 🔴 **红色** + `✗` 标记 | 20 秒内执行完毕但报错（`Exit != 0`） | 标红警示，展开可见报错堆栈 |
| **4. 未完成 (Incomplete)** | 🟡 **黄色** + `⚠️` 标记 | 被外部强制打断、超时物理截断或未闭合 | 黄色警告，提示现场不完整 |
| **5A. 前台可控后台 (Promoted)** | 🔵 **蓝色/靛青** + `⚡️` 胶囊 | 命令达到 20 秒门禁，转入 **`前台任务(最多60分钟)`** | **闭合收起，标蓝印章**，移交看板蓝色区 |
| **5B. 主动常驻后台 (Detached)** | 🟣 **紫罗兰色** + `♾️` 胶囊 | 显式传入 `background: true`，启动 **`后台任务（主动停止）`** | **闭合收起，标紫印章**，移交看板紫色区 |

```
┌───────────────────────────────────────────────────────────────────────────────────┐
│ ⚡️ cargo test --workspace                         [🔵 已转入后台]  job_01HXYZ  ▾  │
└───────────────────────────────────────────────────────────────────────────────────┘
```
* **点击联动特性**：用户在聊天流中点击此蓝色卡片，除展开检视前 20 秒快照外，底部常驻看板右侧对应的 `job_01HXYZ` 任务胶囊会产生一次**轻微的高亮脉冲动画**，实现聊天流历史与实时物理监控的视觉呼应。

---

### 3.2 待办清单与后台任务 50/50 左右对劈设计（Status Surface Split）

在输入框上方的状态常驻区（Dock），待办清单独占 100% 宽度在现代宽屏桌面下存在严重的横向空间浪费。因此，系统确立**“左右 50/50 劈开的控制看板”**：

![待办清单与运行中命令 50/50 左右对劈设计](./assets/adaptive-sentry-panel-split.png)

```
┌─────────────────────────────────────────────────────────────────────────────────────────────┐
│ ▾ 待办清单 (TodoList) 5/5 完成                         │ ▾ 运行任务监控 (Running Tasks)             │
│  ✓ 核实黄金SQL/领域记忆中是否存在'商城上架口径'         │   前台任务(最多60分钟)：                    │
│  ✓ 核实模型是否主动读取 (7e890bba r3 已读)              │   [🔵 02:15/60m] cargo test --workspace     │
│  ✓ 量化: 13 个会话读了记忆                             │   ├─ 吞吐: 185MB | PID: 18924               │
│  ✓ 定位三层失效                                        │   └─ [👁 实时日志]  [⏹ 立即停止]            │
│  ✓ 写入报告 2.7 节并更新结论                           │   后台任务（主动停止）：                    │
│                                                        │   [🟣 常驻运行] npm run dev (PID: 20410)    │
│                                                        │   └─ [👁 实时日志]  [⏹ 立即停止]            │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ 输入消息...                                                                                 │
│ 📎                                                                 99% 380k/1.0M  [Auto] [⏹]│
└─────────────────────────────────────────────────────────────────────────────────────────────┘
```

#### 右侧任务管理看板的双分类视图与交互：
看板右侧明确区分两种语义与生命周期截然不同的任务标签，避免用户心智混淆：
1. **`前台任务(最多60分钟)：`**（由命令运行满 20 秒被动升级的可控前台命令）：隶属当前 Turn 承诺，受 4 分钟巡检脉冲与 60 分钟硬上限约束；若触发整轮对话停止或连接中断，将随当前 Turn 一并终止清理。
2. **`后台任务（主动停止）：`**（显式传入 `background: true` 主动启动的常驻任务，如开发服务器）：脱离当前 Turn 长期存活于会话（含匿名无 `user` 会话），无 60 分钟硬强杀与 4 分钟唤醒脉冲，直到用户/模型手动停止或 Daemon 进程退出。

每个任务胶囊均提供两项零 Token 物理交互：
1. **[👁 实时日志 (View Log)] 按钮**：
   - 用户点击后，界面侧边滑出轻量级**日志抽屉（Log Drawer）**；
   - 前端通过长连接事件流式跟随（`tail -f`）磁盘上的持续日志文件（`jeikcode-back-<session_id>-14280.log`）；
   - **完全不打扰大模型**，大模型安稳休眠，人类随时透视编译或测试现场。
2. **[⏹ 立即停止 (Kill Task)] 按钮**：
   - 人类干预的最高优先权（Human-in-the-Loop）。如果用户通过日志发现逻辑 Bug 或改了主意，无需打字告诉 AI，直接点击红色 **`[⏹ 立即停止]`**；
   - 后端内核先强刷管道日志并写入物理终止印章，再向目标子进程树发送强杀信号，回收句柄。

---

### 3.3 用户主动点击“停止”的终极因果闭环（现场保护 + 盖戳 + 归因明确）

在过去许多 Agent 系统中，用户手动强杀任务后，进程直接返回一个模糊的 `Exit Code 137 (SIGKILL)`。大模型误以为是底层异常崩溃，常常**盲目、自动重新发起该命令**，导致严重的用户挫败感。

Adaptive-Sentry 确立严格的**三步终极闭环流水线**：

```mermaid
sequenceDiagram
    autonumber
    participant User as 用户 (点击抽屉 [⏹停止])
    participant Kernel as 后端调度引擎
    participant Log as 持续日志文件 (磁盘)
    participant Model as 大模型推理脑

    User->>Kernel: RPC 触发: kill_task(task_id="job_01HXYZ89")
    
    rect rgb(240, 248, 255)
    Note over Kernel, Log: 【步骤 1: 物理现场封盘与盖戳 (Flush & Stamp)】
    Kernel->>Log: 1. 刷新管道剩余输出 (不丢任何已有字符)
    Kernel->>Log: 2. 物理追加终止印章: [jeikcode] 🛑 进程已被用户手动终止
    Kernel->>Kernel: 3. taskkill /F /T 树杀子进程，关闭文件句柄
    end

    rect rgb(255, 245, 240)
    Note over Kernel, Model: 【步骤 2: 注入带清晰归因的系统中断信号】
    Kernel->>Model: 发送 <system-event type="background_tasks_interrupt"> (明确标注用户手动终止)
    end

    Note over Model: 【步骤 3: 完美心智因果闭环】
    Model->>User: "已确认任务由您手动终止，现场日志已固化。请问我们接下来..."
```

#### 1. 持续日志文件尾部的物理印章（Log Stamp）
日志文件完整保留之前输出的所有行，在最末尾整整齐齐盖上系统戳记：
```text
Compiling syn v2.0.77
Compiling serde_json v1.0.128
Building [=========>             ] 180/520: jeikcode-core
--------------------------------------------------------------------------------
[jeikcode] 🛑 进程已于 2026-11-23 19:01:02 被用户手动终止 (Terminated by User)
[jeikcode] 现场保护: 已保留终止前全部 385 行输出，工作载荷进程树已安全回收。
--------------------------------------------------------------------------------
```

#### 2. 送达大模型的中断报文（带鲜明执行纪律）
````text
<system-event type="background_tasks_interrupt" priority="immediate">

🔔 【系统级中断：后台任务已被用户手动终止】

以下正在后台运行的任务已被人类用户在任务管理器中主动强行停止：

• 🛑 任务 [job_01HXYZ89] `cargo test --workspace`：**已被用户手动终止** (User Manually Terminated)
  ├─ 运行总耗时: 2分15秒
  ├─ 终止前最新输出: Building [=========> ] 180/520: jeikcode-core
  └─ 日志留存路径: C:\Users\Administrator\AppData\Local\Temp\jeikcode-back-<session_id>-14280.log (现场已全量固化)

【核心执行纪律】：
尊重意图：此事件是人类用户干预主动中止的，请尊重用户的终止意图，不擅自重试，停下来向用户确认下一步意图！

</system-event>
````

#### 3. 两种停止范围与复合闭环时序
* **场景 A：用户仅在看板点击某 1 张后台卡的 `[⏹ 立即停止]`（未停止整轮对话）**：
  当前活跃或处于 `held_turn` 挂起状态的 Turn 直接被该单卡中断事件立即唤醒；若用户同时发送了转向消息（如“*不要跑全量测试了，只跑 auth 模块的单测即可*”），则按两段相邻 `Role::User` 语义交付：
  $$\text{Messages} = \Big[ \text{Block 1: 中断信号 (任务被用户手动终止 + 当前增量输出)}, \text{Block 2: steer包装 (不要跑全量测试了...)} \Big]$$
  大模型在单次推理中因果完全闭环，直接回复并推进下一步。
* **场景 B：用户点击整轮对话总停止按钮（或 `/v1/*` 客户端断网取消整轮 Turn）**：
  为避免“已停止仍烧 Token”，此时**绝不立刻拉起大模型**，而是严格回收所有关联的**前台任务(最多60分钟)**（先刷新管道输出 + 追加终止印章），并将所有被停掉任务卡的编号、耗时与**截至停止时刻的当前增量输出区间**封装为待闭合记录 `pending_stop_closure` 持久化落盘；等到**下一轮真实 `userquery` 到达时**，系统自动按相同的相邻双 `Role::User` 块结构前置注入并完成闭环：
  $$\text{Messages}_{\text{next\_turn}} = \Big[ \text{Block 1: 上一轮任务已被用户手动停止 (所有停机任务卡 + 增量输出)}, \text{Block 2: 真实完整包装 userquery} \Big]$$

---

### 3.4 前端系统事件专用卡片渲染规范（Protocol-UI Decoupling）

为了彻底解决“底层复用 `Role::User` 导致人类用户以为自己打了 XML”的违和感，前端（WebUI / TUI）确立**“协议层复用 User，渲染层拦截为系统事件卡”**的解耦机制：

```typescript
// 前端拦截规则：判定消息是否为系统事件合成消息
const isSystemEvent = message.role === 'user' && message.text.startsWith('<system-event');

if (isSystemEvent) {
  // 1. 正则解析 type 属性与内部事件元数据
  const { type, priority, content } = parseSystemEvent(message.text);
  // 2. 绝不走右侧用户对话气泡组件，而是通栏渲染为独立系统事件卡
  return <SystemEventCard type={type} priority={priority} data={parsedData} />;
}
```

#### 1. 🟢 绿色系：任务成功完成卡（Task Success Card）
* **视觉色彩**：沉浸翡翠绿（Dark Theme: `border-emerald-500/30`, `bg-emerald-950/20`；Light Theme: `border-emerald-200`, `bg-emerald-50`）
* **视觉呈现**：
```
┌────────────────────────────────────────────────────────────────────────────────────────┐
│  🟢  系统事件 · 后台任务执行完毕                                          10:18:00  │
├────────────────────────────────────────────────────────────────────────────────────────┤
│  • [job_02ABCF] `npm run build`                                                        │
│    └─ 状态: ✅ 成功完成 (Exit Code 0)  |  耗时: 48s  |  产物: 18 个文件 (2.4MB)       │
│                                                                                        │
│  [👁 查看完整日志]    [📋 复制执行命令]                                                │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

#### 2. 🔴 红色系：任务异常失败卡（Task Failure Card）
* **视觉色彩**：警示玫瑰红（Dark Theme: `border-rose-500/30`, `bg-rose-950/20`；Light Theme: `border-rose-200`, `bg-rose-50`）
* **视觉呈现**：
```
┌────────────────────────────────────────────────────────────────────────────────────────┐
│  🔴  系统事件 · 后台任务异常退出                                          10:18:00  │
├────────────────────────────────────────────────────────────────────────────────────────┤
│  • [job_01HXYZ89] `cargo test --workspace`                                             │
│    └─ 状态: ❌ 执行失败 (Exit Code 101)  |  耗时: 2m15s                                │
│    ┌─ [报错摘要片段] ────────────────────────────────────────────────────────────────┐ │
│    │  assertion failed: result.is_ok()                                               │ │
│    │    left: Err(InvalidCredentials)                                                │ │
│    │   right: Ok(...) at src/auth.rs:45                                              │ │
│    └─────────────────────────────────────────────────────────────────────────────────┘ │
│                                                                                        │
│  [👁 打开抽屉看日志]    [📋 复制报错行]                                                │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

#### 3. 🟠 琥珀/灰色系：用户手动终止卡（User Terminated Card）
* **视觉色彩**：中性琥珀灰（Dark Theme: `border-amber-500/30`, `bg-amber-950/20`）
* **视觉呈现**：
```
┌────────────────────────────────────────────────────────────────────────────────────────┐
│  🛑  系统事件 · 任务已被用户手动终止                                      10:18:00  │
├────────────────────────────────────────────────────────────────────────────────────────┤
│  • [job_01HXYZ89] `cargo test --workspace`                                             │
│    └─ 状态: 🛑 已由您手动中止 (Terminated by User)  |  已跑耗时: 2m15秒                │
│    └─ 现场保护: 已固化前 385 行输出至日志，进程树已安全回收                             │
│                                                                                        │
│  [👁 检视残留日志]                                                                     │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

#### 4. 🔵 蓝色系：阶段健康巡检卡（Progress Pulse Card）
* **视觉色彩**：科技靛青蓝（`border-sky-500/30`, `bg-sky-950/20`）
* 仅显示一条极细的高级折叠条：`🔵 后台任务进度同步: cargo build [410/520] (已运行 11m)`，点击可展开 5 行最新进度，低调不抢占主视觉。

#### 5. 卡片与日志抽屉深度联动（零 Token 消耗）
在各色事件卡片底部均标配 **`[👁 查看完整日志]`** 动作按钮。用户点击后直接在 WebUI 侧边滑出日志抽屉流式调阅，**完全不打扰大模型，不消耗任何 API Token**！

---

## 四、 四大核心架构支柱与底层流水线设计

### 支柱 1：前台退让 + 日志按需懒创建 + 三级防误杀清洁工

#### 1. 前台 20 秒退让：两段式精准预算与模板拼接（防 `ArtifactMiddleware` 截断）
实查 [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L205-L210) 可知，终端工具返回后会经过 `ArtifactMiddleware`（硬阈值 `TERMINAL_THRESHOLD_BYTES = 24 * 1024 = 24,576 B`；超限触发折叠时仅保留首 `1500B` 与尾 `2200B`）。因此确立**“先裁压正文、再焊接固定模板外壳”**的定量组装算法：

1. **步骤 A（处理正文部分，上限 $\le 14\text{ KiB}$）**：
   * 调用现有 `output_sanitizer.rs` 折叠刷屏 Warn/重复行；
   * 若 UTF-8 字节仍 $> 14\text{ KiB}$，由工具内部在拼接前主动裁为：`前 3 KiB + "\n... [已写入完整日志，中段省略 N 字节] ...\n" + 尾 10 KiB`（正文总长严格 $\le 14\text{ KiB}$）。
2. **步骤 B（焊接模板外壳，占用 $\le 2.2\text{ KiB}$）**：
   * 将 6.1 中文退让小尾巴（含 `Task ID` / `PID` / `Log Path` / 初审与 `read` 参数指引）追加到裁压正文尾部；
   * **确定性保底**：合成后总字节稳定在 **`16~17 KiB < 24 KiB`**，绝不触发 `ArtifactMiddleware` 二次折叠，尾注控制字段 100% 原样直达模型。

> *注：此“先裁压数据部分（总增量 $\le 4\text{ KiB}$）、再嵌卡片模板外壳”的原则同步复用在 6.3 巡检快照与 `Block 1` 多卡停机汇总卡中，保证多任务聚合后也不溢出。*

#### 2. 日志按需懒创建、逻辑单调行游标与防丢尾排空
* **0 ~ 20s 零磁盘 I/O**：短命令全生命周期仅在内存管道缓冲，20 秒内退出只执行 **2 秒 `drain_pipes` + UTF-8 解码尾刷**即可返回，不落盘；
* **挂后台时同步复用并升级 `BackgroundLogWriter`（[bash_log.rs:L39](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L39)）**：达到 20 秒门禁或显式 `background: true` 进入后台时，调用现成 `BackgroundLogWriter::create` 在 `std::env::temp_dir()` 创建 `jeikcode-back-{session_id}-{pid}.log`（不新造平行日志类）；
* **磁盘截断与内存单调逻辑游标解耦**：
  * **复用现成滚动截断**：沿用 [bash_log.rs:L105](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L105) 单文件 `10 MB` / `2000 行` 截断规则（前 `50` 行启动头 + 最新 `1950` 行）；
  * **增量计算结构（微改造）**：在现成 `BackgroundLogWriter` 中补 `total_lines_emitted: u64`，并直接复用 `LiveBash` 现成内存环形日志缓冲（[bash_runtime.rs:L62-L70](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L62-L70) `push_log_line` / `tail_logs`）配合消费游标 `last_reported_line: u64`。每次巡检/停机直接取 `delta = total_lines_emitted - last_reported_line` 并切片最新 `5` 行或尾窗（单周期超 `2000` 行则标注溢出提示），彻底免疫磁盘重写导致的物理行号错乱；
* **直接抽出复用现成 `drain_pipes` + 流式解码**：从 [bash.rs:L1016-L1054](../crates/jeikcode-capabilities/src/tools/bash.rs#L1016-L1054) 抽出现成 **`2 秒超时 drain_pipes` + [bash.rs:L3016](../crates/jeikcode-capabilities/src/tools/bash.rs#L3016) `decode_stream_chunk(..., &[], true)` 尾刷** 为共享 helper；后台任务在 `child.wait()` 退出或被 `kill` 后**必须直接调用同一函数**完成排空落盘，再调 `BackgroundLogWriter` 新增盖戳方法追加 `[⏹ 已停止]` / `[⏰ 已超时]` 并固化最终 `incremental_tail`。

#### 3. 异步看门清洁工与三级防误杀免疫机制
清洁工执行低优先级异步清理时遵守三级活体判定（全过才可按 LRU 淘汰）：
1. **OS PID 活体探测**：Windows 调用 `OpenProcess` / Unix 调用 `kill(pid, 0)`，进程树存活则 100% 豁免；
2. **会话租约校验**：任务仍注册于活跃 `AppState` 会话状态表中则豁免；
3. **OS 句柄与事后保留窗**：文件句柄仍被占用拒绝删除，且任务退出后保留日志数小时供模型通过 `read` 回溯排查。

---

### 支柱 2：初审防死循环 + 4分钟缓存保活阶梯 + 60分钟硬上限

```mermaid
stateDiagram-v2
    [*] --> 20s_Gate: 前台交卷输出小尾巴
    
    state 20s_Gate {
        [*] --> Model_Arbitration: 模型接收到现场快照
        Model_Arbitration --> Kill_Bug: 识别为简单单测/死循环代码
        Model_Arbitration --> Promote_Job: 确认是大型编译/依赖下载/长延迟
    }

    Kill_Bug --> Clean_Kill: 立即执行 taskkill /F /T 树杀 (20秒内彻底止损)
    Clean_Kill --> [*]: 汇报代码死循环 Bug，开启修复

    Promote_Job --> Autonomous_Execution: 模型判断是否有其他并行任务
    
    state Autonomous_Execution {
        [*] --> Branch_Check: 是否有其他独立任务?
        Branch_Check --> Parallel_Work: 有 -> 继续调用 read/edit/bash 并发推进
        Branch_Check --> Held_Turn_Wait: 无 -> 模型停下(Stopped)/确认后，框架透明拦截转入 held_turn 原地挂起
    }

    Parallel_Work --> Interruption_Catch: 后台任务任意时刻跑完 -> 任意前台工具交卷时刻代际合并返回
    
    state Deep_Sleep_Timeline {
        [*] --> Stage_3m: 3 分钟 (Δ2m40s)
        Stage_3m --> Stage_7m: 7 分钟 (Δ4m00s)
        Stage_7m --> Stage_11m: 11 分钟 (Δ4m00s)
        Stage_11m --> Stage_15m: 15 分钟 (Δ4m00s)
        Stage_15m --> Stage_19m: 19 分钟 (Δ4m00s)
        Stage_19m --> Stage_23m: 23 分钟 (Δ4m00s)
        Stage_23m --> Stage_27m: 27 分钟 (Δ4m00s)
        Stage_27m --> Stage_Subsequent: ... 每 4m 脉冲 (Δt <= 240s < 5m TTL，留足 60s 安全冗余)
        Stage_Subsequent --> Stage_58m: 58 分钟 (临界预警)
    }

    Held_Turn_Wait --> Deep_Sleep_Timeline
    Deep_Sleep_Timeline --> Evidence_Review: 阶梯保活检查点到达
    
    state Evidence_Review {
        [*] --> Check_OS_Vitals: 采集 Delta IO / 编译器子进程 / 增量日志
        Check_OS_Vitals --> Rule_KeepAlive: 存在推进体征或合法等待(含 sleep / 网络阻塞) -> 推送巡检脉冲继续 held_turn 挂起
        Check_OS_Vitals --> Rule_Alert_Model: 异常停滞或疑死锁特征 -> 如实呈报体征与增量给模型裁决(不绕过模型盲杀)
        Check_OS_Vitals --> Rule_58m_Alert: 触达 58m 临界线 -> 注入 120s 紧急决断通知
    }

    Rule_KeepAlive --> Deep_Sleep_Timeline
    Rule_Alert_Model --> [*]
    Rule_58m_Alert --> [*]
```

#### 1. 20 秒语义初审 + 模型透明的自动 `held_turn` 拦截（绝不伪造 `tool_call_id`）
* 命令运行满 20 秒退让，模型立即获得现场快照；若是轻量单测死循环 Bug，模型调用 `task_ctl(action="kill")` 在 20 秒内止损；
* 若属于正常重型长任务：
  - 若模型有其他独立并行工作，可继续调度工具推进；
  - **一旦模型决定停止工具调用并输出阶段性回复（触发 `StopReason::Stopped`），无论其之前是否显式调用过 `task_ctl(action="confirm_promote")`，只要本 Turn 仍有活跃的 `PromotedForeground` 任务，调度框架即在 Turn 收尾检查点自动透明拦截并转入 `held_turn` 挂起（与现有拦截 Stop 注入 Todo 提醒同源）**；
  - **核心协议铁律——绝不系统伪造 `tool_call_id`**：框架的自动拦截提升**完全对模型透明、纯状态机挂起**，绝不私自向对话历史插入系统捏造的工具调用 ID（避免上游 Provider 不承认伪造 ID 导致协议报错或签名失效）；因此任务完成或中断唤醒时，会话中只出现纯净的 `Role::User` `<system-event>` 中断卡，紧接在模型的上一轮回复之后！

#### 2. 4 分钟保活阶梯与上游 Prompt Cache 续期（60s 安全冗余）
* 主流大模型服务商（Anthropic Claude、DeepSeek）的 Prompt Cache TTL 严格为 **5 分钟（300 秒）**；
* 设定步长上限为 **4 分钟（240 秒）**：留出整整 **60 秒安全冗余裕量**，彻底免疫网络重传与排队延迟；
* 检查点阵列（纯整数分钟）：`[ 20s, 3m, 7m, 11m, 15m, 19m, 23m, 27m, 31m, 35m, 39m, 43m, 47m, 51m, 55m, 58m ]`；
* 检查点到达时注入**脱水增量快照（Delta Snapshot）**（包含规模统计 `+420行` 与末尾 5 行进度条），单次仅消耗 ~50 Tokens（约 $0.03），避免了 100K 上下文重新 Prefill 的 $0.375 惩罚与 10 秒卡顿。
* *体征约束声明*：对于 `sleep 300` 或网络阻塞类命令，后台期出现 `0 IO / 0 吞吐` 属于完全正常的状态；内核只负责如实上报真实体征给模型判断，**绝不因“0 吞吐”擅自绕过模型直接强杀**。

#### 3. 可配置硬上限（默认 60 分钟）与动态 120 秒临界预警
* **配置复用与默认值升级**：`PromotedForeground` 硬超时直接复用 `~/.jeikcode/config.toml` 中现有的 **`[tools.bash] max_timeout_secs`**（[config/mod.rs:L139](../crates/jeikcode-config/src/config/mod.rs#L141)、[bash.rs:L56-58](../crates/jeikcode-capabilities/src/tools/bash.rs#L56-L58)），默认值由 `1800` 调整为 **`3600` 秒（60 分钟）**，支持用户在配置文件自由调大或调小（`hard_limit = bash_cfg.max_timeout_secs.max(1)`）；
* **动态预警联动公式**：绝不写死 `3480s`，统一按配置动态计算：
  - 若 `hard_limit > 180`：设定 **`warning_at = hard_limit.saturating_sub(120)`**（例如默认 `3600s` 时为 58 分钟；配 `7200s` 时自动在第 118 分钟预警），距强杀剩余 `120` 秒时推送高优先级预警；
  - 若用户在测试或特殊场景下将 `max_timeout_secs` 设为 `< 20` 秒，硬超时将自然先于 20 秒升后台门禁触发退出；
  - 看板分区标题、20s 小尾巴与 6.4 预警文案中的分钟/小时上限**全部根据实际配置 `max_timeout_secs` 动态插值渲染**（默认呈现 `60分钟` / `58分钟`）。

#### 4. 统一子进程调度模型与软延迟支持
* 底层调度对一切命令行（常规构建、`sleep 300` 延时、脚本轮询等）采用统一 OS 子进程语义，无需区分命令类型的额外开关参数；
* 任何前台命令运行满 20 秒均自动切入 `PromotedForeground` 后台监督态，在后台健康等待期间具备 100% 抢占性（用户 Steer 或 `task_ctl(action="kill")` 随时可中断），到期自然退出后以标准 `<system-event>` 中断信号唤醒。

#### 5. 非交互管道契约与阻塞处置策略（Kill & Rerun）
* **纯非交互单向管道契约**：`bash` 启动的子进程采用纯非交互输入管道与单向落盘日志流模型，`task_ctl` 专注运行期 `kill` / `confirm_promote` / `list` 控制，不向无 PTY 提示符同步的普通后台子进程写入任意 `stdin` 字符串；
* **交互阻塞实时判定与止损**：`bash` 工具提示词引导模型默认附带非交互参数（如 `-y` / `--yes` / `--non-interactive` / `CI=true` / 输入重定向）。在 0~20s 窗口内若命中 `detect_interactive_prompt_or_tui`（全屏 TUI 或末尾交互询问 + 0 CPU）直接强杀树报错；若进入后台后在 20s 初审或 4m 巡检快照中看到停留在 `[y/N]` / 密码询问 / TUI 菜单，模型应立刻调用 `task_ctl(action="kill", task_id=..., reason="Blocked on interactive prompt")` 止损并改用非交互参数重新执行。

#### 6. 上线后运行判定思路：`bash` 分流、`task_ctl` 契约与体征升级复用
为确保编码实现改动量最小且上线后运行行为完全确定，各关键分支执行以下显式判定逻辑：

1. **`bash` 工具上线执行分流判定（`bash.rs`）**：
   * **`background == true`（主动常驻分流）**：先观察 `settle_secs`（默认 3s）。若 settle 期内早退则复用共享 2s `drain_pipes` 即时返回；若到期仍存活，则调用 `BackgroundLogWriter::create`，以 `TaskKind::DetachedService` 注册到升级后的 `BashRuntimeState`（挂载于 Daemon `AppState`），返回带 `PID / 端口探活 / Log Path` 的启动成功消息（**不写入 `TaskCoordinator.active_promoted`，豁免 4m/动态预警/`hard_limit`、整轮 Stop 与 Daemon 看门狗**）。任务后续任何时候退出均产出完结事件（有客户端在线且处于活跃态/下轮前入队通知；无活跃客户端则仅写 `pending_stop_closure` 落盘，不触发大模型调用）。
   * **`background == false`（可控前台门禁）**：进入 `0..20s` 前台窗口：
     - 任一时刻退出 $\rightarrow$ 走现有 2s `drain_pipes` + 尾刷，零磁盘日志直接返回；
     - 直接调用现成 `detect_interactive_prompt_or_tui`（[bash.rs:L4675](../crates/jeikcode-capabilities/src/tools/bash.rs#L4675)，全屏 TUI 或末尾交互询问）$\rightarrow$ 立刻 tree-kill 并报错提醒使用非交互标志；
     - 直接调用现成 `looks_like_resident_service`（[bash.rs:L5557](../crates/jeikcode-capabilities/src/tools/bash.rs#L5557)）：不再强杀，仅在到达 20 秒的返回文案附提示建议下回改用 `background: true`；
     - **到达 20 秒门禁（无论命令名称或期间有无输出）** $\rightarrow$ 同步创建 `BackgroundLogWriter`，走 `TaskCoordinator` 优先举手门闸将任务以 `TaskKind::PromotedForeground` 写入 `active_promoted`，启动复用共享 2s `drain_pipes` 与动态上限监督的后台 Reader，按两段式规则返回裁压正文 + 6.1 退让小尾巴。
2. **`task_ctl` 工具精确契约（原位改造 `bash_ctl.rs`）**：
   * 参数 Schema：`{ action: "kill" | "confirm_promote" | "list", task_id?: string, reason?: string }`；
   * `action == "kill"`：校验 `task_id` 存在后发取消信号，触发后台 Reader 先调用共享 2s `drain_pipes` + 解码尾刷 + `BackgroundLogWriter` 物理盖戳，再调用现成 tree-kill（`process_utils::taskkill_tree` / Job 关闭 / pgid 强杀），从 `active_promoted`/`DetachedService` 摘除并返回日志路径与截尾结果；
   * `action == "confirm_promote"`：进入 `TaskCoordinator` 优先门闸与 `state_mutex` 复查——若发现 `!g.events.is_empty()` 或目标 `task_id` 已退出，立即回报“任务在确认前已结束，结果已入中断邮箱”；否则标记 `model_confirmed = true`、对齐全局时钟并返回确认回执；
   * `action == "list"`：只读返回 `BashRuntimeState` 中当前会话全量活跃 `PromotedForeground` 与 `DetachedService` 列表（`task_id`, `kind`, `pid`, `elapsed_secs`, `log_path`）。
3. **进程体征采集：就地升级 `bash_runtime.rs`（零新建 Win32/`/proc` 轮子）**：
   * **不新建平行模块**，直接将 [bash_runtime.rs:L769](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L769) 的旧 `tree_is_busy` 原位升级为 **`sample_process_vitals(pgid, &job) -> Option<VitalsSample>`**：
     - `#[cfg(windows)]`：**0 行新 Win32 FFI**，直接复用现成 [`JobHandle::cpu_and_io()`](../crates/jeikcode-capabilities/src/process_utils.rs#L191) 已经返回但原先被 `(_,)` 丢弃的 `(cpu_100ns, io_transfer_bytes)`；
     - `#[cfg(target_os = "linux")]`：直接放开 [bash_runtime.rs:L675-L765](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L675-L765) 中现成 `parse_linux_proc_stat` 与 `parse_linux_proc_io`（摘除 `#[cfg(test)]`），按进程组累加 `utime+stime` 与 `rchar+wchar`；
     - 其他 Unix / 受限容器环境：优雅退化为 `kill(pid, 0)` 存活探测 + `BackgroundLogWriter.total_lines_emitted` 增量差。
   * **呈现与裁决原则**：体征模块**永远只产出客观事实描述**（如 `Delta log=+420行 / IO=+185MB / CPU活跃` 或 `Delta 全零（进程存活，处于睡眠/网络阻塞/疑似死锁）`）交付模型裁决，**绝不绕过模型私自强杀**。

---

### 支柱 3：并发仲裁 + 多任务单就绪唤醒 + 全局统合心跳时钟 + 零竞态锁

面对“Agent 同时发起多个不同耗时的后台命令（如测试快、构建慢）”的极限竞态：

```
                    ┌────────────────────────┐
                    │  Agent 同时下发 3 命令 │
                    └───────────┬────────────┘
                                │
        ┌───────────────────────┼───────────────────────┐
        ▼                       ▼                       ▼
  [bash A: 5s 完结]       [bash B: 45s 完结]      [bash C: 15m 长任务]
        │                       │                       │
        │ (前台 0~20s 窗口)     │ (超 20s 自动退让)     │ (超 20s 自动退让)
        ▼                       ▼                       ▼
   【直接内存返回】        【挂入后台 + Log】      【挂入后台 + Log】
        │                       │                       │
        └───────────────┬───────┴───────────────────────┘
                        ▼
       【20s 门禁：前台 3 个 ToolResponse 同时闭合交卷！】
                        │
                        ├──────────────────────────┐
                        ▼                          ▼
               [45s: bash B 完结退出!]     [bash C 持续长跑...]
                        │                          │
                        ▼                          ▼
            【单就绪即刻唤醒！】              【受全局单一保活时钟统合】
            (唤醒模型，重置保活时钟)           (多任务合并体征，不单独闹铃)
```

1. **单就绪即刻触发，绝不“等齐所有任务”**：
   任何 1 个后台任务完结退出立即进入 `TaskCoordinator` 成为有效唤醒事件，杜绝慢任务掩盖快报错。
2. **代际瞬时防抖（Epoch Drain）**：
   唤醒瞬间或 `agent.rs:L3009` 边界调用 `drain()` 一次清空当时全部已入池事件，同步窗口内并发完成的多任务自动合并为单张通知卡。
3. **全局唯一 4 分钟保活时钟与硬超时调度判定（`GlobalPulseScheduler`）**：
   * **单一闹钟约束**：按会话维护唯一 `next_pulse_deadline = last_api_activity_at + 240s`；仅当 `active_promoted` 非空时激活；
   * **重置规则**：只要发生任意一次真实大模型 API 交互（普通工具轮回复、任务退出中断唤醒、用户 `Submit`/`Steer`、或 4m 心跳发送完毕），`last_api_activity_at` 当场刷新，时钟顺延 `+240s`；
   * **到钟执行**：到点仅扫描 `active_promoted`（严格过滤 `DetachedService`），批量调用升级后的 `sample_process_vitals` 与 `BackgroundLogWriter` 增量行并聚合为 **1 条** `<system-event type="background_task_progress">` 经 `TaskCoordinator` 投递；
   * **动态临界与硬上限判定**：每个 `PromotedForeground` 单独按 `started_at.elapsed()` 判定——当 `hard_limit > 180` 且满 **`hard_limit.saturating_sub(120)`**（默认 `3480s`）触发一次性 `hard_timeout_warning`（同步顺延 4m 时钟）；满 **`hard_limit`**（默认 `3600s`）执行 2s `drain_pipes` + 盖 `[⏰ 超时强杀]` 印章 + `tree-kill`，投递超时终止中断。
4. **优先举手门闸 + 共享顺序锁的零竞态唤醒协议（Ordered-Lock Wakeup）**：
   为确保“① 平时执行绝不卡在提升后面、② 并发撞车时提升优先于中断落定、③ 极微小时间窗内也不发生漏接或死锁”，系统在内核与外层调度之间设立单一 `TaskCoordinator`，由“**1 把共享主锁 + 1 块入口优先灯 + 1 根门铃线**”协同约束：

   | 核心部件 | 底层实现 | 守卫状态 / 职责边界 | 并发约束铁律 |
   | :--- | :--- | :--- | :--- |
   | **`state_mutex`**<br/>（唯一顺序主锁） | 短同步互斥锁<br/>（`std::sync::Mutex<CoordState>`） | 统一锁住 3 本共享账本：<br/>• `active_promoted`：活跃 `PromotedForeground` 蓝卡任务集；<br/>• `events`：已触发但未交付的中断信箱；<br/>• `waiting_in_held_turn`：是否正处于 `held_turn` 挂起等待。 | **唯一修改入口**：仅被 20s 提升登记、主动 `confirm_promote`、被动 `held_turn`、中断到达（成功/失败/4m 闹钟/手动停止）以及 `Submit`/`Cancel` 解除挂起时短暂持有（微秒级纯内存操作，**严禁跨任何 `.await` 持锁**）。 |
   | **`promoting_active` + `barrier_notify`**<br/>（门外优先举手灯） | 原子计数器 `AtomicUsize` + `tokio::sync::Notify` | 仅在进入“主动提升 `confirm_promote`”或“被动 `held_turn`”状态变更窗口时亮灯（`fetch_add(1)`），放锁后立即熄灯（`fetch_sub(1)` + `notify_waiters()`）。 | **平时恒为 `0`**，模型正常执行其他工具时不阻塞中断；只有正在触发提升瞬间才亮灯，迫使并发到达的中断线程礼让到本次提升改完账本之后再执行。 |
   | **`task_wakeup_tx / rx`**<br/>（跨层唤醒门铃线） | 异步单向通知通道<br/>（比照 [runtime.rs:L3263](../crates/jeikcode-coding/src/runtime.rs#L3263) 的 `loop_fire_rx`） | 负责把在 `runtime.rs` 现成事件循环与 `held_turn` 挂起态睡眠中的调度器拉醒，复用现成 [AgentCommand::SendSyntheticMessage](../crates/jeikcode-kernel/src/event.rs#L119)（扩展 `#[serde(default)] visible_event: bool`）唤醒推理。 | 仅当在 `state_mutex` 内确认 `waiting_in_held_turn == true` 并由本次调用将其翻回 `false` 后，于**放锁之后**按响门铃。 |

   **五大极限与日常冲突场景下的锁约束推演**：
   * **场景 1（日常非提升期：模型正在正常调用 `read`/`edit`/`bash` 等工具）**：无任何提升动作，`promoting_active == 0`、`waiting_in_held_turn == false`。任务完成或 4m 脉冲到来时检查灯为 `0`，**零等待直接进 `state_mutex`** 划掉已完成任务、写入 `events` 后放锁，模型在手头工具结束后的 [agent.rs:L3009](../crates/jeikcode-kernel/src/agent.rs#L3009) 边界顺手抽干带入，绝不会卡在“提升动作”之后。
   * **场景 2（极限撞车 A：主动提升 / `held_turn` 正在执行，同一毫秒中断到来）**：提升函数入口第一时间原子亮灯（`promoting_active += 1`）。并发到达的中断见灯亮即在 `barrier_notify.notified().await` 等待（哪怕刚进 `state_mutex` 前一瞬灯亮，二次复检发现 `> 0` 亦主动 `drop` 放锁礼让）。于是严格形成 **`[提升先锁内写定 waiting_in_held_turn = true] → [撤灯放行] → [中断紧随其后进锁看见 true 并按响唤醒门铃]`** 的确定全序。
   * **场景 3（极限撞车 B：1 纳秒窗口内中断比亮灯更早判为 `0` 并提前跑完）**：先走的中断线程必已在同一个 `state_mutex` 中留下不可逆的物理痕迹（写入 `events` 信箱，若退出则一并从 `active_promoted` 移除）。晚 1 纳秒才亮灯进锁的提升函数执行**双向复查首条铁律**：一旦发现 `!g.events.is_empty()` 或 `g.active_promoted.is_empty()`，**当场撤销挂起动作**，保持 `waiting_in_held_turn = false`，直接抽出 `events` 推回模型继续处理，彻底消灭“刚结束却被推入死等”的竞态盲区。
   * **场景 4（极限撞车 C：多任务同秒结束 / `held_turn` 期间用户突然插话 `Submit`）**：① 多个任务同毫秒完成时，抢到锁并看到 `waiting_in_held_turn == true` 的第一号任务将其翻回 `false` 后按响唯一门铃，后续同时进锁的任务见标已是 `false` 只入箱不再重复敲门，唤醒瞬间一口气 `drain()` 打包全部事件；② 若等待期间撞上用户 `Submit`，`Submit` 直接进同一把 `state_mutex` 将等待标翻为 `false` 并顺手抽走此刻已在箱内的 `events`，放锁后清 `held_turn = None` 并借助 [agent.rs:L2075](../crates/jeikcode-kernel/src/agent.rs#L2075) 原生 `AgentCommand::SendMessageWithContext` 保证 `[Block 1 系统事件, Block 2 用户消息]` 有序开跑；若用户先拿到锁，晚 1 微秒进箱的任务中断会在后续工具轮次交界被接住。
   * **场景 5（极限撞车 D：`held_turn` 期间用户点红色 ⏹ `Cancel` 撞上某任务最后 1 微秒自发退出）**：`Cancel` 进 `state_mutex` 立刻将 `waiting_in_held_turn` 置 `false` 并摘走仍存活的 `active_promoted` 执行 tree-kill + 2 秒排空盖戳；若某任务恰好前 1 微秒退出并入 `events`，`Cancel` 一并把该未消费事件收归 `pending_stop_closure` 落盘，严禁已点击停止后再触发多余的大模型恢复唤醒（防止“停后诈尸”）。

---

### 支柱 4：活跃轮次压缩绝对免疫体系（Active-Turn Compaction Immunity）

系统在内存中确立了两道不可逾越的神圣物理边界：
1. **基底边界 `sacred_floor`**：系统 Prompt、`sysuser` 规范与首条真实提问绝对豁免压缩；
2. **轮次边界 `active_turn_start`**：最新提问 $q_3$ 之后的一切工具调用、小尾巴、中断信号受 `msgs[boundary..]` 保护，**100% 原始保留（Kept Verbatim）**。

#### 三大压缩全场景覆盖横评（JeikCode vs Claude 官方逆向）

| 场景 | 触发策略分支 | 👑 绝不压什么 (100% 豁免) | ✂️ 究竟压什么 (Target & Output) | Claude 官方对比 |
| :--- | :--- | :--- | :--- | :--- |
| **场景 1：首轮自身自爆** | `Overflow Attempt 0` | `sacred_floor`、用户意图、中断信号 | **只压当轮早期已结束的 `Role::Tool`**<br/>$\rightarrow$ 原始输出落盘，原地变 1 行带有 `artifact://` 句柄的 Stub 存根。 | 💥 **崩溃/拒绝压缩**<br/>(无轮内存根化机制) |
| **场景 2：新轮发信踩线** | `Auto Compaction`<br/>(`manual_plan`) | `sacred_floor`、新轮提问 $q_3$、近期 25% 工作区 | **整批切除 $q_3$ 之前的历史完结轮次 ($q_1, q_2$)**<br/>$\rightarrow$ 历史全文归档，原地折叠为 1 条带锚点的 LLM 结构化摘要消息。 | ⚖️ **服务端原生 Compaction 块**<br/>(但无物理 Artifact 回查) |
| **场景 3：后轮中途膨胀** | `midturn_auto`<br/>(+ 极限叠加 Attempt 0) | `sacred_floor`、**当前活跃轮次正在跑的全部工具与中断** | **精准切除当轮之前的旧历史 ($q_1, q_2$)**<br/>$\rightarrow$ 抽旧保新；若当轮自身仍超限，再压当轮早期工具为 Stub。 | 🚫 **中途跳过压缩 (Skipped)**<br/>(无法 Mid-Turn 抽历史) |

#### 五维代码级零折断风险推演
1. **类型隔离与存根豁免**：中断信号枚举为 `Role::User`，存根扫描器严格限定 `m.role != Role::Tool continue`，**0% 存根化风险**；
2. **字符预算裕度**：常规折叠严格限定 `m.role != Role::Tool` 跳过，且即使触发最极限溢出重试（`Overflow attempt == 1`），源码单条裁切阈值也是按上下文窗口动态放宽的 `budget = (ctx_window * 2).max(8_000)` 字符（例如 128K 窗口达 `256,000` 字符、256K 窗口达 `512,000` 字符），远高于仅 300~500 字符的 `<system-event>` 中断卡，**0% 截断风险**；
3. **跨代因果闭环**：历史中断已被消费，归档为结构化摘要并保留 `artifact://` 物理句柄，逻辑与物理完全闭环；
4. **排版防粘连**：采用纯文本代码块（````text ````）与 `\n\n` 隔离，杜绝 Markdown setext 语法折叠；
5. **ToolCall 1:1 严格合规**：中断信号在工具产出合法 `ToolResponse` 之后以独立 `Role::User` 入队，**0% 引发 HTTP 400 孤儿错误**。

---

## 五、 Steer 机制复用、中断前置时序与零新锁并发设计

系统 100% 沿用 JeikCode 现成的成熟 Steer 流水线（[runtime.rs:3601](../crates/jeikcode-coding/src/runtime.rs#L3601) 的 `compose_steer_text` 包装与 [agent.rs:2963-3027](../crates/jeikcode-kernel/src/agent.rs#L2963-L3027) 多卡片独立入队）。

### 核心调整：中断信号绝对前置插入 & 无需额外联合锁判定原理
在外部物理事件（后台任务退出）与人类主观意图（多张 Steer 卡片）同时到达时，**中断信号具有最高优先级，必须排在所有用户 Steer 消息的最前面插入；且在 `busy` 态任意子阶段均无需在 Steer 与中断之间新加联合锁：**

1. **分箱存储 + 单写者独占保证无夹心乱序（双独立请求线 IRR + 单总线主控）**：用户多条 `Steer` 写入内核原有的 `steer: Mutex<VecDeque<SteerInput>>` 队列（[L2211-2227](../crates/jeikcode-kernel/src/agent.rs#L2211-L2227)，支持 [L2159](../crates/jeikcode-kernel/src/agent.rs#L2159) `CancelSteer` 独立撤回而不误伤中断），后台中断写入 `coord.state_mutex.events`，**两条异步“请求线”完全隔离、互不堵锁、且均不直接写 `convo`**；整棵会话唯一真正修改 `convo` 的写者只有 `run_turn` 单线程主循环（与 Turn 入口 `process_send_message`）。即便用户在连发 `Steer1 / Steer2 / Steer3` 中间穿插了中断到达，也绝对不会出现 `[Steer1, 中断, Steer2]` 的夹心穿插。
2. **微周期末尾“中断采样检查点” + 边界硬连线优先级编码（无需新增联合锁）**：
   * **工具批末尾 / 无工具收尾采样（对应 CPU 指令周期末查 `INTR`）**：`run_turn` 在工具批结束熔断前（[L5573](../crates/jeikcode-kernel/src/agent.rs#L5573)）与 `pending_calls.is_empty()` 准备退出或走 hook 续写前（[L4768](../crates/jeikcode-kernel/src/agent.rs#L4768)、[L4843](../crates/jeikcode-kernel/src/agent.rs#L4843)），统一以**非嵌套独立短查**检查 `!steer.is_empty() || coord.has_pending_interrupts()`——既保护正在进行的 `ToolCall/ToolResult` 原子配对不被腰斩，又确保刚到的中断能在当前小轮一落地立刻拉起下一小轮；
   * **小轮发包前优先仲裁（对应 8259A 固定优先级编码器）**：`run_turn` 进入 [agent.rs:L2963-3027](../crates/jeikcode-kernel/src/agent.rs#L2963-L3027) 后，先获取并释放 `steer` 锁走完 `10ms × 2`（共 20ms）多卡连击合并窗口（[L2975-2985](../crates/jeikcode-kernel/src/agent.rs#L2975-L2985)）；**在 20ms 窗口彻底结束后、`convo.push` 前一刻**，独立短锁抽干 `coord.state_mutex.events`（两锁绝不嵌套），按硬编码优先顺序先压入 `Block 1: interrupts` 再压入 `Block 2: steered`（且仅用户 `Steer` 触发 [L3003](../crates/jeikcode-kernel/src/agent.rs#L3003) `round = 1` 预算重置）；
   * 若在 `coord.state_mutex` 放锁后至发起流式期间又有极迟中断到达，它会留在 `events` 锁存器中并于下一次周期边界或 `held_turn` 门闸复查时被无遗漏接住。
3. **迟到 Steer 回落、`held_turn` 与 `Cancel`（NMI）的全子态闭环**：
   * 若极迟 `Steer` 在小轮尾部未被本轮抽走、经 [L2248-2260](../crates/jeikcode-kernel/src/agent.rs#L2248-L2260) 落入 `pending` 再走 `drain_pending -> process_send_message` 新启一轮（首轮 `initial_prompt_round == true` 跳过 `L2963` 队列），与状态 B/C `held_turn` 接 `Submit` 相同，统一在 [L2075](../crates/jeikcode-kernel/src/agent.rs#L2075) 压入用户消息前抽取 `coord.state_mutex.events` 拼入前置上下文，严格守住 `[Block 1 中断, Block 2 用户输入]` 次序；
   * 若并发撞上整轮 `Cancel`（等价最高级 **NMI 不可屏蔽停机信号**），[L2149-2158](../crates/jeikcode-kernel/src/agent.rs#L2149-L2158) 清空 `steer` 缓冲的同时，外层 `Cancel` 进 `coord.state_mutex` 回收 `active_promoted` 并将尾部事件收归 `pending_stop_closure`，严禁停后触发恢复唤醒。

| 组成原理 / 操作系统概念 | JeikCode Adaptive-Sentry 对应工程机制 | 无跨队列大锁仍能保证“中断优先”的实质约束 |
| :--- | :--- | :--- |
| **独立请求锁存线 (IRR)** | `steer: Mutex<VecDeque<SteerInput>>` vs `coord.state_mutex.events` | 双邮箱隔离锁存，外设事件与用户多卡转向并发到达互不阻塞；`CancelSteer` 撤卡绝不误伤中断。 |
| **短关中断与仲裁锁 (CLI/STI)** | 仅 `TaskCoordinator.state_mutex` + `promoting_active` | 只守卫 `held_turn` 休眠位与 `events`/`active_promoted` 账本切换，微秒级放锁，从不在 `steer`/推理期持长锁。 |
| **微周期末中断采样 (INTR Check)** | [L4768](../crates/jeikcode-kernel/src/agent.rs#L4768) / [L4843](../crates/jeikcode-kernel/src/agent.rs#L4843) / [L5573](../crates/jeikcode-kernel/src/agent.rs#L5573) | 不打断进行中的工具批配对，小轮结束或准备收尾前统一采样，防误停/防漏接。 |
| **静态优先级编码器 (8259A)** | [L2963-3027](../crates/jeikcode-kernel/src/agent.rs#L2963-L3027) & [L2075](../crates/jeikcode-kernel/src/agent.rs#L2075) 写入定序 | 先完 `steer` 20ms 合并窗，再贴着 `convo.push` 前抽干 `events` 并硬编码排到所有 `Steer` 最前端。 |
| **低功耗休眠挂起 (Halt/WFI)** | `held_turn` + `task_wakeup_rx` | 模型无事时停发 API 等待外设信号，一旦事件入箱立刻唤醒续跑；遇 `Cancel`（NMI）最高级直停。 |

* **场景 A：中断到达 + 用户点了多张 Steer 卡片**：
  $$\text{Messages} = \Big[ \text{纯粹系统中断信号}, \text{steer包装}[\text{steer1}], \text{steer包装}[\text{steer2}] \dots \Big]$$
  时序因果自然顺畅：模型先感知客观物理事实（任务谁跑完了、报错是什么），紧接着接收人类转向指令，单次推理完成因果闭环。
* **场景 B：中断到达，用户未干预（纯机器自治）**：
  $$\text{Messages} = \Big[ \text{纯粹系统中断信号} \Big]$$

---

### 5.1 双类执行模型、全端点生命周期与跨轮闭合规范

经过全库各接入端点（WebUI、TUI、`/v1/*` 兼容接口、Headless CLI `-p`、ACP）的深度架构核对，系统确立**“双类正交任务模型 + `Role::User` 相邻双块闭合”**规范，消除多端点生命周期割裂：

| 对比维度 | `前台任务(最多60分钟)：` (`PromotedForeground`) | `后台任务（主动停止）：` (`DetachedService`) |
| :--- | :--- | :--- |
| **触发来源** | 原前台命令运行满 20 秒被动升级 | 显式传入 `background: true` 主动脱离启动 |
| **Turn 生命周期** | **隶属当前 Turn 承诺**：模型停下输出工具或阶段文本触发 `Stop` 时，框架**自动透明拦截并转入 [runtime.rs](../crates/jeikcode-coding/src/runtime.rs#L6373) `held_turn` 挂起**，**不发 `TurnFinished` / `Done`**，也不伪造虚构 `tool_call_id` | **脱离当前 Turn 常驻**：启动并确认就绪后当前 Turn 可正常完结交卷，进程留存在会话后台 |
| **超时与巡检** | 执行 4 分钟缓存保活脉冲、58 分钟预警、60 分钟硬上限（`3600` 秒） | **无 60 分钟强杀、无 4 分钟巡检脉冲**，直至手动 `kill` 或 Daemon 进程退出 |
| **整轮 Stop / 断网行为** | **语义严格随 Turn 终止**：回收进程树、强刷日志加印章，提取所有中断任务卡的**当前增量输出**记入持久化 `pending_stop_closure`（不立即烧大模型） | **完全豁免整轮 Turn 取消与 Daemon 30m 空闲看门狗**，继续在 Daemon 所属 `session_id` 下常驻存活 |
| **退出现场处理** | 挂起期内仅以纯净 `Role::User` `<system-event>` 中断卡唤醒当前 Turn 继续收尾；若已因整轮 Stop 中断，则留待下一轮闭合 | 无论 `Exit 0` 或异常退出均产出事件：客户端在线时即时推送；**客户端不在线时仅落盘不调大模型** |
| **匿名无 `user` `/v1/*` 会话** | 同上（严格跟随该轮 HTTP Turn 与断线 `Cancel` 生命周期） | 允许创建并在 Daemon 退出前持续保留（开发者可从 WebUI 回到该 `api-<uuid>` 会话查看日志或手动停止） |

#### 全链路 5 态运行与交互控制总表（状态机 × UI 主按钮 × 任务看板）

| 运行状态分支 | 内层 `agent`（推理脑） | 外层 `runtime` 状态机 | 输入框旁主按钮 | 右侧任务看板与事件归宿 |
| :--- | :--- | :--- | :--- | :--- |
| **状态 A：边等后台边推进其他工作** | 正常执行其他工具（`read`/`edit`/`bash` 等） | `active_turn` 存活，处于 `RuntimePhase::InTurn` | **`busy`（⏹ 停止按钮）** | 蓝卡 `前台任务` 运行中；中断就绪时在 [agent.rs:L3009](../crates/jeikcode-kernel/src/agent.rs#L3009) 轮次边界自动并入上下文 |
| **状态 B：模型停下进 `held_turn` 等待通知** | **空闲休眠**（停发大模型请求，0 Token 空转） | 透明维持外层 `active_turn` 与 **`RuntimePhase::InTurn`** | **保持 `busy`（⏹ 停止按钮）**<br/>不触发停止态切换 | 蓝卡长跑 + 全局 4m 心跳；通过 `TaskCoordinator` + `task_wakeup_rx` 零竞态唤醒并派发 `SendSyntheticMessage { visible_event: true }` |
| **状态 C：状态 B 等任务期间用户新发消息 (`Submit`)** | 立即被新消息拉起继续推理 | 先锁内清除 `waiting_in_held_turn` 与 `held_turn = None`，**外层 `active_turn` 不断档**（现行逻辑按 Steer 包裹 `<user-query>` 送入） | **全程保持 `busy`（⏹）**<br/>零 `busy→stop→busy` 抖动 | 蓝卡继续独立运行不受打断；仅当锁内恰好已有待交付事件时由 `SendMessageWithContext` 顺手抽干置顶注入，否则投递纯净用户消息，后续通知仍由底层中断通道驱动 |
| **状态 D：仅剩紫色 `DetachedService` 常驻服务 (`background: true`)** | 本轮回复完成并退出 | 正式发送 `TurnFinished`，切回 `RuntimePhase::Ready` | **恢复空闲 `Idle`**（可开启下一轮新对话） | 紫卡 `后台任务（主动停止）` 留存常驻看板（豁免 Daemon 30m 看门狗与整轮 `Cancel`） |
| **状态 E：用户点击红色 ⏹ 总停止（或客户端断网 `Cancel`）** | 若正在推理则触发 Cancel | 清空 `held_turn` 与 `active_turn`，切回 `RuntimePhase::Ready` | **立即恢复空闲 `Idle`** | 仅回收本轮全部蓝卡（先 2 秒排空管道、解码尾刷、物理盖戳），摘要写入 `pending_stop_closure`；**紫卡豁免存活** |

#### 全端兼容性落地要点
1. **`CLI -p` 与 `ACP` 自然闭环**：因为 `前台任务(最多60分钟)` 在挂起等待期间处于透明 `held_turn` 拦截状态，不会过早发出 `TurnFinished`（[main.rs](../crates/jeikcode-cli/src/main.rs#L3534-L3590) / [dispatch.rs](../crates/jeikcode-cli/src/acp/dispatch.rs#L251-L285)），自动化脚本与 IDE 会持续跟踪到任务真正完结、报错修复后再统一交卷退出。
2. **`/v1/*` 流式与非流式边界**：
   - `stream=true` 时，在 `held_turn` 期间由 [compat_api.rs](../crates/jeikcode-daemon/src/compat_api.rs#L1241-L1266) 的 SSE `KeepAlive`（15 秒一次 `"ping"`）维持连接不断，无需重连即可在同一响应流内拿到最终结论；
   - `stream=false`（非流式）期间响应体无字节下发，若长时间等待触发调用方/网关 HTTP 超时断开，服务端自动按 [compat_api.rs:L1163](../crates/jeikcode-daemon/src/compat_api.rs#L1163) `HttpDisconnectGuard` 回收本轮 `PromotedForeground` 前台任务并存入 `pending_stop_closure`，于同一 `user` 下一轮请求闭合。
3. **跨轮统一 `[Block 1 + Block 2]` 相邻双 `Role::User` 闭合、数据结构与持久化透传**：
   - 会话侧持久化 `pending_stop_closure` 队列结构体规范（落盘于会话元数据或伴生 `.tasks_closure.json`）：
     ```rust
     #[derive(Serialize, Deserialize)]
     pub struct ClosedTaskRecord {
         pub task_id: String,
         pub kind: TaskKind,           // PromotedForeground | DetachedService
         pub command: String,
         pub close_reason: CloseReason,// UserStopTurn | ClientDisconnected | DetachedExited(Option<i32>) | Killed
         pub duration_secs: u64,
         pub log_path: String,
         pub incremental_tail: String, // 经 2s drain_pipes + 尾刷 + ≤2~4 KiB 裁压的增量快照
         pub closed_at_ms: u64,
     }
     ```
   - 整轮 Stop / `/v1/*` 断网或客户端离线期间 `DetachedService` 退出时，**仅执行追加落盘入 `pending_stop_closure`（不唤起大模型）**；下一轮真实 `userquery` 到达准入层时原子取出并清空该队列，按 `Block 1` = `Message::synthetic_user`（`visible_event = true`）、`Block 2` = `Message::user` 成对前置注入；
   - 保留 `synthetic: true` 让 [compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L959-L1044) 的 `sacred_floor` 与 `active_turn_start` 精准锚定真实提问；[lib.rs:L11097-11104](../crates/jeikcode-daemon/src/lib.rs#L11097-L11104) 投影层判定式更新为 `internal = (record.synthetic && !record.visible_event) || record.internal_origin.as_deref() == Some("verify_cadence")`、`editable = record.role.eq_ignore_ascii_case("user") && !record.synthetic && ...`，将 `visible_event` 同步写入 `.snapshot` 与 [display.rs](../crates/jeikcode-capabilities/src/session/display.rs#L57-L77)（`display.jsonl`），配合前端 [legacy.ts](../webui/src/lib/wire/legacy.ts#L168-L188) 实现刷新不丢卡、不可误编辑；
   - 上游序列化保持各自兼容策略：[responses.rs](../crates/jeikcode-capabilities/src/provider/responses.rs#L575-L611)、[anthropic.rs](../crates/jeikcode-capabilities/src/provider/anthropic.rs#L691-L728)、[gemini.rs](../crates/jeikcode-capabilities/src/provider/gemini.rs#L602-L640) 与 [ollama.rs](../crates/jeikcode-capabilities/src/provider/ollama.rs#L388-L413) 自动合并相邻 `user`；[openai_compat.rs](../crates/jeikcode-capabilities/src/provider/openai_compat.rs#L878-L884) 保持两条独立 `Role::User` 字符串发送，不破坏既有 Prompt Cache 前缀测试（[L2926-L2942](../crates/jeikcode-capabilities/src/provider/openai_compat.rs#L2926-L2942)）。

---

## 六、 协议层脱水报文与标准化 Wire-Protocol 规范

### 6.1 前台 20 秒退让交卷小尾巴（附加于 ToolResponse 尾部）
````text
--------------------------------------------------------------------------------
【⚠️ 进程已自动分离至后台运行 - 待初审仲裁】

• 任务标识 (Task ID): job_01HXYZ89
• 命令原文 (Command): `cargo test --workspace`
• 进程编号 (PID): 14280 (工作载荷 WinPID: 18924)
• 持续日志路径 (Log Path): C:\Users\Administrator\AppData\Local\Temp\jeikcode-back-<session_id>-14280.log

【调度说明】：
当前命令在前台已持续运行达到 20 秒门禁，现已安全切入可控后台管道（前台任务，最长60分钟）。
任务执行完毕或状态变更时，内核将【自动通过系统中断信号】唤醒你处理结果。
• 若你当前还有其他互相独立且不干扰的任务未完成，可放心继续推进其他任务；
• 若暂无其他独立任务，直接停止调用工具并作简短说明（或调用 `task_ctl(action="confirm_promote", task_id="job_01HXYZ89")`），系统会自动原地挂起等待唤醒。

【快速检视指引 (使用只读工具 read)】：
* 非必要请勿读取全量日志；默认读取最新尾部片段或关键字检索，示例：
  - 读取尾部最新 30 行: `read(path="C:/Users/Administrator/AppData/Local/Temp/jeikcode-back-<session_id>-14280.log", offset=-30)`
  - 定位报错行及上下文: `read(path="C:/Users/Administrator/AppData/Local/Temp/jeikcode-back-<session_id>-14280.log", keyword="error", upward=10, downward=20)`

【20秒初审与悲观预期原则】：
1. 建立最坏耗时预期：基于该命令的上下文、源码规模与参数，悲观预估其合理的最坏执行时间（如无索引大SQL/Mongo慢查询、依赖下载、全量编译、非流式长对话、普通单测、大文件读写、sleep延时等）。
2. 正常耗时安心等待：对于全量编译、非流式模型对话、sleep 软延时等已知耗时任务，60分钟内终端静默属于物理正常现象，可放心挂起等待系统中断通知。
3. 超时排错与果断止损：若当前运行时间已显著超出最坏预估（例如轻量单测运行超过 20 秒），极可能是由于代码缺陷、内联脚本死循环（如 while(true)）所致。若现有输出不足以确诊，请先检索日志排查；若确诊异常，请果断调用 `task_ctl(action="kill", task_id="job_01HXYZ89", reason="...")` 强杀止损并开始修复代码。
--------------------------------------------------------------------------------
````

### 6.2 纯粹系统中断信号（Pure Interrupt Signal）

#### 常规完结/失败报文：
````text
<system-event type="background_tasks_interrupt" priority="immediate">

🔔 【系统级中断：后台任务已完成】

以下正在后台运行的任务已经执行结束并返回结果：

• ❌ 任务 [job_01HXYZ] `cargo test`：异常失败 (Exit Code 101)
  └─ 报错摘要: assertion failed: result.is_ok() (src/auth.rs:45)

• ✅ 任务 [job_02ABCF] `npm run build`：成功完成 (Exit Code 0, 耗时 48s)

【指令】：上述后台任务已就绪，请在后续决策中直接利用这些结果。

</system-event>
````

#### 用户手动终止报文：
````text
<system-event type="background_tasks_interrupt" priority="immediate">

🔔 【系统级中断：后台任务已被用户手动终止】

以下正在后台运行的任务已被人类用户在任务管理器中主动强行停止：

• 🛑 任务 [job_01HXYZ89] `cargo test --workspace`：**已被用户手动终止** (User Manually Terminated)
  ├─ 运行总耗时: 2分15秒
  ├─ 终止前最新输出: Building [=========> ] 180/520: jeikcode-core
  └─ 日志留存路径: C:\Users\Administrator\AppData\Local\Temp\jeikcode-back-<session_id>-14280.log (现场已全量固化)

【核心执行纪律】：
尊重意图：此事件是人类用户干预主动中止的，请尊重用户的终止意图，不擅自重试，停下来向用户确认下一步意图！

</system-event>
````

### 6.3 4 分钟阶段巡检与工具增量快照报文
````text
<system-event type="background_task_progress">

🔔 【系统级通知：后台长任务阶段健康巡检】

• 任务标识: job_01HXYZ89 (`cargo build --release`)
• 运行总耗时: 已持续运行 11 分钟 (当前周期增量: 4 分钟)
• 物理体征: 过去 4m 写入磁盘 185MB，CPU 占有率 88%，活动编译器: rustc (PID 18924)

【本周期增量输出快照 (区间: 日志 L320 ~ L740，共增量 +420 行)】:
┌─ [最新 5 行增量进度] ──────────────────────────────────────────
│   Compiling hyper v1.4.1
│   Compiling tokio-util v0.7.12
│   Compiling reqwest v0.12.7
│   Compiling jeikcode-core v0.1.0
│    Building [=======================>   ] 410/520: jeikcode-core
└───────────────────────────────────────────────────────────────
(提示: 完整 420 行增量已持久化至日志文件，若有排查需要可调用 read 工具按行号读取)

【调度指令】：
• 若你当前还有其他互相独立且不干扰的任务未完成，可放心继续推进其他任务；
• 若暂无其他独立任务，直接停下回复等待（或调用 `task_ctl(action="confirm_promote", task_id="job_01HXYZ89")`），系统将继续挂起等待下一阶段回调。

</system-event>
````

### 6.4 动态临界预警报文（默认 `3600s` 配置下按 58 分钟 / 60 分钟动态插值）
````text
<system-event type="hard_timeout_warning" priority="urgent">

⚠️ 【任务接近 60 分钟硬上限警戒】

任务 [job_01HXYZ89] `cargo build --release` 已持续运行 58 分钟。
距离操作系统硬超时强杀还剩 120 秒。

请立即决策：
1. 若构建处于最终链接阶段且仍在写磁盘，可等待其自然闭环；
2. 若已无实质产出，请主动调用 task_ctl(action="kill", task_id="job_01HXYZ89") 优雅终止并收集现场日志。

</system-event>
````

---

## 七、 最小改动工程策略、缺陷清理与架构落地清单

为确保改造遵循**“能直接调用就原样复用、基座优秀带缺陷则原位升级、仅不可替代核心增量自研、冲突遗留彻底废除”**的最小 Diff 原则，先给出四分类工程边界，再逐一落盘缺陷修复与清理清单。

### 7.0 最小改动四分类工程边界（零重造轮子准绳）

| 分级策略 | 纳入模块与现有符号（禁止另起平行轮子） | 改动性质与约束说明 |
| :--- | :--- | :--- |
| **A. 现成优秀机制：100% 直接复用（零重写）** | • 交互阻塞探针：[detect_interactive_prompt_or_tui](../crates/jeikcode-capabilities/src/tools/bash.rs#L4675)<br/>• 常驻服务识别提示：[looks_like_resident_service](../crates/jeikcode-capabilities/src/tools/bash.rs#L5557)<br/>• 编码与终端防乱码：[decode_stream_chunk](../crates/jeikcode-capabilities/src/tools/bash.rs#L3016)、`apply_utf8_locale_env`、`JobHandle::taskkill_tree`（[process_utils.rs:L228](../crates/jeikcode-capabilities/src/process_utils.rs#L228)）<br/>• Steer 全流水线：`compose_steer_text`（[runtime.rs:3601](../crates/jeikcode-coding/src/runtime.rs#L3601)）、`steer` 双击合并窗与 `CancelSteer`（[agent.rs:L2159-2186](../crates/jeikcode-kernel/src/agent.rs#L2159-L2186)、[L2963-3027](../crates/jeikcode-kernel/src/agent.rs#L2963-L3027)）<br/>• 挂起与恢复基座：`held_turn` 挂起元组（[runtime.rs:L2837](../crates/jeikcode-coding/src/runtime.rs#L2837)、[L6373](../crates/jeikcode-coding/src/runtime.rs#L6373)）、[cancel_controllers_and_finish_held](../crates/jeikcode-coding/src/runtime.rs#L7797)、`SendMessageWithContext`（[agent.rs:L1957](../crates/jeikcode-kernel/src/agent.rs#L1957)）<br/>• 正文脱水、活跃轮免疫与 UI 只读投影：[output_sanitizer.rs](../crates/jeikcode-capabilities/src/tools/output_sanitizer.rs)、[output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs)、[compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L959-L1044)、[legacy.ts](../webui/src/lib/wire/legacy.ts#L168-L188) | 原封不动直接调用现成函数/方法，保留既有单元测试，不新增包装层或重复实现。 |
| **B. 现成有 BUG / 缺口：原位修复升级后复用** | • [BackgroundLogWriter](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L39)：补 `total_lines_emitted` 逻辑游标、OS 活体/会话 LRU 免疫、物理盖戳与批量刷盘（并复用 [LiveBash::tail_logs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L62-L70) 内存环）；<br/>• [BashRuntimeState](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L140) & `LiveBash`：上提至 Daemon `AppState` 长驻、`is_background` 升为 `TaskKind`；<br/>• [bash.rs:L1016-1054](../crates/jeikcode-capabilities/src/tools/bash.rs#L1016-L1054) `drain_pipes`：抽为共享 helper 供后台退出/`kill` 复用；<br/>• [bash_runtime.rs:L769](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L769) `tree_is_busy`：就地升为 `sample_process_vitals`（保留 [JobHandle::cpu_and_io()](../crates/jeikcode-capabilities/src/process_utils.rs#L191) 原先丢弃的 IO 计数器与现成 `parse_linux_proc_io`）；<br/>• [AgentCommand::SendSyntheticMessage](../crates/jeikcode-kernel/src/event.rs#L119)：增量扩展 `#[serde(default)] visible_event: bool` 复走现有分发通道（无需新增平行枚举变体）；<br/>• [bash_ctl.rs](../crates/jeikcode-capabilities/src/tools/bash_ctl.rs)：沿用现成工具注册骨架就地重实现为 `task_ctl`。 | **最小侵入原则**：修补既有源码的单一缺陷后直接作为新系统构件，绝不“旧类不动 + 新写第二套”。 |
| **C. 真正不可替代部分：核心自研（半复用结构）** | • **`TaskCoordinator`**：自研 `state_mutex` + `promoting_active` 优先举手门闸（挂靠或嵌入 `BashRuntimeState`），复刻 [runtime.rs:L3263](../crates/jeikcode-coding/src/runtime.rs#L3263) `loop_fire_rx` 模式新增 `task_wakeup_rx`；<br/>• **`GlobalPulseScheduler`**：会话单一 4m 脉冲 + 动态 `warning_at` / `hard_limit` 硬顶调度；<br/>• **跨 Turn 闭环持久化 & 实时控制端点**：`ClosedTaskRecord` / `pending_stop_closure`、`GET /sessions/:id/tasks`、`POST /tasks/:id/kill`、`GET /tasks/:id/log` 与前端 `Chat.tsx` 双区任务看板。 | 核心并发安全边界与新交互能力独立自研并配完整单测，同时接口直接衔接 Class A/B。 |
| **D. 过期冲突旧逻辑：彻底废除清理** | `BusyKind` / `IdleAction` / `classify_idle` / 15s 0-CPU 静默强杀（[bash.rs:L985-1006](../crates/jeikcode-capabilities/src/tools/bash.rs#L985-L1006)）；`silent_kill_secs` / `second_levell_secs` / `decision_prompt` / `AWAIT_DECISION_MARK`；`long_bash_keyword_actions` / `long_bash_command_keyword` / `looks_like_long_job` / `<id>.bashkw.json` 侧存与配置；`legacy_bash_runtime_state()` 及进程级全局静态封装；`BackgroundAlert` 旧提醒通道与 [status_reminder.rs:L140-L227](../crates/jeikcode-capabilities/src/session/status_reminder.rs#L140-L227)；`LiveBash::is_background: AtomicBool`。 | **全量删除**，不保留兼容垫片或开关回退（详细符号边界见 7.2 节）。 |

---

### 7.1 现行代码必须修复的 BUG、缺口与持久化断点

| 序号 | 缺陷位置 | 现行代码问题详情（实查确认） | 目标修复措施 |
| :---: | :--- | :--- | :--- |
| **1** | [live_api.rs](../crates/jeikcode-daemon/src/live_api.rs#L575-L608)、[L1893-L1896](../crates/jeikcode-daemon/src/live_api.rs#L1893-L1896)、[lib.rs](../crates/jeikcode-daemon/src/lib.rs#L12276-L12288)、[parts.rs](../crates/jeikcode-coding/src/parts.rs#L329-L333)、[bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L193-L203)、[L533-L581](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L533-L581) | **跨 Turn 状态失联与遗留单例泄漏**：无 TUI/`/live` 托管的 `/chat` 与 `/v1/*` 回合在每轮结束调用 `handle.shutdown()` 销毁 `CodingRuntime`；下轮新建空 `BashRuntimeState` 并覆写 `session_state_index[session_id]`，导致上轮后台任务失联；同时仍保留 `legacy_bash_runtime_state()` 进程级兜底回退，且删除会话时缺乏对挂靠常驻后台的连带清理。 | 将 `BashRuntimeState` 与 `TaskCoordinator` 上提至 Daemon `AppState`（`DashMap<SessionId, Arc<...>>`）长期驻留，`PrepareOptions` 优先复用；收口下线 `legacy_bash_runtime_state()`；`DELETE /projects/:hash/sessions/:id`（`delete_session`）时连带清理关联 `DetachedService` 与状态索引条目。 |
| **2** | [daemon/main.rs](../crates/jeikcode-daemon/src/main.rs#L17-L19)、[lib.rs](../crates/jeikcode-daemon/src/lib.rs#L23654-L23691) | **Daemon 30m 看门狗误杀风险**：`daemon` 模式下默认 `idle_timeout = 1800s`，`spawn_idle_timeout_task` 仅检查活跃连接与 `active_chats`，会在无活跃 Turn 时直接关停仍在运行的 `DetachedService`。 | 看门狗循环新增显式 `DetachedService` 存活检查；存在任意常驻后台任务时豁免空闲关机，直到主动停止或显式关闭 Daemon。 |
| **3** | [bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L668-L714)、[L1008-L1054](../crates/jeikcode-capabilities/src/tools/bash.rs#L1008-L1054)、[L1250-L1262](../crates/jeikcode-capabilities/src/tools/bash.rs#L1250-L1262)、[bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs) | **后台能力双缺口 & 退出丢尾输出 BUG**：<br/>① 后台状态仅用单一 `is_background: bool`，无法区分 `PromotedForeground` 与 `DetachedService`；显式 `background: true` 仅在 `!st.success()` 发告警（遗漏正常 `Exit 0` 完结通知），且后台分支缺少 `60m` 硬超时强杀与 `58m` 预警；<br/>② 现有后台读循环（`L694-713`、`L1250-1262`）在 `child.wait()` 返回后直接 `break`/`return`，未排空管道残留字节与尾刷多字节解码器，导致快退/报错尾行丢失。 | 将 `is_background` 升级为 `TaskKind` 二元枚举（`PromotedForeground` / `DetachedService`）：前者受 `held_turn`、4m 脉冲、`58m` 预警、`60m` 硬上限并随整轮 Stop 终止；后者补全 `Exit 0` 通知且豁免 60m 与 4m 脉冲。所有后台读取器在 `wait()` 退出及被 `kill` 后**必须统一执行前台同款 2 秒超时 `drain_pipes` + UTF-8 解码器尾刷**再落盘、盖戳并截尾通知。 |
| **4** | [bash_log.rs](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L6-L140)、[bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L662) | **日志池误删与截断游标失真**：<br/>① `enforce_global_lru_pool`（50 文件池）仅按 `mtime` 淘汰，静默长任务日志会被短命令误删；<br/>② 日志超过 `10MB` / `2000` 行后会触发截断保留前 50 + 后 1950 行，若按磁盘物理行号记游标会导致 4m/停机增量算错；<br/>③ 终止任务时未追加物理终止印章；<br/>④ 每次 `append` 触发一次系统 `flush`，高频日志存在 I/O 放大。 | 补齐 4 项能力：OS 存活 PID + 活跃 `session_id` 免疫校验；基于只增不减的**单调递增逻辑总行数 `total_lines_emitted: u64`（配合内存增量环）**追踪游标，免疫文件截断重写影响；停机排空后物理盖戳 `[⏹ 已停止]`；批量/定时刷盘优化；日志文件名统一对齐 `jeikcode-back-{session_id}-{pid}.log`。 |
| **5** | [lib.rs](../crates/jeikcode-daemon/src/lib.rs#L605-L615)、[L11097-L11140](../crates/jeikcode-daemon/src/lib.rs#L11097-L11140)、[message.rs](../crates/jeikcode-kernel/src/message.rs#L186-L206)、[display.rs](../crates/jeikcode-capabilities/src/session/display.rs#L57-L77) | **事件可见性与重放断层**：当前 `internal = msg.synthetic \|\| ...` 过滤会整条隐藏 `synthetic` 消息，且 `turn_input_is_real_user_message`（`L17643`）拦截纯合成唤醒；`Message` 与 `display.jsonl`（`DisplayRecord`）均缺乏 `visible_event` 标识，且缺乏 `pending_stop_closure` 与离线 `DetachedService` 退出记录的磁盘持久化结构。 | 在 `Message` 与 `DisplayRecord` 中新增 `#[serde(default)] pub visible_event: bool`（保持 `synthetic: true` 确保 `sacred_floor` 与 `active_turn_start` 不受干扰），投影层下发 `internal: false, editable: false`；`pending_stop_closure` 与离线事件持久化至会话元数据；放行合法 `<system-event>` 唤醒入口。 |
| **6** | [lib.rs](../crates/jeikcode-daemon/src/lib.rs#L20938-L20960)、[L25420-L25615](../crates/jeikcode-daemon/src/lib.rs#L25420-L25615)、[Chat.tsx](../webui/src/components/Chat.tsx#L14454) | **控制/流式日志/基线恢复接口缺口 & 空待办 UI 遮蔽**：Daemon 目前仅有全量读文件接口 `fs_read`（`L20938`，路由 `L25496`），缺少单任务停机路由、按偏移分页的增量日志读取接口与首屏恢复接口；`Chat.tsx` 仅在 `activeTodos` 非空时挂载底部看板（`stickyTodoPanel`），导致刷新页面或无 Todo 会话看不到任务监控区。 | 新增 `GET /sessions/:id/tasks`（网页首次打开 / `F5` 刷新 / 断线重连基线拉取）、`POST /tasks/:id/kill`、`GET /tasks/:id/log`（支持逻辑游标/尾部读取）及 `/events` 任务状态增量推送；前端看板挂载条件改为 `activeTodos.length > 0 \|\| runningTasks.length > 0`，右侧拆分为 `前台任务(最多60分钟)：` 与 `后台任务（主动停止）：` 双分区。 |
| **7** | [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L205-L210)、[config/mod.rs](../crates/jeikcode-config/src/config/mod.rs#L141-L180)、[L3830](../crates/jeikcode-config/src/config/mod.rs#L3830)、[mcp/config.rs](../crates/jeikcode-capabilities/src/mcp/config.rs#L121-L123) | **`24 KiB` 尾截冲突 & 硬上限 `1800` 过低**：`ArtifactMiddleware` 在 `bash.rs` 返回后运行且对终端工具仅保留末尾 `2200B`，大输出连同中文小尾巴超过 `24 KiB` 时会被截断尾注关键字段；配置与 MCP 默认上限为 `1800` 秒（30m）且单测 `L3830` 断言默认 `1800`。 | 采用“正文 $\le 14\text{ KiB}$ + 模板 $\le 2.2\text{ KiB}$”两段式组装，确保总长 $< 24\text{ KiB}$；将 `config/mod.rs`（含单测 `L3830`）与 `mcp/config.rs`（`L121, L123`）的默认 `1800` 升至 **`3600`**，保持 `max_timeout_secs` 配置动态生效并由 `warning_at = hard_limit.saturating_sub(120)` 动态计算预警阈值。 |
| **8** | [event.rs](../crates/jeikcode-kernel/src/event.rs#L119)、[agent.rs](../crates/jeikcode-kernel/src/agent.rs#L2074)、[L2741-L2755](../crates/jeikcode-kernel/src/agent.rs#L2741-L2755)、[L2996-L3006](../crates/jeikcode-kernel/src/agent.rs#L2996-L3006)、[L4768](../crates/jeikcode-kernel/src/agent.rs#L4768) | **唤醒续航轮次错清 & Cancel 误吞客观事件风险**：<br/>① `L3003-3004` 当前将“熔断计数重置”与 `round = 1; round_cap = self.max_rounds;` 耦合在同一块内；<br/>② 当 `keep_interrupted_context = false` 时，现成 `SendSyntheticMessage` 推进的续轮在 `L2074` 先记录 `rollback_len`，遇 Cancel 会用 `truncate(rollback_len)` 连带擦除刚注入的系统中断卡；<br/>③ 无工具收尾处 `L4768`/`L4843` 仅检查 `steer` 队列未采样中断邮箱。 | ① 状态变更中断仅重置防死循环计数器（`repeat_rounds`、`identical_output_rounds`、`echo_rounds`、`tool_loop_state.reset()`），**严禁顺手重置 `round = 1`**（防止 4m 心跳无限续杯 `max_rounds`）；<br/>② 直接给现成 `AgentCommand::SendSyntheticMessage` 增加 `#[serde(default)] visible_event: bool` 复走原有分发通路；当 `visible_event == true` 时将 `rollback_len` 记在压入系统事件**之后**，保证 Cancel 不吞物理事件；<br/>③ `L4768`/`L4843`/`L5573` 统一非嵌套短查 `!steer.is_empty() \|\| coord.has_pending_interrupts()`。 |
| **9** | [task.rs](../crates/jeikcode-capabilities/src/tools/task.rs#L749-L893)、[tools/mod.rs](../crates/jeikcode-capabilities/src/tools/mod.rs#L160-L173) | **子 Agent（`worker`）跨父级作用域污染风险**：`task` 工具直接通过 `Agent::builder()` 启动子 Agent 并沿注册表挂载父会话 `BashTool`，外层没有 `CodingRuntime` 与 `held_turn` 循环；若子 Agent 跑命令超 20 秒并写入父 `TaskCoordinator.active_promoted`，会错乱父会话挂起状态且子 Agent 自身 `Stopped` 后无人唤醒。 | 挂载子 Agent 工具集时为 `BashTool` 绑定子级独立作用域（与父 `TaskCoordinator.active_promoted` / `held_turn` 彻底隔离：子任务内采用独立子级状态等待或内部子调度闭环，退出 `task` 前收口完毕，绝不污染父会话状态机）。 |

---

### 7.2 现行代码重构与遗留路径清理映射表

为保证编码 Agent 精确替换仓库中与新架构冲突的实现，下表按目标行为列出需移除或重构的具体符号边界：

| 现行代码位置 / 符号 | 冲突表现 | 目标改造动作 |
| :--- | :--- | :--- |
| **`BusyKind` 自动升级分支、`tree_is_busy` & 15s 0-CPU 静默收网器** ([bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L985-L1006)、[L1092-L1147](../crates/jeikcode-capabilities/src/tools/bash.rs#L1092-L1147)、[bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L84-L129)) | `BusyKind` / `IdleAction` 仅凭 CPU 忙碌度自动挂起制造死循环盲区；`bash.rs:L985-1006` 在第 15 秒对 0 CPU 静默任务直接按 Exit 0 强杀，阻碍 `sleep 300` 等合法命令进入 20s 门禁；`KillResident` 提示仍含旧工具名。 | **废除并删除 `BusyKind`、`IdleAction`、`classify_idle` 与 `bash.rs:L985-1006` 15s 静默强杀分支**；将 `tree_is_busy`（`L769`）就地改造成体征采样器 `sample_process_vitals`；**直接复用** `detect_interactive_prompt_or_tui` 与 `looks_like_resident_service`（仅提示 `background: true`，不强杀）。 |
| **进程级全局单例与 `BackgroundAlert` 遗留封装** ([bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L497-L670)、[status_reminder.rs](../crates/jeikcode-capabilities/src/session/status_reminder.rs#L140-L227)) | `legacy_bash_runtime_state()` 及其 12 个全球态包装函数破坏多会话隔离；`BackgroundAlert` + `append_background_task_lines` 与 `append_session_long_keyword_lines` 抢消费中断或注入旧关键字。 | **彻底删除 `legacy_bash_runtime_state()` 全套全局函数、`BackgroundAlert` 结构体/队列、`append_background_task_lines` 与 `append_session_long_keyword_lines`**；保留 `status_reminder.rs` 内 `Current date` 与 `Turn round` 逻辑，由挂载于 `AppState` 的 `BashRuntimeState` + `TaskCoordinator` 统一收口。 |
| **旧静默超时与关键字白名单体系** ([config/mod.rs](../crates/jeikcode-config/src/config/mod.rs#L148-L180)、[bash.rs:L5444](../crates/jeikcode-capabilities/src/tools/bash.rs#L5444)、[manager.rs:L1280](../crates/jeikcode-capabilities/src/session/manager.rs#L1280)、[parts.rs:L660](../crates/jeikcode-coding/src/parts.rs#L660)) | `silent_kill_secs = 60`、`second_levell_secs = 120`、`decision_prompt`、`looks_like_long_job`、`<id>.bashkw.json` 侧存与 `long_bash_command_keyword` 对应旧的“关键字白名单免杀”策略，与统一 20s 门禁冲突。 | **彻底删除该体系全部代码、侧存文件读写与配置字段**（移除 `long_bash_keyword_actions`、`long_bash_command_keyword`、`looks_like_long_job`、`decision_prompt`、`AWAIT_DECISION_MARK`、`<id>.bashkw.json` 读写及 `BashRuntimeState` 中的 `session_long_keywords` 全套方法；`silent_kill_secs` / `second_levell_secs` 下线移除）。 |
| **无豁免的工具循环熔断器** ([agent.rs](../crates/jeikcode-kernel/src/agent.rs#L5420-L5431)、[L5573-L5590](../crates/jeikcode-kernel/src/agent.rs#L5573-L5590)、[L5719-L5744](../crates/jeikcode-kernel/src/agent.rs#L5719-L5744)) | `repeat_rounds`（上限 `7`）仅比对参数签名且除 `real_steer_pending` 外不重置计数，长任务中反复调用 `task_ctl` / `read` 易误熔断。 | 对 `task_ctl` 显式豁免；保留对 `read` 的真死循环防守，并将熔断计数重置绑定到**任意状态变更中断**（仅清 `repeat_rounds` / `identical_output_rounds` / `echo_rounds` / `tool_loop_state`，不归零 `round`）。 |
| **`StopReason::Stopped` 无条件终结 Turn** ([runtime.rs](../crates/jeikcode-coding/src/runtime.rs#L3263)、[L6079-L6388](../crates/jeikcode-coding/src/runtime.rs#L6079-L6388)) | 非 `/loop`/Goal 模式下收到 `StopReason::Stopped` 直接发 `TurnFinished` 并结束无托管 `CodingRuntime`；`held_turn` 缺用户 `Submit` 清理逻辑与任务唤醒通道。 | ① 直接复用现成 `held_turn` 机制（`L6373` / `L7797`），新增与 `loop_fire_rx`（`L3263`）并列的 `task_wakeup_rx` 配合 `TaskCoordinator` 在 `active_promoted` 非空时透明挂起；<br/>② 锁内若 `!events.is_empty()` 或 `active_promoted.is_empty()` 则当场撤销挂起直接交付；<br/>③ 收到用户 `Submit` 仅在锁内清除 `waiting_in_held_turn` 与 `held_turn = None` 后直通转发（若锁内恰有事件走现成 `SendMessageWithContext`）；<br/>④ 事件唤醒复用扩展后的 `AgentCommand::SendSyntheticMessage { text, visible_event: true }`。 |
| **`bash_ctl.rs` 重构为 `task_ctl`** ([bash_ctl.rs](../crates/jeikcode-capabilities/src/tools/bash_ctl.rs)) | 当前仅承载即将废除的 `long_bash_keyword_actions`。 | **原位删除旧工具实现并替换为 `task_ctl`**（沿用现成 `Tool` 注册与运行时注入骨架，实现 4.2 第 6 节 `kill` / `confirm_promote` / `list` 契约），并将日志检视提示参数严格对齐 [read.rs](../crates/jeikcode-capabilities/src/tools/read.rs)（`offset` / `limit` / `keyword` / `upward` / `downward`）。 |

---

### 7.3 核心接入实现片段与互补基础设施复用

```rust
// 1. TaskCoordinator：优先举手门闸 + 共享顺序锁双向防漏协议（短同步锁，绝不跨 await）
struct CoordState {
    events: Vec<InterruptEvent>,
    active_promoted: HashSet<TaskId>,
    waiting_in_held_turn: bool,
}

// 【提升入口：confirm_promote / held_turn 进入态变更前调用】
let _gate = coord.enter_promotion_gate(); // promoting_active.fetch_add(1, Release); Drop 时减 1 并 notify_waiters()
{
    let mut g = coord.state_mutex.lock().unwrap();
    if !g.events.is_empty() || g.active_promoted.is_empty() {
        // 双向保底：哪怕中断先于举手 1ns 进锁并结束，此时邮箱已非空或任务已结束 -> 撤销挂起直接交付
        let ready = std::mem::take(&mut g.events);
        g.waiting_in_held_turn = false;
        drop(g);
        dispatch_or_finish(ready);
    } else {
        g.waiting_in_held_turn = true; // 锁内确认邮箱空且任务存活 -> 安全进入 held_turn
        held_turn = Some(turn_snapshot);
    }
}

// 【中断到达入口：任务完成 / 失败 / 4m 脉冲 / 手动停止】
loop {
    let notified = coord.barrier_notify.notified(); // 先注册，防错过撤牌唤醒
    if coord.promoting_active.load(Ordering::Acquire) == 0 {
        let mut g = coord.state_mutex.lock().unwrap();
        if coord.promoting_active.load(Ordering::Acquire) == 0 {
            if event.is_terminal() { g.active_promoted.remove(&event.task_id); }
            g.events.push(event);
            let should_wake = std::mem::replace(&mut g.waiting_in_held_turn, false);
            drop(g);
            if should_wake { let _ = task_wakeup_tx.send(()); }
            break;
        }
        drop(g);
    }
    notified.await;
}
```

```rust
// 2. 内核采样检查点与边界顺序抽排（agent.rs:L4768 / L4843 / L5573 + L2963-3027，无需新加联合锁，绝不嵌套持锁）
// Checkpoints (L4768, L4843, L5573): 非嵌套短查 `!steer.is_empty() || coord.has_pending_interrupts()` 提前拦截进入下一小轮
// Step A (L2963): 先短锁抽干 `steer`（含现有 10ms×2 连击防抖窗口）并立即释放 steer 锁
// Step B (L2987前): 紧接在 convo.push 前一刻独立短锁抽干 `coord.state_mutex.events`
let interrupts = coord.drain_pending_interrupts();
if !interrupts.is_empty() {
    reset_loop_fuses_only(&mut tool_loop_state, &mut repeat_rounds, &mut echo_rounds); // 不修改 round
    let mut event_msg = Message::synthetic_user(format_interrupt_summary(&interrupts));
    event_msg.visible_event = true; // 穿透至 display.jsonl & WebUI (internal:false, editable:false)
    convo.push(event_msg); // 必排在 Steer 前面 (Block 1)
}

for input in steered {
    let mut message = Message::user_with_images(input.text.clone(), input.images.clone());
    message.id = input.message_id.clone();
    convo.push(message); // 紧跟在后 (Block 2)
}

// 注：对于 L2248 迟到 Steer 落入 pending 或 held_turn 接 Submit（SendMessageWithContext），
// 同样在 agent.rs:L2075 push 用户消息前抽取一次 `coord` 事件并置 `visible_event = true` 写入 Block 1。
```

**可直接复用的现成基础设施（含原位小改升级）**：
* [process_utils.rs](../crates/jeikcode-capabilities/src/process_utils.rs#L191) + [bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L675-L813)：无需新开文件，直接将 `tree_is_busy` 原位升级为 `sample_process_vitals`——Windows 复用 `JobHandle::cpu_and_io()` 现成返回的 `(cpu_100ns, io_bytes)`，Linux 放开 `parse_linux_proc_stat` / `parse_linux_proc_io`，其他 Unix 优雅降级为 `kill(pid, 0)` + [BackgroundLogWriter](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L39) 增量行。
* [compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L959-L1044)：`sacred_floor` 与 `active_turn_start` 已跳过 `synthetic: true` 消息，零改动天然保护活跃轮次。
* [output_sanitizer.rs](../crates/jeikcode-capabilities/src/tools/output_sanitizer.rs) & [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs)：作为先导正文压缩与全局兜底管线继续复用。
* [legacy.ts](../webui/src/lib/wire/legacy.ts#L168-L188)：直接复用 `resolveInternal` / `resolveEditable` 服务端权威字段控制事件卡渲染与只读保护。

---

## 八、 全维度方案收益全面评测

| 评测维度 | 传统阻塞调度 | Adaptive-Sentry 2.0 | 提升效果 |
| :--- | :--- | :--- | :--- |
| **算法死循环 Bug 识别时间** | 持续空转至 `max_timeout` (通常 10~60 分钟) | **15~20 秒内**通过初审门禁秒杀 | **时效提升 95%+，彻底解决死循环盲区** |
| **正常重型编译误杀率** | 约 30%~40% (因长时间无输出被 Agent 急躁强杀) | **趋近于 0%** (强制休眠 + I/O 生理体征压制) | **大型项目交付成功率极大跃升** |
| **并发任务与插话崩溃率** | 易引发 ToolCall 孤儿配对失败 (HTTP 400) | **0%** (前台工具合法交卷 + 离散 User 消息) | **会话健壮性达到工业级水准** |
| **Prompt Cache 显存保活率** | 超过 5 分钟静默直接被集群驱逐 | **100% 锁死在 4m (240s) 阶梯内** | **单次节省 92% 成本，首字响应提速 15 倍** |
| **人类主动干预可控性** | 缺乏手段，杀任务常导致模型误判重跑 | **50/50 看板 + 日志抽屉 + 物理盖戳明确归因** | **人类最高干预权，0 误判、0 盲目重试** |
| **架构代码侵入度** | 逻辑分散在多处启发式规则 | **充分复用 Steer / `held_turn` / `output_sanitizer` 等现有设施** | **边界清晰、模块低耦合、易逐步合入与验证** |
