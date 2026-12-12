# Envo IP 网络线路优选

[English](README.md)

Envo IP 从当前设备的网络测量 Cloudflare 和 GitHub 的候选 IP，通过 HTTPS、下载测速或 SSH 主机密钥验证选择线路。测速结果只反映测试时的网络状况。

## Windows 客户端

从 [GitHub 发布页](https://github.com/lemonhub-io/envo-ip/releases) 下载 Windows 11 x64 安装包或便携版。安装时可选择简体中文。便携版请完整解压，首次运行时跟随 Windows 显示语言。两种版本均包含 Rust 测速引擎和 .NET 运行时。

旧版 Envo 可直接通过安装程序升级，继续使用原安装目录、设置和测速记录。

打开 **设置 → 偏好设置 → 语言**，选择简体中文、English 或跟随系统，再点击 **保存设置** 即可切换。界面、托盘菜单、测速状态和常见错误会随语言切换。原始诊断详情可用于排查问题。

- **概览**显示最近测速、下载速率历史和各服务的验证结果。
- **Cloudflare**支持自适应、快速或全量扫描，可设置下载地址和自定义 IP 网段。结果列表支持筛选、复制 IP 和导出 JSON。
- **GitHub**默认扫描核心服务并跳过 Gist。可在设置中选择全部服务、添加主机名或指定种子 IP。SSH 验证需要 Windows OpenSSH 客户端。
- **设置**可按两种服务分别启用定时扫描。关闭窗口后，启用的计划会继续在托盘运行。通过托盘菜单的 **退出 Envo IP** 停止任务。
- **Hosts 管理**可查看或撤销由 Envo IP 写入的映射。手动写入需要管理员授权。自动写入需开启 **自动写入已验证的线路**，并保持 Envo IP 以管理员身份运行。

设置、最新报告和历史保存在 `%LOCALAPPDATA%\Envo`。Cloudflare 的 hosts 映射仅用于实际测速的域名。GitHub 只写入已确认提速或可用的备用线路。

## 命令行

从源码构建需要 Rust 1.90 或更新版本。Linux x86-64 可从 [GitHub Actions](https://github.com/lemonhub-io/envo-ip/actions/workflows/linux.yml) 下载构建产物。

```sh
cargo install --locked --path .
envo scan --output envo.json
envo watch --interval 30m --output envo.json
envo github scan --all-services --exclude-gist --output envo-github.json
```

首轮 Cloudflare 扫描覆盖公开 IPv4 网段。后续扫描会参考同一 HTTPS 源站的路由历史，同时保留部分采样预算探索其他网段。检测到当前网络位于中国大陆时，优先选用香港、东京、大阪、新加坡、首尔和台北的接入点，这些接入点都不可用时才回退到其他地区。使用 `--full-scan` 刷新全量覆盖。报告中的 `selected_ip` 为最终优选地址，`best_ip` 为实测下载速率最高的地址。可使用 `--url` 指定自己的 HTTPS 下载地址。

```sh
sudo envo watch --interval 30m --host edge.example.com --url https://edge.example.com/test.bin
sudo envo github watch --interval 30m --exclude-gist --apply-hosts
sudo envo clear-hosts --host edge.example.com
```

撤销映射前先停止相应的定时任务。Envo IP 只改写由它管理的 hosts 区块，遇到区块外的同名映射会报告冲突。命令详情可运行 `envo --help` 或查看 [英文技术文档](README.md)。
