# Domainry 多端智能工作环境 TODO

## 目标

先交付工程师角色的编码闭环，同时保留客服、销售、管理者等职业角色的扩展边界。

工程师编码环境的终极形态：

- Workspace 是一台稳定的逻辑开发电脑。
- Runtime/Container 是 Workspace 当前的可销毁运行实例。
- Runtime 可以运行在本地节点、云节点或企业私有节点。
- Desktop、Mobile 和 Web 连接同一个 Workspace、Session 和 Run。
- 完整 Goose Runtime 运行在 Workspace Runtime 内，不直接操作物理宿主机。
- 第一阶段只实现工程师角色，不同时启动客服、销售和管理者业务开发。

## 目标代码库

- [ ] `domainry-console`：企业共享控制面与 Enterprise Console，统一身份、组织权限、资源目录、用量预算、研发资产、环境策略和安全治理。
- [x] `domainry-model`：企业模型目录、模型路由和 Provider 控制面，不直接承载企业模型数据面。
- [x] `domainry-usage`：统一用量账本、预算、额度、成本归集和模型调用前的配额预留。
- [x] `domainry-secret`：跨模块 Secret 加密存储、引用、短期租约、轮换和吊销。
- [x] `domainry-guard`：统一 Conversation 消息守卫与反作弊服务；每一条外部会话消息进入 Session/Run 前都必须经过该服务。Prompt Injection 分类适配器内置在同一个 Guard HTTP 进程，直接调用外部模型 Endpoint；不拆第二个 Domainry 服务，只有 Guard 能签发 Admission。
- [x] `domainry-client`：Desktop、Mobile、Web 多角色统一客户端。
- [x] `domainry-deploy`：企业部署、镜像版本、Compose、Helm 和离线安装。
- [x] `domainry-code`：当前仓库，Goose Workspace Runtime、Domainry HTTP 会话/Run 数据面和外部 Coding Agent Provider 宿主；只在 Goose 委派外部 Coding Agent Provider 时使用 ACP，不自研 Coding Agent。
- [x] `domainry-code-protocol`：Workspace、Node、Runtime、Run 和 Event 公共协议。
- [x] `domainry-code-sdk`：具体业务 Agent、Automation、Integration 接入编码 Runtime 的服务端 SDK；统一 Identity 服务认证、Console access、直连/Relay HTTP 数据面和一次性 Conversation Context。它不是 Agent 开发框架，也不承载“哪个 Agent 给哪个 Agent 发消息”的业务逻辑；Session、Prompt、Steer、Stop、Run 状态和交付证据均使用 Domainry HTTP API，运行事件使用 SSE。
- [x] `domainry-code-node`：本地/云端节点守护进程和 Runtime 管理。
- [x] `domainry-code-control`：编码 Workspace 调度、路由和连接管理。
- [x] `domainry-code-relay`：独立加密数据面和 Node 出站隧道。
- [x] 仓库之间只通过版本化包、协议、二进制和 OCI 镜像依赖。
- [x] 禁止 vendor 复制其他仓库的依赖源码。

未来按需增加：

- [ ] `domainry-support-*`：客服职业能力。
- [ ] `domainry-sales-*`：销售职业能力。
- [ ] 管理者驾驶舱优先作为 `domainry-console` 的角色模块，不先创建独立 Runtime。

## P0：架构约束

- [x] Workspace 是持久身份，Container 不是持久身份。
- [x] 一个 Workspace 同时只能有一个可写 Runtime。
- [x] Runtime 可以删除和重建，代码、Session 和 Event 不得丢失。
- [x] 客户端断线不能结束 Agent Run。
- [x] 多端连接必须看到同一个 Run 和同一条事件流。
- [x] Workspace 迁移只能发生在安全检查点，不承诺迁移正在运行的 Shell 进程。
- [x] Runtime 不得访问 Workspace 之外的宿主机目录。
- [x] Runtime 不挂载 Docker Socket。
- [x] Node 高权限进程和 Runtime 低权限进程必须分离。
- [x] 每个 Runtime 只启动一个 Goose 服务，并使用固定内部端口。

## P1：核心领域模型

- [x] 定义 `WorkspaceId`。
- [x] 定义 `NodeId`。
- [x] 定义 `RuntimeId`。
- [x] 定义 `RunId`。
- [x] 定义 `ApprovalId`。
- [x] 定义 `EventSequence`。
- [x] 定义 `SnapshotId`。
- [x] 定义 `RepositoryBindingId`、`EnvironmentBlueprintId` 和 `EnvironmentId`。
- [x] 定义 `WorkspaceSpec`。
- [x] 定义 `RuntimeSpec`。
- [x] 定义 `RuntimeLease`。
- [x] 定义 `NodeCapabilities`。
- [x] 定义 `WorkspaceStatus`。
- [x] 定义 `RuntimeStatus`。
- [x] 定义 `RunStatus`。
- [x] 定义 `WorkspaceEvent`。
- [x] 定义 Local Node、Cloud Node 和 Enterprise Node 能力模型。
- [x] Session 改为关联稳定的 `workspace_id`。
- [x] 删除 Session 对 Docker `container_id` 的长期依赖，不做历史兼容层。

## P2：`domainry-code-protocol`

- [x] 创建独立协议仓库。
- [x] 协议仓库只包含类型、Schema 和生成器，不包含业务实现。
- [x] 定义 Workspace API Schema。
- [x] 定义 Node 注册和 Heartbeat Schema。
- [x] 定义 Runtime 生命周期命令。
- [x] 定义 Run 生命周期命令。
- [x] 定义 Workspace Event Schema。
- [x] 定义 Approval Schema。
- [x] 定义 Snapshot 和 Migration Schema。
- [x] 定义 RepositoryBinding、EnvironmentBlueprint、Environment 和 SessionIndex Schema。
- [x] 生成 Rust 包。
- [x] 生成 TypeScript 包。
- [x] 建立协议版本号。
- [x] 建立协议兼容性检查。

## P2.5：`domainry-code-sdk`

- [x] 建立独立 Go Module；`domainry-code-protocol` 继续只保存类型、Schema 和生成器，不混入调用实现。
- [x] SDK 构造时固定 `agent`、`automation` 或 `integration` 来源，并按来源交换 `console.code_messages.*` 精确 grant；单次消息正文和参数不能覆盖来源。
- [x] `agent` 来源只表示一个具体业务 Agent 服务正在调用编码 Runtime，不表示 `domainry-agent` 框架本身；`domainry-agent` 不依赖 `domainry-code-sdk`，目标 Agent、触发条件、消息内容和完成闭环均由具体业务 Agent 实现决定。
- [x] 通过 Console signed service route 取得 Runtime 连接票据与一次性 Conversation Context；SDK、Source Owner 和浏览器都不持有 Guard Token。
- [x] SDK 到 Runtime 只调用版本化 Domainry HTTP API；Session、Prompt、Steer、Stop、状态查询和交付证据都不暴露 ACP。直连失败后才通过 Relay 转发同一套 HTTP 语义，事件流使用 SSE；Client 与 SDK 的旧 ACP/WebSocket 实现及 Relay 客户端 Socket 透传均已删除，ACP 只存在于 Goose 到外部 Coding Agent Provider 的内部委派边界。
- [x] 支持通过 HTTP 创建 Session、提交普通 Prompt 和运行中 Steer；调用方必须传入自己持久化的稳定 `message_id`，SDK 不在重试时生成新 ID。HTTP 接收回执返回权威 Run ID，连接中断时按 Session Index 与 Event Log 精确恢复，禁止把旧的“最近 Run”猜成本次执行。
- [x] 同步等待由 HTTP Run 状态和 Event Log/SSE 投影有界的最终助手文本，不另外收集 Thought、Tool Call、Tool Result、代码事件或 Diff；助手文本仍按非可信模型输出处理，截断结果不能冒充完整回执。Steer 只返回入队 Run/Message 回执，不伪造完成结果。
- [x] Console 为 Source Owner 提供复用来源 grant、仍受精确 `服务主体 + 来源 + Workspace` 绑定约束的脱敏 Session 状态接口；SDK 通过 `ExpectedRunID` 在 `session/load` 前后校验权威 Session Index 的最近 Run 与终态，再恢复最近一条有界助手文本。并发新 Run、回放文本和模型输出都不能冒充完成、PR、部署或测试回执。
- [x] 提供与 Domainry Client 同语义的 Conversation 消息 SHA-256 指纹；默认拒绝 HTTP 重定向，避免 Identity、Console 或 Runtime 短期凭据跨 Origin 泄漏。
- [x] Runtime 工具审批只进入持久化 Approval/Event Log，由独立 HTTP 审批接口解决；无交互服务客户端不能自动批准，也不存在 ACP 双向请求 ID 被误当作 Prompt 成功的问题。
- [x] 提供绑定 `ExpectedRunID` 的 HTTP 交付证据接口：Runtime 在采集前后确认它仍是 Session 最新终态 Run，并确认 Git 状态未在 PR 查询期间变化；SDK 再用 Console Session Index 前后复核。只返回 HEAD、工作区干净状态、有限变更计数和 PR 元数据，测试、部署、发版在没有 Source Owner 回执时明确为 `not_verified`；公共协议已包含 checked-in Schema/类型，Client Core 已提供相同 HTTP 查询方法。
- [ ] 由确实需要驱动编码 Runtime 的具体业务 Agent 实现、Automation 和 Integration 以普通包依赖接入 `domainry-code-sdk`；禁止 `go.work`、本地 `replace` 或源码 vendor。业务服务之间及 SDK 到 Runtime 都使用 HTTP 业务接口，事件流使用 SSE；ACP 只存在于 Goose 委派外部 Coding Agent Provider 的内部边界。`domainry-agent` 作为通用 Agent 开发框架不接入该 SDK，也不实现 Coding Agent。
  - [x] `domainry-code-sdk v0.1.1` 已作为不可变 GitHub Release 和普通 Go module 正式发布，`go list -m github.com/domainry/domainry-code-sdk@latest` 可解析到 tag `v0.1.1`/commit `b2af49d`；SDK 自身没有 `go.work`、本地 `replace` 或源码 vendor。剩余工作是具体业务 Source Owner 的业务实现与依赖接入，不是继续在通用框架里增加中央桥接。
  - [x] SDK 源码、模块文档、稳定 Message/Run 恢复语义和结构化交付证据调用边界已准备完成；README 的断线示例已修正为在 `Prompt` 返回错误时保存部分结果中的 Run ID，不再引用尚未声明的变量或丢失恢复坐标。
  - [x] 已创建公开 `domainry/domainry-code-sdk` 仓库并发布 Go Module/GitHub Release，当前正式版本 `v0.1.1`；源码边界仍只有 Identity、Console 与 Runtime HTTP/SSE，不包含 ACP、Coding Agent 实现或 `domainry-agent` 依赖，也没有 `replace`、`go.work` 或源码 vendor。`v0.1.1` 已把 Relay Ticket 从 URL query 移到 `Authorization: Bearer`，后续由确实需要编码执行的具体业务 Source Owner 以正式版本接入。

## P2.6：外部 Coding Agent Provider

> Domainry 不实现 Coding Agent。`domainry-code` 里的 Goose 只作为 Workspace Runtime、会话编排层和 Provider 宿主，通过现有 Provider/ACP 接入 Codex、Claude Code、Copilot 等已经实现规划、模型循环和工具调用的 Coding Agent。当前代码中的 `codex-acp`、`claude-acp`、`copilot-acp` 等 Provider 自己运行工具循环（`RUNS_OWN_TOOL_LOOP=true`）；Domainry 不能再叠加一套编码决策循环。

- [x] 架构明确禁止新增 `domainry-code-worker`、自研 Coding Agent、第二套规划器或第二套工具循环；具体客服/销售业务 Agent 也不能冒充编码 Agent。
- [x] 当前 Goose Provider Registry 已包含 `codex-acp`、`claude-acp`、`copilot-acp`、`amp-acp`、`pi-acp` 等外部 Agent Provider；旧 `codex`/`claude-code` CLI Provider 仅是兼容入口，正式 Domainry 环境优先使用 ACP Provider。
- [x] Domainry Runtime 启动时从 Goose Provider Registry 解析 Provider，并拒绝不同时具备 `SESSION_BOUND` 与 `RUNS_OWN_TOOL_LOOP` 的普通模型 Provider；该入口只托管现成外部 Coding Agent，不实现 Agent 或第二套工具循环。
- [x] Environment Blueprint 以不可变版本冻结外部 Coding Agent Provider 与执行模式，Model Route 独立冻结底层模型 Provider、模型、Secret Reference 和计费参数；Control 将两条路由写入启动命令，Node 组合一次性 Bootstrap，Runtime 从 Registry 校验外部 Agent Provider 并用密封配置固定 Provider/模型/模式。任务消息、客户端参数和模型输出不能切换它们，模型 `params` 也不再进入 Goose 顶层配置改写命令或搜索路径。
- [x] 当前发布 Runtime 镜像只安装经过版本锁定和摘要校验的 `codex-acp` 与其 Codex CLI：Rust/Node 基础镜像固定 digest，npm 依赖使用精确版本与 lockfile SHA-512 integrity，构建阶段执行 `npm ci` 后核对版本和可执行文件。Environment Blueprint 把 `coding_agent_provider` 与对应 Runtime 镜像成对冻结，Node 只拉取客户所选 Agent 的镜像；其他 Coding Agent 不再塞进同一个通用镜像，等各自登录契约完成后用独立镜像交付。
- [ ] 外部 Coding Agent 必须使用自身明确支持的账号登录或短期凭据协议，凭据不能进入 Workspace、Agent Shell、事件、日志或客户端；内部 Bootstrap v10 已把 `coding_agent` 与 `model` 完全拆开，Codex 账号登录不再要求 Model Secret，只有需要 API 凭据的其他 Agent 才允许由 Node 兑换模型 Secret。各 Provider 仍需逐项完成，不能把模型 API Key 或宿主机登录目录冒充 Coding Agent 登录。
  - [x] Domainry Runtime 启动外部 ACP Provider 子进程前清空继承环境，再只设置锁定二进制运行所需的 PATH 和 Provider 显式配置；普通 Goose 本地模式仍按原行为继承用户环境。这样模型、Guard、Usage、Code Event、Node 和容器环境变量不会顺带进入外部 Agent 及其 Shell 子进程。
  - [x] 已按先前锁定版本逐项审计 `codex-acp`、`claude-acp`、`copilot-acp`、`amp-acp` 和 `pi-acp`。Provider 在 Runtime 下均启用 `clear_env`，`RuntimeCodingAgentBootstrap` 也只有 Provider 与 Mode；当前镜像只交付精确锁定的 `codex-acp@2.13.0`，它公开 `chat-gpt` 与 `chat-gpt-device-code`。其余四个 Provider 没有满足隔离要求的正式登录材料，也不再占用 Codex Runtime 镜像空间。
  - [x] 已核对 `domainry-secret`：30 秒至 15 分钟 TTL 只约束一次性 Lease Token 的兑换窗口，`redeem` 返回的仍是原始静态 Secret Value，不会向 OpenAI、Anthropic、GitHub、Amp 或 Pi 上游动态签发或吊销凭据。因此 Node 当前使用的 120 秒 Secret Lease 不能冒充外部 Coding Agent 凭据 TTL；需要独立的上游 Credential Broker/Provider 合约。
  - [x] Goose ACP Client 已提供通用内存鉴权入口：只接受 Agent 在 `initialize` 中公开的非 Terminal Auth Method，在 `initialize` 后、`session/new` 前发送 `authenticate`，发送后从长生命周期 Provider Config 中移除鉴权对象；认证错误不记录 Adapter 返回内容。该能力不使用 argv/env，也不会自动把模型 Secret 当作 Agent Secret；Codex 已接入账号浏览器 OAuth，没有接入静态 Secret。
  - [x] Domainry Runtime 已对外部 Coding Agent 登录 fail closed：Runtime 模式下 Provider 没有显式 `AcpAuthentication` 时，在启动 Adapter 子进程之前直接拒绝；不会回退到交互登录、容器用户 HOME、宿主机登录态、环境变量或长期 Token。Runtime 配置同时改为 Bootstrap 白名单封印，未声明的参数与 Secret 不再回退读取环境变量、系统配置或 Workspace 配置文件。
  - [x] Runtime 模式下 Codex 不再通过继承 PATH 搜索可执行文件，而是直接解析并校验 `/opt/praxis-coding-agents/node_modules/.bin` 内的版本锁定二进制；子进程 PATH 只保留锁定命令目录和系统 Node 路径。当前发布镜像未安装的 Provider 会在执行前失败，普通 Goose 本地模式继续使用原搜索路径。
  - [ ] 逐 Provider 定义并实现不向 Agent Shell 继承的账号登录或短期、可撤销登录材料；没有满足契约的 Provider 必须在 Domainry Runtime 启动时 fail closed，不能退回长期 Token、环境变量或宿主机登录态。
    - [x] `codex-acp@2.13.0`：Runtime 固定使用 Adapter 公开的 `chat-gpt` 浏览器 OAuth。Runtime 镜像内的受控 `xdg-open` 把 OpenAI 授权地址送回 Goose，桌面客户端先监听 Adapter 固定的 `127.0.0.1:1455` 回调，再用现有 Workspace Connection 把回调参数作为 JSON 经直连或端到端加密 Relay 转发给目标 Runtime；授权码不进入 URL 日志，工程师不需要开启 ChatGPT 设备码登录。Runtime 只接受 `https://auth.openai.com` 与固定 loopback 回调，并校验 OAuth state。Model Route 的 Secret Reference 对 Codex 为可选，Control 明确丢弃即使存在的引用，Node 不兑换 Secret，Runtime 同时拒绝任何 Codex Model Secret。`@openai/codex@0.172.0` 固定 `cli_auth_credentials_store="ephemeral"`，Token 只留在 Codex 进程内存；持久化 `CODEX_HOME` 只保存配置与 Session 数据，同一 Runtime 内复用登录，Runtime 进程重启后重新登录，不读取宿主机 `~/.codex`。
    - [ ] `claude-agent-acp@0.115.0`：Adapter 的 ACP Gateway 登录会把 Header 转成 `ANTHROPIC_CUSTOM_HEADERS` 并同时写入 Claude Code Query 的进程环境与 settings，当前无法证明 Agent Shell 不继承；Claude Code 虽有 `CLAUDE_CODE_*_FILE_DESCRIPTOR` 原语，但现有 Adapter 没有把 Goose 额外 FD 转交内层 CLI 的契约。必须先取得上游支持并锁定发布版本，或提供同等可验证的非继承通道，当前保持 fail closed。
    - [ ] `@github/copilot@1.0.121`：当前 `copilot --acp` 路径只有 CLI 登录态及 `GH_TOKEN`/`GITHUB_TOKEN` 类环境入口；SDK 的 per-user token 能力不等于 CLI ACP 已提供安全注入。没有上游 ACP 内存鉴权或等价隔离通道前保持 fail closed。
    - [ ] `amp-acp@0.13.0`：当前只发现 `amp login` 与 `AMP_API_KEY` 环境入口，没有不向工具 Shell 继承的 ACP 内存鉴权；保持 fail closed。
    - [ ] `pi-acp@0.0.35`：Pi 主要需要底层 Model Provider Credential，不应虚构一份独立 Coding Agent Secret；当前 Adapter 没有接收 `RuntimeModelBootstrap.secrets` 且不向 Agent Shell 暴露的安全通道。在上游提供内存/FD 鉴权或等价隔离契约前保持 fail closed。
- [x] Goose 为每个 Workspace Session 保持外部 Coding Agent 的 Session 映射、权限请求和流式更新：服务端 SQLite 在首次 Prompt 前以唯一约束持久化 `Workspace Session + Provider + Provider Session`，客户端断线继续保留运行中的 Provider；Runtime 重启或重新装载时必须通过 ACP `session/load` 恢复精确 Provider Session，Domainry 模式恢复失败直接报错，不能退回新会话。Fork 不复制外部 Session 绑定，而是创建独立 Provider Session；ACP 权限请求、文本/思考、工具调用和 Usage 更新继续投影到原 Workspace Session。
- [x] `domainry-agent` 保持通用 Agent 开发框架边界：不依赖 `domainry-code-sdk`，不内置编码委派桥接，不决定客服/销售 Agent 是否调用 Coding Agent，也不保存业务任务到编码 Workspace/Session/Run 的映射。
- [x] 编码平台不改造 `domainry-agent` 或 `domainry-agent-sdk` 的通信层，不增加 ACP Client/Server、中央委派桥接或通用 Agent-to-Agent 消息协议；Agent 之间的消息与调用属于具体业务逻辑，使用各业务 Source Owner 的 HTTP API。
- [ ] 具体客服、销售或其他业务 Agent 在自己的业务仓库中决定目标服务、HTTP 调用、触发条件、消息内容、重试、完成条件和后续动作；确实需要驱动编码 Runtime 时，业务实现再在本进程内调用正式发布的 `domainry-code-sdk`，由 SDK 连接 Goose Runtime，不经过 `domainry-agent` 中央桥接。
- [ ] 具体业务 Agent 服务使用自己的 Identity 应用服务身份，Console 侧只授予 `console.code_messages.agent` 和管理员配置的精确 Workspace 绑定；服务进程不持有 Guard 凭据或外部 Coding Agent 凭据，短期 Runtime、Relay 和 Conversation Context 只在一次连接范围内使用。
- [ ] 具体业务 Source Owner 在自己的持久化存储内保存业务 Task/Delegation 到 Workspace/Goose Session/Run 的恢复映射、稳定 Message ID、内容指纹、事件游标和 Delivery Revision；不在框架内新增编码 Worker 数据库或第二套业务任务状态机。
- [ ] 具体业务 Source Owner 以自己的业务主键与 Attempt 派生稳定 Prompt/Report 幂等键；网络失败只用相同 Message ID 与相同内容重试，禁止生成新 ID 绕过 Guard pending Envelope。
- [ ] 同一业务委派串行驱动一个 Goose Session；后续业务消息按当前 Run 状态排队 Steer 或下一次 Prompt，不允许并发 Run、跨外部 Agent Session 串线或把旧结果冒充当前任务结果。
- [ ] 投递前保存 SessionIndex 基线；连接中断后只接受基线之后出现的新 Last Run ID，待终态后再用 `LoadSession(ExpectedRunID)` 恢复有界输出。外部 Coding Agent 文本仅用于摘要，不能作为 PR、测试、部署或发版证据。
- [ ] 具体业务 Source Owner 在完成前调用 `GetExecutionEvidence(ExpectedRunID)` 取得 Run/Git/PR 原始观察，再按自己的业务契约组合真实测试、部署、审批和发布 Source Owner 回执；Runtime 不输出 Verified/NotVerified，也不判断 Completion Condition。
- [ ] Merge、部署和发版是独立高风险业务动作：只有具体业务任务显式授权、当前策略允许且对应 Source Owner 返回不可变回执时才执行；默认只创建 PR，任何外部 Coding Agent 的文本建议都不能自行扩大权限。

## P3：改造 `domainry-code`

### Runtime 边界

- [x] 把完整 `goose serve` 放进 Workspace Runtime。
- [x] 把服务启动组装逻辑从 `goose-cli` 中提取为可复用 Runtime 入口。
- [x] 固定 Runtime 内工作目录为 `/workspace`。
- [x] Developer、MCP、Shell 和 Git 全部运行在 Runtime 内。
- [x] Runtime 只挂载当前 Workspace Volume。
- [x] Runtime 使用非 root 用户。
- [x] Runtime 不接触宿主机 Docker API。
- [x] Runtime 长期访问密钥不暴露给 Agent Shell 环境。
- [x] Runtime 模型 Provider、模型和长期凭据由 Node 一次性注入进程内存，不写入 Workspace、容器环境变量或 Agent Shell。
- [x] Runtime 启动时消费 Environment 冻结的公开仓库 Clone URL 与 Revision；首次启动拉取到持久化 Workspace Volume，后续启动校验 Git origin，不再由验收脚本手工 `git init` 伪造代码库。
- [x] 生成版本化 Runtime OCI 镜像。
- [x] OCI 镜像与 Goose 二进制版本原子发布。

> 已完成 Containerfile、统一 bake 和 digest 发布锁流程；本轮未执行真实镜像构建或推送。

> `domainry-code` 当前提交已完成发布路径验证：`cargo fmt --all`、默认全工作区 `cargo clippy --all-targets -- -D warnings`、`goose`/`goose-cli` 的 `acp-http` 全 target clippy 均通过；`cargo test -p goose --features acp-http --lib -- --test-threads=1` 为 2268 passed / 0 failed，ACP HTTP 鉴权集成测试为 40 passed / 0 failed。需要真实外部账号的 `providers.rs` 会启动本机 Claude CLI 且没有测试超时，不作为确定性本地回归证据。

### Session 存储拆分

- [x] 从 `session_manager.rs` 拆出 Session 领域模型。
- [x] 拆出 SQLite Repository。
- [x] 拆出 Schema 初始化；未上线阶段不实现 Migration。
- [x] 拆出 Conversation Store。
- [x] 拆出 Tag Store。
- [x] 本地开发只使用一个 SQLite 数据库。

### Durable Run

- [x] 把 Run 生命周期从 WebSocket 请求生命周期中分离。
- [x] Domainry HTTP Prompt 只负责创建或追加 Run，不直接拥有 Run 生命周期；Domainry Runtime 使用专用 HTTP Router，不挂载 `/acp` 写入口。
- [x] 持久化 `run_id`、状态、开始时间、结束时间和错误。
- [x] 客户端断线后 Run 继续执行。
- [x] 支持主动停止 Run。
- [x] Runtime 重启后能够识别未完成 Run。
- [x] 定义 `queued/running/awaiting_input/completed/failed/cancelled` 状态。
- [x] 同一个 Session 同时只能有一个主动 Run。
- [x] 运行中的追加消息通过 Steer 进入同一个 Run。

### Event Log

- [x] 建立持久化 Session Event Log。
- [x] 每个事件分配递增 `event_seq`。
- [x] 支持从指定 `event_seq` 补拉事件。
- [x] 建立 Session Event Hub。
- [x] Desktop、Mobile、Web 可以同时订阅一个 Session。
- [x] 断线重连后补齐缺失事件。
- [x] Event Log 是客户端状态恢复的事实来源。

### 多端审批

- [x] 每个审批请求拥有唯一 `approval_id`。
- [x] 多设备同时响应时只接受第一个有效结果。
- [x] 重复响应返回明确的已处理状态。
- [x] 高风险审批支持限制可信设备。
- [x] 在企业级 typed Tool Policy 尚未发布前，Domainry Runtime 将外部 Coding Agent 的所有工具审批统一按高风险处理并要求可信设备；风险等级不能由 Adapter/模型返回的标题、提示文本或参数自行下调。普通 Goose 本地模式不受影响。
- [x] 审批结果进入 Event Log。

## P4：`domainry-code-node`

### Node Daemon

- [x] 创建独立 Node 仓库。
- [x] 实现常驻 Node Daemon。
- [x] 支持 macOS。
- [x] 支持 Linux。
- [x] 支持 Windows Node、资源探测、登录自启动和宿主机休眠抑制。

> Windows 源码和安装入口已实现；按当前指令未执行跨平台构建或 Windows 真机验收。
- [x] 开机或用户登录后自动启动。
- [x] 使用一个固定本地端口或 Unix Socket。
- [x] 保存稳定的 Node 身份。
- [x] 保存稳定的 Node 签名密钥，注册和 Heartbeat 使用 Ed25519 验签。
- [x] 本地高权限 Runtime 命令使用独立的 `0600` Node API Token。
- [x] 上报 CPU、内存、磁盘和平台能力。
- [x] 上报在线和忙碌状态。
- [x] Control 根据 Heartbeat 超时判定离线状态。
- [x] Control 根据心跳超时把 Local Node 判定为休眠，Cloud/Enterprise Node 判定为离线。

### Runtime Driver

- [x] 定义 `RuntimeDriver` 接口。
- [x] 第一版只实现 Docker Runtime Driver。
- [x] 创建 Workspace Runtime。
- [x] 创建独立 Workspace Volume。
- [x] 启动、停止、检查和删除 Runtime。
- [x] 获取 Runtime HTTP Endpoint 和短期访问票据，不向 Client/SDK 暴露 ACP Endpoint。
- [x] 限制 CPU、内存和 PID。
- [x] 限制 Workspace Volume 磁盘配额。

> `workspace_disk_bytes>0` 只调度到已配置硬配额 Docker Volume Driver 的 Node；Node 创建后复核 Driver、Workspace 所有权、配额字节数和配额模式。普通本地命名 Volume 使用 `0` 明确表示不声明硬配额，不拿容器 writable layer 或软监控冒充配额。
- [x] 删除多余 Linux Capability。
- [x] 禁止任意 Host Path。
- [x] 禁止把 Docker Socket 挂进 Runtime。
- [x] Node 按 Control 下发的 Model Route 向 Secret 获取一次性租约、向 Usage 获取 Runtime Grant，并在每次 Runtime 真正启动时注入和消费一次性内存引导包；不再读取固定 Provider 文件。

> `aws_bedrock` 和 `sagemaker_tgi` 的当前实现会把 AWS 凭据重新写入进程环境，可能被后续 Agent Shell 继承，因此 Runtime 明确拒绝这两个 Provider；不能为了“支持更多模型”破坏凭据隔离。

### Workspace 生命周期

- [x] 创建 Workspace。
- [x] 启动 Workspace。
- [x] 停止 Workspace。
- [x] 休眠 Workspace。
- [x] 恢复 Workspace。
- [x] 删除 Workspace。
- [x] Container 删除后 Volume 和 Session 仍然存在。
- [x] 活跃 Run 时阻止 Workspace Runtime 休眠。
- [x] 休眠前原子冻结新 Run，并持久化带 `event_sequence` 的安全检查点。
- [x] 只允许在 Runtime 已停止且检查点一致时创建本地 Workspace Volume 快照。
- [x] 接入宿主机自动休眠抑制。
- [x] 节点离线时正确展示 Workspace 不可用。
- [x] 第一版不实现自动本地到云端迁移。

> 当前已完成安全检查点和本地不可变快照；跨 Node 传输、恢复和切换仍未实现，因此不把快照能力冒充为自动迁移。

### 连接能力

- [x] 将 P2P/Relay 节点连接能力迁移到 Node 边界。
- [x] 使用设备公钥完成配对和撤销。
- [x] 客户端不能通过连接参数选择任意宿主机目录。
- [x] 支持直连失败后使用加密 Relay。
- [x] Relay 对每个 HTTP/SSE 请求绑定目标 `node_id` 与 Node 连接代次；响应帧只能由收到该请求的同一出站隧道返回，其他 Node 或已被替换的旧连接不能仅凭 `request_id` 写入、终止或移除请求。Relay 文档已删除 ACP/WebSocket 客户端转发的旧描述，明确客户端数据面只有加密 Domainry HTTP/SSE。
- [x] Relay Node 隧道与 Client/SDK HTTP 请求统一使用 `Authorization: Bearer` 传递短期 Relay Ticket，不再把可重放凭据放入 URL query；Node 与 Go SDK 已分别发布 `v0.1.1`，Client Core 已同步升级。
- [x] 本地 `domainry-code-relay` 主线提交 `02e6f0e` 已推送到公开 `domainry/domainry-code-relay` 仓库并发布 `v0.1.0`；源码和 Cargo Lock 只依赖正式 `domainry-code-protocol v2.7.0#40491bb`。

> Control 只签发限定 Node/Workspace/Runtime 的短期票据；Node 主动建立出站隧道。Client 先直连，失败后用 Runtime 短期票据派生 AES-256-GCM 密钥，经独立 Relay 转发 Domainry HTTP API 与 SSE 密文；Relay 不持有 Runtime 密钥，也不读取请求路径、正文或 Agent 消息。Relay 不转发 ACP；ACP 只在 Runtime 内部用于 Goose 委派外部 Coding Agent Provider。

## P5：`domainry-code-control`

- [x] 创建独立编码控制面仓库。
- [x] Node 注册。
- [x] Node Heartbeat。
- [x] 锁定首次登记的 Node 公钥并拒绝伪造注册/Heartbeat。
  - [x] 本地源码已补齐首次 Node Enrollment 授权：协议 `2.7.0` 增加 deployment-owned HMAC Enrollment Proof，Node 仍用自身 Ed25519 私钥签署包含该 Proof 的同一注册事实；Control 只在首次出现 `node_id` 时验证 Enrollment Key，随后锁定 Node 公钥，并要求新的注册时间戳严格大于已消费时间戳。Control 写入 `registration_json` 前清除 Enrollment 与 Ed25519 Proof，Enrollment Key 不与 Secret/Usage/Guard/Relay/Console Context/Runtime Conversation 凭据复用；Compose 与 Helm 只把同一独立 Key 挂载给 Control 和 Node。NetworkPolicy 继续只是网络缩限，不冒充登记授权。
  - [x] 完成 `domainry-code-protocol 2.7.0` 的多语言正式发布、消费方升级、镜像构建和黑盒拒绝验收。
    - [x] 已创建公开 `domainry/domainry-code-protocol` 仓库并发布不可变 GitHub Release `v2.7.0`；Control 与 Node 已删除本地 `path`，通过带 `version=2.7.0` 与 `tag=v2.7.0` 的 Cargo Git 包依赖锁定提交 `40491bb`。同时已创建并发布 `domainry-code-control v0.1.0`，Node 当前正式版本为 `v0.1.1`；未使用 `replace`、`go.work` 或源码 vendor。
    - [x] 已把现有 `@domainry/code-protocol 2.7.0` `dist` 打成标准 npm tarball，并作为带 SHA-256 Digest 的 `v2.7.0` GitHub Release 资产发布；`domainry-client` 的 Web/Core/Engineer 及 `pnpm-lock.yaml` 已删除本地 `file:`，统一依赖该版本包并锁定完整性摘要。当前机器未登录 npmjs，因此不伪造 Registry 发布。Goose 根仓库已删除 Protocol 的跨仓库 `path`，Cargo Lock 锁定正式 `v2.7.0#40491bb`；Guard 则已彻底取消包依赖，Goose 只在自身源码内维护调用 HTTP Contract 所需的最小 DTO、消息事实核对和 AdmissionToken 验签逻辑，没有 `path`、Git SDK 或源码 vendor。
    - [x] Control/Node 已进入 `0.1.1` 九镜像正式发布集合；对运行中的 Control 以独立攻击者 Ed25519 身份完成注册黑盒：任意未认证新 Node、有效自签但缺失 Enrollment、有效自签但 Enrollment HMAC 错误、携带正确 Enrollment 但替换已登记公钥均返回 `400`。当前 Node 的新鲜合法注册首次返回 `200`，相同 Registration Proof 立即重放返回 `400`（stale/already consumed）；验收后 Control 仍只有原来的一个在线 Node，未留下探针节点。
- [x] Workspace 元数据管理。
- [x] Workspace 与 Node 绑定。
- [x] Runtime 启停命令。
- [x] Runtime 路由信息签发。
- [x] 短期访问 Token。
- [x] 删除 Control 自有设备配对和撤销；改为验证 Console 短期设备断言与可信审批签名。
- [x] P2P/Relay 路由信息。
- [x] 离线指令队列。
- [x] 手机推送。

> 手机离线推送由 Runtime 在 Run 完成/失败与待审批事件的同一 SQLite 事务内写入 Outbox，Runtime 使用 Node 一次性内存引导的应用凭据向 Identity 换取短期服务 Token，再向 Console 发布只含生命周期 ID、用户显式会话名和错误码的事件。Notification 负责收件箱、规则与投递，Integration 负责 Web Push 订阅、VAPID 连接和 Provider；Control 与客户端都不是事件发布者，也不接触服务凭据。
- [x] Workspace 在线状态。
- [x] 本地开发使用一个 SQLite 数据库。
- [x] Control Plane 不读取用户代码。
- [x] Control Plane 不持有 Runtime 的宿主机权限。
- [x] Control Plane 不包含 Goose Agent 推理逻辑。
- [x] RepositoryBinding 只保存 Git 元数据和 Secret Reference，不保存 Git 凭据明文。
- [x] EnvironmentBlueprint 使用不可变 `id + version`，由 Control 冻结受信任 Runtime 镜像、仓库、资源、模型、工具、网络和持久化策略。
- [x] Environment 与稳定 Workspace 在同一个 Control SQLite 事务内创建，运行状态继续以 Workspace/Runtime 为事实来源。
- [x] SessionIndex 只保存所有者、Workspace、Environment、角色、状态、时间、Run 和 Usage Reference，不接收消息、代码、Diff 或 Event Log。

> SessionIndex 不再依赖浏览器上报：Runtime 在 Run 创建、完成、失败和待审批权威事件的同一事务内写入持久 Outbox，Console 用 Runtime 的短期应用服务身份接收后，通过方法、target 和 owner 绑定的签名上下文投影到 Control。Control 从 Workspace 反查 tenant、organization、owner 和 Environment，并按 `last_run_at` 忽略旧事件、对重复事件幂等返回；客户端断线不影响索引收敛。完成/失败索引写入 `usage-ledger:run=<run_id>`，消息正文、代码、Diff 和 Event Log 始终不进入 Control。

## P6：`domainry-console`

### 定位与当前代码结论

`domainry-console` 是跨职业、跨客户端的企业共享控制面，也是截图中 Enterprise Console 的产品宿主。它负责回答“谁可以在什么组织范围内，使用哪些企业资源和职业能力”，但不负责实际运行编码 Agent、容器或业务角色流程。

当前代码还不能算 Console 实现完成：

- [x] 正式定名为 `domainry-console`；`Domainry Platform` 只表示整套产品与服务体系。仓库目录、Go Module、二进制、SQLite、HTTP 路由、事件 audience/grant、Control issuer、Client 类型、Compose、Helm、镜像和发布清单不保留旧 `platform` 兼容名；设备协议的 `platform=desktop|web|mobile` 保留原义。
- [x] 已完成一次现状盘点：当前目录只有前端、`PRODUCT.md` 和早期 `.bootstrap-model.json`，没有可启动的 Console 后端源码、数据库装配、部署入口或完整管理页面。
- [x] 已确认当前 `App.tsx` 只有登录、首次改密和平台总览壳；设备、Role Module、客户端策略只存在于 `project-client.ts` 类型和请求客户端中，页面与真实后端均未形成闭环。
- [x] 已确认 Identity、Notification、Audit、Knowledge、Integration、Scheduler、Report、Monitoring 等能力已有独立源码仓库；Console 必须通过版本化包/SDK 组合这些能力，不能复制它们的表、领域逻辑或 HTTP 状态机。
- [x] 已确认当前没有统一的 Conversation 消息准入安全 owner：Identity Guardrail 只做资源/动作/字段拒绝；Goose Prompt Injection Scanner 可关闭且当前主要扫描 Shell 工具调用；Agent/Evaluation 的注入、越权、工具绕过和数据泄露能力属于执行点与离线发布门禁。
- [x] 删除“登录页就是 Console”的错误交付口径；登录只是进入 Enterprise Console 的门禁，企业管理能力才是 Console 主体。
- [x] 不再把 `.bootstrap-model.json` 当作权威模型；后续直接维护 Console 自有源码、公开契约和组合入口，不使用 builder、Blueprint、Manifest 或 `go.work`。
- [x] 建立真正的 `domainry-console` 源码仓库结构、后端、前端、打包与部署入口。

### 强制架构边界

- [x] Console 只拥有跨模块编排和 Console 自有数据，不重新实现已有基础模块。
- [x] `domainry-identity` 唯一拥有登录、用户、组织、Membership、角色、Capability、Data Scope、SSO、SCIM、服务账号和访问策略。
- [x] `domainry-notification` 唯一拥有通知模板、收件箱、偏好、投递策略和通知治理；`domainry-integration` 唯一拥有 Web Push 订阅、连接、凭据配置和第三方 Provider 调用。
- [x] `domainry-audit` 唯一拥有不可变审计事件与审计查询；Console 只挂载审计页面和聚合筛选条件。
- [x] `domainry-knowledge` 唯一拥有知识库、资料、索引、搜索和成员权限；Console 只提供企业资产入口及绑定关系。
- [x] `domainry-integration`、`domainry-connectors` 唯一拥有企业连接、OAuth、凭据、Connector 定义与 Provider；Console 只管理启用范围和展示入口。
- [x] `domainry-scheduler` 唯一拥有定时计划、触发、重试和死信；Console 的 Automations 页面只做授权后的计划管理与执行证据展示。
- [x] `domainry-report` 提供业务分析与快照，`domainry-monitoring` 提供运行健康与容量；Console Overview/Analytics 使用它们的公开契约，不直接跨库拼 SQL。
- [x] `domainry-guard` 唯一拥有 Conversation 消息准入策略、检测器版本、判定和反作弊证据；Identity 的静态 Access Policy/Guardrail 不能冒充消息内容检测。
- [x] `domainry-evaluation` 继续拥有离线对抗评测和发布门禁，不参与生产请求实时放行，也不能成为在线安全事实来源。
- [x] `domainry-code-control` 继续唯一拥有 Node、Workspace、Runtime 路由、命令和编码运行态；Console 不创建容器、不持有 Docker 权限、不读取代码和会话正文。
- [x] `domainry-code-node` 继续唯一执行 Runtime 生命周期；Node 只信任 Control 命令，不接受浏览器或 Console 直接下发宿主机命令。
- [x] `domainry-client` 只负责多端产品体验和 Role Module 渲染；前端导航隐藏不能代替 Identity/Console/Control 的服务端鉴权。
- [x] `domainry-deploy` 只拥有镜像、Compose、Helm、离线包、安装与回滚资产；Console 展示期望状态和部署回执，不复制部署实现。
- [x] Console 与其他仓库只通过发布的包、SDK、协议和服务 API 集成，禁止 vendor 源码。

### 领域 Owner 分配

- [x] Console 拥有 `EnterpriseSettings`、`RoleModuleRelease`、`ClientPolicy`、`DeviceRegistration` 和 `AssetBinding`。
- [x] Code Control 拥有 `RepositoryBinding`、`EnvironmentBlueprint`、`Environment` 和 `SessionIndex`；SessionIndex 只保存所有者、Workspace、角色、状态、时间和用量引用，消息、代码、Diff 与 Event Log 仍留在 Runtime。
- [x] Model 拥有 `ModelCatalog`、`ModelPolicy` 和 `ModelRoute` 控制面；模型凭据只引用 Secret，不进入目录记录，Model 服务本身不直接调用 Provider。
- [x] Usage 拥有 `UsageLedger`、`Budget`、`QuotaReservation` 与 `QuotaDecision`，按企业、组织、用户、角色、Workspace 和模型归集。
- [x] Secret 拥有 `SecretReference`、加密 Secret Value、`SecretLease`、轮换和吊销；Console 只展示脱敏元数据。
- [x] Guard 拥有 `ConversationMessagePolicy`、`DetectorRelease`、`ConversationMessageDecision`、`SecurityFinding` 和 `AdmissionToken`。
- [x] Console 只保存各 source owner 资源与组织、角色、项目、Environment 的绑定关系，不复制资源本体和执行状态机。

> Model、Usage、Secret 已分别形成独立 HTTP Source Owner，固定监听 `31940`、`31941`、`31942`，各自使用一个 SQLite 与 caller/operation 绑定的服务凭据；公开源码仓库和 GitHub Release `domainry-model v0.1.0`、`domainry-usage v0.1.0`、`domainry-secret v0.1.0` 已发布。Control 启动 Workspace 前先解析 Model Route；Codex 路径保存模型路由与计费事实但不要求 Secret Reference，只有需要 API 凭据的其他 Agent 才由 Node 取得一次性 Secret Lease 并兑换模型凭据。Usage Runtime Grant 仍限定 tenant/organization/user/role/workspace/model。协议已演进为 `2.8.0` 的 `schemas/v2` 唯一当前契约，不保留旧运行时兼容层；正式 TypeScript 包已随 GitHub Release `v2.8.0` 发布。Model、Control、Node、Runtime 和 Client 的相关测试与静态检查已通过，真实 ChatGPT 账号登录仍需在发布镜像的本地环境完成验收。

> Code Control 已在同一个 `control.db` 内实现 GitProviderConnection、RepositoryBinding、不可变版本 EnvironmentBlueprint、Environment 和 SessionIndex。Provider Connection 作为组织级连接边界统一保存无凭据 HTTPS Endpoint 与 Secret Reference；RepositoryBinding 只引用连接并声明仓库路径、默认分支和每用户环境上限。Environment 创建通过 `BEGIN IMMEDIATE` 原子校验并发上限、生成稳定 Workspace，Blueprint 同时冻结 Runtime 镜像、外部 Coding Agent Provider 与执行模式；SessionIndex 的公开请求类型没有消息、代码、Diff 或 Event 字段。对应协议为 `2.8.0`，Rust、TypeScript 源契约、JSON Schema 与正式 Release 包已同步。首次 Node 登记同时要求 deployment-owned HMAC Enrollment Proof 与 Node Ed25519 持钥证明，登记后锁定公钥并拒绝旧注册时间戳重放，数据库不保存两个瞬态 Proof。浏览器、Desktop 与 Mobile 只连接 Console；Console 根据 Identity Principal、精确 Capability、原始 Data Scope 和 Console 唯一拥有的 DeviceRegistration 签发两分钟、方法与完整 target 绑定的 HMAC 上下文。Control 校验 issuer/audience/有效期/一次性 request ID，并按 Workspace/Environment/Session/Approval 的 tenant、organization、owner 再授权。Control admin Token、Control 设备表和设备配对接口已删除，不做双库或历史兼容。设备登记要求 Ed25519 私钥持有证明，客户端只能得到 `registered`，只有 `device_registration.update;all` 管理员才能提升、限制或撤销信任。部署只暴露 Console `31800`；Console→Control 身份 HMAC 只挂载给 Console 与 Control，Control→Runtime Conversation 则使用独立 Ed25519 密钥对，私钥只挂载给 Control，Node 只把公钥放进一次性 Runtime Bootstrap 内存供验签，不写 Workspace Volume、环境变量或 Agent Shell。Runtime 因而不能伪造其他用户身份。

### 前端视觉约定：Quiet Native / 静谧原生

> 已确定以 `domainry-console/design-concepts/enterprise-console/01-quiet-native.html` 为正式视觉方向。该 HTML 是视觉与交互参考，不是正式业务实现；其余四套概念不进入产品开发。后续 Console、工程师 Role Module、Web、Desktop 和 Mobile 使用同一品牌核心，只根据任务和设备调整信息密度、导航方式与布局优先级，不为客服、销售或管理者另造互不相干的皮肤。

- [x] 选定 Quiet Native：明亮系统画布、轻量导航、克制蓝色主操作、细分隔线、低阴影和清晰排版；不沿用重黑导航、荧光色或传统卡片墙方向。
- [x] 把选定方向固化到 `domainry-console/frontend/DESIGN.md`，删除当前深蓝企业后台与通用 SaaS 视觉口径，只保留实现中真实使用的语义 Token、排版、密度、网格、形状和交互规则。
- [x] 建立统一语义颜色：浅灰系统画布、白色工作表面、近黑正文、冷灰次级文字与分隔线、克制蓝色主操作/选中/焦点，以及独立的成功、警告、危险、信息颜色；状态不得只靠颜色表达。
- [x] 建立统一字体角色：中文与普通 UI 使用系统无衬线字体栈，代码、ID、版本、金额和时间使用等宽数字；普通控件与正文默认不小于 14px，次级元数据不小于 12px。
- [x] 建立统一几何与密度：桌面控件 36–40px、移动触控目标至少 44px；控件圆角 6–8px、真正的面板最多 10–12px；阴影只用于浮层或真实空间层级，禁止卡片套卡片。
- [ ] Enterprise Console 使用轻量侧栏、当前企业上下文、多角色事实、命令搜索、通知和用户入口；导航按全部有效角色聚合后的 Capability 和工作域逐级披露，不把全部模块永久铺成长列表。
  - [x] 侧栏只展示当前有效 Capability 对应的工作域，并按工作域折叠；活动页面所在组自动展开，命令搜索、通知和用户入口保持全局可达。
  - [x] 当前企业上下文展示租户事实与全部有效角色；角色是同一租户内并行生效的授权集合，不提供角色切换，也不把 `default_role` 当成权限收窄条件。
  - [ ] 多企业运行时切换仍需 Identity Session 候选上下文、一次性选择凭据和跨 Tenant 会话原子替换闭环；多角色不需要切换。
    - [x] 已纠正错误的单角色会话设计并正式发布 `domainry-identity-sdk v0.1.54`：删除 `active_role`、`SwitchRoleRequest`、`SessionRoleAuthentication` 和 `POST /auth/session/role`；Tenant 选择只选择隔离边界，不接受 `role_key`。
    - [x] 已正式发布 `domainry-identity v0.2.110`：Session、JWT、Refresh Token 与数据库不再保存单一活动角色，`Me`、Bearer Principal 和会话签发均从当前用户全部有效角色聚合 Permission、Data Scope 与 Authorization Revision；`default_role` 只作为稳定展示提示。SDK 与 Identity 均未使用 `go.work`、本地 `replace` 或源码 vendor。
    - [ ] 多企业切换需要 Identity 服务端安装级 Subject/Tenant Membership、一次性选择凭据、跨企业 Session 原子替换和正式 SDK Adapter 共同闭环；不能用前端候选列表伪造同一主体的多企业成员关系。
      - [x] `domainry-identity-sdk` 已补齐多企业会话协议：认证完成但存在多个 Membership 时返回 `tenant_selection_required`；一次性选择凭据只进入独立 HttpOnly Cookie，浏览器只能看到安全候选与到期时间。首次选择企业与已登录后的企业切换都由 `POST /auth/session/tenant` 完成，后者强制使用同一当前会话的 Bearer + Refresh，并要求成功后签发新逻辑 Session。Application 包装层不会吞掉角色/企业切换能力，Remote Adapter 和 Capability Discovery 已同步。测试源码和静态检查已补齐，未执行构建或测试。
      - [x] Identity 已把安装级 Subject/Credential 与企业内 User Profile 分离，持久化 Subject→Tenant→User Membership；同一安装主体可以拥有多个活动企业成员关系，全局密码凭据与锁定状态不会按 Tenant 复制。
      - [x] Identity 已增加安装级、短期、只存摘要的一次性企业选择凭据；密码/MFA 完成后只为当前应用、登录策略和认证强度允许的活动 Membership 返回候选，消费凭据与创建首个 Refresh Session 在同一 SQLite owner transaction 内完成，失败回滚且重放拒绝。Subject 最终擦除同时删除未过期选择凭据。
      - [x] Identity 已增加跨企业 Session 切换领域实现：当前 Bearer/Refresh 必须属于同一 Tenant、User、Application、Session 与认证上下文，并通过安装级 Subject 解析目标 Membership；目标企业重新校验应用注册、用户状态、全部有效角色、本地密码策略和 MFA 强度，再用一个数据库事务吊销旧 Refresh Session 并创建新逻辑 Session，使旧 Access Token 立即失效。已补齐成功、无关 Membership、目标策略拒绝、MFA 强度拒绝、并发重放和事务回滚测试源码；按仓库约定未执行构建或测试。
      - [x] Identity 本地源码已把 `TenantSelection`、`CompleteTenantSelection` 与 `SwitchSessionTenant` 映射到 SDK Adapter：Adapter 实现 `SessionTenantAuthentication`，登录结果不再丢失一次性选择凭据，Session/CurrentSession 使用同一套服务端 Membership、目标应用、用户状态、角色、登录策略与 MFA 强度规则投影安全候选；Browser Gateway 因而可以把选择凭据只保存在 HttpOnly Cookie，并用当前 Bearer + Refresh 执行原子跨 Tenant 替换。已补领域与 Adapter 回归测试源码，只执行格式化和静态差异检查，未运行构建或测试。
      - [x] Console 本地源码已接入首次企业选择和已登录企业切换：登录状态机识别 `tenant_selection_required`，候选只取 Identity 响应；Shell 展示当前 Tenant 与全部有效角色，只有服务端返回多个 Membership 时才提供切换入口，成功后整体替换 Session 并重新建立 Tenant 绑定的浏览器设备上下文。已补前端回归测试源码，未运行构建或测试。
      - [x] 已正式发布包含上述 Adapter 实现的 `domainry-identity v0.2.111`，并将 Console 通过普通 Go module 依赖从 `v0.2.110` 升级到 `v0.2.111`；Identity commit `9f5afd7` 与 Console commit `2d93aa3` 已推送到各自现有 `main`，没有使用 `go.work`、本地 `replace` 或源码 vendor。
      - [ ] 使用正式发布依赖完成多企业首次选择、已登录切换、旧 Session 立即失效和设备上下文重建的运行验收；本轮只按发布指令完成版本发布与依赖升级，未执行构建或测试。Identity GitHub CI 当前在下载被改写过内容的 `domainry-orm v0.1.36` 时触发 checksum mismatch，该既存供应链问题需要由 ORM 发布不可变新版本并由依赖方升级，不能靠修改校验值掩盖。
- [x] 中文为主；只为 `MCP`、`SSO`、`Guard` 等必要技术术语保留英文，不在每个导航项中机械重复中英文。
- [x] 工程师工作台保留同一视觉核心，但把主空间让给 Conversation、代码、Diff、终端和 Run 证据；`domainry-client` 已移除暖纸色、荧光绿和整页黑色顶栏，统一采用 Quiet Native Token，暗色只用于代码、Diff、终端和日志内容表面。
- [x] Mobile 不缩小桌面表格，而是重排为任务、风险证据、审批动作和状态回执；底部导航、抽屉和安全区遵守移动端触控约束。
  - [x] 工程师 Client 在窄屏下按“待审批 → 当前对话 → Session”重排，待审批证据不再落在桌面两列布局末尾；允许/拒绝操作保持明确标签和至少 44px 触控高度。
- [ ] 所有正式页面覆盖默认、悬停、选中、焦点、禁用、加载、空、错误、冲突、拒绝和成功状态，并支持键盘导航、可见焦点、`prefers-reduced-motion` 和窄屏重排。
  - [x] Console 已建立统一 `SurfaceState` 与 HTTP 状态分类：加载、空、普通错误、`409` 冲突、`401/403` 拒绝和成功具有独立语义、图标与稳定内容足迹；Overview、Console 自有资源页、通用 Source Owner 列表和拒绝页已接入。
  - [x] Console 正式弹窗已统一使用 `AccessibleDialog`，具备焦点圈定、`Escape`/遮罩关闭、关闭后焦点恢复、页面滚动锁定和可访问名称；不再由各页面手写不完整的 `role=dialog` 外壳。
  - [x] Console 移动侧栏已从“仅位移隐藏”改为收起时 `inert`/`aria-hidden`、展开时锁定页面滚动并圈定焦点，支持 `Escape` 关闭和恢复菜单按钮焦点；Button/Input 统一恢复 3px 可见焦点环，Code Control 高密度表格补齐窄屏字段标签。
  - [x] Console 命令搜索已补齐输入框与结果之间的 `ArrowUp`/`ArrowDown`、结果首尾 `Home`/`End` 键盘移动，查询中和结果数量通过 polite live region 播报；关闭弹窗后仍由 `AccessibleDialog` 恢复触发按钮焦点。对应前端回归测试源码已加入，按仓库约定未运行测试。
  - [x] Lifecycle、Identity、Integration、Knowledge、Analytics、Guard、Audit、Automations、Source Control 与 Code Control 的 Loading/Empty/Capability Denied 已迁入统一状态区域；旧的页面级 `loading-rows` 与 `empty-state` 分叉已清除。
  - [x] 各高密度页的列表、编辑与壳层操作回执已统一保留原始错误对象，并通过 `FailureNotice` 区分普通错误、`409` 并发冲突与 `401/403` 权限拒绝。
  - [x] Console 高风险操作已移除浏览器原生 `confirm`/`prompt`，统一接入支持焦点圈定、校验错误和危险语义的 `AccessibleDialog`；嵌套弹窗只允许最上层响应 `Escape` 与 `Tab`，避免 Identity、Integration、Guard 等编辑弹窗中的二次确认破坏键盘焦点。
  - [ ] 完成键盘、降动效和窄屏实机验收。
- [ ] 正式 UI 验收同时检查 Console Shell、一个高信息密度管理页面、工程师工作台和 Mobile 审批页面；只有四者看起来属于同一产品且任务优先级正确，才算视觉契约完成。

### 独立会话守卫服务：`domainry-guard`

> 这是 Conversation 的强制消息准入边界，不代理模型 Provider，也不重复扫描规划、摘要、记忆压缩等内部模型调用。每一条来自用户、设备、外部 Agent、Automation 或 Integration 的消息，在写入可供 Agent 使用的会话历史和创建/Steer Run 之前必须先完成反作弊判定。

- [x] 建立独立源码仓库和版本化 HTTP Contract/SDK，供 Rust Runtime、Console、Client Gateway 和未来职业服务调用，禁止复制检测规则源码；调用方语言不能反向决定 Guard 服务端语言。
- [x] Guard 主服务收敛为 Rust 单 HTTP daemon；只有固定服务启动入口，不提供 CLI、子命令、离线扫描命令或第二种运行模式。`anti-fraud` 只作为规则引擎语义参考，不能因为参考仓库使用 Go 就把 Guard 主服务实现为 Go。
- [x] 服务使用一个进程、一个固定端口和一个固定 SQLite 数据库启动；生产可以切换企业数据库，但开发期间不来回切库。
- [x] 定义统一 `EvaluateConversationMessage` 接口，输入包含 tenant、organization、user、role、device、source、session、Conversation Revision、message、附件摘要、Capability 快照、最近消息和幂等键。
- [ ] 覆盖 Session 首条消息、普通追加消息、运行中 Steer、Desktop/Web/Mobile 消息、具体业务 Agent 通过自身 HTTP 业务接口触发的消息、Automation 消息、Integration/Webhook 消息和恢复后重放消息。
  - [x] 工程师编码链路已覆盖 Session 首条/普通追加 Prompt 与运行中 Steer；Desktop 是同一 Web 应用的 Tauri 宿主，Web 与手机 PWA 复用同一 `WorkspaceHttpSessionAdapter`，每次提交都取得短期签名 Conversation Context，并用持久化 `message_id + fingerprint` 精确重试 Guard pending Envelope。Client Core 已删除内存型默认存储，所有调用者必须显式提供跨进程重启持久化的 pending message store。
  - [x] Runtime 重启不会把未判定消息写入 Agent 历史：pending/待审 Envelope 保留；已消费 Admission 与消息/queued Run 使用同一 SQLite 事务交接；运行中 Run 重启后明确失败，不自动重放可能已经产生外部副作用的执行。
  - [x] Console 与 Control 已建立服务消息身份桥：Identity 短期应用服务 Token 分别通过 `agent`、`automation`、`integration` 三条独立 signed route/grant 换取 Runtime 连接票据和一次性 Conversation Context；Control Principal v2 使用与设备断言互斥的服务断言，来源由路由固定派生，浏览器和请求正文不能冒充。
  - [x] `domainry-code-sdk` 把 Identity 服务 Token、Console access、直连/Relay HTTP、Prompt/Steer 和一次性 Conversation Context 组合为统一 Go 调用边界；调用方必须提供持久化的 Workspace、Session、`message_id` 和内容指纹。SDK 已删除 ACP Client 与 WebSocket 依赖。
  - [x] Console 已增加管理员可维护的精确服务投递授权：只有启用的 `服务主体 + agent/automation/integration 来源 + Workspace` 绑定才能签发服务 Conversation Context；未绑定请求直接拒绝，不能凭租户级 grant 横向访问其他 Workspace。
  - [ ] 具体客服/销售等业务 Agent 尚未实现面向 Coding Agent 的业务 Handoff；该逻辑必须位于对应业务仓库，由业务 Agent 通过自己的 HTTP 业务接口完成消息流转，并在需要编码执行时于本进程调用正式发布的 `domainry-code-sdk`，同时持久化自己的业务映射与结果。`domainry-agent` 不提供中央委派桥接；Automation 与 Integration/Webhook 同样由各自 Source Owner 执行实际 Handoff。第一阶段工程师客户端不能冒充这些来源。
- [ ] 所有入口必须汇聚到同一个服务端 Admission Guard；Client 直接调用、Runtime 内部调试接口或角色模块不得存在绕过入口。
  - [x] 编码 Runtime 的 Domainry 启动模式现在强制要求 `ConversationGuard`，并拒绝启用会直接创建本地消息的 Goose Scheduler；普通 Goose CLI/Desktop 仍可独立运行，但不能以 `DomainryRuntime` 身份进入无 Guard 分支。Live Voice 在 Guard 模式下继续明确关闭，避免未经逐条转录准入就写入会话。
  - [x] Domainry Runtime 只暴露受 Guard 保护的 HTTP Session/Run 写面与只读 Delivery Evidence；不对 Client/SDK 暴露 Goose ACP 管理面。导入 Session、修改 System Prompt/Prompt Template、直接调用工具、修改 Extension/App/Recipe/Provider/Secret/Config 等能力全部不进入 Domainry HTTP API；Provider、Model、Mode 和 Thinking Effort 不能绕过冻结 Environment 在 Session 级改写。普通 Goose 模式仍可使用 ACP 与 MCP App HTML Proxy，Domainry Runtime 专用 Router 不挂载 `/acp`、`/mcp-app-proxy` 或 `/mcp-app-guest`，因此不会为 MCP App Guest 再绑定一个随机 loopback 监听端口。路由级回归覆盖这些管理/代理入口始终不存在，以及 Session、Run、Steer、Event、File、Terminal、Approval 和 Activity 表面缺少对应 Token 时统一拒绝；本轮 `acp-http` 库测试 2268 项与 ACP HTTP 鉴权集成测试 40 项全部通过。
  - [x] Console 的服务消息入口使用 Identity application-service verifier 校验 audience 与精确 grant，并查询 Console 自有的精确 Workspace 投递绑定，再签发方法、target、tenant、服务 subject、Workspace 和来源绑定的两分钟 Control Context；Control 拒绝同时缺失或同时携带设备/服务断言，并禁止 Runtime 事件服务身份签发 Conversation Context。
  - [ ] 具体业务 Agent、Automation 与 Integration/Webhook 仍需在各自 Source Owner 中以普通包依赖接入 `domainry-code-sdk`；服务间业务消息和 SDK 到 Goose Runtime 的数据面都走 HTTP，不存在 `domainry-agent` 中央桥接或 Agent-to-Agent ACP。各 Source Owner 只能取得精确 Workspace 绑定下的短期连接材料，不能持有 Guard 或外部 Coding Agent 凭据。所有路径都必须持久化 Session/Message 幂等事实，不能回退为请求体自报来源、复用工程师设备入口或复制 SDK 源码。
- [x] 消息先写入隔离的待判定 Envelope；当前只有 `allow` 能进入 Agent 可见 Conversation History、Event Log 的消息正文并触发 Run。`sanitize` 保留在版本化 Contract 中，但在没有正文变换器与“净化后内容摘要”签名绑定前，Guard 必须拒绝发布任何映射到 `sanitize` 的策略，不能把原消息冒充为已净化消息。
- [x] `block`、`require_approval` 或 `quarantine` 不得创建/Steer Run，也不得触发任何业务模型调用或工具执行；Event Log 只记录脱敏状态与 Finding 引用。
- [x] 检测直接 Prompt Injection、Jailbreak、角色覆盖、系统提示提取、越权指令、工具权限绕过、审批规避、敏感数据套取和恶意操作诱导。
- [x] 检测编码/混淆、跨语言、分段消息、多轮渐进式绕过、重复试探、重放、消息来源伪造和自动化滥用。
- [x] 附件正文、引用内容或外部资料只有在本次消息显式携带并将进入 Conversation 上下文时才纳入判定；后续工具读取的网页、代码和知识库内容继续由 Runtime 的工具/上下文安全边界处理，不把两类责任混在一起。
- [x] 判定固定为 `allow`、`block`、`require_approval`、`sanitize` 或 `quarantine`，并携带原因码、风险级别、命中的策略/检测器版本和允许的处置动作。
- [x] `AdmissionToken` 必须签名并绑定 tenant、organization、user、role、device、source、session、Conversation Revision、上下文摘要、message_id、消息摘要、附件摘要、策略版本、检测器版本、过期时间和一次性 nonce。
- [x] 同一个 idempotency key 和相同消息事实精确重试时返回原判定；同 key 内容变化必须冲突，不能重新取得一次放行机会。
- [x] Runtime 在追加 Conversation Message、创建 Run 或执行 Steer 时重新校验 AdmissionToken；缺失、过期、重放、签名错误或消息摘要变化时拒绝。
- [x] 安全服务不可用、判定超时或策略版本不可解析时 fail closed；消息保留为待处理 Envelope，恢复后按同一幂等身份重试，不能静默丢失或直接放行。
- [x] 检测器采用确定性规则、Guard 内置 Prompt Injection 分类适配器和可选专用安全模型组合；目标业务 Agent/模型不能给用户消息签发安全通过结论。
- [x] 确定性检测器阈值、规则包和例外规则版本化、签名、灰度发布并支持快速回滚；规则引擎支持条件树、优先级、shadow/disabled、时间窗、确定性采样与 max/sum 风险聚合。
- [x] Guard 内置分类适配器和可选专用安全模型定义版本锁定的模型/Risk Signal Contract、独立超时预算、max-score 结果融合与 required/optional 故障处置；模型后端只返回风险信号，由 `domainry-guard` 独占 Admission 签发与最终处置；目标业务模型不能作为安全判定器。
- [x] 支持企业、组织、角色、消息来源和风险级别策略；Identity 负责“谁有权发消息/配策略”，Guard 负责“这条消息能否进入 Conversation”。
- [x] Guard SQLite 只持久化请求指纹、判定响应和脱敏证据索引，不持久化原始消息、附件正文或最近消息正文。
- [x] 原始消息和附件正文默认不写 Finding、Audit、日志、Trace 或指标；Finding 只保存必要的脱敏片段、摘要、分类、证据坐标和 Decision 关系。
- [x] Audit 记录策略/检测器发布变更、人工复核、阻断、待审、隔离和高风险放行，只保存 ID、原因码、风险及版本，不复制完整消息正文。
- [x] Monitoring 暴露判定延迟、各 Verdict 计数、待复核 Finding 积压、超时、检测器错误、活跃策略/检测器发布、人工复核和误报/漏报反馈，不使用 tenant/user/session/message 作为指标维度。
- [x] 建立误报、漏报和威胁确认反馈闭环；人工放行绑定原 Session、Conversation Revision、Message 和三类摘要，同一 Finding 只能最终复核一次并签发一次性 Admission，不能生成永久白名单。
- [ ] 使用 `domainry-evaluation` 的注入、越权、工具绕过和数据披露场景作为检测器发布门禁；不得为 Guard 或 Evaluation 增加 Guard 专用 CLI，后续应通过 Evaluation 的服务工作流或 CI 调用 Guard HTTP 完成。
  - [x] `domainry-evaluation` 已增加可复用 CI Workflow 和冻结场景包，直接调用 Guard HTTP，覆盖正常对照、Prompt Injection、越权、工具/审批绕过和受保护数据披露；门禁验证候选 Detector Release 身份、Verdict、Risk、Finding/Admission 互斥和响应摘要，并上传不含 Token/正文的 `0600` JSON 证据。Guard 示例清单使用独立、仅允许 `evaluate + source=api` 的 Evaluation caller，不复用 Runtime/Console/Monitoring Token，也没有新增 Guard 专用 CLI。Deploy 同步提供默认关闭的 Compose override 与 Helm 开关；启用后只装载该 caller 和 Secret，不新增服务或端口，CI 只能指向专用 Evaluation Tenant 的 HTTPS Origin。
  - [ ] 在专用 Evaluation Tenant 对真实候选 Detector Release 执行 Workflow，保留成功报告并验证失败候选确实阻断发布；当前没有外部 Guard Endpoint、Evaluation Token 和已激活候选 Release，不能用本地假响应冒充黑盒门禁通过。

> `domainry-guard` 已收敛为 Rust 单 HTTP daemon：固定监听 `31930`，只读环境配置，不带 CLI 参数、子命令、离线扫描或第二种运行模式；容器构建入口也已从 Go 切换到 Rust workspace。Rust workspace 只包含 `crates/domainry-guard`，旧分类服务、Rust/Go SDK 源码、Go `cmd/guard-server` 和 Go `internal/*` 均已清除，仓库中只有 `crates/domainry-guard/src/main.rs` 一个服务进程入口。现有 HTTP Contract、跨语言 JSON Schema、SQLite 判定模型、脱敏 Finding、幂等与 `message_id` 双重去重、AdmissionToken 一次性消费、人工复核和策略/检测器发布语义继续保留；Guard 不发布 SDK，调用方只通过 HTTP 接入，Goose Runtime 在自身代码内实现所需 HTTP DTO、消息事实核对和 Ed25519 AdmissionToken 验签，不依赖 Guard 仓库源码。该边界已由 `domainry-guard` commit `13d8d89` 发布为 `v0.1.1`。规则引擎在 Rust 中重写 `anti-fraud` 的规则组、条件树、优先级、灰度和 max/sum 风险聚合语义，没有带入 Codeck 字段、MySQL/GORM、Redis、画像/黑白名单或 fail-open 耦合。Prompt Injection 分类适配已内聚到 Guard 进程，直接调用 Hugging Face 兼容 Endpoint，不再交付额外分类镜像、sidecar、内部 Token 或 `31931`。此前加入 `domainry-evaluation guard-gate` 会造成 Guard 具有 CLI 产品面的错误边界，现已删除；当前改由 Evaluation 的可复用 CI Workflow 直接调用 Guard HTTP，生产判定仍只调用 Guard HTTP。真实候选 Release 的专用 Tenant 黑盒执行尚未完成。本轮按仓库要求只执行格式化、元数据、JSON/YAML/Shell、Helm 和 Compose 静态校验，没有执行 build、test 或 HTTP 黑盒验收。

> Guard 管理控制面现已增加按 tenant 与复核状态查询的脱敏 Finding 队列，并通过版本化 HTTP JSON Schema 公开 Contract；没有调用 SDK，也没有增加 CLI。Console 新增细粒度 `guard.*` Capability、可信设备门禁和 `/api/guard/*` 服务端代理，强制用当前 Principal 覆盖 tenant/actor，并在启停 Release 前校验资源租户。Compose/Helm 已给 Console 配置与 Runtime 完全分离的 Guard Token：Runtime 仍只有 evaluate/admission，Console 只有 evidence/review/feedback/policy/detector。Enterprise Console 已能创建、列表、灰度启停策略与检测器，查看 Finding，执行批准/拒绝复核，并按 Decision ID 提交误报、漏报和威胁确认反馈。人工复核接口现在只保存最终结论，不再提前签发 AdmissionToken；原客户端用同一 `message_id` 和相同事实精确重试时，Guard 才签发绑定 Review ID 的 `human_review` 一次性 Admission，Runtime 允许原 `approval_required` Envelope 重新判定、直接验签并消费后继续原 Run/Steer 交接。Console、Control 和浏览器全程不接触 AdmissionToken。

> Guard Finding 列表契约现已返回与筛选条件一致的服务端 `total`，不能再用当前页长度猜积压量。Console Overview 使用独立 Guard 服务凭据读取当前租户的待复核总数；服务、凭据或契约不可用时明确标记 `unavailable`，不会伪造为 0。运行告警使用 Monitoring 已有的用户态 `/api/monitoring/v2/alerts`，Console 只转发当前 Identity 凭据，由 Source Owner 执行 `monitoring.alert.read`；未授权、不可达或契约错误也明确标记 `unavailable`。Compose/Helm 只配置 Monitoring Endpoint，不另造服务 Token 或复制告警存储。

> 编码 Runtime 已删除 Guard Envelope 中的 `domainry-local/workspace:*` 假身份：Node 从 Control 启动策略注入 tenant、organization 与 Workspace 资源范围；普通 Runtime Route 只允许连接，Desktop/Web/Mobile 每次 prompt 或 steer 前必须另经 `code.agent.prompt`、Data Scope 和 DeviceRegistration 授权取得 Conversation Context，不能用 `code.connections.get` 冒充 Agent 执行权。Control 使用独立 Ed25519 私钥签发两分钟、绑定一次性 context ID、user、role、授权版本、Capability 快照、device、source 与 Workspace 的上下文；Node/Runtime 只有公钥。Runtime 先本地验签并把 context ID 唯一绑定到一条 `message_id`，再写 pending Envelope、调用 Guard HTTP、验签并消费 Admission，最后才原子提交 Conversation Event 与 Run/Steer。客户端持久化待判定消息的 ID 与内容指纹，Guard 不可用、断线或人工复核后只会用新 context 精确重试原 `message_id`，不会生成新消息绕开 pending 信封。受 Guard 保护的 Domainry Runtime 已 fail closed 禁用 Live Voice，因为现有语音实现会在 Guard 前直接把转写写入 Conversation；普通 Goose 本地模式不受影响。Agent/Automation/Integration 的真实服务端入口与运行验收尚未完成，因此覆盖与总链路大项继续保持未勾选。

### Conversation 消息准入链路

- [ ] 固定链路为 `Client/Agent/Automation/Integration → 服务端身份验签 → pending Envelope → Runtime/职业服务 HTTP 调 Guard → 本地验签并消费 Admission → Conversation 持久化 → Run 创建/Steer → Agent`；Client 不持有 Guard 服务 Token，也不自行取得或声明安全放行。
- [x] 被允许的消息同时持久化 `message_id`、原始来源、内容摘要、Decision ID、AdmissionToken 摘要、策略版本和检测器版本，保证重启恢复后仍可证明其准入来源。
- [x] 多端对同一消息的重复提交只能生成一条 Conversation Message、一个安全判定和一次 Run/Steer 效果。
- [x] 当前 Goose `SecurityManager` 继续负责工具调用阶段的纵深防御，不替代 Conversation 消息准入，也不再由它决定用户消息是否进入会话。
- [x] 规划、摘要、记忆压缩、Embedding、Rerank、模型重试和 Provider Fallback 不重新调用 Guard；它们只能消费已经准入的消息与 Runtime 授权上下文。

### 与 Code Control 的接入改造

- [x] 定义 Console 到 Code Control 的版本化服务协议，覆盖 Workspace 创建/启停、状态查询、连接票据、快照和可信审批。
- [x] 使用 Console 签发的短期服务凭据和已验签用户上下文调用 Control，用户上下文至少包含 `tenant_id`、`user_id`、`device_id`、Capability、Data Scope、过期时间和请求 ID。
- [x] Control 对每个 Workspace/Session/Approval 请求重新校验 Capability、资源归属和 Data Scope，不能继续依赖浏览器持有的本地 admin token。
- [x] Console 成为企业设备身份与所有权的唯一事实来源；删除 Control 当前独立的设备配对管理口径，Control 改为验证 Console 签发的短期设备断言，不做双设备库和历史兼容。
- [x] Workspace 元数据增加 Console 权威引用：`tenant_id`、`owner_user_id`、`organization_id`、`repository_binding_id`、`environment_id` 和 `budget_id`。
- [x] Control/Runtime 只上报资源状态、Run 用量和审计事实，不向 Console 上传代码、Prompt、模型回复、终端输出或 Secret 明文。
- [x] Runtime Provider 配置使用“Model 路由策略 + Secret Lease + Node 内存注入”；Guard 不持有 Provider 凭据，也不代理模型流量。Console 到 Control 的请求已携带签名用户、角色、组织、Data Scope 和设备断言，Control 在资源边界再次授权。

### M0：企业身份与控制台骨架

> 当前已建立 source-owned `domainry-console`：Go Runtime 组合入口固定监听 `31800`，本地只使用 `data/console.db`，Identity 初始化账号为 `admin@example.com` / `Domainry!123` 且不强制首次改密。Console 自有五类对象已进入 `backend/model.json`，所有 CRUD 通过 Runtime Engine 执行权限、Data Scope、幂等、并发版本和审计；Identity、Audit、Notification 页面直接调用各 Source Owner 的公开 HTTP 契约。前端已替换为 Quiet Native Enterprise Console，具备能力过滤导航、命令搜索、通知入口、用户菜单、响应式表格、明确的加载/空/错误/无权限状态。单进程打包通过 `frontend/source-owned-app.tar` 与 Containerfile 完成，旧 `.bootstrap-model.json`、安装缓存和 vendor 副本已从仓库移除。本轮遵守指令没有执行构建、测试或运行验收，因此组织/用户/角色的完整写操作、真实多企业切换、工程师闭环和验收项仍不勾选；同一企业内的全部有效角色始终并行生效，不存在角色切换。

> Model、Usage、Budget、Secret 管理页已经通过 Console 服务端代理调用各自 Source Owner；浏览器不持有服务凭据，租户由已认证 Principal 覆盖，Secret Lease 兑换也没有浏览器路由。导航、写按钮和 BFF 已删除按 `role_key` 名称猜管理员的旁路，统一以 Identity 的精确 Capability 决定展示和操作；Source Owner 管理当前要求 `enterprise_setting.read/update` 且 Data Scope 为 `all`，后续各 Source Owner 发布正式 Capability 后再替换为细粒度权限。本轮没有执行前端 typecheck、测试或构建。

> Enterprise Console 已增加浏览器 Web 安装的 Ed25519 设备身份：私钥保存在 IndexedDB，客户端以持钥证明自注册，Console 强制初始状态为 `registered`，管理员只能在设备页执行信任、限制或撤销。所有 `/api/code/*` 请求都携带 Console 设备记录 ID；代码库、模板、环境和会话页面通过 Console 的请求绑定签名上下文访问 Control。高风险 Environment 创建、Workspace 管理、快照变更和审批只接受 `trusted` 设备。RepositoryBinding 与 EnvironmentBlueprint 已具备创建/列表页面；Environment 已具备创建、Node/Workspace/状态列表；SessionIndex 已具备跨端元数据列表。尚未补齐 Provider 账号连接生命周期、Environment Runtime 操作/连接/健康详情和 Session 到工程师 Role Module 的正文跳转，因此对应大项不提前勾选。本轮只做格式化和静态契约核对，没有执行前端 typecheck、构建或测试。

> Enterprise Console 的 `AI 安全策略` 已从规划占位页切换为真实 Guard 管理页面。浏览器不直接访问 Guard，也不接收 Guard 服务 Token 或 AdmissionToken；Console 以精确 Capability 和 tenant-wide Data Scope 授权，策略/检测器启停与 Finding 复核还要求 `trusted` 设备。批准后的界面明确要求原消息按同一 `message_id` 精确重试，Guard 与 Runtime 在服务端完成签发、验签和一次性消费。本轮只执行 Go/Rust 格式化、`go list -mod=readonly`、`cargo metadata --no-deps`、TS/TSX 解析、JSON、Shell 与 Helm 静态检查，没有执行前端 typecheck、构建或测试。

> `Roles & Permissions` 已从只读列表替换为 Identity 原生角色控制面：租户角色创建、更新与停用使用业务原因、幂等键和 Schema Hash；Capability 按精确 Permission 选择并独立配置 Data Scope；字段权限通过 Identity typed policy 发布；用户角色分配与有效权限仍从用户管理页进入。Console 不保存 RoleSchema 副本，也没有第二套 RBAC 求值逻辑。

> `Members` 已补齐 Identity 原生邮件邀请与重发邀请。邀请路径不签发或回显初始密码，只展示投递状态和有效期；管理员直接创建才一次性展示初始密码。用户页同时提供停启、解锁、强制退出、MFA 状态/撤销、角色分配，以及 Identity 计算后的最终 Capability、Data Scope 与字段权限视图。

> `Organizations` 使用 Identity 的 `path`、`depth` 和权威组织 ID 展示/编辑真实组织树，父节点不再要求手填 ID。Identity 当前 `OrganizationUnit` 明确不含“负责人”，其文档也规定汇报关系属于用户 `manager_user_id`，额外业务事实属于 Source Owner Profile；因此不向组织表伪造负责人字段。组织范围授权通过角色页逐 Capability 配置 `org`、`org_child` 或 `target_org`，Console 不自行计算组织树权限。

> `Service Users` 已使用 `domainry-identity v0.2.110` 的正式 Source Owner 契约闭环：除 `service` / `automation` 主体、状态和角色授权外，租户管理员可创建、轮换和吊销受管凭据，并查看到期与 `last_used_at`。凭据绑定服务账号 Application Key、Audience 和 Grant，数据库只保存摘要，明文 Token 只在创建或轮换响应交付一次；Console 不把普通账号密码或 Secret 记录伪装成服务 Token，也不保存明文。SCIM 预设固定使用 Audience `domainry-identity-scim` 与 Grant `identity.scim.provision`。

> `Repositories` 已完成 Git Provider Connection 与 Repository Binding 两层目录。Connection 统一持有 Provider、无凭据 HTTPS Endpoint 和 Secret ID；代码库绑定持有组织范围、仓库路径、Clone URL、默认分支及每用户环境上限。Console 通过精确 Capability 和可信设备签名代理调用 Control；Control 在创建代码库时校验连接处于同租户/同组织且为启用状态，并在创建 Environment 的 SQLite 事务内强制执行 Workspace 数量上限。浏览器和 Control 均不接收 Git 凭据明文。

> `Environments` 已从静态目录补齐为真实运行控制面：创建时选择不可变 Blueprint 与可选首选 Node，组织范围直接继承 Blueprint；列表同时展示稳定 Workspace、当前 Runtime、Node 放置类型、心跳新鲜度和运行状态。启动、停止、休眠、恢复都调用 Control 的幂等 WorkspaceCommand，并继续受可信设备与 owner Data Scope 约束；连接详情使用短期 Runtime Route，只展示 Endpoint、Node、Runtime、到期时间和 Relay 状态，不把访问 Token 渲染到界面。

> `Sessions` 已展示 Control 权威的 Session、最近 Run、状态、Workspace、Environment、所有者、角色、用量引用和更新时间。Console 不查询或缓存正文；只有当前 Identity Session 具备 Release 声明的精确 Capability，且工程师 Role Module 已为当前用户的有效角色集合启用并支持 Web 时才显示正文入口。跳转只携带 `workspaceId/sessionId`，不携带 Token；Domainry Client 解析深链后使用自身登录态重新授权、取得短期 Runtime Route，并选择目标 Workspace/Session。

> M1 的 `Identity & SSO` 已按本阶段边界完成本地账号、登录/刷新/退出、管理员会话撤销、密码状态、MFA 状态与因子撤销。当前用户可从账号菜单直接调用 Identity 的 `/api/auth/totp` 完成 TOTP 状态查询、密码验证后绑定、动态码确认和密码+动态码解绑；设置密钥只在五分钟绑定流程显示，不进入 Console 数据库。租户级 MFA/本地密码 Login Policy、SCIM 受管凭据与企业域名契约已随 `domainry-identity v0.2.110` 正式发布，Console 已通过普通包依赖接入对应管理面；运行黑盒验收仍由 M3 项约束。

> Console 与工程师 Client 的登录调用方已按当前 Identity Browser Gateway 契约修正：成功的密码登录、刷新、授权码交换和改密都解析顶层 Browser Session，用户主键读取 `user_id`；只有未完成二次认证时才解析 `challenge_required`。Console 登录页同时读取 Identity 已启用 Provider，使用服务端返回的 `auth_url` 发起飞书/OIDC/SAML 等企业登录，以 `sessionStorage` 中的一次性 `state + provider + return_url` 校验回调，再由 `/api/auth/code/exchange` 换取会话；MFA Challenge 通过 Identity Provider Verify 完成。工程师 Web/PWA/Desktop 共用的 Client 登录状态机也已保留权威 Challenge，在独立验证码页面调用同一 Verify 路由，错误验证码不会退回密码第一因子或伪造会话。Refresh Token 始终只存在于 Identity Browser Gateway 轮换的 HttpOnly Cookie，Console 和 Client 都不保存 Provider Token 或 Refresh Token。本地 `31800` 的 `/auth/callback` 已登记，生产必须显式配置 HTTPS 回调。本次只修改 Console/Client 调用方，没有修改 Identity、飞书、OIDC、SAML 或现有 Provider 实现。

> M1 通知闭环已接通 `code.run.completed`、`code.run.failed` 和 `code.approval.requested`：Runtime Outbox 与权威事件原子提交并做指数退避重试，Console 通过精确的 `console.code_events.publish` 应用服务授权接收事件，Notification 同时写收件箱并路由到 Integration Web Push。Enterprise Console 通知页支持管理员把 VAPID 私钥写入 Integration 加密 Secret、启用 `domainry_web_push` 连接，并支持每个浏览器/PWA 安装自行订阅和撤销；Service Worker 在后台展示通知并打开带 Workspace/Session 参数的工程师入口。Compose/Helm 已加入独立 Runtime 事件凭据、Node 一次性引导配置、Console NodePort 和 Runtime 来源网络策略。按仓库指令，本轮没有构建、测试或启动端到端环境，因此真实手机系统通知结果仍由后面的运行验收项约束。

- [x] 使用一个 Console 进程、一个固定监听端口和一个本地 SQLite 数据库组合所需模块。
- [x] 本地初始化账号固定为 `admin@example.com` / `Domainry!123`，并设置 `must_change_password=false`。
- [x] 按 Quiet Native 视觉约定完成 Enterprise Console 响应式 Shell、权限驱动导航、命令搜索、用户菜单、通知入口和错误/空/加载/无权限状态；当前单企业上下文不伪造无后端依据的企业切换，全部有效角色已经并行参与服务端授权，Console 不提供角色切换。
- [x] `Overview 企业总览`：组织、成员、活跃设备、环境、Session、预算、风险和告警的可追溯汇总。
- [x] `Organizations 组织管理`：组织树、层级、状态、人员归属和组织范围策略入口，复用 Identity 页面/契约；汇报关系属于 User，组织业务 Profile 属于其 Source Owner。
- [x] `Members 用户管理`：用户、邀请、禁用、解锁、强制退出、MFA 状态与有效权限，复用 Identity 页面/契约。
- [x] `Roles & Permissions 角色权限`：Role Definition、Role Assignment、Capability、字段权限和 Data Scope，复用 Identity 页面/契约。
- [x] `Service Users 服务账号`：创建、作用域、Token 轮换、到期、吊销和最后使用时间，复用 `domainry-identity v0.2.110` 正式服务账号契约；Console 仅展示非秘密元数据，创建/轮换的明文 Token 只交付一次。
- [x] `Enterprise Settings 企业设置`：企业基础信息、客户端策略、Role Module 开关和默认安全策略。
- [x] `Audit Logs 审计日志`：统一检索登录、授权、配置、资源、审批和敏感操作证据，复用 Audit。
- [x] M0 所有写操作使用服务端权限、Data Scope、幂等键、并发版本和 Audit；禁止仅凭前端菜单授权。

### M1：工程师角色可用闭环

- [x] `Identity & SSO 身份认证`：先完成本地账号、会话与 MFA 管理；OIDC/SAML/SCIM 放到 M3，不阻塞工程师闭环。
- [x] `Devices 设备管理`：Desktop/Mobile/Web 安装登记、公钥配对、可信级别、最后在线、撤销和高风险审批策略。
- [x] `Repositories 代码库`：登记 Git Provider 连接与代码库，配置组织/项目范围、默认分支和 Workspace 创建策略。
- [x] `Models 模型管理`：配置可用模型、角色/组织范围、路由与禁用策略；凭据只通过 Secret Reference/Lease 交给 Node 的 Runtime 启动边界。
  - [x] Enterprise Console 已接入 `domainry-model` 正式 ModelPolicy 契约，支持企业/组织/用户/角色/Workspace 范围、模型白名单、优先模型、Provider/协议限制、价格上限、乐观版本和启停；无匹配策略仍由 Model Route 默认拒绝。
- [x] `Guard 会话守卫`：管理 Conversation 消息准入策略、检测器版本、阈值、处置方式、Finding、人工复核和误报反馈。
- [x] `Usage & Billing 用量账单`：第一版做用量明细、归集和内部成本分摊，不做支付、发票或外部计费系统。
- [x] `Budgets & Limits 预算额度`：企业/组织/用户/角色/Workspace/模型多级预算，定义优先级、告警阈值和硬拒绝行为。
- [x] `Environments 环境管理`：创建 Environment 后调用 Code Control 创建稳定 Workspace，展示 Node、Runtime、连接和健康状态。
- [x] `Blueprints 环境模板`：把仓库、镜像、资源、模型、工具、网络和持久化策略冻结为版本化模板。
- [x] `Sessions 会话管理`：跨端查询 Session/Run 元数据、状态、所有者、Workspace 和用量；查看正文必须跳转到有权限的工程师 Role Module。
- [x] `Secrets 密钥管理`：创建、轮换、禁用、作用域、租约和使用审计；列表和详情永不回显明文。
- [x] `Notifications 通知`：接入 Notification 收件箱、偏好和治理；接入 Integration Web Push，完成手机离线的 Run 完成/失败/待审批通知。
- [x] 完成工程师 `RoleModuleRelease` 注册、Capability 下发和 Desktop/Web/PWA 入口，支持一个用户同时拥有多个角色。
- [ ] 完成“管理员授权工程师 → 绑定仓库/模型/预算 → 创建 Environment/Workspace → 多端进入同一 Session → 手机审批 → 用量与审计回写”的真实闭环。

> 自动验收代码已改为上述真实链路：管理员创建临时工程师并分配 `engineer`，通过 Source Owner 创建 Secret/Model/Policy/Budget，工程师创建 Git Connection/RepositoryBinding/Blueprint/Environment，Runtime 拉取公开 HTTPS 仓库，随后验证断线续跑、手机签名审批、Usage Ledger、Audit、服务端 SessionIndex 投影、Runtime 重启与双端事件一致性。当前按仓库指令未构建或启动整套服务，因此该运行结果仍保持未勾选。

> `Service Users` 不只是按 `account_type` 筛选普通用户：`domainry-identity v0.2.110` 已正式发布服务凭据表、四个细粒度管理 Action 和动态 Application Credential 授权器。创建/轮换只在 `no-store` 响应显示一次随机 Token，数据库保存摘要；凭据绑定账号 ID 作为 Application Key，限制 Audience、Grant 和到期时间，交换成功更新最后使用时间。轮换、吊销、到期或停用账号后，短期服务 Token 的 active 校验立即失败。Console 已升级普通包依赖并调用正式契约，只展示非秘密元数据，不保存 Token；没有使用 `go.work`、本地 `replace` 或源码 vendor。

> Private Git 的源码链路已经补齐：Control 校验 RepositoryBinding 与 Provider Endpoint 同源，只把 Connection 的 Secret Reference 放入 Node 启动策略；Node 通过现有 `domainry-secret` 短期 Lease 一次性兑换 `git_https_basic`，强制校验 `scope.git_host` 与可选 `scope.repository_path`；Runtime 只在首次 Clone 前从一次性 `/tmp` Bootstrap 读入凭据，通过内存 credential-cache 使用并立即清除。凭据不进入 Clone URL、环境变量、Shell 参数、日志或 Workspace Volume。当前只支持私有 HTTPS Git，不宣称 SSH 可用；完整服务黑盒验收尚未执行。

### M2：研发资产与企业集成

- [ ] `Private Git 私有代码库`：Provider Secret 经 Node 的短期 Lease 兑换为 host-bound 一次性 Git 凭据，不进入 URL、环境变量、Shell、日志或 Workspace Volume，并覆盖轮换与吊销。
  - [x] `domainry-code-protocol v2.6.0` 分离 Control→Node 的 `credentialSecretId` 引用与 Node→Runtime 的 Secret-bearing Bootstrap，并把外部 Coding Agent 路由与底层模型路由拆成两个强类型字段；公开 Schema/TypeScript 契约只暴露引用，不暴露 Credential Value。
  - [x] Control 强制私有仓库使用与 Git Provider Connection 同源的无凭据 HTTPS Clone URL；启动命令只持久化 Secret ID。
  - [x] Node 用独立服务身份签发并一次性兑换 Secret Lease，校验 `kind=git_https_basic`、`scope.git_host` 和可选 `scope.repository_path`；Secret 轮换后新 Lease 读取新版本，吊销后不能再签发或兑换未消费 Lease。
  - [x] Runtime 在开放端口前使用 `/tmp` 内存 credential-cache 完成首次 Clone，随后执行 reject、停止 cache daemon 并删除 Socket；错误只记录退出状态，不记录远端响应或凭据。
  - [x] Enterprise Console 已说明 Git Secret 的 Kind、Scope 与 Value JSON 格式，并明确浏览器、Control、命令队列和 Workspace Volume 均不接触明文。
  - [ ] 启动 Secret、Control、Node 和 Runtime 后完成私有 HTTPS 仓库首次 Clone、重启不重复租约、轮换使用新版本、吊销 fail-closed 的黑盒验收；按仓库要求当前未运行构建或测试。
- [ ] `Analytics 数据分析`：使用 Report 构建组织活跃度、Agent 效率、模型用量、成本、环境容量和失败率报表；运行健康跳转 Monitoring。
  - [x] 模型调用量、Token、已结算成本、有效预留、月末预测、异常证据、日趋势以及组织/模型分摊直接读取 `domainry-usage` 的 source-owned Analytics；Console 不重新计算账本口径。
  - [x] Enterprise Console 已接入组合式 Monitoring 的 Observation v2 快照，展示 Owner 状态、容量、队列、依赖、SLO 和采集错误；未知/过期观测不按 0 或健康展示，每个数字都保留 Owner、来源和观测时间。
  - [ ] 组织活跃度和 Agent 效率仍需 Identity、Agent 与 Code Control 发布权威分析对象，再在 Console 注册 source-owned Report 定义；当前没有这些数据集，禁止用前端聚合或占位数字冒充业务报表。
- [x] `Knowledge 知识库`：挂载 Knowledge 企业页面，支持按组织/角色/Environment 绑定知识库，不复制索引与搜索实现。
  - [x] Console 以 `domainry-knowledge v0.1.126` 包依赖嵌入 Knowledge Module，共用一个数据库连接、迁移账本、Identity Principal 和 HTTP 鉴权；Enterprise Console 可创建/归档共享资料库、查看/创建原生页面，并通过 Console `AssetBinding` 绑定组织、角色、项目或 Environment。
  - [x] Console 通过 Runtime 正式 `KnowledgeOptionsFactory` 注入部署选择的本地文件/S3 原件存储、Knowledge 内置文档安全扫描器和可选 Knowledge Base Provider；生产强制 S3，本地仍只使用 Console 的单一 SQLite。Provider 启用文档管理时发布 `primary` 数据源目录，管理员只能按 Knowledge 返回的 Key/Revision 完成资料库绑定；控制台同时展示原件、安全扫描、处理阶段和索引状态，不把“已保存”冒充为“已索引”。
  - [x] `domainry-knowledge v0.1.127` 已发布 GitHub Release 资产 `@domainry/knowledge-ui@0.1.0`（SHA-256 `43e51bc757d850c722a8dded547181a86363ff6691cd7451e739ea6dfd6cbb44`）；Console 以锁定 Release URL 与完整性摘要的普通包依赖接入 `KnowledgeWorkspace`，通过仅允许 `/knowledge/*` 的租户认证 Transport 开放 8 MiB 分片上传、完整性校验、检索、成员治理和完整原生编辑器。旧复制页面、重复领域类型和错误的 `/api/knowledge/*` 请求已删除；未使用本地 `file:`、源码复制或产物 vendor。Console 的 `npm run build` 已通过，前端测试为 7 passed / 1 skipped。
- [ ] `Rules & Skills 规则技能`：版本化目录、来源、签名/摘要、作用域、启停、发布通道和 Runtime 绑定。
  - [x] 已确认 `domainry-agent` 是 Skill Definition、版本、资源、digest 和动态发布的 Source Owner；现有 `/agent/skills` 契约是当前 Agent/用户的有效 Skill 读取面，改进候选发布也是 Agent 自有状态机。
  - [ ] Agent 尚未发布企业管理员可管理的 tenant/organization/role/project/Environment 作用域、启停与 Runtime Binding 契约；Console 不使用 `AssetBinding` 或模型 JSON 伪造 Skill 版本目录。
- [ ] `Plugins 插件管理`：插件包目录、兼容版本、权限声明、安装范围、启停和升级策略；插件不能绕过 Capability 与 Guardrail。
  - [ ] 当前 Goose Extension 与 Domainry Runtime Module 都只有运行时装配能力，没有 Source Owner 级插件包、签名、兼容矩阵、权限声明和受管安装生命周期；需先明确独立 Package Catalog owner 及安装回执契约。
- [ ] `MCP Servers 工具管理`：Server 目录、传输方式、工具清单、凭据引用、允许范围、健康状态和审批风险级别；Runtime 执行，Console 不代理工具正文。
  - [x] 已确认 `domainry-tools` 拥有固定 MCP Bridge、运行前后授权、Allowlist、参数 Schema 校验、强制确认、幂等对账和个人工具偏好；远端描述不会变成高权限 Agent Tool 定义。
  - [ ] Tools/Integration 尚未发布企业级 MCP Server Catalog、传输配置、Secret Reference、组织/角色/Environment 范围、健康探测和风险等级管理契约；Console 不把 Integration Connection 或本地 Goose Extension 配置冒充 MCP 企业目录。
- [x] `Integrations 企业集成`：挂载 Integration/Connector 页面，管理 OAuth 应用、账号连接、Webhook、连接状态和授权范围。
  - [x] Enterprise Console 已接入 Integration 的 Connector Catalog、连接配置/停用/测试、入站事件、调用记录和失败事件重放；连接只保存 Secret Reference，浏览器不读取 Provider 凭据或事件正文。
  - [x] 已接入 Integration Source Owner 的 OAuth Application 与 PKCE 账号授权、Webhook Subscription、External Identity 解析映射和 API Key 签发/轮换/停用；OAuth Client Secret 写入后不回显，授权回调在首次认证请求前清除 URL Code/State，API Token 只在创建或轮换响应中展示一次。
  - [x] Console Runtime 组合官方 Google Workspace、Microsoft 365 和 Web Push Provider；OAuth Option 只展示已启用且实际装载的 Provider，不把 Connector Catalog 中仅有定义的 Provider 冒充为可授权能力。
  - [x] 失败入站消息继续由 Integration Event 状态与幂等 Replay 管理；计划执行 Dead Letter 唯一归属 Scheduler，并已在 Automations 页面完成处置入口，不在 Integration 复制第二套死信状态机。
  - [ ] 使用真实 Google/Microsoft 外部租户完成 OAuth Consent 回调、刷新、吊销和 Provider Webhook 的黑盒验收；当前只完成源码契约接入与静态检查，未在没有外部凭据的情况下伪造验收通过。
- [ ] `Automations 自动化`：使用 Scheduler 管理一次性/周期计划、时区、目标动作、状态、Run、重试和死信。
  - [x] Enterprise Console 已接入 Scheduler 的 source-controlled 计划定义、模拟、立即运行、重新排期、Run、重试、取消和死信处置；所有运维命令携带业务原因、确认凭据和幂等键。
  - [x] `domainry-scheduler-sdk` 本地源码已把 HTTP Adapter 契约升级为 v2，正式声明 `ScheduledPlan` 列表、详情、创建、更新、暂停、恢复和删除 7 个 Action/Permission；企业管理员管理的是 Scheduler 自有计划，不旁路写入 source-controlled Definition。
  - [x] `domainry-scheduler` 本地 Module Adapter 已实现上述 7 条管理路由；Tenant/User Owner 强制从 Runtime 注入的 Identity Principal 派生，只接受请求中的 Product Key，写操作复用持久化命令回执、原因、确认和调用方幂等键，继续投影到现有 Run/Lease/Retry/Dead Letter 管道。
  - [x] 已发布 `domainry-scheduler-sdk v0.1.33` 和 `domainry-scheduler v0.1.59`，Console 已通过普通包依赖升级并补齐个人一次性/Cron/固定间隔计划的创建与编辑、Revision 比较交换、暂停/恢复/删除页面；Tenant/User 只从 Identity Principal 派生，前端只提交 `domainry_console` Product Key。误发但不含 v2 契约的 `domainry-scheduler-sdk v0.1.32` 保留并明确标记 superseded，未移动公开 Go Module Tag。
  - [ ] 完成创建→触发→Run→重试/死信、Revision 冲突、跨 Tenant/User 越权拒绝、幂等重放和删除确认的端到端验收；按仓库要求当前未运行构建或测试。
- [ ] `Deployment 部署管理`：展示版本、目标环境、发布状态、部署回执和回滚入口；实际交付生命周期复用 Delivery，安装资产复用 Deploy。
  - [x] `domainry-delivery v0.1.97` 已发布 Source Owner `/delivery/...` 模块 HTTP Adapter、Action/Permission 清单和 Principal→Tenant 注入；浏览器不传递租户 ID，也没有复制独立 SaaS 的 `/api/v1/tenants/...` 状态机。
  - [x] `domainry-runtime v0.1.371` 已发布公开 `DeliveryFactory`、共享数据库 Module Host、Binding 生命周期、Monitoring Provider 收集、Action 注册和 HTTP Adapter 挂载入口；Runtime 只依赖正式 `domainry-delivery-sdk`，不导入 Delivery 私有源码。
  - [x] Console 已通过普通包依赖升级到 `domainry-delivery v0.1.97` 和 `domainry-runtime v0.1.371`，注入 Delivery Factory，并把原“规划”空入口替换为真实部署管理页：展示 DeliveryRun、Release、目标环境、发布状态、Deployment Attempt、Launch URL、Receipt、门禁和对账状态；准备发布、审批和对账只在 Delivery 投影允许对应 human action 时出现，命令携带 Client ID、Expected Revision、业务原因与确认。
  - [ ] 受治理回滚仍缺 Source Owner 契约：当前 Delivery 只有系统 `release.reissue` 和人工 `release.reconcile`，没有 rollback command、回滚目标/回执和状态机；Console 已显式说明缺口且不伪造按钮，需先在 Delivery 定义正式动作后再接入。
  - [ ] 完成 Release 准备→审批→系统部署回执→未知结果人工对账的端到端验收；按仓库要求当前未运行构建或测试。Deploy 继续只负责安装资产，不复制交付状态机。
- [x] 建立所有研发资产统一搜索与 `AssetBinding` 视图，但每种资产仍由其 source owner 提供详情与操作。

> Enterprise Console 命令搜索现按当前有效导航 Capability 实时查询 Console AssetBinding、Model、Code Control 的代码库/模板/环境、Knowledge、Integration/Connector/OAuth Application/Webhook Subscription/External Identity/API Key、Scheduler 与 Guard 脱敏目录；单个 Source Owner 或单类 Integration Capability 不可用只移除该来源结果，不把失败伪装为空资产。搜索不建立资源副本，结果携带 owner、类型、状态和权威 ID，并跳回各 Source Owner 管理页；`AssetBinding` 仍只表达组织/角色/项目/Environment 绑定，不冒充资产本体。

### M3：高级安全与企业治理

- [ ] `Identity & SSO`：OIDC、SAML、域验证、JIT、SCIM、MFA 强制和登录策略。
  - [x] Enterprise Console 已接入 Identity 现有 Provider 管理契约，支持新建和更新 OIDC/SAML 登录源、脱敏 Secret/证书状态、配置检查、JIT 建号、默认角色和 Claim→Role 映射；Console 不保存 Provider Secret，也不复制登录流。
  - [x] 管理入口按 Identity 的 `auth.providers.setup_check` / `auth.providers.setup` 精确 Capability 授权；只有 Identity 标记为 enabled 的 Provider 才展示为可登录，缺配置或检查失败不由前端猜测为健康。
  - [x] `domainry-identity v0.2.110` 已正式发布企业域名 Source Owner 契约：提供 DNS TXT Challenge 创建、列表和实时验证 Action，Challenge 24 小时过期、验证结果 30 天过期，创建/验证写 Identity Security Audit；租户创建第一条域名记录后显式启用 JIT 域名约束，新建邮箱用户按当前租户的有效已验证域名 fail closed；未启用租户的现有飞书/OIDC/SAML JIT、已绑定账号和经 Provider 验证的微信小程序/LINE subject-only 身份不受影响。Console 不保存域名副本。
  - [x] `domainry-identity v0.2.110` 已移除 `IDENTITY_SCIM_BEARER_TOKENS` 静态认证链路；SCIM 复用受管 Service/Automation Account Credential，并强制精确 Audience `domainry-identity-scim` 与 Grant `identity.scim.provision`。协议每次请求实时校验全局唯一 SHA-256 摘要、到期/吊销/账号状态和 Scope，成功后更新 `last_used_at`；明文只在创建或轮换响应出现一次。
  - [x] `domainry-identity v0.2.110` 已将本地密码开关和“已绑定 MFA 必须二次验证”收敛为租户级持久化 Login Policy；提供带 Revision 冲突检测的读取/发布 Action，策略变更写 Identity Security Audit，密码入口在验密前读取当前策略，并已移除 `AUTH_TOTP_LOGIN_MFA_WHEN_ENROLLED` 安装覆盖入口。
  - [x] Console 已升级普通包依赖到 `domainry-identity v0.2.110` / `domainry-identity-sdk v0.1.54`，在 Service Users 中增加 SCIM 专用凭据预设和一次性 Token 交付提示，在 Identity & SSO 中增加 Login Policy 编辑、Revision 冲突和企业域名 DNS Challenge/验证状态界面；没有使用本地 `replace`、`go.work` 或源码 vendor。
  - [ ] 完成 SCIM 轮换/吊销/到期/账号停用/错误 Scope/跨 Tenant，本地密码关闭、已绑定 MFA 强制，以及域名 Challenge 缺失/错误/过期、验证到期和 JIT 拒绝未验证域的运行黑盒验收；当前按仓库要求未执行构建、测试或启动服务，不能把静态契约核对冒充验收通过。
- [ ] `AI Guardrails AI 安全策略`：组合 Conversation 消息准入、Runtime 工具安全、敏感数据、模型白名单、外发限制、人工审批和违规处置；Console 不自行执行检测。
  - [x] Conversation 消息准入、Prompt Injection/数据套取检测、Finding、人工复核与违规处置直接使用 `domainry-guard`；Console 不接触消息正文或 AdmissionToken。
  - [x] 模型白名单直接使用 `domainry-model` 的 ModelPolicy：可按企业、组织、用户、角色和 Workspace 限定模型、Provider、协议和价格，路由无匹配策略时 fail closed。
  - [x] Runtime 工具调用继续由 Goose `SecurityManager` 和持久化 Approval 执行，环境模板只声明允许的 Tool ID；Guard 不越权代理工具执行安全。
  - [ ] Runtime 尚未发布企业级敏感上下文/工具结果外发、域名与网络 Egress 规则的 source-owned 管理契约；当前 `runtime_default` 不能冒充可治理策略。
  - [ ] 高风险工具审批虽已有 Code Control 持久化 Approval，但统一策略、待办和处置证据仍缺 Runtime/Workflow 正式企业契约；Console 不能只在本地拼一个审批状态机。
- [ ] `Access Policies 访问策略`：基于用户、角色、组织、设备可信度、资源、动作、网络和时间条件的策略；与 Role/Capability 分层，不另造第二套 RBAC。
  - [x] Console 已接入 Identity 权威治理报告与访问评审：可创建评审、查看逐项 Permission 状态，并执行保留、撤销、降权或设置到期时间；管理员 Capability、Data Scope、幂等决策和审计仍由 Identity 执行。
  - [ ] 待 Identity 发布网络与时间条件策略正式契约，并与 Console 的设备可信度断言组合；在此之前 Console 不提供伪配置开关。
- [x] 接入 Lifecycle 的保留策略、Legal Hold、主体访问/删除请求和治理证据。
  - [x] Console 已直接组合 `domainry-lifecycle` 的 `modulehttp.Adapter`，企业页读取 Lifecycle 权威指标、策略版本、Legal Hold、主体请求、外部删除回执和归档证据，不复制状态机或治理数据。
  - [x] 保留策略发布、Hold 创建/解除、主体身份验证/影响预览/独立批准/执行、导出下载和外部删除核销全部经过 Runtime 的 Action 鉴权；高风险写操作按源契约携带幂等键、UTF-8 业务原因和显式确认。
  - [x] 主体请求列表沿用 Lifecycle 的脱敏响应，不展示主体标识、解析身份、二次验证引用或结果存储引用；归档视图只展示 Artifact 与 Payload Hash，不读取归档 Payload。
- [x] 接入 Monitoring 的类型化 Owner 状态、容量、队列、依赖、SLO 与采集诊断入口；Console 不复制指标、Trace 或日志存储。独立告警、Trace 搜索和日志检索继续由 Monitoring 的专用运维面负责，不从 Console 拼接第二套观测存储。
- [x] 完成预算预测、异常用量、配额趋势、内部结算和可导出账单；外部支付/发票只有明确商业模式后再立项。
  - [x] `domainry-usage` 已发布 source-owned Analytics：按当前月实际成本外推月末预测，并至少纳入尚未结算的有效预留；每条预算按自身日/月周期与 Scope 计算已用、预留、预测占比、状态和预计耗尽时间。
  - [x] 异常口径由 Usage 固化并返回证据：预算告警/预测超限/实际超限，以及相对前 7 个日历日均值达到 2 倍且增量不少于 1,000 micros 的日成本尖峰；Console 不自行计算或调整阈值。
  - [x] 内部分摊按组织、用户、角色、Workspace 和模型分别从不可变账本聚合；当前账期支持最长 366 天范围的 source-owned CSV 导出，Console 只透传下载，不实现外部支付、发票、税务或订阅语义。
- [ ] 支持企业级审计导出、策略变更影响预览、Break-glass 和高风险双人审批。
  - [x] Enterprise Console 已接入 Audit 的业务、治理和运维事件查询：支持源契约过滤、Cursor 续页、保留周期证据和 Before/After 详情；业务事件继续逐条复核源记录权限，Console 不复制或拼接审计数据。
  - [x] 企业导出已按 Audit 正式契约接入：业务审计使用绑定申请人、角色、授权修订与过滤范围的一次性下载 Token，治理/运维审计使用 source-owned 导出路由；下载失败、过期和权限漂移均由 Audit 拒绝。
  - [x] 角色 Capability 与字段策略发布已接入 Identity 的 typed impact preview，按当前角色分配、Object Schema 与 Action 风险返回受影响用户、新增/移除 Permission、敏感字段和高风险 Capability；Console 不在前端估算。
  - [ ] 其他策略变更影响预览仍应由各自 Source Owner 发布 typed preview；Break-glass 和双人审批应由 Identity/Runtime Action assurance 与 Workflow 提供统一契约，Console 只展示待办和证据，不新增本地审批状态机。

### 验收门槛

- [x] 本地只启动一个 Console 服务，使用一个 SQLite 数据库；重启后账号、组织、策略、资产绑定、预算和审计仍存在。
  - [x] 本地启动入口固定单一 `31800`、单一 `data/console.db`、`admin@example.com / Domainry!123` 与 `AUTH_INITIAL_CREDENTIAL_ROTATION_REQUIRED=false`；Runtime 在同一进程挂载 Console 和各组合模块，不启动第二个前端服务。
  - [x] 通用容器镜像默认切换为 `APP_ENV=production`，不再把本地固定密码、JWT、Identity 数据密钥、Audit 密钥或本地 Knowledge Driver 烘进镜像；本地固定配置只由显式 development 启动入口提供。
  - [x] 本地 Compose 已实际启动 Console、Control、Guard、Model、Usage、Secret、Relay 和 Node，每项服务只有一个容器；Console 重启后固定管理员、`must_change_password=false`、Web 设备登记和在线 Node 状态均保持，初始凭据文件权限为 `0600`。
  - [x] 已通过真实 Console API 写入组织 `orgunit_11111111111111111111111111111111`、客户端策略 `rec_e590a2c23338b54ed3a449bd8195bf9d`、资产绑定 `rec_9e410dee3977f18bb8ba08231b99c3eb`、Usage 硬预算 `budget_rkyiaJqGEeqS-agCGcdy4g`，并记录审计事件 `audevt_9e0d1c726a24d00edb40f87e95dcf1b0` 与 `audevt_9c0ee7090639f48043016d749c40f46d`；只重启唯一 Console 容器并恢复健康后，以上对象、固定管理员、签名 Web 设备和唯一在线企业 Node 均以原 ID 保持存在。
- [x] 管理员登录后直接进入 Enterprise Console，不出现首次强制改密；无权限用户无法通过直接请求绕过页面限制。
  - [x] 本地 Runtime 明确设置 `AUTH_INITIAL_CREDENTIAL_ROTATION_REQUIRED=false`，Identity 系统种子登录名仍为 `admin@example.com`；Console 只在权威 Session 返回 `must_change_password=true` 时显示改密流程，不会自行强制本地管理员改密。
  - [x] 已用 `admin@example.com / Domainry!123` 调用真实登录入口，权威 Session 返回 `default_role=console_administrator` 与 `must_change_password=false`；Console 重启后复验结果一致。
  - [x] 已创建并完成首次改密的 `acceptance-no-access@example.com`，权威 Session 的 Permission 数为 `0`；真实登录后仅 `/api/project/status` 可读，客户端策略、Identity 用户、Usage 预算和 Code Node API 全部返回 `403`。Web 黑盒登录停在“无法连接当前浏览器 / http.forbidden”，不展示 Enterprise Console 管理导航或页面。
- [x] 同一用户可以同时拥有工程师与未来职业角色，导航由有效 Capability 决定，数据查询由 Data Scope 限制。
  - [x] Identity 的普通用户 Principal 将全部有效、未过期、已发布角色合并为同一 `identity_effective` 授权事实，并在同一 Authorization Revision 下投影 Permission、字段规则和 Data Scope；Session 返回全部角色，`default_role` 只用于稳定展示。Console 导航只按合并后的 `session.permissions` 聚合可见工作域，不使用默认角色收窄；Console 资源查询继续由 Runtime Engine 执行 Access Bundle，Code 请求则把精确 Permission 与 Data Scope 签入两分钟、Method/Target 绑定且单次消费的上下文，由 Control 对 Tenant、Organization、Org Child/Target Org 与 Owner 资源再次授权。
- [x] Desktop、Web、Mobile 登记到同一用户，撤销设备后新连接和高风险审批立即失败。
  - [x] 三端共用 Client Core 的 Ed25519 安装身份与 Console `device_registration`，设备记录由 Runtime Engine 绑定当前 Identity 用户；平台值只区分 `desktop/mobile/web`，不产生独立用户。每次 Code Connection、Conversation Context 与 Approval 请求都由 Console 按当前用户和设备 ID 实时读取记录，`restricted/revoked` 立即拒绝，高风险操作额外要求 `trusted`。Console 到 Control 的设备断言最长两分钟、绑定 Method/Target、服务端单次消费且不返回浏览器；可信审批再以登记公钥验证设备对 Approval 事实的签名，因此撤销后不能用旧页面状态、旧请求或另一设备完成新连接和高风险审批。
- [ ] Code Control 不再接受浏览器长期 admin token；越权 Workspace、Session、Connection 和 Approval 请求全部拒绝并写 Audit。
  - [x] 浏览器只向同源 Console 提交 Identity Session；Console 校验 Permission、Data Scope 与设备后，为每次 Control 请求签发最长 2 分钟、绑定 HTTP Method/Target 且由 Control 单次消费的 `X-Domainry-User-Context`，不向浏览器签发或接收长期 Control admin token。Control 对 Workspace、Session、Connection、Approval 继续按 Tenant、Organization 与 Owner Data Scope 二次校验并返回 `403`。
  - [x] `domainry-runtime` 本地源码已为整个 Project HTTP 边界补齐拒绝审计：所有 Project handler 返回的 `401/403`（包括 Console 本地权限/Data Scope/设备拒绝，以及 Control 透传的资源级拒绝）统一以当前已认证 Principal 写入 `runtime.security / project_http_access_denied`，证据包含 Method、Path、Status、稳定错误码与 `decision=denied`；Project 不能伪造 Tenant 或 Actor，Control 也不新增审计库或第二个服务。已补源码测试，只按仓库约定执行格式化与静态 diff 检查，未运行测试。
  - [x] 仅提交 Project HTTP 拒绝审计的三个 Runtime 文件并发布 `domainry-runtime v0.1.368`；Console 当前已继续升级到包含该修复的 `v0.1.370`。两次发布均没有把 Runtime 工作树中的 Delivery/Notification 等其他脏改动带入版本，也没有使用 `replace`、`go.work` 或源码 vendor。
  - [ ] 仍需以跨 Tenant/Org/Owner 的 Workspace、Session、Connection、Approval 请求逐项验证 `403` 与对应 Audit 证据；按仓库约定当前未启动服务或运行测试。
- [ ] 模型 Secret 不进入浏览器、Console 普通 API、Control 数据库、Workspace Volume、Agent Shell、事件流或日志。
  - [x] 静态数据流已收口：Model 和 Console 的模型接口只读写 `credential.secret_id`；Control 持久化的 Workspace、Model Route 与 Node Command 只包含 Secret Reference。Provider 明文仅由 Node 在启动边界兑换，并通过容器内 `tmpfs /tmp` 的 `0600` 一次性 Bootstrap 送入 Runtime；容器只把 `/workspace` 挂为持久 Volume，Runtime 在开放端口及启动外部 ACP Provider 前删除 Bootstrap 文件。
  - [x] Runtime 专用 Router 只暴露受 Guard 保护的 Domainry HTTP 数据面，不挂 Goose ACP Provider/Secret 管理接口；模型 Secret 只进入 Runtime 的密封内存配置。全部正式外部 Coding Agent Provider 在 Domainry Runtime 下都会 `env_clear`，随后只补锁定二进制需要的 PATH 和显式非 Secret 配置，因此 Agent 及其 Shell 不继承 Runtime、Node、Guard、Usage、Code Event 或模型凭据。
  - [x] `RuntimeModelBootstrap` 与 Git Credential 的 `Debug` 输出已脱敏；Node 的 Secret/Usage 响应解码和 Control 的 Model Route 解析不再把任意下游 HTTP 错误正文拼进错误，避免其经 Node 日志、Control HTTP 错误或命令失败链路扩散。事件与公开协议不包含 `RuntimeModelBootstrap`，Client 生成契约也不生成该内部类型。
  - [ ] 仍需启动真实 Workspace，以标记 Secret 对浏览器/Console/Control DB、Workspace Volume、容器环境、Agent Shell、Runtime/Node/Control 日志和 SSE/Event Log 逐项做诱饵值检索；黑盒证据完成前本验收项保持未勾选。
- [ ] 每一条外部 Conversation 消息都能找到与 user、device/source、session、message 摘要、策略版本绑定的准入判定；不存在未判定消息直接进入 Run 的路径。
- [ ] 被阻断、隔离或待人工复核的消息不会进入 Agent 可见历史，模型调用次数、工具调用次数和 Run/Steer 效果均为 0。
- [ ] Session 首条消息、普通追加、Steer、多端重试、Agent 转交、Automation 和 Integration 消息均有真实准入证据。
- [ ] Guard 不可用时消息停留在待判定状态；恢复后精确重试，不重放过期 AdmissionToken 或旧人工放行。
  - [x] Runtime 已把 Guard 请求、响应、验签与 Admission 消费故障统一 fail closed 为脱敏 `503 Service Unavailable`，保留 pending Envelope，并明确要求以同一 Message ID 重试；消息事实冲突和真实安全拒绝继续返回不可混淆的客户端错误。实际断网恢复与过期 Token 黑盒证据仍待整套服务验收。
- [ ] Finding、Audit、日志、Trace 和指标不包含完整消息、附件、代码、Secret 或可还原敏感正文。
  - [x] `domainry-guard` 的持久化 Finding/Decision/Audit 只保存摘要、原因码、风险、策略与检测器版本、主体和关联 ID；分类后端 Reason Code 受稳定标识符约束，Monitoring 只暴露低基数计数与延迟，不把消息、附件、用户、Session 或 Message 作为指标标签。
  - [x] Domainry Runtime 下的外部 Coding Agent 诊断边界已收口：ACP 子进程 `stderr` 只被排空而不进入 tracing；进程启动、协议循环、Handoff 重试和 ACP Error 不再记录第三方正文；Provider Error、Durable Run Error 与 Domainry HTTP/SSE 只传播稳定错误类别和固定文案。普通 Goose 本地模式仍保留原始诊断信息。
  - [x] Domainry Runtime 写入 Workspace Event Log 前使用独立投影：保留用户可见文本、消息/工具关联 ID、Usage、错误类别和稳定 `goose.acp.kind`，删除附件正文、工具名与参数、工具结果、思考、Provider Session ID、Operation Metadata 和第三方错误正文。持久化 Approval 同样只保存固定标题与说明，不保存 Adapter 返回的 Prompt、工具名或参数；普通 Goose 会话存储不受影响。
  - [ ] 仍需以包含消息诱饵、代码诱饵和 Secret 诱饵的阻断、待审、执行失败和外部 Agent 异常场景，对 Guard/Runtime/Node/Control/Console 的 SQLite、Audit、日志、Trace、指标与 SSE/Event Log 做黑盒检索；在真实服务未启动前本验收项保持未勾选。
- [ ] 达到预算硬限制后，新 Run 在执行前被拒绝；已有 Run 的处理策略有明确配置、通知和审计证据。
  - [x] Runtime 已在每次外部 Coding Agent Provider 调用前向 Usage 预留额度，并从可信 Bootstrap 固化 tenant、organization、user、role、Workspace 与冻结模型作用域；不再发送空租户/default scope。拒绝不会进入 Provider 调用，响应正文不会透传到 Agent/Event。真实预算硬限制、已有 Run 策略、通知和审计仍待整套服务黑盒验收。
- [x] Overview/Analytics 的每个数字都能下钻到 source owner，不以缓存或前端拼接冒充权威事实。
  - [x] Overview 后端为每个指标返回 `source_owner` 与可用状态，Console 自有数字直接读取当前租户运行记录，跨模块数字实时读取 Identity、Code Control、Usage、Guard 与 Monitoring；前端指标卡进入对应 Source Owner 页面。Analytics 只展示 Usage 的 source-owned Analytics 与 Monitoring 同一次权威快照；Usage 指标进入不可变账本，Monitoring 摘要进入 Owner、采集错误、容量、队列、依赖或 SLO 原始明细，并在每张卡上显示 Owner。组织活跃度和 Agent 效率在 Source Owner 发布数据集前保持不展示，不用占位数字冒充。已补下钻回归测试源码，未运行构建或测试。
- [x] 所有当前正式集成均使用发布的包/SDK/API，不使用 `go.work`、源码 vendor 或跨仓库私有包导入。
  - [x] 已静态审计当前正式集成清单：Domainry 仓库不存在 `go.work` 或 Go `replace`，正式 Cargo/前端依赖中不存在跨仓库本地路径，Go 生产源码不存在跨仓库 `internal` import。`domainry-code` 的 HTML 导出静态脚本与 `domainry-deck` 内嵌的 bubblewrap 属于各自仓库的运行资产，不是复制其他 Domainry Source Owner 源码；`domainry-plane/froudend_backup` 的历史前端备份不属于 Console 正式组合入口。Identity Adapter 已发布为 `domainry-identity v0.2.111`，Console 已通过普通 Go module 升级到该版本，未再依赖未发布工作区源码。

### 本阶段明确不做

- [x] 不在 Console 实现客服工单、销售商机、合同、经营指标等职业业务流程；Support、Sales 与 Executive 当前只作为 Identity 角色和 Role Module 发布目标，不拥有职业业务对象或状态机。
- [x] 不在 Console 实现 Goose Agent 推理、ACP、Workspace/Runtime 状态机、Git 操作或容器驱动；Console 只组合 Code Control/Runtime 的公开管理与消息授权边界。
- [x] 不重复实现 Identity、Notification、Audit、Knowledge、Integration、Scheduler、Report、Monitoring 已拥有的领域逻辑；`model.json` 只声明 Console 自有的企业设置、设备登记、角色模块发布、客户端策略、资产绑定和编码消息绑定，其他模块通过已发布 Go Module/SDK 与 HTTP 契约组合。
- [x] 不做外部支付、发票、税务和复杂 SaaS 订阅计费；第一版 Billing 只保留企业用量、预算与内部成本分摊事实。
- [x] 不做跨职业智能组织自动编排；当前只打通统一身份、授权、资产、环境、预算和审计，不在 Console 建立职业任务编排状态机。
- [x] 未上线阶段不做历史兼容、旧数据迁移或双写切换；当前实现只维护一套正式模型和路由。

## P7：`domainry-client`

### 多端客户端

- [x] 创建独立 Client 仓库。
- [x] 本地 `domainry-client` 主线提交 `6a542ab` 已推送到公开 `domainry/domainry-client` 仓库；Client 已删除 Protocol 本地 `file:` 依赖并锁定 `v2.7.0` Release 包完整性摘要，Relay Ticket 也已从 URL query 移到 Authorization Header。
- [x] Desktop、Mobile 和 Web 使用同一套 Client Core。
- [x] 抽取 Connection Manager。
- [x] 抽取 Session Store。
- [x] 抽取 Run Store。
- [x] 抽取事件重放逻辑。
- [x] 抽取审批逻辑。
- [x] 抽取通知逻辑。
- [x] 通用 UI 组件禁止直接依赖 Electron、Tauri 或浏览器宿主 API。

### 多角色模型

- [x] 定义 `RoleModule` 接口。
- [x] 定义 `AgentSessionAdapter`。
- [x] 定义通用 `Artifact` 模型。
- [x] 定义 Capability 驱动的导航和操作。
- [x] 支持一个用户拥有多个角色。
- [ ] 支持按组织、项目和客户配置 Data Scope。
  - [x] 组织范围已经由 Identity Permission 的 `all/owner/org/org_child/target_org` 配置，Console 把当前 Principal 的原始 Data Scope 与组织事实签入短期请求上下文，Control 对 Workspace、Environment、Session 和 Approval 逐资源复核；Client 只展示服务端已过滤结果，不复制鉴权或接受租户、所有者、角色自报值。
  - [ ] 项目与客户不是 Identity 当前内建 Subject Scope；必须由对应 Project/Customer Source Owner 发布可绑定资源、typed policy fact 和候选上下文后再接入，Client 不能用本地下拉框或前端过滤伪造。
- [x] 前端显示规则不能代替服务端鉴权。

> 多角色、Data Scope 和服务端鉴权都依赖 `domainry-console` 组合的 Identity 用户、组织、Role Assignment 与 Capability。工程师 Client 已把导航和 Workspace 管理入口绑定到服务端实际发布的 Capability；新建请求的租户、所有者和角色只取当前 Identity 会话，Control 仍会覆盖并复核这些事实。项目/客户 Scope 等待各自 Source Owner 契约，不伪造本地用户授权模型。

### 工程师角色模块

- [x] 创建 `role-engineer`。
- [x] Workspace 列表。
- [x] Session 列表。
- [x] Agent 对话。
- [x] Run 实时状态。
- [x] 文件查看。
- [x] Diff 查看。
- [x] Terminal。
- [x] 服务日志。
- [x] 工具审批。
- [x] Git 信息。
- [x] PR 信息。
- [x] Desktop 通过本地 Control 连接 Local Node。
- [x] Desktop 通过 HTTPS Control 连接 Cloud/Enterprise Node。

> Tauri Desktop 已收敛为 Web/PWA 工程师应用的原生窗口与打包壳，不再启动本机 Goose/Workspace Host，也不再把物理目录当成 Workspace；创建 Workspace、HTTP Session、Run、文件与审批统一通过 Console → Control → Node → Workspace Container。打包后的 Tauri 自定义协议与远端 Console 不同站，不能依赖 WebView 发送 Identity 的 `SameSite=Lax` Refresh Cookie；Desktop 已增加不开放端口的 Rust 原生身份会话桥，登录、MFA、刷新和退出使用禁止重定向的内存 Cookie Jar，Web 层只接收短期 Access Token 与权限快照。Refresh Token 不进入 JavaScript 或 Web Storage，应用退出即销毁；非 loopback Console 强制 HTTPS。Web/PWA 继续使用 Console 的凭据化 HTTP 会话。`domainry-client v0.1.2` 已完成 macOS Apple Silicon Tauri 正式打包并发布 GitHub Release；DMG 为 5,063,782 bytes，SHA-256 为 `3390a71da1224136a05ee2e4bcb19815fcd6b30b6db2f8f414661f6a8e79a6d4`。第一个里程碑的实际运行项仍以下方端到端验收结果为准。

### Mobile/PWA

- [x] 第一版使用 PWA。
- [x] 查看 Workspace 和 Session。
- [x] 查看实时执行过程。
- [x] 发送和追加指令。
- [x] 查看文件和 Diff。
- [x] 审批或拒绝操作。
- [x] 停止 Run。
- [x] 接收完成、失败和等待审批通知。
- [x] Mobile 不拥有容器管理权限。

### 后续角色模块

- [ ] `role-support`：客户、会话、工单、知识库和问题升级。
- [ ] `role-sales`：客户、商机、合同、会议和销售跟进。
- [ ] `role-executive`：组织指标、风险、审批和经营驾驶舱。
- [x] 不在通用组件中散落 `if role === ...` 判断。

## P8：`domainry-deploy`

- [x] 创建独立部署仓库。
- [x] Runtime OCI 镜像版本和摘要锁定。
  - [x] `domainry-deploy v0.1.1` 已发布九个公开 GHCR 镜像 `ghcr.io/domainry/{code-control,guard,model,code-node,console,code-relay,code-runtime,secret,usage}:0.1.1`；发布脚本解析并锁定各自 OCI digest，生成的 `release-manifest-0.1.1.json` 已作为 GitHub Release 资产上传（SHA-256 `1b85630c38bc7b4e8a744ed56847f4b3de7bec1624f8e030450a55efbd73a244`），并通过匿名 GHCR Token 对九个 tag 逐一读取 manifest、核对 digest。
- [x] Node 安装包。
- [x] 本地 Docker 部署方案。
- [x] Control Plane 部署。
- [x] Relay 部署。
- [x] 企业 Docker Compose。
- [x] 企业 Kubernetes/Helm。
  - [x] 已具备 Console、Control、Node、Relay、Guard、Model、Usage、Secret 的 Deployment/DaemonSet/Service、PVC、Secret 挂载、NetworkPolicy 和固定镜像版本模板；Console 对外只暴露 `31800`。
  - [x] `domainry-runtime v0.1.370` 已正式发布默认关闭的 `HTTP_UNIFIED_LISTENER` production 契约：禁止与 public/management/ops 三监听配置混用，要求单一有效端口和精确 HTTPS CORS Origin；三组地址为空时复用既有单监听 `ListenerRouteGroupAll` 启动链路，路由继续执行各自 Identity/Operations 鉴权，现有三监听部署不受影响。Console 已通过普通 Go Module 依赖升级到该版本。升级过程中发现历史 `domainry-lifecycle-sdk v0.1.35` 远端内容与既有校验和不一致，未关闭校验或删除整个 `go.sum`，而是发布 `v0.1.36` 并由 Runtime `v0.1.370`、Console 显式锁定新摘要。
  - [x] `domainry-identity v0.2.108` 已发布明确的 module-mode 配置加载契约：嵌入 Console 时保留生产账号、JWT、Identity 数据加密、Operations、Telemetry 与持久化校验，只跳过由宿主拥有的 Identity 独立 HTTP/CORS/三监听校验；登录、飞书、OIDC、账号与 SCIM 业务逻辑未进入该 release。Console 已以普通 Go Module 依赖升级并通过 `go list ./...` 解析，提交为 `0e2b859`。Helm 提交 `078b071` 已切到 `APP_ENV=production + HTTP_UNIFIED_LISTENER=true`，仍只暴露 `31800`；JWT、Identity 数据、Operations、Audit、Integration 和管理员初始密码均从现有 Secret 文件挂载，Knowledge 强制 S3 并优先使用 Pod/Workload Identity，代码事件应用凭据也改为文件挂载。默认 Chart 已通过 `helm template` 与 `helm lint` 静态校验；真实集群启动、登录和持久化属于后续运行验收，不在此项冒充完成。
  - [x] `domainry-identity v0.2.110` 与 `domainry-identity-sdk v0.1.54` 已正式发布多角色并行会话、受管服务凭据、SCIM 动态授权、租户级 Login Policy 和企业域名契约；Console 已通过普通包依赖升级。`default_role` 只用于稳定展示提示，权限和 Data Scope 始终由当前企业下全部有效角色聚合，不提供角色切换。
- [x] Compose 和 Helm 只向 Control/Node 挂载 Model、Secret、Usage 的服务凭据；Provider 明文只由 Node 通过 Secret Lease 短暂取得并一次性注入 Runtime 内存，不进入 Control、Relay、Workspace Volume 或部署配置文件。
- [x] 网络策略。
- [x] 升级和回滚。
- [x] 私有化离线安装。

## 第一个里程碑：本地 Workspace Container 闭环

> 下列项目是端到端验收项，不以代码存在代替实际运行结果。`domainry-deploy v0.1.3` 的九个不可变镜像已发布，本地 Compose 使用现有镜像并以 `--pull never` 启动，八个常驻服务均健康且 Console 能读取唯一在线企业 Node。当前 Codex 路径使用公开 HTTPS 仓库且不要求 Model Secret；真实 Workspace/Run 验收改用标准浏览器 OAuth，桌面客户端接收 loopback 回调并转发给 Runtime，不再依赖 ChatGPT 设备码安全开关。未实际观察到的运行项继续保持未勾选。

- [x] 提供可重复的本地自动验收程序：管理员创建并授权临时工程师，配置 Secret/Model/Policy/Budget，工程师创建 Git Connection/RepositoryBinding/Blueprint/Environment，Runtime 拉取真实公开仓库，并覆盖 Desktop 断线、Mobile 签名审批、Usage Ledger、Runtime 重启、文件/Session 持久化和双端 Event Log 一致性；实际结果仍以下列运行项为准。

- [ ] Desktop 请求 Local Node 创建 Workspace。
- [ ] Node 创建 Container 和持久化 Volume。
- [ ] Container 内启动完整 Goose Runtime。
- [ ] Desktop 通过 Domainry HTTP API 创建 Session。
- [ ] Agent 只修改 `/workspace` 内代码。
- [ ] Desktop 断开后 Agent Run 继续执行。
- [ ] Desktop 重连后按 `event_seq` 补齐事件。
- [ ] 重启 Container 后代码和 Session 仍然存在。
- [ ] Mobile 进入同一个 Session。
- [ ] Mobile 查看执行进度。
- [ ] Mobile 完成一次工具审批。
- [ ] Desktop 和 Mobile 看到完全一致的状态。

## 第一阶段明确不做

- [x] 不做远程桌面。
- [x] 不允许 Runtime 直接操作物理宿主机。
- [x] 不做同一 Workspace 的本地、云端双写。
- [x] 不做运行中 Shell 进程的跨节点热迁移。
- [x] 不同时开发客服、销售和管理者完整业务。
- [x] 不把 Workspace 生命周期塞进 ACP Session 协议。
- [x] 不把 Node 管理能力放进 Goose Agent 内核。
