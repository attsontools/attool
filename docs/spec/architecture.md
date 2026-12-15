# 架构

## 总览

```mermaid
flowchart TB
  Shell[平台首页 / 导航 / 应用管理 / 设置 / 更新] <--> Gateway[版本化 Host API / 权限与资源令牌]
  Frame[已安装应用的隔离 iframe] <--> Gateway
  Gateway <--> Platform[包验签 / registry / 辅助窗口 / 快捷键 / activation]
  Gateway <--> Supervisor[Native Service supervisor]
  Supervisor <--> Services[独立应用 service / 数据 / 运行时]
  Shell <--> Updater[签名 updater]
```

宿主前端只保留 `shell`、`plugins`、通用 UI、主题、导航和生命周期状态；Rust 只保留平台网关、资源、系统窗口与更新能力。业务 UI、领域算法、数据库 schema 和应用运行时位于独立仓库。

## 前后端通信

- **请求-响应：** `invoke<T>('command_name', { arg })` （`@tauri-apps/api/core`）
- **流式事件：** Rust `app_handle.emit("event-name", payload)` → 前端 `listen<T>('event-name', cb)`
  - `updater://state`（更新状态）、`plugin://native-service-event`（应用 service 事件）、`plugin://shortcut-activate`（已授权应用快捷键激活）。截图、录屏状态归属独立应用，不再使用宿主领域事件。
- **错误：** Rust 命令返回 `Result<T, String>`，前端 `try { await invoke(...) } catch (e)` 捕获

## 状态分层

| 层 | 存储 | 例 |
|---|---|---|
| UI session | Vue ref | 当前选中工具、表单值、loading flags（应用退出即清） |
| 浏览器持久 | `localStorage` | sidebar 折叠状态、上次打开工具、主题、属性面板折叠 |
| 应用持久 | rusqlite（Tauri data dir） | 插件 registry、Catalog 状态与管理历史；业务库由独立 service 持有 |
| updater 缓存 | 文件（`app_cache_dir/updater/`） | 已下载但未 apply 的 archive stage |
| 临时 | Tauri runtime State | Updater 状态机 `UpdaterState`、插件 registry/runtime 与 Native Service supervisor |

HTTP、剪贴板与 Aria2 数据分别位于 `${app_data_dir}/http/http.sqlite3`、`${app_data_dir}/clipboard/clipboard_history.sqlite3`、`${app_data_dir}/aria2/aria2-tasks.sqlite3`，但不属于宿主 rusqlite 状态。对应 Native/Data Service 独占数据库、迁移和领域状态；平台只把原数据目录交给已验签 service。停用或卸载插件默认保留数据，平台启动不打开、改写或删除这些数据库。宿主通过 `service_takeover` 在插件服务启动前补齐兼容能力标记：Aria2 旧根库存在时写 `aria2/takeover-capability-v1`，剪贴板旧库存在时写 `clipboard/clipboard-takeover-capability-v1`；已有正确标记不重复改写。此步骤只检查数据库文件是否存在，不创建空库、不修改 service 的接管状态，数据验证和单一 owner 保护仍由独立服务负责。

## 可插拔应用

平台支持从本地包或官方 Catalog 安装签名 `.atpkg`。应用可以由独立仓库发布独立桌面安装包，也可以用同一版本和 `appId` 发布平台插件包；`atcodec`、`attext`、`atgenerator`、`attime`、`atjson` 与带原生 service 的 `athttp`、`atclipboard`、`atvideo` 均已完成生产 Catalog 远程发现和生命周期闭环。

### 包与安装状态

- `.atpkg` 是目标 OS/CPU 专用 ZIP，包含 `manifest.json`、`manifest.sig`、许可证、`ui/` 静态资源，以及可选的目标平台 `nativeService`；包内不允许目录条目、重复文件、未声明文件或不安全相对路径。
- manifest schema v1 固定声明 `appId`、SemVer `version`、publisher、target、Host API 范围、UI 入口、权限和每个文件的 SHA-256；`ui.windows` 可额外声明最多四个签名辅助入口及受控 presentation。原生 service 还必须声明与包版本一致的入口、协议版本、文件 hash 和可选的 `onDemand | background` 生命周期，并绑定 Host API 2.x；Unix 安装后所有受签名清单约束的 `native/` payload 权限统一收紧为 `0700`，确保 service 及其 runtime helper 可执行且不向其他用户开放。平台使用与 updater 分离的 Publisher Key 验签，并拒绝未知字段、错误 target、未知权限和不兼容 Host API。
- 单个普通包文件上限为 100 MiB；声明了 `nativeService` 的包仅对 `native/` 下受 manifest hash 约束的 runtime/service 放宽到 128 MiB，其他路径不随之放宽。
- `src-tauri/src/plugin/install.rs` 把包解压到随机 staging，完成入口健康检查后 rename 到 `app_data_dir/plugins/apps/<appId>/<version>/`，再用 SQLite 事务写入 registry 和成功历史。健康检查 operation 同时持久化待安装包的 `nativeService` 元数据，前端重载后仍能为原生 service 插件建立 Host API 2.x 探针；registry 写入失败会删除已激活目录。
- registry 为每个 `appId` 保存不可变版本目录以及 `current / previous / pending` 关系。停用只更新 registry 并隐藏导航；重新启用前校验入口文件 hash；卸载先把程序包和可选数据移入 staging，registry 提交失败时恢复原目录。

### 隔离运行时与 Host API

- 图片资源授权按资源 ID 记录撤销版本；释放上一张截图只撤销该资源及其未完成的授权，不影响新背景图的并发加载。停用、卸载或服务更换时仍整体撤销该应用的资源授权。
- Host 为每个插件窗口和安装探针绑定一个随机 `127.0.0.1` 端口，创建带 session ID 与 launch token 的独立资源 origin。loopback server 只接受匹配 Host、origin、令牌或 HttpOnly session cookie 的 `GET` / `HEAD`，只读取签名清单声明且 SHA-256 匹配的文件，并返回严格 CSP、`nosniff`、`no-store`、same-origin CORP 与 no-referrer；窗口销毁、加载失败或重载时撤销 session 并停止监听，受限的隐藏保留不会伪装成销毁。
- Host 校验 manifest entry 为 UTF-8 HTML 后，在所有不可信标记之前注入 CSP、带尾斜杠的签名资源 `<base>` 和仅报告启动阶段资源/模块错误的 nonce bootstrap。iframe 使用 `sandbox="allow-scripts allow-same-origin"`，但其随机 loopback origin 与父 WebView、其他插件窗口及 Tauri origin 分离；插件不能访问父 DOM、Vue 状态或 Tauri commands。历史 `attool-plugin:` 自定义协议保留为不可执行的签名资源兼容入口，不再承载活动插件文档。
- iframe 与平台通过 `MessageChannel` 上的 JSON-RPC 2.0 通信，连接消息固定发送到当前资源 session 的精确 origin，并同时校验 frame source、launch token 和加载 revision。纯前端插件继续使用 Host API 1.x；原生 service 插件使用 Host API 2.x，隔离安装探针使用相同 loopback session，并按 operation 的 `nativeService` 选择相同 API 版本。握手返回 session ID、correlation ID、应用元数据、主题和已批准能力；请求校验 `appId`、API 版本、消息大小、超时和权限。HTTP 业务帧上限为 8 MiB，请求超时覆盖最长 300 秒网络请求并保留 5 秒传输余量。
- 基础权限为 `host.theme.read`、`host.notification.show`、`host.file.save`；通用桌面能力另以 `host.clipboard.write`、`host.external.open` 和 `host.app.activate` 独立授权，不借用 HTTP 权限。`host.ui.auxiliary` 只允许应用打开自己 manifest 已声明的辅助窗口，64 KiB 激活 payload 通过目标窗口的 `host.ui.activated` 通知交付。HTTP 插件另声明 `host.http.request`、`host.http.stream`、`host.http.data`，分别代理一次请求、长连接和 Data API；主图模板插件声明 `host.template.project`，仅能调用模板方法白名单；剪贴板应用声明 `host.clipboard.history`，只开放六个历史方法和两个设置方法。multipart 与模板文件/目录选择只向插件返回会话级不透明 token，复制、保存和文件选择都由 Host 执行；模板 token 绑定类型且只能消费一次，批处理返回和错误响应拒绝泄漏本地绝对路径。切换工具、停用或卸载会销毁 iframe、消息端口和尚未消费的 token。
- `host.ui.close` 默认销毁当前授权辅助窗口并撤销其 frame/resource session。只有当前已授权的 `single + fullscreenOverlay` 可请求 `{ retain: true }`；此时仅隐藏原生窗口并保留 WebView、iframe、Host session、窗口记录和资源 session。再次打开会刷新当前屏幕几何、恢复完整输入区域并投递 activation，复用激活失败会重新隐藏；停用、卸载、升级、回滚和宿主退出仍统一销毁该应用的全部辅助窗口。
- `host.app.activate` 只能激活已安装、启用且可加载的其他动态应用。Host 在 acceptance 响应前把最多 64 KiB 的 JSON payload 加入目标队列，响应后才导航，并在目标主页面握手确认后按 FIFO 通过 `host.app.activated` 交付真实 `sourceAppId`；每个目标最多保留 32 项。未响应的请求从队列撤销，已响应但目标加载或通知失败的内容保留到当前进程内下次可用 session，不因源 iframe 销毁而丢失。

### 原生 Service 与共享数据

- `com.attson.http` 的独立版和插件版都是 Native/Data Service 客户端。service 通过权限受限的 endpoint 文件发布临时 loopback 端口和 UUID token，客户端完成 Host/Data/Service API 握手后才能调用业务方法。
- 平台 supervisor 从已安装且签名校验通过的插件版本启动 service，只在同一轮宿主运行期间复用连接；声明 `background` 的已启用应用在平台启动、安装或启用后即连接，不依赖页面是否打开。并发启动者按 app 收敛到同一连接，不同 app 可并行启动；`service.lock` 和 endpoint 竞争收敛到同一实例，过期租约只在确认进程已失效后清理。background service 首次连接失败或当前 generation 意外断开后进入单应用有界退避恢复；恢复前重新确认应用仍安装、启用且保持 background 生命周期，旧 generation 不得移除新连接。显式断开、停用和卸载会抑制恢复，后续显式连接或启用才解除。Host 保留自己启动的子进程句柄，重连、停用、卸载或插件版本切换前先可靠终止该 owned service；终止失败时保留句柄并禁止启动第二实例。版本替换还可接管上一轮 Host 留下的 service，但必须在 registry 激活前同时校验签名文件 hash、endpoint 与 lock token/PID、握手身份和实际可执行路径，并在有界时间内确认进程退出；任一校验或停止步骤失败都保留当前版本。独立版或其他外部进程不被越权终止，版本不匹配时明确失败。连接状态以 `connecting | connected | recovering | unavailable | disconnected`、稳定错误码和 correlation ID 暴露给导航与应用管理。
- 宿主完整退出或重启时，先阻止新的 service 连接、请求和后台恢复，关闭辅助窗口，再停止全部已安装原生应用的宿主管理进程；重复退出只在停止完成后放行。下一轮宿主启动在注册 Native Service runtime 前统一检查上一轮遗留进程，校验签名文件、握手、endpoint/lock token、PID 和实际可执行路径，确认停止后才允许创建新进程，同版本也不跨宿主重启复用。失效 endpoint/lease 仅在确认进程已退出后清理；停止或归属校验失败的应用保留错误并阻止复用，可在后续连接时重试清理。后台应用随后自动启动，按需应用保持惰性启动。关闭主窗口和切换工具不会退出宿主，后台任务仍可继续；完整退出和重启会中断未完成任务。
- Native Service 事件按当前已连接的 app 和 service 版本验收，再路由到该应用的主页面及辅助窗口。保留的 `host.ui.open` 事件只激活已签名且已授权的目标窗口，不作为普通业务事件广播；同一 app/window 的并发打开串行化，握手期间只保留最后一次 activation。
- service 对新客户端独占 `${app_data_dir}/http/http.sqlite3`，首次接管任何已有非空数据库时创建 `http.sqlite3.pre-service-v1.bak`，再执行 schema 迁移和完整性检查。迁移失败返回稳定错误，不回退到宿主内置 HTTP。
- 同一客户端连接允许请求并发分派，因此 `http.cancel` 可以中断仍在执行的 `http.send`；响应写入仍串行化，SSE/WS 保持 2000 条、5 MiB buffer 和 generation 语义。`stream.open` response 前到达的事件由客户端按 generation 暂存并在响应后交付，不能因 RPC/event 时序丢失首帧。
- 宿主不包含 HTTP UI、Store、网络命令或数据库连接。停用/卸载插件不会恢复隐藏的内置实现；历史 `lastTool=http` 只映射到已启用的动态应用入口。

`com.attson.template` 的 standalone 与签名 `.atpkg` 复用同一 Vue 编辑器、`attemplate-service` 和应用自持的 `psd-bridge`。新数据只写 `${app_data_dir}/native-services/com.attson.template`，service 持有独占文件锁；不访问旧 `ecommerce`，不使用 takeover marker、旧库备份或迁移。Host API 与 Rust 网关共同限制项目、素材、设置、PSD 和批量方法；文件与目录路径只在一次性 token 解析后进入 service，公共 DTO 只暴露受限预览和不透明 ID。宿主不包含编辑器、渲染器、项目 SQLite owner 或 PSD sidecar。

`com.attson.network` 通过 `host.network.diagnostics` 访问精确的 DNS、端口与 Ping 方法；参数和请求预算同时由 Host 与 service 校验。URL 分解属于应用 UI，系统 Ping 的进程等待与输出读取共用同一截止时间，子进程管道不得使超时失效。

`com.attson.ai` 通过 `host.ai.chat` 使用受控提供商、模型、会话、消息、导入导出和附件方法。service 独占 `${app_data_dir}/native-services/com.attson.ai`，不读取旧 `ai` 或 `ai-attachments`；后台生成不依赖页面订阅。OpenAI 兼容、Anthropic 与 Ollama 提供商、SQLite 和附件逻辑只在 `attsontools/atai`。AI 的嵌套 service 事件在 Rust transport 解包后，仍经前端精确字段、序号、大小与错误码校验才发给 iframe。

`com.attson.clipboard` 的独立版与插件版复用 `atclipboard-service`，固定原位接管 `${app_data_dir}/clipboard`，并通过 `host.clipboard.history` 的双层白名单访问。service 以生命周期锁和 `migrating / owned` marker 保证单一 owner；旧设置表为空时沿用历史默认值且不改写数据库，部分缺失或非法设置继续 fail closed。正式后台 watcher 通过同一已验签 service 可执行文件启动短生命周期 helper 读取系统剪贴板；父进程对整份文本、文件和图片快照设置固定时限，超时终止并回收 helper、清理随机临时文件，本轮失败不部分入库且不阻塞后续采集。公共图片条目不得返回 asset、数据库或缓存路径，预览只接受 PNG/JPEG/WebP base64 data URL 且整串不超过 2 MiB；列表单页最多 100 条。后台采集、三类恢复、暂停、保留策略、清空未收藏、停启、卸载、重装、升级和首启失败回滚已通过两版生产 Catalog 与真实 500 条旧库验证；Wayland 插件模式使用宿主 `--plugin-window` 命令激活签名 history 窗口。宿主旧 UI、SQLite owner、watcher、领域快捷键、commands 和固定窗口已删除；停用或卸载插件不触发宿主回退。

下载工具（内部兼容 ID `com.attson.aria2`）已完成双制品、五目标正式 Release 与完整 Catalog 生命周期验证：独立 Tauri 与签名 `.atpkg` 复用同一 Vue UI 和 `ataria2-service`，service 通过跨平台文件锁独占 `${app_data_dir}/aria2`、SQLite、固定 aria2 1.37.0 runtime 和取消句柄。首次接管先要求宿主写入 capability，再写 `migrating` marker，并以 SQLite exclusive barrier 等待 marker 前的旧写事务完成；一致快照通过 schema、完整性和行数校验后切换为永久 `owned`。旧库保留只读，停用或卸载插件也不恢复旧 owner。生产 Publisher 已授权，`alpha.0` 的安装、真实下载、停启、卸载保留数据与重装恢复历史，以及 `alpha.0 → alpha.1` 升级、首启失败回滚和再次升级均已通过正式制品与生产 Catalog sequence 31 验证。宿主现只在旧根库存在时幂等写入 capability marker，不再包含第二套 UI、commands、SQLite owner、下载事件或 aria2c runtime；动态应用是唯一入口。

`com.attson.video` 的独立 Tauri 与签名 `.atpkg` 复用同一 Vue 页面、`atvideo-service` 协议和固定的 yt-dlp 2026.10.21、yt-dlp-ejs 0.8.0、QuickJS-ng 0.17.0 runtime bytes。插件只声明 `host.theme.read`、`host.video.extract`、`host.clipboard.write`、`host.external.open`、`host.app.activate`，Host 与 service 共同限制五个视频方法、平台 host、精确参数和无凭证代理；30 秒平台/runtime 超时外由 standalone client 和 Host 各保留 35 秒响应预算。动态 Video 通过 `host.app.activate` 把有界 URL 批次交给动态 Aria2，Aria2 原子填入输入框但不自动创建任务。Linux x86_64 最终测试包已通过签名重装、全部 native hash/`0700` 权限、四平台解析、复制、外链、断线后 remount、停启、卸载重装和 Video 到 Aria2 流程；五目标原生 runner workflow、固定 SDK 提交、生产/测试签名隔离、runtime smoke、精确十资产和 Catalog 包布局已完成验证。生产 Publisher 已授权，`alpha.0 → alpha.1` 的安装、升级、失败回滚、停启、卸载和重装生命周期已通过生产 Catalog 验证；紧凑布局版 `alpha.2` 的五目标 Release 与生产 Catalog sequence 28 也已完成。宿主内置视频 UI、解析 commands、四个平台 parser、yt-dlp/QuickJS 和共享运行时准备流程已删除；只保留动态应用 transport 与 activation。

### 前端装配与应用外置

- `usePluginStore` 从 Tauri registry 加载插件并生成动态 `Tool`；“应用管理”固定在侧栏平台分组，负责本地包预览、权限确认、安装、启停、卸载、筛选和历史查看。
- 动态 `Tool` 按稳定 `appId` 归入下载、编辑、网络或实用分组，未知应用回退到实用；侧栏与命令面板均消费同一个 `Tool.group`，Catalog schema 不承载宿主导航分组。
- 平台不再内置任何业务工具；`codec`、`text`、`generator`、`time`、`json`、`http`、`clipboard`、`aria2`、`image`、`video`、`network`、`ai` 与 `template` 均为独立应用；对应插件是这些工具在平台中的唯一入口。停用或卸载插件后，平台不提供回退版内置工具。
- `@attson/plugin-sdk` 定义 manifest、签名 canonical JSON、浏览器 Host bridge 和稳定错误；`atcodec`、`attext`、`atgenerator`、`attime` 与 `atjson` 通过 Vite host alias 在 Standalone Adapter 与 Plugin Adapter 间切换，各自共享独立版和插件版的 Vue UI 与核心逻辑。
- `athttp` 与 `atclipboard` 同样通过 Vite adapter 复用 UI：独立版直接连接本地 service，插件版经 Host API 2.x 转发到相同 service。两者的生产 `0.1.0-alpha.2` 均已通过五目标 Release、Catalog 安装/升级/回滚和真实 Tauri 验收。

### 开发者模式

- 设置中的开发者模式默认关闭，悬停或聚焦感叹号可查看说明。应用管理只在开启后显示开发者模式入口和「导入开发包」按钮。每个应用 ID 可保留一个正式版和一个开发版，开发入口标为 DEV。开发服务只在手动打开时启动。退出后不会随上次工具恢复，也不注册全局快捷键。
- 应用管理支持一次拖入一个不超过 256 MiB 的 `.atpkg`。主窗口以 2 MiB 分块传给宿主，页面中央显示文件名、大小和按已接收字节计算的读取进度。读取结束后显示校验状态，成功或失败时自动收起。宿主按清单声明的发布者密钥 ID 选择正式包或开发包校验流程。开发包要求先开启开发者模式。两条路径各自验签，通过后显示对应的权限确认，拖放不会自动安装。
- 主窗口预览时将候选包复制到私有暂存目录，检查签名、平台、权限合同和文件摘要。开发者须确认权限和来源。一次性确认令牌绑定已校验的内容，取消、替换预览或关闭模式会撤销确认。开发签名使用公开测试密钥，不能证明发布者身份。原生程序以当前系统用户的权限运行，独立目录不提供操作系统沙箱。
- 普通本地安装使用当前有效 Catalog 中的目标摘要和发布者密钥。旧的测试签名安装会停用，数据保留，开发者可在开发模式中重新导入。`attson-image-test` 仅用于开发版 AT.Image，其余开发应用使用 `attool-p0-test`。
- `plugins/registry.sqlite3` 中的 `developer_settings` 和 `development_builds` 分别保存开关及开发构建。开发文件位于 `plugins/development/<sha256>`，开发服务使用 `development/native-services/<appId>`。宿主以含摘要的实例键隔离导航、服务、窗口、事件和会话，向 SDK 和原生服务握手时仍使用原始应用 ID 和各自包版本。
- 重新导入允许同版本不同内容。开发版首次启动失败可恢复上一份已确认的开发包，业务数据不随包回滚。关闭模式会停止开发服务并关闭开发窗口，保留包和测试数据。卸载开发版也保留测试数据。

### 本地插件联调

- `pnpm tauri:dev` 可读取仓库根目录下被 Git 忽略的 `.attool-plugins.local.json`，将显式配置的 `appId` 映射到插件 `dist-plugin` UI 根目录。启动器把相对路径解析为绝对路径并要求存在 `index.html`，不自动扫描或猜测兄弟仓库。
- 本地 UI 覆盖只编译进 `debug_assertions` 构建。映射命中的应用仍须已安装且启用，只能读取映射目录内与签名入口对应的 `ui/` 资源；本地文件缺失、不可读或越界时明确失败，不回退已安装的旧资源。未映射应用继续使用 registry 中声明并通过 SHA-256 校验的资源。
- release 构建不包含本地映射状态和读取分支，即使外部设置同名环境变量也只使用签名 registry；Native Service、权限和应用生命周期始终来自已安装包，不受本地 UI 覆盖影响。

### 官方 Catalog、升级与回滚

- `catalog/v1/root.json` 授权 Catalog Signing Key 与各独立应用的 Publisher Key；Root 由离线 Root Key 签名，AT Tool 正式构建只嵌入 Root 公钥。Catalog 与 AT Tool updater 使用相互独立的密钥体系，每个应用使用独立 Publisher Key。
- 平台验证 Root、Catalog、Publisher manifest 签名、目标制品 SHA-256/大小和包内文件 hash。新元数据无效、过期或序列回退时不得覆盖上一份有效缓存；缓存过期后可继续运行已安装应用，但禁止新的远程安装和升级。
- `github.com` 或 `raw.githubusercontent.com` 的规范 HTTPS URL 始终映射到 `gh-proxy.com` 下载；其他 URL 不改写。传输中断后从已写入偏移严格 Range 续传：每段取得新字节时可继续，连续四次无进度或累计 64 段仍未完成则显式失败并删除残缺文件。代理响应仍必须通过相同的 Root、Catalog、Publisher 签名、大小、SHA-256 与包内文件 hash 校验，代理不进入信任边界。
- 远程安装与升级先下载到 staging 并登记 `pending`，通过 target、Host API、权限和隔离健康检查后再原子切换 `current`。切换前失败保持旧版本不变；首次运行确认失败恢复 `previous`，并记录稳定错误码与 correlation ID。
- 安装与升级 operation 按 `appId` 独立持久化和展示；应用管理重载时恢复每个应用的最新快照，事件、进度、健康探针和完成/失败动作只更新对应应用。恢复出的非终态快照只用于展示，不视为当前进程仍活动的任务，也不会阻塞重试或触发健康探针。
- 应用管理合并 Catalog 与本地 registry，提供“应用目录 / 已安装 / 操作记录”。目录行对已安装应用显示 registry 的实际版本，对未安装应用显示 Catalog 最新版本；详情分别保留最新版本与已安装版本，自动回滚后仍按 SemVer 显示“可升级”。升级只接受严格更高 SemVer；新增权限必须由用户确认完整差集，权限不变或减少不重复授权。

### Catalog 发布链

- 独立应用的一个 tag 由受保护 `prod` Environment 构建五个目标，每个目标同时产生独立安装包和 Publisher 签名 `.atpkg`。普通应用的正式 Release 必须恰好包含十个非空资产；Aria2 还必须附带固定 SHA-256 的 `aria2-1.37.0-source.tar.gz`，共十一项。
- `.github/catalog/apps.json` 是官方应用来源注册表，固定声明 `appId`、仓库、资产前缀、展示信息、Host API、权限和 Publisher secret 名。`.github/workflows/catalog.yml` 只接受注册表中的 `attsontools/*` 公开 Release，通过 `gh-proxy.com` 下载五个 `.atpkg`，逐包核对不可变 Release URL、文件名、目标、版本、Publisher Key、签名、Host API、权限、文件集合与 hash；Aria2 包还必须包含目标对应的 `ataria2-service`、`aria2c`、COPYING 和 OpenSSL notice，Template 包必须包含目标对应的 `attemplate-service`、`psd-bridge`、LICENSE、第三方 notice 与 Pillow/PyInstaller/psd-tools 三份许可证；Network 包要求 service、LICENSE 和第三方 notice，AI 包还要求 background 生命周期，Video 包必须包含目标对应的 `atvideo-service`、`youtube-bridge`、QuickJS、runtime manifest、主许可证和三份第三方许可证，这些应用的额外文件都只允许位于已签名的 `ui/` 目录。
- Catalog 发布器先离线验证已提交的 Root 和上一版 Catalog，再使用 Root 授权且处于有效窗口的 Catalog Signing Key 生成 7 天有效、严格递增的下一序列。首次发布从 `sequence: 1` 开始；已有应用只接受严格更高版本，首次接入的应用追加到 `apps` 且不得改写其他应用。
- `.github/workflows/catalog-renew.yml` 每周一、周四续签 Catalog：递增序列并更新生成与过期时间，但必须逐字保留 `apps` 及其制品信息；续签只能使用 Root 当前授权且处于有效窗口的 Catalog Signing Key。
- 发布和续签共享 `production-catalog` 并发组，且任一 `catalog/*` PR 未合并时都拒绝生成新候选，避免多个候选从同一序列分叉。
- 两个工作流都不生成或修改 Root，也不直接写默认分支；发布创建 `catalog/<app-slug>-<version>` PR，续签创建 `catalog/renew-sequence-<sequence>` PR，由受保护的 `main` 合并后生效。
- `pnpm rotate:catalog-keys` 是通用离线 Root ceremony 入口；生产 overlap 使用三路径快捷入口 `pnpm rotate:catalog-keys:prod -- <Root 离线目录> <新离线目录> <新 transfer 目录>`，自动从已提交 Root 推导下一组 Catalog/Publisher Key ID 与一年有效期。`overlap` 校验当前 Root 签名及 Root 私钥后生成新 Key，并把离线备份、GitHub transfer secrets 与公共 Root 元数据写入两两独立且预先不存在的目录；`status` 只生成递增序列的 Root 与签名，用于把旧 Key 改为 `retired` 或 `revoked`。状态切换必须保留对应角色的 active 替代 Key，`revoked` 为不可恢复终态，任何输出都不得覆盖已有目录。
- 新应用 Publisher 授权使用 `pnpm authorize:publisher:prod -- <app-slug>`。命令从应用注册表和当前年份 Root 离线目录推导 key ID 与输出路径，只新增一个 Publisher Key 并递增 Root sequence，不生成 Catalog Key；私钥备份与可传输的公开 Root/GitHub secrets 分目录写入，失败时清理本次不完整输出。

## 软件更新（v0.8.5 起自研）

**放弃 `tauri-plugin-updater`**（只支持 macOS `.app` / Windows `.msi` / Linux `.AppImage`，不覆盖 attool 的 `.deb` 分发）。替换为一套三平台统一的自研 updater。

### 端到端流程

```
1. useUpdater.check() → invoke('updater_check')
2. Rust check.rs: GET api.github.com/.../releases/latest
                  → semver 比较 → 挑 assetName (按 GOOS/GOARCH)
                  → phase = Available { info }
3. useUpdater.install() → invoke('updater_download')
4. Rust: GET SHA256SUMS + SHA256SUMS.sig
         → verify.rs: Ed25519.verify(pub, sums, sig)
         → lookup expected_sha256 = SHA256SUMS[assetName]
         → download.rs: 流式 GET assetUrl，边下边算 sha
         → phase = Ready
5. useUpdater.relaunch() → invoke('updater_apply')
6. Rust apply/*: 平台专用替换 + 重启 (见下)
```

### 平台专用 apply

| 平台 | 逻辑 |
|---|---|
| macOS | tar 解 `.app.tar.gz` → rename current `.app` 为 `.app.old` → rename 新 `.app` 到位（失败回滚）→ `open <bundle>` 拉起 → app.exit(0) |
| Windows | PowerShell `Expand-Archive` `.exe.zip` → embed `update-windows.bat`（timeout 2s → `copy /y` → `start`）→ `cmd /C start bat` → app.exit(0) |
| Linux | 写 embed `install-linux.sh` 到 `/tmp/attool-update-<pid>.sh` → chmod 755 → 传 `<pid> <staged.tar.gz> <current_exe_path>` → app.exit(0)；脚本内：等父进程死 → tar 解 → 安装 layer-shell 运行库 → mv 覆盖 / 失败走 `pkexec` → `setsid` 拉起 → 清理 tmp |

### 密钥体系

- **Ed25519**（`ed25519-dalek` 校验、Node stdlib `crypto.sign` 签名）
- 私钥 → GitHub Environment `prod` secret `ATTOOL_UPDATE_SIGNING_PRIVATE_KEY`（PKCS8 PEM 整块），**必须离线备份**
- 公钥 → Environment secret `ATTOOL_UPDATE_VERIFY_PUBLIC_KEY`（SPKI PEM 整块）
- 公钥注入：`build.rs` 从 env 读，写到 `$OUT_DIR/verify_public_key.pem`，`updater/keys.rs` 用 `include_str!()` 嵌入
  - **不用 `cargo:rustc-env=`** 因为它是单行指令，多行 PEM 会被截断成第一行
- 空公钥 = updater 全禁用（dev build 场景）

### CI 侧

- `.github/workflows/build.yml` 每 matrix 除 installer 外**打 updater 归档**：macOS `tar -czf .app.tar.gz`、Windows `7z a .exe.zip`、Linux `tar -czf .tar.gz`（`attool` + `libgtk-layer-shell.so.0`）
- release job（`environment: prod`）：`find` 生成 `SHA256SUMS` → `node .github/scripts/sign-checksums.mjs` → `gh release create` 一次性挂全部

### 前端

- `src/composables/useUpdater.ts`：兼容旧 UI 接口（`state / check / install / relaunch / dismiss`）；内部 `invoke() + listen('updater://state')`
- UI：`SettingsModal.vue`（sidebar 齿轮打开）+ `UpdateBanner.vue`（内容区顶部）

## 关键模块

### `App.vue`

顶层装配点：

- 导入 `builtinTools[]`，并与 `usePluginStore.navigationTools` 组合成动态导航
- 起 composable：`useSidebarState` / `useLastTool` / `useTheme`
- Naive UI ConfigProvider 切换主题
- 渲染 `<AppShell>` + `<template v-else-if="selectedTool.id === '<id>'">` 分支
- 通过通用 Host activation coordinator 路由动态应用之间的激活请求
- 注册全局快捷键 `⌘\` / `⌘K`

### `src/composables/`

模式：注入式副作用依赖，便于 Vitest 单测无需 jsdom。

```ts
export function useSidebarState(storage: KVStorage = localStorage) { ... }
export function useTheme(
  storage: KVStorage = localStorage,
  root: ThemeRoot = document.documentElement
) { ... }
```

测试时传入 fake storage / fake root，断言行为与持久化结果。

`usePluginStore` 负责加载已安装应用、合并 Catalog、生成动态导航和驱动安装/升级/停启/卸载；独立应用自己的业务状态不进入宿主 composable。

### `src/components/plugins/`

- `ApplicationManager.vue` 展示 Catalog 应用、已安装应用和操作记录，并驱动远程安装、升级、停启与卸载。
- `PluginFrame.vue` 建立隔离 iframe 与 Host API session；带 `nativeService` 的应用先连接 supervisor，再通过 `plugin_native_service_request` 转发请求和 `plugin://native-service-event` 接收事件。frame server 在应用脚本前注入宿主管理的启动错误监听器，资源、脚本、未处理 Promise 与动态模块预加载失败继续触发启动回滚；WebKit/Chromium 的两条标准 `ResizeObserver` 循环通知属于非致命布局通知，不得撤销资源 session。
- `pluginHost.ts` 校验 JSON-RPC、权限、超时和消息大小；`pluginProbe.ts` 根据 manifest 选择 Host API 1.x 或 2.x。
- HTTP 编辑器 UI 与业务逻辑位于 `attsontools/athttp`，宿主不复制其组件或 Store。

### 后端模块概览

`lib.rs` 承载主入口 `run()`、通用 command 注册与 Aria2 旧库 capability marker；其余能力按模块拆分：

| 模块 | 职责 | 关键 command |
|---|---|---|
| `lib.rs` | 应用装配、通用 command 注册、Aria2 旧库 capability marker | `open_external_url` 等通用 command |
| `updater/` | 自研更新：check / verify / download / apply | `updater_get_state` / `updater_check` / `updater_download` / `updater_apply` / `updater_cancel` |
| `plugin/` | 签名包校验、staging/registry、Catalog、隔离资源协议、Host API 与 Native Service supervisor | `plugin_inspect_package` / `plugin_install_package` / `plugin_list_installed` / `plugin_set_enabled` / `plugin_uninstall` / `plugin_connect_native_service` / `plugin_native_service_request` |

### 应用运行时

Template、Video、Image 和 Aria2 的运行时只随各自独立应用发布，受签名包清单保护。宿主没有业务 runtime manifest、运行时下载、释放模块或 PSD parser。Windows 更新归档仅保留空的旧 PSD 路径占位供旧 updater 验证，新 updater 不使用它。通用 Linux 辅助窗口使用的 layer-shell 库继续随宿主分发。

### 图片与录屏应用边界

`com.attson.image` 的签名 `.atpkg` 携带 UI、`atimage-service`、Tesseract、语言模型和平台需要的录屏运行时。宿主只验证包和请求，管理后台连接、隔离资源、快捷键与 manifest 声明的 `fullscreenOverlay` / `floatingPin` 等辅助窗口，不实现压缩、OCR、截图选区或录制状态机。

宿主只固定创建 `main` 窗口。辅助窗口从已验签的应用 entry 动态创建；页面关闭后 background service 保持连接，停用、卸载、升级和回滚继续走平台生命周期。旧捕获 CLI、图片命令、固定 capture/pin 窗口、配置读写和录屏缓存 owner 均已移除；Linux 外部命令只保留通用 `--plugin-window` 激活，并使用 `attool-commands.sock`。

通用文件保存和系统快捷键设置入口位于 `plugin::commands`。平台保留文本剪贴板能力；图片写入由图片应用自己实现。历史截图、钉图、录屏配置和缓存不读取、不迁移、不删除。生产包后端测试与剩余交互验收范围见 `docs/testing/image-production-packages.md` 和 `docs/testing/image-host-retirement.md`。

### `src-tauri/src/plugin/http_service.rs`

- 只为已安装、已启用、带合法 `nativeService` 的应用启动或连接 service；入口文件仍由安装 registry 的 hash 契约约束。
- 按 app 解析受控数据目录：HTTP 保持 `${app_data_dir}/http`，剪贴板使用 `${app_data_dir}/clipboard`，Aria2 使用 `${app_data_dir}/aria2`，主图模板使用全新的 `${app_data_dir}/native-services/com.attson.template`，其他应用使用 `${app_data_dir}/native-services/<appId>`；runtime 管理 endpoint/lease、并发启动、owned child 生命周期、版本协商、请求超时和稳定错误码。
- `plugin_connect_native_service` 建立连接，`plugin_native_service_request` 代理 Host API 2.x 请求；service 事件带 `appId` 统一转发给 `PluginFrame`。
- transport 只开放显式领域方法：HTTP 继续映射三项 `host.http.*` 权限，下载原有七个方法及精确的 `download.settings.get`、`download.settings.update` 映射到既有 `host.download.tasks`，`download.settings.reset` 等未知方法仍被拒绝，设置校验和持久化由下载工具 service 负责；模板项目、素材、设置与批量方法映射到 `host.template.project`，网络方法映射到 `host.network.diagnostics`，AI 方法映射到 `host.ai.chat`，抖音解析/抽取、小红书、B 站和 YouTube 五个方法映射到 `host.video.extract`；不提供任意 native service call。视频调用还按方法限制平台 URL host、精确参数字段及无凭证代理，并使用 35 秒 Host 请求预算给 service 内部 30 秒平台/runtime 超时留出稳定错误响应余量；未来 service 新增参数不会自动扩张既有权限。
- 不实现 HTTP、下载或其他应用业务，也不持有业务 SQLite schema；业务状态均由各自版本化 service 拥有。

### `src-tauri/src/updater/`

- `mod.rs` —— 模块声明
- `models.rs` —— `Phase` enum / `ReleaseInfo` / `Snapshot` / `GithubRelease` 结构
- `keys.rs` —— `include_str!(OUT_DIR/verify_public_key.pem)`；`is_enabled()` / `verify_public_key()`
- `check.rs` —— `fetch_latest_release()` + `newer_than_current()` + `expected_asset_name(os, arch)` + `build_release_info()`
- `verify.rs` —— `verify_checksums_signature()` + `lookup_expected_sha256()` + `compute_sha256_hex()`
- `download.rs` —— `fetch_text()` + `download_to_stage()`（流式 + 进度 emit + AtomicBool cancel）
- `state.rs` —— `UpdaterState`：Mutex<Snapshot> + stage_dir + cancel + cached_release + staged_asset
- `commands.rs` —— tauri 命令：`updater_{get_state, check, download, apply, cancel}`
- `apply/{mod, macos, windows, linux}.rs` —— 平台专用替换与重启
- `scripts/{install-linux.sh, update-windows.bat}` —— embed 脚本（`include_str!`）

### 系统托盘

- 宿主托盘复用默认窗口图标和固定菜单行为，内部 ID 使用应用命名空间 `com.attson.attool.main-tray`。
- 不得改回 `main-tray` 等通用 ID：Linux `tray-icon` 仅按 tray ID 生成运行时 PNG 路径，会与采用相同 ID 的其他 Tauri 应用发生图标缓存碰撞。

### Tauri 命令注册

`src-tauri/src/lib.rs` 的 `run()` 在 `invoke_handler![]` 列出全部命令。新增命令必须**同时**：

1. 写 `#[tauri::command]` 函数
2. 在 `invoke_handler![]` 列表追加

否则前端 `invoke('xxx')` 会运行时报错。

## 测试策略

- **逻辑模块** —— Vitest，colocated `*.test.ts`：composable / theme / utils / 插件 Host API、Catalog 与应用管理状态
- **Vue SFC** —— 不写单元测试（不引 jsdom）；改动后人工目视回归
- **后端 Rust** —— updater 模块，以及插件签名、target、路径、hash、原子激活、Native Service supervisor 与协议测试
- **插件** —— Vitest 覆盖动态导航、store 状态和 Host API；真实 Tauri 窗口已验证 Catalog HTTP 的唯一入口、Host API 2.x、停用和重新启用
- **集成** —— HTTP 业务集成测试位于 `athttp`；宿主依赖 `cargo test --lib` 和真实 `pnpm tauri:dev` 流程验证桥接

## 构建与发布

### 本地

- `pnpm build` —— TS 类型检查 + Vite 生产构建（输出 `dist/`）
- `pnpm tauri:build` —— 上一步 + Rust 编译 + 打包

`tauri.conf.json` 的 `bundle.targets` 限制为 `["dmg", "app", "deb", "nsis"]` —— macOS 出 dmg + app、Linux 出 deb、Windows 出 NSIS exe。**关闭 `createUpdaterArtifacts`**：updater archive 由 CI 自己打（不依赖 Tauri signer）。

### CI（`.github/workflows/build.yml`）

两阶段 job 结构：

1. **build matrix（5 平台）**

   每个 runner 跑：
   - `dtolnay/rust-toolchain@stable` 装 target
   - `swatinem/rust-cache@v2` 缓存 Cargo
   - `pnpm/action-setup@v4` + `actions/setup-node@v4` + `pnpm install --frozen-lockfile`
   - `pnpm tauri build --target <triple>` 编译 + 打包
     - env `ATTOOL_UPDATE_VERIFY_PUBLIC_KEY` 从 secret 注入到 `build.rs`（写到 `OUT_DIR/verify_public_key.pem`）
   - `bash .github/scripts/stage-bundles.sh <target> <label> <stage-dir>`：
     - 把 installer 复制到 stage 并规整名（`AT.Tool_<v>_<arch>.{dmg,deb,exe}`）
     - **同时打 updater archive**：macOS `tar -czf .app.tar.gz "AT Tool.app"`、Windows `7z a .exe.zip "AT Tool.exe"`、Linux `tar -czf .tar.gz attool libgtk-layer-shell.so.0`
   - `actions/upload-artifact@v4` 把 stage 全部上传，名 `bundle-<label>`

2. **release job（单 ubuntu-latest，`environment: prod`）** 仅在 tag push 时跑

   - `actions/download-artifact@v4 merge-multiple: true` 把 5 个 bundle artifact 合并到一个目录
   - `find` 生成 `SHA256SUMS`（覆盖 10 个安装/更新制品）
   - `node .github/scripts/sign-checksums.mjs SHA256SUMS`（读 `ATTOOL_UPDATE_SIGNING_PRIVATE_KEY` env）产 `SHA256SUMS.sig`
   - `gh release create <tag> --title "AT Tool <tag>" --notes "" <all files>` 直接发布包含 12 个资产的正式 release

### 触发条件

| 事件 | 行为 |
|---|---|
| `workflow_dispatch` | 仅跑 build matrix，artifact 14 天有效；不进入 release job |
| push tag `v*` | build matrix → release job，直接创建 published release |

### 代码签名

macOS app bundle 使用 `signingIdentity: "-"` 做 ad-hoc 签名，确保 `.app` 内资源被封存，避免下载后因无 sealed resources 被判定为损坏。未配 macOS Developer ID notarization / Windows Authenticode；用户首次打开仍可能触发 Gatekeeper / SmartScreen 警告，按 OS 说明放行即可。

**Updater 签名与 Gatekeeper 无关**，是独立机制：`ATTOOL_UPDATE_SIGNING_PRIVATE_KEY` 签 `SHA256SUMS`，客户端用编译进二进制的公钥（`build.rs` 写到 `OUT_DIR/verify_public_key.pem`）验签。

## 性能 / 包大小现状

- 前端 bundle 不再包含 Monaco 或 HTTP 业务 chunk；独立应用资源只在安装后由自定义协议加载
- Rust 二进制不再包含宿主 HTTP/SSE/WebSocket 实现或 `tokio-tungstenite`
- 已知优化空间：vite 代码分割（命令面板等惰加载）、删除未引用 Naive UI 组件、调整 Rust LTO

## 扩展指南

参考 `AGENTS.md` 的"加新工具的最小路径"章节。

## 决策记录

### 2026-11-10 独立仓库双制品与隔离插件运行时

工具长期采用独立仓库维护，共享业务核心同时生成独立桌面应用和签名 `.atpkg`；AT Tool 负责安装、隔离 UI、权限代理和公共能力。该方案增加了 SDK 与发布基础设施，但避免编译期组合要求重装平台，也避免所有应用继续共享平台级 Tauri 权限和发布节奏。

### 2026-11-11 Root 离线与 Catalog 受保护 PR 发布

Root 私钥保持离线，日常 Catalog 只使用 Root 授权的独立 Signing Key；AT Tool 主仓从公开 Codec Release 验证制品后生成 Catalog PR，而不直接改 Root 或默认分支。该流程牺牲一步发布速度，换取 Root 信任边界、可审计变更和 Catalog 序列单线推进。

### 2026-11-13 HTTP 共享数据由单一原生 Service 持有

`athttp` 独立版和平台插件统一作为客户端连接同一 Native/Data Service，由 service 独占 SQLite、请求取消和 SSE/WS session；插件通过受权限控制的 Host API 代理访问。该方案增加了 service 分发、版本协商和 supervisor 复杂度，但避免依赖 SQLite WAL 让多个 UI 进程共享数据所有权，也避免把任意网络和本地文件权限交给 iframe。

### 2026-11-14 HTTP 仅保留独立应用入口

生产 Catalog 与 Host API 2.x 生命周期验证完成后，平台完整删除内置 HTTP UI、Store、commands 和数据库连接，只保留动态应用入口与 service 桥接。相比隐藏旧入口或保留只读兼容命令，完整退场避免恢复双数据 owner，也确保停用或卸载插件不会触发不可见回退。

### 2026-11-14 Native Service transport 与领域权限分离

平台复用 app-scoped supervisor、握手和事件 transport，但 Host API 仍以 HTTP、下载等领域权限和精确方法白名单对外，不开放任意 native service 调用。该方案增加双层权限映射和事件路由维护成本，换取 supervisor 复用，同时避免一个原生应用借通用桥访问其他领域能力。

### 2026-11-14 Aria2 接管后永久退权旧 owner

`ataria2-service` 首次验证并迁移旧下载库后写入永久 `owned` marker，AT Tool 的旧命令和事件持久化自此拒绝访问旧库；停用或卸载插件也不自动回退。相比保留可逆双 owner，这一选择要求独立 service 具备完整迁移和恢复能力，但避免两个进程在接管边界后继续写入不同副本而造成历史分叉。

### 2026-11-14 插件文档使用 opaque srcdoc 隔离

插件 entry 由 Host 校验后装入不带 `allow-same-origin` 的 `srcdoc`，签名静态资源继续从自定义协议加载，直接导航协议文档则由 CSP `sandbox` 钝化。相比保留每应用 custom origin 或拆成独立 WebView，该方案需要 CORS 与文档前缀装配，但能跨平台阻断子 frame 获得本地 Tauri 调用身份，同时保留现有 MessageChannel Host API。

### 2026-11-18 插件文档改用独立 loopback origin

取代 2026-11-14「插件文档使用 opaque srcdoc 隔离」。每个活动窗口改用随机 loopback 端口与令牌资源 session，在保持父 WebView、插件窗口和 Tauri origin 隔离的同时恢复 WebKitGTK 对模块及相对静态资源的可靠加载；代价是 Host 需要管理本地 listener、精确 CSP、消息来源和 session 撤销生命周期。

### 2026-11-15 后台 Service 与宿主承载辅助窗口

需要页面关闭后持续工作的独立应用使用 `background` Native Service 持有领域状态，签名辅助 UI 仍由宿主以 opaque `srcdoc` 窗口承载并通过受控 activation 通知驱动。相比宿主继续持有业务 owner 或让 service 直接创建原生窗口，该方案增加生命周期与窗口协调契约，但保留单一数据 owner、统一隔离和权限边界。

### 2026-11-15 剪贴板接管后永久退权旧 owner

`atclipboard-service` 在原目录完整性验证成功后写入永久 `owned` marker，宿主旧剪贴板 owner 即使插件停用或卸载也不自动恢复。相比可逆切换，该方案要求独立版与插件版共同承担恢复能力，但避免外部 service 仍运行时宿主重新写入同一 SQLite 和资产目录。

### 2026-11-15 剪贴板仅保留独立应用入口

生产 Catalog、升级回滚和真实旧库生命周期验证完成后，平台完整删除内置剪贴板 UI、SQLite owner、watcher、领域快捷键、commands 与固定窗口，只保留动态应用入口、service 桥接和签名辅助窗口。相比隐藏旧入口或保留兼容命令，完整退场避免宿主再次成为数据 owner，也确保停用或卸载插件不会触发不可见回退。

### 2026-12-02 新模板和 AI 使用全新应用数据

模板和 AI 的独立版与插件版共同连接 app-scoped service。两者从全新目录开始，独占锁避免双 owner；旧 `ecommerce`、`ai` 与 `ai-attachments` 不读取、不迁移、不删除。宿主对应业务实现完整删除，停用或卸载应用不会恢复旧 owner。

### 2026-11-16 跨应用跳转由 Host activation 队列协调

动态应用之间只通过 `host.app.activate` 请求 Host 导航并交付有界 payload，真实来源由当前 session 注入；视频解析继续使用独立领域权限和精确 service 方法白名单。相比复用仅面向同应用辅助窗口的 `host.ui.open`、调用目标 service 或在宿主保留视频专用 handoff，该方案增加两阶段队列状态，但避免源 iframe 提前卸载、跨应用越权和业务特判。

### 2026-11-16 视频应用自持完整解析运行时

`atvideo` 的独立版和插件版共同持有四平台解析 service、专用 YouTube bridge 与固定 QuickJS runtime，不复用宿主或主图模板的 PSD sidecar。相比继续调用宿主命令或立即重写纯 Rust YouTube 提取器，该方案增加独立制品体积和 runtime 发布成本，但保证双制品行为一致，并允许宿主视频实现最终完整退场。

### 2026-11-29 Aria2 仅保留独立应用入口

生产替代版本完成安装、升级、回滚与数据接管验证后，平台删除内置 Aria2 UI、commands、SQLite owner、下载事件和 bundled runtime，只保留动态入口、Host activation、Native Service 桥接与旧根库 capability marker。相比保留隐藏回退或只读命令，完整退场避免双 owner 和重复 runtime，并确保停用或卸载后不会恢复旧实现。
