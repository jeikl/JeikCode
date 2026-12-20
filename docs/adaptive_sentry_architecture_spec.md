# Adaptive-Sentry 2.0：Coding Agent 长程调度、后台任务与 Dock 架构规范

> 本文档与当前代码实现对齐，描述工具波次调度、Bash/PTY 生命周期、`TaskCoordinator`、`held_turn`、系统事件协议、Daemon 持久化与 WebUI/TUI 表现。模型侧提示词与工具报文使用英文；WebUI/TUI 人类可见文案覆盖全部支持语言（`en`、`vi`、`zh`、`zh-TW`、`ja`、`ko`、`ru`、`fr`、`es`、`de`、`ar`）。

---

## 1. 分层与职责

```text
CLI / TUI / daemon / WebUI / ACP
                 │
                 ▼
      CodingRuntimeHandle / CodingRuntime
                 │
                 ▼
         jeikcode-kernel (Agent / TaskCoordinator)
                 │
                 ▼
      jeikcode-capabilities (Bash / PTY / 工具 / Session)
```

- **`jeikcode-kernel`**：工具波次与并发仲裁、`TaskCoordinator`、系统事件模型、中断邮箱、`held_turn`。
- **`jeikcode-capabilities`**：Bash 与 PTY 进程生命周期、后台日志、任务账本、`wait` / `task_ctl`、提醒注入与压缩辅助。
- **`jeikcode-coding`**：`CodingRuntime`、scheduler、`held_turn` 挂起/唤醒、steer、系统事件投影。
- **`jeikcode-daemon`**：会话运行态、任务 API、`.tasks.json` 持久化与重启对账、兼容 `/v1/*` 接口。
- **`webui` / `jeikcode-tuix`**：底部 Dock、任务看板、任务日志抽屉、系统事件卡、任务交互弹窗。

---

## 2. 工具批次调度

### 2.1 Tool trait 调度钩子

`crates/jeikcode-kernel/src/tool.rs`：

| 方法 | 含义 |
|---|---|
| `execution_priority(args) -> i32` | 同批波次优先级，越大越先执行；支持 `priority` 的工具覆写并始终返回非负值（默认 `0`），不支持调度参数的工具默认 `-1` |
| `require_prior_success(args) -> bool` | 更高优先级波次失败时是否跳过本调用，默认 `false` |
| `is_terminal_wave(args) -> bool` | 是否固定落入整批最末波次，默认 `false` |
| `parallel_safe(args) -> bool` | 是否可与同波其他工具并发（只读工具为 `true`，写工具走写锁屏障） |

### 2.2 对外参数边界

- 带 `priority` 参数的 3 个工具：`edit`、`write`、`todo_write`。
  - 带门控写工具：`edit`、`write`（同时暴露 `require_prior_success`）。
  - 更新清单工具：`todo_write`（仅 `priority`，不暴露 `require_prior_success`）。
- 以上工具的 `priority` Schema 统一为：
  - `type: "integer"`、`minimum: 0`、`default: 0`；
  - 数值越大越先执行，模型传入负数时解析层夹紧为 `0`（支持 `priority` 的工具始终为非负值）。
- `require_prior_success` 仅在 `edit`、`write` 暴露。
- 只读/探索工具（`read`、`grep`、`glob`，以及启用对应 feature 时的 `code_explore`、`web_fetch`）不暴露 `priority` 与 `require_prior_success`，沿用默认优先级 `-1`。
- `run_command` 与 `wait`：
  - `run_command` 和 `wait` 覆写 `is_terminal_wave() == true`；
  - `run_command` 覆写 `execution_priority() == -1`、`require_prior_success() == false`；
  - 两者 Schema 均不含 `priority` 与 `require_prior_success`。
- 其他工具（MCP、子代理、历史检索、用户提问等）不暴露调度参数，沿用默认优先级 `-1`。
- 同批只有不支持调度的工具时，内核平移后它们同为有效优先级 `0` 并同波并发；同批混有支持 `priority` 的调用（`≥ 0`）时，后者平移后恒大于不支持工具（`-1 → 0`），先于其执行。

### 2.3 内核波次硬栏

`crates/jeikcode-kernel/src/agent.rs`：

1. 分类阶段收集每个调用：
   - `terminal wave` 的优先级固定为 `-1_i64`，`require_prior_success` 固定 `false`；
   - 非终端调用取工具提供的 `priority`。
2. 扫描同批所有非终端调用的最小原始优先级 `min_p`：
   - 若 `min_p < 0`，计算 `offset = -min_p`（使用 `i64`，避免 `i32::MIN` 取反溢出）；
   - 非终端调用的有效优先级为 `i64(raw_priority) + offset`，恒 `>= 0`；
   - 不支持调度参数的工具原始优先级为 `-1`：同批出现时 `offset = 1`，支持 `priority` 的调用（`0 → 1`）排在不支持工具（`-1 → 0`）之前；同批全为不支持工具时全部平移为 `0`，同波并发；
   - 终端调用固定 `-1_i64`，始终严格排在所有非终端调用之后。
3. 以 `BTreeMap<Reverse<i64>, Vec<usize>>` 分波，高优先级波次先执行；同波内按 `parallel_safe` 共享读锁或独占写锁并发执行，并发上限受 `JEIKCODE_MAX_PARALLEL_TOOLS`（默认 16）限制。
4. 后续波次中 `require_prior_success == true` 的调用在前序更高优先级波次失败时被跳过；同波内失败不连坐。
5. `run_command` / `wait` 固定在整批最后执行，因此同批不存在等待它们结果的下级波次，前台工具转后台与批次波次互不阻塞。

---

## 3. Bash 运行模型

实现：`crates/jeikcode-capabilities/src/tools/bash.rs`、`bash_runtime.rs`、`bash_log.rs`。

### 3.1 `run_mode` 与参数

`run_mode` 是唯一的执行生命周期枚举：

| 值 | 语义 |
|---|---|
| `one_shot`（默认） | 普通前台命令；到达前台提升阈值后自动升级为 `PromotedForeground` |
| `service` | 显式常驻后台服务（`DetachedService`），无自动前台提升 |
| `handoff` | 非 PTY 的用户手动交互/授权程序（`UserHandoff`） |
| `pty` | 持久 PTY 交互终端，复用 `DetachedService` 看板类别并携带 `pty=true` |

兼容解析：

- 隐藏字段 `background: true` 旧入参映射为 `service`；
- 隐藏字段 `pty: true` 旧入参：
  - `service + pty=true` → `pty`（初始 `agent` 接管）；
  - `handoff + pty=true` → `pty`（初始 `user` 接管）；
  - `one_shot`/其他与 `pty=true` → `pty`；
- 公开 Schema 不再包含 `background` / `pty` 布尔参数，只用 `run_mode`。

其他参数：

- `shell`：`default`（POSIX bash / Git Bash）、`powershell`（Windows 原生 PowerShell）、`cmd`（仅 Windows）。
- `settle_secs`：`service` / `handoff` / `pty` 的启动观察窗口，默认 `3` 秒。
- Bash 工具不暴露单次调用 `timeout` 参数，硬上限来自 `[tools.bash] max_timeout_secs`。

### 3.2 配置默认值

`crates/jeikcode-config/src/config/mod.rs`：

```toml
[tools.bash]
max_timeout_secs = 3600
wakeup_ladder_secs = [60, 120, 240]
pty_pulse_interval_secs = 30
```

- `wakeup_ladder_secs`：`[前台转后台阈值, 首次保活巡检间隔, 后续巡检封顶间隔]`；归一化到 `1..=270` 并强制非递减 `s1 <= s2 <= s3`。
- `pty_pulse_interval_secs`：agent-owned PTY 基础巡视间隔，范围 `5..=240`，默认 `30` 秒。
- `max_timeout_secs`：命令硬进程上限，默认 `3600` 秒；看板胶囊、任务文本与预警按实际 `hard_limit_secs` 动态插值。

### 3.3 前台执行与提升

`one_shot` 前台流程：

1. 默认使用 Git Bash / bash（Windows 自动探测 Git Bash/WSL 排除项），失败场景回退 `cmd.exe`；支持 bash 语义；`powershell`/`cmd` 由 `shell` 显式选择。
2. 前台运行期间只做内存管道捕获与实时进度转发；到达 `wakeup_ladder_secs[0]`（默认 60 秒）仍存活时自动提升为 `PromotedForeground`。
3. 提升/显式后台启动时懒创建日志文件（`BackgroundLogWriter`），记录：
   - 逻辑行游标 `total_lines_emitted` / `last_reported_line`；
   - 内存环形尾缓冲与磁盘增量日志；
   - 日志 LRU 清理豁免运行态/会话相关任务。
4. 返回文本按当前模型上下文窗口动态计算正文预算：
   - `terminal_fold_bytes` 来自 `adaptive_tool_output_budgets(context_window)`（小窗口 `16 KiB`、大窗口 `20 KiB`）；
   - 先做输出净化与折叠，再按头/尾片段裁剪，保证总长不超过预算；完整日志保留在 Log Path。
5. `child.wait()` 或取消后统一执行 2 秒超时 `drain_pipes` 与 UTF-8 解码尾刷，避免丢尾输出。

### 3.4 退出归因

`bash_runtime.rs::classify_task_exit_parts` 统一分类：

- 正常退出（`Exit 0`）
- 命令错误退出（非零）
- 用户/Agent 主动停止（`StopOrigin::User` / `Agent`）
- 硬超时（`HardTimeout`）
- 外部强杀/信号（Unix signal，或 Windows NTSTATUS `>= 0xC0000000`、`0x4001_0004` 等）
- PTY/后台自然退出或终止时输出结构化 `TaskExitReason` 与退出码/信号。

### 3.5 后台任务种类与巡检

| 类型 | 前台提升 | 周期脉冲 | 硬超时 | 备注 |
|---|---:|---:|---:|---|
| `PromotedForeground` | 是 | `wakeup_ladder[1] -> [2]`（默认 120→240s 封顶） | 是 | 属于当前 Turn 承诺；用户停止/取消不杀后台任务 |
| `DetachedService` | `run_mode=service` | 否 | 否 | 常驻服务；会话删除/全局清理/单任务 kill 才终止 |
| `UserHandoff` | `run_mode=handoff` | 否 | 否 | 非 PTY 用户交互程序，事件驱动；用户手动操作 |
| PTY（`pty=true`，`run_mode=pty`） | 否 | agent-owned 时每任务自适应巡视 | 否 | 持久终端，支持 Agent/用户输入归属切换 |

### 3.6 Windows 进程树与清理

`crates/jeikcode-capabilities/src/process_utils.rs`：

- 后台 Bash/PTY 子进程启动时挂入 Windows Job Object，带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 与 `BELOW_NORMAL_PRIORITY_CLASS`。
- 正常前台退出时，`terminate_background_helpers()` 仅清理 `vctip.exe` / `mspdbsrv.exe` 等构建辅助进程；只要 Job 内仍有真实 workload 后代，就保留 `conhost.exe` / `OpenConsole.exe`，避免拆掉其他控制台子进程的隐藏控制台。
- 取消/超时/单任务停止统一经 `kill_windows_tree_ref`：
  1. 先枚举并终止非根、非 console-host 的后代，等待退出；
  2. 再终止根 shell（或直接子进程）；
  3. 最后调用内核级 `TerminateJobObject(job, 1)` 收口，并保留 Job 句柄关闭时的 kernel kill-on-close 兜底。
- 该顺序避免 Bash 先退出导致隐藏控制台销毁，从而让仍在启动的 PowerShell 触发 `ConsoleControl` Win32Exception / `0xc0000142` 弹窗。
- Unix 侧使用进程组（`setsid` / `killpg`）、`nice +10` 与 Linux `ioprio_set` 降级 I/O。

---

## 4. TaskCoordinator 与脉冲调度

实现：`crates/jeikcode-kernel/src/task_coordinator.rs`、`crates/jeikcode-coding/src/runtime.rs`。

### 4.1 单一协调器状态

`TaskCoordinator` 用一个 `std::sync::Mutex<CoordState>` 管理：

- `tasks: HashMap<TaskId, TrackedTaskEntry>`：活跃后台任务账本（`kind`、`pty`、`state: Running | DrainingExit`、命令、PID、日志、硬上限、开始时间、kill/early_promote 令牌等）。
- `events: Vec<InterruptEvent>`：尚未交付的中断邮箱。
- `waiting_in_held_turn` 与 `held_epoch`：当前是否处于休眠挂起态及代际。
- `promoting_active` 优先门闸：进入/离开提升与 held 状态变更时短暂举手，保证退出事件不丢。
- 普通前台梯度巡检时钟：`pulse_ladder_secs`、`pulse_step_secs`、`last_api_activity_at`。
- PTY 每任务巡检状态：`pty_pulses: HashMap<TaskId, PtyPulseState>`（当前间隔、下次到期、输入归属、暂停剩余时间）与 `pty_pulse_base_interval_secs`。
- 通知通道 `scheduler_notify` 与跨层唤醒门铃 `task_wakeup_tx/rx`。

任务退出状态通过 `LiveState::Running → DrainingExit` 单发认领（`claim_task_exit`），确保同一任务只产生一张终止事件。

### 4.2 普通保活脉冲（PromotedForeground）

- 仅在存在 `PromotedForeground` 任务时启用。
- 步长：
  - 首个任务注册时从 `wakeup_ladder[1]`（默认 120s）开始；
  - 一次实际 API 活动后重新按当前步长推进；
  - 普通巡检事件发出后步长升至 `wakeup_ladder[2]`（默认 240s，封顶）；
  - 所有 regular pulse 任务清空后恢复为 `wakeup_ladder[1]`。
- 延迟窗口内任意任务完成/失败/被强杀或新中断到达时，立即打断等待并投递事件，不等满巡检周期。
- 硬超时前约 120 秒通过 `HardTimeoutWarning` 事件预警；到达 `max_timeout_secs` 后终止进程树并产生 `HardTimeout` 事件。

### 4.3 PTY 每任务自适应巡视

每个 PTY 任务独立维护 `PtyPulseState`：

```text
base = config.tools.bash.pty_pulse_interval_secs (默认 30s，范围 5..=240)
current_interval_secs = 当前生效间隔
next_pulse_at = 下次周期巡视时间
user_owned = 是否用户接管
paused_remaining = 用户接管暂停时保存的剩余时间
```

规则：

1. **初始状态**
   - 新 PTY 注册时 `current_interval_secs = base`、`next_pulse_at = now + base`；
   - 旧 `UserHandoff + pty` 初始为 `user_owned=true`，`paused_remaining = base`。

2. **agent-owned 周期脉冲**
   - 每经过 `current_interval_secs` 触发一次 `ProgressPulse`；
   - 采样结果 `had_delta=false`（无输出/输入增量）时：
     - `current_interval_secs = min(current + base, 240)`；
     - `next_pulse_at = now + current_interval_secs`；
   - `had_delta=true` 时重置为 `base` 并延后一个 `base`；
   - 空闲/无变化序列按基础步长递增，最终封顶 240 秒。

3. **真实活动重置**
   - 实际 PTY 输入/输出变化触发 `note_pty_activity(task_id)`：
     - `current_interval_secs = base`；
     - agent-owned：`next_pulse_at = now + base`；
     - user-owned：`paused_remaining = base`（交还后按 base 重新起算）。

4. **用户接管暂停与恢复**
   - `set_pty_input_owner(task_id, true)`：
     - 保存 `paused_remaining = next_pulse_at - now`；
     - 置 `user_owned=true`，不产生周期脉冲；
   - `set_pty_input_owner(task_id, false)`：
     - 取出 `paused_remaining`（缺省用 `min(current, base)`）；
     - `next_pulse_at = now + remaining`，恢复周期巡视；
   - 空接管/交还、`wait` 调用、仅切换 ownership 本身都不重置退避间隔。

5. **配置热更新**
   - `set_pty_pulse_interval_secs` 将基础间隔钳位到 `5..=240`，并重置所有 PTY 的 `current_interval_secs` 与下一次到期时间（保持 user-owned 暂停状态）。

6. **触发范围与代际**
   - 周期脉冲仅在 `held_turn` 休眠期间由 runtime scheduler 采样并投递；
   - 处于 `user_owned`、或会话不在 held turn/活跃轮次时不会凭空唤醒；
   - 每次投递携带 `held_epoch` 代际校验，过期脉冲丢弃；
   - 任务登记/终端事件/取消清理都会同步移除 `pty_pulses` 条目；
   - 未在 held 窗口到期的 PTY 脉冲可在下一次用户回合开始时按已到期状态补采（事件中的 `duration_secs` 使用实际 elapsed）。

### 4.4 `held_turn`

- 触发点：模型正常停止输出工具（`StopReason::Stopped`）时，若存在：
  - 运行中的 waitable 任务（`PromotedForeground` / `UserHandoff` / PTY）；或
  - 邮箱中存在待交付中断事件；
  内核/运行时尝试进入 held turn，不发出最终 `TurnFinished`。
- 进入后：
  - `waiting_in_held_turn=true`，`held_epoch` 推进；
  - `TurnSleepChanged { sleeping: true }` 通知前端显示“休眠中”；
  - PTY/普通脉冲调度器开始按到期时间等待；
  - 任务完成、强制终止、`TaskUpdate` 或用户输入到达时通过 `task_wakeup_rx` 唤醒；
  - 唤醒时通过 `clear_held_turn_and_drain()` 取走中断事件，组装 `SendSyntheticMessage` 或新用户回合继续。
- 用户显式停止/取消：
  - `clear_held_turn_and_discard_pulses()` 解除 held 并丢弃无消费价值的 `ProgressPulse`；
  - 已提升后台、`DetachedService`、PTY 进程与 PTY 输入归属不会被 Turn 级取消清除；
  - 下一次 held 进入/新轮次时继续调度；层内 `held_turn` 休眠标志通过 `CodingRuntimeHandle::is_held_turn_sleeping()` 暴露给 Daemon。

### 4.5 中断事件与系统事件类型

`SystemEventKind`：

| 值 | Wire type | Priority | 语义 |
|---|---|---|---|
| `TaskCompleted` | `background_tasks_interrupt` | `immediate` | 后台任务成功退出 |
| `TaskFailed` | `background_tasks_interrupt` | `immediate` | 后台任务非零退出 |
| `UserTerminated` | `background_tasks_interrupt` | `immediate` | 用户手动终止 |
| `ExternalKilled` | `background_tasks_interrupt` | `immediate` | 外部强杀/信号 |
| `HardTimeout` | `background_tasks_interrupt` | `immediate` | 达到硬上限终止 |
| `HardTimeoutWarning` | `hard_timeout_warning` | `urgent` | 硬上限前约 120s 预警 |
| `DaemonRestarted` | `background_tasks_interrupt` | `immediate` | 重启对账遗留任务闭合 |
| `ProgressPulse` | `background_task_progress` | `normal` | 阶段/周期巡检脉冲 |
| `TaskUpdate` | `background_task_update` | `normal` | 事件驱动的中间更新（PTY 用户输入/输出状态变化） |

- 同类事件按语义合并进同一张系统事件卡，异类事件保持独立卡。
- 每个事件可携带多个 `SystemEventTaskRef`（任务 ID、kind、command、pty、exit_code、duration_secs、log_path、error_snippet、progress_summary、owner/input_owner、reason_code/reason_detail）。
- `TaskCoordinator::format_interrupt_messages` 生成带 `<system-event type=... priority=...>` 的结构化消息与强类型 `SystemEventMeta`；任务标题/命令/摘要统一由事件元数据驱动。

---

## 5. 停止、抢占与作用域策略

### 5.1 CancelScope

`TaskCoordinator::cancel_tasks(scope)` 支持：

| Scope | 行为 |
|---|---|
| `TurnForegroundOnly` | 仅停止当前 Turn 的前台工具执行（未提升的前台命令由该工具调用的取消/等待路径清理）；**不停止协调器已登记的 `PromotedForeground`、`DetachedService` 与 PTY 任务** |
| `AllSessionTasks` | 会话删除、项目清理、全局关闭：取消并清理所有任务（含 DetachedService/PTY） |
| `SingleTask(task_id)` | UI 卡片杀停或 `task_ctl(action="kill")`：只停止指定任务 |

所有取消通过 `CancellationToken` 唤醒对应工具等待分支，再由 `kill_windows_tree_ref` / Unix 进程组 kill 清理进程树；协调器锁内只做内存标记，不跨 `.await` 持锁。

### 5.2 停止策略与 PTY

- Turn 级停止/抢占：
  - 停止当前 Turn 与 held turn（丢弃巡检脉冲）；
  - 保留已提升前台/常驻服务/PTY 进程；
  - **不改变 PTY 输入归属**（`agent` 仍为 agent，`user` 仍为 user）；
  - PTY 周期巡视随 held turn 暂停，下一次进入 held/新回合后恢复。
- 单 PTY 停止：
  - `task_ctl(action="kill", task_id=...)` 或任务卡片直接点击停止；
  - 对 PTY 所有 ownership（agent/user/handoff）均允许 kill；
  - 清理 PTY session 注册表、日志/任务状态，发出终止事件并唤醒 held turn。
- 会话级清理：
  - 删除会话 / purge / daemon 关闭使用 `AllSessionTasks` / 会话任务清理路径，终止全部任务并清理 PTY 注册表。
- 连接/清理豁免：
  - compat HTTP 断连 `HttpDisconnectGuard` 在 `held_turn` 休眠时跳过自动停止，只解除观察连接；
  - runtime idle TTL 在 `is_held_turn_sleeping()` 或仍有活跃后台任务时跳过释放；
  - WebUI SSE/WS 断连、页面刷新、标签切换不取消 held turn，也不杀 PTY。
- 用户手动停止（chat `/chat/stop`）与卡片停止区分：
  - chat 停止走 Turn 级停止，保留后台；
  - 卡片停止走 `SingleTask`，立即杀对应任务。

---

## 6. PTY 交互模型

实现：`crates/jeikcode-capabilities/src/tools/bash.rs`（PTY 监控）、`bash_pty.rs`、`wait.rs`、`bash_ctl.rs`，Daemon 接口与 WebUI/TUI 组件。

### 6.1 输入归属与 `wait(hand_to_user)`

- PTY 默认由 `agent` 接管输入。
- 只有 Agent 通过 `wait` 工具可以主动把输入权交给用户：
  ```json
  { "hand_to_user": true, "task_id": "job_xxxxxxxx" }
  ```
- `wait` Schema：
  - `hand_to_user`：boolean，默认 `false`；仅在 `run_mode="pty"` 生效；
  - `task_id`：string；省略时在当前会话只有一个 PTY（或没有 PTY）时可省略；多个 PTY 必须指定；
  - `wait` 同时是 terminal wave 工具，成功后挂起 Turn（`suspends_turn_on_success`）。
- 后端 `POST /tasks/:id/input-owner` 不允许用户主动设置 `owner="user"`（返回 `403 user_takeover_requires_agent_handoff`），只允许在用户接管后释放回 `agent`。
- WebUI 中 Agent 接管时的气泡是静态不可点击状态，文案：`Agent 正在接管此终端，需等待 Agent 交接输入`；输入框无失焦自动归还逻辑。
- 用户接管期间：
  - 周期巡视暂停并保存剩余时间；
  - `task_ctl(action="write_stdin")` 被 agent 输入限制拒绝；用户经 `/tasks/:id/input` 输入；
  - 输出/输入变化通过 `TaskUpdate` 事件通知；
  - 通知使用 `quiet 350ms / max wait 1600ms` 合并，不刷屏。

### 6.2 用户输入落定后的自动归还

- 只有**接管期间由用户输入触发的中间 `TaskUpdate`**才会触发自动归还：
  1. 用户提交一次输入；
  2. 输入/输出落定并按 quiet/max 窗口生成 `TaskUpdate`；
  3. 事件发出后自动 `session.set_user_input_takeover(false)` 与 `coord.set_pty_input_owner(task_id, false)`；
  4. 看板与周期巡视恢复为 agent-owned，下一次按 base/当前退避间隔继续；
- 接管前已排队的输出 `TaskUpdate` 不会被误判为用户输入（monitor 维护 `pending_update_from_user`）；
- 用户接管状态不会因失焦、Turn 取消、`held_turn` 退出、页面刷新而改变。

### 6.3 `task_ctl` 契约

`task_ctl` 支持动作：`list`、`kill`、`write_stdin`。

- `list`：列出当前会话活跃后台任务（kind、task_id、状态、PID、PTY 状态、owner 等）。
- `kill`：按 `task_id` 精准终止；PTY/服务/handoff 均允许；带可选 `reason`。
- `write_stdin`：仅对 `run_mode="pty"` 且由 agent 接管的任务生效；调用后记录 `note_pty_activity` 重置退避；用户接管时返回输入被用户控制错误。
- 旧 `task_ctl wait/output/since/yield_time_ms/max_bytes` 契约不在当前工具 Schema 中；后台等待统一通过 `wait` 与系统通知完成。

### 6.4 PTY 监控与终态

- 每个 PTY 由 `spawn_pty_monitor` 持续读取输出与输入事件，维护内存环形尾日志与磁盘日志；
- Agent ownership：
  - 有输入/输出增量时触发 `TaskUpdate`（合并 quiet/max），并 `note_pty_activity` 重置退避；
  - `ProgressPulse` 按 4.3 节自适应巡视；
- User ownership：
  - 仅用户输入事件驱动 `TaskUpdate`；
  - 输出变化记录活动但不打破用户接管；
- 终态：发送 `TaskCompleted` / `TaskFailed` / `UserTerminated` / `ExternalKilled` 等事件，附 PTY 最终状态、输入总量、输出总量、exit reason，并清理注册表与巡检状态。

### 6.5 PTY UI 呈现

- PTY 在任务看板/日志抽屉统一使用**琥珀色**，不采用青色/蓝色任务色；
- 标签直接显示 `Agent` 或 `用户`（不再使用独立 `PTY` 标签 + owner 双标签）；
- 普通前台/服务任务不显示 owner 标签；
- 用户接管态显示输入框，隐藏周期沙漏；Agent 接管态显示不可点击说明气泡；
- TUI 任务弹窗与系统事件卡采用相同的所有权/色调语义，TUI 中 `t` 无法抢占 Agent 拥有的 PTY，只能等待 Agent 交接。

---

## 7. 系统事件协议与消息投影

### 7.1 强类型消息元数据

`crates/jeikcode-kernel/src/message.rs`、`event.rs`、`task_coordinator.rs`：

- `Message` / `DisplayRecord` / `AgentEvent::VisibleSystemEvent` 携带：
  - `system_event: Option<SystemEventMeta>`（`kind` + `tasks: Vec<SystemEventTaskRef>`）
  - `turn_root_message_id: Option<String>`（只读分组外键，绑定当前轮主用户提问消息 ID）
- 系统事件消息规则：
  - 不伪造 `tool_call_id`；不插入假的 ToolCall/ToolResult；
  - `synthetic = true` 用于系统事件消息；`autonomous_turn = false`；
  - 跳过 `user_prompt_submit` / `user-wrap.md` 二次包裹；
  - 入口 `at_turn_boundary = false`，不破坏热缓存；
  - 内核 `turn_id` 严格单调递增，不复用，避免与 `SessionMeta.turn_stats`、`Rewind`、`DisplayMeta` 冲突；
  - 可见系统事件即时通过 `AgentEvent::VisibleSystemEvent` 投影到 `ReplayLog` 与前端；`last_visible_anchor` 仅跳过无 `system_event` 的合成消息。
- 系统事件消息的展示/回放按 `system_event` 枚举与 `message.id` 强类型识别，绝不通过文本或 `Role::User` 猜测。

### 7.2 关键文本注入与剥离

`reminder.rs`、`status_reminder.rs`、`user_wrap.rs`：

- `<back_process>...</back_process>`：发送用户消息/Steer 时附带当前活跃后台进程快照，位于消息尾部；
- `StatusReminderHook` 在 turn 中轮次注入状态提醒与 `<back_process>` 尾块（跳过合成系统事件，且仅末尾注入）；
- 展示/摘要/压缩剥离规则：
  - 只剥离位于文本最末尾的 `<back_process>` / `<system-reminder>` 块；
  - 正文内部示例文本中的 `<back_process>` 不被误删；
  - 先剥 `<back_process>`，再解 `user-wrap.md`，避免模板壳残留；
  - 保留 `display_text` 优先展示。

### 7.3 事件卡与折叠

- `SystemEventCard`（WebUI）与 `ui_lines_for_system_event`（TUI）按 `SystemEventMeta` 渲染：
  - 终结/干预类事件：`TaskCompleted`、`TaskFailed`、`UserTerminated`、`ExternalKilled`、`HardTimeout`、`HardTimeoutWarning`、`DaemonRestarted`；
  - 非终结类：`ProgressPulse`、`TaskUpdate`；
  - `ProgressPulse` / `TaskUpdate` 在“关键细节”模式下按现有流程合并/折叠，终结卡外置；
  - PTY `ProgressPulse` / `TaskUpdate` 使用 Amber/Warning 色调与 owner 标签，不显示 `PTY` 类型双标签；
  - 卡片支持任务数徽标、日志抽屉联动、命令复制、退出码/耗时展示。
- 压缩辅助：
  - `ProgressPulse` 仅在掉出热窗口后按强类型枚举冷折叠为紧凑占位，`TaskUpdate`/终结/干预卡不一刀切折叠；
  - 压缩摘要中的 `<background-work>` 只包含 `Running` 活跃任务及 `task_id` / `TaskKind` / `log_path` / `hard_limit_secs`。

### 7.4 Steer 与轮次生命周期

- 用户消息/Steer 经 `SendUserPrompt`（`context_system_event`、`is_steer`、`turn_root_message_id`）注入，保留 `display_text`、`is_steer` 与多模态用户来源标记；
- 紧急 Steer 走抢占路径，当前 Turn 的前台工具按 `CancelScope::TurnForegroundOnly` 清理，后台服务/PTY 保留；
- `held_turn` 挂起时到达的用户提交会解除挂起并继续当前轮，不重复 `user-wrap.md`；
- 系统事件唤醒使用 `SendSyntheticMessage { system_event, turn_root_message_id, ... }`，走 `task_wakeup_rx`，不重置 `round`，只重置防死循环/重复输出计数；
- 中断采样在工具批结束、无工具检查点与 Turn 收尾统一进行，保护 ToolCall/ToolResult 原子配对。

---

## 8. Daemon 持久化、任务 API 与重启对账

### 8.1 会话任务账本 `.tasks.json`

实现：`crates/jeikcode-capabilities/src/session/task_ledger.rs`：

```json
{
  "running_tasks": [
    {
      "daemon_boot_id": "...",
      "task_id": "job_...",
      "kind": "promoted_foreground | detached_service | user_handoff",
      "command": "...",
      "pid": 1234,
      "log_path": "...",
      "started_at_ms": 0,
      "hard_limit_secs": 3600
    }
  ],
  "pending_closure": [],
  "dropped_closure_count": 0,
  "task_logs": [{ "task_id": "...", "log_path": "..." }]
}
```

- 按会话文件锁保护更新：读旧表 → 内存更新 → 写 `.tmp` → `flush + sync_all` → 原子 rename；
- `CloseReason`：`UserStopTurn`、`ClientDisconnected`、`DetachedExited`、`HardTimeout`、`Killed`、`AgentStopped`、`DaemonRestarted`；
- 保留常量：`MAX_CLOSED_TAIL_BYTES=2048`、`MAX_PENDING_CLOSURES=16`、`MAX_PERSISTED_TASK_LOGS=64`；
- 任务启动/退出、单任务 kill、会话清理等同步更新账本与历史任务日志索引；日志路径在任务退出后仍可按 `task_id` 定位。

### 8.2 重启对账

- Daemon 启动时生成新的 `daemon_boot_id`；
- 加载 `.tasks.json` 时，凡 `daemon_boot_id != current_boot_id` 的 `running_tasks` 确定性转为 `pending_closure`（`CloseReason::DaemonRestarted`），摘取日志尾行；
- 下次打开会话 / 拉取任务时输出 `DaemonRestarted` 系统事件卡（带残留日志引用），不进行跨重启进程接管。

### 8.3 任务与日志 API

`crates/jeikcode-daemon/src/lib.rs`：

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/sessions/:id/tasks` | 当前存活后台任务、配置/服务器时间、重启对账结果 |
| POST | `/tasks/:id/kill` | 单任务终止并广播 `tasks_changed` |
| GET | `/tasks/:id/log` | 分页/增量读取任务日志（支持行偏移、限制、过期清理错误） |
| POST | `/tasks/:id/input` | 向 user-owned PTY 写入用户输入（校验输入归属） |
| POST | `/tasks/:id/input-owner` | 释放 user-owned PTY 回 agent；拒绝用户主动切到 user（`user_takeover_requires_agent_handoff`） |

- `tasks_changed` 为轻广播事件，通知前端任务列表/看板刷新；
- session 删除、project purge、`legacy_convert`、`session_search`、Daemon idle TTL 均接入任务账本与清理路径；
- compat `/v1/*` 断连保护：`HttpDisconnectGuard` 在 `held_turn` 休眠时跳过 `stop_operation`；非 held 回合断连仍按既有逻辑收口；
- idle TTL：`is_held_turn_sleeping()` 为真或存在活跃后台任务时不释放 runtime。

### 8.4 工具计时与六态持久化

- `<session>.toolmetrics.jsonl` 记录 `tool_timing` frame，状态集合：
  `running | done | error | incomplete | promoted | detached`；
- `ToolResult::background_meta: Option<ToolBackgroundMeta { kind, task_id }>` 是模型不可见旁路字段，不经上游 LLM 请求体序列化，随 `ToolFinished` / `ToolTiming` 写入；
- 历史 tool card 通过 `call_id` 1:1 JOIN 持久化状态，刷新、F5、Tier-1 存根折叠后仍可恢复蓝/紫后台印章与任务看板高亮；
- 运行时 `TaskKind` 映射：`PromotedForeground → promoted`、`DetachedService → detached`、`UserHandoff → handoff`（展示/任务卡按实际类别）。

---

## 9. WebUI / TUI 表现

### 9.1 WebUI 底部 Dock 与任务看板

- `Chat.tsx` 的 `chat-bottom-dock` 同时挂载 Todo 区和后台进程区（`has-both` 并排布局）；
- 显示条件：存在 sticky todo 或 `sessionTasks.length > 0`；
- `RunningTasksPanel`（`webui/src/components/chat/RunningTasksPanel.tsx`）：
  - 展示 `PromotedForeground`、`DetachedService`、`UserHandoff`、PTY 任务；
  - 任务行显示状态点、kind/owner 标签、PID/耗时/上限/日志入口；
  - PTY 使用琥珀色，标签为 `Agent` 或 `用户`；用户接管时隐藏周期沙漏；
  - 点击日志入口在右侧/抽屉打开 `TaskLogDrawer` / `TaskLogPanelView`，点击任务可定位并触发高亮。

### 9.2 任务日志抽屉

`webui/src/components/chat/TaskLogDrawer.tsx`：

- 增量分页读取 `/tasks/:id/log`，跟随尾部自动滚动，支持行选择/复制、命令复制、Log Path 打开；
- PTY 输入区：
  - `input_owner=user` 时显示输入框与发送按钮；
  - `input_owner=agent` 时显示不可点击的静态气泡（不触发接管）；
  - 轮询 `input_owner` 更新：空闲 1500ms，user-owned 时 400ms 以及时恢复 Agent 气泡；
  - 用户输入发送后由后端 `TaskUpdate` 自动归还 Agent，并有错误提示 `tasks.ptyInputLocked`；
- 日志行链接识别（`webui/src/lib/logLinks.ts`）：
  - 支持 `http(s)://host:port/xxxx`、`http(s)://host:port/`、`http(s)://host:port` 及纯 `host:port`（默认补 `http://`）；
  - 独立超链接颜色 + 虚线下划线，左键经系统默认浏览器打开（同主对话面板 `window.open(..., '_blank', 'noopener,noreferrer')`）；
  - 拖拽选中文字/长按选择时阻止误打开（`dragSelectingRef` + selection 检查），锚点 `draggable=false`，支持正常复制；
  - 替换后保留原始日志文本分段，不改变复制内容。

### 9.3 系统事件卡与关键细节

- `SystemEventCard` 按 `msg.systemEvent` 强类型渲染，不解析正文 XML；
- 过程折叠组与 `Key Details` 模式下：
  - `ProgressPulse` / `TaskUpdate` 可归并到活跃过程组；
  - 终结/干预事件卡独立外置；
  - `task_update` 标题使用“后台任务更新”，PTY owner 显示 `Agent`/`用户`；
  - 卡片支持任务计数、退出码、耗时、日志入口与复制命令；
- `turnNav.ts` 跳过大纲中的系统事件消息；`turnTimer.ts` 将系统事件作为中性透传节点，不归零秒表、不提前露出完结栏；`processDisplay.ts` 使用 `systemEvent` 枚举进行计数/折叠/搜索，不以文本猜测。

### 9.4 原生右键菜单

- `webui/src/main.tsx` 在入口安装 `installNativeContextMenuSuppression()`；
- 捕获阶段拦截 `contextmenu` 默认行为：空白/非编辑区域不显示浏览器或 WebView 的原生返回/刷新/检查/审查元素菜单；
- 应用自有右键菜单（会话、文件树、Git、Markdown 文件链接、图片灯箱等）不受影响；
- `input`、`textarea` 与 `contenteditable` 内保留原生文本编辑菜单（剪切/复制/粘贴），按钮、复选框等非文本输入不保留。

### 9.5 TUI / CLI 对齐

- TUI 系统事件通过 `ui_lines_for_system_event` / `SystemEventCard` 渲染，与 WebUI 共享 `SystemEventKind`、owner、tone 语义；
- TUI `TasksModal` / `Attach` 展示后台任务、PTY 输入归属与日志，支持任务 kill；Agent 拥有的 PTY 不允许用户直接按 `t` 抢占，提示等待 Agent 交接；
- `session_picker` 回放时识别 `system_event` 消息为系统卡，不算普通用户提问；
- 底部 footer 同步 Todo / 后台任务 Dock 计数，保持与 WebUI 布局语义一致；
- 所有人类可见文案（任务卡、系统事件、PTY 气泡、错误提示、设置项）覆盖全部 11 个语言目录；
- 模型侧工具描述、Schema 与系统事件 wire 文本保持英文。

---

## 10. 关键配置与行为默认值

| 配置项 | 默认值 | 约束/说明 |
|---|---|---|
| `[tools.bash] max_timeout_secs` | `3600` | 前台/后台命令硬上限；看板与预警动态读取实际 `hard_limit_secs` |
| `[tools.bash] wakeup_ladder_secs` | `[60, 120, 240]` | `[转后台阈值, 首次巡检, 封顶巡检]`，归一化 `1..=270` 非递减 |
| `[tools.bash] pty_pulse_interval_secs` | `30` | `5..=240`，agent-owned PTY 基础巡视间隔 |
| `settle_secs` | `3` | `service` / `handoff` / `pty` 启动观察窗口 |
| `run_mode` 默认 | `one_shot` | 公开枚举 `one_shot` / `service` / `handoff` / `pty` |
| PTY 退避上限 | `240s` | 无增量按 base 递增，封顶 240s；真实活动重置 base |
| `TaskLedger` 闭合尾日志 | `2048` 字节 | `MAX_CLOSED_TAIL_BYTES` |
| `TaskLedger` pending FIFO | `16` 条 | `MAX_PENDING_CLOSURES` |
| `TaskLedger` 历史日志索引 | `64` 条 | `MAX_PERSISTED_TASK_LOGS` |
| 并行工具上限 | `16` | `JEIKCODE_MAX_PARALLEL_TOOLS`，范围钳制到 `1..MAX_PARALLEL_TOOLS_CEILING` |

---

## 11. 关键回归不变量

1. **波次**：`run_command` / `wait` 永远位于整批末波次；非终端负数优先级按 `i64` 整体保序平移，不颠倒顺序、不因 `i32::MIN` 溢出；8 个工具 `priority` Schema 均 `minimum: 0`。
2. **退出单发**：`claim_task_exit` 保证一次任务退出只生成一张终结事件；取消、超时、外部强杀与自然退出按四象限归因。
3. **held turn**：`StopReason::Stopped` 存在 waitable/中断时自动进入 held；`held_epoch` 防过期脉冲回灌；用户停止清 held 但不杀后台/PTY。
4. **PTY 归属**：只有 `wait(hand_to_user=true)` / 初始 legacy handoff 可切为 user；接管期间暂停巡视并保留剩余时间；只有接管期间用户输入触发的 `TaskUpdate` 才自动归还 agent；失焦/刷新/空切换不改变归属。
5. **PTY 退避**：无增量按 base 递增至 240s；真实输入/输出重置 base；仅 ownership 切换不重置；会话不在 held 时脉冲不主动唤醒，过期脉冲在下一轮次补采。
6. **停止作用域**：Turn 级停止保留 `PromotedForeground` / `DetachedService` / PTY 与输入归属；仅 `SingleTask` / `AllSessionTasks` 可终止持久任务；Windows 先终止后代再收口 `TerminateJobObject`，保护 console host 以避免 PowerShell `0xc0000142`。
7. **系统事件**：系统事件消息不伪造 tool call；`turn_id` 单调递增、`turn_root_message_id` 独立分组；`user-wrap.md`/热折叠不被系统事件破坏；`<back_process>` 仅剥离尾部块，正文示例不误伤。
8. **持久化**：`.tasks.json` 写锁 + 原子重命名；`daemon_boot_id` 重启对账转 `DaemonRestarted`；`toolmetrics.jsonl` 六态可恢复且不泄露给模型；`tasks_changed` 与日志定位可用。
9. **UI**：PTY 统一琥珀色与 `Agent`/`用户` 标签；Agent 气泡不可点击；日志链接选择保护与系统浏览器打开；原生右键菜单在非编辑区域被拦截且自定义菜单、输入框编辑菜单保留。
