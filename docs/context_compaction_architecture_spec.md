# JeikCode 上下文治理与压缩架构技术白皮书

> **文档定位**：JeikCode 上下文治理体系的权威架构规范与工程实施指南  
> **核心理念**：以**「压缩高于折叠」**为统一调度中枢，打通「L0 入队控源 → 工程折叠脱脂 → 1-Pass 后台预压缩 → 缓存对齐锚定摘要 → 无损归档回溯」全链路，在「**预压缩**」与「**传统**」双策略下同时实现**极低综合成本、前台零阻塞换入、完整轮次与中途插话连续性、确定性故障与篡改防护**。

---

## 1. 架构全景：以「压缩高于折叠」为中枢的统一状态机

### 1.1 双策略运行模式与前端配置契约

系统设置提供独立模块 **「上下文与压缩」（Context & Compact）**，仅暴露 6 项清晰可控参数，其余智能协同能力全部内置于「预压缩」策略中自动运行：

| 配置项 | 字段名 | 默认值 | 生效范围与核心规则 |
|---|---|---|---|
| **压缩策略** | `compaction_strategy` | `precompute`（预压缩） | **以本项前端配置为全链路唯一基准**：**`预压缩`**：启用完整 1-Pass 异步预压缩 + 智能折叠前瞻协同 + 热缓存禁折保护 + 侧文件持久化 + 巨型单轮步骤切分 + 0ms 静默换入（跳过 `CompactionStarted` 闪烁）；**`传统`**：**保持原生触发节奏、原生工程折叠与原生 `CompactionStarted` / `"compacting"` 状态广播**，绝不启用预压缩/禁折锁/弹性水位/侧文件/单轮步骤切分，仅在底层同步摘要升级为自然多轮对话上下文（热态尾部追加、冷启动轻量瘦身），并遵循前端设定的标准压缩水位与新鲜会话保底比例 |
| **标准压缩水位** | `compact_threshold` | `0.88`（88%） | 双模式均生效，支持 `80% / 88% / 92%` 与行内自定义（`50%～95%`）；历史 `config.toml` 残留的 `compact_max_tokens` 兼容解析不报错，但运行期统一以前端配置为准、不再覆盖前端水位 |
| **预压缩提前量** | `precompact_lead_tokens` | `0`（自动，封顶 `48K`） | 仅 `预压缩` 生效：默认 **`自动`（`0`）** 按有效预算平滑缩放（`16K～48K`，`64K` 约 `21K`、`256K` 约 `42K`、`≥350K` 封顶 `48K`）；也支持行内自定义固定值（`5K～200K`）。离标准压缩水位还剩下设定值大小时，自动在后台发起异步预压缩 |
| **预压缩期间的最大压缩水位** | `precompact_max_threshold` | `0.95`（95%） | 仅 `预压缩` 生效（`标准压缩水位 ～ 99%`）；后台预压缩运行期间前台保持自然增长，若因延迟或网络异常冲至此水位仍未完成，强制夺取预压缩控制权，先紧急折叠保命，折不动再进入短等/同步接管 |
| **超最大水位等待预压缩上限** | `precompact_max_wait_secs` | `10`（10 秒） | 仅 `预压缩` 生效（`0～180s`）：冲过最大水位且紧急折叠无法降回时，短暂等待在飞后台任务收尾的最大秒数；`0s` 立即取消接管，超时未完成则强制取消后台任务并转同步压缩 |
| **新鲜会话保底比例** | `fresh_keep_ratio` | `0.25`（25%） | 双模式均生效，范围 `0%～50%`（且上限不超过 `max(10%, 标准压缩水位 - 10%)`）；最新完整轮次无条件保留，若自身已 `≥` 设定值则不再往前取，未超过则继续往前取至**第一个累计保留比例 `≥` 设定值**的完整轮次作为压缩边界（设为 `0%` 表示仅保留最新一轮） |

> [!IMPORTANT]
> **前端配置模式唯一基准铁则（`precompute` vs `legacy` 严格隔离）**：
> 一切新机制均严格以用户前端所选的 `compaction_strategy` 为门控开关——
> - **仅在 `precompute`（预压缩）模式下开启**：异步后台起飞与电平补飞、`<id>.precompact.json` 侧文件持久化与语义指纹、四时机 0ms 换入、任务边界计入新消息估算、Lookahead 跳过折叠、运行期禁折锁与最大压缩水位（`95%`）夺权、巨型单轮步骤切分、以及命中预压缩暂存时跳过 `CompactionStarted` / Daemon `"compacting"` 广播的 0ms 零闪烁门控。
> - **`legacy`（传统）模式下保持原生**：原生 Tier-1 / Tier-1.5 / Tier-2 同步触发节奏、原生完整轮次切分与原生 `CompactionStarted` / `"compacting"` 状态广播**原封不动保留**，绝不读/写侧文件或静默跳事件；仅遵循前端的 `compact_threshold` 与 `fresh_keep_ratio`，并在 Tier-2 同步摘要内部升级为自然多轮对话上下文（热态全前缀对齐 / 冷态轻量瘦身）。

### 1.2 五层协同决策全景图（预压缩模式）

```mermaid
flowchart TD
    L0["L0 入队控源: 连续动态预算 (通用 16~42 KiB, read &lt;256K 500~850行, bash/grep 保守双档 16/20 KiB)"] --> Run["正常对话推进 (只追加不改写, 维持热前缀缓存)"]
    Run --> Gate{"到达检查点 (任务边界含新消息估算 / 中回合 / 准备折叠)"}

    Gate --> CheckSaved{"已有有效预压缩暂存结果?"}
    CheckSaved -->|"有, 但未达标准水位 & 缓存仍热 & 未触发折叠"| WaitWarm["暂存待命: 继续复用热前缀推进 (不提前换入, 也不重复起飞)"]
    CheckSaved -->|"有, 且命中 4 大换入时机 (达标准水位 / 准备折叠 / 缓存已冷且仍在当前起飞线以上 / 手动无参 /compact) 且指纹与安全水位通过"| SwapNow["0ms 直接换入预压缩结果 + 全部折叠计量器归零"]
    CheckSaved -->|"指纹失配 / 换入后超安全水位 / 切大窗后已远低于新起飞线"| Purge["静默作废暂存文件 + 解除归档保护标记"] --> InFlight
    CheckSaved -->|"无"| InFlight{"预压缩正在后台运行?"}

    InFlight -->|"是, 未达最大压缩水位 (默认 95%)"| HoldWarm["禁折锁生效: 抑制折叠, 前台全程复用热缓存保持自然增长"]
    InFlight -->|"是, 触及最大压缩水位 (默认 95%) 或切模型冷态"| BreakMax["强制夺取控制权: 紧急破锁折叠保命 (折完仍超线时按 precompact_max_wait_secs 短等收尾, 超时取消后台任务转同步)"]

    Run -->|"助手回复完成且前缀稳定 (电平触发)"| PreCheck{"槽空且无在飞 & 满足异步预压缩起飞条件?"}
    PreCheck -->|"水位 >= 预压缩起飞线 (自动 16K~48K 或手动) & 缓存温热 & 窗口达标 & 存在合法换入点"| PreSpawn["完全异步后台预压缩 (会话级取消门, 不随单轮结束中止): 独立克隆当前模型快照 + 完整自然对话 + 语义指纹"]
    PreCheck -->|"缓存已冷 / 小窗 / 熔断 / 无可切分区间"| PreSkip["不触发异步预压缩"]
    PreSpawn --> Persist["完成后原子写入独立侧文件持久化等待消费"]

    InFlight -->|"否"| ColdOrHot{"当前缓存是冷还是热?"}
    ColdOrHot -->|"冷态 (闲置 >= 5 分钟 / 刚切换新模型首轮)"| ColdFold["先执行免费冷折叠挤干水分"]
    ColdFold --> ColdAfter{"冷折后是否依然 >= 标准压缩水位?"}
    ColdAfter -->|"是 (无暂存且免费折不动)"| SyncCompact["同步执行自然对话摘要 (冷态瘦身: 去保留尾窗/工具/图/思考/关缓存写标记)"]
    ColdAfter -->|"否 (< 标准压缩水位)"| RunWarm["先发本轮正常对话养热缓存 -> 答完再异步起飞预压缩"]

    ColdOrHot -->|"热态"| HotOver{"槽空且无在飞: 是否已 >= 标准压缩水位?"}
    HotOver -->|"是 (错过预压缩窗口)"| HotOverFold{"热折叠能否压回标准水位以下?"}
    HotOverFold -->|"能压回"| Fold["执行热脉冲四把锁折叠"]
    HotOverFold -->|"压不回"| SyncCompactHot["同步执行自然对话摘要 (热态全前缀对齐)"]
    HotOver -->|"否 (< 标准水位, 热脉冲检查点)"| Lookahead{"内存空算预折叠: 折完能否压回预压缩起飞线以下?"}
    Lookahead -->|"能压回起飞线以下"| Fold
    Lookahead -->|"折完仍在起飞线以上且能选出合法换入点"| PreSpawn
    Lookahead -->|"折完仍在起飞线以上但尚无可切分区间 / 已熔断"| Fold

    SyncCompactHot --> Verify
    SyncCompact --> Verify["模板校验 + 至多一次补催 + 退化拦截"]
    Verify -->|"通过"| Commit["提交主快照 + 实时子代理清单 + 保留归档保护 + 折叠计量器归零"]
    Verify -->|"仍退化或失败"| FailSafe["回退激进折叠保留最近上下文 + 失败分级抑制"]
```

### 1.3 七条核心架构铁律

| 编号 | 铁律 | 核心规则 |
|---|---|---|
| **铁律 1** | **压缩高于折叠，暂存待命、四时机 0ms 换入再归零** | 后台预压缩采用**会话级取消门**（单轮在标准水位下正常结束时继续跑完并原子落盘），完成后**先暂存待命，不提前打断仍在享受 90% 折扣的热前缀**（也不重复起飞）。仅在命中以下 **4 个精确时机** 之一时立即 0ms 消费换入并归零全部折叠计量器与冷却锁：**① 到达标准压缩水位（`≥ watermark`，任务边界按「旧历史 + 即将入队的新用户消息估算值」判定，使紫线干净落在两轮之间）；② 准备执行任何工程折叠前（直接跳过折叠，优先消费预压缩）；③ 缓存已变冷（闲置 ≥ 5 分钟、重启或切换新模型）准备发新请求前，且当前估算总大小仍 `≥ 当前模型预压缩起飞水位`（既省去大上下文 1.25x 冷写费，又防止 256K 切 1M 等小窗切大窗场景误压，远低于新起飞线时静默作废旧暂存并 `unpin`）；④ 用户手动执行无参数 `/compact`** |
| **铁律 2** | **预压缩永远完全异步且电平触发；热脱脂走前瞻防死锁，冷启动仅折不动才同步** | **① 电平触发起飞**：每次助手回复完成且前缀稳定时，只要当前水位 `≥ prefire` 且槽空、无在飞、缓存温热、窗口达标、未熔断、有合法换入点即自动起飞（故因改历史作废旧暂存后停留在 `(prefire, watermark]` 之间时，下一句若未跨过 `watermark`，答完即自动补飞新一轮预压缩）。**② 槽空跨线同步兜底**：若到达 `≥ watermark` 时槽里既无有效暂存、也无在飞任务，先尝试折叠能否压回标准水位以下，压不回直接走同步压缩兜底（绝不架空标准水位）。**③ 热脱脂（缓存还热）**：无暂存结果时先在内存空算预折叠，折完能压回预压缩起飞线以下才执行热折叠；折完仍在起飞线以上且**能够选出合法非空换入点**（常态整轮或巨型单轮步骤边界，且未熔断）时，放弃伤缓存折叠并直接起飞**完全异步**的后台预压缩；若尚无可切分区间（如首步巨量输出）或处于熔断/小窗，则立刻放行折叠，从状态机根源杜绝死锁。**④ 冷启动（缓存已凉）**：先免费执行冷折叠挤干水分——**只有冷折后依然 `≥` 标准压缩水位时才触发同步压缩**；若冷折后 `<` 标准压缩水位，直接先发本轮正常对话把新缓存养热，答完再走异步预压缩 |
| **铁律 3** | **预压缩运行期禁折保热，触及最大压缩水位（默认 95%）强制夺权** | 后台预压缩与工程折叠共用一把会话级互斥锁。**仅当后台预压缩正在运行期间**启用弹性放行与禁折保热：前台即使跨越标准压缩水位也保持自然增长、全程吃满热缓存（若此时刚切模型进入冷态且旧后台仍在飞，先按 `new_prefire` 与 `planned_tail_tokens` 预判兼容性：装得进且需要压时短暂 `take_handle().await`（最多 `10s`）等收尾直接换入省冷写费，超时或放不下立即 `cancel_inflight_only()` 不饿死后续预压缩）；若因延迟或网络异常冲至「预压缩期间的最大压缩水位（默认 `95%`）」仍未完成，则强制夺取预压缩控制权，先紧急破锁折叠保命，折不动再按 `precompact_max_wait_secs`（默认 `10s`，设为 `0s` 则立即）短等收尾，超时立即取消在飞后台并转同步压缩 |
| **铁律 4** | **统一自然对话总结，热态全前缀对齐、冷态轻量瘦身** | 摘要统一采用「自然多轮对话 + 末尾追加总结指令」单一架构：热态（预压缩与传统热压缩）发完整线上对话、`tools`、`tool_choice` 及**逐字一致的 `reasoning_effort` / 思考参数**，吃满 90% 缓存读取折扣；冷态同步压缩自动开启三项瘦身开关（切掉保留尾窗、清空 `tools`/图片/历史思考、关闭缓存写入标记避免 1.25x 冷写费）。提示词明确禁止摘要模型调用 `read`/`grep` 翻旧 `artifact://` 归档 |
| **铁律 5** | **用「跳过工具正文的语义指纹」守卫一致性** | 预压缩对摘要读过的全部区间计算「跳过工具输出正文的语义内容指纹」（覆盖消息序号、角色、消息 ID、`is_steer` 标记、用户文本、助手文本、工具调用名与参数，唯独跳过 `Role::Tool` 正文与内联图片）。工程折叠绝不误杀预压缩；用户改写、删除或回溯摘要视野内的任意对话，指纹立即失配作废，彻底杜绝已删内容幽灵复活 |
| **铁律 6** | **后台预压缩独立克隆当前模型快照，与主会话切模型完全解耦与跨模型兼容** | 预压缩起飞时直接克隆「当前已生效模型连接及其计费归属」的只读快照并记录预估尾窗 `planned_tail_tokens`，**绝不读取或消费主会话排队中的切模型请求**。锚定摘要为模型无关纯文本 Markdown，天然跨模型兼容；切至新模型时统一按「语义指纹 + `当前大小 ≥ 新起飞线` + `换入后 < 新安全水位`」决定直接复用或作废（小切大远低起飞线、大切小装不下均立即作废或取消旧在飞不白等） |
| **铁律 7** | **双轨制切分：常态按保底比例保整轮，巨型单轮按半窗判据与保底比例切安全步骤** | **95% 常规会话**：沿完整轮次边界无条件保底最新一轮，并按「新鲜会话保底比例（默认 `25%`）」往前凑齐首个 `≥` 设定值的完整轮次作为切刀；**5% 巨型单轮（仅 `precompute` 模式启用，`legacy` 保持原生整轮与溢出阶梯）**（仅当不拆当前轮压完旧轮后预估残留仍 `> half_mark`（默认 `50%` 预算，低自定义水位自动收敛至 `watermark * 0.65`），或前面已无旧轮可压时激活）：先做轮内脱脂，仍压不回起飞线时沿配对完整的 `Assistant(tool_calls) → ToolResult` 步骤边界，按同一套「新鲜会话保底比例（封顶 `40%`、硬底线仅保底最后 `1` 个完整配对步且受 `min(budget * 0.45, watermark * 0.70)` 安全尾窗上限约束防小窗或低水位撑爆）」倒装保留最近步骤（遇中途大步骤超预算且当前尾窗尚未填满 `2/3` 时，借鉴 Grok `FitRung` 至多对 `2` 个拦截大步先做轮内脱脂再装入），并强制锁定**本轮原始提问 + 切刀前全部 `is_steer` 插话原文 + `<active-edited-reads>` 活跃文件最新 `read`（自 `active_start` 统计、每文件 `4_000` / 总计 `16_000` 字符上限） + 全文无损归档句柄** |

---

## 2. 数学模型与动态模型窗口参数矩阵

### 2.1 水位、保底与可配置提前量起飞公式

全部参数自动跟随动态模型窗口（[`input_watermark_budget`](../crates/jeikcode-kernel/src/agent.rs#L1091-L1093)，先扣除 `min(20K, 原始窗口 / 4)` 安全输出预留）与用户在「上下文与压缩」中设定的参数联动；预压缩提前量默认设为 **`0`（自动）**，以 `350K` 为 `48K` 封顶基准随有效预算连续缩放并受 `floor(watermark * 0.50 / 1K) * 1K` 护栏约束（也支持行内自定义 **`5K～200K`**）：

```text
有效预算 budget            = 原始窗口 - min(20_000, 原始窗口 / 4)
标准压缩水位 watermark      = floor(budget * compact_threshold)            // 默认 0.88
预压缩最大压缩水位 max_mark = floor(budget * precompact_max_threshold)     // 默认 0.95 (>= watermark)
新鲜会话保底额度 fresh_min  = floor(budget * fresh_keep_ratio)             // 默认 0.25 (0% ~ 50%)
半窗巨型单轮判据 half_mark  = floor(min(budget * 0.50, watermark * 0.65))  // 默认 50%; 低自定义水位自动按 0.65*watermark 收敛
预压缩提前量 lead           = precompact_lead_tokens == 0
                             ? min(floor(watermark * 0.50 / 1K) * 1K, clamp(round_1k(48K * (budget / 350K)^0.32), 16K, 48K))
                             : clamp(precompact_lead_tokens, 5_000, 200_000)
预压缩起飞点 prefire        = watermark - lead
最小安全跑道 min_runway     = clamp(floor(budget * 0.15), 6_000, 15_000)
换入安全上限 swap_safe      = min(floor(watermark * 0.92), max(floor(watermark * 0.75), fresh_min + floor(budget * 0.12)))
```

> [!IMPORTANT]
> **三项核心数学约束**：
> 1. **新鲜会话保底边界规则**：最新完整轮次无条件保底；若最新轮次自身 `≥ fresh_min`，立即停止往前取（绝不因此腰斩当前轮，前面所有旧轮全部作为压缩材料）；若 `< fresh_min`，往前逐轮累加直至遇到**第一个累计保留比例 `≥` 设定值**的完整轮次边界。
> 2. **换入安全水位校验（杜绝正常大轮与低自定义水位误杀）**：预压缩结果换入前校验 **语义指纹一致**、**换入后严格变小（`< 当前大小`）** 且 **换入后总大小（`摘要 + 换入点后全部原文`）`< swap_safe`**。默认 `88% / 25%` 下 `swap_safe = watermark * 0.75`（1M 下 `646.8K`，`550K 旧轮 + 280K 当前轮` 换入后约 `305K` 稳稳 0ms 换入）；当用户自定义极低标准水位配高保底比例（如 `50%` 水位 + `40%` 保底）时，`swap_safe` 自动放宽至不超过 `watermark * 0.92`，避免 `fresh_min > watermark * 0.75` 导致预压缩结果永远误判作废。
> 3. **小窗自动静默与 `64K` 解锁**：当 `watermark < lead + min_runway` 时自动关闭异步后台预压缩，直接走同步缓存对齐摘要；因 `min_runway = clamp(floor(budget * 0.15), 6K, 15K)` 且自动 `lead` 在 `64K`（`budget = 48K`、`watermark = 42.2K`）下收敛为 `21K`（`min_runway = 7.2K`），`64K` 窗口自动解锁异步预压缩（`< 64K` 如 `32K` 自动静默）。

### 2.2 前端「上下文与压缩」配置模块与全动态计算机制

- 前端系统设置新增独立的 **「上下文与压缩」** 配置模块（已完成组件实现、11 语种国际化及前端 Mock 服务器持久化联调），内置合理默认值（`precompute` / `88%` / `0（自动）` / `95%` / `10s` / `25%`）且支持用户自由自定义与一键恢复默认。
- 后端运行时不写死各窗口静态档位，**所有水位、起飞点、最大兜底线、提前量与新鲜会话保底额度均按前端保存的配置值结合当前模型的有效输入预算（`input_watermark_budget`）动态实时计算**；前端同步内置「当前生效参数预览」卡片（提供 **`1M` / `512K` / `256K` / `自定义`** 窗口切换），按同一公式先扣安全输出预留后即时呈现生效值。

---

## 3. 核心机制细化：持久化、防篡改与失败保护

### 3.1 预压缩暂存结果的持久化与幂等消费

预压缩完成后立即原子落盘，确保软件重启、会话切换或运行实例重建后已算好的摘要不丢失，且绝不污染主历史：

1. **扁平侧文件原子写盘（对齐 `SessionManager` 真实存储布局）**：通过 `SessionManager::precompact_path(id)` 写入 **`<root>/<id>.precompact.json`**（先写 `.tmp` 再原子 `rename`，与 `<id>.snapshot`、`<id>.rewind.json` 平级），真正换入前绝不修改主对话快照 `<id>.snapshot`。同步在 [`SessionManager::delete`](../crates/jeikcode-capabilities/src/session/manager.rs#L3531-L3560) 注册清理目标，并在 [`catalog_diagnostic_session_id`](../crates/jeikcode-daemon/src/legacy_convert.rs#L1616-L1642) 后缀表（排在 `.json` 之前）登记 `".precompact.json"`，防止删会话留孤儿或被误扫描为独立会话。
2. **侧文件数据结构**：持久化记录 `schema_version`、`drain_to`（换入点索引）、`summarized_end`（摘要阅读视野终点索引）、`semantic_fingerprint`（语义内容指纹）、`summary`（锚定摘要正文）、`artifact_id`（无损归档 ID）、`preserved_turn_prompt` 与 `preserved_steers`（巨型单轮切分时锁定的原始提问与插话原文）、`usage` 与 `created_ms`。
3. **先提交主快照，再删侧文件（断电幂等）**：复用 [`agent.rs`](../crates/jeikcode-kernel/src/agent.rs#L2253-L2286) 既有原子顺序 `prepare_plan → checkpoint.save(主快照) → commit_prepared → 删除侧文件`。若删除侧文件前进程崩溃，重启加载主快照后语义指纹必然失配，自动静默清理残留侧文件，绝不二次重复压缩。
4. **归档 `.pin` 生命周期与损坏容错**：正常消费换入后保留对应 `artifact_id` 的 `.pin` 保护标记；任何作废、超时丢弃或被新摘要覆盖路径，均同步删除侧文件并调用 `ArtifactStore::unpin(&id)` 释放磁盘配额。启动加载侧文件时，若遇 JSON 损坏或 `schema_version` 不匹配，直接静默删除并视为空槽，绝不阻塞会话启动。

### 3.2 「跳过工具正文的语义指纹」与删改/回溯判定

起飞预压缩时，遍历摘要阅读视野 `[0 .. summarized_end)` 内的每一条消息，按顺序哈希以下字段生成 `semantic_fingerprint`：**消息序号、角色、消息 ID、`is_steer` 标记、用户文本、助手文本、工具调用名与参数**——**唯独跳过 `Role::Tool` 的输出正文及内联图片字段**。

| 变更场景 | 语义指纹是否变化 | 处理动作 |
|---|---|---|
| **工程折叠**（冷折叠 / 热脉冲 / 最大水位应急折叠改写了工具输出） | **不变** | 预压缩结果 100% 有效，随时可换入 |
| **用户在视野之后新增并删改新轮次**（如摘要读到第 32 轮，用户删改第 34 轮） | **不变** | 摘要未见过第 34 轮，预压缩结果继续有效 |
| **用户改写、删除或回溯视野内任意消息**（含换入点之后但位于摘要视野内，或原地改了中间某条提问的一个字） | **失配** | **立刻作废并归还锁**：已落盘删除侧文件并 `unpin` 归档；正在飞则通过 `CompactCancelGate` 立即取消并归还禁折锁（Idle 期间不自动重算）。后续发新消息按自然状态机走：改后若仍在 `(prefire, watermark]` 且下一句未跨标准水位，答完由**电平触发**自动补飞新一轮预压缩；若下一句一步跨过标准水位，直接走正常折叠/同步压缩兜底 |

> **双重清理与索引不变式**：在回溯（rewind）、编辑历史、删除消息的命令入口主动触发指纹校验与在飞任务取消；每次换入或冷热启动恢复会话前再执行一次兜底校验。常规工程折叠仅原地改写 `Role::Tool` 正文而不增删消息条数，保证 `drain_to` / `summarized_end` 索引永不漂移；若极端 `Overflow` 裁剪了消息条数，指纹自动失配作废。

### 3.3 预压缩失败、取消与手动 `/compact` 保护

| 异常 / 交互场景 | 架构保护动作 |
|---|---|
| **任务正常结束但尚未达标准水位** | `CompactCancelGate` 绑定会话级而非单轮 Turn；后台预压缩继续跑完并原子落盘暂存待命，供下一轮热/冷发包 0ms 消费 |
| **用户主动点击停止** | 通过引用计数取消门 `CompactCancelGate` 同步取消在飞预压缩与同步压缩任务，释放禁折锁并清理临时归档 `.pin`，不记入失败抑制 |
| **后台瞬态失败**（断网 / 超时 / 5xx / 429） | 立刻释放「禁折锁」、清理临时归档 `.pin`、失败计数 `+1`；前台无感恢复工程折叠与同步总结兜底。单周期连续失败 **2 次** 自动熔断本周期预压缩，直至下次成功压缩清零 |
| **后台确定性失败**（401 鉴权 / 402 欠费 / 400 超窗无解） | 释放「禁折锁」并写入分级抑制表（`Auth` 待换模型/重登解锁，`CreditBlock` 待换模型/换 Provider 或主对话成功 `200` 解锁，`Size` 待窗口增大/回溯解锁）；期间暂停自动大模型总结，但**放行免费工程折叠**继续续命 |
| **摘要质量退化**（漏必填章节 / 空话敷衍 / 误调工具） | 在后台任务内沿原前缀至多补催 1 次（Nudge）；仍退化则**不落盘、不污染换入槽**，按失败释放锁；同步路径退化则回退激进工具折叠保留最近上下文 |
| **触及最大压缩水位（默认 95%）时后台仍在飞** | 强制夺取控制权：破除禁折锁先做紧急折叠保命，**不强杀已跑大半的后台任务**；折完仍 `≥ max_mark` 时通过 `take_handle().await` 短暂等收尾直接换入，超时再转同步收缩兜底 |
| **运行中从「预压缩」切换至「传统」策略** | 立即通过 `CompactCancelGate` 取消在飞后台预压缩、跳过消费并静默清理侧文件及 `.pin`，确保「传统」模式纯净无残留 |
| **手动 `/compact` 无参数** | 若已有有效暂存结果 → **0ms 立即消费换入**并清零折叠锁；若正在飞 → 直接接管 `take_handle().await` 等收尾换入，不重复发包 |
| **手动 `/compact <focus>` 带自定义焦点** | 立即作废无焦点暂存结果（删侧文件并 `unpin`）或取消无焦点在飞任务，按用户指定焦点同步生成专属摘要 |

### 3.4 跨模型切换兼容矩阵（纯文本摘要模型无关）

锚定摘要正文与 `artifact://` 归档句柄均为纯文本，不因换模型本身失效；已提交进主历史的历史锚定摘要 100% 跨模型兼容（Provider 专属思考签名等字段由既有 `provider_scope` 瞬态过滤处理）。预压缩暂存与在飞任务的兼容性仅取决于语义指纹与新模型窗口：

| 切换方向 | 已落盘预压缩暂存 | 正在后台飞的旧模型预压缩 |
|---|---|---|
| **小窗 → 大窗**（如 256K → 1M） | `当前总大小 < 新起飞线` → **静默作废并 `unpin`**（防大窗低水位误压） | `当前总大小 < 新起飞线` → **立即取消旧在飞不白等**，主会话直接 0ms 发原文给新模型 |
| **大窗 → 小窗**（如 1M → 256K） | 换入后 `< 新 swap_safe` → **兼容直接 0ms 换入**；装不下（如 260K > 155.8K）→ **必须作废并 `unpin`**，转新小窗冷折叠 + 收缩阶梯/分块递归 | 按起飞时记录的 `planned_tail_tokens` 预判：若 `planned_tail + 15K ≥ 新 swap_safe` → **立即取消不白等**，直接进新小窗冷收缩；装得下才短等收尾换入 |
| **同窗换模型**（如 Claude → GPT） | 指纹一致、当前 `≥ 新起飞线` 且换入后 `< 新 swap_safe` → **100% 兼容 0ms 换入**（立省新模型 1.25x 冷写费） | 克隆旧模型快照继续蹭旧热缓存；新模型冷态发包前若预估兼容，短暂 `take_handle().await` 等收尾直接换入（超时转冷态同步压缩） |

---

## 4. 双轨制切分与任务连续性保护

1. **常态轨道（完整轮次对齐 + 新鲜会话保底比例）**：
   - 同步压缩与后台预压缩均沿 [`complete_turn_starts()`](../crates/jeikcode-kernel/src/message.rs#L1652-L1698) 选定换入点 `drain_to`：无条件保底最新完整轮次（含全部中途插话 `is_steer`）；若最新轮次自身 `≥ fresh_min` 则不再往前取，直接将前面全部旧轮次划给压缩；若 `< fresh_min` 则往前逐轮累加，直到找到**第一个累计保留比例 `≥ fresh_keep_ratio`** 的完整轮次边界。
   - 后台预压缩发包发送完整 `0..summarized_end` 吃满热缓存，换入点严格对齐上述完整轮次边界，绝不腰斩正常轮次。
2. **巨型单轮应急轨道（仅 `precompute` 模式启用；半窗判据 + 按保底比例切安全步骤）**：
   - **唯一激活判据**（`legacy` 模式保持原生完整轮次切分与溢出阶梯）：在 `precompute` 模式下，仅当 **不拆当前轮、压完前面旧轮后预估残留仍 `> half_mark`（`min(budget * 0.50, watermark * 0.65)`）**（半窗收益不足）**或前面已无旧轮可压**时，同步压缩与后台预压缩起飞统一直接切入此轨道。
   - **第一步轮内脱脂**：未达预压缩线前，先对本轮早期大段工具输出做轮内脱脂（保护最新步骤）；若内存空算脱脂后能压回起飞线以下，直接执行折叠、整轮完好无损。
   - **第二步安全步骤切分（按比例倒装 + 单步遇大轮先脱脂再装，杜绝死锁与小窗撑爆）**：脱脂后仍 `≥ prefire` 时，沿已完成配对的 `Assistant(tool_calls) → ToolResult` 边界执行 `snap_split_idx_to_tool_boundaries`（绝不拆散工具调用与其返回），**复用用户的「新鲜会话保底比例」倒着装**（封顶 `budget * 0.40` 确保单次压缩至少腾出 `60%` 空间，硬底线仅保底最后 `1` 个完整工具配对步防空尾；若末步自身即超过安全尾窗上限 `min(budget * 0.45, watermark * 0.70)` 直接返回 `None` 放行工程折叠；装入更早历史步骤时若某一步工具输出过大超预算、且已装入尾窗尚未填满 `2/3` 预算（至多 `2` 步），借鉴 Grok `FitRung` 先仅对该候选步执行轮内工程脱脂，压回预算后连同该步继续往前装入）：
     - 若能选出非空前置步骤区间 → 跳过伤缓存折叠，**直接起飞后台异步预压缩**（换入点钉在该步骤边界，并在实时后台路径 / 同步提交前落盘生成真实脱脂 `artifact://`，干跑预测保持无副作用）；
     - 若选不出（如首步单条巨量输出或末步即超尾窗硬顶） → **立刻放行折叠/存根化**，绝不空转死锁。
   - **强制锁死四项锚点**：**① 本轮原始用户提问原文、② 切刀前全部中途 `is_steer` 插话原文（置于 `<active-turn-steers>` 区块）、③ 按保底比例倒装保留的最近完整步骤原文与活跃修改文件最新 `read`（`<active-edited-reads>`：从 `active_start` 扫描被修改文件并按下标稳定排序，单条上限 `4_000` / 总计上限 `16_000` 字符）、④ 全文 `.pin` 无损归档句柄**。

---

## 5. 前端 UI 与紫色压缩线呈现规范

完全复用 [`processDisplay.ts`](../webui/src/lib/processDisplay.ts#L396-L422) 与 [`last_visible_anchor`](../crates/jeikcode-kernel/src/agent.rs#L2256)，不引入额外状态样式或第二套分割线：

| 运行阶段 | 内核 / Daemon 事件 | 前台 `Compacting...` 状态 | 紫色压缩线（`NoticeKind::Compaction`） |
|---|---|---|---|
| **预压缩模式：后台起飞与运行中** | 静默运行（不发 `CompactionStarted`） | 不显示（零干扰主对话流） | 不显示 |
| **预压缩模式：最终换入命中就绪暂存（0ms 瞬换，含自动与手动无参 `/compact`）** | 仅在 `compaction_strategy == Precompute` 下跳过 `CompactionStarted` 与 Daemon `"compacting"` 状态广播，直接发 `Compacted` + 压缩通知 | 不显示（零闪烁） | 立即落盘显示，上下文进度条同步跳降 |
| **预压缩模式：最大水位补等 / 冷启动或槽空同步 / 带参 `/compact <focus>`** | 在最终等待时刻发 `CompactionStarted` / `"compacting"`，完成后发 `Compacted` + 压缩通知 | 仅在最终等待期间于外层显示 `压缩中… / Compacting...` | 提交完成后立即落盘显示 |
| **传统模式（`legacy`）：全部自动与手动压缩** | **完全保持原生行为**：沿用现有 [`agent.rs`](../crates/jeikcode-kernel/src/agent.rs#L2243) 与 [`commands.rs`](../crates/jeikcode-daemon/src/commands.rs#L685) 的原生 `CompactionStarted` / `"compacting"` 广播逻辑，绝不跳过 | 保持原生展示 | 提交完成后立即落盘显示 |

- **时间线锚定**：紫线始终锚定在最终换入提交时刻的 `last_visible_anchor`，绝不回插至早期起飞点。
- **关键细节模式排版**：回合中途（分组含思考或工具调用）紫线自动收入折叠块内部；任务边界（分组仅含压缩通知）自动脱壳独立平铺在两轮对话之间。

---

## 6. 模块级工程实施蓝图

### Phase 0：配置契约、度量基线与热切模型只读通道（P0-0，1 人日）

| 目标文件 | 实施要点 |
|---|---|
| [`crates/jeikcode-config/src/config/mod.rs`](../crates/jeikcode-config/src/config/mod.rs#L59-L89) & daemon HTTP/SSE 路由 | 在 `[coding]` 新增 `compaction_strategy`（`precompute` / `legacy`）、`precompact_lead_tokens`（默认 `0` 自动）、`precompact_max_threshold`（默认 `0.95`）、`precompact_max_wait_secs`（默认 `10`）、`fresh_keep_ratio`（默认 `0.25`）与既有 `compact_threshold`（默认 `0.88`）统一持久化（兼容解析旧 `compact_max_tokens` 但运行期以前端 6 项为唯一基准）；提供共享热更新句柄 `Arc<RwLock<ContextCompactionRuntimeConfig>>` 注入所有存活会话；暴露 `GET/POST /api/system/context-settings` 并广播 `context_settings` 全局事件，保存切回 `legacy` 时立刻取消存活会话在飞任务并清理侧文件 |
| [message.rs](../crates/jeikcode-kernel/src/message.rs#L1616-L1791) | 新增 `CompactionMetrics`（`strategy`、`stage`、`summary_mode`、`cache_warm`、`summary_ms`、`commit_ms`、`summary_tokens_in/out`、`summary_cache_read`、`held_hit`、`held_wait_ms`、`held_discard_reason`、`suppressed_reason`、`summary_nudged`、`summary_degenerate`、`lookahead_skipped_fold`、`max_watermark_takeover`、`intra_turn_step_split`）；在 `CompactionPlan` 增加 `pub metrics: Option<CompactionMetrics>` |
| [event.rs](../crates/jeikcode-kernel/src/event.rs#L438-L453) | `AgentEvent::Compacted` 新增 `#[serde(default)] metrics: Option<CompactionMetrics>` |
| [agent.rs](../crates/jeikcode-kernel/src/agent.rs#L2210-L2330) & [commands.rs](../crates/jeikcode-daemon/src/commands.rs#L631-L717) | 在 `run_compaction` 统计 `commit_ms`、透传 `metrics`；**仅在 `compaction_strategy == Precompute` 且命中已就绪预压缩暂存时**，在 `run_compaction` 与 Daemon `exec_compact`（无参）跳过 `CompactionStarted` / `"compacting"` 广播；`legacy` 模式完全保持原生广播 |
| [compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L1079-L1100) | 摘要流循环通过 [`TokenUsage::merge_max`](../crates/jeikcode-kernel/src/stream.rs#L25-L29) 汇聚 `prompt` / `completion` / `cached` |
| [provider.rs](../crates/jeikcode-kernel/src/provider.rs#L150-L212) / [provider_swap.rs](../crates/jeikcode-coding/src/provider_swap.rs#L244-L313) / [usage_provider.rs](../crates/jeikcode-capabilities/src/session/usage_provider.rs#L26-L85) / [parts.rs](../crates/jeikcode-coding/src/parts.rs#L1423-L1504) | `LlmProvider` 新增只读打包快照 `pinned_snapshot()`（原子返回当前已生效的 `provider`、`model_name`、`context_window`、`chat_options`、`provider_scope`、`excludes_reasoning_history`）与 `ChatOptions::disable_cache_write: bool`；`SwappableProvider::pinned_snapshot` 只读 `self.current()` 与当前字段、**绝对不碰 `self.pending`**（避免 `effective()` 泄密排队中新模型参数）；`UsageRecordingProvider` 支持通过热切 `on_applied` 同步更新归属并在起飞预压缩时克隆当时归属快照，彻底杜绝热切模型记错账 |

### Phase 1：统一自然对话摘要、冷态瘦身与收缩阶梯（P2-2 + P0-1，3 人日）

*(同时直接惠及「传统」策略与「预压缩」策略)*

1. **扩展 `CompactionView`（[message.rs](../crates/jeikcode-kernel/src/message.rs#L1704-L1731) & [agent.rs](../crates/jeikcode-kernel/src/agent.rs#L2069-L2247)）**：
   - 增加：`wire_messages: Option<&'a [Message]>`、`tools: &'a [ToolDef]`、`chat_options: Option<&'a ChatOptions>`（含 `reasoning_effort`）、`model_id: &'a str`、`provider_scope: &'a str`、`raw_ctx_window: u32`、`anchor_stale: bool`。
2. **统一摘要发包与四档拟合（[compaction.rs](../crates/jeikcode-capabilities/src/compaction.rs#L1044-L1120)）**：
   - 按「新鲜会话保底比例 `fresh_keep_ratio`」重写 `fresh_keep_boundary`（最新完整轮次无条件保留；未达标往前取至首个累计比例 `≥ fresh_keep_ratio` 的完整轮次）；
   - 摘要提示词显式声明严禁调用 `read`/`grep` 访问历史中的 `artifact://` 归档句柄；
   - `truncate_trailing_incomplete_tool_call` 剔除末尾悬空 `tool_call`；`fit_summary_output_tokens` 按 `raw_ctx_window - est_input - margin` 动态裁剪 `max_tokens`（上限 `16K`，底线 `4K`）；
   - **第 1 档（热缓存全前缀对齐）**：满足温热条件且整段放得下 → 发 `[完整 wire_messages..., Message::user(aligned_prompt)]`、`tools = view.tools`、逐字继承主请求 `reasoning_effort`/`thinking`/`tool_choice: Auto`、旧锚点原位不动；
   - **第 2 档（冷态瘦身 / 热态切尾）**：冷启动直达此档（或第 1 档超窗降级）→ 发自然多轮 `[wire_messages[floor..drain_to]..., Message::user(aligned_prompt)]`、`tools = &[]`、剥离图片与历史思考块、`ChatOptions.disable_cache_write = true`（[anthropic.rs](../crates/jeikcode-capabilities/src/provider/anthropic.rs#L616-L666) 跳过 `cache_control` 注入，避免 1.25x 冷写费）；
   - **第 3 档（收缩阶梯）**：仍超窗或上游返回 `is_context_overflow()` 时按 `[0.85, 0.70, 0.50, 0.35]` 由老到新依次：截断工具正文 → 省略工具结果 → 仅留用户文本 → 丢弃最老整轮（保底保留 `sacred_floor` + 旧锚点 + 最新轮）；
   - **第 4 档（P2-3 分块递归兜底）**：仍超过 `raw_ctx_window * 0.60` 时按 `0.55 * raw_ctx_window` 沿轮次/安全步骤边界切块，并发 3、深度 ≤ 3 递归合并。

### Phase 2：「压缩高于折叠」统一调度、持久化与语义指纹（P1-3 + P0-2 + P1-4 + P2-4，4~5 人日）

```mermaid
sequenceDiagram
    participant Loop as RunningAgent 主循环
    participant Strat as OverflowCompaction (互斥锁 + 单槽)
    participant BG as 后台预压缩任务 (并发=1)
    participant Disk as 侧文件 + ArtifactStore

    Loop->>Strat: 检查点 -> 核验预压缩暂存槽
    Strat->>Disk: 核验语义指纹 (跳过工具正文) 与换入后安全水位
    alt 已有有效暂存且命中 4 大换入时机 (达标准水位 / 准备折叠 / 缓存已冷且仍在当前起飞线以上 / 手动无参)
        Strat-->>Loop: 0ms 跳过折叠直接换入 + 清零全部折叠计量器
        Loop->>Disk: 先提交主快照 -> 再删侧文件 (保留 .pin)
    else 已有有效暂存但仍在标准水位下且缓存温热无折叠
        Strat-->>Loop: 暂存待命, 继续复用热前缀推进 (不提前换入, 不重复起飞)
    else 无暂存结果 -> 按策略与冷热分流决策
        alt 预压缩模式 & 缓存温热 & 未达标准水位 & 预折叠后仍在起飞区 & 有合法换入点
            Strat->>BG: 克隆当前模型快照 + 记录 planned_tail_tokens & 语义指纹 + 启动异步预压缩 (加禁折锁)
            BG->>Disk: archive_span (.pin) -> pinned_snapshot() 发包 -> 原子写 <id>.precompact.json
            Note over Loop,Strat: 后台运行期禁折保热自然增长; 触及最大压缩水位(默认95%)强制夺权紧急修剪/压缩
        else 冷启动 / 传统模式 / 槽空且已达标准水位: 先试折叠, 折完仍 >= 标准水位才同步压缩
            Strat->>Strat: 折后 < 标准水位则继续正常发包; >= 标准水位则同步执行自然对话摘要并清零折叠锁
        end
    end
```

- **统一调度接口与全路径打通（[message.rs](../crates/jeikcode-kernel/src/message.rs#L1809-L1839)、[agent.rs](../crates/jeikcode-kernel/src/agent.rs)、[runtime.rs](../crates/jeikcode-coding/src/runtime.rs#L966-L1030)、[daemon/lib.rs](../crates/jeikcode-daemon/src/lib.rs#L13250-L13750)）**：
  - `CompactionStrategy` 新增默认方法：`has_ready_precompute(&self, view)`、`has_inflight_precompute(&self)`、`maybe_start_precompute(&self, view, cancel)`、`invalidate_precompute_if_stale(&self, msgs)`；上述预压缩行为**全部严格受 `compaction_strategy == Precompute` 门控**，`legacy` 模式下直接走原生路径；
  - `OverflowCompaction` 绑定 `SessionManager::precompact_path(id)`（`<root>/<id>.precompact.json`）、共享热配置 `Arc<RwLock<ContextCompactionRuntimeConfig>>`、内存 `InFlightPrecompute`（含 `planned_tail_tokens` / `summarized_end`）与会话级 `CompactCancelGate`（不随单轮 Turn 结束触发取消），启动时自动加载侧文件并校验语义指纹（损坏或版本失配静默清理）；
  - 侧文件校验与作废清理（含 `unpin`）下沉为 `jeikcode-capabilities` 共享能力，同时接入：
    1. `RunningAgent`：仅在 `precompute` 模式下任务边界水位判定计入即将入队的新用户消息估算 Token；`commit_prepared` 成功后删侧文件并刷新 `compaction_baseline_tokens` 与折叠锁；
    2. Daemon 磁盘直改入口（WebUI 编辑消息、删除消息/删轮、回溯、`/undo`）及 `CodingRuntime` 的 `ApplyUndo`/`Rewind`：改写 `<id>.snapshot` 后同步取消存活会话在飞任务并校验/清理 `<id>.precompact.json`；
    3. Idle `/compact`（[`runtime.rs::compact_snapshot`](../crates/jeikcode-coding/src/runtime.rs#L966-L1030)）：接入 `SessionManager`、`ArtifactStore`、共享上下文配置与 `input_watermark_budget`——`precompute` 模式下无参 `/compact` 优先 0ms 消费 `<id>.precompact.json` 并跳过 `"compacting"` 广播，`legacy` 模式保持原生广播与纯同步压缩；
  - `SessionManager::delete` 与 [`legacy_convert.rs::catalog_diagnostic_session_id`](../crates/jeikcode-daemon/src/legacy_convert.rs#L1616-L1642) 同步登记 `".precompact.json"`。
- **P1-3 失败抑制分级（[stream.rs](../crates/jeikcode-kernel/src/stream.rs#L58-L165) & [agent.rs](../crates/jeikcode-kernel/src/agent.rs)）**：
  - 实现 `ProviderError::classify_compaction_suppression()` 与 `Auth` / `CreditBlock` / `Size` / `Schema` / `Other` 分级解锁；抑制期间自动放行免费工程折叠。
- **P1-4 & P2-4 归档与资源隔离**：
  - [output_artifact.rs](../crates/jeikcode-capabilities/src/tools/output_artifact.rs#L82-L89) 新增 `ArtifactStore::unpin(&self, id: &str)`；
  - 独立 `Semaphore(1)` 隔离后台并发；连续失败 2 次本周期熔断；`Drop` 时取消在飞任务但不删除已合法落盘的持久化侧文件（供重启恢复消费）。

### Phase 3：摘要质量防线、巨型单轮安全步骤切分与实时任务清单（P1-1、P1-2、P2-1，2.5~3 人日）

1. **P1-1 模板校验 + 至多一次补催**：核验核心章节（`## 1.`、`## 8.`、`## 10.`、`## 12.`）齐全且总体覆盖 ≥ 80%，不达标或误调工具时沿原前缀追加 `[assistant(first), user(NUDGE)]` 重试 1 次。
2. **P1-2 退化摘要拦截**：剥离 sentinel / framing / `(none)` 后有效字符 `< 200`（当 `drained_tokens >= 2_000`）判退化；自动压缩退化回退激进 `StubCompaction` 保留最近对话，紧急 `Overflow` 才用 `pointer_only_summary` 保活。
3. **铁律 7 巨型单轮兜底（仅 `precompute` 模式启用）**：实现半窗判据（`min(budget * 0.50, watermark * 0.65)` 或无旧轮）、`snap_split_idx_to_tool_boundaries` 配对安全对齐、轮内脱脂、按 `fresh_keep_ratio`（封顶 `40%`、硬底线保底最后 `1` 步且受 `min(budget * 0.45, watermark * 0.70)` 安全尾窗上限约束；中途大步骤且尾窗未满 `2/3` 时至多对 `2` 步先做轮内工程脱脂再装入）倒装安全步骤、`active_start` 对齐的 `<active-edited-reads>`（单条 `4_000` / 总计 `16_000` 字符上限）与 `<active-turn-steers>` 原文锁定；`legacy` 模式保持原生完整轮次切分与溢出阶梯。
4. **P2-1 提交时实时任务清单**：复用 [bash_runtime.rs](../crates/jeikcode-capabilities/src/tools/bash_runtime.rs#L264) 的 `active_background_tasks()`，并为 [task.rs](../crates/jeikcode-capabilities/src/tools/task.rs#L38-L42) 的 `ActiveSubagentEntry` 补齐 `description` / `kind` / `started_at` 字段及 `snapshot_active_subagents()`（上限 10 条），在最终换入提交时刻实时附加 `<subagents>` / `<background-work>`，并在 framing 中引导调用 [`recall`](../crates/jeikcode-capabilities/src/session/recall.rs#L1-L80)。

### Phase 4：中长期演进项（P3-1、P3-2，按季度规划）

- **P3-1 Provider 原生压缩**：`LlmProvider::native_compaction_mode()` 支持 OpenAI Responses `/compact` 与 Anthropic `compact_20260112` 服务端加密节点回放，跨模型或异常自动回退本地锚定摘要。
- **P3-2 `recall` FTS5 索引升级**：基于 [`RecallIndex`](../crates/jeikcode-capabilities/src/session/recall.rs#L33-L36) trait 提供 `SqliteFts5Index` 实现。

---

## 7. 全量验收测试矩阵

| 维度 | 测试用例 | 核心断言 |
|---|---|---|
| **双策略一键切换与模式隔离** | `strategy_switch_precompute_vs_legacy_behavior` | 一切以前端 `compaction_strategy` 为唯一基准：`legacy` 绝不启动后台预压缩、不读写 `<id>.precompact.json`、不启用禁折锁/95% 弹性放行/单轮步骤切分、**且保持原生 `CompactionStarted` / `"compacting"` 广播与折叠节奏**，仅底层同步摘要升级为自然对话并遵循前端 `compact_threshold` / `fresh_keep_ratio`；运行中从 `precompute` 热切至 `legacy` 立即取消在飞并清侧文件；`precompute` 启用完整预压缩协同 |
| **压缩高于折叠与四时机换入** | `saved_precompute_holds_while_warm_and_swaps_on_four_triggers` | 后台在标准水位前算完后缓存仍热且无折叠时**不提前换入、不重复起飞**；任务边界计入即将入队的新用户消息估算值；命中「达标准水位 / 准备折叠 / 缓存已冷且仍在当前起飞线以上 / 手动无参 `/compact`」任一时机时立即 0ms 换入并清零折叠锁；256K 切 1M 远低于新起飞线时绝不误换入并静默作废 |
| **边界生存、电平补飞与跨线兜底** | `precompute_survives_turn_end_level_rearms_after_edit_or_syncs_on_jump` | 单轮在标准水位下正常结束时在飞预压缩继续跑完落盘；视野内改历史立刻作废旧暂存/取消在飞并归还锁；改后停在 `(prefire, watermark]` 时，下一句未跨标准水位答完后**电平触发**自动补飞，一步跨过标准水位且槽空时直接走正常折叠/同步兜底 |
| **前瞻预判防死锁** | `lookahead_fold_triggers_precompute_or_falls_back_when_unsplittable` | 空算折叠后仍 `>= prefire` 且存在合法换入点时跳过折叠直奔预压缩；首步巨量输出切不出换入点或处于熔断时立刻放行折叠，绝不死锁 |
| **最大压缩水位夺权** | `inflight_precompute_glides_until_max_threshold_then_reclaims` | 后台运行期禁折保热保持自然增长；冲至 `precompact_max_threshold`（默认 `95%`）未完成时强制夺权紧急折叠保命，后台完成后凭指纹依然顺利换入并清零折叠锁 |
| **新鲜会话保底比例** | `fresh_keep_ratio_boundary_keeps_latest_and_reaches_floor` | 最新完整轮次无条件保留；`550K 旧轮 + 280K 当前轮`（1M、`25%`）不拆当前轮且预压缩换入不被误杀；最新轮 `< 25%` 时往前取至首个累计比例 `≥ 25%` 的完整轮次 |
| **语义指纹防篡改** | `semantic_fingerprint_survives_tool_fold_but_invalidates_edit_rewind` | 工程折叠改写工具正文后指纹不变（有效）；用户删改/回溯摘要视野内任意消息指纹立即失配作废并 `unpin`；视野外新增并删改不影响有效性 |
| **持久化幂等消费** | `precompute_sidecar_survives_restart_and_prevents_double_consume` | 写入侧文件后重启会话成功恢复换入；模拟主快照提交后断电未删侧文件，重启自动识别已消费并清理，绝不二次压缩 |
| **冷热统一与缓存对齐** | `warm_preserves_reasoning_effort_cold_sync_only_when_fold_fails` | 热态预压缩逐字节透传 `tools` 与 `reasoning_effort` 且提示词禁翻 `artifact://`；冷启动先免费冷折叠，`< 标准水位` 绝不触发同步压缩，仅折完仍 `≥ 标准水位` 才走冷态瘦身同步摘要（`disable_cache_write = true`） |
| **跨模型切换解耦与兼容** | `precompute_cross_model_swap_compatibility_and_no_wasted_wait` | `SwappableProvider` 排队切模型 B 时，后台预压缩通过 `pinned_snapshot()` 锁定模型 A 连接/参数与归属蹭热缓存并归账模型 A；同窗/兼容窗直接复用或短等收尾；小切大（`< 新起飞线`）与大切小（`planned_tail + 15K ≥ 新 swap_safe`）立即作废或取消旧在飞不白等；切模型同步解锁 `Auth`/`CreditBlock` |
| **数学与动态窗口** | `precompact_lead_and_small_window_invariants` | 遍历 `32K/64K/128K/200K/256K/400K/500K/1M` 及极端自定义组合（如 `50%` 水位 + `40%` 保底）：`watermark < lead + min_runway`（如 `< 64K` 小窗）自动关预压缩、`64K` 起解锁；`swap_safe` 永不小于 `fresh_min` 避免死循环误杀；`half_mark` 与 `max_mark >= watermark` 严格成立 |
| **双轨巨型单轮** | `giant_turn_half_window_gate_and_ratio_step_split` | 仅 `precompute` 启用（`legacy` 保持原生整轮与溢出阶梯）：不拆本轮压完 `≤ half_mark` 时不拆轮；`> half_mark` 或无旧轮时按 `snap_split_idx_to_tool_boundaries` 与 `fresh_keep_ratio` 倒装安全步骤（不拆散工具配对，硬保底最后 1 步，中途大步骤（尾窗未满 2/3 时至多 2 步）先脱脂后装，末步即超 `min(budget * 0.45, watermark * 0.70)` 直接降级折叠），并完整保留原提问、全部 `is_steer`、活跃 `read` 摘录与归档句柄 |
| **手动 `/compact` 与取消** | `manual_compact_reuses_or_cancels_and_stop_aborts_prefire` | `precompute` 模式下（含存活会话与 Daemon Idle `compact_snapshot`），无参数 `/compact` 0ms 消费 `<id>.precompact.json`（不闪 `"compacting"`）或接管在飞任务；带 `focus` 作废无焦点暂存按焦点同步生成；`legacy` 模式绝不读写侧文件且保持原生广播；用户点停止通过 `CompactCancelGate` 同步中止在飞预压缩 |
| **质量与抑制** | `nudge_once_degenerate_stub_fallback_and_suppress_tiers` | 缺章节/误调工具至多补催 1 次；退化不污染换入槽并回退折叠；401/402 分级抑制并放行免费折叠 |
| **前端与紫线** | `precompute_ui_silent_no_flash_on_ready_swap_and_divider_rules` | 仅 `precompute` 模式下后台静默且 0ms 瞬换（含自动与 Idle 手动无参 `/compact`）跳过 `CompactionStarted` / `"compacting"` 零闪烁；`legacy` 模式完整保留原生 `CompactionStarted` / `"compacting"` 广播；紫线锚定换入时刻并遵守内折/独立脱壳排版 |
| **生产烟测** | Anthropic + OpenAI/DeepSeek 真实接口压测 | 热缓存摘要 `summary_cache_read / summary_tokens_in >= 0.85`；命中预压缩时边界换入 `< 50ms` |

---

## 8. 分阶段交付路线（PR 拆分）

| PR | 范围 | 交付内容 | 验收目标 |
|---|---|---|---|
| **PR 1** | 配置契约、度量与只读安全通道 | 「上下文与压缩」前后端 6 项配置持久化、`Arc<RwLock<ContextCompactionRuntimeConfig>>` 热更新、`/api/system/context-settings` + SSE 广播 + `P0-0`（`CompactionMetrics` + `AgentEvent::Compacted`）+ `LlmProvider::pinned_snapshot()` + 动态归属 `UsageRecordingProvider` + `disable_cache_write` | 双策略设置前后端热更新闭环打通，全链路指标可观测，`SwappableProvider` 零参数泄密与动态记账就绪 |
| **PR 2** | 统一自然对话摘要与收缩阶梯 | `P0-1`（热态含 `reasoning_effort` 完整对齐 + 禁翻 `artifact://` + 冷态轻量瘦身）+ `P2-2`（四档收缩阶梯 + `fitOutput`）+ `fresh_keep_ratio` 保底边界 | 「传统」与「预压缩」底层统一自然对话摘要；热态命中 85%+ 缓存，冷态零多余尾窗与写缓存溢价 |
| **PR 3** | 质量防线、失败抑制与双轨兜底 | `P1-1`（模板校验 + Nudge）+ `P1-2`（退化回退）+ `P1-3`（失败分级抑制）+ 铁律 7 半窗判据、`snap_split_idx_to_tool_boundaries`、按保底比例倒装安全步骤与 `is_steer` 锁定 | 摘要稳定合规、故障零空转、巨型单轮不断链且保留充裕步骤上下文 |
| **PR 4** | 「压缩高于折叠」预压缩与持久化 | `P0-2` + `P1-4`（`unpin`）+ `P2-4`（隔离熔断 + `CompactCancelGate`）+ 自动/可配置提前量（默认 `0` 自动、`16K~48K` 缩放）起飞 + 防死锁前瞻预折叠 + 最大压缩水位（默认 95%）夺权与短等超时（默认 10s）+ 侧文件幂等持久化 + 语义指纹 + 手动 `/compact` 分流 + 前端 0ms 防闪烁门控 | 到达标准水位前台 0ms 无感换入，防篡改回溯零幽灵复活，大轮不误杀，紫线排版准确 |
| **PR 5** | 完整度补齐 | `P2-1`（提交时实时 `<subagents>` / `<background-work>` + `recall` 引导）+ `P2-3`（分块递归兜底） | 覆盖极端超长历史与多子代理任务连续性 |

> [!NOTE]
> **CI-first 校验规范**：各 PR 开发期间本地仅执行 `cargo fmt`、`cargo check --lib -p jeikcode-capabilities`、`cd webui && npm run build` 及新增定向单测，全量多平台构建与集成回归交由 GitHub Actions CI 验收；每个 PR 单一职责、独立可回滚。
