# NAoi
Just a blog writer

## 安装（macOS Apple Silicon）

```sh
curl -fsSL https://raw.githubusercontent.com/IcyBlue17/NAoi/main/scripts/install-macos.sh | bash
```

从 0.2.0 起，应用启动时会检查新版本，也可以在菜单 NAoi → 检查更新… 里手动检查，确认后自动下载、校验、替换并重启（走的是同一个脚本）。旧版本更新也可以再跑这一行。脚本从最新 Release 下载 DMG，校验 SHA-256、开发者签名和 Apple 公证，再装到 `/Applications`。

从 0.3.0 起，发行包用 Apple Developer ID 签名并经过 Apple 公证，直接从浏览器下载 DMG 拖进「应用程序」即可打开，Gatekeeper 不再拦。

从 0.2.0 或更早版本升级：旧版本只认之前的自签证书，应用内更新会提示签名不符。请手动装一次，再跑一遍上面那行命令，或者下载 DMG 覆盖安装。证书换了，第一次打开时 macOS 会问一次能否读取钥匙串里保存的 S3 和 SSH 密码，选「始终允许」即可，之后的版本不会再问。
