# 开机自启与远程访问

JeikCode 可以作为常驻后台服务运行在物理机、云服务器、NAS 或软路由上，也可以通过桌面端和 WebUI 的远程访问面板进行管理。

## 桌面端开机自启

打开桌面端右上角的**系统设置**，开启**开机自启**即可。Windows 会以静默托盘方式在登录后启动；macOS 使用 `launchd` Launch Agent。

## CLI 后台服务

在交互式终端中启动服务时，JeikCode 会询问是否注册为系统服务：

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# 等价写法：
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# 列出已安装的 JeikCode 后台服务
jeikcode server list

# 停止并移除指定服务
jeikcode server uninstall <服务ID>
```

确认后，JeikCode 会根据当前平台自动配置：

- **Linux**：注册为 `systemd` 服务；
- **OpenWrt / iStoreOS**：注册为 `procd` 服务；
- **macOS**：注册为用户级 `launchd` Agent；
- **Windows**：注册登录自启任务，并以静默方式启动。

非交互式环境不会弹出配置向导，服务保持前台运行。

## WebUI 远程访问

桌面端和 WebUI 都提供**远程访问**面板，可以配置：

- 监听地址：`127.0.0.1` 或 `0.0.0.0`；
- 端口，默认 `13457`；
- 访问 Token；
- HTTP 或 HTTPS；
- HTTPS 证书方式：局域网自签、自有域名 ACME、自定义 PEM。

开启远程访问后，面板会显示可复制的局域网或公网访问链接。非回环监听默认要求 Token；只有明确关闭鉴权时才允许无 Token 访问。
