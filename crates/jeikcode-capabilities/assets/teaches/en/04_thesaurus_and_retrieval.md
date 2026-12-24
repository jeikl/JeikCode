# 04 - CodeExplore and Thesaurus Guide

## Initialization

Run under an appropriate working directory:

- `jeikcode init`: Incremental index update.
- `jeikcode init --force`: Force index rebuild.

After initialization, the graph updates incrementally automatically; no need to run it frequently.

## Unindexed Workspace Guidance

1. Use `read` to inspect the current workspace layout first.
2. Scenario A, single standalone repo: Run `jeikcode init --force` directly, then retry `code_explore`.
3. Scenario B, multi-repo directory: Do not index unrelated repositories together at the parent root; run `jeikcode init --force` inside each sub-repo instead. If the subdirectories belong to one tightly coupled project, run `jeikcode init --force` at the current root.
4. Scenario C, system-wide directories such as `/`, `/root`, or `~`: Do not call `code_explore`; use `read`, `glob`, or `grep`.

## Retrieval Accuracy & Thesaurus

When domain Chinese terms do not match English code symbols automatically, add thesaurus mappings to improve `code_explore` recall; saving `*.txt` hot-reloads for the next search:

- Project: `<workspace>/.jeikcode/thesaurus/*.txt`, loaded first
- Global: `~/.jeikcode/thesaurus/*.txt`

### Example

Create `.jeikcode/thesaurus/biz.txt`:

```text
风控, 反欺诈, 黑名单 = risk_control, anti_fraud, blacklist
积分商城, 积分兑换 = points_mall, point_exchange
```
