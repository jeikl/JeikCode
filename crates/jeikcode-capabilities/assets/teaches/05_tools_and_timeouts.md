# 05 - 工具与超时配置教程 (Tools & Timeouts)

配置文件路径：`~/.jeikcode/config.toml`。

---

## 1. 命令类工具硬寿命与空闲探测 (`[tools.bash]`)

控制 `run_command` 等生成子进程的执行超时与空闲体检：

```toml
[tools.bash]
max_timeout_secs = 1800         # 子进程硬上限（秒，默认 1800 = 30 分钟）。到期强制终止，模型无法覆盖
default_timeout_secs = 120      # 仅供用户 !cmd 省略超时参数时的默认超时（秒）
silent_kill_secs = 60           # 短命令复查间隔（秒）：到点只体检，不因安静等待就杀（0 为关闭复查）
second_levell_secs = 120        # 自动升档后的空闲窗口（秒）
long_bash_command_keyword = []  # 长任务关键词列表（如 ["build", "test"]）。匹配的命令豁免空闲复查，可跑至硬上限
```

短命令每到 `silent_kill_secs` 做一次体检：pager/REPL/全屏 TUI 指纹与前台常驻服务会被终止；CPU 忙碌则升为长任务；进程仍活着、CPU 空闲、没有新字节、也没有交互指纹时当作等待，继续跑到自己退出或 `max_timeout_secs`。

### 1.1 `run_command` 细微调用参数说明
- **后台常驻服务 (`"background": true`)**：
  - 前台运行常驻服务（`npm run dev`、`uvicorn` 等）会被空闲检测拦截终止。
  - 传入 `"background": true`（可配合选填 `"settle_secs": 3` 设置启动观察秒数，默认 3 秒）：观察期内若进程未秒退，立即返回 PID 与端口并将当前 Turn 完成，进程转入后台托管。启动回报会做**就绪体检**：逐端口探测 `127.0.0.1` 是否可连接（`Port: 8899 (accepting on 127.0.0.1)` / `(not reachable on 127.0.0.1 yet)`）；当“无输出且无端口”时明确标注 readiness **UNVERIFIED**——不再把“进程还活着”当作“启动成功”。
  - 后续每轮对话的 `<system-reminder>` 中会自动显示 `[Active Background Tasks]` 存活状态（含 `pid` 与停止命令）；若后台进程非零退出，会在下一轮触发一次性 `[Background Task Alert]` 告警。
  - 结束后台任务：**启动消息里直接给出可用的停止命令**。Windows 会同时回报两个真实 PID——工作负载的 `WinPID`（用于 `taskkill /F /T /PID <WinPID>`）与其 Git Bash PID（用于 `kill <GitBashPID>`）；两者都是真实进程号，`kill` 只认后者。推荐 `taskkill /F /T /PID <WinPID>`（`/T` 必需，否则子进程残留），或 `kill <GitBashPID>`（杀掉工作负载后包装 shell 会自然退出）。若消息只给出 `WinPID <包装 shell>`（尚未识别到子进程），仍用 `taskkill /F /T /PID <WinPID>` 整树终止。Unix 用 `kill -TERM -<pid>`（负号 = 整个进程组）。
- **Windows PowerShell 模式 (`"shell": "powershell"`)**：
  - `"shell": "default"`（默认）：通过 Git Bash / CMD 执行。
  - `"shell": "powershell"`：通过 64 位原生 PowerShell (UTF-16LE EncodedCommand) 执行，避免 Bash 路径转义，适合 UNC 网络共享路径（如 `\\192.168.1.10\share$`）或 PowerShell 专有命令。

### 1.2 路径解析与环境变量（内置工具）

- 内置工具（`read` / `grep` / `glob` / `edit` / `write` / `code_explore` 等）的路径参数与
  `run_command` **共用同一解析器**：支持 `~`、`$VAR` / `${VAR}`（Windows 另支持 `%VAR%`），
  以及成对引号包裹的形式（如 `"$TMPDIR/x"`）。
- 用 `"$TMPDIR"`（含 `"$TMP"` / `"$TEMP"`）而不是写死 `/tmp`，用 `"$DESKTOP"` 而不是假设
  `~/Desktop`：两者在 shell 内与**传给原生程序的参数**（python / node / curl）里都能直接用。
  `"$TMPDIR_WIN"` / `"$DESKTOP_WIN"` 是同一路径的备用名字（嵌套的非 bash shell 场景）。
- 未定义变量**原样保留**（绝不静默删除），因此写错变量名时路径会以相对形式落在工作区内并在
  报错信息中暴露，而不是逃逸到盘根。

### 1.3 grep / glob 搜索可见性、防盲扫与精简参数

- **三层搜索可见性**：
  1. **隐私层无条件拦截**：`.codegraphignore.graph` 与硬敏感基线（`.env*`、私钥、`.ssh`、`.jeikcode/auth.toml` 等）在所有 `grep` / `glob` 遍历中无条件排除（不提供任何参数绕过）；仅输出零路径泄露的下限计数与规则来源（`[Excluded by policy: at least N sensitive path(s). Rule: ...]`），查看敏感文件只能用 `read` 指定显式路径并走 `SensitivePathGate` 审批。
  2. **噪音层恢复 `.gitignore` + `.codegraphignore`**：默认遵循仓库 `.gitignore` 与 `.codegraphignore`，彻底滤掉 `.jeik/` 等忽略目录；显式指向忽略目录（如 `path=".jeik"`、`path="logs"`）或 `glob="*.log"` 时自动穿透；`.jeikcode_store` 仅在显式指向或零命中兜底时触达。
  3. **零命中三档披露与完整性状态**：完整扫描 0 命中时单次 `< 1ms` 列出顶层非敏感硬跳过/忽略目录名（或紧凑条目/`read` 翻页提示），并用 400ms 有界扫描给出 `.gitignore` / `.codegraphignore` 候选提示；超时、遍历上限或取消等不完整扫描明确标注 `partial scan` 且禁止断言不存在。
- **精简 Schema 与智能默认**：
  - `glob`（4 参数）：`pattern`、`path`、`limit`（默认 `100`，硬字节上限 `16 KiB`）、`include_ignored`。
  - `grep`（8 参数）：`pattern`（默认 smart-case：纯小写不区分大小写，含大写精确匹配）、`path`、`glob`、`output_mode`、`context`、`max_results`、`is_regex`、`include_ignored`（已合并日志开关，显式日志路径或 `glob="*.log"` 自动放行）。
  - `grep` 自适应双模输出：目录 `content` 搜索命中正文 `<= 20 KiB`（小窗 `<= 64K` 为 `16 KiB`）直接返回完整正文；超限时（含带 `context > 0` 的宽搜）完整结果落盘 `artifact://`，上下文返回「带完整性标记的状态行 + 按文件计数分布表（最多 30 文件 / 3 KiB）+ 样本（最多 8 行 / 2 KiB）+ `artifact://` 句柄」（单文件 `path`、`files_with_matches` 与 `count` 不走分布表降级，仍受 `max_results` 与 `40 KiB` 硬上限保护）。
- **跨平台防盲扫三道防线**：
  - 提示词注入真实解析的 `{user_home}` 与 `{jeikcode_data_dir}`；
  - `HARD_SKIP_DIRS`（`.git`、`.jeikcode`、`.jeik`、`.claude`）冲突 0ms 纠偏至 `path`；工作区外禁止 `load_deep`，工作区内嵌套忽略扫描限 `500ms / 5,000 目录`；遍历接入 `cancel` 中断与 `MAX_WALK_ENTRIES`（工作区内 `100,000` / 外 `50,000`）硬顶；
  - 对 Windows / macOS / Linux 精确匹配的 OS 级巨型根（如 `C:\Users`、`/`、`$HOME`，跳过 `working_dir`）的无界深递归 `**` / 递归 `grep`，1ms 软降级返回第一层子目录清单（最多 30 个），兄弟项目目录与 `$TMPDIR` / `~/Downloads` 等子目录 100% 放行。
- `read` 单页默认窗口：本地源码在 `>= 256K` 窗口封顶 **`900 行 / 50 KiB`**，`< 256K` 小窗随有效输入预算连续缩放在 **`500～850 行 / 28～46 KiB`**；`artifact://` 回读固定 **`250 行 / 24 KiB`**（优先使用 `keyword` 查询）。

### 1.4 并发波次优先级与容错 (`priority` / `continue_on_error`)

- 工具 schema 中暴露 `priority` 的工具支持可选整数 `priority`（默认 `0`，支持负数）：同一回合内按 `priority` 从大到小分波次执行，高优先级波次全部完成后才启动下一低优先级波次；同优先级内部沿用原有并发与写锁规则。无真实先后依赖的只读调用（`read` / `grep` / `glob` / `code_explore` / `web_fetch`）请省略 `priority`，以免被切分成串行波次。
- 仅修改状态或执行命令的工具（`run_command`、`write`、`edit`、`todo_write`）暴露独立的 `continue_on_error` 参数（布尔值，默认 `false`）；只读工具不暴露该参数且默认不会因前序波次失败而被跳过。波次失败指任一调用返回错误；对于 `run_command`，非零退出码或被信号终止同样计为波次失败。当更高优先级波次出现失败且导致低优先级调用被跳过时，触发门控的失败结果末尾会与跳过结果成对附上同一个短 `[call_id: ...]` 标识，平时不追加任何多余内容。该参数在同一波次内不生效；同一波次内的并发工具会全部执行完毕后再统一返回所有结果。

---

## 2. 进程内短超时预算 (`[tools.timeouts]`)

控制内部检索、HTTP、Skill 模板及钩子的独立超时（与 bash 硬寿命隔离）：

```toml
[tools.timeouts]
search_secs = 20            # grep / glob 遍历超时（秒，默认 20；工作区内外统一默认 20，显式配置优先）
web_connect_secs = 12       # HTTP 连接超时（秒）
web_request_secs = 72       # web_fetch / web_search 请求单次超时（秒）
mcp_secs = 180              # MCP 单次工具调用超时（秒）
skill_cmd_secs = 40         # Skill 模板命令超时（秒）
hook_secs = 30              # Hook 钩子执行超时（秒）
fs_gate_secs = 36           # 权限校验与路径解析超时（秒）

[mcp.session]
idle_ttl_secs = 600         # scope="session" 的 MCP 进程闲置回收超时（秒，默认 10 分钟；0 为关闭回收）
```

---

## 3. 工具输出压缩策略 (`[tools.tool_output]`)

防止大输出占满上下文窗口。非豁免工具超过阈值即折叠并存为 `artifact`；完整文本落盘，模型按需调用 `read(path="artifact://<id>")` 按行或关键字取回：

```toml
[tools.tool_output]
# 旧版 max_bytes / terminal_max_bytes 配置已由按模型有效输入预算自适应的动态预算取代，不再从 config.toml 读取：
#   通用 L0 折叠线：以 256K（W = 236K）为 26 KiB 基准，按 (W / 236K)^0.35 连续缩放在 16～42 KiB
#   read 本地源码单页：>= 256K 封顶 900 行 / 50 KiB；< 256K 小窗按 (W / 236K)^0.28 连续缩放在 500～850 行 / 28～46 KiB
#   bash 终端与 grep 目录直通线：保持保守双档（<= 64K 为 16 KiB，其余 20 KiB），已移除单批并发软预算
# max_bytes = 65536             # 已废弃：不再从 config.toml 读取
# terminal_max_bytes = 24576    # 已废弃：不再从 config.toml 读取
no_fold_tools = [               # 白名单工具列表：输出直接原样返回，绝不折叠
    "code_explore",
    "web_search"
]
```

- 采用懒落盘：仅当语义去噪确实缩减输出、单条超限折叠或 Tier-1/1.5 历史存根淘汰时才写入 `ArtifactStore`。
- 预览保留：成功态保留头 `2 KiB` + 尾 `4 KiB`；失败态保留头 `2 KiB` + 尾 `6 KiB` 以完整保留报错堆栈。
- 豁免工具（`no_fold_tools` 名单 + 工具自带 `never_truncate_result()`）完全跳过压缩。
- 如需临时调试覆盖，可使用环境变量：`JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES` / `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`。

---

## 4. 任务清单策略 (`[tools.todo]`)

```toml
[tools.todo]
enabled = true                  # 是否开启任务清单机制（支持环境变量 JEIKCODE_TODO 覆盖）
eager = "auto"                  # 积极度："auto" (按需识别) | "preferred" (高频提醒) | "always" (首轮强制创建)
```

---

## 5. 会话轮次与流式超时 (`[coding]`)

```toml
[coding]
max_rounds = 0                  # 单会话模型思考交互最大轮次（0 表示无限制，默认；>0 触限时进入软着陆总结）
connect_timeout_secs = 10       # TCP/TLS 建连
open_timeout_secs = 180         # 等 HTTP 响应头（TTFB），不截断流式 body
ttft_secs = 180                 # 首个思考/正文/工具 token（别名 first_token_timeout_secs）
transition_secs = 360           # 思考结束到正文/工具首字
streaming_sliding_secs = 360    # 相邻业务 token 滑动窗口
first_token_timeout_retries = 6 # 首 Token 超时后自动重试次数
compact_threshold = 0.88        # 自动大压缩（Tier-1.5 / Tier-2）水位比例（默认 0.88；>= 1.0 关闭按比例触发；Tier-1 独立运行在下方）
# compact_max_tokens = 350000   # 可选固定自动压缩 Token 上限（取与比例换算值中更严格的一方）
```

环境变量覆盖：`JEIKCODE_CONNECT_TIMEOUT_SECS`、`JEIKCODE_OPEN_TIMEOUT_SECS`、`JEIKCODE_TTFT_SECS`（或 `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`）、`JEIKCODE_TRANSITION_SECS`、`JEIKCODE_STREAMING_SECS`（或 `JEIKCODE_STREAM_TIMEOUT_SECS`）。内容钟为 `0` 表示关闭该档。SSE ping / `ResponseId` / `Usage` 不重置内容滑动窗口。

### 自动重试（统一阶梯）

所有瞬时故障共用一条退避阶梯：`0、2、5、10、15、30、45、60、90` 秒（最多 9 次，累计 257 秒）。故障类型只决定「最多用到第几格」与「怎么重试」：

| 故障 | 次数上限 | 动作 |
| :--- | :---: | :--- |
| 建连 / 响应头失败（5xx、408、425、传输类） | 9 | 整请求重发 |
| 流中途断连（已出正文/思考） | 9 | 保留已输出内容，新气泡接着写 |
| 流中途断连（工具片段未拼完） | 9 | 丢掉半成品调用，保留之前的完整内容后接着写 |
| 流空闲超时 | 9 | 有内容则接着写，无内容则整请求重发 |
| 首 Token 超时 | `first_token_timeout_retries`（默认 6） | 整请求重发 |
| 空响应 / 只返回思考 / 格式异常 | 6 | 整请求重发 |
| 限流 429 | 5 | 按服务端 reset 时间等待 |
| 上下文溢出 | 3 | 先压缩再重发 |
| 输出被长度截断 | 2 | 继续生成（不是失败） |

同一事件只有一张卡：每次尝试原地覆写进度（重试 x/9），预算耗尽或恢复后原地改写为终态；不同事件各自成卡。401/403、400、余额/审核/模型不存在、解析失败、用户取消、策略拒绝一律不重试。

---

## 6. 子代理并发控制 (`[subagent]`)

```toml
[subagent]
max_concurrent = 0              # 最大并发子代理数（0 表示不限制，默认；>0 表示上限）
max_rounds = 300                # 每个子代理最大交互轮次（默认 300；0 表示无限制）
```

---

## 7. 网络代理 (`[network.proxy]`)

```toml
[network.proxy]
mode = "follow_system"          # 模式："follow_system" (跟随系统) | "default_proxy" | "no_proxy"
# http = "http://127.0.0.1:7890"
# https = "http://127.0.0.1:7890"
```

---

## 8. 中断保护与界面配置

```toml
# 顶层标量配置（必须在所有 [table] 之前）
keep_interrupted_context = true # 按 Ctrl+C 中断时保留已生成上下文，方便无缝续接（WebUI / HTTP 回合始终开启）

[ui]
theme = "auto"                  # 终端主题："auto" | "dark" | "light"
ai_session_naming = true        # 异步通过 AI 自动生成会话标题
```

---

## 9. 热生效说明与触发方式

- **不会自动热生效**：编辑保存 `~/.jeikcode/config.toml` 后不会自动重载。
- **热生效触发方式**：
  1. **Agent 端**：调用内置工具 `jeikcode_config(action="reload")`，当前回合结束后在下一轮对话立即生效。
  2. **用户端**：在 WebUI 或 TUI 终端中输入 `/reload` 命令即刻重新加载。
- 两种方式均**无需重启 JeikCode 进程**。
