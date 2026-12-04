# 概述

## 是什么

attool 是一个个人使用的桌面工具集合，运行在 Tauri 2 上。前端 Vue 3 + Naive UI，后端 Rust。平台元数据本地存储；应用自行管理业务数据与所需网络访问，宿主通过 GitHub Releases 和签名 Catalog 更新。

## 当前应用形态

平台只保留固定的“应用管理”入口，以及首页、导航、设置和更新。`src/App.vue` 的 `builtinTools` 只含 `app-management`，所有业务工具从已安装且启用的签名应用派生，无需重启平台。停用或卸载后入口消失，平台不提供内置回退，也不会自动安装替代应用。
### 应用管理与独立应用

- “应用管理”（`id: app-management`）位于侧栏“平台”分组，展示 Catalog、已安装应用和操作历史，支持本地 `.atpkg` 预览、权限确认、安装、停用、启用、卸载、筛选和安装历史。
- 平台只接受签名有效、文件 hash 完整、target 匹配且 Host API 兼容的包。Host 为每个插件窗口创建独立的随机 loopback origin，经带令牌的短期资源 session 提供已验签 entry 与静态资源；iframe 只能通过版本化 Host API 调用公共桌面能力，关闭、失败或重载时撤销资源 session。
- Codec、Text、Generator、Time 与 JSON 均为从平台完全外置的双制品应用：`atcodec`、`attext`、`atgenerator`、`attime`、`atjson` 仓库分别生成独立 Tauri 安装包和对应插件包。平台不再包含五者的内置实现，安装的插件是唯一入口。
- 官方 Catalog 由 AT Tool 主仓维护并签名，平台可按当前 OS/架构远程安装和主动升级多个官方应用；新版本先进入 `pending`，健康检查与原子切换通过后成为 `current`，失败时保留或恢复上一可用版本。
- HTTP 已完全外置为 `com.attson.http`：`athttp` 独立版和官方 Catalog 插件复用同一 UI、请求核心与 `${app_data_dir}/http/http.sqlite3`，由单一 Native/Data Service 提供请求、长连接和数据 API。平台只保留 Host API 2.x 桥接和 service supervisor，不再包含内置 HTTP UI、Store、Tauri commands 或 SQLite owner。
- 剪贴板已完全外置为 `com.attson.clipboard`：`atclipboard` 独立版和官方 Catalog 插件复用同一 UI 与 `${app_data_dir}/clipboard`，由单一 background Native Service 持有历史、监听和快捷键。平台只保留 Host API 2.x、service supervisor、签名辅助窗口及通用系统剪贴板写入，不再包含内置剪贴板 UI、commands、SQLite owner 或固定历史/预览窗口。
- 下载工具（内部兼容 ID `com.attson.aria2`）已完全外置：`ataria2` 独立版和官方 Catalog 插件复用同一 UI、`${app_data_dir}/aria2/aria2-tasks.sqlite3` 与固定 Aria2 runtime。平台只保留 Host API 2.x、service supervisor、包校验、动态入口、视频 activation 和旧根库 capability marker，不再包含内置下载 UI、commands、SQLite owner、事件或 aria2c runtime。
- 视频已外置为 `com.attson.video`，独立版与插件复用 `atvideo-service` 和应用自持的 YouTube runtime；Host activation 可把链接交给动态 Aria2。宿主视频 UI、四平台 parser、commands、yt-dlp/QuickJS 与运行时准备流程均已移除。
- 网络、AI 与主图模板分别由 `attsontools/atnetwork`、`attsontools/atai`、`attsontools/attemplate` 提供双制品。宿主只保留 `host.network.diagnostics`、`host.ai.chat`、`host.template.project` 的受控桥接，不包含诊断实现、模型提供商、模板编辑器、渲染器、SQLite owner 或 PSD sidecar。
- AI 与模板使用 `${app_data_dir}/native-services/com.attson.ai` 和 `${app_data_dir}/native-services/com.attson.template` 新目录；本次改造不读取、迁移、备份或清理旧 `ai`、`ai-attachments`、`ecommerce` 数据。
- 图片已外置为 `com.attson.image`：当前生产 Catalog 提供 `0.1.0-alpha.3`。宿主移除图片、截图、钉图和录屏的内置页面、commands、快捷键、固定窗口与 Tesseract/GStreamer runtime，只保留精确的 Image Host API、资源令牌、签名辅助窗口和后台服务监督。旧 `image` / `recording` 导航仅在应用已安装且启用时进入动态应用，否则留在首页；不自动安装，也不读取、迁移或清理历史图片数据。生产包的部分后端生命周期已验证，真实捕获、音频、系统权限和跨平台交互验收仍单独跟踪。
- 插件平台支持页面关闭后继续连接的 `background` Native Service，以及由 manifest 声明、宿主隔离承载的底部面板、居中对话框、全屏浮层和钉图辅助窗口。后台连接首次失败或意外断开不会阻止平台启动，而会在应用仍启用时按有界退避自动恢复；停用、卸载和显式断开会停止恢复。应用入口和管理页会显示 `recovering` 等连接状态、稳定错误码与关联 ID。

下面列出主要独立应用；平台代码只维护公共能力和契约。

### 下载工具（内部兼容 ID `com.attson.aria2`）

- 通过官方 Catalog 安装；启用后动态工具 ID 为 `plugin:com.attson.aria2`，停用或卸载后入口消失，平台不提供内置回退或自动安装。
- `ataria2-service` 独占 `${app_data_dir}/aria2` 下的任务库、进程和取消句柄，提供批量 URL、分片、多连接、实时进度、取消、重试、打开目录、删除和历史清理。
- Host API 2.x 在既有 `host.download.tasks` 权限下精确开放 `download.settings.get` 与 `download.settings.update`；设置 UI、校验和持久化由独立应用及其 service 负责，未知设置方法仍被拒绝。
- 首次接管旧 `${app_data_dir}/aria2-tasks.sqlite3` 前要求宿主写入 `takeover-capability-v1`；宿主只检查旧库是否存在并幂等写 marker，不打开、迁移或改写 SQLite。
- 独立视频应用通过固定 `com.attson.video → com.attson.aria2` 的 `download.urls` v1 activation 发送 URL；目标未安装、停用或不可用时在原页面显示稳定错误。
- 历史 `attool.lastTool=aria2` 映射到动态应用 ID；应用不可用时留在首页。

### 主图模板（独立应用 `com.attson.template`）

- PSD 导入（应用正式包携带 `psd-bridge` sidecar，包含 Python 运行时与 `psd-tools`）
- 图层支持图片 / 文本 / 形状 / 组，可拖拽、改尺寸、重排序
- 字段占位：图层名标 `{{field_name}}` 后，批量任务中按行替换
- 批量任务：对单个图层注入多组变体，按笛卡尔展开生成所有结果，渲染成 PNG
- UI、项目与素材存储、字体回退、PSD bridge 和批量渲染均由 `attsontools/attemplate` 维护；插件文件选择使用一次性资源令牌，公共 DTO 不泄漏本地绝对路径。

### HTTP 请求（独立应用 `com.attson.http`）

- 通过官方 Catalog 安装；启用后动态工具 ID 为 `plugin:com.attson.http`，停用或卸载后入口消失，平台不提供内置回退或自动安装。
- 提供 HTTP / SSE / WebSocket、多 tab、历史、环境变量、集合、OpenAPI、cURL、multipart 与响应预览；具体 UI、请求核心和业务测试由 `attsontools/athttp` 维护。
- 插件 iframe 使用 Host API 2.x 的 `host.http.request`、`host.http.stream`、`host.http.data` 权限连接 Native/Data Service。平台只负责包验签、权限、service 启动/复用、请求代理和事件转发。
- service 独占 `${app_data_dir}/http/http.sqlite3`，沿用升级前数据和迁移备份。平台启动不打开、迁移、清理或删除该数据库。
- SSE / WebSocket 消息只驻 service 内存 buffer（2000 条 / 5 MB），不写历史数据库；关闭 tab 后清理。
- 历史持久值 `attool.lastTool=http` 会映射到动态应用 ID；目标应用不可用时留在首页，不静默恢复旧实现。

### 剪贴板（独立应用 `com.attson.clipboard`）

- 通过官方 Catalog 安装；启用后动态工具 ID 为 `plugin:com.attson.clipboard`，停用或卸载后入口消失，平台不提供内置回退或自动安装。
- `atclipboard-service` 独占 `${app_data_dir}/clipboard`，页面关闭时仍采集文本、图片和文件；每轮系统剪贴板读取在可超时终止的短生命周期 helper 中完成，单次读取卡死只会放弃该轮，不会永久阻塞后续采集。`CommandOrControl+Alt+V` 由 service 持有并通过签名 `history` 辅助窗口打开历史面板，预览使用签名 `preview` 辅助窗口。
- 插件 iframe 通过 `host.clipboard.history` 的六个历史方法和两个设置方法访问 service；公共 DTO、分页、文本截断与图片预览均有界，不暴露内部图片、数据库或缓存路径。
- 宿主启动不打开、迁移、清理或删除剪贴板数据库，不注册领域快捷键，也不保留固定窗口或旧 Tauri commands。图片应用自行管理系统图片剪贴板写入，宿主保留通用文本剪贴板能力。

### 网络与 AI

| 应用 | 能力 | 实现仓库 |
|---|---|---|
| `com.attson.network` | URL 分解、Ping、端口、DNS | `attsontools/atnetwork` |
| `com.attson.ai` | OpenAI 兼容 / Anthropic / Ollama、流式对话、取消重试、会话持久化 | `attsontools/atai` |

AI service 声明 `background` 生命周期，关闭页面只移除 UI 订阅，生成继续落库；重开页面从会话恢复。显式取消与正常 service shutdown 会终止活动生成；异常退出后的未完成消息恢复为 `AI_STREAM_INTERRUPTED`，不会永久停留在生成中。

## 不在范围内

- 联网同步 / 多设备 / 账号体系
- 浅色/深色之外的多主题 / 国际化
- 移动端 / Web 端
- HTTP 工具的代码生成、脚本、cookie jar
- OpenAPI YAML / Swagger 2.0 完整兼容、复杂 schema 示例生成
- SSE / WS 消息落库回放、自动重连策略、WS 二进制**发送**、WS 自定义 subprotocol 协商细节（`subprotocols` 只做透传）

## 平台支持

通过 GitHub Actions 矩阵构建（`.github/workflows/build.yml`）：

| 平台 | Runner | Target | 用户下载 | Updater 归档 |
|---|---|---|---|---|
| macOS Apple Silicon | `macos-14` | `aarch64-apple-darwin` | `_arm64.dmg` | `_arm64.app.tar.gz` |
| macOS Intel | `macos-14`（cross-compile） | `x86_64-apple-darwin` | `_amd64.dmg` | `_amd64.app.tar.gz` |
| Linux x64 | `ubuntu-24.04` | `x86_64-unknown-linux-gnu` | `_amd64.deb` | `_amd64.tar.gz` |
| Linux ARM64 | `ubuntu-24.04-arm` | `aarch64-unknown-linux-gnu` | `_arm64.deb` | `_arm64.tar.gz` |
| Windows x64 | `windows-latest` | `x86_64-pc-windows-msvc` | `_amd64.exe`（NSIS） | `_amd64.exe.zip` |

> macOS Intel runner（`macos-13`）在 GitHub 公共池容量极差（曾经排队数小时不动），所以 `macos-x64` 改在 `macos-14` 上 cross-compile。不依赖紧缺 runner，5-10 分钟全 matrix 跑完。

打 `v*` tag 自动建 GitHub Release（直接 publish，不再走草稿）；`workflow_dispatch` 手动跑则只上传 14 天有效的 artifact。macOS app bundle 仅做 ad-hoc 签名来封存资源，未做 Developer ID 公证；Windows 未做 Authenticode。用户首次打开仍可能触发 Gatekeeper / SmartScreen。**Updater 归档由自研 Ed25519 密钥统一签名 SHA256SUMS**（由 `ATTOOL_UPDATE_SIGNING_PRIVATE_KEY` 注入），跟 Gatekeeper / SmartScreen 无关。

## 运行时依赖

宿主不再携带 PSD、Video、Image 或 Aria2 业务运行时，也不在首次启动时下载或释放它们。各应用在签名包内携带所需运行时，并由精确文件集合及 hash 校验保护。宿主仍分发通用 Linux layer-shell 运行库。

Windows updater 归档中保留空的 `sidecar/psd-bridge.exe` 以兼容旧 updater 的路径检查；新 updater 不执行或复制它。

仍由系统提供的边界：

- `pkexec`（Linux in-app 升级提权，一般随桌面环境自带）
- PowerShell / `cmd`、`open` / `xdg-open`；`ping` 由网络应用调用
- 图片应用所需的桌面 Portal / PipeWire，由图片应用对接和检测
- 可选的本地 Ollama 服务
- 网络访问 GitHub API（`api.github.com/repos/attson/attool/releases/latest`）和 Releases 静态资源，仅用于应用更新；可在 Settings 中关闭"启动时自动检查更新"
