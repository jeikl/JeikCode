# 04 - CodeExplore 与词林配置指南

## 初始化

在合理的工作目录下执行：

- `jeikcode init`：增量更新索引。
- `jeikcode init --force`：强制重建索引。

初始化后图谱会自动增量更新，无需频繁执行。

## 未建立索引时的使用指引

1. 先用 `read` 查看当前工作目录结构。
2. 场景 A，单一独立代码仓库：直接运行 `jeikcode init --force` 建立索引后重新调用 `code_explore`。
3. 场景 B，多项目综合目录：不要在多仓库根目录建全局索引，避免噪音、符号混淆和性能损耗；分别进入各独立子仓库运行 `jeikcode init --force`。若子目录属于同一紧密协同项目的前后端模块，则直接在当前目录执行 `jeikcode init --force`。
4. 场景 C，系统大范围目录如 `/`、`/root`、`~`：不要再调用 `code_explore`，改用 `read`、`glob`、`grep`。

## 检索准度与词林

当业务中文术语与代码英文符号无法自动对应时，配置词林文件即可提升 `code_explore` 召回准度；保存 `*.txt` 后自动热重载，下次检索生效：

- 项目级：`<workspace>/.jeikcode/thesaurus/*.txt`，优先加载
- 全局级：`~/.jeikcode/thesaurus/*.txt`

### 示例

新建 `.jeikcode/thesaurus/biz.txt`：

```text
风控, 反欺诈, 黑名单 = risk_control, anti_fraud, blacklist
积分商城, 积分兑换 = points_mall, point_exchange
```
