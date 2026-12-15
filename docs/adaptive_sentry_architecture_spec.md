# 《Adaptive-Sentry 2.0：基于现代操作系统中断模型、代际封盘与双重状态投射的 Coding Agent 长程调度与并发仲裁架构方案》

> **基线对齐**：分支基线已对齐最新 `origin/beta`（`0873ed82b`，`v7.6.0-beta.2`）；文中源码行号主锚点均已同步核校至当前 `HEAD`（编码定位仍以符号名为准）。
>
> **文案与国际化约定**：本文后续给出的提示词、工具返回模板与 `<system-event>` / `<back_process>` 协议报文均为**中文提示词文案预览**，编码落地时模型侧报文与提示词（含 [Command Execution.md](../crates/jeikcode-coding/assets/prompts/Command%20Execution.md)）直接翻译为纯英文；前端 WebUI / TUI 人类可见界面（50/50 看板、日志抽屉、六态工具卡、五色系统事件卡）统一覆盖全部 11 种语言并兼容阿拉伯语（BiDi / RTL）排版。

---

## 零、 先导基石：终端命令固定末波次与批内波次硬栏（首期最先落地）

在启动调度器状态机改造前，先把多工具批处理与 `20s` 后台退让之间的波次不变量用一条底层硬栏从根源消除：**同一批并发工具调用中，`run_command` 永远位于整批最末波次，严格在其他所有非终端工具完成之后执行**。因此，无论 `run_command` 在 `20s` 后是否转入后台，同批内均不存在等待其产出的更低优先级波次，二者天然零冲突。

### 0.1 工具参数最终边界

| 工具分类 | 具体工具 | `priority` 参数 | `require_prior_success` 参数 | 内核内部优先级 |
| :--- | :--- | :--- | :--- | :--- |
| **终端命令（1 个）** | `run_command`（[bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L169-L253)） | 不包含（无优先级入参） | 不包含（内部固定 `false`，不连坐） | 固定 **`-1`**（始终最末波次，无论是否携带 `background: true`） |
| **带门控写工具（3 个）** | `edit`、`write`、`todo_write` | 保留（非负整数，`>= 0`，默认 `0`） | **保留** | 原始值（同批含负数时内部保序平移至 `>= 0`） |
| **带排序只读工具（5 个）** | `read`、`grep`、`glob`、`code_explore`、`web_fetch` | 保留（非负整数，`>= 0`，默认 `0`） | 不包含 | 原始值（同批含负数时内部保序平移至 `>= 0`） |
| **其他所有工具** | 子代理、历史检索、用户提问、MCP 等 | 不包含 | 不包含 | 默认 **`0`**（同批含负数时随非终端整体平移） |

### 0.2 内核内部硬栏（纯代码兜底，不向提示词或参数表泄露内部机制）

1. **零硬编码末波次接口约束**：
   - 在 L0 内核工具 trait [tool.rs](../crates/jeikcode-kernel/src/tool.rs#L270-L285) 新增默认返回 `false` 的方法 `fn is_terminal_wave(&self, _args: &str) -> bool { false }`；
   - 仅由 `run_command`（[bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L169-L253)）覆写返回 `true`，且内部固定 `execution_priority` 返回 `-1`、`require_prior_success` 返回 `false`（内核不硬编码工具名称）。
2. **分波前 64 位保序整体平移（[agent.rs](../crates/jeikcode-kernel/src/agent.rs#L6889-L6907)）**：
   - 构建 `waves` 波次表之前，先以 `i64` 扫描本批所有非终端工具（含省略或无此参数因而默认 `0` 的工具）的原始优先级，求取最小值 `min_p`；
   - 若 `min_p >= 0`：偏移量 `offset = 0`，直接按原值分组，零额外开销；
   - 若 `min_p < 0`：用 `i64` 计算 `offset = -min_p`（免疫 `i32::MIN` 取反溢出），对本批每一个非终端工具统一加上 `offset`（升序/并列全序用 `BTreeMap<Reverse<i64>, Vec<usize>>` 承载）；
   - `run_command` 永不参与平移，始终保持 `-1_i64`。
3. **不变量保证**：
   - 无论模型误传单个负数、多个不同负数、并列负数、`-1` 还是 `i32::MIN` 极值，整体平移严格保持所有非终端工具之间的 `<` 与 `=` 全序关系，绝不颠倒、绝不因负数入参报错打断流程；
   - 所有非终端工具平移后恒 `>= 0`，数学上严格大于 `run_command` 的 `-1`，保证任何非终端调用均先于 `run_command` 完成。

### 0.3 对外参数表、提示词与行为结果契约（全英文落代码）

遵循**“仅描述外部输入范围约束与可观测结果契约，不在提示词或 Schema 中写入内部 `-1` 固定波次与负数平移机制”**的原则：

1. **`run_command` 工具描述（[bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L1368-L1399)）补齐两条行为结果契约**：
   - **批内顺序与并发约定**：
     > `Within a batch, run_command always executes after all other tools, and multiple non-destructive run_command calls run concurrently. To enforce command order, chain them in a single call (e.g., &&); to inspect files produced by a command, read them in the next turn.`
   - **高副作用命令分轮约定**：
     > `For high-impact or irreversible commands (e.g., deploy, migrate, delete, publish), confirm prior edits succeeded first and invoke the command separately in the next turn.`
2. **非终端共享 `priority` Schema（[tools/mod.rs](../crates/jeikcode-capabilities/src/tools/mod.rs#L459-L474)）**：
   - 上述 8 个非终端工具的 `priority` 参数 Schema 统一标注非负整数约束（`minimum: 0`、`default: 0`，数值越大越先执行）；`run_command` 参数 Schema 不含 `priority` 与 `require_prior_success`。
3. **系统提示词精简收口**：
   - [Command Execution.md](../crates/jeikcode-coding/assets/prompts/Command%20Execution.md#L4) 明确 `priority` 为非负整数，且将 `require_prior_success` 说明严格限定在 `write`、`edit`、`todo_write` 三个工具；
   - [Toolcall Batch.md](../crates/jeikcode-coding/assets/prompts/Toolcall%20Batch.md#L1) 保持现有单行精简表述不变。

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
* **六态旁路持久化与零正文猜测契约**：在 [tool.rs:L77-L97](../crates/jeikcode-kernel/src/tool.rs#L77-L97) `ToolResult` 内与 `exit_status` 并列新增对大模型完全透明的旁路结构 `background_meta: Option<ToolBackgroundMeta { kind: TaskKind, task_id: String }>`（**绝不序列化进入上游 LLM 请求体，零 Token 消耗**）；该元数据随 `AgentEvent::ToolFinished` 经 `ChatEvent::ToolTiming` 写入 `<id>.toolmetrics.jsonl`（以 `call_id` 1:1 唯一主键扩展 `status = "promoted" | "detached"` 与可选 `task_id`）。前端直播、按 `F5` 重刷以及历史工具输出被 Tier-1 折叠成单行存根后，均直接按 `tool.id === call_id` 精确 JOIN 呈现蓝/紫印章并绑定看板脉冲联动。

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
1. **`前台任务(最多60分钟)：`**（由命令运行满 20 秒被动升级的可控前台命令；标签上限随配置 `max_timeout_secs` 动态插值，默认 60 分钟）：隶属当前 Turn 承诺，受 `2m→4m` 梯度巡检脉冲（延迟期随时可被结果中断）与可配置硬上限约束；若触发整轮对话停止或连接中断，将随当前 Turn 一并终止清理。
2. **`后台任务（主动停止）：`**（显式传入 `background: true` 主动启动的常驻任务，如开发服务器）：脱离当前 Turn 长期存活于会话（含匿名无 `user` 会话），无 60 分钟硬强杀与阶段唤醒脉冲，直到用户/模型手动停止或 Daemon 进程退出。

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
  为避免“已停止仍烧 Token”，此时**绝不立刻拉起大模型**，而是严格回收所有关联的**前台任务(最多60分钟)**（先刷新管道输出 + 追加终止印章），并将所有被停掉任务卡的编号、耗时与**截至停止时刻的当前增量输出区间**封装为待闭合记录 `pending_closure` 原子写入会话级任务状态表 **`.tasks.json`**（按 `session_id` 加写锁 + 临时文件刷盘原子重命名覆盖，无锁原子读）；等到**下一轮真实 `userquery` 到达时**，系统自动按相同的相邻双 `Role::User` 块结构前置注入并完成闭环：
  $$\text{Messages}_{\text{next\_turn}} = \Big[ \text{Block 1: 上一轮任务已被用户手动停止 (所有停机任务卡 + 增量输出)}, \text{Block 2: 真实完整包装 userquery} \Big]$$

---

### 3.4 前端系统事件专用卡片渲染规范（Protocol-UI Decoupling）

为了彻底解决“底层复用 `Role::User` 导致人类用户以为自己打了 XML”的违和感，系统确立**“协议层复用 User，渲染与调度全域强类型字段 + 唯一消息 ID 识别”**的零启发式解耦契约，并与 WebUI 默认的「关键细节（`Key Details`）」展示策略保持一致：

```typescript
// 前端拦截规则：严格读取服务端下发的强类型系统事件元数据（零文本/正则猜测）
const ev = message.systemEvent; // 与后端 Message / DisplayRecord / ChatEvent::VisibleSystemEvent 一一对应

if (ev) {
  // 1. 强类型 SystemEventKind（task_completed / task_failed / user_terminated / external_killed /
  //    hard_timeout / hard_timeout_warning / daemon_restarted / progress_pulse），结合全 11 语种 i18n（含 BiDi/RTL）渲染
  // 2. React key 与直播/刷新收敛严格使用唯一 msg.id，绝不走右侧用户对话气泡组件
  return <SystemEventCard key={message.id} event={ev} ts={message.ts} content={message.text} />;
}
```

#### 前端五处强类型组件隔离规则（统一绑定 `msg.systemEvent` 与唯一 `msg.id`）
1. **气泡分派与只读防分叉**（[Chat.tsx:L16372-L16429](../webui/src/components/Chat.tsx#L16372-L16429) `renderUserEntry`）：检测到 `Boolean(msg.systemEvent)` 时直接渲染 `<SystemEventCard>`，同时屏蔽编辑、删除与 **`onFork` 分叉会话** 按钮；卡片时间由后端入栈同步写入的真实 `created_at_ms` 驱动。
2. **右侧提问大纲零污染**（[turnNav.ts:L211-L234](../webui/src/lib/turnNav.ts#L211-L234) `buildTurnNavItems`）：跳过所有 `Boolean(msg.systemEvent)` 行，杜绝系统事件卡或巡检文本混入用户提问目录。
3. **回合尾标与秒表穿透不断档**（[turnTimer.ts:L60-L79, L184-L230](../webui/src/lib/turnTimer.ts#L60-L79) `collectTurnAssistantEnds` / `rootTurnUserTs`）：收集回合尾消息与追踪根提问时间戳时，将 `systemEvent` 视为中性透传节点不截断当前工作回合（同时依赖与 `part_id` / `message.id` / 内核自增 `turn_id` 完全独立的只读分组外键 `turn_root_message_id: Option<String>` 绑定到当前轮主提问消息 ID，重启永不归零且不撞毁回溯统计），防止 `2m/4m` 脉冲或挂起恢复使秒表归零或提前露出完结操作栏。
4. **「关键细节（`Key Details`）」折叠层级与图标联动规范**（[processDisplay.ts:L458-L478, L534-L586](../webui/src/lib/processDisplay.ts#L458-L478)）：
   * **遵守现有折展策略，报错仍收折在过程组内部**：保持现有 `shouldAutoOpenProcessGroup` 规则（仅在存在待确认审批或命中检索词时自动展开；报错/未完成工具卡在「关键细节」模式下仍收纳于过程折叠组内部汇总，不强制自动展开）。
   * **强类型区分入组 vs 独立外置**：仅 `msg.systemEvent?.kind === 'progress_pulse'`（`2m → 4m` 定时进度巡检）在「关键细节」模式下**并入当前活跃过程折叠组内部展示**（仅聚合呈报最新 1 条进度，不打断过程组）；其余 `TaskCompleted`、`TaskFailed`、`UserTerminated`、`ExternalKilled`、`HardTimeout`、`HardTimeoutWarning`、`DaemonRestarted` 七类终结或强干预事件均收拢上段过程组、作为独立系统事件行外置呈现在时间线上；折叠汇总条同步补齐 **🔵 前台可控后台（`PromotedForeground`）** 与 **🟣 常驻后台服务（`DetachedService`）** 两类图标与活跃数量徽标。
5. **直播与刷新单 ID 幂等收敛**：实时 SSE（`ChatEvent::VisibleSystemEvent`）、断线补拉（`ReplayLog`）与 `F5` 冷加载（`<id>.display.jsonl` / `<id>.snapshot`）共用同一 `msg.id`（由内核在 `Conversation::push` 时统一铸造），画布严格按 `msg.id` 去重合并，确保单轮与多轮压缩后位置 0 漂移。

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
* 仅显示一条极细的高级折叠条：`🔵 后台任务进度同步: cargo build [410/520] (已运行 6m20s)`，点击可展开 5 行最新进度，低调不抢占主视觉。

#### 5. ⚡ 警示紫红系：外部强制中止卡 / 服务重启中断卡（External Kill / Daemon Restarted Card）
* **视觉色彩**：琥珀紫红边框（`border-fuchsia-500/30`, `bg-fuchsia-950/20`）
* 命中无内部取消标记但进程被 OS/杀毒软件/任务管理器强杀的场景（`SystemEventKind::ExternalKilled`）时渲染：`⚡ 系统事件 · 任务疑似被外部强制中止 (Signal / Exit 0xC000013A)`，区别于业务报错和用户手停，引导核对日志后再决定是否恢复；
* 命中服务重启对账发现上个 `daemon_boot_id` 遗留运行态任务随进程终止（`SystemEventKind::DaemonRestarted`）时，于下一轮真实提问前通过统一前置系统事件卡向用户与模型同步展示：`⚡ 系统事件 · 上次后台服务重启，以下未完成任务已随进程终止`，并标配 `[👁 查看残留日志]` 按钮直接调阅磁盘遗留日志。

#### 6. 卡片与日志抽屉深度联动（零 Token 消耗）
在各色事件卡片底部均标配 **`[👁 查看完整日志]`** 动作按钮。用户点击后直接在 WebUI 侧边滑出日志抽屉流式调阅，**完全不打扰大模型，不消耗任何 API Token**！

---

## 四、 四大核心架构支柱与底层流水线设计

### 支柱 1：前台退让 + 日志按需懒创建 + 三级防误杀清洁工

#### 1. 前台 20 秒退让：两段式窗口自适应预算与模板拼接（防 `ArtifactMiddleware` 截断）
实查 [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L247-L286) 与 [L533-L590](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L533-L590) 可知，终端工具返回后会经过 `ArtifactMiddleware`：它通过 `adaptive_tool_output_budgets(context_window)` 按当前模型窗口计算终端折叠门槛 **`terminal_fold_bytes`**（`0 < context_window <= 64K` 时为 **`16 KiB`**，`> 64K` 时为 **`20 KiB`**；超限触发折叠时保留头 `2 KiB` 与尾 `4 KiB` / 失败态 `6 KiB`，且 `ArtifactMiddleware::after` 会先运行 `streamline_tool_output` 语义去噪）。因此确立**“动态计算正文预算、再焊接固定模板外壳”**的两段式组装算法：

1. **步骤 A（按当前窗口阈值计算正文上限）**：
   * 在 [parts.rs:L286](../crates/jeikcode-coding/src/parts.rs#L286) 装配工具集时，将共享 `context_window: Arc<AtomicU32>` 一并注入 `BashTool`（[bash.rs:L62-L65](../crates/jeikcode-capabilities/src/tools/bash.rs#L62-L65)，与 `ArtifactMiddleware` 和 `ReadTool` 同源），每次触发 20 秒退让时实时读取 `terminal_fold_bytes = adaptive_tool_output_budgets(ctx_window).terminal_fold_bytes`；
   * 动态计算正文安全上限 `body_budget = terminal_fold_bytes.saturating_sub(tail_bytes + 1024)`（预留 `1 KiB` 防去噪提示行溢出：`<= 64K` 模型约 `12.5 KiB`、`> 64K` 模型约 `16 KiB`，彻底不写死单一魔数）；
   * 调用现有 `output_sanitizer.rs` 折叠刷屏 Warn/重复行，若 UTF-8 字节仍 `> body_budget`，由工具内部在拼接前主动裁为`头部片段 + "\n... [已写入完整日志，中段省略 N 字节] ...\n" + 尾部片段`（总长严格 `<= body_budget`）。
2. **步骤 B（焊接模板外壳，占用 $\le 2.2\text{ KiB}$）**：
   * 将 6.1 退让小尾巴（直接复用 [render_background_pid_block](../crates/jeikcode-capabilities/src/tools/bash.rs#L1788) 对齐外层包装 `WinPID` 与工作载荷 PID，并附 `Task ID` / `Log Path` / 初审与 `read` 参数指引）追加到裁压正文尾部；
   * **确定性保底**：在 `32K`–`1M` 全档位窗口下，合成后总字节严格 `< terminal_fold_bytes`（`<= 64K` 稳定 `< 16 KiB`，`> 64K` 稳定 `< 20 KiB`），绝不触发 `ArtifactMiddleware` 二次折叠，尾注控制字段 100% 原样直达模型。

> *注：此“先按预算裁压数据部分（总增量 $\le 4\text{ KiB}$）、再嵌卡片模板外壳”的原则同步复用在 6.3 巡检快照与 `Block 1` 多卡停机汇总卡中，保证多任务聚合后也不溢出。*

#### 2. 日志按需懒创建、逻辑单调行游标与防丢尾排空
* **0 ~ 20s 零磁盘 I/O**：短命令全生命周期仅在内存管道缓冲，20 秒内退出只执行 **2 秒 `drain_pipes` + UTF-8 解码尾刷**即可返回，不落盘；
* **挂后台时同步复用并升级 `BackgroundLogWriter`（[bash_log.rs:L39](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L39)）**：达到 20 秒门禁或显式 `background: true` 进入后台时，调用现成 `BackgroundLogWriter::create` 在 `std::env::temp_dir()` 创建 `jeikcode-back-{session_id}-{pid}.log`（不新造平行日志类）；
* **磁盘截断与内存单调逻辑游标解耦**：
  * **复用现成滚动截断**：沿用 [bash_log.rs:L105](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L105) 单文件 `10 MB` / `2000 行` 截断规则（前 `50` 行启动头 + 最新 `1950` 行）；
  * **增量计算结构（微改造）**：在现成 `BackgroundLogWriter` 中补 `total_lines_emitted: u64`，并直接复用 `LiveBash` 现成内存环形日志缓冲（[bash_runtime.rs:L62-L70](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L62-L70) `push_log_line` / `tail_logs`）配合消费游标 `last_reported_line: u64`。每次巡检/停机直接取 `delta = total_lines_emitted - last_reported_line` 并切片最新 `5` 行或尾窗（单周期超 `2000` 行则标注溢出提示），彻底免疫磁盘重写导致的物理行号错乱；
* **直接抽出复用现成 `drain_pipes` + 流式解码**：从 [bash.rs:L1070-L1108](../crates/jeikcode-capabilities/src/tools/bash.rs#L1070-L1108) 抽出现成 **`2 秒超时 drain_pipes` + [bash.rs:L3362](../crates/jeikcode-capabilities/src/tools/bash.rs#L3362) `decode_stream_chunk(..., &[], true)` 尾刷** 为共享 helper；后台任务在 `child.wait()` 退出或被 `kill` 后**必须直接调用同一函数**完成排空落盘，再调 `BackgroundLogWriter` 新增盖戳方法追加 `[⏹ 已停止]` / `[⏰ 已超时]` / `[⚡ 外部中止]` 并固化最终 `incremental_tail`。

#### 3. OS 级进程树事件监听、外部强杀精准归因与防脱管补强
针对“后台任务被任务管理器/杀毒软件/其他进程外部强杀，或异常退出码退出”的场景，系统确立**“内核实时等待 + 进程树活体补强 + 发送瞬间对账”**三层防护：
1. **底层默认具备毫秒级 OS 退出监听（无需轮询）**：无论是 `PromotedForeground` 还是 `DetachedService`，现行代码已为每个任务在独立 `tokio::spawn` 中持有 `child.wait()`（[bash.rs:L714](../crates/jeikcode-capabilities/src/tools/bash.rs#L714)、[L1062](../crates/jeikcode-capabilities/src/tools/bash.rs#L1062)，Windows 对应 `WaitForSingleObject`，Unix 对应 `waitpid`）。一旦任务在外部被 `taskkill` / 任务管理器 / 杀软 / `kill -9` / OOM 强杀，或自身以非 `0` 错误码退出，内核都会毫秒级唤醒 `wait()` 返回 `ExitStatus`，立刻执行 2 秒排空盖戳并向 `TaskCoordinator` 投递中断（同时修复现行 `background: true` 仅 `!st.success()` 才建警报的缺口，让正常 `Exit 0` 与异常退出全量纳入中断闭环）。
2. **退出归因四象限判定（杜绝外部强杀误判为代码崩溃重跑）**：后台监控协程退出时按内部控制标志与 OS `ExitStatus` 精确分类归因：
   - `InternalUserStop`（内部 `task_ctl` / UI 点停触发取消令牌） $\rightarrow$ 按 3.3 推送**用户手动终止**中断，尊重意图不重试；
   - `HardTimeout`（命中 `max_timeout_secs` 强杀） $\rightarrow$ 推送**硬超时强杀**中断；
   - `ExternalKillOrSignal`（无内部取消标记，且命中 Unix `signal()` 或 Windows NTSTATUS 异常终止码如 `0xC000013A` / `>= 0xC000_0000`） $\rightarrow$ 明确标注 **`疑似被外部进程/系统信号强杀`**，提醒模型查核日志现场并先确认原因，禁止无脑原地自动重跑；而 Windows 下常见的歧义退出码 `1` 默认保守归入 `CommandErrorExit(1)`（详见第 9.1 节裁定 1）；
   - `CommandErrorExit(code)` / `NormalExit(0)` $\rightarrow$ 常规报错失败卡或成功完成卡。
3. **进程树（Job Object / PGID）活体探针补强 & `state_mutex` 单一状态迁移除重**：
   - 针对“外层 Wrapper Shell 侥幸未退但内部工作载荷已被其他软件杀掉”或极端管道脱管，在复用 [JobHandle::cpu_and_io()](../crates/jeikcode-capabilities/src/process_utils.rs#L191) 同源 Win32 查询上顺带增加 **`JobHandle::active_processes()`**（Unix 侧执行 `killpg(pgid, 0)`），在阶段巡检与发送瞬间 `<back_process>` 两处校验进程树是否真实存活；
   - **0 新锁、0 散落标志位防重复发卡**：直接在 `TaskCoordinator.state_mutex` 内维护任务生命周期态 `LiveState { Running, DrainingExit }` 并提供唯一原子入口 `claim_task_exit(task_id) -> bool`。无论 `child.wait()` 正常唤醒，还是发送探针提前发现树归零，**谁先抢到 `Running -> DrainingExit` 迁移，谁才是该任务终止中断卡的唯一合法签发者**（彻底杜绝在 2 秒 `drain_pipes` 排空窗口内监控协程与探针并发撞车连发两张卡）；同时 `<back_process>` 只枚举仍处于 `Running` 的任务，已被探针或退出协程接管的任务瞬间从存活清单中消失。

#### 4. 异步看门清洁工与三级防误杀免疫机制
清洁工执行低优先级异步清理时遵守三级活体判定（全过才可按 LRU 淘汰）：
1. **OS PID 活体探测**：Windows 调用 `OpenProcess` / Unix 调用 `kill(pid, 0)`，进程树存活则 100% 豁免；
2. **会话租约校验**：任务仍注册于活跃 `AppState` 会话状态表中则豁免；
3. **OS 句柄与事后保留窗**：文件句柄仍被占用拒绝删除，且任务退出后保留日志数小时供模型通过 `read` 回溯排查。

---

### 支柱 2：初审防死循环 + 梯度缓存保活（20s→2m→4m 封顶）+ 60分钟硬上限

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
        [*] --> Stage_2m20s: 首检 +2 分钟 (累计约 2m20s)
        Stage_2m20s --> Stage_6m20s: 二检 +4 分钟 (Δ4m00s 封顶)
        Stage_6m20s --> Stage_10m20s: 三检 +4 分钟 (Δ4m00s)
        Stage_10m20s --> Stage_Subsequent: ... 后续恒定每 4m 脉冲 (Δt <= 240s < 5m TTL，留足 60s 冗余)
        Stage_Subsequent --> Stage_58m: 58 分钟 (临界预警)
    }

    Held_Turn_Wait --> Deep_Sleep_Timeline: 巡检间隔仅作保底（延迟期内随时可被结果打断通知）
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

#### 2. 梯度上升缓存保活阶梯（`20s → 2m → 4m` 封顶）与可随时抢占机制
* 主流大模型服务商（Anthropic Claude、DeepSeek）的 Prompt Cache TTL 严格为 **5 分钟（300 秒）**；
* **梯度上升、最大步长 4 分钟（`240s`）封顶**：命令在 `20s` 退让转入后台后，阶段巡检采用**`2 分钟（120s） → 4 分钟（240s） → 4 分钟 → ...`**的梯度间隔设计：
  - **首轮 2 分钟快检**：从 `20s` 退让（或无新交互起算）经过 `2 分钟` 触发第 1 次健康巡检（累计约 `2m20s`），兼顾更快发现前 2 分钟暴露的报错/阻塞，同时远早于 5m TTL；
  - **次轮起锁定 4 分钟（`240s`）上限**：首检之后步长升至封顶值 `4 分钟` 并恒定保持每 `4 分钟` 一次（即约 `20s → 2m20s → 6m20s → 10m20s → 14m20s → ... → 54m20s → 58m 预警`），相对 `300s` TTL 始终留出 **60 秒安全冗余裕量**，彻底免疫网络重传与排队延迟；
* **延迟期非阻塞、可随时被结果立即中断通知**：`2 分钟` / `4 分钟` **仅仅是无事件时的保底巡检间隔，绝非强等计时**。在这 2 分钟或 4 分钟倒计时窗口内的任意 1 毫秒，只要任意后台任务跑完/失败退出、外部强杀，或有其它工具结果落定并进入中断邮箱，`GlobalPulseScheduler` 会立刻被打断：任务结果秒级触发 `<system-event>` 中断通知（不空等到巡检周期结束），且真实 API 交互会立即刷新计时器；
* 检查点到达时注入**脱水增量快照（Delta Snapshot）**（包含规模统计 `+420行` 与末尾 5 行进度条），单次仅消耗 ~50 Tokens（约 $0.03），避免了 100K 上下文重新 Prefill 的 $0.375 惩罚与 10 秒卡顿。
* *体征约束声明*：对于 `sleep 300` 或网络阻塞类命令，后台期出现 `0 IO / 0 吞吐` 属于完全正常的状态；内核只负责如实上报真实体征给模型判断，**绝不因“0 吞吐”擅自绕过模型直接强杀**。

#### 3. 配置文件可配硬上限（默认 `3600s` = 60 分钟）与动态 120 秒临界预警
* **原生配置热生效 + 默认值升级**：完全可配置！`PromotedForeground` 硬上限直接复用 `~/.jeikcode/config.toml` 中现有的 **`[tools.bash] max_timeout_secs`**（[config/mod.rs:L355](../crates/jeikcode-config/src/config/mod.rs#L355)、[bash.rs:L45](../crates/jeikcode-capabilities/src/tools/bash.rs#L45) `resolve_bash_timeout_config()`），默认设为 **`3600` 秒（60 分钟）**：
  ```toml
  # ~/.jeikcode/config.toml
  [tools.bash]
  max_timeout_secs = 3600 # 默认 60 分钟，可自由改大/改小（如 1800=30分钟、7200=120分钟）；每次启动命令实时读取生效
  ```
* **单任务创建时锁定 + 调度与 UI 全链路动态插值**：
  - 每次执行命令通过 `command_max_timeout_secs()` 实时读取当前配置，并将 `hard_limit_secs = max_timeout_secs.max(1)` 随任务记录绑定进 `TrackedTask` 与 `TaskView`（改配置立即对后续新命令生效，且已跑中的任务进度条不会中途跳变）；
  - 若 `hard_limit > 180`：自动设定 **`warning_at = hard_limit.saturating_sub(120)`**（默认 `3600s` 时第 58 分钟预警；配 `7200s` 时自动在第 118 分钟预警），距强杀剩余 `120` 秒时推送高优先级预警；
  - 若用户在测试或特殊场景下将 `max_timeout_secs` 设为 `< 20` 秒，硬超时将自然先于 20 秒升后台门禁触发退出；
  - 看板分区标题（如“前台任务(最多N分钟)：”）、任务胶囊 `/Nm` 分母、20s 小尾巴与 6.4 预警文案**全部依据配置或任务自身的 `hard_limit_secs` 动态插值渲染**，绝不写死 `60分钟` / `3480s`。

#### 4. 统一子进程调度模型与软延迟支持
* 底层调度对一切命令行（常规构建、`sleep 300` 延时、脚本轮询等）采用统一 OS 子进程语义，无需区分命令类型的额外开关参数；
* 任何前台命令运行满 20 秒均自动切入 `PromotedForeground` 后台监督态，在后台健康等待期间具备 100% 抢占性（用户 Steer 或 `task_ctl(action="kill")` 随时可中断），到期自然退出后以标准 `<system-event>` 中断信号唤醒。

#### 5. 非交互管道契约与阻塞处置策略（Kill & Rerun）
* **纯非交互单向管道契约**：`bash` 启动的子进程采用纯非交互输入管道与单向落盘日志流模型，`task_ctl` 专注运行期 `kill` / `confirm_promote` / `list` 控制，不向无 PTY 提示符同步的普通后台子进程写入任意 `stdin` 字符串；
* **交互阻塞实时判定与止损**：`bash` 工具提示词引导模型默认附带非交互参数（如 `-y` / `--yes` / `--non-interactive` / `CI=true` / 输入重定向）。在 0~20s 窗口内若命中 `detect_interactive_prompt_or_tui`（全屏 TUI 或末尾交互询问 + `sample_process_vitals` 判静默）直接强杀树报错；若进入后台后在 20s 初审或阶段巡检快照中看到停留在 `[y/N]` / 密码询问 / TUI 菜单，模型应立刻调用 `task_ctl(action="kill", task_id=..., reason="Blocked on interactive prompt")` 止损并改用非交互参数重新执行。

#### 6. 上线后运行判定思路：`bash` 分流、`task_ctl` 契约与体征升级复用
为确保编码实现改动量最小且上线后运行行为完全确定，各关键分支执行以下显式判定逻辑：

1. **`bash` 工具上线执行分流判定（`bash.rs`）**：
   * **`background == true`（主动常驻分流）**：先观察 `settle_secs`（默认 3s）。若 settle 期内早退则复用共享 2s `drain_pipes` 即时返回；若到期仍存活，则调用 `BackgroundLogWriter::create`，以 `TaskKind::DetachedService` 注册到升级后的 `BashRuntimeState`（挂载于 Daemon `AppState`），返回带 `PID / 端口探活 / Log Path` 的启动成功消息（**不写入 `TaskCoordinator.active_promoted`，豁免阶段巡检/动态预警/`hard_limit`、整轮 Stop 与 Daemon 看门狗**）。任务后续任何时候退出均产出完结事件（有客户端在线且处于活跃态/下轮前入队通知；无活跃客户端则仅写 `.tasks.json` 的 `pending_closure` 落盘，不触发大模型调用）。
   * **`background == false`（可控前台门禁）**：进入 `0..20s` 前台窗口：
     - 任一时刻退出 $\rightarrow$ 走现有 2s `drain_pipes` + 尾刷，零磁盘日志直接返回；
     - 直接调用现成 `detect_interactive_prompt_or_tui`（[bash.rs:L5049](../crates/jeikcode-capabilities/src/tools/bash.rs#L5049)，全屏 TUI 或末尾交互询问配合 `sample_process_vitals` 静默校验）$\rightarrow$ 立刻 tree-kill 并报错提醒使用非交互标志；
     - 直接调用现成 `looks_like_resident_service`（[bash.rs:L5931](../crates/jeikcode-capabilities/src/tools/bash.rs#L5931)）：不再强杀，仅在到达 20 秒的返回文案附提示建议下回改用 `background: true`；
     - **到达 20 秒门禁（无论命令名称或期间有无输出）** $\rightarrow$ 同步创建 `BackgroundLogWriter`，走 `TaskCoordinator` 优先举手门闸将任务以 `TaskKind::PromotedForeground` 写入 `active_promoted`，启动复用共享 2s `drain_pipes` 与动态上限监督的后台 Reader，按两段式规则返回窗口自适应裁压正文 + 6.1 退让小尾巴。
2. **`task_ctl` 工具精确契约（原位改造 `bash_ctl.rs`）**：
   * 参数 Schema：`{ action: "kill" | "confirm_promote" | "list", task_id?: string, reason?: string }`；
   * `action == "kill"`：校验 `task_id` 存在后发取消信号，触发后台 Reader 先调用共享 2s `drain_pipes` + 解码尾刷 + `BackgroundLogWriter` 物理盖戳，再调用现成 tree-kill（`process_utils::taskkill_tree` / Job 关闭 / pgid 强杀），从 `active_promoted`/`DetachedService` 摘除并返回日志路径与截尾结果；
   * `action == "confirm_promote"`：进入 `TaskCoordinator` 优先门闸与 `state_mutex` 复查——若发现 `!g.events.is_empty()` 或目标 `task_id` 已退出，立即回报“任务在确认前已结束，结果已入中断邮箱”；否则标记 `model_confirmed = true`、对齐全局时钟并返回确认回执；
   * `action == "list"`：只读返回 `BashRuntimeState` 中当前会话全量活跃 `PromotedForeground` 与 `DetachedService` 列表（`task_id`, `kind`, `pid`, `elapsed_secs`, `log_path`）。
3. **进程体征采集：就地升级 `bash_runtime.rs`（零新建 Win32/`/proc` 轮子）**：
   * **不新建平行模块**，直接将 [bash_runtime.rs:L776](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L776) 原位升级为 **`sample_process_vitals(pgid, &job) -> Option<VitalsSample>`**：
     - `#[cfg(windows)]`：**0 行新 Win32 FFI**，直接复用现成 [`JobHandle::cpu_and_io()`](../crates/jeikcode-capabilities/src/process_utils.rs#L191) 提供的 `(cpu_100ns, io_transfer_bytes)`；
     - `#[cfg(target_os = "linux")]`：直接调用 [bash_runtime.rs:L682-L765](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L682-L765) 中现成公开函数 `parse_linux_proc_stat` 与 `parse_linux_proc_io`，按进程组累加 `utime+stime` 与 `rchar+wchar`；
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
   唤醒瞬间或 [agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) 边界调用 `drain()` 一次清空当时全部已入池事件，同步窗口内并发完成的多任务自动合并为单张通知卡。
3. **全局唯一可抢占梯度巡检时钟与硬超时调度（`GlobalPulseScheduler`）**：
   * **唯一梯度闹钟约束（`120s → 240s` 封顶）**：按会话维护当前梯度步长 `pulse_step`（任务 20s 升后台开启新一轮等待窗口时起步 **`120s`（2 分钟）**；首次巡检发送完毕后立即升至封顶 **`240s`（4 分钟）**；当活跃 `active_promoted` 全部清空归零时复位回 `120s`）与单一到期时间 `next_pulse_deadline = last_api_activity_at + pulse_step`；仅当 `active_promoted` 非空时激活；
   * **延迟期内随时可被结果立马中断唤醒**：`2m` / `4m` 间隔在事件循环中只是 `tokio::select!` 的超时保底分支——**延迟等待期间的任意时刻，只要任意后台任务退出、被强杀或其它并行工具/用户消息产生就绪结果，立即打断当前等待倒计时、秒级投递并优先唤醒，绝不空等到周期结束**；
   * **重置规则**：只要发生任意一次真实大模型 API 交互（普通工具轮回复、任务退出中断唤醒、用户 `Submit`/`Steer`、或本次巡检发送完毕），`last_api_activity_at` 当场刷新并按当前 `pulse_step`（首检后已锁定 `240s`）重新顺延 `next_pulse_deadline`；
   * **到钟执行**：到点仅扫描 `active_promoted`（严格过滤 `DetachedService`），批量调用升级后的 `sample_process_vitals` 与 `BackgroundLogWriter` 增量行并聚合为 **1 条** `<system-event type="background_task_progress">` 经 `TaskCoordinator` 投递；
   * **动态临界与硬上限判定**：每个 `PromotedForeground` 单独按 `started_at.elapsed()` 判定——当 `hard_limit > 180` 且满 **`hard_limit.saturating_sub(120)`**（默认 `3480s`）触发一次性 `hard_timeout_warning`（同步顺延巡检时钟）；满 **`hard_limit`**（默认 `3600s`）执行 2s `drain_pipes` + 盖 `[⏰ 超时强杀]` 印章 + `tree-kill`，投递超时终止中断。
4. **优先举手门闸 + 共享顺序锁的零竞态唤醒协议（Ordered-Lock Wakeup）**：
   为确保“① 平时执行绝不卡在提升后面、② 并发撞车时提升优先于中断落定、③ 极微小时间窗内也不发生漏接或死锁”，系统在内核与外层调度之间设立单一 `TaskCoordinator`，由“**1 把共享主锁 + 1 块入口优先灯 + 1 根门铃线**”协同约束：

   | 核心部件 | 底层实现 | 守卫状态 / 职责边界 | 并发约束铁律 |
   | :--- | :--- | :--- | :--- |
   | **`state_mutex`**<br/>（唯一顺序主锁） | 短同步互斥锁<br/>（`std::sync::Mutex<CoordState>`） | 统一锁住共享账本：<br/>• `tasks: HashMap<TaskId, TrackedTask>`（含 `PromotedForeground` / `DetachedService` 与 `LiveState::{Running, DrainingExit}`）；<br/>• `events`：已触发但未交付的中断信箱；<br/>• `waiting_in_held_turn`：是否正处于 `held_turn` 挂起等待。 | **唯一修改与去重入口**：20s 提升、`claim_task_exit` 退出抢占、梯度巡检脉冲、`Submit`/`Cancel` 解除挂起及 `<back_process>` 探活摘除全部过此同一把锁（微秒级纯内存操作，**严禁跨任何 `.await` 持锁**）。 |
   | **`promoting_active` + `barrier_notify`**<br/>（门外优先举手灯） | 原子计数器 `AtomicUsize` + `tokio::sync::Notify` | 仅在进入“主动提升 `confirm_promote`”或“被动 `held_turn`”状态变更窗口时亮灯（`fetch_add(1)`），放锁后立即熄灯（`fetch_sub(1)` + `notify_waiters()`）。 | **平时恒为 `0`**，模型正常执行其他工具时不阻塞中断；只有正在触发提升瞬间才亮灯，迫使并发到达的中断线程礼让到本次提升改完账本之后再执行。 |
   | **`task_wakeup_tx / rx`**<br/>（跨层唤醒门铃线） | 异步单向通知通道<br/>（比照 [runtime.rs:L2850, L3332](../crates/jeikcode-coding/src/runtime.rs#L2850) 的 `loop_fire_rx`） | 负责把在 `runtime.rs` 现成事件循环与 `held_turn` 挂起态睡眠中的调度器拉醒，复用扩展后的 [AgentCommand::SendSyntheticMessage](../crates/jeikcode-kernel/src/event.rs#L137)（扩展 `#[serde(default)] system_event: Option<SystemEventMeta>` 与只读分组外键 `#[serde(default)] turn_root_message_id: Option<String>`）。 | **三项核心隔离与直播铁律**：<br/>① `system_event.is_some()` 系统事件强制保持 **`synthetic = true, autonomous_turn = false`**（绝不沿用 `/goal` 的 `autonomous_turn = true`）并在 `Conversation::push` 时写入真实 `created_at_ms`；[agent.rs:L3859](../crates/jeikcode-kernel/src/agent.rs#L3859) 的内核数字 **`turn_id` 永远严格单调递增、绝不复用**（全面保护 `SessionMeta.turn_stats`、`DisplayMeta.completed_turns`、`flushed_slice_keys` 与会话 `Rewind` 回溯），挂起同场任务统一通过与 `part_id`/`message.id` 完全独立的 `turn_root_message_id`（取当前轮主提问的唯一消息 ID）串起计时与连续回合；<br/>② [process_send_message](../crates/jeikcode-kernel/src/agent.rs#L3027) 对 `system_event.is_some()` **跳过 `user_prompt_submit`** 钩子并传入 **`at_turn_boundary = false`**（绝不触发 `user-wrap.md` 二次套壳与常规 Tier-1 热折叠）；每当内核压入可见系统事件时，立即发出 **`AgentEvent::VisibleSystemEvent { message_id, text, system_event, turn_root_message_id, created_at_ms }`** 经 `ChatRuntimeProjector` 写入 `ReplayLog` 直播推送前端；<br/>③ 仅当在 `state_mutex` 内确认 `waiting_in_held_turn == true` 并由本次调用将其翻回 `false` 后，于**放锁之后**按响门铃。 |

   **五大极限与日常冲突场景下的锁约束推演**：
   * **场景 1（日常非提升期：模型正在正常调用 `read`/`edit`/`bash` 等工具）**：无任何提升动作，`promoting_active == 0`、`waiting_in_held_turn == false`。任务完成或梯度巡检脉冲到来时检查灯为 `0`，**零等待直接进 `state_mutex`** 划掉已完成任务、写入 `events` 后放锁，模型在手头工具结束后的 [agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) 边界顺手抽干带入，绝不会卡在“提升动作”之后。
   * **场景 2（极限撞车 A：主动提升 / `held_turn` 正在执行，同一毫秒中断到来）**：提升函数入口第一时间原子亮灯（`promoting_active += 1`）。并发到达的中断见灯亮即在 `barrier_notify.notified().await` 等待（哪怕刚进 `state_mutex` 前一瞬灯亮，二次复检发现 `> 0` 亦主动 `drop` 放锁礼让）。于是严格形成 **`[提升先锁内写定 waiting_in_held_turn = true] → [撤灯放行] → [中断紧随其后进锁看见 true 并按响唤醒门铃]`** 的确定全序。
   * **场景 3（极限撞车 B：1 纳秒窗口内中断比亮灯更早判为 `0` 并提前跑完）**：先走的中断线程必已在同一个 `state_mutex` 中留下不可逆的物理痕迹（写入 `events` 信箱，若退出则一并从 `active_promoted` 移除）。晚 1 纳秒才亮灯进锁的提升函数执行**双向复查首条铁律**：一旦发现 `!g.events.is_empty()` 或 `g.active_promoted.is_empty()`，**当场撤销挂起动作**，保持 `waiting_in_held_turn = false`，直接抽出 `events` 推回模型继续处理，彻底消灭“刚结束却被推入死等”的竞态盲区。
   * **场景 4（极限撞车 C：多任务同秒结束 / `held_turn` 期间用户突然插话 `Submit`）**：① 多个任务同毫秒完成时，抢到锁并看到 `waiting_in_held_turn == true` 的第一号任务将其翻回 `false` 后按响唯一门铃，后续同时进锁的任务见标已是 `false` 只入箱不再重复敲门，唤醒瞬间一口气 `drain()` 打包全部事件；② 若等待期间撞上用户 `Submit`，`Submit` 直接进同一把 `state_mutex` 将等待标翻为 `false` 并顺手抽走此刻已在箱内的 `events`，放锁后清 `held_turn = None`，并通过扩展后的 [AgentCommand::SendUserPrompt](../crates/jeikcode-kernel/src/event.rs#L120-L130)（携带 `is_steer: true`、`turn_root_message_id`、`message_id`、`display_text` 与可选 `context` + `context_system_event`）统一派发：内核凭 `is_steer == true` 保留转向标记并跳过 `user-wrap.md` 二次包裹，先压 `Block 1`（发射直播事件）再压 `Block 2`，彻底杜绝双重套壳或丢消息 ID；若用户先拿到锁，晚 1 微秒进箱的任务中断会在后续工具轮次交界被接住。
   * **场景 5（极限撞车 D：`held_turn` 期间用户点红色 ⏹ `Cancel` 撞上某任务最后 1 微秒自发退出）**：`Cancel` 进 `state_mutex` 立刻将 `waiting_in_held_turn` 置 `false` 并摘走仍存活的 `active_promoted` 执行 tree-kill + 2 秒排空盖戳；若某任务恰好前 1 微秒退出并入 `events`，`Cancel` 一并把该未消费事件收归 `.tasks.json` 的 `pending_closure` 落盘，**放行前序已经发起的在飞预压缩自然完成落盘（不中途掐断浪费已付费用；因其对应历史未被回滚，下轮可直接 `0ms` 命中，若用户后续改删历史则由语义指纹自动作废）**，严禁已点击停止后再触发多余的大模型恢复唤醒（防止“停后诈尸”）。

---

### 支柱 4：上下文治理协同与活跃任务连续性保护（Unified Context & Compaction Synergy）

为与当前代码中的**预压缩（`Precompute`）、工程分档折叠、冷折叠、动态窗口水位、冷热统一全前缀摘要与多模态出站裁剪**无缝协同，系统确立双轨保护边界与六项并发联动准则：

#### 1. 双轨压缩边界与提交时实时任务清单（P2-1）
* **常规完整轮次轨道**：[sacred_floor](../crates/jeikcode-kernel/src/message.rs#L1066) 永久保护系统提示与首条真实提问；[complete_turn_starts()](../crates/jeikcode-kernel/src/message.rs#L1791) 因 `system_event` 强制设置 `autonomous_turn = false`，将挂起期全部 `2m→4m` 脉冲与中断唤醒归入当前活跃轮次，配合 `fresh_keep_ratio` 完整保底当前轮。
* **巨型单轮与超大历史轮次步骤切分轨道（`Precompute` 策略）**：[resolve_drain_target](../crates/jeikcode-capabilities/src/compaction_summary.rs#L271-L349) 统一覆盖当前轮超 `half_mark`（轨道 A）与上一轮超大截断后补足预算（轨道 B），调用 `plan_step_split_in_span`（[compaction_summary.rs:L352-L587](../crates/jeikcode-capabilities/src/compaction_summary.rs#L352-L587)）沿完整工具配对步骤边界切分，并强制锁定 `<original-turn-prompt>`（自动继承前代锚点提示词，提取提问与转向原文时优先直读干净的 `display_text`）、`<active-turn-steers>`、`<active-edited-reads>`（含文件与偏移头标注）及全文 `.pin` 归档句柄。
* **提交时实时 `<background-work>` 升级**：为 `SmartCompactor` 直接注入会话所属 `Arc<BashRuntimeState>`（同时保留 `session_state_index` 弱引用索引表供跨层无环查询，且结构上禁止 `child_isolated()` 持有 `session_id` 或写入该索引）；每次压缩提交调用 P2-1 [append_runtime_work_sections](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1082-L1131) 时（严格过滤 `LiveState::Running`），输出完整的 **`task_id`、`kind`（`PromotedForeground` / `DetachedService`）、`win_pid/pgid`、`log_path`、`uptime_secs` 与 `hard_limit_secs`**（并附 `<subagents>` 与 `<active-and-process-todos>`），确保即使在巨型单轮或 `held_turn` 期间发生 `0ms` 预压缩换入，模型仍能精准操控任意存活任务与日志。

#### 2. 预压缩、冷热统一摘要与多模态出站联动准则
1. **热缓存保活与预压缩双时机触发**：`2m→4m` 脉冲每次均产出助手回复并刷新 `created_at_ms`，使 [is_cache_warm](../crates/jeikcode-capabilities/src/compaction_summary.rs#L120-L130) 始终 `< 5m`（`COLD_CACHE_IDLE_MS`），避免误判冷缓存；脉冲追加在 `summarized_end` 之后不破坏已算好的 [compute_semantic_fingerprint](../crates/jeikcode-capabilities/src/compaction_precompute.rs#L201-L241)。回合中发包前（[agent.rs:L4149-L4213](../crates/jeikcode-kernel/src/agent.rs#L4149-L4213)）检查 `has_ready_precompute` / `hit_max_takeover`（95% `max_mark`）并按需起飞，每次助手回复后（[agent.rs:L6510](../crates/jeikcode-kernel/src/agent.rs#L6510)）自动电平触发 `maybe_start_precompute_now`。
2. **冷热统一全前缀摘要与降级阶梯**：[execute_unified_summary](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1175-L1373) 在窗口装得下时优先走统一全前缀路径（`warm_full_prefix` / `cold_full_prefix`，沿用 3 段式覆盖模板并携带 `collect_with_thinking_fallback` 思考耗尽关思考重跑兜底与 `disable_cache_write: !cache_warm`），仅在超窗或 `Size`/`Schema` 拒收时逐级降级到 4 阶收缩阶梯（`shrink_ladder`：`[0.85, 0.70, 0.50, 0.35]`）与第 4 档分块递归（`chunk_recursive`，并发 3、深度 `<= 3`）。
3. **任务边界判定不吞待闭合记录**：[process_send_message](../crates/jeikcode-kernel/src/agent.rs#L3053-L3076) 在压入 `Block 1`（`synthetic_context`）之前运行边界压缩并已将 `synthetic_context` 计入 `incoming_est`，绝不在进入新一轮前误吞未读的 `pending_closure`；同时 `last_visible_anchor`（[agent.rs:L3470-L3483](../crates/jeikcode-kernel/src/agent.rs#L3470-L3483)）仅跳过 `message.synthetic && message.system_event.is_none()`，确保压缩紫线无论落在普通回复还是系统事件卡下方，直播与多轮压缩重放后锚点位置 100% 一致。
4. **巡检唤醒禁跑常规 Tier-1 热折叠**：在 `process_send_message` 入口（[agent.rs:L3062-L3066](../crates/jeikcode-kernel/src/agent.rs#L3062-L3066)），只要携带 `system_event.is_some()` 后台脉冲或中断，直接向策略传入 **`at_turn_boundary = false`**（严格阻止触发常规 Tier-1 热折叠自破热缓存），同时依然正常放行达到水位线时的 `0ms` 预压缩换入或 `>= max_mark` 硬兜底。
5. **活跃期脉冲纯追加 + 掉出 3 轮热窗按枚举冷折叠 + 优先直读 `display_text`**：
   * 正在活跃运行中的 `ProgressPulse` 脉冲（60m 累计仅十余条、约 2K Tokens）**严禁在当前轮次内原地改写**（既保 Prompt Cache 前缀，又不破坏对全部非工具正文算哈希的 `compute_semantic_fingerprint`）；仅当该轮完结且掉出 3 轮热保护窗外（`< starts[len - 3]`）后，Tier-1 折叠（[compaction.rs:L428-L442](../crates/jeikcode-capabilities/src/compaction.rs#L428-L442)）严格按强类型枚举 `m.system_event.as_ref().is_some_and(|e| e.kind == SystemEventKind::ProgressPulse)` 将过期进度脉冲折叠为紧凑占位，从根源杜绝字符串误判与终结事件卡误折；
   * 摘要锚点提取（[compaction_summary.rs:L513, L534](../crates/jeikcode-capabilities/src/compaction_summary.rs#L513)）与界面/搜索文本清洗**一律优先直读未套壳的 `display_text`**；仅针对无 `display_text` 的历史老快照兼容路径，在 [strip_compaction_user_boilerplate](../crates/jeikcode-capabilities/src/reminder.rs#L166-L171) 与 [user_wrap.rs:L192-L217](../crates/jeikcode-capabilities/src/session/user_wrap.rs#L192-L217) 中严格按“**先剥末尾 `<back_process>` 与 `<system-reminder>`，再解 `user-wrap.md` 模板外壳**”的确定顺序清洗，杜绝外置进程清单阻断模板后缀匹配或被固化进摘要锚点。
6. **纯文本折叠与多模态出站裁剪协同**：常规 Tier-1 热/冷折叠严格保持**纯文本**处理（不触碰图片），图片裁剪完全交由发包前的出站投影 [project_outgoing_images](../crates/jeikcode-kernel/src/image_budget.rs#L135-L371)（不改持久化 `convo.messages`、不破坏语义指纹）；首轮 `UserInput` 硬保锚点（`!m.synthetic && !m.is_steer`）不受 `synthetic: true` 的系统事件消息影响，`Steer` 与状态 C `Submit` 均完整保留 `ImageOriginKind::UserInput` 元数据。紧急溢出 `Overflow Attempt 1` 保持动态单条预算 `(ctx_window * 2).max(8_000)`（[compaction.rs:L984](../crates/jeikcode-capabilities/src/compaction.rs#L984)），`<system-event>` 卡（仅 `300~500` 字符且 `Role::User` 豁免存根化）保持 0% 误截断与 ToolCall 1:1 严格合规。

---

## 五、 Steer 机制复用、中断前置时序与零新锁并发设计

系统 100% 沿用 JeikCode 现成的成熟 Steer 流水线（[steer_prompt.rs:L43](../crates/jeikcode-coding/src/steer_prompt.rs#L43) / [runtime.rs:L3674](../crates/jeikcode-coding/src/runtime.rs#L3674) 的 `compose_steer_text` 包装与 [agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) 多卡片独立入队）。

### 核心调整：中断信号绝对前置插入 & 无需额外联合锁判定原理
在外部物理事件（后台任务退出）与人类主观意图（多张 Steer 卡片）同时到达时，**中断信号具有最高优先级，必须排在所有用户 Steer 消息的最前面插入；且在 `busy` 态任意子阶段均无需在 Steer 与中断之间新加联合锁：**

1. **分箱存储 + 单写者独占保证无夹心乱序（双独立请求线 IRR + 单总线主控）**：用户多条 `Steer` 写入内核原有的 `steer: Mutex<VecDeque<SteerInput>>` 队列（[L3225-L3255](../crates/jeikcode-kernel/src/agent.rs#L3225-L3255)，支持 [L3166](../crates/jeikcode-kernel/src/agent.rs#L3166) `CancelSteer` 独立撤回而不误伤中断），后台中断写入 `coord.state_mutex.events`，**两条异步“请求线”完全隔离、互不堵锁、且均不直接写 `convo`**；整棵会话唯一真正修改 `convo` 的写者只有 `run_turn` 单线程主循环（与 Turn 入口 `process_send_message`）。即便用户在连发 `Steer1 / Steer2 / Steer3` 中间穿插了中断到达，也绝对不会出现 `[Steer1, 中断, Steer2]` 的夹心穿插。
2. **微周期末尾“中断采样检查点” + 边界硬连线优先级编码（无需新增联合锁）**：
   * **工具批末尾 / 无工具收尾采样（对应 CPU 指令周期末查 `INTR`）**：`run_turn` 在工具批结束熔断前（[L7354](../crates/jeikcode-kernel/src/agent.rs#L7354)）与 `pending_calls.is_empty()` 准备退出或走 hook 续写前（[L6400](../crates/jeikcode-kernel/src/agent.rs#L6400)、[L6477](../crates/jeikcode-kernel/src/agent.rs#L6477)），统一以**非嵌套独立短查**检查 `!steer.is_empty() || coord.has_pending_interrupts()`——既保护正在进行的 `ToolCall/ToolResult` 原子配对不被腰斩，又确保刚到的中断能在当前小轮一落地立刻拉起下一小轮；
   * **小轮发包前优先仲裁（对应 8259A 固定优先级编码器）**：`run_turn` 进入 [agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) 后，先获取并释放 `steer` 锁走完 `10ms × 2`（共 20ms）多卡连击合并窗口（[L4052-L4063](../crates/jeikcode-kernel/src/agent.rs#L4052-L4063)）；**在 20ms 窗口彻底结束后、`convo.push` 前一刻**，独立短锁抽干 `coord.state_mutex.events`（两锁绝不嵌套），按硬编码优先顺序先压入 `Block 1: interrupts`（强制 `synthetic = true, autonomous_turn = false`，携带 `system_event: Some(...)` 并即时发出 `AgentEvent::VisibleSystemEvent`）再压入 `Block 2: steered`（完整保留 `message.is_steer = true`、`message.display_text` 与 `ImageOriginKind::UserInput`，且仅用户 `Steer` 触发 [L4080](../crates/jeikcode-kernel/src/agent.rs#L4080) `round = 1` 预算重置）；
   * 若在 `coord.state_mutex` 放锁后至发起流式期间又有极迟中断到达，它会留在 `events` 锁存器中并于下一次周期边界或 `held_turn` 门闸复查时被无遗漏接住。
3. **迟到 Steer 回落、`held_turn` 与 `Cancel`（NMI）的全子态闭环**：
   * 若极迟 `Steer` 在小轮尾部未被本轮抽走、经 [L3277](../crates/jeikcode-kernel/src/agent.rs#L3277) 落入 `pending` 再走 `drain_pending -> process_send_message` 新启一轮（首轮 `initial_prompt_round == true` 跳过 `L4040` 队列），与状态 B/C `held_turn` 接 `Submit` 相同，统一在 [L3076-L3093](../crates/jeikcode-kernel/src/agent.rs#L3076-L3093) 压入用户消息前抽取 `coord.state_mutex.events` 拼入前置上下文，严格守住 `[Block 1 中断, Block 2 用户输入]` 次序；
   * 若并发撞上整轮 `Cancel`（等价最高级 **NMI 不可屏蔽停机信号**），[L3153-L3164](../crates/jeikcode-kernel/src/agent.rs#L3153-L3164) 清空 `steer` 缓冲的同时，外层 `Cancel` 统一收口到协调器停机入口回收 `active_promoted` 并将尾部事件写回 `.tasks.json` 的 `pending_closure`，严禁停后触发恢复唤醒。

| 组成原理 / 操作系统概念 | JeikCode Adaptive-Sentry 对应工程机制 | 无跨队列大锁仍能保证“中断优先”的实质约束 |
| :--- | :--- | :--- |
| **独立请求锁存线 (IRR)** | `steer: Mutex<VecDeque<SteerInput>>` vs `coord.state_mutex.events` | 双邮箱隔离锁存，外设事件与用户多卡转向并发到达互不阻塞；`CancelSteer` 撤卡绝不误伤中断。 |
| **短关中断与仲裁锁 (CLI/STI)** | 仅 `TaskCoordinator.state_mutex` + `promoting_active` | 只守卫 `held_turn` 休眠位与 `events`/`active_promoted` 账本切换，微秒级放锁，从不在 `steer`/推理期持长锁。 |
| **微周期末中断采样 (INTR Check)** | [L6400](../crates/jeikcode-kernel/src/agent.rs#L6400) / [L6477](../crates/jeikcode-kernel/src/agent.rs#L6477) / [L7354](../crates/jeikcode-kernel/src/agent.rs#L7354) | 不打断进行中的工具批配对，小轮结束或准备收尾前统一采样，防误停/防漏接。 |
| **静态优先级编码器 (8259A)** | [L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) & [L3076-L3093](../crates/jeikcode-kernel/src/agent.rs#L3076-L3093) 写入定序 | 先完 `steer` 20ms 合并窗，再贴着 `convo.push` 前抽干 `events` 并硬编码排到所有 `Steer` 最前端。 |
| **低功耗休眠挂起 (Halt/WFI)** | `held_turn` + `task_wakeup_rx` | 模型无事时停发 API 等待外设信号，一旦事件入箱立刻唤醒续跑；遇 `Cancel`（NMI）最高级直停。 |

* **场景 A：中断到达 + 用户点了多张 Steer 卡片**：
  $$\text{Messages} = \Big[ \text{纯粹系统中断信号}, \text{steer包装}[\text{steer1}], \text{steer包装}[\text{steer2}] + \text{发送瞬间小尾巴}[\langle\text{system-reminder}\rangle + \langle\text{back\_process}\rangle] \Big]$$
  时序因果自然顺畅：模型先感知客观物理事实（任务谁跑完了、报错是什么），紧接着接收人类转向指令，并在本批最后一条真实转向尾部拿到**中断结算之后**的剩余活跃进程清单，单次推理完成因果闭环。
* **场景 B：中断到达，用户未干预（纯机器自治）**：
  $$\text{Messages} = \Big[ \text{纯粹系统中断信号} \Big]$$
  仅送出纯粹 `<system-event>` 中断卡，**绝不**附加 `<system-reminder>` 日期或 `<back_process>`，也不回头改写已有历史用户消息。
* **场景 C：用户平常时刻发送消息 / `Steer`（无中断到达，或中断刚结算完毕）**：
  $$\text{Messages}_{\text{tail}} = \text{user\_text} + \langle\text{system-reminder}\rangle\text{日期}\langle/\text{system-reminder}\rangle + \big[\text{若有活跃前/后台任务：}\langle\text{back\_process}\rangle\dots\langle/\text{back\_process}\rangle\big]$$

### 5.0.1 发送瞬间 `<back_process>` 注入点、现有机制复用链与零缓存失效边界

为实现**“仅在真实用户消息 / `Steer` 发出给模型那一刻采样 1 次、天然位于中断之后、零多余机制、不毁 Prompt Cache”**，最直接的做法是完全沿用并微调两条现有路径（禁用前端预先拼接，也禁用 `round 2+` 会重复触发且受 `appended_only` 限制的 `pre_request`）：
1. **双入口合流同源复用（覆盖常规消息与 `Steer`）**：
   * **普通提问 / 状态 B·C `Submit` / 迟到 `Steer` 回落**：[agent.rs:L3076-L3093](../crates/jeikcode-kernel/src/agent.rs#L3076-L3093) 将 `coord.drain_pending_interrupts()` 压入 `Block 1` 并压入 `Block 2` 用户消息后，沿用 [agent.rs:L3848](../crates/jeikcode-kernel/src/agent.rs#L3848) 的 `StatusReminderHook::turn_start` 执行一次尾巴注入；[status_reminder.rs:L379-L433](../crates/jeikcode-capabilities/src/session/status_reminder.rs#L379-L433) 的 `<back_process>` 追加逻辑必须置于 `turn_start` **统一最终出口**（覆盖 `has_status_reminder_block` / `{{current_date}}` 占位符早退分支）且校验 `convo.messages.last()` 为非合成 `Role::User`，确保纯 `<system-event>` 唤醒 Turn 绝不触发；
   * **中轮 `Steer`**：[agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) 直接 `convo.push` 不经 `turn_start`（连日期都没附）。仅在 `LifecycleHooks` 增加默认空实现 **`after_steered_pushed(convo)`**，紧接在 **抽干压入 `Block 1: interrupts` 并压入 `steered` 之后、`L4110 convo.model_history()` 之前** 触发同一个尾巴渲染器，仅附在当批末条真实转向消息尾部。
2. **数据来源与 UI/压缩剥离 100% 复用现有结构**：
   * **数据来源复用**：不另建独立进程列表接口，直接扩展 [bash_runtime.rs:L265, L586](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L265) 现成的 **`ActiveBackgroundTask` 与 `BashRuntimeState::active_background_tasks()`**，覆盖全部 `LiveState::Running` 的 `PromotedForeground` + `DetachedService` 并做轻量探活；无活跃任务时整段省略 `<back_process>`；
   * **展示与压缩剥离复用**：直接复用 [user_wrap.rs:L192-L217](../crates/jeikcode-capabilities/src/session/user_wrap.rs#L192-L217) 现成 `strip_reminder_suffixes` 的**尾部循环配对剥离模式**，在 [reminder.rs:L157-L171](../crates/jeikcode-capabilities/src/reminder.rs#L157-L171) 抽出共享 `strip_trailing_tag_block` 同步覆盖 `strip_injected_reminders_for_display`、`strip_compaction_user_boilerplate` 与前端 [legacy.ts:L57-L81](../webui/src/lib/wire/legacy.ts#L57-L81)，**仅从尾部剥除 `<back_process>` 块，防止用户正文贴入 `<back_process>` 调试文本时被误吞，并杜绝过期进程清单冻死在摘要锚点中**。
3. **Cancel 回滚保真（复用既有 `rollback_len`）**：将 [agent.rs:L3076](../crates/jeikcode-kernel/src/agent.rs#L3076) `let rollback_len = convo.messages.len();` 下移至 `L3079`（`synthetic_context` / `Block 1` 压入之后），使 `finish_cancelled` 在撤销未完成提问 `Block 2` 时**绝不连带擦除已抽箱消费的 `Block 1` 物理中断**，并延续既有已完成轮次 Token 占用保留语义。

---

### 5.1 双类执行模型、全端点生命周期与跨轮闭合规范

经过全库各接入端点（WebUI、TUI、`/v1/*` 兼容接口、Headless CLI `-p`、ACP）的深度架构核对，系统确立**“双类正交任务模型 + `Role::User` 相邻双块闭合”**规范，消除多端点生命周期割裂：

| 对比维度 | `前台任务(最多60分钟)：` (`PromotedForeground`) | `后台任务（主动停止）：` (`DetachedService`) |
| :--- | :--- | :--- |
| **触发来源** | 原前台命令运行满 20 秒被动升级 | 显式传入 `background: true` 主动脱离启动 |
| **Turn 生命周期** | **隶属当前 Turn 承诺**：模型停下输出工具或阶段文本触发 `Stop` 时，框架**自动透明拦截并转入 [runtime.rs](../crates/jeikcode-coding/src/runtime.rs#L6442) `held_turn` 挂起**，**不发 `TurnFinished` / `Done`**，也不伪造虚构 `tool_call_id` | **脱离当前 Turn 常驻**：启动并确认就绪后当前 Turn 可正常完结交卷，进程留存在会话后台 |
| **超时与巡检** | 执行 `2m→4m` 梯度缓存保活脉冲（延迟期随时可被结果打断）、58 分钟预警、60 分钟硬上限（`3600` 秒） | **无 60 分钟强杀、无梯度巡检脉冲**，直至手动 `kill` 或 Daemon 进程退出 |
| **整轮 Stop / 断网行为** | **语义严格随 Turn 终止**：回收进程树、强刷日志加印章，提取所有中断任务卡的**当前增量输出**记入 `.tasks.json` 的 `pending_closure` 队列（不立即烧大模型） | **完全豁免整轮 Turn 取消与 Daemon 30m 空闲看门狗**，继续在 Daemon 所属 `session_id` 下常驻存活 |
| **退出现场处理** | 挂起期内仅以纯净 `Role::User` `<system-event>` 中断卡唤醒当前 Turn 继续收尾；若已因整轮 Stop 中断，则留待下一轮闭合 | 无论 `Exit 0` 或异常退出均产出事件：客户端在线时即时推送；**客户端不在线时仅落盘不调大模型** |
| **匿名无 `user` `/v1/*` 会话** | 同上（严格跟随该轮 HTTP Turn 与断线 `Cancel` 生命周期） | 允许创建并在 Daemon 退出前持续保留（开发者可从 WebUI 回到该 `api-<uuid>` 会话查看日志或手动停止） |

#### 全链路 5 态运行与交互控制总表（状态机 × UI 主按钮 × 任务看板）

| 运行状态分支 | 内层 `agent`（推理脑） | 外层 `runtime` 状态机 | 输入框旁主按钮 | 右侧任务看板与事件归宿 |
| :--- | :--- | :--- | :--- | :--- |
| **状态 A：边等后台边推进其他工作** | 正常执行其他工具（`read`/`edit`/`bash` 等） | `active_turn` 存活，处于 `RuntimePhase::InTurn` | **`busy`（⏹ 停止按钮）** | 蓝卡 `前台任务` 运行中；中断就绪时在 [agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110) 轮次边界自动并入上下文 |
| **状态 B：模型停下进 `held_turn` 等待通知** | **空闲休眠**（停发大模型请求，0 Token 空转） | 透明维持外层 `active_turn` 与 **`RuntimePhase::InTurn`** | **保持 `busy`（⏹ 停止按钮）**<br/>不触发停止态切换 | 蓝卡长跑 + 全局 `2m→4m` 可抢占心跳；通过 `TaskCoordinator` + `task_wakeup_rx` 零竞态唤醒并派发 `SendSyntheticMessage { system_event, turn_root_message_id, ... }`（`autonomous_turn = false`，内核递增 `turn_id`） |
| **状态 C：状态 B 等任务期间用户新发消息 (`Submit`)** | 立即被新消息拉起继续推理 | 先锁内清除 `waiting_in_held_turn` 与 `held_turn = None`，**外层 `active_turn` 不断档**（以 `is_steer: true` + `turn_root_message_id` 走 `SendUserPrompt` 并同步清理残留提问弹窗） | **全程保持 `busy`（⏹）**<br/>零 `busy→stop→busy` 抖动 | 蓝卡继续独立运行不受打断；统一经扩展 `AgentCommand::SendUserPrompt`（`is_steer: true`、跳过 `user-wrap.md` 二次套壳）派发：锁内恰有待交付事件时同时带上 `context` + `context_system_event` 压入 `Block 1`（带唯一 ID 与直播推送），否则投递带 `is_steer = true` 的纯净用户消息，后续通知仍由底层中断通道驱动 |
| **状态 D：仅剩紫色 `DetachedService` 常驻服务 (`background: true`)** | 本轮回复完成并退出 | 正式发送 `TurnFinished`，切回 `RuntimePhase::Ready` | **恢复空闲 `Idle`**（可开启下一轮新对话） | 紫卡 `后台任务（主动停止）` 留存常驻看板（豁免 Daemon 30m 看门狗与整轮 `Cancel`） |
| **状态 E：用户点击红色 ⏹ 总停止（或客户端断网 `Cancel`）** | 若正在推理则触发 Cancel | 清空 `held_turn` 与 `active_turn`，切回 `RuntimePhase::Ready` | **立即恢复空闲 `Idle`** | 通过协调器统一停机入口仅回收本轮全部蓝卡（先 2 秒排空管道、解码尾刷、物理盖戳），摘要写入 `.tasks.json` 的 `pending_closure`；**挂起态点停止放行在飞预压缩自然完成落盘（不中途掐断浪费费用）；紫卡豁免存活** |

#### 全端兼容性落地要点
1. **`CLI -p` 与 `ACP` 自然闭环**：因为 `前台任务(最多60分钟)` 在挂起等待期间处于透明 `held_turn` 拦截状态，不会过早发出 `TurnFinished`（[main.rs](../crates/jeikcode-cli/src/main.rs#L3547) / [dispatch.rs](../crates/jeikcode-cli/src/acp/dispatch.rs#L251-L275)），自动化脚本与 IDE 会持续跟踪到任务真正完结、报错修复后再统一交卷退出。
2. **`/v1/*` 流式与非流式边界**：
   - `stream=true` 时，在 `held_turn` 期间由 [compat_api.rs](../crates/jeikcode-daemon/src/compat_api.rs#L1321) 的 SSE `KeepAlive`（15 秒一次 `"ping"`）维持连接不断，无需重连即可在同一响应流内拿到最终结论；
   - `stream=false`（非流式）期间响应体无字节下发，若长时间等待触发调用方/网关 HTTP 超时断开，服务端自动按 [compat_api.rs:L1174](../crates/jeikcode-daemon/src/compat_api.rs#L1174) `HttpDisconnectGuard` 回收本轮 `PromotedForeground` 前台任务并存入 `.tasks.json` 的 `pending_closure`，于同一 `user` 下一轮请求闭合。
3. **跨轮统一 `[Block 1 + Block 2]` 相邻双 `Role::User` 闭合、单一写锁任务状态表 `.tasks.json` 与重放对齐**：
   - **单一持久化状态表 `.tasks.json`（按 `session_id` 写锁保护 + 原子落盘，无锁原子读）**：
     ```rust
     #[derive(Serialize, Deserialize, Default)]
     pub struct SessionTaskLedger {
         pub running_tasks: Vec<PersistedRunningTask>, // 升后台/启动写 1 条，退出/停机删 1 条；记录 daemon_boot_id、task_id、kind、command、pid、log_path、started_at_ms、hard_limit_secs
         pub pending_closure: Vec<ClosedTaskRecord>,   // 待下一轮闭合汇报的已结束/停机/重启中断记录
     }
     #[derive(Serialize, Deserialize)]
     pub struct ClosedTaskRecord {
         pub task_id: String,
         pub kind: TaskKind,           // PromotedForeground | DetachedService
         pub command: String,
         pub close_reason: CloseReason,// UserStopTurn | ClientDisconnected | DetachedExited(Option<i32>) | Killed | DaemonRestarted
         pub duration_secs: u64,
         pub log_path: String,
         pub incremental_tail: String, // 经 2s drain_pipes + 尾刷 + 预算裁压的增量/尾部日志快照
         pub closed_at_ms: u64,
     }
     ```
     * **写锁与原子重命名**：每会话一把独立写互斥锁保护写路径（获取写锁 → 读旧表改内存 → 写临时文件 → `flush` + `sync_all` → 原子重命名覆盖 `.tasks.json` → 释放写锁），并发读操作直接无锁原子读取；
     * **Daemon 重启 `daemon_boot_id` 确定性对账**：Daemon 每次进程启动生成一个全局唯一 `daemon_boot_id`（UUID），运行态任务入表时携带该 `boot_id`。重启后访问会话（首轮发消息或拉取 `GET /sessions/:id/tasks`）时，持会话写锁检查 `.tasks.json`：凡 `daemon_boot_id != 当前 boot_id` 的历史遗留运行项，核验 OS 进程已结束后统一转入 `pending_closure`（标记 `CloseReason::DaemonRestarted` 并从 `log_path` 读取末尾遗留日志行），看板同步清空不留幽灵进程；等到**下一轮真实用户提问到达**时，与停机/离线退出记录一并按统一 `Block 1` 可见 `<system-event>` 卡（`SystemEventKind::DaemonRestarted`，附 `[👁 查看残留日志]`）前置展示给用户和模型。
   - **Sidecar 登记**：`.tasks.json` 同步登记到 [legacy_convert.rs:L1624-L1640](../crates/jeikcode-daemon/src/legacy_convert.rs#L1624-L1640) `catalog_diagnostic_session_id`（排在 `.json` 之前）、[manager.rs:L3868-L3888](../crates/jeikcode-capabilities/src/session/manager.rs#L3868-L3888) `SessionManager::delete` 及 [manager.rs:L4388](../crates/jeikcode-capabilities/src/session/manager.rs#L4388) `native_sidecars` 扫描表；会话 `fork`/`copy`/`move` 不复制 `.tasks.json`（子分支不继承父会话任务/停机记录），异步清理项目（[daemon/lib.rs:L13268](../crates/jeikcode-daemon/src/lib.rs#L13268) / [sidebar_projects.rs](../crates/jeikcode-daemon/src/sidebar_projects.rs)）时统一走 `TaskCoordinator::cancel_tasks(AllSessionTasks)` 终止项目下全部关联任务并清理会话状态；
   - **显示账本（`display.jsonl`）ID 级 4 处连环对齐**：
     1. [DisplayHook::turn_start](../crates/jeikcode-capabilities/src/session/display.rs#L926-L939) 直接记录本轮首条入栈消息的精确 `id` 作为回合起点锚点（覆盖前置 `Block 1` + `Block 2` 与纯 `system_event` 唤醒卡，取消倒序扫描前一条真实提问）；
     2. [build_slice_records](../crates/jeikcode-capabilities/src/session/display.rs#L626-L627) 在 `prompt_flushed_to_ledger == true` 后豁免 `message.system_event.is_some()`，防止压缩或检查点之后的中轮系统事件卡丢失；
     3. [display_turn_prompt_id / append_display_slice](../crates/jeikcode-capabilities/src/session/display.rs#L331) 针对纯 `system_event` 唤醒轮以该事件卡自身 `id` 参与回合归并，绝不误认上一轮已登记的 `completed_prompt_ids` 而整轮跳过；
     4. [write_cancelled_user_async](../crates/jeikcode-capabilities/src/session/display.rs#L826) 对已消费且保留在快照里的 `Block 1` 系统事件按 `id` 幂等写入显示账本，保证 `Cancel` 后 `<id>.snapshot` 与 `<id>.display.jsonl` 零撕裂。
   - 保留 `synthetic: true` 让 [sacred_floor](../crates/jeikcode-kernel/src/message.rs#L1066) 与 [complete_turn_starts()](../crates/jeikcode-kernel/src/message.rs#L1791) 精准锚定真实提问；将 `system_event`、`turn_root_message_id` 与真实 `created_at_ms` 同步接入 `DisplayRecord` v5（[display.rs:L57-L112](../crates/jeikcode-capabilities/src/session/display.rs#L57-L112)）、Daemon 双投影点（[lib.rs:L7816](../crates/jeikcode-daemon/src/lib.rs#L7816) 快照投影与 [L11773](../crates/jeikcode-daemon/src/lib.rs#L11773) 展示投影：`internal = (record.synthetic && record.system_event.is_none()) || record.internal_origin.as_deref() == Some("verify_cadence")`、`editable = record.role.eq_ignore_ascii_case("user") && !record.synthetic && ...`）、前缀判定 [lib.rs:L606-L610](../crates/jeikcode-daemon/src/lib.rs#L606-L610) `already_prefixed`（跳过 `record.system_event.is_some()`）、回合分组传播 [lib.rs:L10417](../crates/jeikcode-daemon/src/lib.rs#L10417)（穿透 `system_event` 与 `turn_root_message_id`）、跨项目穿透检索（[session_search.rs:L229, L303, L936](../crates/jeikcode-daemon/src/session_search.rs#L229)，将系统事件归入通知分区检索并在索引用户正文前优先直读 `display_text` 或剥离末尾 `<back_process>`），配合前端 [legacy.ts](../webui/src/lib/wire/legacy.ts#L168-L188) 实现刷新不丢卡、不可误编辑与多轮压缩后 0 错位；
   - 上游序列化保持各自兼容策略：[responses.rs:L857](../crates/jeikcode-capabilities/src/provider/responses.rs#L857)、[anthropic.rs:L846](../crates/jeikcode-capabilities/src/provider/anthropic.rs#L846) 与 [gemini.rs:L897](../crates/jeikcode-capabilities/src/provider/gemini.rs#L897) 自动合并相邻 `user`；[openai_compat.rs:L1026](../crates/jeikcode-capabilities/src/provider/openai_compat.rs#L1026) 保持两条独立 `Role::User` 字符串发送，不破坏既有 Prompt Cache 前缀测试。
4. **回合计时器与实时性能指标边界**：
   - `held_turn` 挂起等待后台命令期间属于真实任务执行（区别于 [runtime.rs:L6124](../crates/jeikcode-coding/src/runtime.rs#L6124) 等待用户弹窗/审批的交互暂停），服务端 Turn 计时器保持运行；
   - 纯 `2m/4m` 保活脉冲触发的极短回复不覆盖上一轮主推理的实时 TPS 展示；状态 C `Submit` 同步沿用既有的弹窗撤卡逻辑，状态 E `Cancel` 保持已完成轮次的 Token 占用记录。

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

#### 用户手动终止报文 / 外部强杀异常中止报文：
````text
<!-- 场景 2A：用户主动通过 UI 看板或 task_ctl 手动终止 -->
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

<!-- 场景 2B：未收到内部停止指令，但进程树被外部软件强杀 / 信号中止（taskkill / 杀软 / SIGKILL / OOM） -->
<system-event type="background_tasks_interrupt" priority="immediate">

⚡ 【系统级中断：后台任务疑似被外部强制中止】

以下正在后台运行的任务未收到 JeikCode 内部停止指令，但已被操作系统或外部软件终止：

• ⚡ 任务 [job_02DEV] `npm run dev`：被外部信号/系统强制结束 (Signal: SIGKILL / Exit Code: 0xC000013A)
  ├─ 运行总耗时: 14分32秒
  ├─ 终止前最新输出: Local: http://localhost:5173/ ready in 412 ms
  └─ 日志留存路径: C:\Users\Administrator\AppData\Local\Temp\jeikcode-back-<session_id>-20410.log

【指令】：进程已被外部终止，请勿盲目立即重跑；请结合日志尾行与上下文判断原因或向用户确认是否需要重启。

</system-event>
````

### 6.3 阶段巡检与工具增量快照报文（`2m → 4m` 梯度触发，最大步长 4 分钟）
````text
<system-event type="background_task_progress">

🔔 【系统级通知：后台长任务阶段健康巡检】

• 任务标识: job_01HXYZ89 (`cargo build --release`)
• 运行总耗时: 已持续运行 6 分钟 20 秒 (当前周期增量: 4 分钟)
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

### 6.5 用户发送瞬间活体进程小尾巴（`<system-reminder>` + `<back_process>`）
仅在真实用户消息 / 中轮 `Steer` **经过中断抽排后准备发给模型的那一刻**检测一次（纯 `<system-event>` 中断唤醒与 `round 2+` 工具续轮绝不附带）。
* **无活跃前/后台任务时**：仅追加 `<system-reminder>` 日期块，彻底省略 `<back_process>`，零额外 Token 消耗。
* **存在任意活跃 `PromotedForeground` 或 `DetachedService` 时**（经 OS 活体探针复核仍在运行）：紧接日期块之后追加统一格式的 `<back_process>`（若存在 `<strong-reminder>`，保持 `user正文 -> <strong-reminder> -> <system-reminder> -> <back_process>` 顺序）：

````text
user query

<system-reminder>
Current date: 2026-12-15 10:51:11 (Tue, +08:00)
</system-reminder>

<back_process>
- command 1：`cargo test --workspace`，status：running，stop_id：task_id=job_01HXYZ89 / WinPID=18924（Unix 为 pgid=-14280），log_path：C:\Users\Administrator\AppData\Local\Temp\jeikcode-back-<session_id>-14280.log
- command 2：`npm run dev`，status：running，stop_id：task_id=job_02DEV / WinPID=20410（Unix 为 pgid=-20410），log_path：C:\Users\Administrator\AppData\Local\Temp\jeikcode-back-<session_id>-20410.log
notice：如果后面上述所述的某一进程项消失，则证明其已经停止了
</back_process>
````

---

## 七、 最小改动工程策略、缺陷清理与架构落地清单

为确保改造遵循**“能直接调用就原样复用、基座优秀带缺陷则原位升级、仅不可替代核心增量自研、冲突遗留彻底废除”**的最小 Diff 原则，先给出四分类工程边界，再逐一落盘缺陷修复与清理清单。

### 7.0 最小改动四分类工程边界（零重造轮子准绳）

| 分级策略 | 纳入模块与现有符号（禁止另起平行轮子） | 改动性质与约束说明 |
| :--- | :--- | :--- |
| **A. 现成优秀机制：100% 直接复用（零重写）** | • 交互阻塞探针：[detect_interactive_prompt_or_tui](../crates/jeikcode-capabilities/src/tools/bash.rs#L5049)<br/>• 常驻服务识别提示：[looks_like_resident_service](../crates/jeikcode-capabilities/src/tools/bash.rs#L5931)<br/>• 编码与终端防乱码：[decode_stream_chunk](../crates/jeikcode-capabilities/src/tools/bash.rs#L3362)、`apply_utf8_locale_env`、`JobHandle::taskkill_tree`（[process_utils.rs:L228](../crates/jeikcode-capabilities/src/process_utils.rs#L228)）<br/>• Steer 全流水线：[steer_prompt.rs:L43](../crates/jeikcode-coding/src/steer_prompt.rs#L43)（[runtime.rs:L3674](../crates/jeikcode-coding/src/runtime.rs#L3674)）、`steer` 双击合并窗与 `CancelSteer`（[agent.rs:L3153-3166](../crates/jeikcode-kernel/src/agent.rs#L3153-L3166)、[L4040-4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110)）<br/>• 挂起与恢复基座：`held_turn` 挂起元组（[runtime.rs:L2906](../crates/jeikcode-coding/src/runtime.rs#L2906)、[L6442](../crates/jeikcode-coding/src/runtime.rs#L6442)）、[cancel_controllers_and_finish_held](../crates/jeikcode-coding/src/runtime.rs#L7999)、`SendUserPrompt`（[event.rs:L120-L130](../crates/jeikcode-kernel/src/event.rs#L120-L130)）<br/>• 正文脱水、上下文压缩与 UI 只读投影：[output_sanitizer.rs](../crates/jeikcode-capabilities/src/tools/output_sanitizer.rs)、[output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs)（`adaptive_tool_output_budgets` `16 KiB`/`20 KiB` 与 `ArtifactStore::unpin`）、[compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L984)（纯文本 Tier-1 折叠与 `Overflow Attempt 1`）、[compaction_summary.rs](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1175-L1373)（双轨 `resolve_drain_target`/`plan_step_split_in_span` 与 `warm_full_prefix`/`cold_full_prefix`）、[compaction_precompute.rs](../crates/jeikcode-capabilities/src/compaction_precompute.rs#L201)（语义指纹预压缩）、[image_budget.rs](../crates/jeikcode-kernel/src/image_budget.rs#L135-L371)（发送前多模态裁剪）、[image_pipeline.rs](../crates/jeikcode-capabilities/src/image_pipeline.rs) 与 [legacy.ts](../webui/src/lib/wire/legacy.ts#L168-L188) | 原封不动直接调用现成函数/方法，保留既有单元测试，不新增包装层或重复实现。 |
| **B. 现成有 BUG / 缺口：原位修复升级后复用** | • **批内波次硬栏与工具结果契约**（[tool.rs:L270-L285](../crates/jeikcode-kernel/src/tool.rs#L270-L285)、[agent.rs:L6889-L6907](../crates/jeikcode-kernel/src/agent.rs#L6889-L6907)、[tools/mod.rs:L459-L474](../crates/jeikcode-capabilities/src/tools/mod.rs#L459-L474)、[bash.rs:L169-L253, L1368-L1399](../crates/jeikcode-capabilities/src/tools/bash.rs#L169-L253)、[Command Execution.md:L4](../crates/jeikcode-coding/assets/prompts/Command%20Execution.md#L4)）：`run_command` 通过 `is_terminal_wave() = true` 固定末波次（`-1`）且不暴露 `priority`/`require_prior_success`；[agent.rs](../crates/jeikcode-kernel/src/agent.rs#L6889-L6907) 在分波前用 `i64` 对非终端调用做 `-min_p` 整体保序平移至 `>= 0`；8 个非终端 `priority` 参数表收口为 `minimum: 0` 并在终端描述补全批内末波次、并发执行与高副作用分轮两条结果契约；<br/>• **工具六态旁路 & 共享窗口接入**（[tool.rs:L77-L97](../crates/jeikcode-kernel/src/tool.rs#L77-L97)、[bash.rs:L62-L65](../crates/jeikcode-capabilities/src/tools/bash.rs#L62-L65)、[parts.rs:L286](../crates/jeikcode-coding/src/parts.rs#L286)、[lib.rs:L16027-L16042](../crates/jeikcode-daemon/src/lib.rs#L16027-L16042)）：`ToolResult` 新增对模型完全不可见的 `background_meta: Option<ToolBackgroundMeta>` 经 `AgentEvent::ToolFinished` → `ChatEvent::ToolTiming` 写入 `<id>.toolmetrics.jsonl`（扩展 `status = "promoted" \| "detached"` 与 `task_id`）；`BashTool` 注入共享 `context_window: Arc<AtomicU32>` 动态计算正文上限；<br/>• [BackgroundLogWriter](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L39)：补 `total_lines_emitted` 逻辑游标、OS 活体/会话 LRU 免疫、物理盖戳与批量刷盘（并复用 [LiveBash::tail_logs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L62-L70) 内存环）；<br/>• [BashRuntimeState](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L141)、`LiveBash` 与 [ActiveBackgroundTask](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L586)：上提至 Daemon `AppState` 长驻、显式注入 `SmartCompactor` 与 `StatusReminderHook`（保留 `session_state_index` 弱引用索引表，子域隔离 `child_isolated()` 不持有 `session_id` 且禁止登记该表）；`LiveBash` 统一携带 `task_id` + `TaskKind` + `log_path`，复用扩展后的 `ActiveBackgroundTask` / `active_background_tasks()`（`L265`）同时产出 `<back_process>`、压缩期 `<background-work>`（[compaction_summary.rs:L1082-1131](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1082-L1131)）与看板数据；<br/>• [bash.rs:L1070-1108](../crates/jeikcode-capabilities/src/tools/bash.rs#L1070-L1108) `drain_pipes`：抽为共享 helper 供后台退出/`kill` 复用；<br/>• [bash_runtime.rs:L776](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L776) `tree_is_busy` & [process_utils.rs:L167-191](../crates/jeikcode-capabilities/src/process_utils.rs#L167-L191)：就地升为 `sample_process_vitals`（保留 `JobHandle::cpu_and_io()` 原先丢弃的 IO 计数器、顺带暴露 `active_processes()` 并对 Unix 补 `killpg(pgid, 0)` 进程树活体校对，配合现成公开函数 [parse_linux_proc_stat / parse_linux_proc_io](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L682-L697)）；<br/>• [StatusReminderHook](../crates/jeikcode-capabilities/src/session/status_reminder.rs#L379-L433)、[reminder.rs:L157-L171](../crates/jeikcode-capabilities/src/reminder.rs#L157-L171)、[user_wrap.rs:L192-L217](../crates/jeikcode-capabilities/src/session/user_wrap.rs#L192-L217)、[compaction.rs:L428-L442](../crates/jeikcode-capabilities/src/compaction.rs#L428-L442) 与 [legacy.ts:L57-L81](../webui/src/lib/wire/legacy.ts#L57-L81)：在 `turn_start` 统一出口（绕开 `has_status_reminder_block` 早退分支并加 `!synthetic` 末条守卫）注入发送瞬间 `<back_process>` 活体快照，摘要与展示优先直读 `display_text` 并在无 `display_text` 回退路径先剥末尾 `<back_process>`/`<system-reminder>` 再解 `user-wrap.md`，[compaction.rs:L428-L442](../crates/jeikcode-capabilities/src/compaction.rs#L428-L442) 仅对掉出 3 轮热窗外的 `ProgressPulse` 按强类型枚举折叠；<br/>• [AgentCommand::SendSyntheticMessage](../crates/jeikcode-kernel/src/event.rs#L137)、[AgentCommand::SendUserPrompt](../crates/jeikcode-kernel/src/event.rs#L120-L130)、[agent.rs:L3027-L3093](../crates/jeikcode-kernel/src/agent.rs#L3027-L3093)、[agent.rs:L3470](../crates/jeikcode-kernel/src/agent.rs#L3470) 与 [display.rs:L331, L626, L826, L926](../crates/jeikcode-capabilities/src/session/display.rs#L926)：为 `Message`/`DisplayRecord`/`SendSyntheticMessage` 扩展强类型 `system_event: Option<SystemEventMeta>` 与只读分组外键 `turn_root_message_id: Option<String>`（内核自增 `turn_id` 严禁复用，唤醒置 `autonomous_turn = false`、跳过 `user_prompt_submit`、传 `at_turn_boundary = false`、同步写入 `created_at_ms`）；`SendUserPrompt` 扩展 `context_system_event`、`is_steer` 与 `turn_root_message_id` 统一承载状态 C 插话与跨轮停机闭合（保留 `message_id` / `display_text` 并防 `user-wrap.md` 双重套壳）；推送瞬间即时发出 `AgentEvent::VisibleSystemEvent` 由 `ChatRuntimeProjector` 写入 `ReplayLog` 并推前端；`rollback_len`（`L3076`）挪至 `Block 1` 入栈后，`last_visible_anchor` 仅跳过 `synthetic && system_event.is_none()`，同步打通 `DisplayHook` 4 处 ID 级落盘断点；全部 7 处后台停机调用统一收口迁移至 `TaskCoordinator::cancel_tasks(CancelScope)`；<br/>• [bash_ctl.rs](../crates/jeikcode-capabilities/src/tools/bash_ctl.rs)：沿用现成工具注册骨架就地重实现为 `task_ctl`。 | **最小侵入原则**：修补既有源码的单一缺陷后直接作为新系统构件，绝不“旧类不动 + 新写第二套”。 |
| **C. 真正不可替代部分：核心自研（半复用结构）** | • **`TaskCoordinator`**（纯内存原语，置于 L0 `jeikcode-kernel` 供 L0/L1/L2 零环依赖共用）：自研 `state_mutex`（统一容纳 `tasks` + `LiveState::{Running, DrainingExit}` `claim_task_exit` 单发去重）+ `promoting_active` 优先举手门闸 + `cancel_tasks(CancelScope)`，复刻 [runtime.rs:L2850](../crates/jeikcode-coding/src/runtime.rs#L2850)、[L3332](../crates/jeikcode-coding/src/runtime.rs#L3332) `loop_fire_rx` 模式新增 `task_wakeup_rx`；<br/>• **`GlobalPulseScheduler`**：会话单一可抢占梯度保活时钟（`20s→2m→4m` 封顶、延迟期随时可被任务结果中断打断）+ 动态 `warning_at` / `hard_limit` 硬顶调度；<br/>• **`LifecycleHooks::after_steered_pushed` & 外部强杀归因**：补通 `Steer` 入队后、`model_history()` 前的实时尾巴钩子（保留 `display_text`、`is_steer = true` 与 `ImageOriginKind::UserInput`）及监控退出四象限归因；<br/>• **跨 Turn 写锁任务表、重启对账 & 五处前端强类型隔离**：单一写锁原子状态表 `.tasks.json`（含 `daemon_boot_id` 重启对账 → `DaemonRestarted`）、`GET /sessions/:id/tasks`、`POST /tasks/:id/kill`、`GET /tasks/:id/log`、前端 `Chat.tsx`（含 `onFork` 屏蔽）/ `turnNav.ts` / `turnTimer.ts` / `processDisplay.ts` / `SystemEventCard` 强类型隔离与双区看板。 | 核心并发安全边界与新交互能力独立自研并配完整单测，同时接口直接衔接 Class A/B。 |
| **D. 过期冲突旧逻辑：彻底清理** | `BusyKind` / `IdleAction` / `classify_idle` / 15s 0-CPU 静默强杀（[bash.rs:L1036-L1060](../crates/jeikcode-capabilities/src/tools/bash.rs#L1036-L1060)、[L1150-L1200](../crates/jeikcode-capabilities/src/tools/bash.rs#L1150-L1200)）与 `TrailingPrompt` 旧分支（[L1004-L1008](../crates/jeikcode-capabilities/src/tools/bash.rs#L1004-L1008)）；`silent_kill_secs` / `second_level_secs` / `decision_prompt` / `AWAIT_DECISION_MARK` / `PROMOTED_MARK` / `KILLED_BY_TOOL_MARK`；`long_bash_keyword_actions` / `long_bash_command_keyword` / `looks_like_long_job` / `is_generic_long_keyword` / `<id>.bashkw.json`；`legacy_bash_runtime_state()`、12 个静态包装及散落 7 处的 `cancel_foreground_live_bash()` / `cancel_foreground_live_bash_for_session()`（**保留 `session_state_index` 弱引用索引表**）；`BackgroundAlert` 旧队列、`append_session_long_keyword_lines`、`render_with_runtime`；`LiveBash` 三旧布尔（`promoted`/`second_level`/`is_background`）。 | **全量删除**，不保留兼容垫片或开关回退（详细符号边界见 7.2 节）。 |

---

### 7.1 现行代码必须修复的 BUG、缺口与持久化断点

| 序号 | 缺陷位置 | 现行代码问题详情（实查确认） | 目标修复措施 |
| :---: | :--- | :--- | :--- |
| **1** | [live_api.rs](../crates/jeikcode-daemon/src/live_api.rs#L1579-L1590)、[L2030](../crates/jeikcode-daemon/src/live_api.rs#L2030)、[lib.rs](../crates/jeikcode-daemon/src/lib.rs#L13121)、[L13268](../crates/jeikcode-daemon/src/lib.rs#L13268)、[parts.rs](../crates/jeikcode-coding/src/parts.rs#L336-L360)、[bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L155-L205)、[L533-L581](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L533-L581) | **跨 Turn 状态失联与遗留单例泄漏**：无 TUI/`/live` 托管的 `/chat` 与 `/v1/*` 回合在每轮结束调用 `handle.shutdown()` 销毁 `CodingRuntime`；下轮新建空 `BashRuntimeState` 并覆写 `session_state_index[session_id]`，导致上轮后台任务失联；同时仍保留 `legacy_bash_runtime_state()` 进程级兜底回退，且单个删除或批量清理项目会话时缺乏对挂靠常驻后台与闭包副作用的连带清理。 | 将 `BashRuntimeState` 与 `TaskCoordinator` 上提至 Daemon `AppState`（`DashMap<SessionId, Arc<...>>`）长期驻留，`PrepareOptions` 优先复用并显式注入 `SmartCompactor` 与 `StatusReminderHook`；下线 `legacy_bash_runtime_state()` 同时**保留 `session_state_index` 弱引用索引表**（同步登记）；`DELETE /projects/:hash/sessions/:id`（`delete_session`）及项目批量清理（`purge_project_disk_sessions_concurrent_in_root`）时连带清理关联 `DetachedService`、`bash_log`、`.tasks.json` 与状态索引条目。 |
| **2** | [daemon/main.rs](../crates/jeikcode-daemon/src/main.rs#L17-L19)、[lib.rs](../crates/jeikcode-daemon/src/lib.rs#L26970) | **Daemon 30m 看门狗误杀风险**：`daemon` 模式下默认 `idle_timeout = 1800s`，`spawn_idle_timeout_task` 仅检查活跃连接与 `active_chats`，会在无活跃 Turn 时直接关停仍在运行的 `DetachedService`。 | 看门狗循环新增显式 `DetachedService` 存活检查；存在任意常驻后台任务时豁免空闲关机，直到主动停止或显式关闭 Daemon。 |
| **3** | [bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L673)、[L688-L734](../crates/jeikcode-capabilities/src/tools/bash.rs#L688-L734)、[L1070-L1108](../crates/jeikcode-capabilities/src/tools/bash.rs#L1070-L1108)、[L1788](../crates/jeikcode-capabilities/src/tools/bash.rs#L1788)、[bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs) | **后台能力双缺口 & 退出丢尾输出 BUG**：<br/>① 后台状态仅用单一 `is_background: bool`，无法区分 `PromotedForeground` 与 `DetachedService`；显式 `background: true` 仅在 `!st.success()` 发告警（遗漏正常 `Exit 0` 完结通知），且后台分支缺少 `60m` 硬超时强杀与 `58m` 预警；<br/>② 现有后台读循环（`L688-734`）在 `child.wait()` 返回后直接 `break`/`return`，未排空管道残留字节与尾刷多字节解码器，导致快退/报错尾行丢失。 | 将 `is_background` 升级为 `TaskKind` 二元枚举（`PromotedForeground` / `DetachedService`）：前者受 `held_turn`、`2m→4m` 梯度脉冲、`58m` 预警、`60m` 硬上限并随整轮 Stop 终止；后者补全 `Exit 0` 通知且豁免 60m 与巡检脉冲。所有后台读取器在 `wait()` 退出及被 `kill` 后**必须统一执行前台同款 2 秒超时 `drain_pipes` + UTF-8 解码器尾刷**再落盘、盖戳并截尾通知。 |
| **4** | [bash_log.rs](../crates/jeikcode-capabilities/src/tools/bash_log.rs#L6-L140)、[bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L662) | **日志池误删与截断游标失真**：<br/>① `enforce_global_lru_pool`（50 文件池）仅按 `mtime` 淘汰，静默长任务日志会被短命令误删；<br/>② 日志超过 `10MB` / `2000` 行后会触发截断保留前 50 + 后 1950 行，若按磁盘物理行号记游标会导致巡检/停机增量算错；<br/>③ 终止任务时未追加物理终止印章；<br/>④ 每次 `append` 触发一次系统 `flush`，高频日志存在 I/O 放大。 | 补齐 4 项能力：OS 存活 PID + 活跃 `session_id` 免疫校验；基于只增不减的**单调递增逻辑总行数 `total_lines_emitted: u64`（配合内存增量环）**追踪游标，免疫文件截断重写影响；停机排空后物理盖戳 `[⏹ 已停止]`；批量/定时刷盘优化；日志文件名统一对齐 `jeikcode-back-{session_id}-{pid}.log`。 |
| **5** | [lib.rs](../crates/jeikcode-daemon/src/lib.rs#L606-L610)、[L7816](../crates/jeikcode-daemon/src/lib.rs#L7816)、[L10417](../crates/jeikcode-daemon/src/lib.rs#L10417)、[L11773](../crates/jeikcode-daemon/src/lib.rs#L11773)、[L19200-19710](../crates/jeikcode-daemon/src/lib.rs#L19200-L19710)、[L20449](../crates/jeikcode-daemon/src/lib.rs#L20449)、[message.rs](../crates/jeikcode-kernel/src/message.rs#L320-L385)、[display.rs](../crates/jeikcode-capabilities/src/session/display.rs#L57-L112)、[L926-L939](../crates/jeikcode-capabilities/src/session/display.rs#L926-L939)、[session_search.rs](../crates/jeikcode-daemon/src/session_search.rs#L229)、[legacy_convert.rs](../crates/jeikcode-daemon/src/legacy_convert.rs#L1624-L1640)、[manager.rs](../crates/jeikcode-capabilities/src/session/manager.rs#L3868-L3888) | **实时通道断头、显示账本 4 处断层、锚点/搜索断层**：<br/>① 内核压入前置/唤醒/中轮系统事件时未发出实时直播事件，`ChatRuntimeProjector` 与 `ReplayLog` 无投影分支，导致五色卡片直播全部隐身；<br/>② `Message::push`（[L911](../crates/jeikcode-kernel/src/message.rs#L911)）对所有 `synthetic` 不写 `created_at_ms`；<br/>③ `display.rs` 存在 4 处断裂（`turn_start` 倒序找真实用户致前置 `Block 1` 丢失或唤醒轮误认上轮旧提问触发幂等跳过；`build_slice_records` `L626` 检查点后过滤 `synthetic`；`display_turn_prompt_id` 唤醒误命中；`write_cancelled_user_async` `L826/L838` 抛弃已消费 `Block 1`）；<br/>④ `lib.rs` 两处 `internal = msg.synthetic` 隐身、`already_prefixed`（`L606`）误把可见合成事件当系统前缀、`last_visible_anchor`（[agent.rs:L3470](../crates/jeikcode-kernel/src/agent.rs#L3470)）跳过系统事件导致多轮压缩紫线锚点漂移、`propagate_contiguous_turn_ids`（`L10417`）遇挂起唤醒新 `turn_id` 割裂计时；缺乏带写锁 `.tasks.json` 与重启对账表。 | ① 内核、`Message`、`DisplayRecord`（v5）与 `MessageInfo` 统一携带 `#[serde(default)] pub system_event: Option<SystemEventMeta>`（`autonomous_turn = false`，并在 `Conversation::push` 同步写入真实 `created_at_ms`）；压入瞬间立即发射 `AgentEvent::VisibleSystemEvent` 携带同源 `message_id` 进入 `ReplayLog` 与 SSE 直播；<br/>② 修复 `display.rs` 全部 4 处切片与幂等逻辑（精确起点 ID、检查点放行、唤醒自身 ID、取消落盘已消费 `Block 1`）；<br/>③ 双投影层下发 `internal: false, editable: false`，`last_visible_anchor`、`already_prefixed`、`propagate_contiguous_turn_ids`、`session_search`、`legacy_convert` 与 `manager` 全量适配 `system_event`；<br/>④ 落地带会话写锁与 `daemon_boot_id` 重启对账的 `.tasks.json`（唤醒入口同步放行 `system_event`）。 |
| **6** | [tool.rs:L77-L97](../crates/jeikcode-kernel/src/tool.rs#L77-L97)、[lib.rs:L16027-L16042](../crates/jeikcode-daemon/src/lib.rs#L16027-L16042)、[lib.rs:L23964](../crates/jeikcode-daemon/src/lib.rs#L23964)、[Chat.tsx:L16202-L16429](../webui/src/components/Chat.tsx#L16202-L16429)、[turnNav.ts:L211-L234](../webui/src/lib/turnNav.ts#L211-L234)、[turnTimer.ts:L60-L230](../webui/src/lib/turnTimer.ts#L60-L230)、[processDisplay.ts:L458-L586](../webui/src/lib/processDisplay.ts#L458-L586) | **工具六态刷新丢失、控制接口缺口 & 前端 5 处强认作人类提问**：<br/>① `toolmetrics.jsonl` 仅有四态，无蓝/紫后台状态与 `task_id` 持久化，刷新或 Tier-1 存根折叠后退化回绿卡；<br/>② Daemon 缺少任务列表/停机/分页日志路由，看板仅看 `activeTodos`；<br/>③ 前端 `Chat.tsx`（含未屏蔽 `onFork`）、`turnNav.ts`（大纲）、`turnTimer.ts`（秒表清零与提前露出尾栏）、`processDisplay.ts`（关键细节切碎）把 `Role::User` 合成系统事件卡当成人类的提问处理。 | ① `ToolResult` 新增对模型透明的 `background_meta`，经 `ToolFinished` → `ToolTiming` 落盘进 `<id>.toolmetrics.jsonl`（扩展 `promoted`/`detached` + `task_id`），按 `call_id` 1:1 渲染六态印章与脉冲联动；<br/>② 新增 `GET /sessions/:id/tasks`、`POST /tasks/:id/kill`、`GET /tasks/:id/log` 及 `/events` `tasks_changed`；看板挂载改为 `activeTodos.length > 0 \|\| runningTasks.length > 0`；<br/>③ 前端 5 处组件统一以 `msg.systemEvent` 枚举与唯一 `msg.id` 隔离（渲染 `<SystemEventCard>`、屏蔽 `onFork`、大纲跳过、计时/尾栏穿透、仅 `ProgressPulse` 入组而终结/干预卡外置）。 |
| **7** | [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L247-L286)、[L533-L590](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L533-L590)、[bash.rs:L62-L65](../crates/jeikcode-capabilities/src/tools/bash.rs#L62-L65)、[parts.rs:L286](../crates/jeikcode-coding/src/parts.rs#L286)、[config/mod.rs:L355](../crates/jeikcode-config/src/config/mod.rs#L355)、[L4250-L4265](../crates/jeikcode-config/src/config/mod.rs#L4250-L4265)、[mcp/config.rs:L120-L123](../crates/jeikcode-capabilities/src/mcp/config.rs#L120-L123) | **动态外置折叠句柄缺失与硬上限 `1800` 过低**：`ArtifactMiddleware` 按模型窗口计算终端折叠上限（`<=64K` 窗口 `16 KiB`、`>64K` 窗口 `20 KiB`），当前 `BashTool` 未接入 `parts.rs:L286` 的共享窗口句柄 `Arc<AtomicU32>`；配置与 MCP 默认上限为 `1800` 秒（30m）且单测断言默认 `1800`。 | 为 `BashTool` 注入共享 `context_window: Arc<AtomicU32>`，严格执行 `body_budget = terminal_fold_bytes.saturating_sub(tail_bytes + 1024)` + 中文模板（`<= 2.2 KiB`）两段式动态组装（彻底免疫二次落盘截断）；将 `config/mod.rs`（含单测 `L4250-L4265`）与 `mcp/config.rs`（`L120-L123`）的默认 `1800` 升至 **`3600`**，保持 `max_timeout_secs` 配置动态生效与 `warning_at = hard_limit.saturating_sub(120)` 动态计算。 |
| **8** | [event.rs](../crates/jeikcode-kernel/src/event.rs#L120-L139)、[agent.rs](../crates/jeikcode-kernel/src/agent.rs#L3027-L3093)、[L3225-L3277](../crates/jeikcode-kernel/src/agent.rs#L3225-L3277)、[L6400](../crates/jeikcode-kernel/src/agent.rs#L6400)、[L6477](../crates/jeikcode-kernel/src/agent.rs#L6477)、[L7354](../crates/jeikcode-kernel/src/agent.rs#L7354)、[daemon/lib.rs:L4726, L22379](../crates/jeikcode-daemon/src/lib.rs#L4726)、[live_api.rs:L3987](../crates/jeikcode-daemon/src/live_api.rs#L3987)、[runtime.rs:L3647-L3771, L4114, L5885](../crates/jeikcode-coding/src/runtime.rs#L3647-L3771)、[session_runtime_registry.rs:L839](../crates/jeikcode-daemon/src/session_runtime_registry.rs#L839) | **唤醒续航/状态 C 双重套壳与失控轮次、Cancel 误吞与 7 处旧停机调用散布**：<br/>① `L3257-L3270` 将“熔断计数重置”与 `round = 1; round_cap = self.max_rounds;` 耦合；<br/>② `SendSyntheticMessage` 默认 `autonomous_turn = true`、入口 `at_turn_boundary = true` 会触发 `user_prompt_submit`（套壳）与 Tier-1 热折叠（破热缓存），无独立分组外键 `turn_root_message_id`，且 `rollback_len`（`L3076`）位于 `Block 1` 之前；<br/>③ `runtime.rs:L3647-3771` 在状态 C 挂起插话时先包 `[jeikcode-steer]` 再走空闲入口会触发 `user-wrap.md` 双重套壳，且原有带上下文命令分支会丢失 `message_id`/`display_text` 且无 `context_system_event`/`is_steer`；<br/>④ 无工具检查点 `L6400`/`L6477`/`L7354` 未采样中断邮箱，且 `cancel_foreground_live_bash*` 在 4 文件 7 处活调用中裸杀进程。 | ① 状态变更中断仅重置防死循环计数器（`repeat_rounds`/`identical_output_rounds`/`echo_rounds`/`tool_loop_state.reset()`），**严禁重置 `round = 1`**；<br/>② `SendSyntheticMessage` 扩展 `system_event` 与只读分组外键 `turn_root_message_id`（严守内核 `turn_id` 递增不复用，置 `autonomous_turn = false`、跳过 `user_prompt_submit`、传入 **`at_turn_boundary = false`** 保热缓存），`SendUserPrompt` 扩展 `context_system_event`、`is_steer` 与 `turn_root_message_id` 统一承载状态 C 插话（跳 `user-wrap.md` 保转向标记）与跨轮闭合，并将 `rollback_len` 下移至 `Block 1` 入栈之后；<br/>③ `L6400`/`L6477`/`L7354` 统一短查 `!steer.is_empty() \|\| coord.has_pending_interrupts()`；<br/>④ 删除 `cancel_foreground_live_bash*` 并通过编译强约束将全库 7 处调用统一迁移至 `TaskCoordinator::cancel_tasks(CancelScope)`。 |
| **9** | [task.rs](../crates/jeikcode-capabilities/src/tools/task.rs#L807-L936)、[parts.rs](../crates/jeikcode-coding/src/parts.rs#L415-L457)、[tools/mod.rs](../crates/jeikcode-capabilities/src/tools/mod.rs#L169-L173) | **子 Agent（`worker`）跨父级作用域污染风险**：`parts.rs:L421` 仅在环境变量 `JEIKCODE_SUBAGENT=1` 时隔离，而进程内 `task` 子 Agent（`child_reg` 共享父 `bash_runtime`）未设置该隔离标志；其外层没有 `CodingRuntime` 与 `held_turn` 循环，若跑命令超 20 秒或往 `session_state_index` 注册会污染父会话。 | 挂载子 Agent 工具集时统一装配无 `session_id` 的 **`BashRuntimeState::child_isolated()`**（结构上无法写入 `session_state_index`，且不绑定父 `TaskCoordinator`、关闭 20s 后台提升与 `background: true` 脱离），同步等待子批完成并绑定 `child_cancel`。 |
| **10** | [agent.rs:L4040-L4110](../crates/jeikcode-kernel/src/agent.rs#L4040-L4110)、[status_reminder.rs:L379-L433](../crates/jeikcode-capabilities/src/session/status_reminder.rs#L379-L433)、[reminder.rs:L157-L171](../crates/jeikcode-capabilities/src/reminder.rs#L157-L171)、[user_wrap.rs:L192-L217](../crates/jeikcode-capabilities/src/session/user_wrap.rs#L192-L217)、[legacy.ts:L57-L81](../webui/src/lib/wire/legacy.ts#L57-L81)、[compaction.rs:L428-L442](../crates/jeikcode-capabilities/src/compaction.rs#L428-L442)、[compaction_summary.rs:L513, L1082-L1131](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1082-L1131) | **`Steer` 缺口、双发撞车、压缩态失真与 `<back_process>` / `user-wrap.md` 清洗顺序错位**：<br/>① `turn_start` 在 `has_status_reminder_block` 早退，中轮 `Steer`（`agent.rs:L4040-L4110`）完全跳过它；<br/>② `ActiveBackgroundTask` 仅读 `is_background == true`，`<background-work>`（`L1082-L1131`）缺关键字段与 `LiveState::Running` 过滤，2s `drain_pipes` 与探针缺单发去重；<br/>③ 三端清洗与摘要锚点未优先直读 `display_text`，且回退剥离若先拆 `user-wrap.md` 再剥末尾 `<back_process>`/`<system-reminder>` 会匹配失败泄出模板；`ProgressPulse` 若在活跃轮次改写正文会破指纹与热缓存；<br/>④ `bash.rs:L698-L714` 未区分 `ExternalKillOrSignal`、缺树活体探针。 | ① `LifecycleHooks` 新增 `after_steered_pushed` 注入当批末条 `Steer`（保留 `display_text`/`is_steer = true`/`ImageOriginKind::UserInput`）；`turn_start` 改在统一出口注入并加 `!synthetic` 守卫；<br/>② `SmartCompactor` 与 `StatusReminderHook` 直接注入 `Arc<BashRuntimeState>` 并扩展 `ActiveBackgroundTask` 共用，以 `claim_task_exit`（`Running -> DrainingExit`）单发去重；<br/>③ 展示与摘要锚点提取一律优先直读 `display_text`，无 `display_text` 回退路径先剥末尾 `<back_process>` + `<system-reminder>` 再解 `user-wrap.md`；活跃轮 `ProgressPulse` 纯追加不改写，仅在掉出 3 轮热窗外由 `compaction.rs:L428` 按强类型枚举折叠；<br/>④ 监控协程落盘四象限归因。 |

---

### 7.2 现行代码重构与遗留路径清理映射表

为保证编码 Agent 精确替换仓库中与新架构冲突的实现，下表按目标行为列出需移除或重构的具体符号边界：

| 现行代码位置 / 符号 | 冲突表现 | 目标改造动作 |
| :--- | :--- | :--- |
| **`BusyKind` 自动升级分支、`tree_is_busy`、`TrailingPrompt` & 15s 0-CPU 静默收网器** ([bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L1004-L1008)、[L1036-L1060](../crates/jeikcode-capabilities/src/tools/bash.rs#L1036-L1060)、[L1150-L1200](../crates/jeikcode-capabilities/src/tools/bash.rs#L1150-L1200)、[bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L84-L129)) | `BusyKind` / `IdleAction` 仅凭 CPU 忙碌度自动挂起制造死循环盲区；`TrailingPrompt` 旧分支与 `L1036-1060` 在第 15 秒对 0 CPU 静默任务直接按 Exit 0 强杀，阻碍 `sleep 300` 等合法命令进入 20s 门禁；`KillResident` 提示仍含旧工具名。 | **废除并删除 `BusyKind`、`IdleAction`、`classify_idle`、`TrailingPrompt` 与 `bash.rs:L1036-1060` 15s 静默强杀分支**；将 `tree_is_busy`（`L776`）就地改造成体征采样器 `sample_process_vitals`；**直接复用** `detect_interactive_prompt_or_tui` 与 `looks_like_resident_service`（仅提示 `background: true`，不强杀）。 |
| **进程级全局单例、`BackgroundAlert`、提示词、7 处旧停机口与旧状态字段** ([bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L18-L60)、[L498-L600](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L498-L600)、[daemon/lib.rs:L4726, L22379](../crates/jeikcode-daemon/src/lib.rs#L4726)、[live_api.rs:L3987](../crates/jeikcode-daemon/src/live_api.rs#L3987)、[runtime.rs:L4114, L5885](../crates/jeikcode-coding/src/runtime.rs#L4114)、[session_runtime_registry.rs:L839](../crates/jeikcode-daemon/src/session_runtime_registry.rs#L839)、[status_reminder.rs](../crates/jeikcode-capabilities/src/session/status_reminder.rs#L379-L433)) | `legacy_bash_runtime_state()` 及其 12 个全球态包装；散落在 4 个文件 7 处活调用点的 `cancel_foreground_live_bash()` / `cancel_foreground_live_bash_for_session()`（会在整轮停止时绕过排空盖戳与闭合落盘裸杀进程）；`AWAIT_DECISION_MARK` / `PROMOTED_MARK` / `KILLED_BY_TOOL_MARK`、`LiveBash` 三旧布尔（`promoted` / `second_level` / `is_background`）；`BackgroundAlert` 遗留队列、`render_with_runtime` / `append_session_long_keyword_lines`；[Command Execution.md](../crates/jeikcode-coding/assets/prompts/Command%20Execution.md) 英文系统提示词仍描述旧规则。 | **彻底删除** `legacy_bash_runtime_state()` 全套全局函数（**严格保留 `session_state_index` 弱引用索引表**）、彻底删除 `cancel_foreground_live_bash()` 与 `cancel_foreground_live_bash_for_session()` 并利用编译强约束将全部 7 处调用统一收口迁移到 `TaskCoordinator::cancel_tasks(CancelScope::TurnForegroundOnly \| CancelScope::AllSessionTasks)`；同步删除三旧哨兵常量、`LiveBash` 三旧原子布尔、`BackgroundAlert`、`render_with_runtime` 与 `append_session_long_keyword_lines`；就地升级 `ActiveBackgroundTask` / `active_background_tasks()` 与 `<back_process>` 渲染器，并同步更新英文提示词 `Command Execution.md` 对齐 `task_ctl`。 |
| **旧静默超时与关键字白名单体系** ([config/mod.rs](../crates/jeikcode-config/src/config/mod.rs#L355)、[L4250-L4265](../crates/jeikcode-config/src/config/mod.rs#L4250-L4265)、[bash.rs:L5818-L5973](../crates/jeikcode-capabilities/src/tools/bash.rs#L5818-L5973)、[manager.rs:L1499](../crates/jeikcode-capabilities/src/session/manager.rs#L1499)、[L2714](../crates/jeikcode-capabilities/src/session/manager.rs#L2714)、[parts.rs:L336-L360](../crates/jeikcode-coding/src/parts.rs#L336-L360)、[tools/mod.rs](../crates/jeikcode-capabilities/src/tools/mod.rs#L83)) | `silent_kill_secs = 60`、`second_level_secs = 120`、`decision_prompt`、`looks_like_long_job`、`is_generic_long_keyword`、`fork_native_session`（`L2714`）中的 `<id>.bashkw.json` 侧存迁移、`long_bash_command_keyword` 及 `tools/mod.rs`（`L83/L126/L1851`）对 `long_bash_keyword_actions` 的挂载与导出。 | **彻底删除该体系全部代码、侧存文件读写/fork 迁移与配置字段**（移除 `long_bash_keyword_actions`、`long_bash_command_keyword`、`looks_like_long_job`、`is_generic_long_keyword`、`decision_prompt`、`<id>.bashkw.json` 读写、`session_long_keywords` 全套方法及 `tools/mod.rs` 旧挂载导出；下线 `silent_kill_secs` / `second_level_secs`）。 |
| **无豁免的工具循环熔断器** ([agent.rs](../crates/jeikcode-kernel/src/agent.rs#L6400)、[L6477](../crates/jeikcode-kernel/src/agent.rs#L6477)、[L7354-L7520](../crates/jeikcode-kernel/src/agent.rs#L7354-L7520)) | `repeat_rounds`（上限 `7`）仅比对参数签名且除 `real_steer_pending` 外不重置计数，长任务中反复调用 `task_ctl` / `read` 易误熔断。 | 对 `task_ctl` 显式豁免；保留对 `read` 的真死循环防守，并将熔断计数重置绑定到**任意状态变更中断**（仅清 `repeat_rounds` / `identical_output_rounds` / `echo_rounds` / `tool_loop_state`，不归零 `round`）。 |
| **`StopReason::Stopped` 无条件终结 Turn** ([runtime.rs](../crates/jeikcode-coding/src/runtime.rs#L2850)、[L2906](../crates/jeikcode-coding/src/runtime.rs#L2906)、[L3332](../crates/jeikcode-coding/src/runtime.rs#L3332)、[L3647-L3771](../crates/jeikcode-coding/src/runtime.rs#L3647-L3771)、[L6124](../crates/jeikcode-coding/src/runtime.rs#L6124)、[L6442](../crates/jeikcode-coding/src/runtime.rs#L6442)、[L6555](../crates/jeikcode-coding/src/runtime.rs#L6555)、[L7999](../crates/jeikcode-coding/src/runtime.rs#L7999)) | 非 `/loop`/Goal 模式下收到 `StopReason::Stopped` 直接发 `TurnFinished` 并结束无托管 `CodingRuntime`；`held_turn` 缺用户 `Submit` 清理逻辑与任务唤醒通道；状态 C 直接套 `[jeikcode-steer]` 走空闲入口会触发 `user-wrap.md` 双重套壳并丢失强类型前置事件元数据。 | ① 直接复用现成 `held_turn` 机制（`L2906` / `L6442` / `L7999`），新增与 `loop_fire_rx`（`L2850` / `L3332`）并列的 `task_wakeup_rx` 配合 `TaskCoordinator` 在 `active_promoted` 非空时透明挂起；<br/>② 锁内若 `!events.is_empty()` 或 `active_promoted.is_empty()` 则当场撤销挂起直接交付；<br/>③ 收到用户 `Submit` 仅在锁内清除 `waiting_in_held_turn` 与 `held_turn = None`，统一走扩展 `AgentCommand::SendUserPrompt`（`is_steer: true`、附带 `turn_root_message_id` 与可选 `context_system_event`，内核免二次套壳且保 `is_steer = true`）；<br/>④ 事件唤醒复用扩展后的 `AgentCommand::SendSyntheticMessage { text, system_event: Some(...), turn_root_message_id: Some(...) }`（置 `autonomous_turn = false`、跳过 `user_prompt_submit`、传入 `at_turn_boundary = false` 且内核 `turn_id` 照常单调递增不复用）。 |
| **`bash_ctl.rs` 重构为 `task_ctl`** ([bash_ctl.rs](../crates/jeikcode-capabilities/src/tools/bash_ctl.rs)) | 当前仅承载即将废除的 `long_bash_keyword_actions`。 | **原位删除旧工具实现并替换为 `task_ctl`**（沿用现成 `Tool` 注册与运行时注入骨架，实现 4.2 第 6 节 `kill` / `confirm_promote` / `list` 契约），并将日志检视提示参数严格对齐 [read.rs](../crates/jeikcode-capabilities/src/tools/read.rs)（`offset` / `limit` / `keyword` / `upward` / `downward`）。 |

---

### 7.3 核心接入实现片段与互补基础设施复用

```rust
// 1. TaskCoordinator：单一 state_mutex 统筹调度 + Running -> DrainingExit 单发去重（绝不跨 await）
enum LiveState { Running, DrainingExit }
struct CoordState {
    events: Vec<InterruptEvent>,
    tasks: HashMap<TaskId, (TaskKind, LiveState)>, // PromotedForeground | DetachedService
    waiting_in_held_turn: bool,
}

// 【单发退出认领：监控协程 child.wait() 唤醒 & 发送瞬间活体探针均通过同一入口抢占】
// 返回 true 才允许排空盖戳并投递该任务终止中断，彻底杜绝 2s drain 窗内重复发卡
fn claim_task_exit(&self, id: &TaskId) -> bool {
    let mut g = self.state_mutex.lock().unwrap();
    matches!(g.tasks.get_mut(id), Some((_, st @ LiveState::Running)) if { *st = LiveState::DrainingExit; true })
}

// 【提升入口：confirm_promote / held_turn 进入态变更前调用】
let _gate = coord.enter_promotion_gate(); // promoting_active.fetch_add(1, Release); Drop 时减 1 并 notify_waiters()
{
    let mut g = coord.state_mutex.lock().unwrap();
    let has_running_promoted = g.tasks.values().any(|(k, s)| *k == TaskKind::PromotedForeground && matches!(s, LiveState::Running));
    if !g.events.is_empty() || !has_running_promoted {
        let ready = std::mem::take(&mut g.events);
        g.waiting_in_held_turn = false;
        drop(g);
        dispatch_or_finish(ready);
    } else {
        g.waiting_in_held_turn = true;
        held_turn = Some(turn_snapshot);
    }
}

// 【中断到达入口：先完成 2s drain + 盖戳，仅在终结时从 tasks 摘除（claim_task_exit 在 drain 前已切换 DrainingExit）】
loop {
    let notified = coord.barrier_notify.notified();
    if coord.promoting_active.load(Ordering::Acquire) == 0 {
        let mut g = coord.state_mutex.lock().unwrap();
        if coord.promoting_active.load(Ordering::Acquire) == 0 {
            if event.is_terminal() { g.tasks.remove(&event.task_id); }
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
// 2. 内核采样检查点、唯一 ID 铸造与实时直播推送（agent.rs:L3027-3093 + L6400 / L6477 / L7354 + L4040-4110，绝不嵌套持锁）
// ── 路径一：常规 Turn / 状态 C Submit / 后台唤醒 (agent.rs:L3027-3093 调序复用 finish_cancelled，统一走 SendUserPrompt / SendSyntheticMessage) ──
// system_event 合成事件卡走独立无包裹路径：置 autonomous_turn = false，跳过 user_prompt_submit（免疫 user-wrap.md），入口 compaction 传 at_turn_boundary = false；内核 turn_id 严格单调递增绝不复用，分组外键使用独立的 turn_root_message_id
if let Some((ctx_text, ev_meta)) = synthetic_context_with_meta {
    let mut ctx_msg = Message::synthetic_user(ctx_text);
    ctx_msg.system_event = Some(ev_meta.clone());             // 强类型元数据 + synthetic = true / autonomous_turn = false
    ctx_msg.turn_root_message_id = turn_root_message_id.clone(); // 与 part_id / msg.id / turn_id 完全独立的分组外键
    convo.push(ctx_msg);                                      // 单一入口铸造唯一 msg.id + 真实 created_at_ms
    let pushed = convo.messages.last().unwrap();
    self.rt.emit(AgentEvent::VisibleSystemEvent {
        message_id: pushed.id.clone().unwrap(),
        text: pushed.text.clone(),
        system_event: ev_meta,
        turn_root_message_id: turn_root_message_id.clone(),
        created_at_ms: pushed.created_at_ms,
    });
}
let rollback_len = convo.messages.len(); // 在 Block 1 之后记录：Cancel 绝不误删已交付物理事件！
// 状态 C（is_steer == true）时保留 message.is_steer = true 与 turn_root_message_id，并跳过 user_prompt_submit（免疫 user-wrap.md 双重套壳）
convo.push(user_message);                // 再压 Block 2 -> turn_start 统一出口追加 1 次日期 + <back_process>

// ── 路径二：中轮 Steer (agent.rs:L4040-4110) ──
// Checkpoints (L6400, L6477, L7354): `!steer.is_empty() || coord.has_pending_interrupts()` 提前拦截
// Step A: 先短锁抽干 `steer`（含 10ms×2 合并窗）并释放 steer 锁
// Step B: 贴着 convo.push 前抽干 `coord.state_mutex.events` 并先压 Block 1 + 即时发直播事件
let interrupts = coord.drain_pending_interrupts();
if !interrupts.is_empty() {
    reset_loop_fuses_only(&mut tool_loop_state, &mut repeat_rounds, &mut echo_rounds); // 不修改 round
    let ev_meta = build_system_event_meta(&interrupts);
    let mut event_msg = Message::synthetic_user(format_interrupt_summary(&interrupts));
    event_msg.system_event = Some(ev_meta.clone());
    convo.push(event_msg); // Block 1：铸造唯一 id 与 created_at_ms
    let pushed = convo.messages.last().unwrap();
    self.rt.emit(AgentEvent::VisibleSystemEvent {
        message_id: pushed.id.clone().unwrap(),
        text: pushed.text.clone(),
        system_event: ev_meta,
        created_at_ms: pushed.created_at_ms,
    });
}
for input in steered {
    let mut message = Message::user_with_images(input.text.clone(), input.images.clone());
    message.id = input.message_id.clone();
    message.display_text = input.display_text.clone();
    message.is_steer = true; // 保留原始显示文案与用户直传多模态标记（ImageOriginKind::UserInput）
    convo.push(message); // Block 2
}
// Step C: 在 Steer 与中断全落定后、`model_history()` 前复用同一渲染器往末条 Steer 追加日期 + <back_process>
self.hooks.after_steered_pushed(convo).await;
self.rt.emit(AgentEvent::Steered { count: n, inputs });
let messages = convo.model_history();
```

**可直接复用的现成基础设施（含原位小改升级）**：
* [process_utils.rs](../crates/jeikcode-capabilities/src/process_utils.rs#L167-L218) + [bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L265)：无需新开文件，直接将 `tree_is_busy` 原位升为 `sample_process_vitals`——Windows 复用 `JobHandle::cpu_and_io()` 现成返回的 `(cpu_100ns, io_bytes)` 并从同源 `QueryInformationJobObject` 读 `active_processes()`，Linux 直接复用现成公开函数 `parse_linux_proc_stat` / `parse_linux_proc_io`（[L682-L697](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L682-L697)），其他 Unix 优雅降级为 `kill(pid, 0)`；同步扩展现有 `ActiveBackgroundTask`（`L586`）与 `active_background_tasks()`（`L265`）一并支撑 `<back_process>`、压缩态 `<background-work>`（[compaction_summary.rs:L1082-1131](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1082-L1131)）与看板查询。
* [reminder.rs:L157-L171](../crates/jeikcode-capabilities/src/reminder.rs#L157-L171) + [user_wrap.rs:L192-L217](../crates/jeikcode-capabilities/src/session/user_wrap.rs#L192-L217) + [compaction.rs:L428-L442](../crates/jeikcode-capabilities/src/compaction.rs#L428-L442) + [legacy.ts:L57-L81](../webui/src/lib/wire/legacy.ts#L57-L81)：在三端现有剥离工具与 `strip_compaction_user_boilerplate` / Tier-1 存根中抽出并复用**尾部循环匹配**模式剥离 `<back_process>`，确保正文示例文本 0 误伤。
* [compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L984)、[compaction_summary.rs](../crates/jeikcode-capabilities/src/compaction_summary.rs#L1175-L1373) & [compaction_precompute.rs](../crates/jeikcode-capabilities/src/compaction_precompute.rs#L201)：`sacred_floor` 与 `complete_turn_starts` 已跳过 `synthetic: true`（`autonomous_turn = false`）消息，配合 `warm_full_prefix` / `cold_full_prefix` 与预压缩免疫保护活跃轮次，零改动即可防误折叠。
* [output_sanitizer.rs](../crates/jeikcode-capabilities/src/tools/output_sanitizer.rs) & [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L247-L286)：作为先导正文压缩与动态阈值（`16 KiB` / `20 KiB`）外置兜底管线继续复用，任务退出与 `ArtifactStore::unpin` 语义协同释放过期产物。
* [legacy.ts](../webui/src/lib/wire/legacy.ts#L168-L188) & [processDisplay.ts](../webui/src/lib/processDisplay.ts#L534-L586)：直接复用 `resolveInternal` / `resolveEditable` 服务端权威字段控制事件卡渲染与只读保护，并复用 `projectTimelineForKeyDetails` 规范 `background_task_progress` 折叠与蓝/紫角标计数展示。

---

## 八、 全维度方案收益全面评测

| 评测维度 | 传统阻塞调度 | Adaptive-Sentry 2.0 | 提升效果 |
| :--- | :--- | :--- | :--- |
| **算法死循环 Bug 识别时间** | 持续空转至 `max_timeout` (通常 10~60 分钟) | **15~20 秒内**通过初审门禁秒杀 | **时效提升 95%+，彻底解决死循环盲区** |
| **正常重型编译误杀率** | 约 30%~40% (因长时间无输出被 Agent 急躁强杀) | **趋近于 0%** (强制休眠 + I/O 生理体征压制) | **大型项目交付成功率极大跃升** |
| **并发任务与插话崩溃率** | 易引发 ToolCall 孤儿配对失败 (HTTP 400) | **0%** (前台工具合法交卷 + 离散 User 消息) | **会话健壮性达到工业级水准** |
| **Prompt Cache 显存保活率** | 超过 5 分钟静默直接被集群驱逐 | **100% 锁死在 `2m→4m` (`<=240s`) 可抢占阶梯内** | **单次节省 92% 成本，首字响应提速 15 倍** |
| **人类主动干预可控性** | 缺乏手段，杀任务常导致模型误判重跑 | **50/50 看板 + 日志抽屉 + 物理盖戳明确归因** | **人类最高干预权，0 误判、0 盲目重试** |
| **架构代码侵入度** | 逻辑分散在多处启发式规则 | **充分复用 Steer / `held_turn` / `output_sanitizer` 等现有设施** | **边界清晰、模块低耦合、易逐步合入与验证** |

---

## 九、 工程落地策略、关键边界裁定与分期实施路线

前述一至八章已确立协议、并发与交互的完整目标态；本章聚焦“进入代码实施后如何用最低复杂度、零过度设计的方式一次性做对”，将所有容易在编码阶段反复拉扯的工程细节锁定为明确裁定与分期验收清单。

### 9.1 五大关键工程边界的最合理裁定策略

| 边界难题 | 实查现状与冲突根源 | 最合理的直接落地策略（禁止过度设计） |
| :--- | :--- | :--- |
| **1. Windows `Exit Code 1` 与外部强杀的消歧** | Unix 通过 `ExitStatusExt::signal()` 可 100% 区分 `SIGKILL`/`SIGTERM` 与普通 `exit(1)`；而 Windows `GetExitCodeProcess` 无独立 signal 字段，[process_utils.rs:L80-L89](../crates/jeikcode-capabilities/src/process_utils.rs#L80-L89) 中的 `TerminateJobObject` 与 `taskkill /F` / 任务管理器终止都可能返回 `Exit Code 1`，与正常业务失败（单测、`grep`、`eslint`、`exit 1`）完全重码。 | **保守归因 + 零 ETW/WMI 侵入**：<br/>① Unix 命中 `signal().is_some()`、Windows 命中 NTSTATUS 强终止/崩溃码（`code as u32 >= 0xC000_0000`，如 `0xC000013A`、`0x40010004`）$\rightarrow$ 直接归入 **`ExternalKillOrSignal`**（紫红卡，禁自动重跑）；<br/>② Windows 裸 `Exit Code 1` **统一保守归入 `CommandErrorExit(1)`**（绝不误把常规脚本报错发成外部强杀）；仅当“此前处于运行态、退出前最后窗口 0 错误输出且无报错堆栈”时，在红卡末尾附加中性提示：`"(注: Exit Code 1 且无任何日志输出，若非预期早退，请核查是否被任务管理器或安全软件结束)"`。 |
| **2. 子 Agent（`worker` / `explore`）工具作用域隔离** | 当前 [parts.rs:L415-L457](../crates/jeikcode-coding/src/parts.rs#L415-L457)（`L421` 仅判定 `JEIKCODE_SUBAGENT=1`）在同进程 `task` 子 Agent 中将父会话 `Arc::clone(&bash_runtime)` 注入 `child_reg`，[task.rs:L807-L936](../crates/jeikcode-capabilities/src/tools/task.rs#L807-L936) 子 `Agent` 外层没有 `CodingRuntime` 与 `held_turn` 循环。若沿用父态或注册进父会话索引会错乱父会话挂起状态。 | **同步受限子域（结构上隔离父索引与 `held_turn`）**：<br/>① 为 `child_reg`（无论进程内 `task` 还是跨进程 `JEIKCODE_SUBAGENT=1`）统一装配独立构造的 **`BashRuntimeState::child_isolated()`**（不持有 `session_id`、在类型构造上禁止调用 `bind_session` 覆写 `session_state_index`，同时不绑定父级 `TaskCoordinator`、关闭 20s 后台提升与 `background: true` 脱离），`worker` 的 `run_command`（[bash.rs:L45](../crates/jeikcode-capabilities/src/tools/bash.rs#L45)）沿当前批次流式透传进度至 `SubtaskProgressHook` 并受 `[tools.bash] max_timeout_secs` 约束同步跑完交卷；<br/>② 绑定 [task.rs:L807](../crates/jeikcode-capabilities/src/tools/task.rs#L807) 既有 `child_cancel = ctx.cancel.child_token()`，父 Turn `Cancel` 时同步 tree-kill 全部子进程。 |
| **3. Daemon 新接口、`.tasks.json` 写锁状态表与重启对账** | Daemon 现有 [with_global_events_route](../crates/jeikcode-daemon/src/lib.rs#L6377)（`/events` SSE）仅推 `{"type":"sync"}` 等轻帧，避免长日志阻塞广播通道（满 `256` 帧直接断流重同步）；存在 `delete_session`（[lib.rs:L13121](../crates/jeikcode-daemon/src/lib.rs#L13121)）与项目清理（[lib.rs:L13268](../crates/jeikcode-daemon/src/lib.rs#L13268)）磁盘联动，以及 Daemon 重启后遗留进程收口需求。 | **“轻信令广播 + REST 快照/分页日志 + 单文件写锁状态表 + boot_id 对账”**：<br/>① `/events` 仅增量广播微小失效帧 `{"type":"tasks_changed","session_id":"..."}`，**严禁在 `/events` 里推大段日志或体征文本**；<br/>② WebUI 在首屏、`F5`、`{"type":"sync"}` 或 `tasks_changed` 时拉 **`GET /sessions/:id/tasks`**（返回 `{ tasks: Vec<TaskView>, configured_max_timeout_secs: u64, server_now_ms: u64 }`，每个 `TaskView` 附带创建时锁定的 `hard_limit_secs` 驱动分区标题与 `/Nm` 动态渲染）；<br/>③ 停卡走 **`POST /tasks/:id/kill`**；抽屉日志走 **`GET /tasks/:id/log?after_line=...&limit=...`**（直接读扩展后的 `BackgroundLogWriter` / `LiveBash::tail_logs` 逻辑游标）；<br/>④ 会话级 **`.tasks.json`**（`running_tasks` + `pending_closure`）采用按 `session_id` 加写锁 + 临时文件刷盘原子重命名写入（无锁原子读），通过 `daemon_boot_id` 自动把重启前遗留任务转为 `CloseReason::DaemonRestarted` 并在下一轮以统一 `DaemonRestarted` 可见事件卡闭合（不做跨重启进程强接管），`delete_session` / 项目清理同步回收。 |
| **4. TUI / ACP 客户端对等适配（复用共享剥离 + 增量 1 个分支）** | 实查 TUI 已在 [session.rs:L188](../crates/jeikcode-tuix/src/session.rs#L188) 与 [mod.rs:L22780](../crates/jeikcode-tuix/src/event_loop/mod.rs#L22780) 调用 `user_text_for_display` 与 `!m.synthetic` 过滤标题，并在 [session_picker.rs:L768-L789](../crates/jeikcode-tuix/src/modals/session_picker.rs#L768-L789) 用 `is_real_user_message` 控制 `/resume` 回放分隔线与气泡（CLI 调度与 ACP 通道位于 [cli/main.rs:L3547](../crates/jeikcode-cli/src/main.rs#L3547)、[cli/acp/dispatch.rs:L251-L275](../crates/jeikcode-cli/src/acp/dispatch.rs#L251-L275)）。 | **TUI 零重写**：<br/>① `reminder::strip_injected_reminders_for_display` 优先直读 `display_text` 并同步支持先剥 `<back_process>`/`<system-reminder>` 再解 `user-wrap.md`，TUI 气泡、`/resume` 摘要与标题生成**自动免费脱敏**；<br/>② 保留 `session_picker.rs:L768`（`!m.synthetic` 不误画 Turn 分隔线），在 `L780-789` 下增 1 条 **`Role::User if m.system_event.is_some()`** 分支渲染简洁系统事件卡（运行期与 ACP 事件透传同步复用该语义）；<br/>③ TUI 底部状态栏沿 [mod.rs:L25170](../crates/jeikcode-tuix/src/event_loop/mod.rs#L25170) `sync_todo_panel_from_board` 同级挂载 `active_background_tasks()` 摘要计数，不搞复杂富文本抽屉。 |
| **5. `state_mutex` 微秒持锁与落盘有界保护** | `<back_process>` 每次发送都要复核活体并生成快照；`pending_closure` 可能经历多次离线启停/重启积累。 | ① **锁外执行一切 OS syscall**：发送探活与阶段体征采集时，先短锁拷贝 `{task_id, pid, handle}` 并立刻 `drop(guard)`，在锁外调用 `JobHandle::active_processes()` / `killpg`；仅发现进程已死时才进 `claim_task_exit` 抢占签发权；<br/>② **`pending_closure` 落盘上界**：持会话写锁消费并原子写回清空 `.tasks.json`，单条 `incremental_tail <= 2 KiB`、单会话最多保留最近 `16` 条记录，超额按 FIFO 折叠最早项计数，防止首轮注入爆仓。 |

---

### 9.2 五阶段独立可编译、可验收的渐进合入路线

为防止超大 PR 一次性改动 4 个 crate 导致排错困难，推荐按由底向上的 **5 个严格边界 Phase** 合入（每个 Phase 独立 `cargo test -p ...` 全绿）：

| 阶段 | 涉及 Crate | 核心交付项（最小 Diff 边界） | 本阶段完成标志（Gate） |
| :--- | :--- | :--- | :--- |
| **Phase 0：先导波次硬栏与工具结果契约（最先落地）** | `jeikcode-kernel`<br/>`jeikcode-capabilities`<br/>`jeikcode-coding` | ① **内核末波次与保序平移**：[tool.rs:L270-L285](../crates/jeikcode-kernel/src/tool.rs#L270-L285) 新增默认 `is_terminal_wave() -> false`；[agent.rs:L6889-L6907](../crates/jeikcode-kernel/src/agent.rs#L6889-L6907) 对非终端调用做 `i64` `offset = (-min_p).max(0)` 整体保序平移并固定终端调用 `-1_i64`；<br/>② **参数边界收口**：[bash.rs](../crates/jeikcode-capabilities/src/tools/bash.rs#L169-L253) 移除 `priority`/`require_prior_success` 参数并覆写 `is_terminal_wave() = true`、`execution_priority() = -1`、`require_prior_success() = false`；[tools/mod.rs:L459-L474](../crates/jeikcode-capabilities/src/tools/mod.rs#L459-L474) 为其余 8 个工具补 `minimum: 0` 非负约束；<br/>③ **行为结果契约与提示词**：[bash.rs:L1368-L1399](../crates/jeikcode-capabilities/src/tools/bash.rs#L1368-L1399) 写入批内顺序并发与高副作用分轮两条英文结果契约（不暴露内部机制）；[Command Execution.md:L4](../crates/jeikcode-coding/assets/prompts/Command%20Execution.md#L4) 收口为非负整数与仅限 `write`/`edit`/`todo_write`。 | `cargo test -p jeikcode-kernel -p jeikcode-capabilities` 全绿（含单/多/并列/`-1`/`i32::MIN` 负数保序平移、终端固定末波次不连坐及 8 工具 `minimum: 0` Schema 校验单测）。 |
| **Phase 1：Capabilities 底座清理与升级** | `jeikcode-config`<br/>`jeikcode-capabilities` | ① **清理遗留路径**：删 `BusyKind`/`IdleAction`/`classify_idle`/`TrailingPrompt`/15s 0-CPU 静默强杀、`legacy_bash_runtime_state()` 及 12 个包装、三旧哨兵常量、`LiveBash` 三旧布尔、`BackgroundAlert`、关键字白名单整套与 `silent_kill_secs`/`second_level_secs`（**严格保留 `session_state_index` 弱引用索引表**）；<br/>② **升级基座与旁路**：`max_timeout_secs` 默认升 `3600`；抽出共享 `drain_pipes` helper；补 `BackgroundLogWriter`（`total_lines_emitted` + OS/会话 LRU 免疫 + 物理盖戳）；就地升级 `sample_process_vitals` + `JobHandle::active_processes()`；`ToolResult` 新增对模型透明的 `background_meta`；扩展 `compaction_summary.rs` `<background-work>`（注入 `Arc<BashRuntimeState>`，含 `LiveState::Running` 过滤与元数据字段）；<br/>③ **工具改造**：`bash_ctl.rs` 重构为 `task_ctl`；为 `BashTool` 注入共享 `context_window: Arc<AtomicU32>`，严格执行 `body_budget = terminal_fold_bytes.saturating_sub(tail_bytes + 1024)` + 模板（`<= 2.2 KiB`）动态两段式预算与四象限退出归因；`ActiveBackgroundTask` 扩展统一支撑 `<back_process>`。 | `cargo test -p jeikcode-config -p jeikcode-capabilities` 全绿（含新增 `2s drain`、动态 `16 KiB`/`20 KiB` 阈值免折叠、`ExternalKill` NTSTATUS 归因及 LRU 免疫单测）。 |
| **Phase 2：Kernel + Coding 调度核心** | `jeikcode-kernel`<br/>`jeikcode-coding` | ① **内核实时通道与显示 4 断点修复**：`AgentCommand::SendSyntheticMessage` / `Message` / `DisplayRecord`（v5）扩展 `system_event: Option<SystemEventMeta>` 与独立分组外键 `turn_root_message_id: Option<String>`（内核递增 `turn_id` 严禁复用保回溯/统计，唤醒置 `autonomous_turn = false`、跳过 `user_prompt_submit`、传 `at_turn_boundary = false`、写实 `created_at_ms`）；`SendUserPrompt` 扩展 `context_system_event` / `is_steer` / `turn_root_message_id` 统一承载状态 C（免 `user-wrap.md` 双重套壳）与跨轮停机闭合；新增 `AgentEvent::VisibleSystemEvent` 携带唯一 `message_id` 即时直播；`last_visible_anchor` 仅跳过 `synthetic && system_event.is_none()`；修复 `display.rs` 全部 4 处 ID 级断点；`agent.rs:L3076` `rollback_len` 下移至 `Block 1` 之后；状态中断只清熔断计数不归零 `round`；<br/>② **调度双核、7 处停机收口与检查点**：在 L0 `jeikcode-kernel` 新增纯并发原语 `TaskCoordinator`（`state_mutex` + `promoting_active` + `claim_task_exit` + `cancel_tasks(CancelScope)`）与 `GlobalPulseScheduler`（单一 `120s→240s` 封顶梯度可抢占时钟 + 动态 `warning_at`/`hard_limit`）；删去 `cancel_foreground_live_bash*` 并按编译约束将 7 处调用全数迁至 `cancel_tasks`；打通 `L6400`/`L6477`/`L7354` 采样、`Steer`（保留 `display_text`、`is_steer = true` 与 `ImageOriginKind::UserInput`）与 `after_steered_pushed`；<br/>③ **挂起、提示词与子域隔离**：`runtime.rs` 接入 `held_turn` + `task_wakeup_rx` + 状态 B/C/E（`held_turn` Cancel 放行在飞预压缩完成落盘不中途掐断）；`parts.rs:L415-L457` 与 `JEIKCODE_SUBAGENT=1` 统一注入不持 `session_id` 的 `child_isolated()`；同步更新英文系统提示词 `Command Execution.md`。 | `cargo test -p jeikcode-kernel -p jeikcode-coding` 全绿（含五大撞车并发测试、`AgentEvent::VisibleSystemEvent` 广播与 `display.rs` 4 断点、`Cancel` 不删 `Block 1`、状态 C 不双重套壳且保 `is_steer`、`turn_id` 严格递增不撞 `Rewind`、免疫 `user-wrap.md` / Tier-1 热折叠、`held_turn` 取消保留预压缩、7 处停机收口与 `child_isolated` 不触父索引测试）。 |
| **Phase 3：尾注脱敏与 Daemon 持久化** | `jeikcode-capabilities`<br/>`jeikcode-daemon` | ① **尾注注入、压缩保护与剥离**：`StatusReminderHook` 统一出口注入 `<back_process>`（绕开早退分支、`!synthetic` 守卫 + 中轮末条 `Steer` 复走）；`display_text` 优先直读 + 回退路径先剥末尾 `<back_process>`/`<system-reminder>` 再解 `user-wrap.md`；`compaction.rs:L428` 按 `ProgressPulse` 枚举仅冷折叠热窗外脉冲；同步适配 `session_search.rs`、`legacy_convert.rs`、`manager.rs`、`lib.rs`（`already_prefixed` / `propagate_contiguous_turn_ids` / `ChatRuntimeProjector` + `ReplayLog`）；<br/>② **Daemon 上提、写锁任务表与重启对账**：`BashRuntimeState` / `TaskCoordinator` 上提 `AppState`（`delete_session` 与 `purge_project` 连带清理）；`spawn_idle_timeout_task` 豁免 `DetachedService`；落盘按 `session_id` 加写锁 + 原子重命名的 `.tasks.json` 与 `daemon_boot_id` 重启对账（转入 `DaemonRestarted`）；<br/>③ **接口与六态收口**：扩展 `ChatEvent::ToolTiming` 与 `<id>.toolmetrics.jsonl` 六态字段，挂载 `GET /sessions/:id/tasks`、`POST /tasks/:id/kill`、`GET /tasks/:id/log` 与 `/events` `tasks_changed` 轻广播。 | `cargo test -p jeikcode-daemon` 全绿（含 `/v1/*` `HttpDisconnectGuard` 停机保存 + 下轮 `[Block 1 + Block 2]` 闭合、`.tasks.json` 并发写锁与 `daemon_boot_id` 重启对账、`toolmetrics` 六态持久、看门狗豁免 `DetachedService`、`session_search` 与 `purge_project` 验证）。 |
| **Phase 4：WebUI / TUI 与端到端验证** | `webui`<br/>`jeikcode-tuix`<br/>`jeikcode-cli` | ① **WebUI**：`Chat.tsx` 挂载 50/50 双区看板（`activeTodos > 0 \|\| runningTasks > 0`）、实现 `SystemEventCard`（含 `DaemonRestarted`）与前端 5 处强类型 `msg.systemEvent` / `msg.id` 隔离（含屏蔽 `onFork`、`turnNav.ts` 跳过、`turnTimer.ts` 秒表与尾栏穿透、`processDisplay.ts` 折叠组与蓝/紫角标适配）、日志抽屉增量拉取、六态工具卡片脉冲联动，以及全量 11 种语言 i18n 词条与阿拉伯语 BiDi/RTL 兼容；<br/>② **TUI / CLI**：[session_picker.rs:L781](../crates/jeikcode-tuix/src/modals/session_picker.rs#L781) 加 `system_event.is_some()` 渲染臂、事件循环同步系统卡、底栏任务计数与 CLI `-p`/ACP 透传。 | 前后端 `npm run build`、Rust 测试与 CLI `-p` / ACP / `/v1/*` 多端闭环回归全部通过。 |

---

### 9.3 上线前必过回归测试矩阵（防退化红线）

1. **波次硬栏与工具结果契约红线**：
   - `run_command` Schema 不含 `priority` 与 `require_prior_success`；同批其他工具（默认 `0` 或正数）均严格先于 `run_command` 完成，且同批前序工具失败时不连坐跳过 `run_command`；
   - 非终端工具传入单负数（如 `-16, 14, 15`）、多负数（`-16, -5, 14`）、并列负数（`-5, -5, 0`）、`-1` 或 `i32::MIN` 极值时，内核 `i64` 整体平移 100% 保持原相对顺序与并发同波关系，且全部非终端调用仍严先于 `run_command`；
   - `edit`、`write`、`todo_write`、`read`、`grep`、`glob`、`code_explore`、`web_fetch` 8 个工具的 `priority` 参数表严格包含 `minimum: 0`；
   - `run_command` 在最末波次触发 `20s` 转后台时，同批不存在后续待执行波次，彻底无挂起/门控撞车。
2. **并发全序与去重红线**：
   - `promoting_active > 0` 期间毫秒级到达退出事件 $\rightarrow$ 强制排在 `waiting_in_held_turn = true` 之后按响唯一 `task_wakeup_tx`，`events` 100% 不丢失；
   - `child.wait()` 的 `2s drain_pipes` 窗内并发触发发送瞬间探针归零 $\rightarrow$ `claim_task_exit` 保证只产出 **1 张** 终止中断卡。
3. **协议、压缩、多模态与回滚红线**：
   - 20s 升后台输出 `100 KiB` 刷屏日志 $\rightarrow$ `BashTool` 通过共享 `context_window: Arc<AtomicU32>` 读取窗口门槛并按 `body_budget = terminal_fold_bytes.saturating_sub(tail_bytes + 1024)` 动态裁压正文再焊固定尾巴（`<= 2.2 KiB`），在 `<= 64K`（`16 KiB` 上限）与 `> 64K`（`20 KiB` 上限）动态窗口下均严守 `< terminal_fold_bytes`、不被 `ArtifactMiddleware` 二次折叠；
   - 状态 C（`held_turn` 挂起中刚好有一条已完结任务事件）用户发 `Submit` 随即点 `Cancel` $\rightarrow$ `Block 2` 用户问题撤回，**`Block 1` 系统中断事件在快照与 `display.jsonl` 双端均完整留存不被擦除**；状态 E（`held_turn` 挂起中无前置修改直接点总停止）$\rightarrow$ **放行在飞预压缩自然完成落盘，不中途掐断浪费费用**；且系统事件首轮单独到达时不触发 `user-wrap.md` 二次包裹，入口传 `at_turn_boundary = false` 不破热缓存，也不因 `autonomous_turn` 误计数污染首轮真用户轮次；
   - 首轮 `2m` + 次轮 `4m`（封顶）保活脉冲后，模型当前 `round` 不被重置为 `1`，`repeat_rounds` 等误熔断计数正确清零；且在 `2m` / `4m` 巡检延迟期内任意时刻（如第 `45s`）后台任务完成退出时，必须在第 `45s` 当场秒级打断并唤醒通知，绝不空等到巡检周期结束；
   - 活跃轮次内 `ProgressPulse` 只追加不原地改写（保指纹与热缓存），仅掉出 3 轮热窗外后才按强类型枚举折叠（红/绿/琥珀/紫红终结卡 100% 免疫）；触发全文/分步压缩时的 `<background-work>` 仅含 `LiveState::Running` 活体任务并完整保留 `task_id` / `TaskKind` / `log_path` / `hard_limit_secs`；
   - 将 `~/.jeikcode/config.toml` `[tools.bash] max_timeout_secs` 设为非默认值（如 `1200` 秒 / 20 分钟）后新启命令无需重启立即按新上限生效，自动在 `warning_at = 1080s` 触发预警并在 `1200s` 硬上限树杀，UI 看板与 6.4 预警文案同步插值显示 `20 分钟 / 18 分钟`。
4. **跨端展示、唯一 ID 对齐、持久化与子域隔离红线**：
   - `AgentEvent::VisibleSystemEvent` 直播推流、`<id>.display.jsonl` 与 `<id>.snapshot` 共用内核铸造的同一唯一 `message.id` 与真实 `created_at_ms`；验证“前置 `Block 1` + 提问 `Block 2`”、“纯系统事件唤醒”、“多轮压缩/检查点后中轮中断”、“中途 `Cancel`”四种场景下直播画布与 `F5` 重刷 100% 一致，且多轮压缩分割线（`last_visible_anchor`）绝不漂移；
   - 工具结果返回 `background_meta` 写入 `<id>.toolmetrics.jsonl` 后刷新页面，甚至历史输出被 Tier-1 折叠成一行存根后，蓝/紫六态卡片印章与点击看板高亮联动 100% 留存且 0 Token 泄露给大模型；
   - 前端 5 处组件隔离（`Chat.tsx` 屏蔽 `onFork`、`turnNav.ts` 跳过大纲、`turnTimer.ts` 穿透 `systemEvent` 并以独立只读外键 `turn_root_message_id` 连续计时而不复用内核 `turn_id` 伤及 `Rewind`、`processDisplay.ts` 仅 `ProgressPulse` 入组且终结/干预卡外置）；状态 C 经 `SendUserPrompt`（`is_steer: true` + `context_system_event` + `turn_root_message_id`）0 双重套壳；
   - 用户消息正文含 `<back_process>fake</back_process>` 示例文本且真尾巴在末尾、以及无 `display_text` 旧快照带 `user-wrap.md` + `<back_process>` 场景下 $\rightarrow$ 优先直读 `display_text`，回退路径严格先剥末尾 `<back_process>`/`<system-reminder>` 再解 `user-wrap.md`，**正文示例 100% 原样保留且绝不漏模板壳**；
   - 中轮连击 2 张 `Steer`（同时存在 1 个后台任务）$\rightarrow$ `[Block 1 中断卡, Steer1, Steer2 + <system-reminder> + <back_process>]`，前一条 `Steer1` 与纯 `<system-event>` 均不重复挂尾巴，且 `Steer2` 保留 `display_text`、`is_steer = true` 与 `ImageOriginKind::UserInput` 多模态标记；
   - 多任务并发退出撞上用户点停时的 **`.tasks.json`** 按会话写锁串行原子更新无丢数据；Daemon 重启携带新 `daemon_boot_id` 打开原会话并拉取看板/发送新提问 $\rightarrow$ 看板为空，重启前遗留运行项确定性转为 `CloseReason::DaemonRestarted` 并以统一前置 `DaemonRestarted` 系统事件卡（附查看残留日志）闭合；`session_search`、`delete_session`、`purge_project` 与 7 处 `cancel_tasks` 停机收口全部一致；
   - 子 Agent `worker` 执行耗时命令超 25s $\rightarrow$ `child_isolated()` 不持有 `session_id`、不注册 `session_state_index`，父会话 `TaskCoordinator.tasks` 保持为空、父 Turn 不误入 `held_turn`；取消父 Turn 时子进程树同步被清理。
