# 更新与卸载

桌面版、浏览器异地环境和命令行无头环境都支持多版本更新与回退。Windows、macOS、Linux 使用同一套命令。提示语言跟随 JeikCode 的界面语言（简体中文、英文、越南文）。

## 桌面版与 WebUI

点击右上角的更新，选择**正式版**或**预览版**，查看版本说明并安装。桌面端还可以选择：

- **快速热更新内核**：只替换核心服务与界面；
- **全量更新桌面端**：下载并安装完整桌面客户端，同步更新外壳与内核。

更新完成后页面会自动刷新。手机、另一台电脑或其他网络里的浏览器打开同一服务时，更新和回退方式相同。

### 下载源、镜像持久化与停止更新

- **下载源切换与测速**：在更新弹窗中可直接切换**全球**与**中国大陆**下载源，对内置推荐镜像（`https://v4.gh-proxy.org` 首选、`https://gh-proxy.org`、`https://v6.gh-proxy.org`、`https://g.blfrp.cn`）及自定义镜像自动测速并记忆选择。
- **公告与下载分流**：版本号与更新公告仍统一从官方接口 `https://jeikcode.top/api/releases` 拉取；实际清单与安装包下载优先走所选镜像，并在异常时自动回退官方源。
- **停止更新**：下载过程中（即使停在 0%）可随时点击**停止更新**，强制终止传输、清理暂存不完整文件并恢复下载源切换。
- **安装即自动写入配置**：通过 `-Mirror`、`--mirror` 或 `JEIKCODE_MIRROR` 完成镜像安装后，脚本会自动在 `~/.jeikcode/config.toml` 顶部持久化写入 `update_region`、`update_mirror` 与 `update_custom_mirrors`，WebUI、桌面端、TUI（`/update`）与 CLI（`up`、`down`、`update`）全局共用。

## 命令行

无头服务器上直接执行下面的命令即可，不需要桌面窗口。需要跳过配置确认时加上 `-y`。

### 查看已发布的版本

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` 与 `list main` 列出正式版。`list beta` 列出预览版。最新一条标为 `latest`，当前正在运行的版本标为 `current`。

### 更新到较新版本

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`、`update`、`upgrade` 是同一命令。不写通道时安装最新正式版。`up main` 安装最新正式版；后面写版本号则安装该正式版。`up beta` 安装最新预览版；后面写版本号则安装该预览版。`--main` 与 `--beta` 也可以放在 `upgrade` 后面。

目标版本不比当前版本新时，命令会提示改用 `down`。

### 安装指定版本或更旧的版本

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` 与 `downgrade` 是同一命令。必须写明通道和版本号。

### 回到磁盘上的上一版

```bash
jeikcode rollback
```

与本机保留的上一版备份对调，不需要重新下载。`jeikcode up rollback` 作用相同。

## 卸载

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall`：交互引导。程序和 PATH 项一定会移除，并询问是否保留用户配置。
- `jeikcode uninstall simple`：只删除程序和 PATH 项，保留用户配置。没有提问，适合脚本和 AI。
- `jeikcode uninstall all`：删除程序、PATH 项和全部用户配置。没有提问，适合脚本和 AI。

用户配置位于用户主目录下的 `.jeikcode`（Unix 上即 `~/.jeikcode`）。设置了 `JEIKCODE_HOME` 时，以该目录为准。`simple` 和 `all` 会先结束其他正在运行的 JeikCode 进程，再删除程序。
