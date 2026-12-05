# NAoi
Just a blog writer

## 安装（macOS Apple Silicon）

```sh
curl -fsSL https://raw.githubusercontent.com/IcyBlue17/NAoi/main/scripts/install-macos.sh | bash
```

从 0.2.0 起，应用启动时会检查新版本，也可以在菜单 NAoi → 检查更新… 里手动检查，确认后自动下载、校验、替换并重启（走的是同一个脚本）。旧版本更新也可以再跑这一行。脚本从最新 Release 下载 DMG，校验 SHA-256 和签名证书，再装到 `/Applications`。用这种方式安装不会带隔离标记，每次更新 Gatekeeper 都不会再问。

所有版本都用同一张自签证书签名（SHA-1 `6EA0A3B8DA57D0FB285074A2D912E7F068F31EBB`），钥匙串里保存的 S3 和 SSH 密码升级后照常可用。

直接从浏览器下载 DMG 也可以，但浏览器下载的文件会被 Gatekeeper 拦一次，需要到 `系统设置` > `隐私与安全性` 里点 `仍要打开`，每个新版本都要点一次。
