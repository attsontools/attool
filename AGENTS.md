# AGENTS.md

个人桌面应用平台（Tauri 2 + Vue 3 + Naive UI）。宿主只内置应用管理、导航、设置和更新；所有业务工具均通过官方 Catalog 作为独立应用按需安装。各应用仓库同时维护独立 Tauri 安装包和签名 `.atpkg`。宿主提供 Host API、验签安装、隔离资源、辅助窗口、快捷键、应用激活和 Native Service supervisor，不持有业务 UI、SQLite schema 或应用运行时。AI、图片、剪贴板等 background service 在页面关闭后继续处理。新 AI 和主图模板使用 app-scoped 全新数据目录，不读取、迁移或清理历史数据。

## 技术栈

| 层 | 选型 |
|---|---|
| 桌面壳 | Tauri 2（Rust 2021 edition） |
| 前端 | Vue 3.5 `<script setup>` + Naive UI 2.44 |
| 构建 | Vite 8 + TypeScript 6 |
| 包管理 | pnpm（`packageManager: pnpm@10.29.3` 锁版本，用 `corepack enable` 自动匹配） |
| 测试 | Vitest 4（无 jsdom，纯逻辑） |
| 本地存储 | rusqlite（bundled SQLite） |
| 图片与录屏 | Catalog `com.attson.image` + background Native Service；原生运行时随应用分发 |
| 更新 | 自研 updater（Ed25519 签名 SHA256SUMS + 平台专用 apply 脚本，覆盖 mac/win/**Linux**） |
| 应用运行时 | PSD、Video、Image、Aria2 runtime 只随对应独立应用分发；宿主只带通用平台运行库 |

## 常用命令

```bash
pnpm tauri:dev      # 开发：起 vite + 拉起桌面窗口
pnpm dev            # 仅前端调试（http://127.0.0.1:1420）
pnpm build          # tsc + vite build
pnpm tauri:build    # 全量打包桌面应用
pnpm test           # vitest run
```

## 工作约定

- **TDD 走逻辑**：composable / theme module / utils 这类纯函数模块先写测试再实现；Vue SFC 与样式改动手动目视验收
- **测试**：colocated `*.test.ts`，`vitest run`。**不引入 jsdom** —— composable 把副作用依赖（storage、document.documentElement）作为参数注入，便于无 DOM 测试
- **commit**：conventional 风格（`feat:` / `fix:` / `chore:` / `docs:` / `refactor:` / `ci:`），中文 / 英文 body 都行；每个 task 完成立即 commit，禁止跨任务积累未提交改动
- **不引入新依赖**，除非有明确必要（图标用内联 SVG、不引 lucide / vicons）
- **不写 emoji**（代码、commit message、文档都不写），用户明确要求时除外
- **少注释**：只在 WHY 非显而易见时写。不要写"做了什么"（代码自解释）、不要引用当前 task / PR 编号
- **风险动作要确认**：destructive git（reset --hard / push --force / branch -D）、影响远端的操作（push / 创建 PR / 合 PR / 打 tag）需要用户明确指示

## 目录速览

```
src/
├── App.vue                      # 顶层：theme switch + AppShell + 工具路由
├── main.ts                      # 仅引样式 + mount
├── styles/                      # tokens.css（设计 token）/ reset.css
├── theme/index.ts               # Naive UI darkOverrides + lightOverrides
├── composables/                 # useTheme / useSidebarState / useLastTool / useUpdater
│                                #   / useFileDrop
│                                #   / usePluginStore（应用 registry / Catalog / 生命周期）
├── components/
│   ├── shell/                   # 外壳：AppShell / Sidebar / Dashboard / ToolIcon
│   │                            #   / SettingsModal / UpdateBanner
│   ├── ui/                      # 通用原子：Panel / Kbd
│   └── plugins/                 # 应用管理、隔离 iframe、Host API 与 Catalog UI
├── types/                       # 平台工具、应用包、Catalog 与生命周期类型
└── utils/                       # 平台辅助逻辑

src-tauri/
├── build.rs                     # 注入 ATTOOL_UPDATE_VERIFY_PUBLIC_KEY 到 OUT_DIR/verify_public_key.pem
├── src/lib.rs                   # 主入口 run() + command 注册 + Aria2 旧库接管标记
├── src/plugin/                  # .atpkg 验签 / Catalog / registry / 生命周期
│                                #   / http_service（Host API 2.x 与 Native Service supervisor）
├── src/updater/                 # 自研 updater：mod / check / verify / download / keys / state
│                                #   / commands / apply/{macos,windows,linux}
│                                #   + scripts/{install-linux.sh, update-windows.bat}（embed）
└── tauri.conf.json              # main 固定窗口 + 签名 plugin 辅助窗口

.github/
├── workflows/build.yml          # CI 矩阵（mac arm/x64 + linux arm/x64 + win x64）+ release job
└── scripts/
    ├── stage-bundles.sh         # 每个 matrix 跑完后打包 updater archive（tar/7z）+ 改名
    └── sign-checksums.mjs       # release job 用 Ed25519 私钥签 SHA256SUMS

docs/spec/                       # 当前态规范（overview / ui-design-system / architecture）
docs/tasks/                      # 本地任务过程稿（intent / roadmap / spec / plan，已 gitignore）
```

## UI 设计语言（一句话版）

**Mono Dark 默认 + Light 可切**，单一 emerald 主色，所有颜色 / 圆角 / 字号走 `var(--*)` token，圆角不超过 12px。详见 `docs/spec/ui-design-system.md`。

## 新增独立应用

1. 在独立仓库实现共享 UI、Standalone/Plugin Adapter，以及需要的 Native Service。
2. 使用固定的 `@attson/plugin-sdk` 提交，产出五平台安装包和 Publisher 签名 `.atpkg`。
3. 在 `.github/catalog/apps.json` 注册来源、权限与精确包策略；通过离线 Root ceremony 授权 Publisher。
4. 如需新平台能力，在 Host API 和 Rust 网关增加精确权限、参数及响应校验；业务逻辑留在应用仓库。
5. 使用 Catalog workflow 验证生产包并签名发布，按 appId 在 `pluginNavigation.ts` 配置导航分组和图标。

不要在 `App.vue` 注册新业务工具或添加内置渲染分支。`builtinTools` 只包含 `app-management`。

## 软件更新（v0.8.5 起自研）

### 客户端

- 前端 `src/composables/useUpdater.ts`：状态机 `idle → checking → {up-to-date | available | error} → downloading → verifying → ready → applying`；订阅 `updater://state` 事件
- 后端 `src-tauri/src/updater/`：
  - `check.rs` 查 GitHub `releases/latest` API，semver 比较，按 GOOS/GOARCH 挑 asset（`AT.Tool_<v>_<arch>.{app.tar.gz | exe.zip | tar.gz}`）
  - `verify.rs` 校验 `SHA256SUMS.sig`（Ed25519 detached）+ 匹配单文件 sha256
  - `download.rs` reqwest 流式下载，边下边算 sha，150ms 节流进度事件；支持 cancel + 断点复用（stage 目录同名文件校验过就跳过）
  - `apply/macos.rs` tar 解 `.app.tar.gz` + rename swap `.app.old` + `open` 拉起
  - `apply/windows.rs` PowerShell Expand-Archive + embed `update-windows.bat`（timeout + 替换主程序 + start）
  - `apply/linux.rs` embed `install-linux.sh`（等父进程死 + tar 解 + 替换主程序 / 失败走 `pkexec` 提权 + `setsid` 分离）
- UI：sidebar 底部齿轮打开 `SettingsModal`；内容区顶部显示 `UpdateBanner`；发现新版点"现在安装"触发 download + apply

### 密钥（Ed25519）

- **公钥**：GitHub Environment `prod` secret `ATTOOL_UPDATE_VERIFY_PUBLIC_KEY`（PKCS8 SPKI PEM 整块）
- **私钥**：Environment `prod` secret `ATTOOL_UPDATE_SIGNING_PRIVATE_KEY`（PKCS8 PEM 整块），**必须离线备份**
- **注入方式**：`build.rs` 从环境变量读，写到 `$OUT_DIR/verify_public_key.pem`；`updater/keys.rs` 用 `include_str!()` 嵌入。**空串等价于禁用 updater**，dev build 自动走这条
- **CI 签名**：release job 里 `node .github/scripts/sign-checksums.mjs SHA256SUMS`，用 stdlib `crypto.sign('ed25519')`
- 生成一对新密钥（本机跑，不要在 Claude 会话里）：
  ```bash
  node -e "
    const c = require('crypto');
    const { publicKey, privateKey } = c.generateKeyPairSync('ed25519');
    console.log(publicKey.export({ type: 'spki', format: 'pem' }).trim());
    console.log(privateKey.export({ type: 'pkcs8', format: 'pem' }).trim());
  "
  ```

### Release 产物（v0.8.5+ 每次发版）

```
SHA256SUMS                      # <sha>  <filename> 每行一条
SHA256SUMS.sig                  # base64 单行 Ed25519 detached sig

AT.Tool_<v>_arm64.dmg           # 用户下载
AT.Tool_<v>_amd64.dmg
AT.Tool_<v>_amd64.exe           # Windows NSIS installer
AT.Tool_<v>_amd64.deb           # Linux
AT.Tool_<v>_arm64.deb

AT.Tool_<v>_arm64.app.tar.gz    # updater 归档（macOS .app 打包）
AT.Tool_<v>_amd64.app.tar.gz
AT.Tool_<v>_amd64.exe.zip       # updater 归档（Windows exe + 空的旧 updater 兼容占位）
AT.Tool_<v>_amd64.tar.gz        # updater 归档（Linux 二进制 + layer-shell 运行库）
AT.Tool_<v>_arm64.tar.gz

```

**Linux 覆盖**：v0.8.5 起 Linux `.deb` 装的用户也走 in-app 升级；`install-linux.sh` 覆盖 `/usr/bin/attool` 通过 `pkexec` 提权，无 pkexec 环境会友好报错并要求手动 `sudo mv`。

## 发布流程

1. 在 main 上把功能合并 + push
2. 直接打 tag + 推（**v0.8.8 起 CI 会自己把 `github.ref_name` 同步到 `package.json` / `tauri.conf.json` / `Cargo.toml`**，人手不用改这三处版本号）：

   ```bash
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

   如果要写 tag message，用 `git tag -a vX.Y.Z -m "..."`；annotate 与否 CI 都能拾取。

3. tag push 触发 `.github/workflows/build.yml`：

   - **build job（matrix × 5）**：每个 runner 先跑「Sync version from git tag」步骤，把 `github.ref_name` 去掉 `v` 前缀写入三个版本号文件；然后 `pnpm tauri build --target <triple>`，跑完 `stage-bundles.sh` 把 dmg/deb/exe 复制到 `runner.temp/stage` 并**同时打包 updater archive**（macOS 用 `tar` 打 `.app`；Windows 用 `7z` 打 exe；Linux 用 `tar` 打二进制与 layer-shell 运行库），上传成 artifact
   - **release job（单 ubuntu，`environment: prod`）**：下载所有 artifact 到一个目录 → `find` 生成 `SHA256SUMS` → `sign-checksums.mjs` 签成 `.sig` → `gh release create` 直接发布正式 release（不再走草稿）

4. 全部跑完后 GitHub Releases 会直接公开正式 release。文件名应该正好是上面 §Release 产物列的 12 个

5. release 公开后约 5 分钟（GitHub CDN 缓存），装着旧版的客户端启动 5 秒就会看到 banner

如果 CI 失败：
- 取消 stuck run（`gh run cancel <id>`）
- 删除 release（`gh release delete vX.Y.Z --yes`）
- 删除 tag 本地+远端（`git tag -d vX.Y.Z && git push origin :refs/tags/vX.Y.Z`）
- 修代码、push 到 main、重新打同名 tag

## 已知遗留

- 字体没打包，依赖系统字体栈（`-apple-system / SF Pro Text / PingFang SC / Inter / Segoe UI`）
- v0.8.4 及以前的用户**无法自动升到 v0.8.5**（老 tauri-plugin-updater 查 `latest.json`，已下线）—— 必须手动下载 v0.8.5 安装包装一次
- v0.8.5 / v0.8.6 / v0.8.7 用户装机 updater 里 `body: null` 的 GitHub Releases JSON 解析失败，也**无法自动升到 v0.8.8+**（Rust 侧 body: String 不接受 null）—— 必须手动下载 v0.8.8 或更新版本装一次，之后 in-app 更新恢复
- HTTP 独立应用的 SSE / WebSocket 消息**不落库**，只驻 Native Service 内存 buffer（2000 条 · 5 MB），关 tab 即清；如需回顾必须自己复制导出

## 不要做

- 不要在组件里写散装 hex 色、`rgba(...)`、不在 token 列表里的 `border-radius`
- 不要在 `<style scoped>` 里复制粘贴另一个组件的样式（应该走 token + 共享 class，或者放到 `src/styles/*.css`）
- 不要把 `--bg-base` / `--text` 等 dark 假设硬写进选择器（应该让 `[data-theme=light]` 自动接管）
- 不要在 `src/App.vue` 里塞业务逻辑 —— 当前只保留路由与平台装配；新增工具走独立组件
- 不要把 Aria2 内置 UI、下载 commands、宿主 SQLite owner 或 bundled runtime 加回来；下载只通过 Catalog 应用、Host activation、Host API 2.x 和 Native Service 提供
- 不要把 Video 内置 UI、解析 commands、平台 parser 或 yt-dlp/QuickJS runtime 加回来；视频只通过 Catalog 应用和 Native Service 提供
- 不要把 HTTP 内置实现、宿主 HTTP SQLite owner 或旧 Tauri commands 加回来；HTTP 只通过 Catalog 应用、Host API 2.x 和 Native/Data Service 提供
- 不要把图片、截图、钉图、录屏内置 UI、commands、快捷键、历史数据 owner 或 Tesseract/GStreamer runtime 加回来；图片只通过 Catalog 应用、Host API 2.x、通用辅助窗口与 background Native Service 提供
- 不要把 Network、AI、Template 的业务 UI、commands、数据 owner、提供商实现或 PSD runtime 加回宿主；它们只通过 Catalog 与 Native Service 提供
- 不要把"电商图片处理"功能加回来（已弃，独立主图模板应用覆盖该场景）
- 不要重新引入 `tauri-plugin-updater` / `tauri-plugin-process` —— 已被自研 updater 替代

Windows updater archive 保留空的 `sidecar/psd-bridge.exe`，仅供 v0.8.44 旧 updater 检查路径；它不是可执行运行时，新 updater 不复制或调用它。不要重新打包实际 PSD bridge。
