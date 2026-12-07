# NAoi 开发参考

NAoi 是写博客时用的 S3 图床客户端，用 GPUI 写。文章在 IDE 里写，NAoi 只管图片：拖进来或粘贴截图就上传到 S3 兼容存储，按规则起文件名，上传完把 Markdown 链接放进剪贴板；以前传过的图可以搜到，再点一下复制链接。

0.4.0 之前 NAoi 是一个 Markdown 编辑器，带文章列表、版本历史、SSH 远程编辑。这些在 0.4.0 全部删掉了，只留下 S3 图床。

本文档是开发时的唯一参考。文档没写到的地方，按第 0 节处理。

---

## 0. 开发守则（必读）

### 0.1 有不懂的，立刻问

任何设计上的问题，包括但不限于：界面长什么样、文案怎么写、交互怎么走、某个功能要不要做、做到什么程度、两个方案选哪个，**一律先问，不要自己决定，不要先写出来再说**。

判断标准很简单：只要这件事用户会看到、会感觉到，或者会影响文件夹里的内容，就是设计问题，就要问。

纯内部实现（模块怎么拆、变量怎么命名、用什么数据结构）可以自己决定，但如果会影响依赖选型或性能目标，也要问。

### 0.2 禁止 AI 腔

适用于界面文案、代码注释、文档、提交信息，全部适用。

禁止以下写法：

1. **用中点或类似符号串联短语**。例如 `1,204 字 · 草稿 · YAML`、`快速 · 轻量 · 优雅`。界面里任何地方都不允许出现 `·` 作为分隔符。需要并列显示的信息，用间距或者 1px 竖线分隔，或者干脆只显示一项。
2. 营销词和空洞形容词：赋能、无缝、极致、丝滑、优雅地、一站式、全方位、打造、助力、沉浸式。
3. 装饰性 emoji，以及 ✅ ❌ 🚀 这类符号当列表前缀。
4. 感叹号。
5. 套路句式："不是……而是……"、"让……更……"、"只需……即可……"、"真正的……"。
6. 三连排比、对仗标题。

文案要求：说清楚就行，越短越好，像一个普通人写给自己看的。拿不准的文案，先问。

### 0.3 不要做重

整体要轻，不要花里胡哨。不加动画特效，不加渐变，不加装饰图形，不加没被要求的功能。想加任何东西之前先问。

### 0.4 许可

项目使用 MIT 许可。

GPUI 本身是 Apache-2.0，可以用。Zed 编辑器里的 `ui`、`theme`、`editor`、`git_ui` 等 crate 是 GPL-3.0，**不能复制它们的代码**，只能参考它们的设计。所有引入的依赖必须是 MIT、Apache-2.0、BSD、Zlib、OFL（字体）这类宽松许可，引入前检查。

---


---

## 1. 产品定义

### 1.1 做什么

- 拖拽图片到窗口、选择文件、或在窗口里按 `Cmd+V`（其他平台 `Ctrl+V`）粘贴截图或复制的图片文件，上传到当前存储
- 输入框有焦点时，剪贴板里是图片或文件也直接上传；是文字就照常粘贴文字
- 上传前按设置转 WebP、限制最长边（GIF 不动）
- 文件名按规则生成，规则里能用的变量见 1.3
- 一次上传的所有图片传完后，把链接按「上传后复制」的格式（Markdown、URL、HTML 三选一）一行一张放进剪贴板
- 下方列表是当前存储里的所有图片，NAoi 自己传的能显示原文件名，可以按文件名和路径搜索；点一行复制默认格式，行尾按钮复制 Markdown 或 URL，删除要点两次
- 可以配多个存储，标题栏切换；每个存储有自己的 Endpoint、Region、Bucket、访问域名、文件名规则和图片处理设置
- 启动时检查更新（只在 macOS 发行包里提示），菜单里也能手动检查

### 1.2 不做什么

- 不编辑 Markdown，不管文章文件夹
- 不支持 WebDAV、SFTP、SSH 等其他存储
- 不做相册、标签、图片编辑
- 不嵌入 WebView，不引入 JS 引擎
- 不做插件系统、账户、云同步、AI 功能

### 1.3 文件名规则

默认 `{dir}/{year}/{month}/{name}-{hash8}.{ext}`。

| 变量 | 含义 |
|---|---|
| `{dir}` | 主窗口「目录」框里填的路径，比如文章的 slug，可以留空 |
| `{name}` | 原文件名（不含扩展名），转小写，字母数字以外的字符换成 `-`；粘贴的截图是 `image` |
| `{year}` `{month}` `{day}` | 本地日期 |
| `{hour}` `{minute}` `{second}` `{timestamp}` | 本地时间，`{timestamp}` 是 Unix 秒数 |
| `{hash}` `{hash8}` | 压缩后内容的 SHA-256，全长或前 8 位 |
| `{ext}` | 压缩后的扩展名 |

空路径段会去掉，`.` 和 `..` 不允许出现。

上传前先 `HEAD` 这个 key。对象上有 `x-amz-meta-naoi-sha256` 且和这次一样，或者规则里带哈希，就认为是同一张图，不再上传。不一样的话在文件名后面加 `-{hash8}` 再试一次，绝不覆盖别人的文件。

### 1.4 存储和本地文件

- 设置：`<config_dir>/naoi/settings.json`，`profiles` 里每项是一个存储。0.3 的单个 `s3` 设置第一次读取时变成 id 为 `default` 的存储
- 密钥只存系统钥匙串，服务名 `io.naoi.s3`（`default` 存储，和 0.3 相同）或 `io.naoi.s3.<id>`，永远不写进 JSON
- 上传记录：`<data_dir>/naoi/history/<id>.json`，保存原文件名、尺寸和时间，最多 5000 条
- 缩略图：`<data_dir>/naoi/thumbs/`，按 URL 的哈希命名，160px PNG
- 列表的来源是 `ListObjectsV2`，前缀取文件名规则里第一个变量之前的固定部分，最多读 50 页。bucket 里有但记录里没有的图照样显示；记录里有但 bucket 里没有的会被去掉

---

## 2. 技术选型

| 用途 | 选型 | 备注 |
|---|---|---|
| UI 框架 | GPUI（通过 `gpui-kit`） | 版本在 Cargo.lock 锁死，升级前先问 |
| 基础组件 | gpui-component | 输入框、菜单栏 |
| S3 | `rusty-s3` + `reqwest` | 不用 aws-sdk-s3，太重 |
| 图片处理 | `image` + `image-webp`（纯 Rust） | 转 WebP、缩放、缩略图 |
| 密钥存储 | `keyring-core` + 各平台原生 Store | |

crate 划分：

```
naoi-app    窗口、上传流程、列表、设置、菜单、自动更新
naoi-s3     S3 设置、文件名规则、上传、列举、删除、压缩、钥匙串
naoi-theme  日间和夜间配色
```

---

## 3. 界面

- 一个窗口，默认 820 x 680，最小 560 x 480。macOS 透明标题栏，左侧留 76px 给系统窗口按钮
- 标题栏：`NAoi`、1px 竖线、各存储的名字（点击切换），右侧「夜间/日间」和「设置」
- 上方是虚线框的上传区，下面一行是「目录」输入框和「上传后复制」的三个格式
- 上传中和失败的图片在上传区下面一行一张，失败的可以重试或移除
- 再往下是搜索框、数量、刷新按钮，然后是图片列表，每行 60px：44px 缩略图、文件名、完整 key、大小和时间、按钮
- 最底下一行状态栏显示刚做完的事（3.5 秒后消失），平时显示「上传到 <访问域名>」
- 设置是一个居中的面板，左边「存储」「通用」两个分类，底部「取消」「保存」，Esc 关闭

### 3.1 配色

冷色、中性，不用暖色。两套主题在 `crates/naoi-theme/themes/`：

| 名称 | 日间 | 夜间 |
|---|---|---|
| bg 窗口背景 | `#F5F6F8` | `#15171C` |
| bg_surface 卡片、输入框 | `#FFFFFF` | `#1C1F26` |
| bg_hover | `#ECEEF2` | `#262A33` |
| border | `#DFE2E8` | `#2D323C` |
| text | `#1E2329` | `#E4E7EC` |
| text_muted | `#6A7280` | `#8A92A0` |
| accent | `#3567D6` | `#6D9AF2` |
| success | `#2E7D5B` | `#5BB287` |
| danger | `#C2413B` | `#E2716A` |

字体统一用内置的 JetBrains Mono，中文走系统回退。

### 3.2 快捷键

| 操作 | macOS | 其他 |
|---|---|---|
| 上传剪贴板里的图片 | `Cmd+V` | `Ctrl+V` |
| 选择图片上传 | `Cmd+O` | `Ctrl+O` |
| 刷新列表 | `Cmd+R` | `Ctrl+R` |
| 搜索 | `Cmd+F` | `Ctrl+F` |
| 设置 | `Cmd+,` | `Ctrl+,` |
| 关闭设置、取消删除、清空搜索 | `Esc` | `Esc` |

---

## 4. 测试

- `naoi-s3/tests/s3_integration.rs` 起一个本地假 S3，覆盖上传、去重、重名改名、列举、下载、删除、错误
- `naoi-app/src/tests.rs` 用 GPUI 测试窗口点界面：没有存储时的引导、拖拽上传、粘贴截图、搜索复制删除、切换存储、设置
- CI 里还会用 Xvfb 跑 `--smoke-test`

---

## 5. 菜单栏

macOS 用系统菜单栏：NAoi（关于、检查更新、设置、服务、隐藏、退出）、文件（选择图片上传、上传剪贴板里的图片、刷新列表、关闭窗口）、编辑（撤销到全选，作用于输入框；搜索）、视图（存储子菜单、切换主题）、窗口、帮助。其他平台在标题栏里画同样的菜单。

---

## 6. CI 与 macOS 打包

- `.github/workflows/ci.yml` 在每次提交和 PR 时运行 `linux-check`（反 AI 腔与依赖许可检查、`clippy`、工作区测试、Xvfb 无头启动测试）和 `macos-arm64-dmg`（仅构建 Apple Silicon `aarch64-apple-darwin` 发行包与 `.dmg` 镜像，推送 `v*` 标签时自动发布 GitHub Release）。
- `scripts/package-macos-dmg.sh` 结合 `macos/Info.plist` 与 `assets/icons/NAoi.png` 生成 `NAoi.app` 和压缩 `.dmg`，固定包标识为 `io.github.icyblue17.naoi`，用 Developer ID Application 证书加 Hardened Runtime（`--options runtime`，权限清单 `macos/NAoi.entitlements` 为空）和时间戳签名。签好后用 `codesign --verify -R=<要求>` 核对：Apple 签发的 Developer ID 证书、团队 ID 等于 `APPLE_TEAM_ID`、包标识一致。
- 指定要求用 codesign 默认生成的那条（Developer ID 锚点 + 团队 ID + 包标识），不钉证书指纹，所以证书续期或重新签发后钥匙串授权照常有效，只要团队不变。
- 签名和公证凭据只放在 GitHub Secrets：`MACOS_CERT_P12`（Developer ID Application 证书加私钥导出的 .p12，base64）、`MACOS_CERT_PASSWORD`、`APPLE_TEAM_ID`，以及 App Store Connect API 密钥 `APPLE_API_KEY_P8`（.p8 文本或其 base64）、`APPLE_API_KEY_ID`、`APPLE_API_ISSUER_ID`（个人密钥可留空）。
- `scripts/macos-import-cert.sh` 建临时钥匙串、补装 Developer ID 中间证书、导入 .p12，核对证书团队等于 `APPLE_TEAM_ID`，证书过期直接失败，剩不到 180 天时给出警告。
- `scripts/macos-notarize.sh` 用 `notarytool submit --wait` 提交 DMG，无论成败都打印 `notarytool log`，未通过即失败；通过后 `stapler staple`（失败重试），再跑 `stapler validate`、`spctl` 评估 DMG 和其中的 `NAoi.app`，最后重算 `.sha256`。它还核对 `scripts/install-macos.sh` 里的 `TEAM_ID` 与 `APPLE_TEAM_ID` 一致。
- `scripts/install-macos.sh`（也编译进应用做应用内更新）用 `codesign --verify --deep --strict -R=<要求>` 让 codesign 实际核对证书链和团队 ID，并用 `spctl` 确认已公证。不要改回在 `codesign -d -r-` 输出里 grep：那段文字是签名者自己写的指定要求，可以伪造。
- 0.2.0 及更早版本用自签证书 `NAoi Code Signing`（SHA-1 `6EA0A3B8DA57D0FB285074A2D912E7F068F31EBB`），它们内置的更新脚本只认这张证书，无法应用内升级到 Developer ID 版本，需要手动安装一次。
