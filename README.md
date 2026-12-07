# NAoi

写博客时用的 S3 图床。文章在 IDE 里写，图片交给 NAoi：拖进窗口或粘贴截图，传到 S3 兼容存储（AWS S3、Cloudflare R2、阿里云 OSS、腾讯云 COS、MinIO 等），Markdown 链接自动复制到剪贴板，回到编辑器直接粘贴。

## 用法

1. 打开设置，添加一个存储：Endpoint、Region、Bucket、Access Key、Secret Key。有自定义域名或 CDN 的话填到「访问域名」，复制出来的链接就用这个域名。
2. 在主窗口「目录」里填这篇文章的目录，比如 `posts/my-article`。
3. 把图片拖进窗口，或者截图后按 `⌘V`。传完后剪贴板里就是 `![name](https://img.example.com/posts/my-article/2026/12/name-1a2b3c4d.webp)`，一次传多张就是一行一张。
4. 以前传过的图在下面的列表里，可以按文件名或路径搜索，点一下复制链接。

其他：

- 上传后复制的格式可以选 Markdown、URL 或 HTML。
- 文件名规则默认 `{dir}/{year}/{month}/{name}-{hash8}.{ext}`，可以改，支持日期、时间、原文件名、内容哈希。同一张图不会重复上传；不同的图撞了名字，会在后面加上哈希，不会覆盖。
- 默认转成 WebP，最长边限制在 1920 像素，每个存储可以单独设置。
- 可以配多个存储，在标题栏切换。
- 密钥只存在系统钥匙串里。

## 安装（macOS Apple Silicon）

从 [Releases](https://github.com/IcyBlue17/NAoi/releases/latest) 下载 DMG，拖进「应用程序」。发行包用 Apple Developer ID 签名并经过 Apple 公证。

也可以用脚本安装，它会下载 DMG，校验 SHA-256、开发者签名和公证，再装到 `/Applications`：

```sh
curl -fsSL https://raw.githubusercontent.com/IcyBlue17/NAoi/main/scripts/install-macos.sh | bash
```

应用启动时会检查新版本，也可以在菜单 NAoi → 检查更新… 里手动检查。

## 从 0.3 升级

0.4.0 起 NAoi 不再是 Markdown 编辑器，文章列表、版本历史和 SSH 远程编辑都去掉了。0.3 里填的 S3 设置和钥匙串里的密钥会自动变成第一个存储，不用重新填。

开发说明见 [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)。
