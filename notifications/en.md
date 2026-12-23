## Welcome to the Latest JeikCode

For the best experience, we **strongly recommend upgrading to v7.7.0 or later**.

Key highlights of this release:

- **Major stability improvements**: Fixed a wide range of WebUI, TUI, and pre-compaction bugs for much more reliable operation.
- **Shared terminal input control**: Added two-way handoff between the model and the user for interactive terminal input, making manual prompts and approvals smooth and predictable.
- **Full-lifecycle consistency**: Unified session, task, and multi-view state synchronization, delivering a major leap forward in automation, long-running workflows, and concurrent execution.

### Real-World Long-Running Test

In real-world testing with **DeepSeek-V4.1-flash-1214**, JeikCode ran a continuous **~3-hour** long-running task with strong results and scheduling performance:

- Effectively filled idle gaps between tool executions by running independent tasks concurrently;
- Maintained strong task continuity across repeated context compactions.

### Recommended Settings

#### 1. Tools & Timeouts

![Recommended tools and timeouts settings](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-timeouts.png)

| Setting | Recommended Value |
| :--- | :--- |
| Bash process wakeup ladder | `60 s → 120 s → 240 s` |
| Interactive terminal check interval | `30 s` |
| Response header timeout | `240 s` |
| First-token timeout | `240 s` |
| Max phase-transition timeout | `360 s` |

#### 2. Context & Compaction

![Recommended context and compaction settings](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-compaction.jpg)

| Setting | Recommended Value | 1M Window Preview (980K Effective Input) |
| :--- | :--- | :--- |
| Standard compaction watermark | `88%` | `862.4K` |
| Pre-compaction lead | Auto | `-48K` (starts at `814.4K`) |
| Max watermark during pre-compaction | `95%` | `931K` |
| Grace wait after exceeding max watermark | `10 s` | — |
| Compaction summary total timeout | `600 s` | — |
| Fresh conversation floor ratio | `13%` | `≥ 127.4K` |

Thank you for your continued support and feedback.
