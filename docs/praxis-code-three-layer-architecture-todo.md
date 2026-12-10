# Praxis Code 三层架构改造 TODO

> 更新时间：2026-12-10
> 状态：整体开发阶段；最终整体测试尚未开始
> 目标：先把 Coding 能力做完整，再逐项接入 Enterprise 治理能力
> 范围：`praxis-code`、`praxis-node`、`praxis-control`、`praxis-protocol`、`praxis-relay`、`praxis-llm-gateway`、`praxis-secret`、`praxis-llm-usage`、`praxis-llm-guard`、`praxis-console`，计划新增的 `praxis-identity`、`praxis-monitoring`，以及与 Domainry 的集成边界

## 总执行方式：先整体开发，最后统一测试

本 TODO 从现在起严格拆成两个阶段，禁止再采用“改一个小点 → 跑一轮全量测试 → 回写一次文档”的碎片化方式。

### 阶段 A：整体开发

先按依赖顺序完成所有源码、前端、协议、数据库绑定、部署、监控和旧路径删除。阶段 A 只允许：

- 阅读源码、设计并实现完整纵向链路；
- 在一个开发批次内集中修改所有相关仓库；
- 运行格式化、代码生成一致性检查，以及为排除语法/类型错误所必需的最小编译检查；这些结果不作为验收证据；
- 编写最终需要的 Unit/Integration/Contract/Security Test 源码，但不在每个小任务后反复执行测试套件；
- 完成实现任务即可更新实现状态，但任何“系统完成”结论必须等待阶段 B。

阶段 A 不执行 `go test`、`cargo test`、Race、Clippy 全量 Gate、`govulncheck`/`cargo audit`、真实数据库矩阵、Docker/Kubernetes 端到端、浏览器截图矩阵、攻击验收或故障演练。除非当前代码连后续开发所需的最小编译都无法继续，否则不得中途切换到验收工作。

整体开发顺序固定如下：

| 批次 | 开发范围 | 对应清单 | 批次完成条件（不含测试） |
| --- | --- | --- | --- |
| A0 仓库结构基线 | 先按 `domainry-builder-v1` 核对全部 Praxis Go 仓库的产品根、`frontend/`、`backend/`、单一 Go Module、入口、模型和 Source Owner 边界 | `X0-006`、`X0-012`、`CLEANUP-022` | 业务 Source Owner、纯后端数据面和基础设施服务都只保留一种明确目录形态；构建、部署、脚本与文档不再引用根目录 Go 工程或旧入口 |
| A1 Coding 内核 | 先完成纯 Coding Core、Provider Session、Prompt/Steer/Stop、Tool/Git/Test Facts 和 Enterprise 依赖清除 | `L0 → L1`、相关 `CLEANUP` | Coding Core 源码依赖图中不再出现 Tenant、Console、Guard、Usage、Secret、Monitoring |
| A2 Runtime 应用层 | Durable Session/Run、Event/SSE、Approval、幂等、恢复、HTTP DTO、单一 Runtime DB | `L2`、Runtime 部分 `DB0` | Runtime Application 能只通过稳定 Core Port 工作，企业策略不进入状态机 |
| A3 执行基础设施 | 一用户一 Runtime、Workspace 目录、Protocol v9、Control Driver、Node、Relay、容器/网络/Volume 隔离 | `S0 → I1` | Control/Node/Relay/Runtime 的生产调用链和唯一协议源码全部接线，旧 Bootstrap/HMAC 路径删除 |
| A4 企业身份与管理安全 | 独立 Identity、Human/Service/Runtime Principal、SSO、Service Account、统一管理写接口安全链 | `DB0 → ID0 → SEC0` | 所有企业服务只接受 Identity Principal 与精确 Tenant/Data Scope，不再依赖全局静态 Token/HMAC |
| A5 模型治理链 | Gateway、Secret、Usage、Guard 的生产数据面、结算、准入和失败恢复 | `E1 → E2 → E3` | Native Model 从 Admit 到 Provider、Settlement、Guard 的完整生产 Adapter 全部接线 |
| A6 企业操作链 | Tool Policy、Trusted Device、事件、Audit、Notification、Delivery Decision | `E4 → E5` | Enterprise Policy 只通过稳定 Runtime Port 影响执行，不深入 Goose Agent Loop |
| A7 管理产品与监控 | Source Owner 前端、Console 壳、三语言、统一 Edge、全服务 Monitoring Provider 与 `praxis-monitoring` | `UI → MON` | 页面/DTO 归各 Source Owner，Console 只保留壳；监控产品和所有 Owner Provider 均有真实实现 |
| A8 全局收口 | 删除旧命名、旧配置、兼容路径、重复页面/BFF、静态凭据、重复监控资产和源码依赖 | `CLEANUP`、剩余 `DB0/S0` | 源码和部署中只剩唯一目标架构，不保留双轨或“暂时兼容” |

只有 A0～A8 的所有开发项完成后，才进入阶段 B。不能因为某个模块已有测试通过记录，就提前开始局部验收或把整份 TODO 表述为完成。

### 阶段 B：最终整体测试

阶段 B 只执行一次完整验收批次：先冻结源码，再按本文件第 7 节的 `V0` 顺序运行全仓静态检查、测试、真实数据库、容器/集群、攻击反例、UI、监控故障演练和最终完成审计。任何失败统一回到阶段 A 集中修复；修复完成后重新执行受影响 Gate 和最终总 Gate，不恢复“每改一点测一点”的循环。

## 执行门禁：本轮实施与验收硬约束

本 TODO 是需要完成代码改造和测试的交付清单，不是只输出架构建议。必须按依赖顺序持续实施；单个仓库、单条链路或一组单元测试完成，不能被表述为整份 TODO 已完成。

根本原因：Praxis Code 同时包含能执行任意代码的低信任 Runtime、持有平台权限的控制面、Provider/Secret/Usage 等高价值数据面。如果只做功能接线而没有统一身份、范围收敛、可信代理、凭据隔离和攻击反例测试，Prompt Injection、恶意模型输出、工具结果污染或被攻破的 Runtime 就可能跨越边界，泄漏 LLM Provider Token、平台 Service Token、云身份、用户 Secret 或其他租户数据，并可能绕过 Guard、Usage、Approval 和 Tool Policy。

- [ ] X0-001 按“Coding 执行内核 → Coding Runtime 应用层 → Enterprise 适配层 → 基础设施/Source Owner”的依赖方向完成改造；任何新依赖都必须能说明 Source Owner、调用方向和失败语义，禁止反向依赖或直接深入 Goose Agent Loop。
- [ ] X0-002 把 Human 输入、Prompt、Repository 内容、模型输出、Tool Call、Tool Result、MCP/网页内容和 Provider 错误全部视为不可信数据；它们只能提出请求，不能直接授予能力、改变 Tenant/User/Runtime Principal、扩大资源范围或覆盖系统策略。
- [ ] X0-003 对 Prompt Injection、Indirect Prompt Injection、Tool Call 伪造、Tool Result 污染、Confused Deputy、SSRF、重放、跨租户 ID 篡改、重复/歧义 Header、错误 Audience/Purpose/Scope、并发竞争和恢复绕过建立明确防线与负向测试。
- [ ] X0-004 LLM Provider Token、Secret Value、平台 Service Token、云厂商/Kubernetes 身份和长期凭据不得进入用户 Runtime、Bootstrap、环境变量、Volume、事件、SSE、Audit、Metrics、Trace、日志或错误响应；Provider Credential 只能由可信服务端按本次 Principal + Route + Purpose 精确使用，并在使用后清零或释放。
- [ ] X0-005 所有跨服务访问都从已验证 Principal 派生 Tenant/User/Runtime 和 Data Scope，拒绝相信 Body、Query、Header 或模型输出自报的 `tenant_id`、`user_id`、`runtime_id`、`secret_id`、`route_id`、Role、Capability 或费用事实；授权默认拒绝并使用 Exact Audience、Action、Resource、Purpose、Revision 和短 TTL。
- [ ] X0-006 Go 服务遵循 `domainry-builder-v1` 的架构约束：领域模型与 Handler 不依赖 HTTP、SQL、ORM 和 Driver；通过端口和组合根注入基础设施；真正使用 Domainry Runtime 的产品保持单一严格 `backend/model.json`、代码拥有的行为注册和 Source-resolved Typed Module 集成；前后端按垂直切片交付，禁止 Mock Client、API 描述 JSON、后端 UI Metadata、Builder CLI 和生成项目交付。对不使用 Domainry Runtime 的纯数据面或基础设施服务，只采用适用的分层、类型和组合根约束，禁止为了目录外观伪造无意义的 `model.json` 或 Runtime 启动链。
- [ ] X0-007 Rust 代码使用 Rust 原生的对象边界：以私有字段的 `struct`、封闭状态的 `enum`、`trait` 端口、Newtype、所有权/借用和 RAII 表达职责与生命周期，通过组合和依赖倒置隔离实现；禁止照搬继承体系、全局可变状态、字符串状态机、巨型万能 Service 或绕过类型系统的权限判断。
- [ ] X0-008 如无必要不修改任何 `domainry-*` 框架仓库；业务服务只通过已发布包依赖消费框架，不使用 `go.work`、本地 `replace`、Path Dependency、Vendor 或复制框架源码。若实现被框架真实缺口阻塞，必须先记录可复现证据、最小框架改动、影响面和独立验证，并且不得使用 `domainry-builder-v1` 反向开发 Domainry 框架本身。
- [ ] X0-009 阶段 A 为每个交付项写齐与风险相称的 Unit、Integration、Contract 和负向 Security Test 源码，但统一推迟到阶段 B 执行；最终跨服务链路必须覆盖跨 Tenant、错误 Principal/Scope、重放、并发、崩溃恢复和敏感数据不落盘/不进入可观察面。
- [ ] X0-010 阶段 B 的安全测试必须在断网、空环境、源码只读、仅依赖缓存和独立临时目录可写的受限环境中执行，并增加读取用户 SSH、云凭据、Kubernetes Token、其他用户数据和宿主敏感路径的反例；测试过程自身不得读取、打印或上传真实 Token、Secret、Prompt、代码和工具结果。
- [ ] X0-011 开发记录必须区分“源码已实现”“生产 Adapter 已接线”“安全地不可用”和“尚未实现”；只有阶段 A 全部完成且阶段 B 的真实调用链、失败恢复、安全反例和文档验收全部通过，才允许宣布整份 TODO 完成。
- [ ] X0-012 全部 Praxis Go 服务先通过仓库结构门禁再继续业务开发：有管理界面的 Source Owner 根目录只并列 `frontend/`、`backend/` 及部署/文档资产；纯后端服务也把唯一 Go Module、`cmd/runtime` 和 `internal` 收进 `backend/`。`backend/` 下目录只允许 `cmd/`、`internal/`，文件只允许模块、模型和必要工具配置；禁止根目录 `go.mod`、根目录 `cmd/internal`、嵌套 Module、`go.work`、`replace`、Vendor、源码复制和旧入口双轨。公共 Go SDK 必须是独立发布的包依赖，不得为了迁移 `backend/` 把 SDK 源码塞进业务服务或建立第二个 Module。

  **阶段 A 源码进度（2026-12-10）：** `praxis-console`、`praxis-control`、`praxis-secret`、`praxis-llm-usage`、`praxis-llm-gateway`、`praxis-git-broker` 已迁移为唯一 `backend/go.mod`、`backend/cmd/runtime`、`backend/internal`，相应 Containerfile、数据库脚本、README 和 Console 构建脚本已改用新模块根；六仓结构门禁、`go list ./...`、`go build ./...` 和 `git diff --check` 已通过，未运行测试。Console 作为真实 Domainry Runtime 产品保留唯一 `backend/model.json`；Control、Secret、Usage、Gateway、Git Broker 不伪造模型文件。`praxis-identity` 仍开放：现有根模块同时发布 `runtimeidentity`、`serviceidentity`、`securefile` 公共包并被多仓消费，必须先确定并发布独立 Praxis Identity SDK，再删除服务仓公共包和迁移 backend；禁止以根模块、双 Module、`replace` 或源码复制规避该边界。

  **Control Skill 收敛进度（2026-12-10）：** `praxis-control` 已删除 Handler 层的 `WorkspaceApplication`、`SnapshotApplication`、Runtime/Idle Reconciler 对象和通用 Repository 能力接口，Workspace Command/Reconcile、Runtime Reconcile、Idle Reconcile、Snapshot Request、Node Register 均改为函数式用例与动作级 capability；Handler 生产代码不再 import HTTP、SQL、ORM、composition 或 runtime binding。Node Enrollment HMAC 密钥及验证实现已收进 `composition/noderegistry`，Handler 只见 `NodeEnrollmentAuthority`。管理审计 HTTP Method 使用封闭 `ManagementMethod` 常量与边界解析，不以裸字符串替代 `net/http` 常量。Control 前端已从 `ControlClient/api.ts` 收敛为唯一函数式 `project-client.ts`，页面交互统一走共享 UI primitive，Vite/Manifest 制品只写入 `backend/internal/httpapi/frontendmodule/assets`。源码架构测试与即时门禁已写入；当前只执行 `go build ./...`、前端 typecheck/build、结构门禁和 diff 检查，未运行测试。

  **Secret / Usage 前端 Skill 收敛进度（2026-12-10）：** `praxis-secret` 已删除持有 Host/Scope 的 `SecretClient`，将 Secret List/Create/Rotate/Revoke 与 Use Grant List/Issue/Revoke 收敛为唯一 `frontend/src/project-client.ts` 中的显式函数；`praxis-llm-usage` 已删除 `UsageClient` 与 `UsagePolicyClient`，将 Overview/Invocation/Ledger/Policy/Credit Adjustment 收敛到同一函数式项目客户端。两仓页面不再传递依赖型 Client 对象，原生 Button/Input/Select/Textarea/Checkbox 只允许存在于共享 UI Primitive，架构门禁拒绝 `api.ts`、Client Class 和页面绕过 Primitive；Vite/Manifest 制品只写入各自 `backend/internal/httpapi/frontendmodule/assets`。两仓当前已通过前端 typecheck/build、结构门禁、`go build ./...` 和 diff 检查，未运行测试。

本轮整体完成标准：三层边界和跨服务协议已经实际接线，Coding 主链路可独立工作，Enterprise 治理按 Source Owner 接入；即使用户 Runtime、输入仓库或模型输出已经恶意，仍无法获得 LLM/平台/云长期凭据、绕过 Usage/Guard/Approval/Tool Policy、访问其他用户数据或伪造可信业务事实；所有适用仓库通过上述测试与静态检查，TODO 中不存在用“设计完成”替代“代码完成”的已勾选项。

## 0. 结论

Praxis Code 后续按三层逻辑边界改造：

```text
Enterprise 适配层
        ↓ 只调用稳定 Runtime 端口
Coding Runtime 应用层
        ↓ 只调用 Coding Core 接口
Coding 执行内核
```

三层是依赖和职责边界，不要求立即拆成三个仓库或三个进程。第一阶段优先在现有 Rust Workspace 内形成清晰包边界，等接口稳定后再决定是否物理拆分。

必须满足：

- 用户 Runtime 按已完全攻破的低信任执行环境设计；容器身份独立、权限定向、默认无任何平台或云厂商权限。
- Runtime 只能访问可信身份绑定的当前 Tenant/User 以及本次获准的 Workspace/Repository 数据，不能通过自报 `user_id`、`tenant_id` 或 `secret_id` 扩大范围。
- Control、Node、Guard、Usage、Secret、Console 的平台服务凭据永远不得进入 Runtime 容器、Pod、Volume、环境变量或 Bootstrap。
- Coding 执行内核不认识 Tenant、Organization、Identity、Console、Guard、Usage、Notification、Audit 和 Monitoring。
- Runtime 应用层可以保存调用上下文，但不能解释企业角色、预算、安全策略和设备信任。
- Enterprise 适配层通过稳定端口治理 Runtime，不得深入修改 Goose Agent Loop。
- `praxis-node` 只负责可信宿主机、Runtime 生命周期、Volume、网络和安全引导，不复制 Source Owner 业务规则。
- `praxis-control` 只负责 Workspace、Environment、Node、路由和调度事实，不读取代码、Prompt、Secret Value 或 Agent Loop 状态。
- `praxis-console` 只负责登录、权限上下文、菜单、统一外壳和前端模块加载，不实现 Code 管理页面和 Code BFF。
- `praxis-identity` 是 Human、Service、Runtime Principal、Tenant/Organization/Membership、角色授权和 SSO 的唯一 Source Owner；Console 不保存账号、角色、服务账号或 SSO 配置。
- 所有持久化业务微服务必须像 Domainry Owner Module 一样保持数据库可移植：业务领域和 Handler 不认识 SQL/ORM/Driver，组合根注入统一数据库句柄、Dialect/Profile 和迁移协调器；本地开发默认 SQLite，生产至少支持 PostgreSQL 和 MySQL/TiDB，切换数据库不得修改业务代码或 HTTP 合同。
- 每个 Source Owner 的浏览器管理写接口必须接入统一 Management Security Chain：Human Principal、Exact Capability、Tenant/Data Scope、Exact-Origin CORS、Cookie CSRF、Typed Content Policy、幂等和 Audit；Internal/Runtime/Provider/Relay 数据面默认无 CORS、无通用 XSS 清洗。
- 有管理面的微服务自己拥有前端源码、页面路由、API Contract 和版本化前端制品；Console 只加载受信模块。Node、Relay 等无独立业务管理面的基础设施服务不强行增加空壳 UI，其资源页面归对应 Source Owner（当前为 Control）。
- 每个服务必须提供统一健康、指标、Trace 和脱敏日志能力；`praxis-monitoring` 负责租户隔离的监控配置、查询投影、SLO、告警和事件管理，不自建时序数据库或收集 Prompt、代码、工具输出、Secret、Token。

## 1. 三层职责

### 1.1 Coding 执行内核

只回答“代码工作如何执行”。

允许拥有：

- Workspace 文件访问。
- Git 基础操作和原始 Git 状态。
- Shell、终端和工具执行。
- 外部 Coding Agent Provider 启动与通信。
- Provider Session 创建、绑定、加载和恢复。
- Prompt、Steer、Stop。
- Agent 输出、思考流、工具调用和原始 Usage。
- 原始测试命令结果、Git Commit、Branch、Diff 和 PR Provider 回执。

禁止拥有：

- Tenant、Organization、企业角色和 Data Scope 语义。
- Guard、Usage、预算、Credits、Secret Source Owner 客户端。
- Trusted Device 和企业审批策略。
- Console、Notification、Audit、Monitoring 客户端。
- “可以合并、可以部署、可以发布”等业务完成判断。

内核只产生事实，例如：

```text
provider_session_created
provider_output_received
tool_requested
tool_finished
provider_usage_observed
git_commit_observed
test_command_finished
pull_request_observed
```

### 1.2 Coding Runtime 应用层

只回答“如何可靠地操作 Coding 内核”。

允许拥有：

- Session。
- Durable Run。
- Event Log 和 SSE。
- Provider Session 映射。
- Message ID 幂等。
- Approval 请求持久化、等待和恢复。
- Run Stop、Cancel、失败和重启恢复。
- SQLite 事务和 Outbox。
- HTTP Command/Query DTO。
- Runtime 错误码和错误映射。
- `tenant_id`、`organization_id`、`user_id`、`workspace_id` 等不可解释的调用上下文字段。

禁止拥有：

- 根据角色名或 Tenant 类型自行授权。
- 查询预算后自行决定费用策略。
- 直接调用 Guard、Usage、Console、Notification、Audit 或 Monitoring。
- 根据工具名称自行定义企业风险等级。
- 根据 Agent 文本判断 PR、测试、部署或发布成功。

Runtime 应用层中的 Approval 只负责状态机：

```text
Core 产生 ToolRequest
  → Runtime 持久化 ApprovalRequest
  → Runtime 进入 awaiting_input
  → 外部策略端口返回 approve/reject
  → Runtime 原子恢复 Run
```

### 1.3 Enterprise 适配层

只回答“企业是否允许以及如何治理”。

允许拥有：

- Identity Principal、Tenant、Organization、Capability 和 Data Scope。
- Model Connection、Model Route、可信 Model Gateway 和 Pricing Revision。
- Secret Owner、Grant、Reference、Lease、Redeem 和服务端代理使用。
- Usage Admit、Settle、Fail、Credits 和预算策略。
- Guard Admission、Finding、Review 和安全策略。
- Tool Policy 和 Trusted Device。
- Audit、Monitoring、Notification。
- Console Code Event 投影。
- 业务 Task、Delegation、Delivery Decision。
- PR、测试、部署和发布的业务完成条件。

禁止拥有：

- 直接访问 Goose Agent 内部状态机。
- 修改 Agent Loop 操作顺序。
- 直接读写 Runtime SQLite 表。
- 把企业策略伪装成 Prompt。
- 把 Agent 输出文本当作已验证业务事实。

## 2. 基础设施和产品边界

三层之外还存在基础设施边界，它们不能被误当成业务层。

| 组件 | 正确职责 | 不应拥有 |
| --- | --- | --- |
| `praxis-node` | Docker/Runtime Driver、Volume、网络、进程、一次性安全引导 | Model/Usage/Secret/Guard 业务规则 |
| `praxis-control` | Workspace、Environment、Node、Placement、命令队列、连接路由 | Prompt、代码、Secret Value、Agent Loop |
| `praxis-protocol` | 稳定跨进程 DTO、版本化命令和事件契约 | Source Owner 实现和策略逻辑 |
| `praxis-llm-gateway` | 模型控制面、可信模型数据面、服务端 Secret 使用、Provider 调用和计量证据 | Coding Session、Runtime 调度、把 Provider Secret 交给 Runtime |
| `praxis-secret` | Praxis 多租户 Secret 应用服务；Secret Owner/Grant、轮换、吊销、审计和服务端使用 | Runtime 执行、Node 调度、相信请求体自报 Tenant/User |
| `praxis-llm-usage` | Admit、可信结算、余额、Ledger 和查询投影 | Provider 调用、Runtime 自报费用、Reservation 状态机 |
| `praxis-llm-guard` | 企业消息与上下文准入 | Agent Loop、Tool 执行、Usage 结算 |
| `praxis-identity`（新增） | Human/Service/Runtime Principal、Tenant/Organization/Membership、Role/Capability、SSO、Session、短期令牌和服务账号 | 业务数据、Secret Value、Console 菜单硬编码、各服务 Data Scope 查询 |
| `praxis-monitoring`（新增） | 监控目录、SLO/告警、租户可见投影、Trace/Log Deep Link、监控事件 | 自建 Metrics/Trace/Log 存储、同步业务准入、Prompt/代码/工具输出/Secret/Token |
| `praxis-console` | 登录壳、权限上下文、菜单、前端模块加载 | Code 页面、Code BFF、设备或业务事实 |
| `domainry-client` / Deck | 工程师交互、Runtime 连接、事件展示和审批交互 | 企业策略最终判定 |

### 2.1 `praxis-control`：中央控制面

Control 回答“Workspace 应该在哪里运行、当前归谁、如何连接”。

应该保留：

- Node 注册、Heartbeat、在线状态和能力目录。
- RepositoryBinding、EnvironmentBlueprint、Environment、Workspace 和 SessionIndex。
- 用户 Runtime 与 Node Placement；Workspace 只记录逻辑项目和目录归属。
- Runtime 启停、休眠、恢复、快照命令及离线命令队列。
- Runtime 镜像版本和 Digest。
- Direct/Relay 连接路由与短期票据签发。
- 不含 Secret Value 的不可变启动策略。

应该移出：

- Console 专属 HMAC 用户身份作为唯一入口。
- 根据角色名、设备或企业套餐解释权限。
- Model、Usage、Secret、Guard 的具体业务规则。
- Prompt、Conversation、代码、Diff 和 Tool Output。

Control 不运行 Goose、不接触 Docker，也不应该成为 Runtime 数据面代理。它代码量不需要很大，核心价值是权威状态、调度决策和安全票据，而不是复杂计算。

### 2.2 `praxis-node`：单机高权限执行代理

Node 回答“这台机器如何安全地运行用户 Runtime”。

Node 不是用户级对象。一个远程 Docker Host 部署一个 Node，一个 Node 可以管理多个用户 Runtime；用户隔离发生在 Runtime Container、Volume、Network 和 Runtime Principal，不是靠为每个用户复制 Node。

应该保留：

- 唯一接触 Docker/容器 Runtime 的高权限边界。
- 用户 Runtime Volume 创建、挂载、硬配额、快照和删除；Workspace 是 Volume 内的逻辑目录。
- Runtime 容器创建、启动、停止、检查和重建。
- Runtime 镜像 Digest 校验。
- Node 身份、注册签名、Heartbeat 和能力上报。
- 宿主机休眠抑制。
- Runtime Direct Endpoint 和 Relay 出站隧道。
- 一次性 Bootstrap 的安全写入、消费和删除。

应该移出：

- Guard、Usage、Secret 的业务判断。
- Provider 名称特例。
- Credential JSON 结构解释。
- Usage Grant TTL、Pricing 和结算规则。
- Console Event 投递规则。

目标启动链路：

```text
1. Client → Code API：请求打开 Coding Runtime
2. Identity：验证 Human Principal
3. Control：按 tenant_id + user_id + execution_profile Find-or-Create UserRuntime
4. Control：选择 RuntimeDriver 和 Placement
5. Identity/Control：签发一次性 Runtime Identity Bootstrap
6. Control → Node：下发签名的 EnsureRuntime Desired State
7. Node：校验签名、Fencing Token、Image Digest 和本地资源归属
8. Node：创建独立 User Volume、User Network 和受限 Runtime Container
9. Runtime：生成自己的密钥对，用一次性 Bootstrap 向 Identity 换取短期 Runtime Principal
10. Node → Control：只回报 Launch Receipt、Endpoint、状态和资源观察
11. Runtime → praxis-llm-gateway：Native Model 使用 Route Key 和 Runtime Principal 调用可信数据面
12. Gateway → Usage/Secret/Provider：Admit 后服务端用密、透明转发、计量并写 Settlement Outbox
13. Runtime → Git/Artifact Broker：按资源请求用户定向能力，不经 Node 兑换长期 Secret
```

Node 能持有：

- Node Enrollment/Signing Identity，用于向 Control 注册、Heartbeat 和接收本节点命令。
- Docker/Volume/Network 的宿主机权限。
- 当前 Node 上 Runtime 的非业务生命周期状态和 Fencing Token。
- 仅绑定某个 Runtime 的 Relay/Tunnel 基础设施材料。

Node 不能持有：

- Secret/Model/Usage/Guard/Console 的全局 Service Token。
- 用户 Provider Secret、Git PAT、云账号 Credential 或其他用户 Secret Value。
- 可以替任意 Tenant/User 自由填写身份的长期 Broker Credential。
- Runtime Principal 的签名根密钥；Runtime 身份必须由 Identity 签发。

`EnsureRuntime` 是声明式、幂等命令，而不是让 Control 远程执行任意 Docker 参数。它至少绑定 `command_id`、`node_id`、`runtime_id`、不透明 `runtime_owner_key`、Image Digest、Resource Profile、Volume/Network Policy Revision、Fencing Token、过期时间和 Control 签名。Node 只实现固定模板，禁止命令携带任意 HostPath、Docker Socket、Privilege、Capability 或 Host Network。

Runtime Identity Bootstrap 只能兑换一次，绑定 Tenant/User/Runtime/Node/Image Digest/过期时间；Node 通过 stdin/tmpfs 交付，不能写入用户 Volume、镜像层或环境变量。Runtime 自己生成私钥，Node 不能获得；Runtime 重建时必须重新签发 Bootstrap。

Native Model Secret 使用链路不经过 Node，也不返回 Runtime：

```text
Runtime ── Runtime Principal + Route Key ──▶ praxis-llm-gateway
                                                │
                                                ├─ praxis-llm-usage Admit
                                                ├─ praxis-secret 校验 Owner/Grant
                                                ├─ Gateway 服务端注入 Credential
                                                └─ Provider → Meter → Settlement Outbox

Node 只负责容器生命周期，不在这条链路中。
```

Git 与 Artifact 使用独立 Broker/Capability 合同，不能复用模型 Gateway，也不能让 Node 退化成通用 Secret 兑换器。

Kubernetes 模式下，Go Control 的 Kubernetes Runtime Driver 直接创建 Pod/PVC/NetworkPolicy/ServiceAccount；不部署通用 Node 管理 Pod。只有 XFS Quota、HostPath、节点快照等必须发生在宿主机的能力才使用 Thin Node DaemonSet，而且 Thin Node 同样不能拥有用户 Secret 或平台业务 Service Token。

Node 必须和 Control 分进程：Control 是中央低权限控制面，Node 是每台执行机上的高权限宿主机代理。合并后会迫使中央服务持有 Docker/Volume 权限，并要求内网 Node 开放入站管理端口。

### 2.3 `praxis-relay`：不透明加密数据面中继

Relay 回答“Client 无法直连 Node/Runtime 时，密文如何到达目标 Runtime”。

应该只做：

- 验证 Control 签发的短期 Relay Ticket。
- 维护 Node 主动建立的出站 WebSocket 隧道。
- 按 Node/Runtime/Workspace 路由 Client 请求。
- 转发端到端加密的 HTTP/SSE 请求块和响应块。
- 绑定请求与原始隧道，拒绝旧连接或其他 Node 注入响应。

禁止做：

- 解密 HTTP Method、Path、Body、响应或 SSE 内容。
- 持有 Runtime 长期访问密钥。
- 代理 ACP。
- 保存 Session、Run、Workspace 或业务消息。
- 执行权限、Guard、Usage 或 Tool Policy 判断。

Relay 代码少是正确结果。它是公网暴露、低信任、可横向扩展的数据面服务；功能越少，攻击面越小。它必须和 Control 分部署，避免大流量数据面拖垮控制面或扩大 Control 的公网攻击面。是否独立仓库不是架构硬要求，但必须保持独立二进制、独立权限和独立扩缩容。

### 2.4 三者和 Runtime 的关系

```text
                     ┌──────────────────────┐
Console Code Module ─▶ praxis-control│
                     │ 元数据/调度/短期票据 │
                     └──────────┬───────────┘
                                │ 命令/Heartbeat
                                ▼
                     ┌──────────────────────┐
                     │ praxis-node   │
                     │ Docker/Volume/进程   │
                     └──────────┬───────────┘
                                │ 启动和管理
                                ▼
                     ┌──────────────────────┐
Client ── Direct ───▶│ User Runtime         │
Client ── Relay ─────▶│ Runtime App + Core   │
                     │ /workspaces/{id}     │
                     └──────────────────────┘
```

代码量不是是否应该独立部署的判断标准。当前 Node 约 3,700 行 Rust，Control 约 4,100 行 Rust，Relay 约 450 行 Rust；真正需要判断的是权限、部署位置、扩缩容和故障域是否不同。

### 2.5 Verdent Orchestrator 调研结论

`../verdent-orchestrator` 的当前实现给出了更合理的运行时拓扑参考：

- Go Orchestrator 直接持有 `ContainerRuntime` 接口。
- 当前核心接口只有 `Provision`、`Stop`、`Remove`、`Inspect`，其他能力通过小接口扩展。
- EKS Runtime 直接通过 Kubernetes API 创建、检查和删除 Pod/PVC，不在每个 Worker 上部署一个通用容器生命周期 Node。
- 只有 XFS/EBS 本地目录、Quota、归档和节点资源读取等必须发生在宿主机上的能力，才部署 `ebs-node-proxy` DaemonSet。
- Verdent 的 Orchestrator 可以直接访问 Pod IP，所以使用普通 HTTP/WebSocket Reverse Proxy；它没有解决用户电脑、NAT 后远程 Docker Host 和端到端加密 Relay 问题。
- Verdent 的 Local Runtime 当前是转发到已经运行的本地服务，不负责动态创建本地 Docker Workspace，因此不能直接替代 Praxis 本地 Node。

对应关系：

| Verdent | Praxis 目标 |
| --- | --- |
| Go Orchestrator | Go `praxis-control` |
| `ContainerRuntime` | Control 侧 `RuntimeDriver` |
| EKS Runtime | `KubernetesRuntimeDriver` |
| `ebs-node-proxy` | 仅宿主机能力的 Thin Node Agent |
| 用户容器 | 用户 Runtime；Workspace 是容器内的逻辑项目 |
| Orchestrator Reverse Proxy | 只适用于受信集群网络；不能替代 Praxis Relay |

因此修正 Node 定义：

```text
Kubernetes / EKS：
  Go Control → Kubernetes API → Pod/PVC
  仅宿主机本地存储能力需要 Thin Node Agent

用户电脑 / 远程 Docker Host：
  Go Control → RemoteDockerRuntimeDriver → Praxis Node → Docker
  Node 主动连出，不开放 Docker API

同机开发：
  Go Control → LocalDockerRuntimeDriver → Docker
  可以不经过远程 Node 协议
```

Node 不再是所有部署的强制基础服务，而是 Runtime Driver 的一种远程宿主机实现。Relay 同样只在 Client 无法直连远程 Runtime 时启用；受信 Kubernetes 集群可以使用内部 Service/Gateway，不必强制绕 Relay。

Verdent 值得参考：

- 小而稳定的 Runtime Driver 接口。
- Control 直接管理 Kubernetes Workload。
- 状态漂移检测和幂等 Ensure/Provision。
- 只有宿主机本地能力才下沉 Node Agent。

Verdent 值得复制的关键不变量：

- 一个用户复用一个执行容器，切换 Workspace/项目不重新分配容器。
- 容器分配键属于执行主体，不属于 Workspace。多租户系统中建议使用 `tenant_id + user_id + execution_profile`；如果用户和执行配置天然全局唯一，它就等价于 `user_id`。

Verdent 不应复制：

- Control 代理全部 Runtime 明文流量；Praxis 远程节点仍需要 Direct/E2E Relay。
- Verdent Orchestrator 中与部署、域名、数据库和其他产品业务混合的代码。
- Verdent Local Runtime 的 No-op 模式作为真实本地 Docker 编排实现。

Praxis 的目标对象关系：

```text
Tenant/User
  └─ User Runtime（一个用户执行环境，一个容器/Pod）
       ├─ Workspace A → /workspaces/{workspace_a_id}
       │    ├─ Session/Run
       │    └─ Git repository
       └─ Workspace B → /workspaces/{workspace_b_id}
            ├─ Session/Run
            └─ Git repository
```

Runtime 生命周期、镜像、CPU/内存、Agent 登录态和公共缓存属于用户；Repository、工作目录、Session、Run 和 Git 事实属于 Workspace。Workspace 删除不应停止仍承载其他 Workspace 的用户 Runtime；Runtime 空闲判断需要聚合该用户全部 Workspace 的活动 Run。

### 2.6 用户 Runtime 安全边界

Coding Agent 可以执行任意 Shell、下载依赖、启动进程并读取 Workspace，因此用户 Runtime 必须被当作随时可能被完全攻破的低信任环境。安全目标不是防止用户读取自己的代码，而是把攻破后的最大权限严格压缩到当前用户被定向授予的能力，阻止取得宿主机、云账号、Kubernetes、平台服务和其他用户权限。

身份与授权关系：

```text
Platform Identity
  └─ Runtime Principal
       tenant_id + user_id + runtime_id + execution_profile
       └─ Scoped Capability
            workspace_id / repository_id / audience / action / destination / expires_at
```

必须遵守：

- Runtime Principal 由平台签发并由 Broker 从可信连接身份读取，禁止相信 Runtime 请求体自报的 Tenant/User。
- Secret、Model、Git、Artifact 等服务必须根据 Runtime Principal 与资源 Owner 做服务端交叉校验；知道 `secret_id` 不代表有权兑换。
- 平台服务凭据不交给 Runtime。需要访问外部系统时，由独立 Broker 代理请求或签发用户级、单资源、单用途、短期 Capability。
- 一个用户 Runtime 不能挂载其他用户 Volume、Secret、缓存、SQLite、登录态或快照。Workspace/Repository Capability 可以继续收窄外部服务授权，但用户之间才是默认强隔离边界。
- 一个用户容器内的多个 Workspace 默认属于同一用户信任域。Session/Run 必须正确路由到目标 Workspace，但不能声称普通目录和相同 UID 可以形成 Workspace 间强隔离；若以后需要这种边界，必须增加每个 Run 的子沙箱或独立 Mount Namespace。
- 用户级 Provider 登录材料如果因外部 CLI 限制必须保存在 Runtime，必须使用独立用户 Volume、最小账户权限和可吊销令牌；禁止使用平台共享账号或云账号凭据。

Docker 强制边界：

- 独立用户 Network/Volume，不使用 `host` 网络、Host PID/IPC、HostPath、设备、特权容器或 Docker Socket。
- 删除用户 Runtime 的 `host.docker.internal:host-gateway`；确需访问宿主能力时只能经过认证且按 Runtime Principal 授权的窄接口。
- 默认拒绝出站；只允许到受控 DNS 与 Egress Broker/Gateway，禁止直接访问 Link-local、云 Metadata、宿主机网段、Docker API、Control/Node 管理端口和其他 Runtime 网段。
- 非 root 固定 UID、`cap-drop ALL`、`no-new-privileges`、只读根文件系统、限制 PID/CPU/内存、显式 Seccomp 和 AppArmor；云端高风险运行建议使用 gVisor/Kata/微虚机，不把普通容器边界当成强多租户边界。

Kubernetes 强制边界：

- Runtime Pod 使用专用且零 RBAC 的 ServiceAccount，Pod 和 ServiceAccount 都设置 `automountServiceAccountToken: false`。
- 不配置 IRSA、EKS Pod Identity、GKE/Azure Workload Identity 等云 IAM 绑定；Runtime 不需要 Kubernetes API 或云控制面权限。
- 禁止 `privileged`、`hostNetwork`、`hostPID`、`hostIPC`、`hostPath`、设备和额外 Capability；强制 `runAsNonRoot`、`allowPrivilegeEscalation: false`、`readOnlyRootFilesystem: true`、`seccompProfile: RuntimeDefault`。
- Namespace/CNI 默认拒绝 Ingress/Egress；只放行 Client/Relay 和 Egress Broker。NetworkPolicy 不是唯一防线，节点层还必须阻断 `169.254.0.0/16`、IPv6 Link-local、云厂商 Metadata/Fabric 地址和 Node Instance Role。
- Runtime 使用隔离 RuntimeClass 和专用 Node Pool；Control 的 Kubernetes 权限位于控制面，不进入用户 Pod。

Secret 交付分级：

| 凭据类型 | 是否允许进入 Runtime | 目标方式 |
| --- | --- | --- |
| Node/Control/Guard/Usage/Secret/Console 服务凭据 | 永不允许 | Enterprise Adapter/Broker 在 Runtime 外调用 |
| 云厂商 Node/Cluster 身份 | 永不允许 | Metadata 阻断、无 Workload Identity、专用 Node Pool |
| Git/Model/Artifact 用户授权 | 原始长期值默认不允许 | Broker 代理或签发用户+资源+用途绑定的短期 Capability |
| 外部 Coding Agent 用户登录态 | 受控例外 | 独立用户 Volume、用户账户、可吊销、禁止共享平台账号 |
| Runtime 接入令牌 | 允许 | 仅当前 Runtime、短 TTL、Audience 绑定、停止时吊销 |

`praxis-secret` 是 Praxis 企业编码基础设施，不是 `domainry-*` 框架仓库的通用依赖。AWS Secrets Manager 也不是它的必选依赖。生产形态拆成两个可替换端口：

```text
SecretValueStore
  ├─ EncryptedDatabaseStore（默认）
  ├─ AWSSecretsManagerStore（可选）
  ├─ VaultStore（可选）
  └─ AzureKeyVaultStore（可选）

KeyEncryptionProvider
  ├─ AWS KMS
  ├─ Vault Transit / HSM
  └─ Local Development Key（仅开发）
```

默认推荐由 Praxis 自己保存密文，使用 Envelope Encryption：每个 Secret/版本使用独立 Data Key，加密后的 Data Key 与密文一起保存，明文 Data Key 只在 `praxis-secret` 内短暂存在。AWS 部署只需要 KMS 保护 Data Key，不需要再把同一份 Secret Value 重复存入 AWS Secrets Manager。

AWS Secrets Manager 只适合作为客户明确要求的可选 Value Store，例如客户已有 Secret 生命周期、Rotation 或合规托管要求；它不是默认部署依赖，也不是上线基线。启用时 Praxis 仍负责 Owner、Grant 和 Service Principal，AWS 只负责单份 Envelope Value 和 IAM 第二道防线。首期不支持跨账号 Resource Policy、Replica、Batch Get 或 List；这些能力会扩大授权面，不能借“客户已有 AWS”自动启用。

AWS Secrets Manager 只认识 AWS IAM Principal 和 Secret ARN，不认识 Praxis User。使用该可选 Backend 时采用双层授权：

```text
Gateway / Git Broker / Artifact Broker（Runtime 无 AWS Credential）
  → praxis-secret 验证 Service Principal、精确 Tenant Delegation 和 Use Grant
  → Praxis Secret Owner/Grant 校验
  → Secret Broker 从已持久化 Metadata 派生不可伪造的 Tenant/Owner/Secret Scope
  → Broker AssumeRole；Session Tag 只来自该可信 Scope
  → Session Policy 只允许已持久化的完整目标 Secret ARN
  → Secrets Manager ResourceTag 与 PrincipalTag 再次匹配
  → Broker 在服务端取得并立即使用/清零 Value
```

AWS Secret 至少标记不含 PII 的四维不透明摘要标签；当前内部短 Key 为 `prx_tenant`、`prx_owner_type`、`prx_owner` 和 `prx_secret`，用于让完整的 STS Inline Session Policy 保持在 AWS 2048-byte 硬限制内，不能擅自换回会让策略超限的长 Key。Tenant-owned 的 Owner Scope 使用固定租户级哨兵，不伪造 User，也不存在跨 Tenant 共享。读取 Role 使用 `aws:PrincipalTag` 与 `aws:ResourceTag` 相等条件，并以 Permissions Boundary/SCP 或显式拒绝防止其他宽权限策略绕过。Session Tag 必须由 `praxis-secret` 根据已验证并已持久化的 Metadata 派生，不能来自 HTTP Body、Query、Runtime、Gateway 自报或原始 Tenant/User ID。只有可信 Secret Broker 可以 `sts:AssumeRole`/`sts:TagSession`；Runtime、Node、Console 和其他业务服务都不能取得 AWS Credential。Secret Name 前缀只是组织约定，不是授权边界。

完整 ARN 在 `CreateSecret` 成功前并不存在，因此 Provision 与 Value Access 必须分离，禁止用一个宽权限长期 Session 冒充精确授权：

- 客户预置模式：客户先创建并打好标签，Praxis 配置只接受分区、Region、Account、标签与 Owner Scope 全部匹配的完整 Secret ARN；Broker 不持有 `CreateSecret`、`ListSecrets` 或 Resource Policy 权限。
- 托管创建模式：Broker 为一个确定性的单 Secret Name Scope 创建一次短期 Provision Session，只允许 `CreateSecret + TagResource + DescribeSecret`，强制精确 KMS Key、全部四个 RequestTag 和允许的 TagKeys；成功取得完整 ARN 后立即结束 Provision Session。当前实现为每个 Praxis Secret Version 分配独立、可精确补偿的 AWS Secret 资源，后续 `Get/Delete` 必须重新 AssumeRole，Session Policy 的 Resource 只能是该完整 ARN。若未来改成同一 AWS Secret 内多 Version，必须先解决失败版本无法精确删除、未提交版本 Stage 和可靠回收问题，不能只为降低资源数直接改用 `PutSecretValue`。
- 两种模式都禁止 `ListSecrets`、`BatchGetSecretValue`、跨账号 Resource Policy、Replica 和通配读权限；创建失败、数据库提交失败和重试必须通过 Durable Provision Receipt/Saga 收敛，不能留下无法寻址的孤儿 Secret。

Praxis 数据库仍是业务 Owner/Grant 的事实源，至少保存 `owner_type`、`owner_tenant_id`、`owner_user_id`、资源 Scope 和 AWS Secret ARN。Tenant-owned Secret 必须显式建模为 `owner_type=tenant` 并通过精确 Use Grant 交给指定服务使用，不能冒充 User-private Secret；Tenant 是绝对隔离边界，不存在跨 Tenant 共享 Secret。AWS KMS 负责密文静态保护，不替代用户级授权。

### 2.7 `praxis-secret`：Go 多租户 Secret 应用服务

`praxis-secret` 不是加密工具库，也不是 AWS Secrets Manager 的薄代理。它是 Secret 领域的 Source Owner，必须自己拥有用户可见的管理 API、服务端 Use API、Owner/Grant、版本、轮换、吊销、审计以及存储适配。模型 Credential 不提供 Runtime Lease/Redeem；只有受信 Gateway Service Principal 可以按精确 Use Grant 在服务端使用。

它需要识别三种互不混用的 Principal：

| Principal | 来源 | 允许能力 |
| --- | --- | --- |
| Human Principal | Identity Token | 按 Capability/Data Scope 管理、查看脱敏元数据；User-private 与 Tenant-owned 使用不同管理路由 |
| Service Principal | 服务工作负载身份 | 执行已声明的后台职责，Tenant Delegation 必须显式绑定 |
| Runtime Principal | `tenant_id + user_id + runtime_id` | 不允许 List/Get/Create/Rotate/Revoke/Grant/Use 模型 Secret，也不取得 Secret Service Credential |

API 中的 `tenant_id/user_id` 只可以作为查询目标或资源数据，不能作为授权事实。授权范围必须从已验证 Principal 得出；普通请求携带的 Tenant/User 与 Principal 不一致时直接拒绝。Secret 数据面不存在跨 Tenant 平台管理员捷径：平台运维只能处理服务健康、容量和不含 Secret 元数据的汇总事实，不能读取、使用、复制、继承或重新授权任何租户的 Secret Value。Service Principal 每次也必须绑定一个精确 Tenant Delegation，不能凭平台身份遍历多个租户。

数据模型至少包含：

```text
secrets
  secret_id
  owner_type              user | tenant
  owner_tenant_id
  owner_user_id           user secret 必填
  kind / scope / status / version
  value_store_ref / key_version

secret_grants
  tenant_id               必须等于 Secret 的 owner_tenant_id
  secret_id
  grantee_type            user | runtime | service
  grantee_id
  actions                 metadata | use | rotate | revoke | grant
  purpose / expires_at

```

`principal.tenant_id = secret.owner_tenant_id = grant.tenant_id` 是不可放宽的不变量；Grant 不提供 `target_tenant_id`，也不允许跨 Tenant 复制、继承、回退或授权。所有读取、写入、Use 和 Audit 查询必须包含 Principal 派生的 Tenant 条件；用户 Secret 还必须包含 Owner 或 Grant 条件。SQLite 没有行级安全策略，因此应用查询谓词和负向集成测试是硬门槛；以后使用支持 RLS 的数据库时可以增加第二道防线，但不能取代应用层授权。

### 2.8 `praxis-identity`：统一身份、SSO 和工作负载身份

当前已经建立独立的 `praxis-identity` 仓库，并完成 Workload Key、Organization、Member、Role、Service Account、SSO 与 Access Policy 七个 Source Owner 前端纵向切片；Console 已物理删除对应 Organization、Member、Role、Service Account、SSO、Access Policy 页面、DTO 和 Client，剩余 Device 与账号安全仍未下沉。`praxis-console/frontend/src/auth-client.ts` 继续直接消费 Identity Session API，这是登录壳职责，不代表 Console 拥有 Identity 业务页面。正式 Praxis Service Identity 消费包已接入 Control、Git Broker、Gateway、Usage 和 Secret，其他服务仍按 `ID0-015` 逐一收口。根本问题不是“缺少一个登录接口”，而是 Human、Service、Runtime 三类 Principal 必须使用同一可信签发根、互斥 Token 类型、精确 Audience/Grant 和各自独立的生命周期。

`praxis-identity` 必须成为以下事实的唯一 Source Owner：

- Tenant、Organization、User、Membership、Role Assignment、Capability Catalog 和 Authorization Revision。
- 本地账号、密码策略、MFA/WebAuthn、会话、刷新令牌轮换、撤销和 Tenant 切换。
- 企业 OIDC/SAML SSO Provider、Domain/Claim 映射、强制登录策略和 Break-glass 管理员策略。
- Service Account、Service Principal、Workload Identity、密钥版本、Audience、授权范围和吊销状态。
- 一次性 Runtime Identity Bootstrap、短期 Runtime Principal 和 Client/Control/Relay 连接票据。
- Trusted Device 若不拆独立 Device Source Owner，则由 Identity 管理设备身份、绑定和撤销；Console 只展示对应模块。

三类 Principal 必须分开建模，禁止把 Service Token 当作“万能管理员用户”：

| Principal | 认证来源 | 允许表达的权限 |
| --- | --- | --- |
| Human Principal | 本地登录或企业 OIDC/SAML，会话绑定 Tenant | Role/Capability/Data Scope、MFA/Device Assurance |
| Service Principal | 工作负载密钥或 mTLS 身份换取短期 Audience Token | 固定服务职责和显式 Tenant Delegation，不能模拟任意 Human |
| Runtime Principal | 一次性 Bootstrap + Runtime 自生成密钥换取短期身份 | 当前 Tenant/User/Runtime 及获准 Capability，不能管理账号或扩大 Scope |

服务账号的账号、状态、Capability、Tenant Delegation 和密钥元数据归 Identity；私钥、Client Secret 或轮换后的历史密钥值归 `praxis-secret` 或外部 KMS/HSM，Identity 只保存不可逆摘要、公钥、Key ID 或 Secret Reference。禁止在 Identity 数据库、Console 配置、部署清单或日志中保存可用的明文 Service Credential。

认证和授权协议固定为：

```text
Browser → Console Login Shell → praxis-identity Authorization Code + PKCE
        → HttpOnly/Secure/SameSite Session 或短期内存令牌
        → Shell Fetch Broker 按 API Audience 获取/附加短期 Token
        → 各 Source Owner API 本地验证签名、Audience、Tenant、Capability 和 Authorization Revision

Service Workload → mTLS/Workload Key → praxis-identity Token Exchange
                 → 短期、Audience 绑定的 Service Principal Token

Runtime Bootstrap → praxis-identity 一次性兑换
                  → Runtime 自持私钥对应的短期 Runtime Principal
```

Identity 负责“Principal 是谁、被分配了什么 Capability/Data Scope”，各 Source Owner 负责“该 Principal 能否操作本服务的目标记录”。高频 API 不得每次同步回调 Identity 才能工作；服务本地验证签名和 Audience，并用短 TTL、Authorization Revision、撤销事件和敏感操作 Introspection 控制失效窗口。

Console 只保留登录前 UI、SSO Callback、Tenant 选择、全局账号入口和模块壳。Organization、Member、Role、Service Account、SSO Provider、Access Policy、Device 和账号安全管理页的源码与 API Contract 下沉到 `praxis-identity`。本地开发允许固定初始化账号 `admin@example.com` / `Domainry!123` 且 `must_change_password=false`；生产构建和生产部署禁止默认账号、默认密码或自动生成可登录凭据。

### 2.9 微服务前端模块所有权和加载边界

“前端放在每个微服务里”指源码、类型契约、测试、构建制品和发布版本归 Source Owner 仓库，不要求每个 Go/Rust 进程额外开放一个静态资源端口。生产部署由统一 Edge/静态制品源以同源路径发布，Console 不反向代理业务 API，也不复制页面源码。

目标归属：

| 前端模块 | Source Owner | 页面范围 |
| --- | --- | --- |
| Identity | `praxis-identity` | Organization、Member、Role、Service Account、SSO、Access Policy、Device、账号安全 |
| Code/Control | `praxis-control` 或独立 Code 管理模块（同一 Source Owner Contract） | Repository、Environment、Workspace、Runtime、Session Index、Node/Relay 状态 |
| Model | `praxis-llm-gateway` | Model Connection、Route、Catalog、发布和可见范围 |
| Secret | `praxis-secret` | Secret 脱敏元数据、Owner/Grant、版本、轮换和吊销 |
| Usage | `praxis-llm-usage` | Budget、Invocation、Ledger、余额和聚合 |
| Guard | `praxis-llm-guard` | Policy、Finding、Review、分类模型状态 |
| Monitoring | `praxis-monitoring` | 服务健康、SLO、Alert、Incident、Trace/Log Deep Link |

Node 和 Relay 没有面向 Human 的独立业务事实，不创建空壳前端；它们的注册、状态、连接和容量页面属于 `praxis-control`。Console 自己只拥有 Shell 设置，不拥有上述页面。

每个管理模块发布不可变 `ConsoleModuleDescriptor`，至少包含：

```text
module_key / owner_service / version / shell_contract_version
routes / navigation / required_capabilities
frontend_entry / content_digest / integrity / api_audiences
locales / feature_dependencies / minimum_console_version
```

模块目录由部署签名配置或可信 Control Plane 聚合，Tenant 不能上传任意 JavaScript Entry。统一 Edge 只发布经过 CI 签名、Digest 固定和版本批准的制品；Console 使用 CSP、SRI/Content Digest、固定 Origin、版本 Pin 和原子回滚加载 ES Module，不使用 iframe，不跳转内部服务端口，不执行运行时下载的 Tenant 自定义脚本。

模块不能读取原始 Refresh Token、Service Token 或 Runtime Principal。Shell 提供受限 Fetch/Navigation/Locale 接口，按目标 API Audience 附加短期用户令牌；即使某个前端模块被 XSS 攻破，后端仍必须按 Audience、Tenant、Capability、Data Scope 和目标资源授权，不能依赖菜单隐藏或 Shell 路由保护。

每个管理功能在写前端代码前必须先完成“产品交互设计（UX）+ Product UI Art Direction”门禁，不能拿到字段和接口后直接开始堆页面。该门禁按具体业务功能执行，不允许只做一份全局 UI 规范后视为所有页面都已设计：

1. 先定义目标用户、权限角色、Job to Be Done、主任务、使用频率、风险等级、Source Owner、数据来源和成功判据，明确该页面究竟帮助用户完成什么决定或操作；
2. 必须联网调研同类企业产品、官方产品文档、成熟 Design System 和可访问性规范，优先研究与当前功能直接相关的实现，例如成员与角色管理、模型路由、Secret Grant、预算/账本、策略审查、告警诊断；每项功能记录至少 `2` 个有实际借鉴价值的来源、访问日期、可借鉴点和不适用点，禁止只贴截图、只搜视觉风格或无依据照抄竞品；
3. 在 Owner 仓库提交 `docs/ui-design/<feature>.md`，内容至少包含信息架构、入口/出口、主流程、危险/撤销流程、页面层级、数据与权限边界、低保真线框、组件选择、桌面/窄屏行为、文案和三语言长度风险；
4. 为页面建立交互状态矩阵，覆盖首次进入、加载、Skeleton、空态、部分数据、成功、字段错误、服务错误、无权限、跨 Tenant 拒绝、并发冲突、过期、重试、离线/超时和危险操作；不能只设计 Happy Path；
5. 先评审线框和交互原型，再进入视觉稿与实现。评审必须确认主任务是否最短、信息层级是否合理、操作是否可发现、是否出现纵向堆砌、Dialog/Drawer/AlertDialog 职责是否正确、键盘/Focus/Screen Reader 是否可用，以及敏感值是否被最小披露；
6. 设计结论必须收敛进 Praxis Design Contract 和 Owner 组件，不允许为了模仿某个产品而引入第二套导航、颜色、间距、Overlay 或交互语言。调研是为了证明选择，不是复制产品外观。

当前调研基线（实现具体业务功能时仍需继续检索，不得只引用这份清单）：

- [GOV.UK：Develop a component or pattern](https://design-system.service.gov.uk/community/develop-a-component-or-pattern/)：先寻找现有实现和研究证据，再设计具体方案、做真实原型和可访问性验证；
- [Carbon：Data table guidelines](https://www.carbondesignsystem.com/building-blocks/core/components/data-table/guidelines)：把 Toolbar、Search/Filter、Selection、Batch Action、Row Action、Loading 和 Pagination 作为完整表格工作流设计；
- [W3C WAI-ARIA：Dialog (Modal) Pattern](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/)：Dialog 必须处理初始焦点、焦点圈定、Escape、可访问名称以及关闭后的合理焦点恢复；
- [Atlassian：Drawer usage](https://atlassian.design/components/drawer/usage/)：Drawer 只承载保持当前上下文的次级任务，不能在用户必须同时参考背景内容时错误地阻断背景；
- [GOV.UK：Recover from validation errors](https://design-system.service.gov.uk/patterns/validation/)：提交失败保留输入，在字段旁和汇总区给出可行动错误，并把焦点移动到错误上下文。

Praxis 管理前端的视觉方向以用户提供的 Enterprise Console 参考图和 `praxis-console/frontend/DESIGN.md` 为共同依据，承诺“安静、精确、可信的企业工作台”：

- 桌面左侧导航宽度限定在 `220–240px`，基准 `236px`，支持折叠并按稳定业务模块分组；选中态使用低饱和背景、文字和图标共同表达，不把导航、Tab、筛选、Badge 和操作按钮做成同一种胶囊。
- 顶部导航高度限定在 `48–56px`，基准 `56px`，承载 Breadcrumb/当前模块上下文、全局搜索、组织切换和个人中心；不在顶栏堆放 Source Owner 业务操作。
- 内容区使用白色或极浅灰 Canvas、清晰网格和 `24–28px` 桌面内容留白；普通工作面优先通过对齐、间距和分隔线分组，独立指标/图表/表格面板允许细边框和小圆角，禁止重阴影、卡片套卡片和全页等权卡片墙。
- 数据卡片仅用于需要独立比较的指标，使用细边框、无重阴影、Tabular Figures 和明确单位/趋势；状态同时使用文字或图标，不以绿/橙/红颜色单独传达结果。
- 数据表使用 Shadcn/Radix 行为原语、TanStack Table 状态模型和紧凑密度，必须支持服务端筛选、排序、分页和用户列显示选择；不得在浏览器聚合原始分页数据伪造总量。
- 每个管理路由只能有一个主工作面，禁止把“概览卡片、管理说明、列表、详情、创建/编辑表单”从上到下依次平铺成超长页面。优先使用 `Page Header + Toolbar/Filter + Table/List + Right Drawer`，次级视图使用语义明确的 Tab、分栏或同一工作面的可切换区域，而不是继续向下追加板块。
- 所有“新增”表单必须从当前列表/工作面打开可访问的 Dialog 弹框，不创建内联新增表单，也不跳转独立新增页；复杂新增流程仍在同一 Dialog 内使用分步表单。提交成功后关闭弹框、更新列表并定位/高亮新记录，失败时保留输入和字段错误。
- 记录详情和常规编辑优先使用右侧 Sheet/Drawer，减少无意义页面跳转；危险或不可逆确认使用 AlertDialog。普通 Dialog、详情 Drawer 和危险 AlertDialog 职责不得混用，Overlay 必须锁定/恢复焦点、支持 Escape、窄屏不溢出。
- 主题以黑白灰为主、Praxis 品牌色为主操作/链接/选中/焦点辅助；成功、警告、危险使用语义绿/橙/红，信息态使用独立 Information 色。品牌色和状态色不得用作大面积装饰背景。
- 前端基线为 React + TypeScript + Tailwind CSS + themed Shadcn UI/Radix；集合页面使用 TanStack Table，真实分析/趋势页面使用 ECharts。只在有表格/图表需求的 Owner 模块安装相应依赖，禁止 Console 重新实现 Owner 数据表或图表业务。

国际化全部在前端完成。Shell 与每个 Source Owner 前端模块分别维护类型化 Locale 资源，首批语言固定为简体中文 `zh-CN`、英文 `en-US`、日文 `ja-JP`，每种语言一个独立文件，例如 `locales/zh-CN.ts`、`locales/en-US.ts`、`locales/ja-JP.ts`。Shell 只翻译壳、登录、全局搜索、组织切换和通用错误边界；模块翻译自己的导航、页面、字段、状态、表单、空态和错误码映射。禁止把所有服务文案收回 Console，也禁止由后端根据 Locale 返回已翻译业务消息。

Shell 从用户显式选择、已保存前端偏好和浏览器 Locale 中按优先级解析当前语言，并通过只读 Module Host Contract 注入 Locale；模块不得自行选择不同语言。未知 Locale 回退到 `en-US`，但缺失翻译 Key、三语言 Key 集不一致、硬编码可见业务文案或资源文件跨 Owner 引用必须在类型检查/测试阶段失败。日期、时间、数字、百分比和货币由前端使用 `Intl.DateTimeFormat`、`Intl.NumberFormat` 和用户时区格式化；后端继续传输 Unix 毫秒、数值、币种代码和稳定错误码。中英日长标签、混合脚本、CJK 换行、表格列宽、Drawer 宽度、搜索和排序都必须进入视觉与交互验收。

### 2.10 全服务监控体系和 `praxis-monitoring`

Praxis 的监控目标不是通用“接入 Prometheus/OTel”，而是复用并保持以下已冻结目标的产品不变量：

- `../domainry-plane/DOMAINRY_MONITORING_TODO.md`
- `../domainry-monitoring/README.md`
- `../domainry-monitoring/docs/runtime-observability-slo.md`
- `../verdent-private/ENTERPRISE_OBSERVABILITY_HA_TODO.md` 中已经验证的企业可观测闭环

`praxis-monitoring` 首页必须让运维人员直接回答：

1. 现在到底哪里有问题；
2. 每项容量上限、当前使用量和剩余量是多少；
3. 按当前增长/消耗速度还能撑多久，当前积压多久能排空；
4. 哪个告警正在触发，根本原因和业务影响是什么；
5. 如何从指标跳到准确 Trace，再跳到同一链路日志和 Owner 权威详情；
6. 修复或恢复后，系统是否已经重新收敛。

目标闭环必须是：

```text
发现异常
  → Capacity / Queue / Dependency / SLO / Alert 先给确定性结论
  → Metrics → Trace → Logs 精确下钻
  → 查询 Source Owner 的权威 Snapshot 和业务状态
  → 经 Identity 权限和审批调用 Owner Control Port
  → Owner 执行暂停 / 恢复 / 重试 / 重放 / 对账等实际写操作
  → Monitor 验证告警 resolved、队列收敛和业务状态恢复
  → 保存告警、操作 Audit 和故障证据
```

监控分成两层，不能混成一个自制日志数据库：

1. 每个 Source Owner 负责自己的业务事实、标准健康、Metrics、Trace、结构化 Log、安全事件和强类型 Monitoring Provider。
2. `praxis-monitoring` 负责目标发现、周期采集、容量归一化、确定性根因诊断、SLO/告警、Tenant 可见投影、Incident、维护窗口、受权恢复控制、恢复验证、Trace/Log Deep Link 和 Notification/Audit 集成。
3. Prometheus Pull Metrics，OTLP Collector 接收 Trace，Alloy/Collector 采集 JSON Logs，Alertmanager 管理告警，Tempo/Loki 保存 Trace/Log，Grafana 提供专家查询；Monitor 不重复实现这些后端。

所有 Source Owner 必须发布版本化的强类型 Observation，而不是 `map[string]any`：

```text
ObservationEnvelope
  contract_version / observed_at / freshness_deadline
  deployment_id / service_name / service_version / topology
  status
  capacities[]
  queues[]
  dependencies[]
  slo_inputs[]
  controls[]
  collection_errors[]
```

每个值必须显式区分 `known`、`unknown`、`stale` 和 `not_configured`，并记录 Owner 的真实 `observed_at` 与稳定 `source`。缺测、采集失败、未配置或过期绝不能转换成 `0`、健康或绿色。

容量是一等产品模型，至少包含 Limit、Current、Headroom、Unit、Threshold、Source、ObservedAt、Rate、ProjectedExhaustionAt；Queue 至少包含 Depth、OldestAge、ArrivalRate、CompletionRate、ProjectedDrainAt 和 Worker Capacity。没有权威上限时必须返回 `unknown/not_configured`，禁止根据当前使用量伪造容量上限。

每个服务必须实现：

- `/live` 只表示进程存活；`/ready` 检查必要本地依赖但不泄漏 DSN、主机名、Token、Secret ID 或内部错误栈。
- `/metrics` 只在管理网络或 mTLS Service Principal 下开放，不暴露到用户 Runtime 网络或公网。
- W3C `traceparent`/`tracestate` 传播；在公网、Runtime 和 Provider 边界重新校验/生成 Trace Context，禁止从 Baggage 读取 Tenant/User/Capability 作为授权事实。
- 统一结构化日志字段：`service`、`version`、`environment`、`request_id`、`trace_id`、`span_id`、`result`、稳定错误码；Tenant/Runtime/Workspace 等只使用脱敏不透明 ID，并按数据保留策略控制。
- RED/USE 指标：请求 Rate/Error/Duration，Queue/Outbox Lag，Worker/Connection/Runtime 资源利用率，以及每个 Source Owner 的少量领域健康指标。
- Metrics Label 必须是有界集合；禁止把 Tenant、User、Session、Run、Workspace、Prompt、URL、错误正文作为高基数 Label。需要定位时使用 Trace ID/Exemplar 和受授权日志查询。
- OpenTelemetry SDK/Exporter 必须有有界 Queue、Batch、超时和丢弃策略；Collector 或 Monitoring 停机不能阻塞模型调用、Runtime Run、结算事务或 Control 调度。

Trace 合同必须与现有监控目标一致：有效 `traceparent` 是跨进程父子关系的唯一权威；`request_id` 只是单服务检索键，不生成或替代 Trace ID；`run_id`、`invocation_id`、`event_id` 等是持久业务执行身份，不替代 Trace 或幂等键。所有 Durable Queue/Outbox 必须保存最小 Trace Context，在 Consumer Span 中继续链路并记录 attempt、queue wait 和稳定 Owner Execution ID。

Tempo 是 Trace 权威存储，Grafana 是 Trace 列表、Span Tree、Waterfall、Span Inspector、Service Graph、Exemplar 和 Trace-to-Logs 的权威界面。`praxis-monitoring` 只生成服务端约束的 Grafana Deep Link 和少量失败/慢 Trace 摘要，不重复开发 Trace Explorer，也不 iframe 嵌入 Grafana；浏览器不能提交任意 PromQL、TraceQL、LogQL 或 Datasource UID。

确定性诊断永远先于 AI。可选 AI 诊断只能消费经过 Allowlist 的强类型 `monitoring.diagnosis.evidence.v1`，不能接收 Alert Annotation、原始日志、Prompt、代码、工具结果、业务 Payload、Credential 或浏览器自由文本；结果必须标记为推断、严格解码、有界缓存，失败时不得覆盖确定性结论。

所有遥测默认禁止出现：Authorization/Cookie、Access/Refresh/Service/Runtime Token、Secret Value、Credential Reference、Provider 请求/响应正文、Prompt、代码、Diff、文件内容、工具参数/输出、完整 URL Query、用户邮箱和外部账号。允许记录稳定错误码、长度、数量、Digest、受限枚举和脱敏对象 ID。日志/Trace 采样前后都必须执行字段 Allowlist 与 Secret Scanner；不能用“后端会脱敏”替代服务端最小化采集。

遥测写入凭据是仅写、Audience 绑定的 Service Principal，按服务和环境隔离；用户 Runtime 不持有 Collector、Metrics、Log 或 Trace Backend Credential。`praxis-monitoring` 的查询 API 从 Human Principal 派生 Tenant/Data Scope，普通租户不能查询其他租户的 Trace/Log，平台运维跨租户查询使用独立能力并写 Audit。

`praxis-monitoring` 必须监控自身：Prometheus Target/Scrape、Rule Load、Alertmanager Notification、Collector Receive/Drop/Queue、Tempo/Loki/Prometheus Read/Write、Grafana Datasource 和 Typed Snapshot Freshness 都必须有 Dashboard、Alert、Runbook、Firing/Resolved 验收。任一后端不可用时业务继续运行，Monitor 明确显示对应信号 `unknown/unavailable`，恢复后验证同一实例重新收敛，不能为了验收启动临时第二套服务或假端口。

### 2.11 管理端提交接口统一安全链

本节只覆盖浏览器管理模块调用的管理端写接口：`POST`、`PUT`、`PATCH`、`DELETE` 和具有写语义的 Action `POST`。Runtime 数据面、Model Provider 转发、Prompt、代码、Diff、工具输入输出、Relay 密文和内部 Service API 不经过所谓“XSS 清洗”；这些数据可能合法包含 `<script>`、HTML、JSX 或攻击样例，通用删标签/转义会破坏 Coding 事实且仍不能提供上下文正确的 XSS 防护。

是否纳入这条安全链以“由管理端页面提交并改变 Source Owner 业务状态”为判定依据，而不是以 HTTP Method 判定：内部 Service、Runtime、Provider 或 Relay 的 `POST` 不属于管理端提交；管理页面触发的发布、停用、轮换、授权、调整、确认等 Action 即使使用自定义路由，也必须纳入。

每个 HTTP 端点必须先声明类型：

```text
health
ops
browser_management_read
browser_management_mutation
internal_service
runtime_data_plane
provider_data_plane
relay_ciphertext
```

只有 `browser_management_*` 启用浏览器 CORS；只有 `browser_management_mutation` 启用 CSRF 和管理字段内容策略。其他类型使用自己的 Audience/Principal/网络边界，禁止为了“统一”开放跨域。

管理端 Mutation 的固定安全顺序：

```text
Request ID / Trace Context
  → Host / Scheme / Forwarded Header 信任边界
  → Security Response Headers
  → Exact-Origin CORS / Preflight
  → Method / Content-Type / Body Size / Strict JSON
  → Human Principal Authentication
  → CSRF（Cookie Session 路径）
  → Exact Capability / Assurance Entry Guard
  → Principal Tenant 与请求目标绑定
  → Typed DTO + Management Content Policy
  → Rate Limit / Idempotency / Audit Intent
  → Handler Transaction 内 Data Scope、Owner、状态和并发校验
```

权限中间件只负责入口事实：验证 Identity Signature、Issuer、Audience、Expiry、Authorization Revision、Principal Type、精确 Capability 和必要 Assurance，并把不可变 Principal 放进 Context。禁止按 Role Name、前端菜单、请求体 `tenant_id` 或 Header 自报权限。目标记录是否在 Data Scope、是否属于当前 Tenant/Owner、状态转换是否合法，仍由 Source Owner Handler 在事务内校验；有中间件不代表可以删除领域授权。

CORS 使用每服务、每环境的精确 Console Origin Allowlist：

- 必须匹配完整 `scheme://host:port`，拒绝 `*`、`null`、Origin 反射、Host 后缀匹配和正则误匹配。
- `Access-Control-Allow-Credentials` 只允许与精确 Origin 一起使用；始终返回 `Vary: Origin`。
- Allowed Method/Header 必须从实际管理路由生成，不使用 `Any`；暴露 Header 也使用 Allowlist。
- 带 Origin 的管理写请求如果不在 Allowlist，服务端直接拒绝，不能只依赖浏览器不让 JavaScript 读取响应。
- Internal/Runtime/Provider/Relay/Ops 接口不发布 CORS Header；Relay 的浏览器接入若确有需求，使用 Control 签发的精确 Origin Ticket Contract，不能全局 `Any`。

CORS 不是 CSRF 防护。使用 HttpOnly Cookie Session 的管理写请求必须同时校验可信 `Origin`，必要时校验 `Referer`，并验证与 Session/Tenant 绑定的不可预测 CSRF Token；Cookie 使用 `Secure`、`HttpOnly`、合适的 `SameSite`、窄 Domain/Path。切换 Tenant、刷新 Session 或提升 Assurance 后轮换 CSRF Token。仅使用 `Authorization: Bearer` 且 Token 不自动随跨站请求发送的路径仍必须执行 Exact-Origin CORS，Token 不进 LocalStorage、URL 或错误响应。

XSS 防护分成管理字段内容策略和输出上下文防护：

| 字段类型 | 管理提交策略 | 展示策略 |
| --- | --- | --- |
| `OpaqueID/Enum` | 严格格式与允许值 | 纯文本 |
| `PlainText` | Unicode/长度/控制字符校验；不允许 HTML Markup 的字段遇到标签直接拒绝，不做静默改写 | 框架默认文本转义 |
| `URL` | 结构化解析；默认只允许 HTTPS 和明确本地开发 HTTP；拒绝 `javascript:`、危险 `data:`、用户信息和非批准 Origin | 安全 Link 组件，固定 `rel`/Target 策略 |
| `Markdown/RichText` | 仅在真实产品需求存在时，用成熟 Parser + Allowlist Sanitizer；保存原文与安全渲染版本的边界必须明确 | 禁止直接 `innerHTML`，只渲染 Sanitized AST/HTML |
| `Code/Template/Query` | 不做 XSS 清洗；按领域语法、大小和权限校验 | Code Viewer/Text Node，绝不作为 HTML 执行 |
| `Secret` | 作为不透明敏感值处理，不做内容回显或日志记录 | 永不展示原值 |

逐服务适用范围：

| 服务 | 必须接入的管理提交 | 明确不适用的路径 |
| --- | --- | --- |
| `praxis-identity` | Organization、Membership、Role、Service Account、SSO、Access Policy、Device、账号安全 | Token/JWKS 的只读协议端点按 Identity 专用合同 |
| `praxis-control` | Repository Binding、Environment/Blueprint、Workspace 生命周期、Node/Runtime 管理动作 | Node Heartbeat、Driver 命令、Runtime Connection Ticket 使用 Service/Runtime Principal |
| `praxis-llm-gateway` | Model Connection、Route、Catalog、Policy、发布/停用 | Provider Data Plane 无 CORS、不做 XSS 清洗 |
| `praxis-secret` | Secret Metadata、Owner/Grant、Rotate/Revoke 管理动作 | Lease/Redeem/Broker Use 使用 Service/Runtime Principal；Secret Value 不走内容清洗 |
| `praxis-llm-usage` | Budget、Account Adjustment、Policy 管理动作 | Gateway Admit/Settle/Fail 使用 Service Principal，无 CORS |
| `praxis-llm-guard` | Policy、Detector/Classifier Release、Finding Review、Feedback 管理动作 | Message/Context Admission 使用 Service/Runtime 合同，无浏览器 CORS |
| `praxis-monitoring` | Alert Ack、Note、Maintenance Window、受权 Recovery Control | Metrics/Snapshot/Collector/Backend 查询使用 Ops/Service Principal |
| `praxis-console` | 只保留 Shell 自身设置；业务管理提交全部下沉 | 不再提供 Source Owner BFF |
| `praxis-node` / `praxis-relay` | 无 Human 管理提交，标记 Not Applicable | Node/Control/Relay 协议使用签名 Ticket/Service Principal，默认无 CORS |
| `praxis-code` Runtime | 无 Enterprise 管理提交 | Session/Run/Approval 是 Coding Runtime 数据面，使用 Runtime/Client 合同而非管理 XSS 策略 |

禁止用正则替换 `<script>`、统一 HTML Escape 请求 JSON、黑名单事件属性或浏览器 `X-XSS-Protection` 冒充 XSS 防护。API 只返回正确 `application/json`，错误响应使用稳定错误码且不反射原始输入。Console/Module 静态页面由 Edge 设置严格 CSP（含 `script-src`、`object-src 'none'`、`base-uri 'none'`、`frame-ancestors`）、Trusted Types 可行时启用；API 返回 `nosniff`、`no-store`、`Referrer-Policy` 和适用的 `Permissions-Policy`，HSTS 由 TLS Edge 统一负责。

共享实现采用“统一合同 + 语言原生包 + 逐服务声明”，不能复制粘贴一份可漂移的中间件：Go 服务使用发布版 Identity HTTP Middleware 和 Management HTTP Security Package；Rust/Axum 服务使用等价发布 Crate。两种实现跑同一组语言无关 Conformance Fixtures，覆盖 Header、CORS、CSRF、权限、Tenant 绑定和管理字段策略。每条管理写路由必须显式声明 Permission Key、Audience、Allowed Origin Policy、Body Limit、DTO Policy、Idempotency 和 Audit Event；缺声明时路由注册失败。

## 3. 当前代码中的不合理点

### ARCH-001 Runtime Bootstrap 被 Enterprise 能力绑死

当前证据：

- `crates/goose/src/runtime.rs` 已不再启动 Guard、Usage 和 Code Event 客户端；Runtime 启动只解构 `version + access_secret + runtime_id + runtime_owner_key + identity`，源码中不存在 Model Secret、Git Credential、Provider Upstream、Pricing、Usage Token 或 Enterprise Service Token 的 Bootstrap 解码路径。
- `../praxis-node` 已删除 Guard、Usage、Secret 和 Code Event/Notification 的业务客户端与长期凭据，只保留 Runtime 生命周期和非敏感启动信息；Node 不接收 Workspace Policy，不按 Provider 名称解析 Credential JSON，也不组装 Secret Lease/Redeem、Model Secret 或 Usage Grant。
- `../praxis-node` 的 macOS/Linux/Windows 安装器此前仍复制 Guard Token、Conversation Context Public Key、Code Event Credential 和 Usage Token，并写入主程序已经不接受的旧 CLI 参数；这是“源码已断路、部署制品仍泄漏”的根因。当前三套安装路径已收敛为 HTTPS Control URL + Node Enrollment Key + 两份只读公钥 Bundle + 不可变 Broker 镜像 + 显式 Egress Host，不再接收企业数据面 Endpoint/Token。
- `../praxis-protocol` 正式 `v7.0.0`、`RUNTIME_BOOTSTRAP_VERSION=14` 已把 User Runtime 与 Workspace 物理拆开：`RuntimeBootstrap` 只保留 Runtime ID、不可解释的 Runtime Owner Key、短期 Runtime Access Secret 和一次性 Runtime Identity Bootstrap；Workspace/Coding Agent/非敏感 Model Route 改由 Runtime Ready 后的 `RuntimeWorkspacePolicy` 单独 Ensure。v7 进一步删除 Runtime Policy 和 Workspace DTO 中的任意 Clone URL，只允许下发不含 Credential/Secret/Upstream 的 `RuntimeRepositoryRoute{brokerOrigin, repositoryBindingId, bindingRevision, checkoutRevision, access}`。Guard、Conversation、Usage、Code Event、Model Secret、Git Credential、Provider Upstream 和旧 `RuntimeConversationContextClaims/Access` 均不存在，Strict DTO 拒绝未知字段。
- 2026-12-10 Control 已随仓库 Resolver 检查点切换到正式远程 `praxis-protocol go/v7 v7.0.0`；`praxis-code` 和 `praxis-node` 仍固定 v6，v7 的 Rust/Node 消费发布尚未原子收口。Stage A 只执行最小编译/生成门禁，未提前运行 Stage B 测试。因此 `CLEANUP-004/005/010/011` 的源码删除完成，但 Runtime Git Broker 接线与 Capability 正向验收仍分别由 `S0-003/005/006/019` 跟踪，不能把“协议已发布”误报为“私有仓库已可用”。

根本原因：没有先定义最小 Coding Runtime 契约，而是把每个 Enterprise 能力直接增加成必填 Bootstrap 字段。

目标：User Runtime 的最小启动只依赖 Runtime Identity、短期 Runtime Access 和 Owner Volume；Workspace、Coding Agent、Repository 与非敏感 Model Route 在 Runtime Ready 后通过独立强类型端口附加，Enterprise 能力通过外部适配端口组合。

### ARCH-002 Guard 深入 Runtime 启动和消息主链路

当前证据：

- Runtime 启动已不再连接 Guard；ACP Factory/Connection 和 Domainry HTTP 入口只依赖通用 `MessageAdmission` Trait，Coding 组合以 `message_admission: None` 直接执行，不创建假 Token 或 No-op Guard。
- Prompt/Steer 在 Agent Loop 之前转换成有界、规范化的 `CanonicalMessage`；启用适配器时 fail closed，未启用时走独立 Coding-only 路径。Managed Runtime 的 MCP、Provider、Model、Recipe 和 Live Voice 限制由 `GoosePlatform::DomainryRuntime` 决定，不再借用“Guard 是否存在”作为模式开关，移除 Guard 不会顺带解锁能力。
- 具体 `ConversationGuard`、Guard HTTP Client、Admission Token Verifier、Guard 专用 SQLite Admission/Context 表和 `commit_guarded_*` 事务已从 Goose Core 物理删除；`MessageAdmission` 端口不再接收 `SessionStorage`，只接收 Workspace/Session/Message/Run、Canonical Content、Digest、Use Kind 和不透明 Identity Context，返回 allow/reject，不得改写 Runtime 标识或持久化事实。
- ACP 与 Domainry HTTP 在可选 Admission 成功后统一进入 Runtime 自己的 `message_commands` 账本；启用 Adapter 时故障 fail closed，未启用时 Coding-only 正常运行。该段最初记录的外部 Guard Adapter、签名 Artifact、人工复核和 Context Admission 缺口现已由下方 2026-12-09 实施记录补齐；Runtime 仍只依赖通用 Message Admission Port 与离线验签包，没有重新把 Guard Client 或业务表放回 Agent Loop。

根本原因：Guard 被实现成 Coding Runtime 的具体依赖，而不是 Enterprise Admission 能力。

目标：Runtime 只认识通用 Admission 结果或稳定 Admission Port；Coding 开发组合不注入 Guard，Enterprise 明确启用 Guard 后必须 fail closed。

### ARCH-003 Usage Reservation 和费用计算进入 Provider 调用链

当前证据：

- `crates/goose/src/runtime_usage.rs` 已物理删除，Provider 调用链不再创建 Reservation、Commit/Release 或计算 `cost_micros`；Provider 没返回 Usage 时也不会由 Runtime 伪造零 Token 企业结算。
- Goose 仅继续发布 Provider 原始 `ProviderUsage` 和 Session 本地 Usage 事实；Run 路径已不再读取模型价格或估算调用费用，只有 Provider 响应明确携带的 `provider_reported` Cost 会作为原始事实透传。这些数据不能作为权威账单。可信 Gateway Meter、Settlement Outbox 与 Usage Source Owner 的端到端接线仍未完成。

根本原因：Runtime 同时承担执行、计量、定价和预算状态机。

目标语义：

```text
Native Model Adapter 调用 praxis-llm-gateway
  → praxis-llm-usage Admit：只检查已经结算的余额
  → 当前未超额：允许本次调用
  → Gateway 服务端取得 Secret 并调用 Provider
  → Gateway Meter 产生可信 Invocation Evidence
  → Gateway Settlement Outbox
  → praxis-llm-usage Settle/Fail
  → 超额后从下一次 Admit 开始拒绝
```

External Coding Agent 不伪装成 Native Model Gateway。只有外部 Provider 能返回可验证 Usage Receipt 时，Enterprise Adapter 才执行强结算；否则只能记录不可信/建议性 Usage，不能把 Agent 或 Runtime 自报 Token 当成权威扣费证据。

### ARCH-004 Route 和 Pricing 证据在启动传递中丢失

当前证据：

- `../praxis-control/src/model.rs` 获得 `route_revision`、Model ID、Provider、价格和 Secret Reference。
- `../praxis-node/src/source.rs` 已拒绝 Model Credential Reference，且只构造 Provider、Model 和固定空 Secret Map；它仍把启动策略中的两项价格和输出上限组装进旧 `RuntimeUsageBootstrap`。
- 当前远端 v2.8 `RuntimeUsageBootstrap` 没有 Route、Connection 或 Pricing Revision，可信调用证据仍无法从 Runtime 启动合同恢复。

根本原因：启动协议只考虑“让 Provider 能运行”，没有考虑“让历史调用可审计和可结算”。

目标：Native Model 的 Route Decision、Connection Revision、Pricing Revision 和可信 Usage Source 全部在 Gateway 冻结，不再通过 Runtime Bootstrap 传递；External Agent 使用独立调用和证据合同。

### ARCH-005 External Coding Agent Provider 与 Model Provider 混在一起

当前证据：

- Bootstrap 同时包含 `coding_agent.provider` 和 `model.provider`。
- Runtime 把 `coding_agent.provider` 设置为 Goose `active_provider`，同时向它写入 Model Route 的模型和 Secret。
- Codex ACP 又特殊处理为 ChatGPT 登录并禁止 Model Secret。

根本原因：外部 Coding Agent 自己拥有模型循环，而 Goose 原生模型 Provider 是另一种执行模式；当前用条件分支把两者硬拼在一个配置模型中。

目标：显式区分：

```text
ExternalAgentRoute
  provider / version / mode / authentication_method

NativeModelRoute
  gateway_route_key / model_capabilities / invocation_protocol
```

Provider Connection、上游地址、Pricing Snapshot 和 Credential Reference 只能存在于 `praxis-llm-gateway` 内部。禁止为 External Agent 虚构 Model Secret，也禁止把 Agent 登录材料当作模型 API Key。

### ARCH-006 Node 复制了 Source Owner 业务规则

当前证据：

- `../praxis-node/src/source.rs` 已删除 Provider Credential JSON 解析、Codex Secret 特判和 Secret Lease/Redeem，但仍由 Node 决定 Usage Grant TTL、接受请求中的 Usage Scope，并把价格字段组装进 Runtime。
- Node 仍持有 Guard、Usage 和 Code Event/Notification 的长期服务凭据，并在启动阶段组装这些 Enterprise 能力。

根本原因：Node 从宿主机基础设施边界扩张成了 Enterprise 集成中心。

目标：Node 只消费类型化、已决策的启动能力；租约、Scope、定价和策略规则由对应 Source Owner 或 Enterprise Adapter 决定。

### ARCH-007 Runtime 直接向 Console 发布事件

当前证据：

- `CodeEventClient`、Runtime 直连 Console 的配置、专用投影 Outbox 和 Bootstrap 凭据已从 `praxis-code`/`praxis-node` 删除；Runtime 只保留本地 `workspace_events` 事实。
- Enterprise Event Adapter、Audit/Notification/Monitoring 投影 Outbox 尚未实现，因此当前状态是安全解耦但企业投影功能未恢复，不能把“删除直连”误写成 E5 已完成。

根本原因：运行事实的产生和企业通知投影没有分开。

目标：Runtime 在本地事务内写 Event Log/Outbox；Enterprise Adapter 消费事件后调用 Console、Notification、Audit 和 Monitoring。

### ARCH-008 Console 承担了 Code 页面和 BFF

当前证据：

- `../praxis-console/frontend/src/EnterpriseShell.tsx` 直接渲染 Repository、Blueprint、Environment 和 Session 页面。
- `../praxis-console/frontend/src/project-client.ts` 理解 Code DTO。
- `../praxis-console/backend/internal/httpapi/router.go` 提供 `/api/code/*` BFF。
- Control 只接受 Console 签发的自定义 HMAC 上下文。

根本原因：Console 被实现成企业后台单体，而不是前端模块壳。

目标：Code 管理前端由 Code Source Owner 发布；Console 根据 Identity 权限加载模块。Code API 自己验证 Identity Token、Capability 和 Data Scope。

### ARCH-009 当前把 Workspace 错当成容器分配单位

当前证据：

- `../praxis-node/src/state.rs` 的 `runtimes.workspace_id` 是 `UNIQUE`，直接固定一 Workspace 一 Runtime。
- `../praxis-node/src/docker.rs` 用 Workspace ID 创建独立 Volume，并把它唯一挂载到 `/workspace`。
- `crates/goose/src/runtime.rs` 从环境变量读取唯一 `PRAXIS_WORKSPACE_ID`，并拒绝其他 Workspace 的 Conversation。

根本原因：Runtime、持久化卷和 Workspace 三种不同生命周期被折叠成了同一个对象。结果是用户切换项目就要重复创建容器、重复登录 Coding Agent、重复准备缓存，也无法自然复用用户级运行环境。

目标：容器分配以用户执行主体为键；Runtime 同时承载该用户的多个 Workspace。每个 Session/Run 仍必须绑定唯一 Workspace，并将 `/workspaces/{workspace_id}` 作为默认工作目录和事实归属；默认强安全边界是用户之间，不虚构同一容器、相同 UID 下的 Workspace 文件隔离。

### ARCH-010 用户 Runtime 与平台服务处于同一凭据边界

当前证据：

- `../praxis-node/src/docker.rs` 已使用非 root、`cap-drop ALL`、`no-new-privileges`、只读根文件系统并删除显式 `host.docker.internal:host-gateway`；Workspace Ownership/Snapshot 临时 Helper 已固定 `--network none` 和资源上限。主 Runtime 已改为按 Runtime 唯一的 user-defined bridge 并对网络拓扑 fail closed，但为维持当前 TCP 入口仍保留默认出站；Egress Broker、Metadata/管理网段阻断和可信 Tenant/User 绑定仍未完成。
- 消费端当前锁定的 v2.8 类型仍声明 Guard、Usage、Code Event、Model Secret 和 Git Credential 字段，但 `praxis-code`/`praxis-node` 已不再安装对应客户端或交付这些值，Runtime 还会显式拒绝非空 Model/Git Credential；已发布的 `praxis-protocol` v3.0.0/v14 已从结构上删除这些字段，并把 Workspace 改为 User Runtime Ready 后单独附加。
- 协议制品已发布，但消费端切换尚未完成，因此不能把“运行时拒绝”误当成最终结构性保证；切换完成前，低信任 Runtime 的安全性仍依赖拒绝校验持续存在。
- 当前仓库尚无 Kubernetes Runtime Driver 和 Runtime Pod 安全模板，因此 ServiceAccount、云 Workload Identity、Metadata 阻断、NetworkPolicy 和 RuntimeClass 都没有形成可验证实现。

根本原因：把“只有 Node 能交付 Bootstrap”等同于“交付后的 Runtime 仍然可信”。实际上 Coding Agent 可以执行任意代码，平台凭据只要进入 Runtime，就应视为可能被读取和外带；0600、一次性临时文件和日志脱敏不能建立跨用户安全边界。

目标：Runtime 只有平台签发的低权限 Runtime Principal。所有平台服务凭据留在 Enterprise Adapter/Broker；Broker 从可信身份推导 Tenant/User，不接受 Runtime 自报归属，并且只代理或签发用户级、单资源、单用途、短期授权。

### ARCH-011 Secret 旧实现只有租户隔离，没有用户所有权隔离（核心边界已修复）

当前证据：

- 旧 `sdk`、静态 Caller Registry、通用 Service、`/v1/secret-leases` 和 Node Redeem 路径已物理删除，不存在兼容入口。
- 新领域模型显式区分 `OwnerUser` 与 `OwnerTenant`；任何管理动作都先要求 `owner.tenant_id == principal.tenant_id`，User-private 还要求同一 Human User，Tenant-owned 只允许当前租户的精确 Tenant Capability。
- Human 管理 API 不接受 Body/Query 自报 Tenant/User；List SQL 同时强制 `tenant_id + owner_tenant_id + owner_type + owner_user_id`，Metadata/Rotate/Revoke/Grant/Use 在 Handler 和 Binding 两层再次校验 Scope。
- Runtime Principal 不能 List/Get/Create/Rotate/Revoke/Grant/Use。Native Model 只有 `praxis-llm-gateway` Service Principal 能按精确 Tenant、Owner、Secret Version、Route/Connection Revision、Purpose 和 Authorization Revision 的 Use Grant 在服务端取值。
- SQLite、PostgreSQL、MySQL 和 TiDB 的真实合同测试已覆盖跨 Tenant/User 的 List/Get/Use/Rotate/Revoke 拒绝；`E1-018/019/027/028/030` 已完成。

根本原因：旧信任模型把“已登记服务调用者可以替某个租户操作 Secret”误当成资源授权，缺少 User/Tenant Owner 和精确 Grant。单纯把存储后端换成 AWS Secrets Manager 不会自动补齐业务所有权；这一缺陷现在已经由 Praxis Owner/Grant 模型修复。

剩余目标：完成 Gateway 正式 Praxis Service Identity 与 Binary 接线。可选 AWS Backend 只作为第二道基础设施隔离：业务授权仍由 Praxis Owner/Grant 决定，Runtime 永不进入 Secret Lease/Use 决策点；AWS Provision Session 与完整 ARN Value Session 必须分离，且不存在跨 Tenant 共享或 fallback。

### ARCH-012 Secret 依赖方向与可信边界相反

当前证据：

- `../praxis-node` 已删除 Secret Endpoint、长期 Secret Token、Caller ID、Lease/Redeem Client 和 Provider/Git Credential 解析；收到 Model Credential Reference 时在任何 Usage 调用前 fail closed，私有仓库首次 Clone 需要 Credential 时同样拒绝。
- Node 与 Runtime 已通过正式 Git Revision 包依赖消费 `praxis-protocol v9.0.1`；Bootstrap Version 14 继续物理排除 Model Secret、Git Credential、Usage Grant、Workspace Policy 和任意 Clone URL；Workspace Ready 后只接收独立的 `RuntimeWorkspacePolicy` 与不含上游地址/凭据的 `RuntimeRepositoryRoute`，没有 path/replace、`go.work`、vendor 或兼容字段。v8.0.1 引入的 `lastActivityAt` 仍是 Rust/TypeScript/Go 三端必填的正数 Unix 毫秒事实；v9 在此基础上增加与 Runtime/Node/Fencing/对象/用途/TTL 精确绑定的一次性 Artifact Upload Capability，Go 解码继续拒绝缺字段、未知字段和非法时间。
- `../praxis-control` 已有 Repository Connection/Binding 管理写入口、Workspace 绑定创建校验和内部 Resolver；`../praxis-code` 已通过 v9 正式依赖消费由 v7 引入的受限 Repository Route，并为每个 Workspace 启动随机 Loopback Git Smart HTTP 代理，`git` 只能看到本地固定 URL。代理逐请求取得 `praxis-git-broker/git_repository.proxy` DPoP Token，Broker 才在服务端瞬时注入当前 Connection Credential。Deploy 已装配 Compose/Helm Broker、Edge、NetworkPolicy、Workload Identity、镜像/SBOM/Upgrade/Offline 清单；生产 Source Owner 调用只经 HTTPS Edge，Pod 直连旁路已关闭。
- `../praxis-secret` 已删除旧 Lease/Redeem 路由和 SDK，并通过发布包接入 Human 管理面与 Service Use 面；Console 的旧 Secret BFF、页面和 DTO 已删除，Secret 自有前端模块、同端口不可变制品和签名 Catalog 合同已经完成。Secret Use Profile 现在是封闭映射：`native_model_provider` 只能由 `praxis-llm-gateway` 使用，`git_repository` 只能由 `praxis-git-broker` 使用；Git 用密还会独立向 Control 复核 Tenant/User/Runtime/Workspace/Binding Revision/Connection Revision/Secret/Grant，不能由调用方自报 Application 或 Tenant。

根本原因：Secret 被同时当作企业管理资源、模型启动参数和 Git 启动参数，导致 Node 成为通用 Credential Broker，并把低信任 Runtime 纳入明文凭据边界。

目标：`praxis-secret` 只服务 Praxis 企业编码基础设施，不成为 Domainry 框架通用依赖。Native Model Secret 只能由 `praxis-llm-gateway` 服务端使用；Git Credential 走独立的 Git Broker/短期授权；Node 不再持有 Secret Service Token，Runtime 不再接收模型 Secret。Console 只管理脱敏元数据和 Grant。

### ARCH-013 仓库目录已改成 Praxis，但公开命名空间仍是 Domainry

当前证据：

- `praxis-node`、`praxis-control`、`praxis-protocol`、`praxis-relay` 的 Cargo package 和 CLI 已改为 Praxis；`praxis-protocol v3.0.0` 已正式发布，Control/Node/Code 仍固定消费旧 `domainry-code-protocol v2.8.0`，必须改用正式 v3 包依赖，不能用 path/replace 假切换。
- `praxis-secret`、`praxis-llm-gateway`、`praxis-llm-usage`、`praxis-console` 的 Go Module、自有 Binary/Container 入口已经统一为 `github.com/domainry/praxis-*`/`praxis-*`，不再把已经完成的自有坐标收口误记为待办。
- 当前未完成的是跨服务合同与部署身份：Console 已删除 Guard/Model/Secret 旧 BFF、页面、DTO、静态 Token 文件、自有 Action 定义以及最后的 Control HMAC/服务消息代理，但 Identity/Monitoring 等页面尚未全部下沉，且仍有多项其他 `DOMAINRY_*` 配置；Compose/Helm 也仍有旧静态 Caller 挂载、配置和资源名。协议消费者现已锁定正式 `praxis-protocol v4` Source Revision，仍需完成统一版本发布与全部制品对账。Identity/Usage Source Owner Module 与 Console 的 Shell Contract 已统一为 `praxis-console-shell-v1`，Gateway 仓库内无代码引用的静态 Caller Token 示例也已删除。

根本原因：仓库目录、Go Module 和部分自有 Binary 已经改名，但 Source Owner 合同、服务身份、配置、部署资源和远端协议没有作为一个原子发布单元完成，导致源码名称与运行身份处于半收口状态。

目标：发布前直接统一为 Praxis package/binary/module/config/deployment 命名；系统尚未上线，不保留旧别名、双读环境变量、兼容包或迁移层。Domainry 只保留真实的跨产品集成边界，例如仍未改名的 `domainry-client` 或框架服务。

### ARCH-014 缺少统一 `praxis-identity` Source Owner

当前证据：

- `../praxis-identity` 已是独立 Go 应用服务，通过发布版 Go Module 依赖组合 Domainry Identity，而不是复制或修改框架源码；同一 Host Database 支持 SQLite/PostgreSQL/MySQL/TiDB。
- Human、Service、Runtime Principal 使用互斥 Token 类型、精确 Audience/Capability/Data Scope、Authorization Revision 和各自生命周期。Runtime 使用一次性 Bootstrap、自生成 Ed25519 Key、DPoP、持久化 Replay Store、Active Principal/Fencing 校验和版本化 Trust Bundle。
- Identity 已提供 Runtime 基础 Principal 的同 Holder 续期与固定 Audience 交换：调用方只能提交目标 Audience，Capability 由服务端封闭映射为 `code.runtime.execute`、`model.invoke` 或 `git_repository.proxy`；错误 Audience、跨 Holder、旧 Revision、非 Owner Scope、过期或撤销 Principal 均 fail closed。
- Identity 管理前端模块与 Console Shell Contract 已建立，Organization、Member、Role、Service Account、SSO 与 Access Policy 页面已下沉并从 Console 物理删除；Device 与账号安全仍需按 `UI/ID0` 清单逐页迁移。因此本架构问题不是“没有 Identity 服务”，而是剩余 Source Owner 页面与全服务身份消费尚未完成最终收口。

根本原因：旧架构把 Identity 当作 Console 登录功能和若干 SDK 上下文字段，而不是 Human、Service、Runtime Principal 的独立 Source Owner。核心签发链现已建立；剩余风险是部分页面、服务消费和 Stage B 负向验收尚未全部迁移，不能因 Identity 仓库存在就提前宣布全局身份收口。

目标：新增 Go `praxis-identity` 应用服务，统一拥有 Tenant/Organization/User/Membership/Role/Capability、SSO、Session、Service Account、Workload Identity、Runtime Principal 和连接票据。管理页面下沉到 Identity 前端模块；Console 只保留登录壳和模块加载。其他服务本地验证 Identity 签名和 Audience，并继续负责自己的 Data Scope 与资源授权。

### ARCH-015 Console 业务页面仍未全部下沉（Shell/Loader 边界已建立）

当前证据：

- Console 已建立部署签名、Digest/SRI 固定、版本 Pin、Capability 菜单、受限 Fetch Broker 和 ES Module Loader；Identity Workload Key、Usage 与 Secret 已由各自 Source Owner 发布版本化模块。
- Console 已删除 Model、Usage、Secret、Guard 的旧页面、业务 DTO、静态 Token BFF 和硬编码导航；`praxis-secret` 的两条路由已用真实 Descriptor/Bundle 通过 Ed25519 Catalog 签名工具验收。
- Console 已删除 Organization 页面/DTO/Client，但仍直接拥有 Code/Control、Identity 其余企业功能和 Monitoring 等页面/DTO，所以 `CLEANUP-006/014/015` 与 `UI-005~017` 不能因为 Loader 或单个 Identity 页面已迁移而提前完成。

根本原因：虽然目标上把 Console 定义成壳，但代码所有权、发布制品和路由仍集中在 Console；任何一个领域页面变更都需要发布 Console，并且 Shell 获得了过多 API 和 Token 能力。

目标：有管理面的 Source Owner 仓库自己维护前端模块、API Contract、测试和版本化制品；统一 Edge 同源发布经过签名和 Digest 固定的模块，Console 只按 Identity Capability 生成菜单并提供受限 Shell API。Node/Relay 无 Human 业务管理面，不创建空壳 UI，其页面归 Control。

### ARCH-016 Praxis 服务没有形成目标监控闭环

当前证据：

- `praxis-control`、`praxis-node`、`praxis-relay`、`praxis-secret`、`praxis-llm-gateway`、`praxis-llm-usage` 和 `praxis-console` 当前没有统一 `/metrics`、Typed Monitoring Provider、SLO、Alert、Runbook 和 Trace/Log 合同。
- 当前只有 `../praxis-llm-guard/crates/praxis-llm-guard/src/api.rs` 明确发布 `/metrics`，且尚未证明符合统一容量、队列、依赖、SLO 和低基数合同。
- 当前没有 `praxis-monitoring` 仓库，也没有 Praxis 专属目标发现、容量归一化、确定性诊断、告警闭环、恢复控制和恢复验证。

根本原因：监控仍被理解成服务零散埋点，而不是“发现异常 → 确定性诊断 → Metrics/Trace/Logs 下钻 → Owner 处置 → 恢复验证”的企业产品。

目标：严格参考 `DOMAINRY_MONITORING_TODO.md` 已冻结的产品目标建设 `praxis-monitoring`，复用发布版 Monitoring SDK/Contract 和已验证的 Prometheus/Alertmanager/Tempo/Loki/Collector/Grafana 拓扑，不 vendor 或复制 Domainry 源码。每个 Praxis Source Owner 发布强类型 Capacity/Queue/Dependency/SLO/Control Snapshot；Monitor 统一产品所有权、告警、诊断、受权控制和收敛验证。

### ARCH-017 管理端写接口缺少统一安全中间件和内容策略

当前证据：

- `../praxis-relay` 已删除全局 `Any` CORS 并改用签名 Purpose Ticket，本身没有 Human 管理面；Control/Client 接线和跨语言 Conformance 仍未完成。
- `../praxis-secret` 已物理删除旧静态 Caller/Bearer Handler，并通过正式 Identity SDK 注册 Human 管理路由和独立的 Gateway/Git Broker Service Use 路由；提交 `6828d91` 进一步通过正式 `praxis-protocol/go/v9 v9.2.0` 的 `managementhttp` 共享包执行 14 条 Human 管理策略，删除本仓复制的 CORS、Preflight、Bearer/请求形状和严格 JSON 实现。提交 `0d1e79a`、GitHub Release `v0.2.0` 又为 Secret Version 与独立 Grant Revision 建立强 `If-Match/ETag`、Tenant-scoped SQL CAS 和精确幂等重放；Secret Source Owner 前端模块同步升为不可变 `0.2.0`，不再把 `expected_version` 放进 JSON。Secret 自己继续负责 Human Principal、精确 Capability、Tenant/User Owner、Grant、在线 Reauthorization、数据库限流、幂等和低敏审计；Service Use 保持 Service Principal、无浏览器 CORS 且不进入管理字段/XSS 链。Gateway 的正式 Human 管理面也已替换旧静态 Caller Handler；跨服务 Conformance Gate 仍未完成。
- `../praxis-control` 已删除 Console 自定义 HMAC 用户入口；提交 `63b9c12` 通过正式 Identity HTTP Middleware 与 `praxis-protocol/go/v9 v9.2.0` 的 `managementhttp` 共享包执行 5 条管理路由的 Endpoint Security Policy，并删除本仓复制的 CORS、Preflight、Bearer/请求形状、重复 JSON 和内容语义实现。2026-12-10 重新按源码审计写接口后确认：Git Connection 与 Repository Binding 是唯一键约束的不可变创建，Runtime Snapshot 是稳定 `command_id` 驱动的追加动作且在数据库内核对 Tenant/Owner/Fencing Revision/Ready 状态；三者都不是覆盖既有可变资源的更新，因此不应伪造 `If-Match`。后续若 Control 新增真正的 Update/State Transition，才必须引入独立资源 Revision 与 CAS。当前全局缺口是未覆盖的 Source Owner、Domainry Identity 内嵌管理元数据、Go/Rust 请求 Fixture 实际执行和最终攻击矩阵，不能把单仓接入冒充全局完成。
- `../praxis-llm-gateway` 提交 `90fe264` 通过正式 `praxis-protocol/go/v9 v9.3.0` 的 `managementhttp` 共享包执行 10 条 Human 配置管理路由，并删除本仓复制的 CORS、Preflight、Bearer/请求形状和严格 JSON 实现。Connection Revoke/Pricing Retire 使用协议正式支持的无 Body Mutation；Runtime DPoP 模型调用、Prompt、代码、Tool Result、Guard Context、Secret Use、Usage 和 Provider Payload 保持独立数据面，不进入管理字段/XSS 策略。提交 `3df58e3`、GitHub Release `v0.2.0` 进一步为 Connection/Pricing/Route 建立独立单调数值 Revision、强 `If-Match/ETag` 和 Tenant-scoped SQL CAS；业务 `connection_revision/pricing_revision/route_revision` 不再冒充并发版本，同幂等键精确重放、换键或旧版本冲突。
- `../praxis-llm-usage` 提交 `5427977` 通过正式 `praxis-protocol/go/v9 v9.3.0` 的 `managementhttp` 共享包执行 10 条 Own/Tenant 查询、Policy 与 Credit Adjustment Human 管理路由，并删除本仓复制的 CORS、Preflight、Bearer/请求形状和严格 JSON 实现。提交 `ffab0ac`、GitHub Release `v0.2.0` 又把 Policy 更新收口为强 `If-Match/ETag`、Tenant-scoped SQL CAS 和命令绑定幂等，Source Owner 前端模块同步切换为不可变 `0.2.0` 并校验正文 Revision 与 ETag；Credit Adjustment 保持稳定 Adjustment ID 驱动的不可变账本事实，不错误套用 Policy 版本。Gateway Admit/Settlement Evidence、Provider/model 字符串和计量事实继续走独立 Service Principal 数据面，不进入浏览器管理字段/XSS 策略。
- `../praxis-identity` 提交 `c573e5b` 通过正式 `praxis-protocol/go/v9 v9.3.0` 的 `managementhttp` 共享包执行 3 条 Praxis 自有 Workload Key Human 管理路由：List、Create、Revoke。提交 `15b6aaa`、GitHub Release `v0.2.0` 进一步给 Workload Key 增加独立数值资源 Revision；Revoke 必须携带强 `If-Match`，SQL 以 Tenant/Application/Key/Active/Revision 做 CAS，成功响应回传强 ETag。管理幂等回执绑定 Tenant、Human Actor、Authorization Revision、Operation、Target、Expected Revision 和规范请求摘要；授权版本变化、旧版本、新幂等键重复创建、不同幂等键重复吊销，以及目标已吊销后的旧 Create 回执重放都冲突。浏览器响应解析改为精确字段白名单，拒绝意外 `tenant_id` 和 ETag/正文 Revision 不一致；Source Owner 模块升为不可变 `0.2.0`，并补回 Shell Fetch Broker 所需的 `browser_session_path`。Service Principal Exchange、Runtime Principal、JWKS、浏览器登录、Remote SDK 与 SCIM 是独立协议数据面，不进入管理字段/XSS 链。Organization 纵向切片随后由 Praxis 应用适配层发布独立、窄化的 `/praxis/management/organization-units/` 管理合同，只映射 List/Get/Create/Update 到同进程 Domainry Identity Handler；Tenant、Permission、Data Scope、幂等与资源哈希继续由 Domainry 执行，Praxis 只补浏览器管理面的 Method/Content-Type/Body Limit/Strict JSON/重复字段/PlainText/ID 一致性边界，不复制组织持久化或授权逻辑，也未修改 Domainry 框架。Role/SSO 等其余 Domainry 管理面仍缺宿主可执行的逐 DTO 元数据，不能因 Organization 单页完成而冒充 Identity 全管理面完成。新增测试源码尚未执行；`SEC0-008/024` 与阶段 B 继续开放。
- `../praxis-node/src/api.rs` 已把 `GET /v1/node` 和 Runtime Command 统一放进本地 Token 中间件，Header 一次性改为 `x-praxis-node-token`，旧 Header、缺失和错误 Token 都拒绝；它仍只是本地运维合同，不是浏览器管理面或最终 Service Principal 合同。
- `../praxis-llm-guard` 提交 `a1ba6fc`、正式版本 `praxis-llm-guard-v0.3.0` 已通过发布版 `praxis-protocol v9.5.0` Rust/Axum 执行包注册 14 条 Human 管理路由，并把 Message/Context Admission、Admission Consume/Trust Bundle 与 Metrics 留在独立无 CORS 数据面。提交 `6575110`、正式版本 `praxis-llm-guard-v0.4.0` 继续补齐 Policy/Detector 创建与启停的持久化业务幂等回执和 Expected Version：回执按 `tenant + authenticated user + endpoint policy + idempotency digest` 隔离，只保存域分离 SHA-256；回执、Release 写入和低敏 Audit 在同一事务提交，同键同事实返回首次响应、异事实冲突。创建/状态响应返回强 ETag，启停必须提交强 `If-Match`，数据库按 Revision CAS 递增并拒绝旧页面覆盖。管理租户和 Actor 只从 Human Principal 派生，高风险复核、反馈和 Policy/Detector 写动作执行 Identity 在线 Reauthorization；数据库时间的 `tenant + user + endpoint policy` CAS 限流和有界低敏拒绝审计不保存 Token、Cookie、Body、Prompt、规则条件或原始幂等键。Guard 这组领域缺口已经关闭，但 `SEC0-008/024` 是全服务验收项，仍因其他 Source Owner、跨语言 Fixture 实际执行和最终攻击矩阵保持开放。
- `../praxis-console/backend/internal/httpapi/router.go` 只有全局 `RequireAuthenticated`，各 Source Owner 页面/BFF 的管理写权限、CORS/CSRF 和 XSS 边界没有形成跨服务一致门禁。

根本原因：各服务把“能解析一个 Token”当成管理端授权，把 CORS、CSRF、权限、Tenant Scope、XSS/内容安全和领域授权混在 Handler 或完全遗漏。简单增加全局 XSS 正则又会破坏 Praxis 合法的代码/Prompt 数据，并产生错误安全感。

目标：新增只面向 `browser_management_read/mutation` 的统一 Management Security Chain。入口中间件验证 Human Principal、Audience、精确 Capability、Assurance、Tenant、Exact-Origin CORS 和 Cookie CSRF；Typed Content Policy 只验证管理 DTO 中声明的 PlainText/URL/RichText 等字段。Handler 事务继续执行 Data Scope、Owner、状态和并发授权。Internal、Runtime、Provider、Relay 和 Ops 接口使用独立 Principal/Audience 且默认无 CORS，不经过 XSS 清洗。

## 4. 目标端口

端口名称是设计语义，不代表最终 Rust Trait 名称已经确定。

### 4.1 Coding Core Port

输入：

- `OpenWorkspace`
- `StartProviderSession`
- `LoadProviderSession`
- `Prompt`
- `Steer`
- `Stop`
- `ResumeToolCall`
- `InspectGitFacts`
- `InspectDeliveryFacts`

输出事件：

- Provider Session Facts。
- Assistant/Thinking Delta。
- Tool Requested/Started/Finished。
- Provider Usage Evidence。
- Git/Test/PR 原始事实。
- Core Failure。

约束：所有输入和输出都不得出现 Tenant、企业权限、预算、Guard Finding 或 Console 路由。

### 4.2 Runtime Application Port

Commands：

- `CreateSession`
- `SubmitMessage`
- `SteerRun`
- `StopRun`
- `ResolveApproval`
- `ArchiveSession`
- `QuiesceWorkspace`

Queries：

- `GetSession`
- `GetRun`
- `ListEvents(after_seq)`
- `StreamEvents(after_seq)`
- `GetPendingApprovals`
- `GetRuntimeCheckpoint`

Runtime Events：

- Session/Run 生命周期。
- Message Accepted/Rejected。
- Approval Requested/Resolved。
- Provider Usage Observed。
- Git/Test/PR Facts Observed。
- Runtime Recovery Facts。

约束：Runtime API 只保证操作和事实，不声明企业是否允许合并、部署或发布。

### 4.3 Enterprise Adapter Port

企业入口：

- `AuthorizeRuntimeCommand`
- `ResolveExecutionRoute`
- `ResolveManagedModelRoute`
- `InvokeManagedModel`
- `UseServerSideCredential`
- `AdmitConversationMessage`
- `AdmitUsage`
- `EvaluateToolRequest`
- `VerifyTrustedDeviceApproval`

事实消费：

- `SettleUsage`
- `RecordAuditEvidence`
- `PublishNotification`
- `PublishMonitoringObservation`
- `ProjectConsoleCodeEvent`
- `EvaluateDeliveryCompletion`

约束：这些端口只能使用 Runtime Command/Event Contract，不允许调用 Goose 内部 Agent、Session Repository 或 SQLite。

## 5. 目标调用链

### 5.1 Coding 开发组合

```text
Client
  → Runtime Application
      → Coding Core
          → External Coding Agent Provider
```

要求：没有 Guard、Usage、Console、Notification、Audit 和 Monitoring 也能完成编码任务。

### 5.2 Enterprise Message Admission

```text
Client / Business Source Owner
  → Identity Authorization
  → Guard Admission
  → Runtime SubmitMessage
  → Coding Core / Provider
  → Audit / Monitoring / Notification / Console Projection
```

消息准入只回答“这条消息是否允许进入 Runtime”，不承担模型调用计费。Usage Admit 必须发生在每次实际 Provider Attempt 前，因为一次 Message 可能产生零次、一次或多次 Provider Attempt。

### 5.3 Native Managed Model Invocation

```text
Runtime Native Model Adapter
  → praxis-llm-gateway 校验 Runtime Principal、Route、Protocol、Model 和输出上限
  → praxis-llm-usage Admit / Admission Snapshot
  → praxis-secret 服务端取得 Credential
  → Gateway 透明调用 Provider（含 SSE/Cancel）
  → Gateway Meter 生成可信 Usage Evidence
  → Gateway Settlement Outbox
  → praxis-llm-usage Settle/Fail
  → Audit / Monitoring / Console Projection
```

Runtime 只知道 Gateway 地址、Route Key、能力、调用协议和自己的 Runtime Principal；不知道上游地址、Credential Reference、Secret Value、Pricing Snapshot 或 Usage Service Token。Gateway 不改写 Prompt、Tool 和跨协议语义，只做校验、透明转发、计量与可恢复结算。

### 5.4 External Coding Agent Invocation

```text
Runtime / Coding Core
  → External Coding Agent Provider
  → Provider Usage Receipt（如果 Provider 支持）
  → Enterprise External-Agent Adapter
  → praxis-llm-usage Settle（仅可验证 Receipt）
```

没有可信 Receipt 时只记录 `usage_trusted=false` 的观测证据，不进行与 Native Gateway 同等级的强扣费。外部 Agent 的用户登录态不能转成模型 API Credential，也不经过 Native Model Gateway。

### 5.5 Tool Approval

```text
Coding Core ToolRequest
  → Runtime 持久化 ApprovalRequest
  → Enterprise Tool Policy
  → Trusted Device Verification（需要时）
  → Runtime ResolveApproval
  → Coding Core ResumeToolCall
```

### 5.6 Delivery Decision

```text
Runtime 原始 Git/Test/PR Facts
  → Delivery Source Owner 验证
  → Enterprise 业务 Completion Condition
  → Merge / Deploy / Release 决策
```

Agent 文本不得直接进入最后一步。

## 6. 整体开发清单

本节全部属于阶段 A。主执行顺序以文件开头的 `A1 → A8` 为准：先完成 Coding Core 与 Runtime，再完成执行基础设施，随后接入 Identity 和 Enterprise 治理，最后统一完成 UI、Monitoring 与 Cleanup。各小节原编号保留用于追踪依赖和验收证据，不再代表“完成一节就立即跑测试”。

DB0、ID0、SEC0 和 S0 仍是上线前硬门槛，但不再阻塞 A1/A2 的纯 Coding 开发；它们必须在任何 Enterprise 生产入口开放前完成。Monitoring 合同与 Owner 埋点属于阶段 A 的开发内容，在 A7 集中收口；真实告警、故障和恢复验收统一留到阶段 B。

### DB0：所有持久化业务服务统一数据库可移植边界

根本原因：本地开发“固定使用一个 SQLite 文件”是运行配置，不是业务架构。当前 TODO 多处把 SQLite 直接写进服务职责，容易诱导实现把 `*sql.DB`、`?` 占位符、SQLite DDL、`LastInsertId` 和文件路径扩散到 Handler/业务代码，最终生产无法切换 PostgreSQL 或 MySQL/TiDB。正确边界与 Domainry Owner Module 一致：组合根选择数据库，Host Adapter 提供 Pool、Dialect/Profile、Migration Coordinator 和 Transaction，业务领域与 Handler 完全不知道数据库类型。

- [ ] DB0-001 定义跨 Praxis Go 服务的 `HostDatabase` 装配合同：借用的 Pool、Driver、Schema、Dialect Renderer、Capability Profile、Migration Coordinator 和 Transaction Boundary；它是基础设施合同，不得成为 Handler 的通用 Service/Repository 容器。
- [ ] DB0-002 统一进程配置：`DATABASE_DRIVER` 选择 `sqlite|postgres|mysql|tidb`，`APP_DB_PATH` 仅供 SQLite，`DATABASE_DSN`/`DATABASE_MIGRATION_DSN` 供 PostgreSQL/MySQL/TiDB，`DATABASE_SCHEMA` 只在支持的引擎使用；TiDB 必须使用与其真实隔离能力一致的显式 Driver/Profile，不能伪装成 MySQL 后静默跳过隔离级别检查；密码/DSN 不写日志、不返回管理 API、不进入前端。
- [ ] DB0-003 Go 服务复用发布版 `domainry-orm` 的 Dialect/Profile、Query/Schema Builder 和错误分类，或实现通过同一合同测试的等价薄适配器；禁止业务代码拼接数据库专用占位符、标识符、Upsert、Returning、Auto Increment、锁和分页语法。
- [ ] DB0-004 中央 Rust 业务服务建立等价的 typed database port 与 `sqlite/postgres/mysql` adapter；Domain/Application crate 不依赖 SQLx/Diesel/Driver，数据库错误只在 adapter 边界映射为稳定领域错误。单用户 Runtime 的本地事件与恢复状态不接中央数据库：它保留 Runtime Application 自己拥有的加固 SQLite Adapter，SQLx 不得进入 Coding Core，生产也不得向低信任 Runtime 注入平台数据库 DSN/凭据。
- [ ] DB0-005 每个 Source Owner 只提交自己的新鲜基线 Schema 和索引声明，由 Host Migration Coordinator 在唯一 checksum ledger/lock 下执行；系统未上线，不编写旧表兼容、双写、历史数据迁移或多版本回退路径。
- [ ] DB0-006 同一服务进程只打开一个业务数据库配置和一个连接池；嵌入的 Domainry Module 与 Praxis 自有 Binding 借用同一 Host Database Handle，不另开影子 SQLite、不跨库事务、不直接读取彼此表。
- [ ] DB0-007 Tenant/User/Data Scope 谓词属于应用授权合同，所有数据库都必须执行；PostgreSQL RLS 只能作为第二道防线，不能替代 Principal 派生的查询 Scope。跨 Tenant 的 List/Get/Update/Delete/Lease/Settle 负向测试必须对三种方言合同一致。
- [ ] DB0-008 测试矩阵至少包含：SQLite 真实全链路；PostgreSQL 与 MySQL/TiDB 的 Dialect、DDL、Upsert、锁、事务、唯一冲突和分页合同；CI 可用容器时再跑真实引擎集成测试，缺少外部数据库时不得假报已验证。
- [ ] DB0-009 `praxis-identity`、`praxis-control`、`praxis-llm-gateway`、`praxis-secret`、`praxis-llm-usage`、`praxis-llm-guard` 和 `praxis-monitoring` 等中央 Source Owner 逐仓通过可移植数据库边界 Gate。`praxis-code` Runtime 的单用户本地恢复状态、`praxis-node` 的机器本地状态和无业务持久化的 `praxis-relay` 必须明确标记 Not Applicable，不得为过 Gate 连接中央数据库或伪造数据库层；它们各自仍需通过对应的本地状态安全 Gate。

- **Go 持久化服务的 Host Database 边界已统一（2026-12-09）：** `praxis-identity`、`praxis-control`、`praxis-llm-gateway`、`praxis-llm-usage` 与 `praxis-secret` 都只从组合根打开一个 Pool，并统一使用 `DATABASE_DRIVER`、`APP_DB_PATH`、`DATABASE_DSN`、`DATABASE_SCHEMA`；Gateway/Usage 的旧前缀数据库变量已从源码与部署删除，Compose/Helm 静态门禁会拒绝恢复。TiDB 不再仅复用 MySQL 名称：五个服务都使用显式 TiDB Profile、强制悲观事务参数、拒绝隔离检查绕过并核对实际 Server Identity；PostgreSQL 使用 Advisory Lock，MySQL/TiDB 使用命名锁协调迁移，避免多副本把同伴的进行中迁移误报为 Dirty。SQLite 在驱动连接前以 `0600` 创建，拒绝 Symlink、Hard Link、宽权限文件和可写目录，消除连接后再 `chmod` 的权限窗口。Identity 新增 PostgreSQL/MySQL/TiDB 的 Tenant Catalog、Runtime Bootstrap、Service Principal、Nonce Replay 与跨 Tenant 合同测试源码；Control 新增迁移重放、Runtime/Workspace Tenant 投影和跨 Tenant 反例的外部数据库测试源码。Stage A 只执行了 `go test -run '^$' ./...` 最小编译与 Compose/Helm 静态渲染，真实数据库测试保留到 Stage B；`praxis-monitoring` 与持久化 Runtime Application 仍未完成，所以 `DB0-001~009` 暂不整体勾选。
- **Control 双实现已收口（2026-12-09）：** 部署镜像只构建的 Go Control 已成为仓库唯一服务实现；旧 `Cargo.toml`、Rust/SQLx SQLite Store、Console HMAC API、静态 Service Identity Client 和旧 Rust 测试均已物理删除，不保留兼容入口。Go 管理 API 只接受每请求 Human Bearer 并从已验证 Principal 派生 Tenant；Node Enrollment 内部 HMAC 是独立的 Node 身份协议，不是 Console 信任链。因此 `CLEANUP-007` 完成；全服务静态 Service Token 和 Console 内残留的无调用价值旧 Client 仍由 `CLEANUP-016` 跟踪。
- **Runtime 数据库边界已纠正（2026-12-09）：** `praxis-code` 的 Event Log、Outbox 语义、Session、Run 和 Approval 是每用户 Runtime 的本地恢复事实，不是中央企业业务库。把它强行改成 PostgreSQL/MySQL 会把平台数据库网络与凭据注入可执行 AI 工具的低信任容器，同时让 Coding Core 反向依赖企业基础设施，直接违背三层边界。因此 Runtime 明确不参加中央 DB0 方言矩阵，继续使用一个 Runtime Application 自己拥有的 SQLite Adapter；数据库文件在连接前以 `0600` 创建并拒绝 Symlink、Hard Link、宽权限文件和非私有目录。该文件必须位于 Node 提供的用户级私有状态卷，不能位于 Workspace/Repository 卷；仅靠 `0600` 不能阻止同一 UID 的受攻击工具进程，Node/容器还必须让 Tool Sandbox 只看到 Workspace Capability，不能挂载 Runtime 状态卷、Provider 登录态或平台凭据。Runtime 状态通过用户级 Checkpoint/Restore 恢复，不允许直连中央数据库。
- **Node/Relay 的 DB0 Not Applicable 已按源码核定（2026-12-09）：** `praxis-node` 的 `node.db` 只保存单机 Node Identity、Runtime/Fencing、命令幂等和 Snapshot 索引，使用加固 SQLite 且不是 Tenant 业务权威源；中央 Control 才拥有可调度事实，Node 通过 Observation/Reconcile 恢复，所以不能为多方言 Gate 把机器本地状态接到中央数据库。`praxis-relay` 没有数据库，Route、Pending Request 和 Ticket Replay Cache 均为有界内存的短期数据；它不得为了持久化而保存 Prompt、代码、密文载荷、Ticket 或租户路由历史。两者从中央 DB0 矩阵明确排除，但仍分别受 Node 本地状态安全、Relay PoP/防重放和故障恢复 Gate 约束。
- **Node Runtime Access Secret 的随机性与内存生命周期已加固（2026-12-09）：** 源码审计发现每个 Runtime 的长期 HMAC 根原先由 UUIDv7 字符串生成，随机位数不足 256 bit，并以普通 `String` 进入 Debug、Bootstrap JSON、Activity Curl Config 和数据库传参临时值。现改为独立 `RuntimeAccessSecret` 值对象：固定 32 字节 CSPRNG + canonical base64url，加载时拒绝旧/非规范值，Debug 永远脱敏；数据库闭包、Bootstrap JSON、Activity Token/Config 的临时缓冲用可清零内存并在序列化后立即清除明文。Node 数据目录不挂入 Runtime，Secret 只属于单一用户 Runtime，不是平台共享 Credential。Stage A 已完成 Format、Diff Gate 和 `cargo check --all-targets`，测试留到阶段 B。
- **Relay Ticket 已从 Bearer-only 收紧为 Holder-of-Key（2026-12-09）：** 原 Connection Ticket 虽有两分钟 TTL 和实例内 JTI Cache，但只要 Bearer 泄漏即可使用，Relay 重启后缓存丢失还会重新打开短时重放窗口。Identity 现在要求授权 Control 为每张 Connection Ticket 提供 canonical 32-byte Holder Key Thumbprint，并把它签进 `cnf.jkt`；Relay 固定消费 `praxis-protocol v4`，除 Identity 签名、Purpose、Route 和 Scope 外还要求 Ed25519 `DPoP` Proof 精确绑定 Method、部署配置的绝对 Public URI、Ticket SHA-256、10 秒时间窗和唯一 JTI，Proof/Node Ticket 都只消费一次。Relay 不增加数据库，重启丢失 Replay Cache 后仅泄漏 Ticket 仍无法使用，因为攻击者没有 Holder 私钥；Compose/Helm 显式配置可信 Public Origin，拒绝从可伪造 Host Header 推导 `htu`。Identity 与 Relay 已完成格式化和最小编译，部署静态 Gate 通过；Control 选择已登记 Node/Client Holder Key、Node Tunnel 和 Client 生成 Proof 的端到端接线仍开放，因此 Relay 当前继续安全不可用，不能宣称 `ID0-013/I1-020/023` 完成。

验收标准：切换 `DATABASE_DRIVER` 不修改 Domain、Handler、HTTP DTO 或业务测试；本地仍只复用一个固定 SQLite 文件，生产可装配 PostgreSQL 或 MySQL/TiDB；源码扫描找不到 Handler/Domain 对 SQL、ORM、Driver、SQLite 包或数据库专用语法的依赖。

### ID0：建立 `praxis-identity` 统一身份基础

根本原因：Praxis 当前没有独立部署的 Identity Source Owner，Console 承担登录与身份管理页面，各服务又使用互不一致的静态 Token/HMAC/Caller Registry。代码调研确认 `domainry-identity` 已经通过公开 `module.NewFactory(...).OpenWithDatabase(...)` 提供 Human/Service、Tenant/Organization/Membership、Session、SSO、Service Account、JWKS、Authorization Revision 和多租户 Module 能力；问题不是重写或代理另一套 Identity，而是需要由 `praxis-identity` 作为唯一微服务宿主装配该 Module，并补充 Praxis Runtime Principal、一次性 Bootstrap 和连接 Ticket 合同。

- [x] ID0-001 建立 Go `praxis-identity` 唯一微服务进程和唯一监听端口；通过正式 `go.mod` 依赖在进程内装配 `domainry-identity/module.NewFactory(...).OpenWithDatabase(...)` 并挂载其公开 HTTP Adapters，不再部署、代理或 BFF 转发第二个 Identity 进程，不复制源码、不读取框架内部包、不重写第二套 Human/Service Identity。
- [x] ID0-002 `praxis-identity` 组合根拥有统一数据库连接、Dialect/Profile、迁移协调器和 Tenant Resolver，再将同一 Host Database Handle 借给 Domainry Identity Module 和 Praxis 自有 Runtime Identity/Ticket Binding。开发默认复用一个固定 SQLite 文件，生产至少支持 PostgreSQL 与 MySQL/TiDB；禁止业务/Handler 依赖 SQLite、禁止按数据库复制业务实现，最终 `go.mod` 不保留本地 `replace`、`go.work` 或 vendor。
- [x] ID0-002A Praxis 自有 Runtime Identity/Ticket 扩展按 `domain → handlers → runtimebindings → httpapi → composition` 分层：Domain 仅标准库，Handler 只接收 Action-specific typed capabilities，SQL/ORM/Driver 仅存在于 runtime binding/host adapter；不得创建通用 Service/Manager/Repository 对象图。
- [x] ID0-002B 统一 Principal 合同保留 Human、Service、Runtime 三种互斥类型，至少绑定 Principal ID、Tenant、Audience、Capability、Data Scope、Authorization Revision、Assurance 和过期时间。
- [x] ID0-003 Identity 独占 Tenant、Organization、User、Membership、Role Assignment、Capability Catalog 和 Authorization Revision；其他服务不保存可独立演化的角色副本。
- [ ] ID0-004 实现本地登录、密码哈希、Session、Refresh Rotation、撤销、Tenant 切换、TOTP/WebAuthn 和强制策略；Token/Session 不写日志、不进 URL、不持久化到浏览器 LocalStorage。
- [x] ID0-005 实现企业 OIDC Authorization Code + PKCE、`state`、`nonce`、Issuer/Audience 校验、JWK Rotation、Claim/Domain 映射和 Tenant 强制 Provider 策略。
- [x] ID0-006 实现企业 SAML SP-initiated 登录、签名/加密断言校验、Audience/Recipient/InResponseTo/时钟窗口、Metadata/证书轮换和 Replay 防护；禁用 IdP 提交任意 Tenant/Role 的隐式信任。
- [ ] ID0-007 定义 Break-glass 管理员：独立强认证、使用告警、短 Session、不可静默禁用 Audit；生产禁止默认账号和默认密码。
- [x] ID0-008 本地开发固定初始化 `admin@example.com` / `Domainry!123` 且 `must_change_password=false`；该配置不能进入生产镜像或生产部署默认值。
- [x] ID0-009 Identity 独占 Service Account 元数据、状态、Capability、Audience、Tenant Delegation 和 Key ID；私钥/Client Secret 值存 `praxis-secret` 或 KMS/HSM，Identity 只保存公钥、摘要或 Secret Reference。
- [x] ID0-010 服务工作负载使用 mTLS/Workload Key 换取短期、Audience 绑定的 Service Principal Token；删除能跨任意 Tenant/User 操作的全局静态 Bearer Token 模式。
- [x] ID0-011 Tenant Delegation 必须由 Identity 签名并绑定 Service、目标 Tenant、Capability、Audience、用途和 TTL；服务请求体中的 `tenant_id` 不能扩大 Delegation。
- [x] ID0-012 实现一次性 Runtime Identity Bootstrap，绑定 Tenant/User/Runtime/Node/Image Digest/Fencing/TTL；Runtime 自生成密钥换取短期 Runtime Principal，Identity/Node 都不保存 Runtime 私钥。
- [x] ID0-013 实现短期 Client/Control/Relay Ticket，绑定 User/Runtime/Audience/Route/TTL，Relay/Node 不能自行签发或扩大权限。
- [ ] ID0-014 发布版本化 JWKS/Trust Bundle、Token Exchange、Introspection 和 Revocation Event；高频服务本地验证签名，敏感操作按合同 Introspect，不让 Identity 成为所有请求的同步单点。
- [ ] ID0-015 每个 Source Owner 验证 Issuer、Signature、Audience、Expiry、Tenant、Capability 和 Authorization Revision，再执行自己的 Data Scope/资源 Owner 检查；禁止只解析 JWT 不验 Audience。
- [ ] ID0-016 Identity 管理前端模块拥有 Organization、Member、Role、Service Account、SSO、Access Policy、Device 和账号安全页面；Console 只保留登录前 UI、Callback、Tenant 选择和模块壳。
- [ ] ID0-017 建立负向测试：跨 Tenant Token、错误 Audience、过期/撤销 Token、旧 Authorization Revision、SAML Replay、OIDC State/Nonce 绕过、Service Delegation 扩权和 Runtime Bootstrap 重放全部稳定拒绝。
- [x] ID0-018 Identity 密钥轮换支持新旧验证窗口和明确撤销，不保留旧业务路径兼容；签名根密钥不得进入 Console、Runtime、Node、普通服务环境变量或日志。

验收标准：Human、Service、Runtime 三类 Principal 都由同一个可信 Identity Source Owner 签发但权限模型互不混用；Console 不再保存身份管理业务事实；任一服务无法通过自报 Tenant、Role、Audience 或 Principal Type 扩权；Identity 短时不可用时，已有短期 Token 的普通读写按明确失效窗口继续，本地签名验证不被绕过。

#### ID0 当前实施记录（2026-12-08）

- `praxis-identity` 已作为单进程宿主，通过发布版 Go Module 依赖装配 Domainry Identity、Audit、Metadata，并在同一端口挂载 Domainry Identity HTTP Adapter 与 Praxis Runtime Identity API；未修改或复制 Domainry 框架源码。
- Host Database 已统一 SQLite/PostgreSQL/MySQL/TiDB 方言、连接池、Tenant Resolver 和 `_schema_migrations` 账本；Domainry Identity 与 Praxis Runtime Identity 共用同一个 Database Handle。`go.mod` 已删除本地 `replace`，仓库没有 `go.work` 和 vendor 源码。
- 本地初始化账号固定为 `admin@example.com` / `Domainry!123` / `must_change_password=false`；Production 模式要求显式非默认密码且强制首次轮换，防止开发凭据进入生产默认路径。
- Runtime Bootstrap 已实现单次 Secret、Ed25519 Runtime 自生成密钥、Proof of Possession、Node/Image Digest/Fencing/TTL/Audience 绑定、幂等重放和密钥替换拒绝；Bootstrap Secret 只保存 SHA-256 摘要，Runtime 私钥不进入 Identity。
- Runtime 签名器已支持一个 Active 私钥与多个 Previous 公钥组成的版本化 Key Ring；新 Token 只用 Active Key 签发，JWKS 同时发布验证窗口内的公钥，从配置删除 Previous Key 即明确撤销。环境变量只保存文件路径，私钥文件拒绝符号链接和组/其他用户权限。
- Connection Ticket 的 Identity 侧合同已实现：只能由持有 `connection_ticket.create` 精确 Service Grant 的调用方申请，申请必须携带仍然 Active 且 Authorization Revision 未过期的 Runtime Principal；签发结果绑定 Tenant/User/Runtime/Node/Audience/Route/Authorized Party、Authorization Revision 和互斥 Purpose，TTL 最长两分钟，并与 Runtime Token 剩余寿命取更严边界。`praxis-relay` 只接受 `relay_node_tunnel` 或 `relay_client_proxy`，Client Ticket 不能冒充 Node Tunnel；`praxis-control` 只接受 `control_runtime`。Ticket 使用 Identity Ed25519 Key Ring，`praxis-control`/`praxis-relay` 只能作为固定 Audience，不能自报任意消费方。
- `praxis-relay` 已删除 `DOMAINRY_RELAY_SHARED_SECRET`、HMAC 验票、旧 `RelayAudience/Workspace` Scope 和全局 `CorsLayer Any`。Relay 只从 JWKS Trust Bundle 加载 Identity Ed25519 公钥；原先 Trust Bundle 使用 `symlink_metadata → File::open → inode` 对账但不验证父目录，也没有 `O_NOFOLLOW`，可写父目录仍存在检查后替换窗口。现已改为独立稳定公钥文件边界：Unix 使用 `O_NOFOLLOW|O_CLOEXEC`，拒绝多硬链接、最终符号链接、group/world 可写文件或父目录和超限文件，并在读取前后核对文件与父目录的身份、权限、大小和修改状态；非 Unix fail closed，`Debug` 与错误不再暴露宿主路径。每 30 秒校验并原子替换内存 Key Set，读取竞态或非法更新保留上一份可信 Key。验票严格固定 Algorithm、`typ`、Issuer、Audience、Authorized Party、Principal Type、Purpose、Tenant/User/Runtime/Node/Route/Authorization Revision 和 TTL，错误响应不反射 Token 或内部解析原因。Relay 全量 10 项测试、Format、严格 Clippy、Build 和 Diff Gate 通过；负向测试覆盖宽权限、多硬链接、符号链接、可写父目录、超限文件和 Debug 路径泄漏。
- Relay Node Tunnel 与 Client Proxy 已改成 Runtime/Route 级路径和完整 Scope 匹配；Node Ticket JTI 在路由实例内只消费一次，Route 在 WebSocket Upgrade 前原子占位，两个并发 Tunnel 不能互相覆盖。Node/Client 必须由 `route_id` 一致性路由到同一 Relay 实例。Relay 拒绝 Origin、Query String、重复/非 Bearer Authorization，设置 no-store/CSP/nosniff/no-referrer；WebSocket 帧、请求并发、出站队列和全局在途 Body 字节均有硬上限，慢或恶意 Node 不能制造无界内存队列。Runtime/Provider 错误详情统一收敛为稳定错误码，不向 Client 反射可能含 LLM Token/Secret 的上游文本。Relay 不保存签名私钥、Provider/LLM Token、云凭据或用户 Secret。
- `ID0-013` 暂不勾选：Identity + Relay 消费边界已完成，Control 和 Node 的 v2.8 Relay HMAC 签发/消费实现也已物理删除；但 Node/Control/Runtime 尚未消费已发布的 v3 协议与 Runtime Principal 链，当前 v2.8 响应里的 `relay` 只会保持 `None`。下一步要让 Control 用 Service Principal + Runtime Principal 分别申请 Node/Client Purpose Ticket，并让 Node 执行 `ConnectRelayCommand`；不能把“协议已发布、旧入口已删除”误报成端到端 Relay 已完成。
- **已关闭 Control 自报权限漏洞：** Control 请求中的 `capabilities` 只作为申请项；Identity 使用目标用户当前 `PrincipalResolver + AccessBundle` 服务端推导实际 Grant。Runtime Principal 固化 `authorization_revision`、每项 `capability + data_scopes`、Org/Support Org/Reporting Scope、`acr=runtime-key-possession`、短 TTL 与公钥 Thumbprint。请求未获授权、存在 Deny Guardrail、条件 Predicate 无法无损下发或 Data Scope 缺失时均默认拒绝；Introspection 会重新解析当前授权快照并拒绝 Authorization Revision 或 Scope 已变化的旧 Runtime Token。
- Runtime Principal 交换响应已明确使用 `token_type=DPoP`，禁止下游把带 `cnf.jkt` 的持钥 Token 降级成普通 Bearer。`praxis-identity/runtimeidentity` 已实现资源服务端 RFC 9449 消费边界：严格验证唯一 `Authorization: DPoP`、唯一 Proof、Ed25519、`ath/htm/htu/iat/jti`、`cnf.jkt`、精确 `typ/Issuer/Audience/Capability/Authorization Revision/Data Scope`，Canonical Origin 不信任 Host/Forwarded，Replay Store 原子消费且故障/容量耗尽 fail closed，错误不反射 Token。内存 Replay Store 只允许单进程；多副本必须注入共享原子实现。该包已随 `praxis-identity v0.2.0` 发布为正式 Go Module 坐标，但各 Source Owner 的完整接入与跨服务负向验收尚未完成，因此 `ID0-015` 继续开放；只验 JWT Signature/Audience 仍不能算完成接入。
- Runtime Principal JWT 的显式类型已从通用 `at+jwt` 收敛为互斥的 `praxis-runtime+jwt`。原始 `fencing_token` 已从 JWT、公共消费 Principal 和 Introspection 响应删除，改为 Identity 内部用单向 `fencing_revision` 与 Active Principal 做代际一致性校验；Control 撤销接口仍只在短期 Service Principal 保护下接收原始值。负向测试覆盖 Bearer 降级、缺失/重复 Proof、错误 Runtime Key、Method、Canonical URI、`ath`、过期 Proof、Proof 重放、重复 JSON Claim、非本机明文 Origin、危险 JWKS 符号链接和 Replay Store 容量耗尽 fail closed。
- Identity 漏洞扫描最初确认 15 条可达漏洞，涉及 Go 1.27.1 标准库 HTTP/1/2、TLS/X.509、Template，`x/net` HTTP/2，SAML Assertion/NameID 和 OTel 属性长度绕过。现已升级到 Go 1.27.4、`golang.org/x/net v0.60.0`、`github.com/crewjam/saml v0.5.2`、OpenTelemetry v1.47.0 及对应传递依赖；固定 `govulncheck v1.10.0` 复扫为 0 条可达漏洞。`go test -race ./...`、`go vet ./...`、`go build ./...` 已在断网、源码只读、仅 Repository/Module/SumDB 可读、独立临时目录可写的 macOS Sandbox 中通过，且 AWS Credential、Kubernetes Config、Codex Auth 和网络读取反例均被系统层拒绝。
- **Service Principal 不再沿用长期静态 Bearer 方案：** `praxis-identity` 已新增 Praxis Service Identity 边界，按 `domain/serviceidentity → handlers/serviceidentity → runtimebindings/serviceidentity → httpapi/serviceidentity → composition` 分层。Identity 数据库只保存 Tenant/Application/Subject/Key ID、Ed25519 公钥、精确 Audience + Resource/Action Grant、授权版本、状态/过期时间和一次性 Nonce 摘要；私钥不进入 Identity。`POST /praxis/public/service-principals/exchange` 要求调用方签名绑定 Tenant/Application/Key/Audience/排序后的 Grant/Nonce/毫秒时间，Nonce 在同一数据库事务中唯一消费，交换结果最长五分钟且使用独立的 `typ=praxis-service+jwt`、`principal_type=service` 和 Workload-Key Assurance。
- Runtime Bootstrap/Introspection/Revoke/Connection Ticket 内部接口已从 Domainry 静态 Application Credential 验证切换为 Praxis 短期 Service Principal 的本地签名验证，并逐路由校验精确 Grant；通用信任集合收敛到 `GET /praxis/.well-known/jwks.json`。Runtime Principal、Service Principal 和 Connection Ticket 即使共享轮换签名根，也使用互斥 `typ/principal_type/claims`，不能相互降级替代。
- Praxis Service Principal 的 Producer、Verifier 和 Go Exchange Client 已在 `praxis-identity/serviceidentity` 实现，并随正式 `v0.2.0` Go Module 发布；消费者必须固定远程版本，继续禁止 path/replace、vendor 或复制验证器。`domainry-identity-sdk` 的 `ApplicationServiceTokenVerifier` 属于另一套 Domainry Application Service Token 合同，不能替代 `typ=praxis-service+jwt` 的本地 JWKS 验签。发布消费包只关闭“没有正式坐标”的阻塞，不代表所有 Source Owner 已统一切换；各服务仍必须用验证后的 Service Principal Tenant 执行 Data Scope，不能相信 Body/Query 自报 Tenant。
- **正式 Identity 消费坐标已收口（2026-12-10）：** `praxis-control`、`praxis-git-broker`、`praxis-llm-gateway`、`praxis-llm-usage`、`praxis-secret` 五个实际 Go 消费者已全部从提交伪版本切换到远程 `github.com/domainry/praxis-identity v0.2.0`，仓库范围扫描不再存在 `praxis-identity v0.0.0-*`。Control/Secret 由 Go MVS 同步对齐正式 `praxis-protocol/go/v9 v9.3.0`，Gateway 对齐 `domainry-identity-sdk v0.1.58`；五仓均无 `replace`、`go.work` 或 vendor，并通过 compile-only、Vet、Build、Module Verify 和 Diff Gate。对应源码版本已发布为 Control `v0.2.0`、Git Broker `v0.1.0`、Gateway/Usage/Secret `v0.2.1`。这些仓库没有自动生成 GHCR 镜像的 Release Workflow，因此 Helm/Compose 不能先指向尚未由 `praxis-deploy/release-images.sh` 构建、签名、生成 SBOM 并推送的镜像 Tag；源码/Module 发布不能冒充制品发布。本轮未执行测试用例，跨服务 Principal/Data Scope 攻击矩阵仍由阶段 B 负责，所以 `ID0-015/017` 继续开放。
- Service Workload 的部署引导文件只允许公开元数据和公钥，拒绝符号链接、组/其他用户可写、Unknown Field、超限和重复 Key。相同注册可幂等重启；同 Key 修改公钥或扩大 Grant 会冲突，不会因重启静默重新激活或扩权。Human 管理后端现已提供 Tenant-scoped List、轮换公钥注册和 Revoke，并复用 Domainry Human Principal/Permission/在线 Reauthorization；Tenant 只从 Principal 派生，响应只给公钥 Thumbprint，不返回 Tenant ID 或原始公钥。轮换 DTO 不接受 Subject/Audience/Grant，只能从同 Tenant、同 Application 的现有 Active Key 原子复制不可变授权快照，因此管理权限不能被用来前端自报 Grant 扩权。`v0.2.0` 把授权摘要与并发资源版本物理拆开：Workload Key 从 Revision 1 开始，Revoke 只允许 `active + expected revision` 单向推进，精确回放不重复 Audit，换幂等键或旧版本不能把已吊销密钥再次当作成功。管理写操作要求 Confirmation、无标记 Operation Reason 和数据库事务内幂等收据；收据绑定 Tenant、Actor、Authorization Revision、Operation、Target、Expected Revision 和规范请求摘要，只保存域分离后的幂等键 SHA-256。同键改参数或跨授权快照重放冲突，跨 Tenant Source Key 与 Revoke 均等价 Not Found。Exact-Origin CORS、真实路由 Preflight、Strict/无重复成员 JSON、折叠 Authorization 拒绝和安全响应头已有对应测试源码；本轮新增并发/重放测试统一留到阶段 B 执行。
- **Identity Workload Key Source Owner 前端纵向切片已实现：** `praxis-identity/frontend` 自持 React/TypeScript 源码、类型化 Fetch Broker Contract、TanStack Table、项目自有 Shadcn/Radix Dialog/Drawer/AlertDialog、Semantic Design Contract 和英/中/日三个独立 Locale 文件；列表只消费当前 Tenant 的脱敏投影，轮换请求不含 Tenant/Subject/Audience/Grant，浏览器不读取 Cookie、LocalStorage 或 Token。Go 进程在原唯一端口嵌入固定 `module.json` 与版本化 ES Module，启动时同时验证 SHA-256/SRI，篡改 Asset、Digest、Audience、Capability、Entry 或 Descriptor 即拒绝；静态路由只允许 GET/HEAD、精确路径、严格 MIME/Cache/CSP/CORP 且不开放 CORS，等待统一 Edge 同源发布。Source Owner 路径已升为 `/praxis/modules/praxis-identity/0.2.0/*`，Bundle 向 Shell 的只写 Registry 自注册精确 Module/Owner/Version/Export；描述为完整 `praxis-console-source-module-v1`，逐项携带 Route/Navigation Capability、三语 Label、Icon、API Audience/Path/Method、`browser_session_path`、Digest/SRI 和最小 Console 版本。真实 Chromium 的英/中/日桌面/窄屏、轮换 Dialog、详情 Drawer 和吊销 AlertDialog 五张证据已写入 `praxis-identity/docs/ui-design/evidence`；渲染验收实际发现并修复了 Production Bundle 残留 Node `process` 导致白屏和受控 Dialog Escape 后焦点未恢复两个缺陷。此前 `0.1.0` 的前端/浏览器验收证据仍有效；`0.2.0` 本轮仅通过 Typecheck、Production Build 与 Go 静态/编译门禁，新增交互测试尚未执行。服务端尚无 Search/Status/Sort，所以页面明确只筛当前 Cursor Page；Identity 的 Organization/Member/Role/SSO/Device 页面仍未完成，`ID0-009/016` 与 `UI-004/012/029/038/040/041` 继续开放。

- **Identity Organization Source Owner 纵向切片已完成（2026-12-10）：** 上一条 Workload Key 记录末尾的“Organization 未完成”是该检查点的历史状态，以本条为准。`praxis-identity` 的同一版本化 Source Module 新增 `/organizations` 路由、Capability 菜单、英/中/日 Locale、TanStack Table、搜索/状态筛选、详情 Drawer、新增/编辑 Dialog 和启停 AlertDialog；浏览器只持有固定 `praxis-identity` Audience 与窄化 `/praxis/management/organization-units/` 路径，不接收 Authorization、Tenant ID、Cookie 或 Token。Go 应用适配层只允许 Organization List/Get/Create/Update，并把请求转交同进程 Domainry Identity Handler，Principal Tenant、Exact Permission、Data Scope、幂等、Expected Resource Hash 与组织层级派生仍由 Domainry 执行；适配层另拒绝非 JSON、64 KiB 超限、Unknown/Trailing/Duplicate JSON、Markup PlainText、非法枚举/ID 和 Path/Body ID 不一致。前端响应采用精确字段白名单和有界读取；更新先读取最新资源并比较编辑快照，拒绝把新 Hash 附给旧表单；写响应不再误当成最终层级事实，而是在提交成功后重新读取 Domainry 派生的 Path/Ancestor/Depth。Console 已物理删除 Organization 页面、Editor、DTO 和 Client，只扩展 `Builder-Task-ID`、`Expected-Schema-Hash` 与 `network` 图标的固定白名单。Source Module 升为不可变 `0.3.0`；Stage A 的 TypeScript/Production Build、Go 测试源码编译、Vet、Build、Module Verify 与 Diff Gate 已通过，但新增测试用例和真实浏览器视觉/交互尚未执行，Stage B、`ID0-016`、`UI-012`、`CLEANUP-014` 继续开放。
- **Identity Organization 发布坐标（2026-12-10）：** `praxis-identity` 提交 `dc86f15` 已发布 GitHub Release `v0.3.0`，`praxis-console` 提交 `1bef959` 已发布 GitHub Release `v0.2.0`；两个远端 `main` 与标签解引用提交逐字一致，均不是 Draft 或 Prerelease。本次是源码/Go Module/Source Module Release，不冒充 GHCR 镜像已构建、签名、生成 SBOM 或更新部署 Pin。
- **Identity Human Member Source Owner 纵向切片已完成开发（2026-12-10）：** `praxis-identity` 的同进程 Source Module 新增 `/members` 路由与 `identity.users.search` 菜单 Gate，拥有服务端分页/搜索/状态筛选、Human-only 列表、详情 Drawer、邀请/直接创建 Dialog、停用影响 Danger AlertDialog、启用与重发邀请确认以及英/中/日 Locale。信息架构以邀请为主流程、直接创建为次流程，参考 Microsoft Entra 的用户创建/邀请工作流（<https://learn.microsoft.com/en-us/entra/fundamentals/how-to-create-delete-users>）；详情保持列表上下文，参考 Atlassian Drawer 指南（<https://atlassian.design/components/drawer/usage/>）；停用使用明确危险确认，参考 Carbon Modal 指南（<https://www.carbondesignsystem.com/building-blocks/core/components/modal/guidelines>）。初始密码只存在于直接创建成功后的当前 Dialog React State，不写 URL、日志、浏览器存储或列表，关闭即从模块状态删除；邀请流程从不返回密码。
- **Member 安全与边界证据（2026-12-10）：** 浏览器只持有固定 `praxis-identity` Audience 和 `/praxis/management/members` 窄路径；Go Adapter 强制把 Search 改写为 `account_type=human`，只暴露 Search/Get/Create/Invite/Resend/DisableImpact/Disable/Enable，不暴露 Update/Delete/Archive/Role/Security/Service Credential 等更宽 Identity 路由。Tenant 始终来自 Domainry Human Principal，Permission 与 Data Scope 仍由同进程 Domainry Identity Middleware/Handler 执行；Adapter 拒绝 Body/Query Tenant、Service/Automation Account 混淆、Unknown/Duplicate/Trailing JSON、非精确 JSON Content-Type、Markup、畸形/重复/未知 Query、Action Body、未知嵌套路由和超限输入。前端对 Page/User/Invite/DisableImpact 使用精确字段白名单与有界读取，拒绝夹带 Tenant、Token、Service Account 或未知字段；Console 已物理删除 Human Member 页面、邀请、重发、MFA、强退和对应 Client 调用，只保留尚未下沉的 Service Account 页面。Source Module 已升为不可变 `0.4.0`；Console 前后端固定图标合同新增 `users`，并补齐上一版 `network` 的 Go Catalog 白名单缺口。
- **Member Stage A 验收边界（2026-12-10）：** Identity 与 Console 的 TypeScript Typecheck/Production Build、Go 测试源码 compile-only、Vet、Build、Module Verify 与 Diff Gate 已通过；测试源码覆盖 Human 强制过滤、Tenant/Service Account/XSS/未知字段拒绝、固定 Audience/路径、无权限不调用 Broker、一次性密码响应和空 204 Action 合同，但按阶段纪律尚未执行测试用例，也未完成真实浏览器三语言/窄屏/键盘/Focus 视觉验收。`ID0-016`、`UI-012`、`CLEANUP-014` 继续开放，因为 Role、Service Account、SSO、Access Policy、Device 和账号安全仍未全部下沉。
- **Identity Member 发布坐标（2026-12-10）：** `praxis-identity` 提交 `d3d5373` 已发布 GitHub Release `v0.4.0`，`praxis-console` 提交 `e19a0f8` 已发布 GitHub Release `v0.3.0`；远端 `main`、标签解引用提交与本地发布提交逐字一致，两个 Release 均不是 Draft 或 Prerelease。本次仍是源码/Go Module/Source Module Release，不冒充 GHCR 镜像已构建、签名、生成 SBOM 或更新部署 Pin。

##### Identity Role Source Owner Feature Design Brief（2026-12-10，先设计后实现）

- **用户任务与权威边界：** 管理员需要发现角色、理解角色实际授权、创建或编辑租户自定义角色、发布精确 Capability + Data Scope、管理结构化字段权限、预览变更影响并停用不再使用的租户角色。角色定义、Permission Catalog、Schema Hash、影响人数、成员分配与最终校验全部来自 `praxis-identity`/Domainry Identity；Console 只加载模块，不保存第二套 RBAC 或在浏览器估算影响。
- **源码事实：** 当前 `domainry-identity v0.2.115` 已提供 Role Search/Governance Detail/Create/Update/Delete、Role Permission List/Publish、Role Field Permission List/Publish、Permission Catalog 与 Role Change Impact Preview，并通过 Exact Permission、Tenant-scoped Store、`Expected-Schema-Hash`、`Idempotency-Key` 和 Business Reason 执行发布。当前模型支持 `manual|request_only|system_managed` Assignment Mode、角色分配有效期和 `normal|elevated|privileged` 风险级别，但没有完整 Eligible/Activate/JIT 状态机；本切片不得伪造 PIM 开关。
- **外部调研与取舍：** Microsoft Entra 建议角色分配遵循 least privilege，并在规模化场景优先组管理、在具备 PIM 时采用 JIT/JEA（<https://learn.microsoft.com/en-us/entra/fundamentals/how-to-assign-roles-to-users>）；Google Cloud 把 Role 明确定义为 Permission 集合，并区分平台预定义与租户 Custom Role 生命周期（<https://docs.cloud.google.com/iam/docs/roles-overview>）。因此页面必须突出“来源、受众、风险、精确 Permission、Data Scope、成员影响”，平台/来源角色只读，租户 Custom Role 才显示编辑/停用；JIT 只记录为未来 Domainry 能力，不在当前 UI 伪实现。
- **信息架构：** `/roles` 只有一个主工作面：紧凑、服务端分页的角色表，提供 Search、Scope、Audience、Risk、Status 筛选和自定义列；点击行打开右侧 Governance Drawer，展示 Role Key/Source/Scope/Assignment Mode/Risk/Schema Hash、成员/Capability/字段权限/Guardrail/Permission Set 数量及有界成员摘要。页面不从上到下堆叠列表、详情和表单。
- **新增与编辑：** “新建租户角色”使用 Dialog，Key 创建后不可编辑；名称、描述、Audience、Assignment Mode、Risk Level 与 Business Reason 使用结构化字段。租户角色元数据编辑使用独立 Dialog。来源/全局角色不显示写入口，不能靠前端伪造为租户角色。
- **Capability 策略：** 独立宽 Dialog 按 Module/Group 搜索并展示 Permission Catalog；每条授权为 Exact Permission + 明确 Data Scope，不使用 Role Name 推导。变更先调用 Identity Impact Preview，显示受影响用户、新增/移除 Permission、高风险 Capability 和敏感字段，再填写 Business Reason 并发布；Impact 不在浏览器计算。
- **字段权限：** 禁止 JSON 文本框。使用结构化 Table 展示 Resource/Field/Visible/Editable/Masked/Audit Denial；新增/编辑字段规则使用子 Dialog，删除使用确认。发布前同样执行 Domainry 校验/影响预览并携带最新 Schema Hash，不接受未知字段、Markup 或未声明枚举。
- **危险流程：** 停用租户角色先读取 Governance Detail 与 Impact Preview，明确成员数量及权限变化，再使用 Danger AlertDialog 提交 Business Reason；平台角色、来源角色和非 Active 角色不提供停用入口。网络结果不明确时不自动重放不同 Idempotency Key。
- **状态矩阵：** Loading 使用单一 Skeleton/State；Empty 提供新建租户角色主动作；Forbidden 不调用后续 Broker；Dependency/Network Error 提供 Retry；No Matches 保留筛选条件；Stale Schema Hash 显示冲突并强制重新加载；Catalog 不可用时禁用策略发布但允许只读详情；Impact 不可用时 fail closed 禁止危险发布；Success 关闭 Dialog、清除 Business Reason/敏感临时状态并从 Source Owner 重载。
- **响应式与可访问性：** 桌面使用 Table + 右 Drawer，窄屏切换为可点击 Card 列表与全宽 Drawer；所有 Dialog/AlertDialog 必须有 Title/Description、Focus Trap、Escape/关闭与触发点 Focus 恢复；颜色不是状态唯一表达；英/中/日使用三个前端 Locale 文件，不在后端做文案国际化。
- **Identity Role Source Owner 纵向切片已完成（2026-12-10）：** `praxis-identity` Source Module 新增 `/roles`，以服务端分页角色表、Scope 筛选、窄屏 Card、Governance Drawer、新增/编辑 Dialog、结构化 Capability + Data Scope 编辑、结构化 Field Rule 子 Dialog、Domainry Impact Preview 和停用 Danger AlertDialog 交付 Role 管理；没有把 PIM/JIT、Tenant 或影响计算伪造在浏览器。全局/来源角色只读，只有 Tenant Role 暴露变更入口；Capability/Field 发布携带最新 Schema Hash、Idempotency Key 与 Business Reason。Go Adapter 只映射 Search/Governance Detail/Create/Update/Delete、Permission Catalog、Permission List/Publish、Field Permission List/Publish 和 Impact Preview，拒绝 Tenant Query/Body、未知/重复/Trailing JSON、Markup、非法枚举、跨租户 Data Scope、隐藏但可编辑字段、缺失或夹带并发头以及未声明嵌套路由；响应使用 2 MiB 有界捕获并在送达浏览器前删除 Domainry `IdentityRole.tenant_id`，同时不转发下游 `Set-Cookie`。前端使用精确字段白名单、有界 Body、固定 Audience/Path 和 React 转义，不接受原始 Field Policy JSON。Console 已删除本地 `RolesPage`、OwnerCollection Role 回退和全部 Role Mutation Client，签名 Source Module 成为该页面唯一实现。
- **Role Stage A 验收边界（2026-12-10）：** Identity/Console 的 TypeScript Typecheck、Production Build/Artifact Policy、Go 测试源码 compile-only、Vet、Build、Module Verify、Diff Gate、Bundle Digest/Manifest 一致性和变更 Secret Pattern Scan 已通过；新增 Go/TypeScript/React 测试源码覆盖 Tenant Context 响应剥离、Set-Cookie 拒绝、固定 Audience、无权限不调用 Broker、XSS/Unknown Field/非法 Scope/并发头拒绝和 Console 去重，但本次发布遵从“发布”指令，没有执行测试用例，也没有把真实浏览器三语言/窄屏/键盘/Focus 视觉验收冒充完成。`ID0-016` 继续开放，因为 Service Account、SSO、Access Policy、Device 和账号安全仍未全部下沉。
- **Identity Role 发布坐标（2026-12-10）：** `praxis-identity` 提交 `00d7535` 已发布 GitHub Release `v0.5.0`（<https://github.com/domainry/praxis-identity/releases/tag/v0.5.0>），`praxis-console` 提交 `0885dde` 已发布 GitHub Release `v0.4.0`（<https://github.com/domainry/praxis-console/releases/tag/v0.4.0>）；两个仓库的本地提交、远端 `main` 与标签解引用提交逐字一致，Release 均不是 Draft 或 Prerelease。本次仍是源码/Go Module/签名 Source Module Release，不冒充 GHCR 镜像、SBOM、签名镜像或部署 Pin 已更新。

##### Identity Service Account Source Owner Feature Design Brief（2026-12-10，先设计后实现）

- **用户任务与权威边界：** 租户管理员需要发现非人类账号，创建单一用途的 Service/Automation Account，查看组织归属、状态、凭据、角色和有效权限，并对凭据执行一次性签发、轮换、吊销，对账号执行影响预览后停用。账号、角色、Effective Access、Credential 摘要和最终授权全部由 `praxis-identity`/Domainry Identity 持有；Console 只装载模块。平台 Workload Key 是平台服务公钥身份，不得与租户 Service Account 合并成同一对象。
- **源码事实：** `domainry-identity v0.2.115` 的 User Search 只支持单字段精确等值过滤，不能正确表达 `service OR automation`；因此页面以 Service/Automation 类型切换分别执行服务端分页，禁止拉全后在浏览器伪分页。非 Human 创建响应明确不签发初始密码；Service Credential 创建/轮换只返回一次原始 Token，数据库只保存摘要，授权时精确校验 Tenant、Owner、Active/Expiry、Audience 和全部 Grant。框架当前没有可供浏览器选择的 Application Service Grant Catalog，本切片不得伪造“平台已验证”的授权目录。
- **外部调研与取舍：** Google Cloud 建议尽量避免用户管理的 Service Account Key，把私钥视同密码、禁止写入源码/二进制并执行过期轮换（<https://docs.cloud.google.com/iam/docs/best-practices-for-managing-service-account-keys>），并建议每个 Service Account 单一用途、先停用再删除、避免 Impersonation 扩权（<https://docs.cloud.google.com/iam/docs/best-practices-service-accounts>）。Microsoft Entra 建议优先 Managed Identity，其次 Service Principal，禁止用普通 User 充当 Service Account（<https://learn.microsoft.com/en-us/entra/architecture/secure-service-accounts>），并优先证书/Workload Identity、Client Secret 仅作例外（<https://learn.microsoft.com/en-us/entra/architecture/secure-best-practices>）。因此创建不出现密码；Credential 是次级兼容流程，默认 90 天到期、Exact Audience/Grant、仅一次 Reveal/Copy；页面不伪造当前合同不存在的 Federation、Managed Identity Attach 或 JIT。
- **信息架构：** 唯一路由 `/service-accounts` 使用 `Header + 安全边界说明 + 类型切换 + Search/Status Toolbar + 服务端分页 Table/Card + Right Drawer`。Drawer 内按 Identity、Credential、Role Assignment、Effective Access 分区；创建账号、签发凭据、分配角色使用 Dialog，停用/启用/轮换/吊销使用 AlertDialog，不从上到下平铺多套管理列表。
- **危险流程：** 创建强制 `service|automation` 且不返回 Human Password；签发/轮换的 Token 只存在当前 Dialog React State，关闭即清除，不进 URL、LocalStorage、日志、埋点或错误；关闭后丢失只能再次轮换。Credential 的 `application_key` 必须等于账号 ID，Audience/Resource/Action 使用结构化行、去重、有限长度且拒绝通配符。停用前读取 Domainry Impact，明确 Session/Credential 失效与业务事实保留；Role 与 Effective Access 只显示服务端结果，不按 Role Name 推导权限。
- **安全与响应边界：** Browser 固定 `praxis-identity` Audience 和 `/praxis/management/service-accounts`；Go Adapter 强制 Account Type、Path Owner 和 Application Key 一致，拒绝 Tenant/Owner 自报、Unknown/Duplicate/Trailing JSON、Markup、非法枚举/ID、Action Body 和未声明嵌套路由。普通响应剥离 `tenant_id`、`token`、`initial_password` 和下游 `Set-Cookie`；只有 Credential Create/Rotate 的精确 Schema 允许 Token，并强制 `no-store/no-cache`。
- **桌面/窄屏与状态：** 桌面使用紧凑 TanStack Table + 右侧 Drawer；窄屏改为任务优先 Card 和全宽 Overlay，Grant 行纵向排列。状态矩阵覆盖 Loading、Empty、无权限、筛选空、服务错误/超时、字段错误、跨 Tenant 等价 Not Found、并发冲突、一次性 Secret 关闭、Credential 过期/吊销和停用恢复；完整线框、取舍与 Design Review Gate 记录在 `../praxis-identity/docs/ui-design/service-account-management.md`。
- **Identity Service Account Source Owner 纵向切片已完成（2026-12-10）：** `praxis-identity` Source Module 新增 `/service-accounts`，按 Domainry 当前精确过滤能力把 Service/Automation 分为两个服务端分页视图，交付搜索/状态筛选、桌面 Table、窄屏 Card、右侧详情 Drawer、账号创建 Dialog、结构化 Audience/Grant Credential Dialog、角色分配/撤销 Dialog、Effective Access、停用影响与危险操作 AlertDialog；创建没有 Human Password，Credential 默认 90 天、最长 366 天、最多 16 个 Audience 和 64 个 Grant，不用原始 JSON 文本框。一次性 Token 仅存在当前 React State，关闭即清除，不写 URL、浏览器持久化、日志或错误。
- **Service Account 安全与 Source Owner 边界（2026-12-10）：** Go Adapter 只暴露 Search/Create/Get/DisableImpact/Disable/Enable、Credential List/Create/Rotate/Revoke、Role Assignment/Assignable Role/Effective Access，强制 `service|automation`、固定 `application_key=user_id`、精确 Audience/Grant、无通配符、到期上限、严格 JSON/Query/Path/Body/幂等与并发头。所有非 Credential 的 ID 路由先在同一 Principal 下读取 Owner 并确认其为非 Human，防止通过 Service Account Alias 对 Human User 执行停用或角色变更；Domainry 继续负责 Tenant、Permission、Data Scope、Credential Owner 和摘要存储。响应捕获限制 2 MiB，删除 `tenant_id/initial_password/must_change_password`、嵌套 Token 与下游 `Set-Cookie`；只有 Credential Create/Rotate 的精确顶层 Token 可返回，并强制 `no-store/no-cache`。Console 已删除本地 Service Account 页面、Client、硬编码菜单与 OwnerCollection 回退，只保留 Source Module `bot` 图标合同。实现时同时修复了 Role `v0.5.0` 已生成四路由而 Go 启动校验仍硬编码三路由的合同漂移，`v0.6.0` 现在对五条 Identity 路由、导航和完整 HTTP Method 集逐项 fail closed 校验。
- **Service Account Stage A 验收边界（2026-12-10）：** Identity/Console 的 TypeScript Typecheck、Production Build/Artifact Policy、Go 测试源码 compile-only、Vet、Build、Module Verify、Diff Gate、Bundle Digest/Manifest 一致性、Console 重复 Owner 扫描和本切片敏感存储/租户上下文/私钥模式扫描已通过；新增 Go/TypeScript/React 测试源码覆盖类型强制过滤、Human 路径混淆、Tenant/XSS/通配符/未知字段拒绝、Set-Cookie/Secret 剥离、一次性 Token、固定 Audience/路径和无权限不调用 Broker。按阶段纪律尚未执行测试用例，也未把真实浏览器三语言/窄屏/键盘/Focus 视觉验收冒充完成；`ID0-016`、`UI-012`、`UI-024` 与 `CLEANUP-014` 继续开放，因为 SSO、Access Policy、Device 和账号安全尚未全部下沉且 Stage B 未开始。
- **Identity Service Account 发布坐标（2026-12-10）：** `praxis-identity` 提交 `7ac392fa04ad55451d01dbcbe68addef33d97ce5` 已发布正式 GitHub Release `v0.6.0`（<https://github.com/domainry/praxis-identity/releases/tag/v0.6.0>），`praxis-console` 提交 `7b24611c479517ca03ceb39c915f3ec94013996d` 已发布正式 GitHub Release `v0.5.0`（<https://github.com/domainry/praxis-console/releases/tag/v0.5.0>）；两个仓库的本地提交、远端 `main` 与标签解引用提交逐字一致，Release 均不是 Draft 或 Prerelease。本次仍是源码/Go Module/签名 Source Module Release，不冒充 GHCR 镜像、SBOM、签名镜像或部署 Pin 已更新。

##### Identity SSO Source Owner Feature Design Brief（2026-12-10，先设计后实现）

- **根本原因与框架前置：** Console 仍完整实现 Provider、企业域名和登录策略页面，并允许输入 Client Secret、SAML 证书 PEM 与 Claim→Role 原始 JSON。更关键的是，`domainry-identity v0.2.115` 虽把 Provider Credential 以 `(tenant_id, provider_key)` 加密存储，运行期却只在启动时合并配置租户的凭据并复用全局 Provider Registry；`Authentication().Providers(query.TenantID)` 传入 Tenant Context 后仍读取同一 Registry，公开 `/auth/providers` 还返回包含 Issuer、Client ID、Redirect、Role Mapping 等管理字段的 SafeMap。数据库有 Tenant Key 不等于进程内多租户安全，Praxis Adapter 直接读表又会复制框架事实。因此本切片唯一必要的 Domainry 框架改动是：按请求 Tenant 从发布版 Repository 解析 Provider、拆分最小 Public Login Projection 与 Permission-protected Management Projection，并收敛 Provider 出站网络；完成正式 Module 发布后 Praxis 才能接入，禁止 path/replace/vendor。
- **外部调研与取舍：** OIDC Discovery 要求 Discovery `issuer`、配置和 ID Token `iss` 精确一致且元数据/JWKS 使用 HTTPS（<https://openid.net/specs/openid-connect-discovery-1_0.html>）；OAuth Security BCP 要求 Redirect URI 精确匹配、禁止 Open Redirect、Authorization Code 使用 PKCE，并推荐非对称 Client Authentication（<https://www.rfc-editor.org/rfc/rfc9700.html>）。Microsoft Entra 把 SAML Basic Configuration、Certificate、Claims 和 Test SSO 分开，并要求建立证书到期/轮换流程（<https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/add-application-portal-setup-sso>、<https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/tutorial-manage-certificates-for-federated-single-sign-on>）；生产优先证书/Federated Credential 而不是 Client Secret（<https://learn.microsoft.com/en-us/entra/identity-platform/how-to-add-credentials>）。当前 Domainry 没有 `private_key_jwt`、Federated Credential、双 Secret 或完整 Metadata rollover，本页不得伪造这些能力。
- **信息架构与交互：** 唯一路由 `/sso` 使用“登录源 / 企业域名 / 登录策略”三个任务页签，禁止从上到下堆叠多套列表。登录源使用紧凑 Table/窄屏 Card + 右 Drawer；Provider 新增/编辑使用三步宽 Dialog（协议身份、连接凭据、JIT 授权），Claim Mapping 使用结构化 Claim/Match/Role 行，不使用 JSON Textarea。企业域名新增使用 Dialog，验证使用确认；登录策略编辑使用 Dialog，关闭本地密码属于危险发布，无法证明至少存在可用企业登录和 Break-glass 时 fail closed。SCIM 属于 Service Account/Directory Provisioning，不在 SSO 页伪装成配置区。
- **敏感值与网络边界：** Browser 固定 `praxis-identity` Audience 和 `/praxis/management/sso`，不提交 Tenant、Authorization、Cookie 或任意 Callback URL。Redirect/ACS 由宿主固定生成；Secret/证书只存在当前 Dialog State，保存后清除，响应只返回 configured/Thumbprint/到期摘要。Provider HTTP 禁用环境 Proxy 和 Redirect，DNS 解析后拒绝 Loopback、Private、Link-local、CGNAT、Metadata、Multicast、Documentation 与其它特殊地址，并连接已校验 IP，防止通过 OIDC Discovery/Token/UserInfo 或 OAuth Endpoint 把 Client Secret、Authorization Code、Provider Token 发往内网。完整线框、状态矩阵与实现顺序见 `../praxis-identity/docs/ui-design/sso-management.md`。
- **Identity SSO Source Owner 纵向切片已完成（2026-12-10）：** `praxis-identity` Source Module `0.7.0` 新增 `/sso`，使用“身份提供方 / 已验证域名 / 登录策略”三个任务页签；Provider 是桌面 TanStack Table、窄屏 Card、右侧详情 Drawer 和三步宽 Dialog，Claim→Role 使用结构化行，不再暴露原始 JSON 编辑器；域名新增、登录策略编辑和域名验证分别使用 Dialog/AlertDialog。英/中/日文案继续各自保存在独立 Locale 文件，模块 Descriptor、Digest、SRI、Route、Navigation、Capability 与 Go Embed 版本逐项 fail closed 校验。Console 已物理删除旧 `IdentityPage`、Provider/Domain/Policy DTO 与直连 Client、硬编码菜单和路由，只通过签名 Source Owner Catalog 装载模块。
- **SSO Tenant/Secret/SSRF 安全边界（2026-12-10）：** `domainry-identity v0.2.116` 把 Provider 凭据从启动时全局复用改为按请求 Tenant 动态解析，公开 `/auth/providers?tenant_id=...` 只返回最小启用目录，管理列表改为精确 `auth.providers.manage_list` 权限；Provider Flow、Setup Check 和 Code Exchange 都绑定请求 Tenant。所有 Provider HTTP 禁用环境 Proxy 与 Redirect，只接受 HTTPS，先解析 DNS 并拒绝 Loopback、Private、Link-local、CGNAT、Metadata 和保留网段，再直接连接已校验 IP，并限制响应大小/超时。Praxis 管理 Alias 进一步拒绝 Query Tenant、Unknown/Duplicate/Trailing JSON、超限 Body、Markup、非法 Provider/Role/Domain、非受信 Callback、IP/保留域 Endpoint、私钥或非法证书链；Mutation 强制幂等键，Secret 只写不读，前端响应白名单拒绝 `tenant_id/client_secret/token` 等附加字段。
- **全局预登录目录补丁（2026-12-10）：** 安全修复后发现 SaaS 全局登录壳在 Tenant 尚未确定时仍会调用 Remote Browser Provider Catalog；此时列任一 Tenant Provider 都会泄漏元数据，猜 Tenant 又会形成 Confused Deputy。`domainry-identity v0.2.117` 因此在验证 Browser Application Credential 后固定返回空的预租户 Enterprise Provider 目录，并拒绝 Header/Query Tenant Selector，使本地密码与认证后的 Tenant Discovery 可以继续而不跨租户枚举。该改动只修复必要的 Domainry 框架缺口，Praxis 通过正式 Go Module 依赖消费，没有 `replace/path/vendor/go.work`。
- **SSO Stage A 验收边界（2026-12-10）：** Domainry Identity、Praxis Identity、Praxis Console 的 Go 测试源码 compile-only、Vet、Build、Module Verify、Diff Gate，以及两个 Praxis 前端的 TypeScript/Production Build/Artifact Policy、Bundle Digest/Manifest 一致性已通过；新增 Go/TypeScript 测试源码覆盖 Tenant Provider 隔离、Global Pre-tenant Catalog、Credential/Token/Tenant 响应拒绝、SSRF/Metadata/Callback/XSS/未知字段/缺幂等拒绝和固定 Audience/Path。按阶段纪律未执行测试用例，也未冒充真实浏览器英中日、窄屏、键盘、Focus 与 SRI 篡改验收完成；`ID0-016`、`UI-012`、`UI-024` 与 `CLEANUP-014` 仍因 Access Policy、Device、账号安全及 Stage B 保持开放。
- **Identity SSO 发布坐标（2026-12-10）：** Domainry Identity 的租户隔离修复提交 `04cb1a1e5a15a4e57d5f81e17c63eaef5693d759` 已发布 `v0.2.116`，全局预租户目录补丁提交 `d6024cbb4b5aefb5d65329c51514d1d481d993f0` 已发布 `v0.2.117`（<https://github.com/domainry/domainry-identity/releases/tag/v0.2.117>）；`praxis-identity` 提交 `0ca681d30d41922475acee0a98ec1b5c88f91cf3` 已发布正式 Release `v0.7.0`（<https://github.com/domainry/praxis-identity/releases/tag/v0.7.0>），`praxis-console` 提交 `288d79525145f65f7d32229d43bc5c4b441dcccd` 已发布正式 Release `v0.6.0`（<https://github.com/domainry/praxis-console/releases/tag/v0.6.0>）。本地提交、远端 `main` 和标签解引用提交已核对一致，Release 均非 Draft/Prerelease；本次仍是源码/Go Module/签名 Source Module Release，不冒充镜像、SBOM、部署 Pin 或 Stage B 已完成。

##### Identity Access Policy Source Owner Feature Design Brief（2026-12-10，先设计后实现）

- **根本原因与事实归属：** Console 原先自己实现 Access Policy 页面、Domainry DTO 和 `/api/identity/access-*` 直连，和 Descriptor 声明的 `praxis-identity` Source Owner 冲突；同一业务事实存在两套前端所有权，Shell 还能收到 `tenant_id`、数据库 ID、reviewer 和内部回执字段。Domainry Identity 已经拥有 Tenant/Data Scope、Access Report、Review、Decision、并发 Version、幂等、事务和审计，因此 Praxis 不能再建第二套 Policy Store，也不需要修改 Domainry 框架，只需在应用层发布窄化的管理别名和安全浏览器投影。
- **产品设计与外部调研：** 页面设计先记录在 `praxis-identity/docs/ui-design/access-policy-management.md`，参考 Microsoft Entra Access Review、Google IAM Role Recommendation 和 WAI-ARIA Modal Dialog。唯一主工作面是待评审项 Table/窄屏 Card；五类治理问题只做紧凑证据摘要；发起评审使用 Dialog，逐项证据和决定使用右侧 Drawer，`revoke/reduce_scope/set_expiry` 再经过 AlertDialog。Domainry 当前没有 reviewer delegation、周期计划、自动 recommendation、置信度或批量应用合同，UI 不伪造这些能力。
- **Identity Access Policy Source Owner 纵向切片已完成（2026-12-10）：** `praxis-identity` Source Module `0.8.0` 新增 `/access-policies`、`identity.access_reviews.list` 导航 Gate、英/中/日 Locale、TanStack Table、状态页签、治理摘要、创建 Dialog、评审 Drawer 和危险决定 AlertDialog。Go 管理别名只映射 `GET report`、`GET/POST reviews` 与 `POST review-items/{id}/decision` 到同进程 Domainry Handler；拒绝 Tenant Selector、未知 Query/JSON、重复字段、超限 Body、非法 ID/RFC3339/周期/决定/理由/版本和不一致的决策状态。危险决定额外要求 Header 中同一操作理由和显式确认，幂等键只由 Header 注入；Domainry 继续负责 Principal Tenant、Exact Capability、Data Scope、事务、CAS、幂等回执和审计。
- **最小披露与 AI/Token 安全边界：** 成功响应经 Go 白名单投影和浏览器严格 Parser 双层收口，只包含治理工作面所需字段；删除 `tenant_id`、数值数据库 ID、created_by/reviewer、operation ID、request fingerprint、idempotency key 和内部回执。2 MiB 有界捕获、未知字段 fail closed、`no-store`、稳定错误码和 React 文本转义防止上游把 Token、Secret、Prompt、Tool Result、审计内部字段或 Markup 带进页面、DOM、错误或遥测。该页面不接收模型输入输出，也不运行 LLM recommendation，避免把不可信 AI 文本升级成授权决定。
- **Console 所有权清理：** `praxis-console` 已删除本地 `AccessPoliciesPage`、Access Report/Review DTO、`projectClient.identity.access`、硬编码菜单和路由，只补 Descriptor 声明的 `lock-keyhole` 图标；菜单、直达路由、Audience、Path 和 Capability 由签名 Source Module 合同驱动。Console 不再转发或理解 Access Policy 业务数据。
- **Access Policy Stage A 验收边界（2026-12-10）：** Identity 前端 Typecheck/Production Build、Go `go test -run '^$' ./...` compile-only、`go vet ./...`、Console Production Build 和两仓 Diff Gate 通过；Go alias、严格浏览器边界和 React 页面测试源码已写但按阶段纪律未执行。Builder 全仓静态门禁仍被历史 Members/Organizations/Roles/SSO/ServiceAccounts/WorkloadKeys 原生控件、旧 class client、缺统一 `project-client.ts` 和 4 处 11px 字号阻塞；当前 Access Policy 页面/client/UI primitive 没有新增告警。真实 Runtime、三语言桌面/窄屏/键盘、篡改攻击与全量测试留到 Stage B；`ID0-016`、`UI-012`、`UI-024` 和 `CLEANUP-014` 仍因 Device、账号安全及最终验收保持开放。
- **Identity Access Policy 发布坐标（2026-12-10）：** `praxis-identity` 提交 `181b444c483aa44757f6e75fd3b185f730244b88` 已发布正式 Release `v0.8.0`（<https://github.com/domainry/praxis-identity/releases/tag/v0.8.0>），`praxis-console` 提交 `7f1849ced3ca44229f86330224ca620f231fe88b` 已发布正式 Release `v0.7.0`（<https://github.com/domainry/praxis-console/releases/tag/v0.7.0>）。远端 `main` 与 annotated tag 已核对；Release 不是 Draft/Prerelease。本次是 Stage A 源码和签名 Source Module 发布，不冒充容器镜像、SBOM、部署 Pin 或 Stage B 已完成。
- **Console 可信 Source Owner Catalog/Loader 已建立：** `praxis-console` 启动时只从不可写、非符号链接部署文件读取完整 Catalog、Detached Ed25519 Signature 和固定 Public Key；三项全缺得到空 Catalog，部分配置、签名/合同/版本/Entry/Digest/SRI/导航/API/Capability 漂移全部 fail closed。部署签名工具不生成或提交密钥，重新读取 Source 描述和真实 Bundle 校验 SHA-256，并要求 `0600` 私钥属于固定公钥，只向全新 `0700` Staging Directory 写入 Catalog/Signature 后用生产 Loader 自验证。Shell 以 Human Bearer 读取 Catalog、按 Identity Capability 同时生成菜单和直达路由，用原生 SRI Module Script 装载并核对 Registry 身份；模块只收到冻结的 Locale/Capability/Fetch Broker，Broker 捕获可信浏览器原语并收窄 Audience/Method/Path/Header，Bearer 只在闭包内注入。Meta CSP 与 Production Build Gate 拒绝 Blob/Data Script、跨源 Connect、Inline/Non-module Script、Source Map 和私钥标记。后续边界加固又拒绝模块占用 Shell 自有 `/overview` 路由、拒绝 `%25` 触发的双重编码路径穿越，并给“脚本加载成功但没有注册模块”增加 15 秒失败超时；浏览器解析和后端签名目录同时拒绝保留路由，避免只在一侧校验。命令面板另删除了 Dialog 与页面各自异步抢焦点的竞态，方向键焦点不再被后到的回调拉回输入框。Console 40 项 Frontend Test、TypeScript、Production Build/Policy Gate、Catalog/HTTP/Signer Go Test、Go Vet/Build、架构门禁与真实 Identity Bundle 跨仓签名已通过；真实 Chromium SRI 篡改验收因本次本地浏览器控制不可用尚无证据，统一 Edge 的响应头/制品发布/回滚也未实现，因此 `UI-004/038/040/041` 保持开放。
- **Console 已移除静态 Domainry Knowledge 前端供应链（2026-12-09）：** Shell 删除 `@domainry/knowledge-ui`、内置 `KnowledgePage`、Knowledge Transport、硬编码菜单和全局搜索 DTO；Knowledge 菜单今后只能来自签名 Source Owner Catalog。根本原因是 `v0.1.127` 发布包把 DOMPurify、ExcelJS/Unzipper、PPTXGenJS/Image Size、Mermaid/Excalidraw 等完整编辑器依赖预打包进 Console 同一 JavaScript Realm，官方 npm 审计得到 27 条漏洞（15 High），Console 端 `overrides` 无法修复已经嵌入发布包的代码。移除后减少 850 个安装包，官方 Registry Audit 为 0；隔离副本中 TypeScript、40 项 Frontend Test、Production Build/Policy Gate 和架构门禁通过。`UI-018` 仍保持开放，因为 `domainry-knowledge` 自己发布的签名 Source Owner Module、统一 Edge 制品和真实浏览器验收尚未完成；本项不以隐藏/删除菜单冒充 Knowledge 功能交付。
- **Console Go 可达漏洞已清零（2026-12-09）：** 固定 `govulncheck v1.10.0` 使用 2026-12-04 的官方 Go Vulnerability Database 离线调用图，首次确认 19 个可达漏洞：Go 1.27.1 标准库 15 个、OpenTelemetry 1.45.0 两个、`crewjam/saml v0.5.1` 一个、`vitess v0.23.3` 一个；另外四个仅停留在导入包/依赖模块，未冒充可达问题。根本原因是 Console 的 `go.mod` 仍固定旧工具链与旧传递依赖，而 HTTP、SAML、Telemetry 和 SQL Parser 的漏洞符号确实在 Console 入口调用链上。现已升级到 Go 1.27.4、OTel 1.47.0、SAML 0.5.2、Vitess 0.23.9、`x/net v0.63.0` 与 `x/crypto v0.60.0`，复扫为 `No vulnerabilities found`。`go mod verify`、`go test ./...`、`go test -race ./...`、`go vet ./...` 和 `go build ./...` 均通过；除只下载官方数据库和正式模块制品外，扫描与验证在断网、空环境、源码只读、Module Cache 只读且仅独立 Scratch 可写的 macOS Sandbox 中执行。
- **Console 自有命名与当前工具链验证已收口（2026-12-09）：** Go Module、内部 Import、Binary、Container Entrypoint、版本 Build Arg、Frontend Package、Shell Contract、设备数据库/注册上下文和本地开发标签已从 `domainry-console` 一次性改为 `praxis-console`，不保留旧名双读；源码门禁确认不再出现 `domainry-console`、`Domainry Console` 或 `DOMAINRY_CONSOLE_VERSION`。Go 1.27.4 下架构门禁、全量 Test、Race、Vet、Build、`govulncheck` 和 Diff Gate 通过；Frontend 在项目声明的 Node 24 Alpine 容器中以官方 Registry 完成干净安装与 Audit 0，41 项测试通过、1 项显式 Runtime 验收跳过，TypeScript 与 Production Build/Policy Gate 通过。该证据只证明 Console 自有身份和锁文件健康，不掩盖仍存在的 Code/Identity/Monitoring 下沉债务、其他 `DOMAINRY_*` 配置及未执行的真实 Runtime Browser 验收，因此 `L0-008/CLEANUP-013/015` 保持开放。
- **Identity/Usage Source Owner Shell Contract 漂移已修复（2026-12-09）：** Console Loader 已只接受 `praxis-console-shell-v1`，但 Identity 与 Usage 的生成脚本、嵌入 `module.json` 和 Go 启动校验仍固定 `domainry-console-shell-v1`，导致两个已完成的模块在真实 Catalog 装载时必然 fail closed。三处事实源已在两个服务中同时统一为 Praxis 合同；Node 24 Alpine 隔离构建分别通过 Identity 12 项与 Usage 16 项前端测试、Typecheck、Production Build、官方 npm Audit 0，并逐字节确认生成的 Descriptor/Bundle 与仓库嵌入制品一致；两个服务的 Go 全量 Test、Race、Vet 和 Build 通过。该修复恢复现有纵向切片的可装载性，不代表统一 Edge、Catalog 发布与真实浏览器 SRI 验收已经完成，`UI-004/038/040/041` 继续开放。
- **Gateway 退役静态 Caller 配置已从仓库清除（2026-12-09）：** 生产入口早已删除静态 Caller Token Registry，但仓库仍留下 `service-callers.example.json`、忽略的 `config/service-callers.json`/`config/tokens` 和旧 `domainry-model` Binary 名，形成可被部署人员误接回来的相反文档。无生产代码引用的示例与 Token 目录约定已物理删除，忽略项改为当前 `praxis-llm-gateway` Binary；源码扫描无旧 Caller/Token 配置，JSON/Go 全量 Test、Vet、Build 与 Diff Gate 通过。Compose/Helm 中独立存在的旧静态 Caller 挂载仍由 `ID0-010/011/015` 与 `CLEANUP-016/019/020` 跟踪，不能用本仓清理冒充部署完成。
- **Console 已物理退出 Guard/Model/Secret 管理面（2026-12-09）：** Console 原先同时持有三个长期 Token 文件、通用 `/api/sources/*` 和专用 `/api/guard/*` BFF、业务 DTO、Model/Secret/Guard 页面、硬编码菜单、企业搜索、Guard Action 定义与管理员默认权限；这让 Shell 成为可替 Tenant 调用 Source Owner 的 Confused Deputy。上述代码与配置已全部删除，Overview 在 Owner 模块未连接时只报告 `not_connected`，不以 0 或已配置冒充权威事实。架构 Gate 物理禁止四个退役文件以及静态 Endpoint/Token、旧路由和 Client API 回流；Go 全量 Test/Race/Vet/Build、`govulncheck` 0、Node 24 官方 npm Audit 0、40 项 Frontend Test、TypeScript、Production Build/Policy Gate 与 Diff Gate 通过。Secret 自有模块现已交付并完成真实 Catalog 签名验收，因此 `UI-011` 已完成；`UI-013/015` 仍等待 Gateway/Guard 自有模块，`CLEANUP-015` 仍被 Model/Guard/Monitoring/Identity/Code 等 Console 残留阻塞，Compose/Helm 的正式同源发布也没有借此冒充完成。
- **Identity 前端技术与公开材料合同已补齐：** Workload Key 模块现使用正式 Tailwind CSS/PostCSS 构建链，关闭 Preflight，并把 Utility 组合进模块自有 `.pi-*` 语义类，避免 Source Owner 模块重置 Console 壳样式。响应边界严格接受后端实际生成的 43 字符 Base64URL SHA-256 Thumbprint、合法 Authorization Revision 和 Grant 段；真实 Chromium 五张证据已用该格式重做。页面能拒绝 PEM/OpenSSH 私钥文档，但不虚假承诺能区分原始 32 字节 Ed25519 私钥 Seed 与公钥，操作员必须在工作负载/HSM 边界导出公钥。
- **Workload Key 管理面验证证据：** `go test -race ./...`、`go vet ./...`、`go build ./...`、`go mod verify` 和固定 `govulncheck v1.10.0` 已通过；调用图为 0 个可达漏洞（依赖模块中 3 个未调用漏洞不冒充可达问题）。相同 Test/Race、Vet、Build 另在 macOS 系统沙箱中以空环境、断网、源码只读、Module/SumDB Cache 只读和独立 Scratch 写入通过，并实测 AWS Credential、Kubernetes Config、Codex Auth、SSH Config 与网络读取均被系统层拒绝。静态架构 Gate 同时确认 Domain/Handler 不导入 HTTP、SQL、ORM 或 Runtime Binding，仓库无 `go.work`、vendor、`replace`、通配 CORS 和新增 Token/Secret 日志输出。
- **Control Workload Key 消费边界已加固但尚未接入 Binary（2026-12-09）：** `praxis-control` 的独立 Rust `ServiceIdentityClient` 原先存在四个真实缺陷：私钥使用 `Lstat → read_to_string` 形成检查后替换窗口，`Debug` 输出宿主私钥路径，Reqwest 默认继承代理环境，Identity 响应先整包读入再在 64 KiB 处做事后检查；全局 Cache Mutex 还跨网络请求持锁并且无容量上限。现在私钥由独立 `secure_file` 边界读取：Unix 使用 `O_NOFOLLOW|O_CLOEXEC`，拒绝多硬链接、group/other 权限、可写父目录和超限文件，文件与父目录身份/权限/大小/修改状态在打开及读取前后必须一致，非 Unix fail closed；编码、解码、Keypair、响应正文和短期 Token 使用可清零内存。Client Debug 隐藏私钥路径，HTTP 禁用 Proxy/Redirect，只接受 Origin Endpoint、精确 `200 application/json`、无 Content-Encoding 和真正流式有界响应；响应进一步校验 Token 长度/空白、Authorization Revision、Tenant/Application/Audience/Grant/Assurance/TTL。Cache 不再跨网络持锁，过期项主动清理且最多 8192 项。负向测试覆盖宽权限、多硬链接、符号链接、可写父目录、超限私钥、路径泄漏、带路径 Endpoint 和未知长度分块超大响应；Go/Rust 签名载荷仍由同一固定向量锁定。Control 全量 14 项测试、Format、严格 Clippy、Build 和 Diff Gate 通过。该 Client 尚未接入 Runtime Start，因为消费端仍固定旧 `praxis-protocol` 发布版；不得用 path/replace/vendor 绕过发布门槛，也不能把本次安全加固宣称为生产 Service Identity 已接线。
- **Control 命名已局部收口（2026-12-09）：** `praxis-control` 的 Cargo Package/Lock、CLI、默认数据目录、Container Build/User/Binary、模型/Console Context/Node Enrollment 和硬配额能力标签已统一为 Praxis 命名；`praxis-console` 的 Control Endpoint/Context Key 配置、Issuer、错误文本和 README 同步使用 `PRAXIS_CONTROL_*`/`praxis-console`，不保留旧环境变量双读。Control 已物理删除 Conversation Context 签发端点和 Ed25519 私钥配置，README 明确它不代理 Prompt/Steer。Control 6 项 Rust 测试、Clippy `-D warnings`、Build，Node 29 项测试/Clippy/Build，以及 Console 全量 Go Test/Vet/Build 和三仓 `git diff --check` 均通过。远端 v2.8 协议坐标、`CONTROL_PRINCIPAL_AUDIENCE` 和旧 Console HMAC 仍是发布门槛后的待删除路径，因此 `CLEANUP-006/007/008/013/016` 均保持开放。
- **Node 旧 Relay 数据面已物理删除（2026-12-09）：** `praxis-node` 删除 v2.8 WebSocket Supervisor、AES-GCM 密文代理、Runtime Access Ticket 缓存和 `aes-gcm`/`tokio-tungstenite` 直接依赖；注册、Heartbeat 和本地快照固定上报 `supports_encrypted_relay=false`，不再读取 Control 响应中的旧 `relay` 字段。源码门禁拒绝恢复 `RelayAccess`、`RelayTunnelMessage`、旧域分离串和 WebSocket 实现。29 项单元测试 + 1 项退役路径门禁、Format、Clippy `-D warnings` 和 Build 通过。该删除只收缩攻击面，不代表 v3 Identity Ticket、Runtime Principal 和 `ConnectRelayCommand` 已接线，因此 `ID0-013` 保持开放。
- **Control 旧 Relay HMAC 已物理删除（2026-12-09）：** `praxis-control` 已删除 `RelayIssuer`、`src/relay.rs`、`--relay-public-url`、`--relay-node-url` 和 `PRAXIS_RELAY_SHARED_SECRET` 读取，不再因为远端 v2.8 DTO 仍有可选 Relay 字段就保留不安全签票器；Node 注册、Heartbeat 和 Workspace Connection 在 v3 正式接线前明确返回 `relay=None`。新增 Source Gate 扫描全部 Control Rust 生产源码并拒绝共享密钥、旧 CLI 与签发器重现；Control 7 项测试、严格 Clippy、Build、Format 和 Diff Gate 通过。该删除只消除了旧攻击面，尚未实现 Identity Purpose Ticket、Node Tunnel 或 Client Proxy，因此 `ID0-013/I1-019/I1-020/I1-023` 继续开放。
- `praxis-protocol` 已建立 Runtime 身份链、Relay 路由和“一用户一个 Runtime”唯一强类型 `v3.0.0` 契约：新增不可由 Runtime/前端自报的 `RuntimeOwnerKey`，`RuntimeLease`、`Runtime`、Snapshot 和 Migration 不再绑定 Workspace；`RuntimeBootstrap v14` 只包含 Runtime/Owner 身份、短期 Access Secret 与一次性 `RuntimeIdentityBootstrap`，Workspace/Repository/Coding Agent/Model 改由 Ready 后的 `RuntimeWorkspaceCommand::Ensure` 单独附加。Workspace/Environment 管理创建 DTO 已删除 Tenant/User/Role/Runtime Owner 自报字段，Control 必须从已验证 Principal 派生。旧 Relay HMAC 类型已替换为互不兼容的 Identity Ticket 类型，Runtime 私钥不存在于协议中。Rust、npm、TypeScript 和全新 `schemas/v3` 同源生成；冻结 v2 Schema/Compatibility 制品不被 v3 生成器覆盖；未创建 Tag、Commit 或推送。
- 已增加跨 Tenant、错误 Audience、过期 Token、Bootstrap 未知/错误 Secret 等价响应、Bootstrap 重放、Runtime Key 替换、请求能力扩权、条件策略降级、旧 Authorization Revision、Ticket 错误 Audience、签名旧 Key 撤销、数据库 DSN 脱敏、SQLite/PostgreSQL/MySQL 方言合同等负向测试；公共 Service Principal Verifier 另覆盖错误 `alg/typ/kid/crit`、未知 JWT Header/Payload、真实签名字节篡改、错误 Grant/Subject/Audience、宽松/重复 Authorization Header、危险 JWKS 文件和失败热更新保留旧 Key。当前 `go test ./...` 与 `go vet ./...` 均在断网、空环境、源码只读、禁止读取用户目录的 macOS Sandbox 中通过。
- `praxis-protocol` 的 20 个密钥脱敏/Strict DTO/自报身份拒绝/旧字段拒绝/执行事实/命令幂等契约单元测试、v3 Schema/TypeScript 生成一致性、TypeScript Build、冻结 v2 Compatibility、Format、Build 和 `cargo clippy --all-targets --all-features -- -D warnings` 是阶段切换前的历史验证记录；Relay 的验票与路由安全测试也曾通过。`v3.0.0` 已于 2026-12-09 正式发布，但 `I1-019/020/023` 仍不勾选：Control、Node、Runtime 消费端仍固定远端 `v2.8.0`（Relay 为远端 `v2.7.0`，只复用未变的 Tunnel Frame）；必须逐端切换正式包依赖，不能用跨仓库 path 依赖、vendor 或并行兼容字段绕过发布边界。
- Service Identity 新增 Domain/Handler/Signer/SQL/HTTP/Composition 测试，覆盖签名篡改、错误 Audience/Grant/Tenant、Nonce 重放、未知 Key 等价响应、部署文件扩权冲突、Strict JSON、无 CORS、私钥文件权限/符号链接、Token 日志脱敏、SQLite 全链路及 SQLite/PostgreSQL/MySQL Schema 方言；`go test ./...` 与 `go vet ./...` 已在断网、空环境、仅 Go Module Cache 和源码可读、源码只读/临时目录可写的 macOS Sandbox 中通过。Control 当前全量 14 个测试以及 `cargo clippy --all-targets -- -D warnings` 通过；其中后续增加的 Service Identity、Coding Agent 和旧 Relay HMAC Source Gate 是普通环境验证，原有 Sandbox 证据仍只覆盖此前 6 项，不把普通环境运行冒充为新的 Sandbox 证据。
- **Identity 密钥/信任文件竞态已收口（2026-12-09）：** 原先 Workload 私钥和 Service/Runtime JWKS Trust Bundle 使用 `Lstat → os.Open → SameFile`，但没有验证父目录；攻击者若能改写父目录，可在检查与打开之间把原路径替换成指向原 inode 的符号链接，`SameFile` 仍可能通过。`praxis-identity` 现以共享 `securefile` 边界读取 Workload 私钥、Service/Runtime Signing Key、Previous Verification Key、JWKS Trust Bundle 和部署 Workload 注册文件：Unix 使用 `O_NOFOLLOW|O_CLOEXEC`，Windows 打开 Reparse Point 本身，父目录拒绝 group/other 写，打开前后必须保持同一文件身份、权限和大小，并执行有界读取。新增负向测试覆盖最终符号链接、私钥宽权限、可写父目录和超限文件；目标包测试与 `go vet ./...` 已通过。该加固不等于 Go Module 已发布，Gateway/Secret/Usage 仍禁止使用本地 Path/Replace/Vendor 接入。
- **Identity 已进入正式镜像与部署集合（2026-12-09）：** `praxis-identity` 新增只构建 Go `cmd/runtime` 的非 root Containerfile，并在原唯一应用端口提供低敏 `/live` 与数据库 `/ready`；`praxis-deploy` 的 Bake、Compose 和 Helm 已加入 Identity。Compose 开发配置固定单一 SQLite、`admin@example.com / Domainry!123 / must_change_password=false`，只把 `31810` 发布到宿主 Loopback；Control 仅在显式 Development 模式下允许精确 DNS 名 `identity` 的 HTTP Endpoint，仍拒绝任意明文主机、Metadata、Link-local、CGNAT、Loopback 混淆和生产降级。Helm 生产配置从 Secret 文件读取密码/JWT/Data/Operations/Runtime Signing Key，Init Container 以同一非 root UID 复制到内存 `emptyDir` 并收敛为 `0600`，主容器只读根、无额外 Capability；数据库配置可选 SQLite/PostgreSQL/MySQL。真实 Identity Discovery 与 Control 启动链已验证成功；Service/Runtime Identity Go Module 的发布阻塞已由 `v0.2.0` 关闭，但 Console 登录、全部消费者接线和最终跨服务验收仍开放，`ID0-003~007/009/015/016` 与 `UI-012` 不能仅因发布版本而提前完成。
- **Identity 当前源码复核已替代早期未接线结论（2026-12-10）：** `praxis-identity` 提交 `aff533c` 通过正式 `domainry-identity v0.2.115` Module 同进程拥有 Tenant、Organization、User、Membership、Role、Capability Catalog 和 Authorization Revision；该发布版 Module 已实现本地密码/Session/Refresh/TOTP、OIDC Authorization Code + PKCE/State/Nonce/JWK/强制 Provider 策略及严格 SAML Assertion/Audience/Recipient/InResponseTo/时钟/Replay 边界。Praxis Service Workload 账本只保存 Tenant/Application/Subject/Key ID、Ed25519 公钥、精确 Audience+Grant、授权摘要、状态与 Nonce 摘要，不保存私钥或可用 Client Secret；交换所得 `praxis-service+jwt` 最长五分钟并签名绑定 Service、Tenant、Audience、Exact Grant、Authorization Revision 和 Workload-Key Assurance，Body 自报 Tenant 无法改变签名范围。因此 `ID0-003/005/006/009/010/011` 完成。
- **Holder-of-Key Ticket 已完成实际消费链（2026-12-10）：** 早期“Control/Node 尚未消费 v3”的记录已经过时。Identity、Control `6dda450`、Node `275d999`、Relay `2b659b8` 与正式 Protocol `v9.0.1` 已接通 Runtime Principal 和 `relay_node_tunnel|relay_client_proxy|control_runtime` Ticket；Ticket 最长两分钟，绑定 Tenant/User/Runtime/Node/Route/Purpose/Audience/Authorized Party/Authorization Revision 与 `cnf.jkt`，Relay 还要求 10 秒 DPoP Proof 并原子消费 Ticket/Proof JTI。Control、Node、Relay 不能自行签票或扩大 Identity Grant，因此 `ID0-013` 完成。
- 仍未完成：`ID0-004` 缺 WebAuthn 与完整认证策略验收，`ID0-007` 缺独立 break-glass 管理员全链，`ID0-014` 缺统一 Revocation Event 分发，`ID0-015` 仍需逐 Source Owner 完成同一消费 Gate，`ID0-016` 还缺 Device 与账号安全页面，`ID0-017` 的统一攻击矩阵只存在分散测试源码。Identity 整体尚未完成，不能用已完成的签发链或 Organization/Member/Role/Service Account/SSO/Access Policy 单页代替这些剩余能力。

### SEC0：管理端提交接口统一安全中间件

根本原因：Model、Usage、Secret、Guard、Identity、Monitoring、Control 等管理写接口将由各 Source Owner 直接暴露给 Console 前端模块。如果各服务继续独立解析静态 Token、随意开放 CORS 或只在页面隐藏按钮，攻击者可以通过错误 Audience、跨 Tenant 请求、CSRF、Origin 反射、存储型 XSS 或直接 API 调用绕过管理边界。

- [x] SEC0-001 建立语言无关 `ManagementEndpointSecurityPolicy`，端点必须声明 Kind、Audience、Exact Permission、Assurance、Body Limit、Content Type、CORS Policy、CSRF Policy、DTO Content Policy、Idempotency 和 Audit Event。
- [ ] SEC0-002 路由注册默认拒绝：任何管理 `POST/PUT/PATCH/DELETE` 或写语义 Action `POST` 缺少上述声明时，服务启动/测试失败，不能退化成“Authenticated 即可”。
- [ ] SEC0-003 Go 服务集成发布版 Identity HTTP Middleware 与 Management HTTP Security Package；Rust/Axum 服务集成等价发布 Crate；禁止在各仓库复制粘贴实现或 vendor 源码。
- [ ] SEC0-004 Go/Rust 两种实现共享 Conformance Fixtures，输入同一 Method/Header/Origin/Token/CSRF/DTO Case 必须得到相同状态码、稳定错误码和安全 Header。
- [ ] SEC0-005 Authentication 严格验证唯一 Authorization Header、Bearer Scheme、Signature、Algorithm、Issuer、Key ID、Audience、Expiry/NotBefore、Authorization Revision 和 Principal Type；重复 Header、空 Token、非 Bearer Scheme 和算法降级全部拒绝。
- [ ] SEC0-006 Authorization 使用稳定 Exact Capability，不使用 Role Name、Role Union、前端菜单或路由名推导权限；高风险管理动作额外验证 MFA/Device/Assurance。
- [ ] SEC0-007 Middleware 从已验证 Principal 建立 Tenant Context，Body/Path/Query 中的 Tenant 只能作为目标并必须与 Principal/Data Scope 一致；不一致时在查询或写入前拒绝。
- [ ] SEC0-008 Handler 事务内继续验证目标记录 Data Scope、Owner/Grant、关系、状态机、Expected Version 和幂等；禁止把入口 Middleware 当成完整领域授权。
- [ ] SEC0-009 每个 Browser Management API 配置精确 `scheme://host:port` Origin Allowlist；拒绝 `*`、`null`、Origin 反射、后缀匹配、用户信息、非批准 Scheme 和配置为空时的隐式放行。
- [ ] SEC0-010 CORS Method/Header/Expose Header 从实际路由 Allowlist 生成，不使用 `Any`；Credential 模式返回精确 Origin 和 `Vary: Origin`，未批准 Origin 的管理写请求在服务端直接拒绝。
- [ ] SEC0-011 Internal Service、Runtime、Provider、Relay、Ops 接口默认不返回 CORS Header；删除 Relay 全局 `Any` CORS，确需浏览器 Relay 时使用 Ticket 绑定的精确 Origin Contract。
- [ ] SEC0-012 Cookie Session 的管理写请求验证可信 Origin、必要的 Referer 和与 Session/Tenant 绑定的 CSRF Token；Token 在登录、Tenant 切换、Session Refresh 和 Assurance 提升时轮换。
- [ ] SEC0-013 Session Cookie 设置 `Secure`、`HttpOnly`、明确 `SameSite`、窄 Domain/Path 和 Max-Age；CORS 不替代 CSRF，GET/HEAD 不允许产生业务写副作用。
- [ ] SEC0-014 Bearer 管理路径的 Access/Refresh Token 不进 LocalStorage、URL、DOM、错误响应或日志；Shell Fetch Broker 只向声明的 API Audience 附加短期 Token。
- [ ] SEC0-015 所有管理提交只接受明确 Content-Type，使用真实 Body Hard Limit、Strict JSON/DTO、拒绝 Unknown Field、Trailing JSON、Duplicate Security Header、NUL/非法 Unicode 和不允许的方法。
- [ ] SEC0-016 定义管理字段类型 `OpaqueID/Enum/PlainText/URL/Markdown/RichText/Code/Template/Query/Secret`；每个 DTO 字符串字段必须有明确语义，不能用一个全局 Sanitizer 猜测。
- [ ] SEC0-017 PlainText 字段执行长度、Unicode、控制字符和“禁止 Markup”验证；发现 HTML 标签时返回稳定 Validation Error，不静默删除或改写用户输入。
- [ ] SEC0-018 URL 字段结构化解析并按用途限制 Scheme/Origin/Host；默认拒绝 `javascript:`、危险 `data:`、内嵌 Credential、控制字符、协议相对 URL 和未批准跳转目标。
- [ ] SEC0-019 Markdown/RichText 只有真实需求存在才启用成熟 Parser + Allowlist Sanitizer；禁止正则清洗、黑名单 Tag/Attribute 和未 Sanitized `innerHTML`/`dangerouslySetInnerHTML`。
- [ ] SEC0-020 Code/Template/Query 字段不做 XSS 清洗，只做领域语法、大小、权限和资源限制；前端必须使用 Text/Code Viewer 渲染，不能作为 HTML 执行。Prompt、代码、Diff、工具结果和 Provider Payload 不进入本中间件。
- [ ] SEC0-021 Secret 字段作为不透明敏感值，不做回显、错误反射、遥测或 Audit 正文；内容策略不得把 Secret 复制到 Sanitization 日志。
- [ ] SEC0-022 API 响应固定正确 JSON Content-Type、`nosniff`、`no-store`、`Referrer-Policy` 和适用 `Permissions-Policy`；错误只返回稳定 Code/安全参数，不反射恶意输入、内部栈或 Token。
- [x] SEC0-023 Console/Module 静态资源由 Edge 设置严格 CSP、`object-src 'none'`、`base-uri 'none'`、`frame-ancestors`、SRI/Content Digest；可行时启用 Trusted Types，HSTS 由 TLS Edge 统一强制。
- [ ] SEC0-024 管理写接口统一 Rate Limit、Idempotency-Key、Expected Version 和 Security Audit；认证/授权/CORS/CSRF/内容策略拒绝只记录低敏稳定原因，不记录 Body、Token 或 Secret。
- [ ] SEC0-025 建立服务路由矩阵，逐项覆盖 `praxis-identity`、Control、Gateway、Secret、Usage、Guard、Monitoring 的每个管理写接口；Node/Relay 无 Human 管理写路由时明确标注 Not Applicable，而不是伪造中间件完成。
- [ ] SEC0-026 建立负向测试：错误/重复 Authorization、错误 Audience/Principal Type/Permission/Assurance、跨 Tenant、直接 API、Origin 后缀/反射/null、Preflight 绕过、CSRF、Stored/Reflected/DOM XSS、危险 URL、错误反射和 CSP/SRI 篡改全部稳定拒绝。
- [ ] SEC0-027 建立正向回归：管理 PlainText/URL/Markdown 按声明工作，同时包含 `<script>`、JSX、HTML 和攻击样例的合法 Code/Prompt/Tool 数据仍原样通过自己的非管理数据面，不被误清洗。

实施记录（2026-12-10）：`praxis-protocol v9.1.0`（Rust/TypeScript 标签 `v9.1.0`、Go Module 标签 `go/v9.1.0`，提交 `c1fc1f7`）已正式发布语言无关 `praxis-management-endpoint-security-v1`。Rust、Go、JSON Schema 和 TypeScript 同源声明 Endpoint Kind、Method/Path、Audience、Exact Permission、Assurance、Bearer/Cookie Credential、Exact-Origin CORS、CSRF、Body/Content-Type/Strict JSON、逐字段 Content Kind、Idempotency、Expected Version、Rate Limit 和成功/拒绝 Audit Event；注册表验证器拒绝空策略、重复 Policy ID 和重复 `Method + Path` 所有权。Exact-Origin 不能用 `*`、`null`、用户信息、路径、Query/Fragment 或空列表冒充配置；共享 Fixture 当前只锁定 Rust/Go 的策略有效性判定，不冒充已完成请求级 Conformance。Stage A 发布门禁通过 Rust 全目标 Check、严格 Clippy、Go 测试源码编译、TypeScript Build、生成物一致性和 Diff Check，未提前执行测试用例。因此本记录只关闭 `SEC0-001`；真实路由启动时缺策略即失败、发布版 Go/Rust 中间件、请求/响应 Conformance Fixtures 和逐服务接入仍由 `SEC0-002~027` 保持开放。

共享 Go 执行包发布记录（2026-12-10）：`praxis-protocol v9.2.0`（Rust/TypeScript 标签 `v9.2.0`、Go Module 标签 `go/v9.2.0`，提交 `5049a65`）已正式发布 `go/managementhttp`。v9.2 为策略补齐 `requireOrigin`、Cookie CSRF Header Name、Query Allowlist 和字段 Required 语义；共享注册表要求所有声明策略都绑定 Handler 后才能取得可服务 Handler，并统一执行精确 Method/Path、Exact-Origin/Preflight、唯一 Bearer 或 Cookie+Session-bound CSRF 请求形状、禁用自报身份/Forwarded Header、Query/Body/Idempotency/If-Match 边界和安全响应头。`DecodeStrictJSON` 使用真实硬上限，拒绝 Unknown/Trailing/Duplicate JSON，再按 `OpaqueID/Enum/PlainText/URL/Markdown/RichText/Code/Template/Query/Secret` 语义验证字符串字段；PlainText 拒绝控制字符和 Markup，Markdown/RichText 在没有成熟 Allowlist Sanitizer 前 fail closed，而 Code/Template/Query/Secret 不做会损坏 Coding 事实的 XSS 清洗。拒绝观察器只能收到 Policy/Audit Event、Method、稳定 Reason、Origin SHA-256 和低敏 Principal Facts，不接触 Request、Authorization、Cookie、Body、Secret、Prompt、代码或 Tool Result。新增 `management-http-request-v1.json` 固定缺 Origin、Origin 后缀伪造、重复 Authorization 和 PlainText Markup 的 Go 请求语义；Rust/Axum 尚未消费该 Fixture，因此 `SEC0-004` 仍开放。Stage A 通过 Rust 全目标 Check/Clippy、Go 测试源码编译/Vet、TypeScript Build、生成一致性、Module/Diff Gate，未执行测试用例。

共享无 Body 写动作修复（2026-12-10）：`praxis-protocol v9.3.0`（Rust/TypeScript 标签 `v9.3.0`、Go Module 标签 `go/v9.3.0`，提交 `503c4a4`）已正式发布。根因是 v9.2 的策略模型允许 Mutation 声明空 Body，但 Go 执行器把所有非 GET 都强制为 JSON Body，导致 Connection Revoke/Pricing Retire 这类合法 Action 无法消费共享包。v9.3 按已验证策略分支执行：有 Body 写动作继续强制唯一 JSON Content-Type、真实 Hard Limit 和非空 Body；无 Body 写动作反而拒绝任何 Content-Type/Body，Preflight 只公布实际需要的 Authorization/Idempotency/If-Match Header，不伪造 Content-Type。新增测试源码覆盖无 Body Action 成功、夹带 Body 拒绝和精确 Preflight；Rust/Go/TypeScript 版本与生成物同步，Stage A 通过 Rust Check/Clippy、Go 测试源码编译/Vet、TypeScript Build、生成一致性、Module/Diff Gate，未执行测试用例。

共享 Rust/Axum 执行包发布记录（2026-12-10）：`praxis-protocol v9.4.0`（Rust/TypeScript 标签 `v9.4.0`、Go Module 标签 `go/v9.4.0`，提交 `cd014b3`）已正式发布可选 `management-axum` 模块。Rust 注册表与 Go 一样要求所有声明策略绑定 Handler 后才能启动，并统一执行 Exact-Origin/Preflight、唯一 Bearer 或 Cookie+CSRF 形状、禁止自报身份 Header、Query/Body/Idempotency/If-Match、Strict/Duplicate JSON、逐字段 Content Kind、安全 Header 和低敏拒绝观察器；同一 `management-http-request-v1` 请求 Fixture 已进入 Rust 测试源码。JSON Pointer 增加数组通配符 `/*/`，使 Attachment、Rule 等数组 DTO 不需要服务复制校验器。Stage A 仅运行全目标 Check、严格 Clippy、Build 与生成/Diff Gate，没有提前执行测试用例；跨语言 Fixture 的真实执行仍留到 Stage B，所以 `SEC0-004` 不提前关闭。

递归 Query 字段修复（2026-12-10）：`praxis-protocol v9.5.0`（Rust/TypeScript 标签 `v9.5.0`、Go Module 标签 `go/v9.5.0`，提交 `2518e39`）已正式发布末端递归 JSON Pointer `/**`。它只匹配声明子树内的字符串叶子且只能出现在 Pointer 末尾，用于 Detector Condition/Query DSL 的嵌套逻辑；不会跨到兄弟字段，也不会把 Query 当 PlainText 做破坏性 XSS 清洗。Rust/Axum 与 Go 执行器同源支持，测试源码已编译但未执行。

Control 接入记录（2026-12-10）：`praxis-control` 提交 `9d7e788` 先切换正式 `praxis-protocol/go/v9 v9.1.0` 并声明 5 条管理路由策略；提交 `63b9c12` 再升级正式 `v9.2.0` 并把这些策略交给共享 `managementhttp` 执行。原仓库复制的 CORS、Preflight、Bearer 唯一性、请求形状、Query Allowlist、Duplicate JSON 和内容语义实现已删除；Runtime/Workspace 两条读取与 Git Connection、Repository Binding、Runtime Snapshot 三条写路由都由同一 Fail-closed Registry 注册。三条写路由强制可信 Origin，并继续通过正式 Identity Middleware 执行 Human Token 验签、密码状态和在线 Reauthorization；Control 自己保留 Tenant-wide Data Scope、领域事务授权、数据库共享 Rate Limit、幂等收据和低敏 Security Event，协议包不越权决定业务。新增测试源码覆盖缺 Origin 在认证前拒绝、PlainText Markup 在业务写入前拒绝，并同步更新合法写请求 Origin。Stage A 通过 Go 全包测试源码编译、Vet、Build、Module Verify 和 Diff Check，未执行测试用例。该检查点证明共享 Go 包已由 Control 真实消费，但 Identity Go Source Owner、Rust/Axum 包、请求级跨语言 Fixture 和最终攻击矩阵仍未完成，因此 `SEC0-002~027` 继续按全局口径保持开放。

Secret 接入记录（2026-12-10）：`praxis-secret` 提交 `6828d91` 已发布到 `main`，通过正式 `praxis-protocol/go/v9 v9.2.0` 的 `managementhttp` 共享包注册并执行 14 条 User-private/Tenant-owned Human 管理路由。所有 Mutation 强制精确 Origin、Bearer-only、Idempotency、严格 Content-Type/Body 上限和 DTO 语义；`name/reason` 声明为 PlainText，Route/Connection/Revision/Kind 声明为 OpaqueID，Purpose 声明为封闭 Enum，`secret_value` 明确声明为 Secret，既不进入 XSS 清洗、拒绝审计和错误响应，也不会被当成普通文本记录。原仓复制的 CORS、Preflight、唯一 Bearer、请求形状、Duplicate/Unknown/Trailing JSON 和 PlainText 检查已删除；Secret 自己继续执行正式 Human Identity、密码状态、精确 Capability、Tenant/User Owner/Grant、在线 Reauthorization、数据库共享限流、领域幂等和低敏 Security Event。Gateway/Git Broker 的 Service Use 数据面未被错误包进管理链，继续使用独立 Service Principal、无浏览器 CORS，Secret Value 只以受授权的 `application/octet-stream` 瞬时返回。新增测试源码固定写策略必须 Require Origin、创建策略必须把 `secret_value` 声明为 Secret，并覆盖 Bearer 请求夹带 Cookie 的拒绝；Stage A 通过 Go 全包测试源码编译、Vet、Build、Module Verify 和 Diff Check，未执行测试用例。Identity、Guard、Monitoring、Rust/Axum、请求级跨语言 Fixture 和最终攻击矩阵仍未完成，因此 `SEC0-002~027` 继续保持开放。

Secret 领域写入栅栏发布记录（2026-12-10）：上述 Secret 管理链的 Expected Version 缺口已由 `praxis-secret` 提交 `0d1e79a` 和 GitHub Release `v0.2.0` 收口。Secret Create/Rotate/Revoke 都返回正文 Version 与一致的强 ETag，Rotate/Revoke 不再接受 JSON `expected_version`，而是要求唯一、强、规范正十进制 `If-Match`；弱 ETag、裸数字、前导零、重复头、零和无法安全递增的版本均在领域写入前拒绝。Use Grant 新增与 Secret Version 分离的单调 `revision`：签发从 1 开始，Gateway/Git Broker 首次精确 Use 激活时通过 SQL CAS 递增，Owner 撤销必须提交当前 Grant Revision，Secret 撤销会在同一事务中禁用未撤销 Grant 并推进其 Revision。Grant 撤销 Mutation Fingerprint 绑定 Expected Revision；SQL 同时约束 Principal 派生 Tenant、Secret/Grant 主键、当前 Revision、授权绑定和未撤销状态。持久回执仍在状态写入前检查，因此相同键和相同事实可在状态推进后返回首次响应，换键、换 Payload 或旧版本稳定冲突。User-private/Tenant-owned Owner 校验仍在 Handler 与 Binding 两层执行，响应、ETag、Audit、日志和前端状态都不含 Secret Value、Key Material、Service Authorization Revision、Tenant ID 或 User ID。

同一提交把 Secret Source Owner 前端从不可变模块 `0.1.0` 一次性切换到 `0.2.0`：API Client 只从列表/Mutation 响应保存 Secret Version 与 Grant Revision，管理提交使用强 `If-Match`，并同时校验响应正文版本和已暴露 ETag；新 Bundle/Manifest 使用新版本 URL、SRI 与 SHA-256 Digest，旧内容没有被覆盖到原版本路径。新增测试源码覆盖六条 Expected-Version Policy、强 ETag Parser、精确 CORS Preflight Header、Mutation ETag、Secret Rotate/Revoke 精确重放、换键旧版本冲突、Grant Pending→Active→Revoked Revision 推进和 Tenant/Owner 边界。Stage A 通过 `go test -run '^$' ./...` 测试源码编译、`go vet ./...`、`go build ./...`、前端 Typecheck/Production Build/Manifest Digest 和 Diff Gate；按总计划没有执行测试用例、真实 SQLite/PostgreSQL/MySQL/TiDB 矩阵、浏览器并发提交或最终攻击矩阵。因此本记录只关闭 Secret 自身的版本栅栏缺口，`SEC0-008/024`、A4 和 Stage B 继续开放；未修改任何 Domainry 框架代码。

Gateway 接入记录（2026-12-10）：`praxis-llm-gateway` 提交 `90fe264` 已发布到 `main`，通过正式 `praxis-protocol/go/v9 v9.3.0` 的 `managementhttp` 共享包完整注册 10 条 Catalog/Connection/Pricing/Route Human 管理策略。所有 Mutation 强制可信 Origin、Bearer-only、Idempotency 和在线 Reauthorization；发布 Connection/Pricing/Route 与禁用 Route 使用严格 JSON，Connection Revoke/Pricing Retire 使用无 Body Action。管理字符串字段分别声明为 `OpaqueID/Enum/URL/PlainText`：Upstream 只允许 HTTPS URL，Currency/Protocol/Auth/Purpose 使用封闭 Enum，Provider Model 的 PlainText 在入口拒绝 Markup 后仍由领域 ASCII 标识符合同复核。Gateway 自己继续负责 Human Identity、密码状态、精确 Capability、Principal Tenant、SQL Tenant Predicate、Route/Connection/Pricing 状态机、数据库共享限流、领域幂等和低敏审计。共享包只接入 Human 配置管理适配器；Runtime DPoP 模型请求、Prompt、代码、Tool Result、Guard Context、Secret/Usage Service 调用和 Provider Payload 没有进入管理字段/XSS 链。新增测试源码固定写策略 Require Origin、两条无 Body Policy、Bearer 夹带 Cookie、共享拒绝原因和管理 Markup 反例；Stage A 通过 Go 全包测试源码编译、Vet、Build、Module Verify 和 Diff Check，未执行测试用例。Identity、Guard、Monitoring、Rust/Axum、请求级跨语言 Fixture 和最终攻击矩阵仍未完成，因此 `SEC0-002~027` 继续保持开放。

Gateway 领域写入栅栏发布记录（2026-12-10）：上述 Gateway 管理链的 Expected Version 缺口已由 `praxis-llm-gateway` 提交 `3df58e3` 和 GitHub Release `v0.2.0` 收口为独立资源版本。Provider Connection、Pricing 和 Route 基线表及领域响应均新增从 1 开始的单调数值 `revision`；它与业务 `connection_revision`、`pricing_revision`、`route_revision` 分离，避免把配置标识符继续误当并发锁。Route 首次创建必须提交强 `If-Match: "0"`，Route 更新/禁用、Connection 撤销和 Pricing 停用必须提交当前正数版本；弱 ETag、裸数字、前导零、重复头、零更新和溢出版本在业务写入前拒绝。所有成功 Mutation 返回新 `revision` 与强 `ETag`，并只对已批准 Exact-Origin 通过 `Access-Control-Expose-Headers` 暴露 ETag/重放标志。SQL 更新同时约束 Principal 派生 Tenant、资源主键、当前状态和 Expected Revision，CAS 成功后原子递增；持久幂等回执仍在业务写和低敏 Audit 之前检查并与二者同事务提交，因此同键同事实可在状态推进后返回原结果，换键、换 Actor/授权快照/Expected Revision 或旧页面提交均稳定冲突。Connection/Pricing 不可变创建也不再把“不同幂等键但相同内容”误报为重放。新增测试源码覆盖四条 Expected-Version Policy、CORS Preflight `If-Match`、强 ETag Parser、成功响应 ETag、不同键重复创建、状态精确重放、旧版本冲突、并发 Route CAS 和跨 Tenant 依赖。Stage A 通过 `go test -run '^$' ./...` 测试源码编译、`go vet ./...`、`go build ./...` 与 Diff Gate；按总计划没有执行测试用例、真实数据库矩阵或浏览器并发提交验收。因此本记录只关闭 Gateway 自身的版本栅栏缺口，`SEC0-008/024` 继续等待其他 Source Owner、跨语言 Fixture 实际执行和最终攻击矩阵，A4/Stage B 均未完成；未修改 Domainry 框架代码。

Usage 接入记录（2026-12-10）：`praxis-llm-usage` 提交 `5427977` 已发布到 `main`，通过正式 `praxis-protocol/go/v9 v9.3.0` 的 `managementhttp` 共享包完整注册 10 条 Own/Tenant Overview、Invocation、Ledger、Policy 和 Credit Adjustment Human 管理策略。所有写路由强制可信 Origin、Bearer-only、Idempotency 和在线 Reauthorization；Policy ID、Subject 与 Adjustment ID 声明为 `OpaqueID`，Scope/Period/Status 声明为封闭 `Enum`，Adjustment Reason 声明为必填 `PlainText`，数值额度和 Revision 继续由 Usage 领域合同验证。Usage 自己继续负责 Human Identity、密码状态、精确 Capability、Own/Tenant Data Scope、SQL Tenant/User Predicate、Policy/Ledger 事务授权、数据库共享限流、领域幂等和低敏审计；允许 Origin 配置为空时管理面拒绝启动。共享包只接入 Human 管理适配器；Gateway Admit/Settlement Evidence、Provider/model 字符串和计量事实保持独立 Service Principal 数据面，不进入管理字段/XSS 链。新增测试源码固定完整策略、写路由 Require Origin/Idempotency/Reauthorization、Reason PlainText、Bearer 夹带 Cookie和匿名低敏入口拒绝事件；Stage A 通过 Go 全包测试源码编译、Vet、Build、Module Verify 和 Diff Check，未执行测试用例。Identity、Guard、Monitoring、Rust/Axum、请求级跨语言 Fixture 和最终攻击矩阵仍未完成，因此 `SEC0-002~027` 继续保持开放。

Usage Policy 写入栅栏发布记录（2026-12-10）：上述 Usage 管理链的资源覆盖缺口已由 `praxis-llm-usage` 提交 `ffab0ac` 和 GitHub Release `v0.2.0` 收口。Policy 更新不再从 JSON 接收 `expected_revision`，而是要求唯一、强、规范正十进制 `If-Match`；弱 ETag、裸数字、前导零、重复头、零和无法安全递增的版本都在领域写入前拒绝。更新幂等键继续精确绑定 `policy_id + expected revision`，领域命令摘要同时绑定 Principal Tenant、Actor、Authorization Revision、Expected Revision 与目标状态；事务内按 Principal Tenant 读取当前 Policy，精确重放核对不可变 Policy Change，真正状态变更由 SQL `tenant_id + policy_id + revision` CAS 原子推进。Policy 创建/更新响应返回正文 Revision、一致的强 ETag 和可观测重放标志；Source Owner 前端只把版本放在 `If-Match`，并拒绝正文 Revision 与响应 ETag 不一致。Credit Adjustment 没有被误改成 Policy 覆盖操作：它仍是以稳定 Adjustment ID、命令摘要、不可变 Adjustment/Ledger Entry 和 Account CAS 在同一事务提交的账本事实，因此不要求 Policy `If-Match`。

同一发布把 Usage Source Owner 前端从不可变模块 `0.1.0` 一次性切换到 `0.2.0`，没有覆盖旧版本 URL；Manifest/Bundle 使用新 SHA-256/SRI，并补齐此前生成器遗漏、会导致 Go 启动校验失败的 `browser_session_path=/api/usage/v1/auth`。新增测试源码覆盖唯一 Expected-Version Policy、强 ETag Parser、更新 Preflight `If-Match`、成功响应 ETag/重放标志、JSON 不含版本、领域版本溢出拒绝和前端 ETag 一致性。Stage A 通过前端 Typecheck/Production Build/Manifest Digest、`go test -run '^$' ./...` 测试源码编译、`go vet ./...`、`go build ./...` 和 Diff Gate；按总计划没有执行测试用例、真实 SQLite/PostgreSQL/MySQL/TiDB 矩阵、浏览器并发提交或最终攻击矩阵。因此只关闭 Usage 自身的 Policy 写入栅栏缺口，`SEC0-008/024`、A4 和 Stage B 继续开放；未修改任何 Domainry 框架代码。

Identity Praxis-owned Workload Key 接入记录（2026-12-10）：`praxis-identity` 提交 `c573e5b` 已发布到 `main`，通过正式 `praxis-protocol/go/v9 v9.3.0` 的 `managementhttp` 共享包 Fail-closed 注册并执行 3 条 Praxis 自有 Human 管理策略。List 只允许声明的 `after/limit`，Create/Revoke 强制可信 Origin、Bearer-only、Idempotency、在线 Reauthorization、唯一 `application/json` 和严格 JSON；Application/Source/Key ID 声明为 `OpaqueID`，Ed25519 Public Key 编码声明为固定长度 `Code`，Reason 声明为 `PlainText`，Confirmation 声明为封闭 `Enum`。Reason/Confirmation 不再使用容易漂移的自定义 Header。Identity 自己继续执行 Human Token、密码状态、精确 Capability、Principal Tenant、领域幂等和目标 Workload Key 授权，并新增数据库时间的 `tenant + user + endpoint policy` 固定窗口限流；Transport、Content、Authentication、Authorization、Password 和 Reauthorization 拒绝写入独立低敏事件表，不保存 Token、Cookie、Body、Public Key、Operation Reason 或 Idempotency Key。Service Principal Exchange、Runtime Principal、JWKS、浏览器认证、Remote SDK 和 SCIM 没有被错误包进管理内容策略。新增测试源码覆盖正式策略、字段语义、Origin、重复 Authorization、Ambient Cookie、缺 Confirmation、权限/密码状态、XSS/Tenant 注入、低敏审计和 SQLite 限流隔离；Stage A 通过 Go 全包测试源码编译、Vet、Build、Module Verify、前端 Typecheck/Production Build 和 Diff Check，未执行测试用例。Domainry Identity Module 仍由框架内嵌发布 Organization、Membership、Role、SSO 等管理路由，但当前 Action 元数据不足以让 Praxis 宿主无重复事实地构造正式 Management Endpoint Policy；必须先补齐框架导出的逐接口 Method/Path/Permission/Assurance/Query/Body/DTO Content/Idempotency/Audit 合同，再由宿主统一执行。按“如无必要不改 Domainry 框架”的约束，本检查点没有硬编码第二份框架路由，也没有修改 Domainry 仓库；因此 Identity 全管理面、Guard、Monitoring、Rust/Axum、请求级跨语言 Fixture 和最终攻击矩阵仍未完成，`SEC0-002~027` 继续保持开放。

Guard Human 管理边界发布记录（2026-12-10）：`praxis-llm-guard` 提交 `a1ba6fc` 已发布到 `main` 和 GitHub Release `praxis-llm-guard-v0.3.0`，通过正式 `praxis-protocol v9.5.0` 的 `management-axum` 包 Fail-closed 注册并执行 Simulation、Decision、Finding、Review、Feedback、Policy Release 与 Detector Release 共 14 条 Human 管理策略。旧 `/v1` Human 路由已删除并一次性切换到 `/api/guard-management/v1`；Message/Context Admission、Admission Consume/Trust Bundle、Metrics 和健康检查保持独立 Service/Ops 数据面且拒绝浏览器 Origin，不把 Prompt、Tool Result 或 Detector Query 错误送入 PlainText/XSS 策略。写路由强制 Exact-Origin、Bearer-only、唯一 JSON/Body Limit、逐字符串字段 `OpaqueID/Enum/PlainText/Code/Query`、Idempotency Header 和安全响应头；模拟 DTO 删除调用方 Tenant，所有查询/写入都使用认证 Principal Tenant。Finding Review、Feedback、Policy/Detector 创建与启停在 Access Bundle 后继续调用 Identity `/identity/reauthorize`，精确核对 User/Object/Action/Authorization Revision；数据库时间的 `tenant + user + endpoint policy` CAS Bucket 失败时 fail closed。传输、鉴权与限流拒绝经过每分钟有界去重后只写随机事件 ID、策略、Method、稳定 Reason、可选 Principal Facts、Authorization Revision、Origin SHA-256 和时间，不保存 Authorization、Cookie、Body、Prompt、规则条件或 Idempotency Key。Stage A 通过全目标 Check、严格 Clippy、Workspace Build、Format 和 Diff Check，按统一计划未执行测试用例。Review/Feedback 已有领域幂等账本且要求 Header/Body Key 一致；Policy/Detector 创建与启停仍只有传输层 Idempotency Header，没有持久收据，启停也没有 Expected Version，因此 `SEC0-008/024` 和全局 `SEC0-002~027` 继续开放。Guard 自有前端、Monitoring Provider、跨语言 Fixture 实际执行和最终攻击矩阵也仍未完成；本检查点未修改任何 Domainry 框架代码。

Guard 领域写入栅栏发布记录（2026-12-10）：上述 v0.3 Policy/Detector 缺口已由 `praxis-llm-guard` 提交 `6575110` 和 GitHub Release `praxis-llm-guard-v0.4.0` 关闭。创建、激活和停用先在同一 Host Database 事务内预留持久幂等回执，再提交 Release 与 Audit；回执键包含 Tenant、在线认证用户、精确 Endpoint Policy 和原始 `Idempotency-Key` 的域分离 SHA-256，数据库不保存原始键。相同键和事实重放原始响应，键复用但事实变化返回稳定冲突；激活/停用由 `If-Match` 携带强正十进制 Revision，SQL `WHERE revision = expected` 原子递增，CAS 失败回滚回执并返回版本冲突。Policy/Detector 列表、创建与状态响应公开 `revision`/强 ETag，便于 Source Owner 前端提交当前版本。新增测试源码覆盖同键重放、异事实冲突、重试不产生第二个 Release、状态重放、旧版本拒绝、精确四条 Expected-Version 路由以及弱/重复/非法 ETag 拒绝；Stage A 通过全目标 Check、严格 Clippy、Build、Format 和 Diff Check，按总计划只编译测试源码而未执行测试用例。该发布不连带关闭全局 `SEC0-008/024`，Guard 自有前端、Monitoring Provider、Go/Rust Fixture 实际执行和最终攻击矩阵仍开放；未修改 Domainry 框架代码。

验收标准：每条管理写接口都有可机器检查的 Exact Permission、Tenant/Data Scope、CORS、CSRF、内容类型、幂等和 Audit 声明；跨站、跨 Tenant、错误 Audience、直接 API 和 XSS Payload 不能绕过；Coding 数据不会因通用 Sanitizer 被损坏。

### S0：建立用户 Runtime 零信任隔离

根本原因：Coding Agent 能执行任意代码，当前却把平台服务凭据和可访问宿主机的网络路径放进同一 Runtime 安全域。容器一旦被攻破，风险可能从当前用户代码扩大到平台服务、云实例身份或其他用户数据。

- [x] S0-001 固定威胁模型：按 Runtime 已被完全攻破设计，禁止依赖 Prompt、Guard、文件权限或日志脱敏保护平台凭据。
- [x] S0-002 定义平台签发的 Runtime Principal，至少绑定 `tenant_id + user_id + runtime_id + execution_profile + expires_at`，使用短期 mTLS 身份或等价的不可伪造工作负载身份。
- [ ] S0-003 所有资源授权从可信 Runtime Principal 推导，忽略 Runtime 自报 Tenant/User；Secret 服务对 Owner、Audience、Purpose、Workspace/Repository 和 Runtime 做服务端交叉校验。
- [x] S0-004 从 Runtime Bootstrap 删除 Guard、Usage、Secret、Console/Code Event 等平台服务凭据；平台服务调用移到 Runtime 外的 Enterprise Adapter/Broker。
- [ ] S0-005 Model、Git、Artifact 等外部访问优先由 Broker 代理并在 Broker 侧注入当前 Tenant/User 获准的凭据；不得向 Runtime 返回平台级长期凭据或任何其他用户/租户的 Secret Value。
- [ ] S0-006 必须直发的用户授权只能是当前用户、单资源、单用途、Audience 绑定、短 TTL、可立即吊销的 Capability，停止 Runtime 时统一撤销。
- [x] S0-007 Docker 为每个用户 Runtime 使用独立 Volume 和 Network；禁止 Docker Socket、HostPath、Host Network/PID/IPC、设备和特权模式。
- [x] S0-008 删除 `host.docker.internal:host-gateway`，默认拒绝 Runtime 出站，只允许受控 DNS、Egress Broker/Gateway 和显式批准的目的地。
- [ ] S0-009 Docker 宿主机防火墙显式拒绝 Link-local、`169.254.0.0/16`、IPv6 Link-local、云 Metadata/Fabric、Node/Control 管理端口、宿主机私网和其他 Runtime 网段。
- [x] S0-010 Docker 强制固定非 root UID、`cap-drop ALL`、`no-new-privileges`、只读根文件系统、PID/CPU/内存限制、显式 Seccomp/AppArmor；不满足时 Node 拒绝创建 Runtime。
- [x] S0-011 Kubernetes Runtime Pod 和专用 ServiceAccount 同时设置 `automountServiceAccountToken: false`，无 RoleBinding、无 Secret 读取权限、无云 Workload Identity 注解。
- [x] S0-012 Kubernetes 强制 Restricted SecurityContext：非 root、禁止提权、只读根文件系统、Drop ALL、RuntimeDefault Seccomp，禁止 Host Namespace、HostPath、设备和 Privileged。
- [ ] S0-013 Kubernetes 使用默认拒绝 Ingress/Egress 的 CNI 策略、节点级 Metadata 阻断、专用 Node Pool 和 gVisor/Kata 等隔离 RuntimeClass；Control Plane 权限不得进入用户 Pod。
- [ ] S0-014 用户 Volume、SQLite、Agent 登录态、缓存、快照和加密密钥按 Tenant/User 隔离；任何挂载请求都由 Control/Node 根据可信 Runtime Principal 校验归属。
- [ ] S0-015 外部 Coding Agent 登录态必须属于当前用户；禁止平台共享 Codex/Claude/Git/Cloud 账号进入用户 Runtime。
- [ ] S0-016 使用 Admission Policy 拒绝不满足安全模板的 Pod/容器；任一 Metadata 阻断、网络隔离或身份隔离能力不可用时 fail closed，不调度 Runtime。
- [ ] S0-017 审计 Runtime 身份签发、Capability 签发/使用/吊销、被拒绝的跨用户访问和 Metadata/管理网段访问，但任何日志不得记录 Secret Value。
- [ ] S0-018 建立负向验收：Runtime 内无法读取 Kubernetes ServiceAccount Token、云实例凭据、宿主机文件、Docker Socket、Node/Control/Secret 服务凭据和其他用户 Volume/Secret。
- [ ] S0-019 建立正向验收：Runtime 只能通过 Broker 访问当前用户已授权的 Workspace、Repository、Model 和 Artifact；修改请求中的 `tenant_id/user_id/secret_id` 必须稳定拒绝。
- [ ] S0-020 建立发布供应链门禁：Rust `Cargo.lock`、Go Modules、前端 Lockfile 和最终镜像按发布制品持续扫描已知漏洞并生成 SBOM；已知漏洞必须为零，Git 依赖只能固定审核过的官方 Commit，Unmaintained/Unsound/Yanked 依赖必须有 Source Owner、替换计划和到期 Gate，不能用 Audit Ignore 长期掩盖。

- **Kubernetes Runtime 的凭据、容器与网络边界已进入生产源码（2026-12-09）：** Go Control 通过正式 Kubernetes Client 直接创建一用户一 PVC 的 Pod、Service 和 NetworkPolicy，不再经过通用 Node；Runtime ServiceAccount 与 Pod 均关闭 Token 自动挂载，Runtime ServiceAccount 没有 RoleBinding、Secret 引用或云 Workload Identity 注解。Pod 固定不可变镜像 Digest、非 root UID/GID、只读根、Drop ALL、禁止提权、RuntimeDefault Seccomp/AppArmor、禁止 Host Network/PID/IPC、HostPath、Secret/Projected/ConfigMap/DownwardAPI Volume 和任意环境注入；Control 在 Inspect 时重新核对这些不变量，发生漂移即 fail closed。Runtime 只挂载从 `tenant_id + owner_key` 派生并验证的 Owner PVC、内存 Bootstrap 和内存 `/tmp`，HOME、Runtime SQLite/配置/缓存与 `/workspaces` 都留在同一用户 Volume；Runtime 根访问密钥只由 Control 派生并一次性交付，客户端只能取得 60 秒 HMAC Capability，根密钥不进入 Registry、浏览器、日志或响应。Kubernetes Egress Broker 只接受 Control 生成的只读短期 Source-IP 策略，默认拒绝 Runtime 出站并阻断 IPv4 私网、Link-local、Metadata、保留网段；独立 Runtime Gateway 只把精确的 32 位 Runtime Scope 映射到固定 Namespace 内的 `prx-runtime-<scope>:3000`，拒绝任意 URL、Host、Cookie、Authorization、Forwarded Header 和未批准 Header/Method。源码级 Pod/漂移/SSRF/Capability/跨 Owner 反例已写入，Stage A 只完成 Go 最小类型编译、Cargo Check、Compose Config、Helm Lint/Render 与 Shell 语法检查，未执行测试用例、真实集群攻击探针或故障演练。因此 `S0-011/012` 完成；`S0-013` 仍缺专用 Node Pool/集群级 Metadata 与真实 CNI 证据，`S0-014` 仍需跨 Docker/Kubernetes/快照全链路验收，`S0-016/018/019/020` 继续开放。
- **专用 Runtime Node Pool 与独立 Admission 纵深已发布源码检查点（2026-12-09）：** Control 强制每个 Runtime Pod 使用发布配置声明的唯一 NodeSelector 和唯一 `NoSchedule` Toleration，并在 Inspect 与 Egress Policy 派生时重新核对；空 Selector/Toleration 值使生产启动 fail closed。Helm 以 Namespace Label 绑定集群级 `ValidatingAdmissionPolicy`/Binding，`failurePolicy=Fail`、`validationActions=Deny`，独立拒绝 Control 创建非 Runtime ServiceAccount Pod、伪造 Runtime Label、错误 RuntimeClass/专用节点池、Host Namespace、ServiceAccount Token、ImagePullSecret、Ephemeral Container、高优先级、危险 Volume、非 Digest 镜像、宽权限容器、非固定 UID/GID、非 RuntimeDefault Seccomp/AppArmor 和无资源上限。Control `27e2fbc` 与 Deploy `f21c538` 已推送；Stage A 只完成最小类型编译、Helm Lint/Render 与 Shell 语法检查，没有执行测试用例或真实 API Server CEL 编译/拒绝探针。`S0-013` 的源码侧专用 Node Pool、RuntimeClass、默认拒绝 NetworkPolicy 与 Metadata 路由已具备，但仍等待真实 CNI/节点级 Metadata 证据；`S0-016` 仍等待 Stage B 的真实 Admission 旁路和故障探针后再勾选。
- **Native Model 已形成 Control 与 Secret 双重 Workspace 授权链（2026-12-10）：** Gateway 从本地验证的 DPoP Runtime Principal 派生 Tenant/User/Runtime，`X-Praxis-Workspace-ID` 只作为待核验的 Workspace 提议值。Gateway 在 Route、Usage、Ledger、Secret 或 Provider 副作用前，以当前 Tenant 的短期 Workload-key Service Principal 调用 Control；Control 只接受精确允许的 `praxis-llm-gateway` 或 `praxis-secret` Workload Principal、Audience `praxis-control` 和唯一 Grant `runtime_workspace.resolve`，Tenant 只来自已验 Service Principal，并用自己的 Workspace/Runtime 存储交叉校验同一 Tenant、User、Runtime、Workspace 及双方 Ready 状态。Gateway 把已验证的 User/Runtime 和已授权的 Workspace 连同 Grant/Secret/Route/Connection/Purpose 传给 Secret，但不传 Tenant；Secret 从 Gateway 的短期 Service Principal 重新派生 Tenant，再使用自己的 Workload Identity 向 Control 独立复核同一四维绑定，复核失败时在读取 Grant 或 Secret Value 前统一拒绝。User-private Secret 还必须精确匹配 Owner User；Tenant-owned Secret 只允许 Control 证明属于同一 Tenant 的当前用户 Runtime/Workspace 使用，不存在跨 Tenant 共享。生产调用经 Console HTTPS Edge 并剥离代理身份头，NetworkPolicy 不允许 Gateway 或 Secret 直接走 Control Pod 的明文旁路；开发 Docker 才显式允许 `http://control:31900`。第一段已发布 Control `4e431f3`、Deploy `bc804ed`、Gateway `90a2da3`；Secret 精确上下文增量已发布 Control `10bcbe8`、Secret `eff4773`、Gateway `6bfca1a`、Deploy `fa07df4`。本轮只执行 Go 最小编译、格式、静态部署边界和敏感值扫描，没有运行测试用例。该进展关闭 Native Model 的 Workspace 自报旁路和 Secret User/Runtime/Workspace 混用风险，但 Git/Artifact Broker 与最终正向跨服务验收仍未完成，所以 `S0-003/005/019` 继续开放。
- **Git Broker 内部安全链已发布源码检查点（2026-12-10）：** `praxis-protocol v7.0.0`（`a88a8d1`）删除原始 Clone URL，并定义只含 Broker Origin、Repository Binding/Revision、Checkout Revision 和 Access 的 Runtime Route；Control `a47ea3c` 新增只允许 `praxis-git-broker`/`praxis-secret` Workload Principal、唯一 `repository.resolve` Grant 和 Principal Tenant 的内部 Resolver，以单次 Tenant 限定查询交叉校验 Ready User Runtime、Ready Workspace、精确 Binding Revision、Connection Revision 和 read/write Access；Secret `9c74169` 把 Git 用密封闭绑定到 `praxis-git-broker + git_repository`，并在读取 Secret Value 前独立调用同一 Control Resolver，精确匹配 Credential Secret/Grant。新仓库 `praxis-git-broker` `518ee3d` 只代理 Git Smart HTTP 的 `info/refs`、`upload-pack`、`receive-pack`，从本地验证的 DPoP Runtime Principal 派生 Tenant/User/Runtime，拒绝任意代理、重定向、Metadata/Loopback/Link-local/CGNAT 和未显式允许的私网 DNS，并只在服务端瞬时注入当前 Connection Credential；Runtime、Node 和错误响应均得不到 Credential、Secret ID、Grant ID、Connection ID 或上游错误正文。三仓只执行格式、敏感字样检查和 `go test -run '^$' ./...` 编译级门禁，没有执行测试用例。该内部检查点当时尚未装配管理写入口、Runtime/Node 和 Deploy；这些源码缺口已由下一条检查点补齐，但 Artifact Broker、Stage B 攻击验证和正向 E2E 仍未完成。
- **Git/Model Runtime 消费与部署链已发布源码检查点（2026-12-10）：** Control `7655403` 完成 Repository Connection/Binding 管理写入口和 Workspace 绑定；Identity `aff533c` 新增持久化 DPoP Replay、按 Runtime 限速/并发控制、基础 `praxis-runtime/code.runtime.execute` Principal 的同 Holder 续期，以及服务端固定映射的 `praxis-llm-gateway/model.invoke`、`praxis-git-broker/git_repository.proxy` Audience 交换；Control `2b52464` 与 Model `2608578` 发布对应权限目录。Runtime 自有 fork `domainry/praxis-code` `525042f` 通过正式 v7 包依赖实现多 Workspace Runtime、每 Workspace 随机 Loopback Git 代理、逐请求 Broker DPoP、Native Model 每 Stream 当前 Token、提前五分钟基础 Principal 后台续期，并继续拒绝 Service Credential、Secret Value、原始 Clone URL 与调用方自报 Capability。Node `b3abf16` 只在显式开发模式把固定 Broker 容器接入隔离 Runtime 网络并校验精确容器拓扑；生产不启用该共享开发旁路。Deploy `22cbdfb` 完成 Compose/Helm Broker、Edge Header 清理、只允许 Edge 入站的 NetworkPolicy、Identity Audience TTL、Workload Identity、私网 Git 显式 Allowlist、镜像/Bake/SBOM/Upgrade/Offline 清单，并把错误的 Runtime 发布路径 `/workspace` 修正为 Protocol v7 固定 `/workspaces`。本轮通过 Go `-run '^$'` 编译级门禁、Node/Goose 测试源码编译、Goose/CLI `acp-http` 编译、Shell/JSON/Compose/Helm 静态边界和 Diff Gate；按 Stage A 约束未执行测试用例、真实 Git/Model E2E、容器攻击探针、断网续期/吊销演练或镜像漏洞扫描。Artifact Broker 仍未实现，Stage B 未开始，因此 `S0-003/005/006/019/020` 继续开放，不能把本检查点称为整套产品可上线发布。

#### Verdent 编排安全参考核对（2026-12-08）

- `verdent-orchestrator/internal/runtime/eks.go` 的当前实现已经固定 gVisor `RuntimeClass`、专用 `cloud-agent-sandbox-sa`、`automountServiceAccountToken=false` 和 `enableServiceLinks=false`；这些是不让用户 Pod 自动继承 Kubernetes/云工作负载身份的正确不变量，Praxis Kubernetes Driver 应保留并进一步收紧。
- 同一实现没有在 PodSpec 中证明默认拒绝 NetworkPolicy、Metadata/Fabric 阻断或每用户 Egress Policy；这些能力即使可能由集群外部部署，也不能仅凭 Orchestrator 源码宣称完成，Praxis 必须把对应基础设施对象、Admission Policy 和负向探针纳入可验证交付。
- `verdent-orchestrator/internal/runtime/eks_container.go` 当前 Server Container 没有固定 Restricted `SecurityContext`，现有测试还明确接受 Image Default User；因此 Verdent 只能作为“ServiceAccount/RuntimeClass”参考，不能照搬为 Praxis 完整安全模板。Praxis 仍必须显式设置 `runAsNonRoot`、`allowPrivilegeEscalation=false`、`readOnlyRootFilesystem=true`、Drop ALL 和 RuntimeDefault Seccomp。
- 新增 Source-owned [Praxis Runtime threat model](./praxis-runtime-threat-model.md)，明确从用户代码或外部 Agent 启动起即假设 Runtime 完全攻破；Prompt、LLM Guard、Approval 文案、XSS/内容清洗、同容器文件权限、隐藏 ID 和日志脱敏都不是 Credential/Tenant 隔离边界。文档固定平台/云/Kubernetes/其他用户/共享 LLM Token 等保护资产、Runtime Principal 与 Broker 信任边界、八项独立纵深控制、AI/Prompt Injection 后果、Fail-closed 规则和正负验收证据，因此 S0-001 完成；它没有替代 S0-002～019 的实现与运行态验收。
- 新增 `praxis_runtime_threat_model` 两项机器门禁：一项要求威胁模型持续包含“完全攻破、非安全控制、共享 LLM Token、Kubernetes/Container Socket、默认拒绝 Egress、可信 Principal、Fail Closed 和剩余项开放”等不变量；另一项核对 Praxis Code 当前能负责的进程内边界，包括启动前 Environment/Mount 校验、Model/Git Credential 拒绝、平台 Client 不回流和镜像非 root 用户。Node/网络/云 IAM/Volume 隔离仍必须由各自 Source Owner 提供证据，未提前勾选。
- 新增 Source-owned [Praxis Runtime Principal 合同](./praxis-runtime-principal.md)，把 Identity 签发链固定为一次性 Bootstrap + Runtime 内临时 Ed25519 Key + DPoP JWT：Principal 必须绑定 Tenant、User、Runtime、Execution Profile、Node、Image Digest、Fencing Revision、Audience、授权快照、过期时间和公钥 Thumbprint。原始 Fencing Token 只留在 Control/Identity 生命周期边界；JWT 与 Introspection 不再返回原始值，Identity 从 Active Principal 原值重新派生 Revision 做代际一致性校验。`praxis-identity` 已将 `execution_profile` 贯穿 Domain、Handler、Strict HTTP DTO、JWT、Connection Ticket、SQLite Active Principal 和 Introspection；同一 Runtime 尝试更换 User 或 Execution Profile 会原子冲突拒绝。`praxis-protocol v3.0.0` 同步把 Execution Profile、Runtime Owner 和 DPoP Principal Access 纳入唯一合同，Bootstrap Version 为 `14`，Rust/TypeScript/JSON Schema 已同步。Identity 全量测试与 Vet、Protocol 全量测试/Clippy/Format/生成一致性/Compatibility 均通过，因此 S0-002 完成；Control/Node/Runtime 对未发布协议的端到端接线仍属于 I1-019/020，S0-003～019 也未被替代。
- `praxis-node` 的 Docker `RuntimeCreatePlan` 已固定 `10001:10001`、只读根文件系统、Drop ALL、`no-new-privileges=true`、`seccomp=builtin`、`noexec/nosuid` 临时目录和 PID/CPU/Memory/MemorySwap 上限；禁止 Privileged、Host PID/IPC、Device、Add-host、Docker Socket 和 `host.docker.internal`。Chown/Snapshot 辅助容器同样使用无网络、最小 Capability、只读根、Seccomp 和有界资源。
- Node 启动 `preflight` 读取 Docker daemon `SecurityOptions`，只有明确提供 `name=seccomp,profile=builtin` 才继续；Malformed、无 Seccomp 或 `unconfined` 均 fail closed。Create 在 Claim Lease/持久化前拒绝 `cpu_millis=0`、`memory_bytes=0` 或 `pids_limit=0`，并把 `memory-swap` 锁为 Memory，避免“参数存在但实际无限制”。当前 Docker Desktop 不提供 AppArmor，因此强制使用可验证的 Builtin Seccomp，而不是声称依赖一个不存在的 LSM Profile。
- `praxis-node` 全量 13 项测试、严格 Clippy、Format 和 Diff Gate 通过；本机真实 Docker 探针容器经 Inspect 得到 `User=10001:10001`、`ReadonlyRootfs=true`、`CapDrop=[ALL]`、`SecurityOpt=[no-new-privileges=true,seccomp=builtin]`、`PidsLimit=64`、`Memory=MemorySwap=67108864`、`NanoCpus=250000000`，探针随后删除。因此 S0-010 完成。该结论只覆盖 Docker 进程/文件系统/资源 Sandbox；S0-007～009 的 per-user Network/Volume/Egress/Metadata 隔离仍保持未完成。
- **Node 不再信任“同名容器即安全”：** Create Replay、Reconcile、Start、Inspect、Snapshot、Active Runs 和 Control Endpoint 现在都会重读完整 Docker Inspect，并同时核对固定非 root User、镜像 Digest、Runtime/Workspace Label、镜像基线环境 + 唯一 Node 注入环境、只读根、私有 PID/IPC/UTS/Cgroup Namespace、Drop ALL、No New Privileges、Builtin Seccomp、Init、CPU/Memory/Swap/PID/Ulimit/Tmpfs、Restart Policy、唯一回环端口以及精确 Volume/Bind Mount。替换成 Privileged、Host Namespace、Device、Docker Socket、HostPath、Extra Host、额外环境/端口/挂载或其他用户 Volume 的同名容器会被停止并 fail closed。Runtime 同时固定 `log-driver=none`，避免 Prompt、代码、工具结果、Provider 错误或误输出 Token 被 Docker 默认日志驱动持久化到 Node；低敏状态只能走后续类型化 Monitoring 合同。真实 Docker Desktop 29.10.1 探针确认 Log Driver、Namespace、回环随机端口和镜像环境差分均与验证器一致，探针 Container/Volume/Network 随后删除。
- `praxis-node` 已把新建 Volume 从 Workspace 命名改成按 `runtime_id` 唯一命名，并同时校验 Runtime/Workspace/Quota 标签；每个 Runtime 同时创建唯一的 user-defined bridge，关闭 IPv6 和 inter-container communication，只允许预期容器连接。Create Replay、Start、Inspect、Reconcile、Active Runs 和 Control Endpoint 都会重新校验网络名称、Driver、标签、Options、唯一容器及 Runtime 只有这一张网络；检测到拓扑漂移会先停止 Runtime 再失败。Runtime 端口强制绑定 Node 回环地址，Node 要求 Docker Engine `>=28`。对应 Rust 测试覆盖错误 Internal/Attachable/IPv6/ICC/Owner/Container、额外网络、非回环绑定、旧 Docker 和 IPv6 发布参数；全量 `19` 项测试在断网且用户敏感目录不可读的 macOS Sandbox 中通过，Clippy `-D warnings` 通过。
- 旧 Docker Desktop `29.10.1` 记录把 Runtime 应用未就绪/连接超时与网络可达性混在同一探针里，错误得出 internal network 无法提供回环发布端口的结论。2026-12-09 使用只监听 HTTP 的最小容器重新隔离变量后，`--internal` 网络上的容器发布到 `127.0.0.1` 的随机端口可由宿主 Node 稳定访问；同一容器直连公网和 `169.254.169.254` 均失败；同一 internal network 中的 Runtime 可访问同时连接 outbound network 的 Broker。新探针直接推翻旧结论，因此 Node 已把 Runtime 网络切成 internal bridge，而不是继续保留已知危险的普通 bridge。
- Verdent Orchestrator 当前 `internal/proxy/http.go`/`pool.go` 仍只是 Ingress Reverse Proxy，没有可复用的 Runtime Egress Broker。`praxis-node` 现由主 Node 生命周期创建并验证一个固定 Broker 容器：Broker 使用不可变 Image ID/Digest、宿主普通 UID/GID、Drop ALL、No New Privileges、Builtin Seccomp、只读根、独立 CPU/Memory/PID/Tmpfs 上限、无 Host Port/HostPath/Socket/Device，并只读挂载独立 Egress Policy 目录。每个 Runtime internal network 只允许该 Runtime 与 Broker 两个容器；Broker 单独连接禁止其他容器加入的 outbound network。Runtime 只得到无凭据的固定 `HTTPS_PROXY=http://praxis-egress:32100` 与精确 Loopback `NO_PROXY`；Coding Runtime 仍拒绝任意其他代理 Host、端口、用户名、密码、HTTP/ALL Proxy、Metadata No-Proxy 绕过或大小写变体。未使用必须暴露到 Docker Environment/Inspect 的 Egress Token：在“Runtime 已完全攻破”模型下该 Token 不增加隔离，反而增加泄漏面；Broker 只接受 Node 从专属 Docker Network 取得且全局唯一的 Runtime Source IP。任何 `Proxy-Authorization` 均拒绝。
- Node 每五分钟以 `0600` 原子替换策略，Policy TTL 十分钟；Broker 只允许精确无通配公共 HTTPS Host `:443`，每条隧道最多五分钟、双向 256 MiB、单 Runtime 64 并发。DNS 固定解析结果且任一 Answer 落入私网、Loopback、Link-local、Metadata、CGNAT、保留/文档/基准、IPv6 ULA/Site-local/NAT64/Teredo/6to4 即整体拒绝。策略为空、未知 Source、过期、未来签发、错误 Host/Port、IP Literal、域名后缀欺骗、代理认证、并发/字节越线都 fail closed。策略文件不含 Tenant、User、Token 或 Credential；根本原因是当前 v2.8 Node 消费链尚无可信 Tenant/User Principal，不能把 Command 字段或手填标签冒充授权事实。v3 消费接线后再把可信 Principal 只用于 Source-owner Audit/Policy 派生，不恢复 Runtime 自报字段。
- `praxis-node` 当前 34 项单元测试与 1 项退役 Relay Gate 通过；真实 Docker 验收进一步证明 Node/Broker 启动成功、Node `/health` 可用、Broker 为普通用户/Drop ALL/只读根/无宿主端口、初始策略为空且无 Tenant/User/Token，临时 internal Runtime 直连公网与 Metadata 均失败，未知 Source 经 Broker 访问被稳定记录为 `Runtime network identity is unknown` 并拒绝。`S0-008` 因此按 Docker 默认拒绝出站与显式 Broker Allowlist 证据完成；`S0-007` 仍等待“一用户一 Runtime/Volume”，`S0-009` 仍等待 Linux 宿主 nftables 等独立纵深防线，`S0-017/019` 仍等待 v3 Principal、Monitoring 和 Model/Git/Artifact 正向授权链，不能顺带勾选。
- **Node 依赖漏洞与本地状态边界已收口（2026-12-09）：** RustSec 发现旧 `curve25519-dalek 4.1.3`、`serde_json 1.0.154` 和 SQLx bundled `libsqlite3-sys 0.30.1` 存在已公开漏洞；其中 SQLite 告警会在攻击者控制数据库/WAL 组合时泄漏进程旧内存，不能按“本地数据库”忽略。Node 已升级到 `ed25519-dalek 3/curve25519-dalek 5.1`，签名密钥直接用 `getrandom` 填充并清零临时种子，`serde_json` 固定到修复版本；状态存储从受旧 SQLite 版本约束的 SQLx 改为单连接 `tokio-rusqlite 0.10 + rusqlite 0.43 + bundled libsqlite3-sys 0.40`。数据库预先以私有权限创建，拒绝符号链接、多硬链接和 group/other 可访问文件，并以 SQLite `NOFOLLOW` 打开；事务继续使用 `BEGIN IMMEDIATE` 保证 Node ID、Fencing 和 Workspace 单 Runtime 冲突语义，List 查询不再逐 ID N+1。新增回归覆盖权限、链接绕过、过期 Fencing、Workspace 冲突及 Runtime/Snapshot/命令幂等往返。全量 34 项单元测试、1 项退役 Relay Gate、Build、严格 Clippy、Format、Diff Gate 均通过；RustSec 对当前 242 个锁定依赖扫描无已知漏洞。由于 SQLite 已静态 bundled，Node/Broker 最终镜像删除了系统 `libsqlite3` 运行时包。
- **Coding Runtime 已清除当前 RustSec 已知漏洞（2026-12-09）：** 原 `Cargo.lock` 有 `quinn-proto 0.11.18` 的 Stream Limit/Retry Token 漏洞、`quinn-udp 0.5.15` 的 Datagram Busy-loop、`serde_json 1.0.154` 的栈溢出/验证绕过，以及 `zip 8.6.0` 的八项漏洞；ZIP 链最高为 9.1 Critical，包含 DOCX/XLSX 解压符号链接越界、目录逃逸、SUID/SGID 权限和异常内存分配，直接来自 Agent 可处理的不可信文件。现已升级 Quinn、Serde、Rustix；`umya-spreadsheet` 使用已发布且依赖 `zip >=9.0.5` 的 `4.0.0-beta.1`，`docx-rs` 在尚未发布新版时固定其官方仓库已完成同一修复的 Commit `fec8542bd84c80c9b1807d2c5ed158b7809f706a`，没有 vendor、path 或本地源码补丁。锁文件只剩 `zip 9.8.1`；DOCX/XLSX 所在 `goose-mcp` 93 项测试、Goose `acp-http` Library Suite 2310 项测试、两包严格 Clippy、Format 和 Diff Gate 全部通过。RustSec 对当前 1097 个锁定依赖复扫为 0 个已知漏洞；仍有 8 个无修复版本的 Unmaintained 警告，因此 `S0-020` 继续开放，后续必须替换并建设 CI/SBOM，而不是把 Audit Exit 0 冒充供应链全部完成。
- **Control/Relay/Protocol Rust 供应链同步收口（2026-12-09）：** 三仓原锁文件分别存在 5、4、3 个 RustSec 漏洞。Control 将声明 MSRV 从 1.85 提到 1.94，与已固定 Rust 1.99 的部署构建一致，升级 `SQLx 0.9.1` 并明确锁到 patched `libsqlite3-sys 0.40`，同时升级 `ed25519-dalek 3/curve25519-dalek 5.1` 与 Serde；现有 1700 行 Store、Catalog 和 Console Query 保持同一事务/API 语义，没有为修漏洞复制数据库实现。Relay 同步升级 Ed25519/Serde，Protocol 升级 Serde。Control 14 项测试、Relay 10 项测试、Protocol 20 项测试及 Generate/Compatibility Gate、三仓 Build/严格 Clippy/Format/Diff Gate 均通过；RustSec 分别扫描 255、139、27 个锁定依赖，均为 0 个已知漏洞。该证据仍不等于跨语言 CI、最终镜像 SBOM 和 Unmaintained 替换完成，`S0-020` 保持开放。
- **Guard Rust 供应链基线已随 DB0 改造更新（2026-12-09）：** `praxis-llm-guard` 早期锁文件中的 `libsqlite3-sys 0.36` 与 `serde_json 1.0.154` 已完成过一次清理。Guard 现在为 SQLite/PostgreSQL/MySQL/TiDB Host Database 改用 `SQLx 0.9.1`，显式把其宽版本 SQLite 依赖锁定到 patched `libsqlite3-sys 0.40`，并把 MSRV 提升到 1.94、构建镜像固定 Rust 1.99，避免 SQLx 0.8 将 SQLite 重新降级到存在已知内存泄漏问题的 0.30.1。当前只完成 Stage A 全 Target 编译与 Lockfile 物理核对；变更后的 RustSec、全量测试、Clippy 和最终镜像扫描必须在 Stage B 重新执行，不能沿用改造前的“0 漏洞”证据。
- **Go 服务供应链已完成本轮已知漏洞清理（2026-12-09）：** 官方 `govulncheck v1.10.0` 首轮在 `praxis-llm-gateway` 发现 15 条可达漏洞，根因同时包括 Go 1.27.1 标准库、OpenTelemetry 1.45、gRPC 1.83.0 与 `x/net 0.58`；Identity/Usage/Secret 另有调用图不可达但仍存在于模块图的 `x/crypto`/`x/net` 漏洞。Gateway、Console、Usage 和 Secret 的容器构建工具链已固定 Go 1.27.4；Gateway 升级 OTel 1.47、gRPC 1.83.2、`x/net 0.62`，Identity 升级 `x/crypto 0.60 + x/net 0.63`，Usage/Secret 升级 `x/net 0.62`。Console、Identity、Gateway、Usage、Secret 与 Praxis SDK 均通过 Test、Race、Vet、Build 和复扫，当前可达及模块图已知漏洞均为 0。Praxis SDK 还暴露出 `domainry-identity-sdk v0.1.50` 与 `domainry-orm v0.1.36` 的同版本内容哈希漂移；两个代理与 Git 直连一致证明当前 Tag 内容已变化，因此没有接受新哈希掩盖事件，而是升级到新的 `identity-sdk v0.1.54`、`orm v0.1.37`、`foundation v0.2.40`。后续发布流程必须禁止移动 Tag 并验证 Commit/Checksum；该门禁和 SBOM 尚未完成，所以 `S0-020` 不勾选。
- **前端锁文件已完成本轮漏洞清理但文档工程仍有既有验收债务（2026-12-09）：** Runtime 部署、Console、Identity、Usage 和 `praxis-code` 文档的 `package-lock.json` 均使用官方 npm Audit 复扫为 0 个已知漏洞。文档链原有 37 个漏洞（18 Critical），根因是 Docusaurus/Webpack 锁定的 `serialize-javascript`、`tinypool`、`uuid` 与 `websocket-driver` 旧版本；现以精确 Override 固定到修复版并把 Docusaurus 类型包统一到 3.10.2，16 项文档脚本测试通过。文档 TypeScript 仍有 Recipe/React JSX 等既有类型错误，生产 Build 仍被缺失的 `oi-kit/acp/reference` 文档 ID 阻断；这两项没有被包装成供应链通过，且持续 Audit、SBOM 与最终制品扫描仍未建立，因此 `S0-020` 保持开放。
- **发布链已加入“先扫描、后推送”的 SBOM Gate，但尚未完成真实发布验收（2026-12-09）：** `praxis-deploy` 的 Bake Context 和镜像名已从不存在的旧 `domainry-*` 路径一次性切到 `praxis-control/llm-guard/llm-gateway/node/console/relay/code-runtime/secret/llm-usage`，Compose/Upgrade/Offline 的镜像变量同步改成 `PRAXIS_*`，不保留旧变量双读。`release-images.sh` 现在先 `--load` 九个镜像，逐镜像用 Syft 生成 CycloneDX JSON、用 Grype 从最低等级起零容忍扫描，九个全部通过后才执行 Push；发布 Manifest 绑定每个不可变 Image Digest 和 SBOM SHA-256。Upgrade 在拉镜像前核对全部 SBOM，Offline Export/Import 随包携带并复核 SBOM，Import 还在解包和 `docker load` 前拒绝重复、未知及路径逃逸条目。Bash/Sh 语法、Bake Plan、Compose Config、错误 SBOM 摘要和未知离线条目的 fail-closed 测试均通过；`praxis-protocol v3.0.0` 已发布，但基线 Manifest 仍是 v2.8，真实运行镜像发布脚本仍会在 Build/Push 前明确拒绝版本不一致。由于发布机尚未安装 Syft/Grype、没有 CI、没有真实九镜像扫描/推送证据，`S0-020` 继续开放。
- **Node→Runtime 自有配置已改为 Praxis 命名（2026-12-09）：** Node Enrollment、Workspace Volume Driver/Quota/Options、Windows 容量探针临时路径和 Runtime Workspace ID 已一次性使用 `PRAXIS_*`；Runtime 读取同一 `PRAXIS_WORKSPACE_ID`，Compose 与本地部署说明同步更新，不保留旧变量双读。Node 29 项 Test/Clippy/Build、Runtime `acp-http` 下真实命中的 Workspace 环境测试、Workspace 全仓 Format Gate、Compose `config --no-interpolate --quiet` 和三仓 Diff Gate 均通过。该命名收口不改变上条出站结论，也不足以完成 `L0-008/CLEANUP-008/CLEANUP-013`：其他服务、Go Module、镜像、Helm 和消费端锁定的 v2.8 协议坐标仍有 Domainry 残留。
- **Praxis Runtime 自有命名已收口（2026-12-09）：** Runtime 镜像/Package、`PRAXIS_CODE_VERSION` Build Arg、OCI `io.praxis.runtime.*` Label、非 root `praxis` 用户、`/opt/praxis-coding-agents`、`/workspace/.praxis`、`praxis-code.db`、CLI/日志/登录文案和 `ghcr.io/domainry/praxis-code-runtime` 消费配置已同步替换，不保留旧目录、DB 或环境变量读取；系统未上线，因此不编写迁移/双读。新增第 8 项 Layer Boundary Gate，逐文件拒绝这些已退役自有名称重新出现。8 项边界测试、10 项 Runtime Repository/Environment 测试、3 项 Coding Agent Browser Authentication 测试、严格 Clippy/Format、Coding Agent Lock Verifier 和 Docker Build Check 均通过。`domainry-code-protocol v2.8.0` 依赖、`/domainry/v1` Transport、ACP `_domainry/*` 与旧 Delivery Evidence 属于尚未切换的跨消费者合同；v3 已发布，下一步是消费者接线，所以 `L0-008/CLEANUP-013` 仍保持开放。
- **Compose/Helm Runtime 凭据边界只完成了 Node/Control 局部收口（2026-12-09 复核修正）：** `praxis-deploy` 已从 Node 的命令、挂载和依赖中删除 Guard、Usage、Secret、Notification、Code Event 与 Runtime Conversation Credential；Node 只保留自身状态、Docker Socket 和 Enrollment Key，Runtime Host Port 固定绑定 Loopback。Control 的 Conversation Signing Key、Relay 共享 HMAC 与对应挂载也已删除，`verify-runtime-boundaries.sh` 能阻止这些已退役的 Runtime/Node 凭据回流。但当前源码复核确认 Compose/Helm 仍保留 Guard/Model/Usage/Secret 的静态 Caller 文件、Console Token 挂载、旧 `DOMAINRY_*` 服务配置和旧 Kubernetes 资源名；因此不能继续表述为“Service Identity 与命名已整体收口”，`ID0-010/011/015`、`CLEANUP-008/013/016/019/020` 均保持开放。Remote Docker Egress Broker 已完成，Kubernetes 等价 Egress/Metadata、Loopback Ingress 和 Relay v3 端到端仍未完成。

验收标准：假设攻击者已在用户 Runtime 内获得任意命令执行，仍无法取得云厂商身份、Kubernetes 身份、平台服务凭据或其他用户数据；所有对外能力均可追溯到当前 Runtime Principal，并且是用户级、资源级、用途级、短期和可吊销授权。

### L0：冻结边界和依赖方向

根本原因：当前没有机器可检查的三层依赖规则，新增功能容易继续进入 `runtime.rs` 和 Agent Loop。

- [x] L0-001 建立当前文件到三层目标的归属清单。
- [x] L0-002 明确允许的依赖方向：`enterprise-adapter → runtime-application → coding-core`。
- [x] L0-003 列出 Coding Core 禁止依赖的 crate/module：Guard、Usage、Identity、Console、Notification、Audit、Monitoring。
- [x] L0-004 列出 Runtime Application 允许保存但不可解释的上下文字段。
- [x] L0-005 明确 Node、Control、Protocol、Console 不属于 Coding Core。
- [x] L0-006 冻结旧 Bootstrap，不再向旧结构增加 Enterprise 字段。
- [x] L0-007 因系统尚未上线，改造时直接替换旧路径，不保留双写、兼容层或迁移逻辑。
- [x] L0-008 冻结 Praxis 命名规范：Repository、Cargo Package、Go Module、Binary、Crate、环境变量、镜像、Kubernetes Resource 和文档使用同一前缀。

#### L0 当前实施记录（2026-12-08）

- 新增 Source-owned [Praxis Code layer boundaries](./praxis-code-layer-boundaries.md)，按当前真实文件而不是概念图固定 Coding Core、Runtime Application、Runtime Transport、Runtime Composition 和进程外 Enterprise Adapter 的归属；同时明确 `praxis-node/control/protocol/console/identity/secret/llm-gateway/llm-usage/llm-guard/monitoring` 都不是 Coding Core。
- 依赖方向固定为进程外 Enterprise Adapter → Runtime HTTP/ACP Transport → `RuntimeApplication` → Coding Core。文档逐项列出 Runtime 可保存的 Workspace/Session/Run/Message/Command、Revision/Sequence、Provider Session、原始 Usage/Git/Test/PR Fact 和不透明 Admission Artifact，并明确不得把它们解释为 Tenant Ownership、Role、Risk、Trusted Device、Budget、Settlement 或 Delivery Decision。
- 新增 `praxis_layer_boundaries` 五项机器门禁：要求归属清单包含全部边界；扫描 Coding Core 生产源码拒绝 Guard、Usage、Identity、Console、Notification、Audit、Monitoring Client 和反向 `RuntimeApplication` 依赖；拒绝已删除 Enterprise Module 重新出现；要求 Runtime Transport 只能经 Facade 进入 Core；禁止 Runtime Application 出现 Tenant/User/Organization/Role/Budget 判断。
- Protocol v9 继承并保持了 v8/v7 对 Approval 风险/可信设备占位、旧 Conversation Context 和所有 v2.8 Bootstrap 企业字段的物理删除；Runtime 生产路径不再保留这些临时例外。
- `GOOSE_DISABLE_KEYRING=1 cargo test -p goose --features acp-http --test praxis_layer_boundaries` 的既有记录以 `5 passed; 0 failed` 通过；对应严格 Clippy、Format 和 Diff Gate 当时通过，因此 L0-001～005 已完成。该记录是进入“整体开发优先”前的历史证据，不代替阶段 B 的最终统一测试。
- **唯一协议与命名已收口（2026-12-10）：** `praxis-protocol v9.0.1`（`9f02ae9`，标签 `v9.0.1` / `go/v9.0.1`）是 Control、Node、Runtime 和 Relay 的唯一正式合同；Code `5ca860e`、Node `275d999` 与 Relay `2b659b8` 固定消费该 Git Revision，Control `0a1feb7` 使用正式 Go Module `/v9 v9.0.1`，不存在双轨、Path Dependency、Vendor 或兼容 DTO。v7/v8 只保留为历史发布检查点，不再描述当前依赖。8 个仍使用旧名的 GitHub 服务仓库已原地改名为 `praxis-*`，Deploy Chart 固定为 `helm/praxis-code`，Console 产品键、环境变量、镜像和 Kubernetes Resource 同步使用 Praxis 命名。`praxis-deploy/NAMING.md` 明确 `domainry` 只允许作为 GitHub/Registry 组织坐标或正式框架包名；退役名只允许存在于拒绝其回归的负向 Gate。Runtime、Console、Usage、Deploy 的命名收口对应提交为 `5d8a725`、`4fa1966`、`36bff27`、`1477dc7`，因此 L0-008 完成。

验收标准：任何新依赖都可以明确回答属于哪一层，以及为什么没有发生反向依赖。

### L1：整理 Coding 执行内核

根本原因：当前 Goose Provider、Tool Loop、Session 操作和 Praxis Enterprise 条件分支仍有交叉。

- [x] L1-001 定义 Coding Core 的最小输入输出契约。
- [x] L1-002 把 Workspace、Git、Shell、Tool Execution 和 Provider Session 归入 Core。
- [x] L1-003 从 Core 移除 Tenant、Organization 和企业角色判断。
- [x] L1-004 从 Core 移除 Guard、Usage、Console Event 客户端。
- [x] L1-005 显式区分 External Agent Route 与 Native Model Route。
- [x] L1-006 为 Codex、Claude、Copilot、Amp、Pi 分别定义认证能力，不在通用 Core 中写 Provider 名称特例。
- [x] L1-007 Core 只发布原始 Provider Usage，不计算企业 Cost。
- [x] L1-008 Core 只发布 Git/Test/PR 原始事实，不做 Delivery Completion 判断。
- [x] L1-009 保留 Workspace 路径、工具权限和进程隔离等基础安全，不把它们错误归类为 Enterprise Guard。

#### L1 当前实施记录（2026-12-08）

- [Praxis Code layer boundaries](./praxis-code-layer-boundaries.md) 已固定 Coding Core 最小合同：输入只包含 Workspace/File/Git/Shell 操作、External Agent Descriptor/Model/Provider Session、Prompt/Steer/Stop、Tool Capability/Arguments/Decision 与本地资源限制；输出只包含 Agent/Tool Event、原始 Provider Usage、Workspace/Git/Test/PR Fact、Provider Session、Run Outcome 和安全错误。Tenant、Organization、Human/Service Principal、企业 Role、Budget、Price、Policy、Audit/Notification/Monitoring Projection 与 Delivery Completion 均不属于 Core I/O，因此 L1-001 完成。
- 同一归属清单与机器门禁已把 `agents/**`、`providers/**`、`session/**`、Developer Tool、`acp/provider.rs` 和 `acp/domainry_workspace.rs` 固定为 Coding Core；Workspace、Git、Shell、Tool Execution 与 Provider Session 不因企业策略控制入口就被错误上移到 Enterprise 层，因此 L1-002 完成。
- `L1-003` 已按当前生产源码重新核验并建立独立门禁：Coding Core 逐文件拒绝 `tenant_id/tenantId/TenantId`、`organization_id/organizationId/OrganizationId`、Enterprise Role 和 Budget Policy 标识，Runtime Application 的既有门禁继续拒绝 Tenant/User/Organization/Role/Budget 解释。扫描结果中唯一相关的 `OPENAI_ORGANIZATION` 是原样传给 OpenAI Provider 的账号请求参数，不是 Praxis Organization Membership 或企业角色，也不参与 Runtime 授权。旧 v2.8 Bootstrap 的 Enterprise 字段属于 Runtime Composition/协议清理，继续由 `L2-009/010` 跟踪，不再错误阻塞“Core 无企业身份判断”的完成判定。
- `ProviderDef` 新增强类型 `ManagedRuntimeProvider` 能力，Provider 自己声明锁定 Binary、`BrowserLoopback` 或 `AgentManaged` Authentication Ownership，以及可选 Runtime Prepare Hook。Codex 把 Ephemeral Credential Store、Browser Open Bridge 和 Authentication Manager 的准备逻辑下沉到自己的 Provider 实现；Claude、Copilot、Amp、Pi 分别声明 Agent-managed Authentication。Registry 只登记能力，Runtime Composition 只消费能力，不再按五个 Provider Name 选择 Binary 或执行 Codex 特例。
- `ManagedRuntimeProvider::validate` 已进入生产启动路径：空 Packaged Executable 会被拒绝，声明为 `BrowserLoopback` 却没有 Runtime Authentication Prepare Hook 也会在启动前 fail closed，认证能力不再只是 Registry Metadata。新增回归要求 `runtime.rs` 生产源码不得出现 `codex-acp/claude-acp/copilot-acp/amp-acp/pi-acp` 名称，并验证五个 Provider 的 Executable、Authentication Type 和 Prepare Ownership；完整 Goose Library Suite 以 `2309 passed; 0 failed` 通过，更新后的 6 项 Layer Boundary Gate、46 项 Runtime HTTP/Auth 集成测试、严格 All-target Clippy、Format 和 Diff Gate 均通过，因此 L1-006 完成。`AgentManaged` 只定义认证协议归属，不代表登录态已经按用户隔离；S0-015 继续保持未完成。
- `ProviderDef` 已用 `ProviderExecutionRoute::{NativeModel, ExternalAgent}` 物理替换 `RUNS_OWN_TOOL_LOOP` 布尔猜测：Native Model Provider 默认由 Goose 驱动模型请求、上下文和工具循环；Codex/Claude/Copilot/Amp/Pi ACP、Gemini CLI 和旧 Claude Code 必须显式声明 External Agent，由外部进程拥有上下文和完整 Tool Loop。Managed Workspace Runtime 同时要求 `ExternalAgent + session_bound + ManagedRuntimeProvider`，Native Model Provider 无法误入该启动链。
- Runtime Composition 已把远端 v2.8 Bootstrap 的 Coding Agent/Model 字段先收敛成内部 `ExternalAgentRoute`；旧 `model.provider` 只做非空 Catalog Metadata 校验，不进入 Native Provider 选择，Model Secret 继续 fail closed。原来针对 `aws_bedrock/sagemaker_tgi` 的 Provider 名称特判已经删除，因为 Native Credential/Environment 行为不属于 External Agent Route。新增第 7 项 Layer Boundary Gate 固定 Enum、默认 Native Route、七个 External Agent 显式声明、Registry 注册和 Runtime 转换边界；目标 Runtime 测试、Layer Gate、严格 All-target Clippy、Format 和 Diff Gate 均通过，因此 L1-005 完成。Native Model Gateway 的 Route/Connection/Credential/Pricing/Usage 仍由 `praxis-llm-gateway`/Usage/Secret 独立合同负责，不进入 Runtime Bootstrap。
- **Control 外部 Agent 启动已解除 Model 企业依赖（2026-12-09）：** 原实现对所有 Workspace 无条件调用旧 `/v1/model-routes/resolve`，导致使用自身账号登录的 Codex/Claude/Copilot/Amp/Pi 也必须先配置企业 Model Service 与长期 Control Token，这是 Coding 和 Enterprise 被错误绑在一起的直接代码根因。`praxis-control` 现已物理删除 `ModelResolver`、`src/model.rs`、Model Endpoint/Token CLI 与 `PRAXIS_MODEL_TOKEN_FILE`；新增强类型 `ExternalCodingAgentRoute`，只接受 Runtime 实际打包的五个 Provider，未指定模型时使用 ACP `current`，显式模型原样传给该 Agent，生成的 v2.8 过渡 Route 不含 Credential/Secret/价格/企业 Usage。同步修复 Control 仍接受旧 `claude-acp`、Runtime 实际只注册 `claude-agent-acp` 的名称漂移。Compose/Helm/Caller Registry 删除 Control→Model Token、挂载、依赖和 resolve 权限，机器门禁拒绝这些路径重现。Control 当前 11 项测试、严格 Clippy、Build、Format/Diff，以及 Compose/Helm 双部署边界 Gate 全部通过。该进展只完成外部 Coding Agent 解耦，不代表 Native Model Gateway 数据面已完成；`E1-001/E2-002` 继续开放。
- `praxis-code` 已物理删除 `runtime_usage.rs`，并从 `ops_llm` 与 Runtime 启动路径移除 Reservation/Commit/Release、Runtime Token/Cost 估算、Usage Grant Client 和结算 HTTP。进一步审计发现 State Machine 仍曾通过 `canonical_cost` 按公开价格表估算 USD；本轮已删除该执行路径、`Estimated` Cost Source、`Pricing::estimate_cost` 和可构造估算 Cost 的 API。Provider Stream 现在只传播 Provider 原始 `ProviderUsage`；Provider Cost 只能通过 `with_provider_reported_cost` 明确标记后透传，Session 本地 Usage 事实不再被解释为企业账单，因此 `L1-007` 已真正完成。
- 模型目录仍可通过只读 `model_pricing` 解析每百万 Token 的展示价格和 Currency；它不接收本次调用 Usage，也不能计算 Invocation Cost。根本原因是“模型目录元数据”和“执行后计费”过去共享同一个 `canonical_cost` 模块，导致删除企业结算后仍残留 Core 费用估算。
- `L1-003` 已按 Coding Core 的实际源码边界完成：Session、Agent Loop、Provider Session 和执行 DTO 不解释 Praxis Tenant、Organization 或企业角色。Protocol v7 的 Runtime Bootstrap 只携带 Runtime 身份材料，Workspace/Coding Route/Repository 均在 Runtime Ready 后通过独立强类型命令附加；旧 Bootstrap 占位和企业 DTO 已从 Runtime Composition 删除。
- **Execution Evidence 原始事实纵切面已完成开发（2026-12-09）：** `praxis-code` 已把 `_domainry/code/delivery-evidence` 直接替换为 `_praxis/code/execution-evidence`，HTTP 资源同步改为 `execution-evidence`；Rust ACP DTO、服务端采集、生成的 JSON Schema/TypeScript Client、`praxis-sdk` 和桌面 Client Core 均物理删除 `Verified/NotVerified`、Tests/Deployment/Release 占位字段与 Delivery Completion 命名。新合同 `praxis-code-execution-evidence-v1` 只返回 terminal Run、Git branch/head/clean/change count 和可选 PR 观察，并在采集前后复核最新终态 Run、Workspace 归属与 Git 稳定性；上层 Enterprise Source Owner 必须自行组合测试、部署、审批和发布权威回执后做交付判断，因此 `L1-008` 开发完成。按“先整体开发、最后统一测试”的执行方式，本轮只运行必要 ACP 代码生成（其编译成功），没有把它冒充阶段 B 验收；SDK/桌面端与 Runtime 的统一测试保留到 V0。
- `L1-009` 已完成边界核验：受管 Runtime 的能力锁只依赖 `GoosePlatform::DomainryRuntime`，不依赖是否注入 `MessageAdmission`；Scheduler 在受管 Runtime 强制禁用，Session CWD 由宿主固定为 `/workspace`，Runtime 只装配批准的 Developer Builtin，Provider/Model/Recipe/MCP/Thinking/Live Voice 等配置变更保持锁定。Shell 子进程使用独立 Process Group/Windows Job，取消与 Drop 会终止整棵进程树；Workspace/Session/Run/Approval 的持久化查询继续绑定 Workspace ID；Model/Git Credential 继续 fail closed。以上是 Coding Core/Runtime 基础安全，Coding-only 不注入 Enterprise Guard 时仍生效。该勾选不代表 Docker/Kubernetes Network、Metadata、Cloud IAM 和跨用户 Volume 隔离已经完成，那些仍由 `SEC0` 与 `I1` 未完成项验收。
- 该删除没有触碰用户现有的 Codex Browser Login、Repository Clone、Model Option 和 Tool Confirmation 改动。`ops_llm` 5 个目标测试、`cargo check -p goose --features acp-http`、`cargo clippy -p goose --lib --features acp-http -- -D warnings`、`cargo fmt --check` 与 `git diff --check` 已通过。
- `GOOSE_DISABLE_KEYRING=1 cargo test -p goose --lib --features acp-http` 已以 `2292 passed; 0 failed` 通过；测试总数比上一轮少 1 是因为物理删除了 Core 的 Provider Cost 估算单元测试，不是测试被过滤或失败。`cargo test -p oi-kit-provider-types -p oi-kit-providers -p goose-acp-types` 全量通过，其中 Provider Types 707 个、Providers 319 个、ACP Types 6 个单元测试通过，相关集成测试与 Doc Tests 同样通过。`cargo check -p goose --features acp-http`、严格 Clippy、`cargo fmt` 和 `git diff --check` 均通过。
- Runtime 启动已不再要求 Guard Endpoint/Service Token，也不再安装 Code Event Client；Code Event 专用 Outbox 与 Durable Run 事务中的投影调用已删除，原始 `workspace_events` 事实继续保留。Node 同步删除 Guard/Notification/Identity Event 配置和长期凭据，因此 Coding Runtime 在这些 Enterprise 服务关闭时仍可组合启动。
- ACP/HTTP 入口已新增与具体 Guard 无关的 `MessageAdmission` Trait、`CanonicalMessage`、有界附件和稳定错误合同；`AcpConnectionOptions`/Factory 不再暴露 `ConversationGuard` 具体类型。Coding-only Domainry HTTP 在不注入 Admission Adapter 时可以正常 Prompt，启用 Adapter 时仍 fail closed，不伪造 No-op Token。
- Managed Runtime 的能力锁已从 Guard 是否存在中解耦，统一由 `GoosePlatform::DomainryRuntime` 判断；负向测试证明即使不注入 Admission Adapter，也不能解锁 MCP 安装、Provider/Model/Recipe/Thinking/Live Voice 等受限变更。根本原因是过去把“企业准入是否存在”和“当前是否为受管 Runtime”混成了同一个布尔条件，移除 Guard 会产生权限旁路。
- Runtime 对当前 v2.8 Bootstrap 中的 Provider Secret Map 和 Git Credential 现已 fail closed，并保证错误文本不包含 Secret；Git Credential Cache、Approve/Reject 和 stdin 明文交付代码已物理删除。私有仓库在 Git Broker 完成前保持安全不可用，不能退回长期 Token 注入。
- 具体 `ConversationGuard` Adapter、Guard HTTP Client、签名验证器、Guard 专用 SQLite 表及 `commit_guarded_*` 已物理删除；Goose 对 `ed25519-dalek` 的直接依赖同步移除。`MessageAdmission` Trait 不暴露 Runtime Storage，ACP/HTTP 入口也不再相信 Adapter 返回的 Message/Run 标识，而是使用 Runtime 自己派生的稳定标识和 Canonical Digest，因此 `L1-004` 已完成。

验收标准：Coding Core 可以在无 Enterprise 服务的测试组合中完成 Workspace → Prompt → Tool → Git/Test Facts 主链路。

### L2：固定 Runtime 应用层

根本原因：Session、Run、Event、Approval 已具备较多实现，但还没有与 Enterprise 适配明确隔离。

- [x] L2-001 建立 Runtime Application Facade，Agent Loop 只由该层驱动。
- [x] L2-002 固定 Session、Run、Message、Approval、Event DTO。
- [x] L2-003 保持 Durable Run 与 HTTP/SSE 连接生命周期分离。
- [x] L2-004 保持 Event Log 为客户端恢复事实来源。
- [x] L2-005 保持 Message ID 和 Run Command 幂等。
- [x] L2-006 Approval 只保存请求、等待结果和恢复，不判断企业风险。
- [x] L2-007 所有外部投影改为事务 Outbox，不在 Run 事务中直接调用外部服务。
- [x] L2-008 Runtime 重启恢复不依赖 Guard、Usage 或 Console 可用。
- [x] L2-009 新 Runtime Bootstrap 只包含 Coding 必需字段和不透明、短期的运行材料。
- [x] L2-010 删除旧 Bootstrap 和旧启动路径，不维护历史兼容。
- [x] L2-011 固定 Runtime 数据面安全边界：凭据来源歧义、超限请求、敏感错误反射、内部日志/Remote Credential 泄漏和宿主凭据继承均 fail closed；Code/Prompt 只做资源限制，不做 XSS 清洗或内容改写。

#### L2 当前实施记录（2026-12-08）

- 已建立进程级单例 `RuntimeApplication`，统一拥有 Managed Runtime 的 Session/Run 用例、Agent Loop 启动与事件消费、Steer/Stop、Approval 恢复、Activity/Quiesce、Event Replay/订阅和 Delivery Evidence Run 校验；`AcpServer` 的 Domainry/Praxis HTTP 路由只获取该 Facade，不再为 Runtime HTTP 伪造一个没有真实客户端的 `AcpConnection`。
- Managed Runtime 传输层已不再获取 `StateMachineServices`、`SessionManager` 或 SQLite Storage，也不再直接调用 `reply`、`steer`、`submit_tool_confirmation`、Run Registry 或 Approval/Run 事务；它只负责鉴权、CORS、Path/JSON 参数、HTTP 状态和 SSE 编码。根本原因是旧实现把应用用例塞进 `domainry_http.rs` 的 `AcpConnection`，导致网络连接对象同时成为 Agent Loop、事务和恢复逻辑的 Source Owner，无法证明断线语义、审批幂等和存储边界。
- 通用 `AcpServer::create_connection*` 在 `GoosePlatform::DomainryRuntime` 下现已 fail closed，因此即使未来错误地把 `/acp` 路由接回 Managed Runtime，也不能绕开 `RuntimeApplication` 直接驱动 Agent Loop；Goose CLI/Desktop 的普通 ACP 连接路径保持不变。Delivery Evidence 的采集逻辑已抽成由两种应用入口复用的 Core 查询函数，Runtime HTTP 仍只经过 Facade。
- 新增架构回归，静态约束 Runtime Transport 生产代码不得出现 `StateMachineServices`、`.services()`、`session_manager.storage`、`submit_tool_confirmation` 或旧 `domainry_engine`；新增 Managed Runtime 通用 ACP 构造旁路拒绝、跨 Workspace Scope 拒绝测试。上述测试、Coding-only/Enterprise Admission、SQLite Event 重启回放、Client Disconnect 不取消 Durable Run 均通过；本轮完整 Goose Library Suite 以 `2299 passed; 0 failed` 通过，上轮发生调度抖动的既有 `streamed_error_after_bare_retry_consumes_handoff_context` 本轮也正常通过。`cargo check -p goose --features acp-http`、严格 Clippy、Format 和 `git diff --check` 通过，因此 `L2-001` 已完成。
- `praxis-protocol v9.0.1` 固定 Message/Run/Event/Approval/Activity 合同：Command DTO、Workspace Event、Error Envelope、Activity 和外层 Agent Payload 均拒绝 Unknown Field；Runtime Transport 直接返回受限 `RuntimeErrorResponse { code, message, retryable }`，不反射上游详情。Code 通过正式 Git 包依赖消费同一 Source Owner 类型和 Schema，不复制私有 DTO，因此 L2-002 完成。
- Coding-only Domainry HTTP 已不依赖 Guard：入口验证 Message ID，规范化 ACP/Domainry Content，并从 Workspace/Session/Message ID 生成稳定 Run ID。直接 Prompt/Steer 已使用 Runtime 自己拥有的 `message_commands` 账本，绑定 Message ID、Canonical Content Digest、Session、Run 和 Use Kind；Prompt 将 Command、Run、`RunCreated` 与首个 Message Event 在同一 SQLite `BEGIN IMMEDIATE` 事务提交，Steer 将 Command 与 Message Event 原子提交。
- 活动/终态 Prompt 精确重放返回原 Run 且不追加 Event；Steer 精确重放不重复投递；相同 Message ID 换 Session、Run、Use Kind 或内容会返回固定冲突文案，底层 SQL/路径/内容不进入客户端错误。崩溃后遗留的 Queued Prompt Command 保留给相同请求恢复，而不是被重启清理误判成未知 Run。
- Message Command 账本不依赖 Guard 业务表，修复了原先“建 Run → 追加 Event → 切 Running”跨事务窗口；受管 ACP 和 Domainry HTTP 无论是否注入 Admission Adapter，都统一使用稳定 Message ID、稳定 Run ID 与同一 Prompt/Steer Ledger。
- Stop 已新增 Runtime-owned `run_stop_commands` 账本：当前远端 v2.8 DTO 没有 `command_id`，因此暂以 `Run ID + Session ID + 规范化 Reason` 形成唯一绑定；首次 Stop 在同一 `BEGIN IMMEDIATE` 事务中完成 Run Cancel、Run Event、全部 Pending Approval Cancel Event 和命令落账，完全相同重试返回原 Run 且不追加 Event，替换 Reason/Session/Workspace 则稳定冲突。Agent Cancel Token 只在事务首次提交成功后触发，重放不重复取消。
- Approval 首次决议现在同时保存完整 `ResolveApprovalCommand`；完全相同的重试只返回原 Resolution，不再次投递 Tool Confirmation 或追加 Event，替换 Decision、Device、Version、Response Time 等任何字段返回 `Conflict`。由 Stop/Run 终态自动取消且没有对应决议命令的 Approval 不再被伪装成 `AlreadyResolved`。通用 `finish_run` 同时修复了 Agent 自然结束与 Cancel 并发写终态的竞态，采用数据库 first-terminal-writer-wins，后到者读取已提交终态而不是误报内部错误。
- Runtime Approval 已删除企业风险决策：不再解析 Tool Prompt 中的 `Security Alert` 来推导 High/Medium Risk，不再把 Control Token 转换成 Trusted Device 布尔值，也不再因 Runtime 自己判断设备不可信而拒绝 Approve。审批入口只校验调用凭据；SQLite 只负责 Request/Resolution、Optimistic Version、Event、等待/恢复和精确重放，企业 Tool Policy、Risk 和 Device Trust 由 Runtime 外 Source Owner 决定，因此 `L2-006` 已完成。
- 当前消费的 v2.8 `ApprovalRequest` 仍强制存在 `risk/trustedDeviceRequired`，Runtime 只写固定 `low/false` 占位且绝不读取或执行策略；已发布的 v3 已从 Rust DTO、JSON Schema、Event Schema 和 TypeScript 物理删除两个字段与 `ApprovalRisk` 枚举。切换 v3 时必须删除当前占位构造，不能重新解释为 Runtime 策略或保留双轨兼容。
- Durable Run 已与请求连接解耦：Domainry HTTP 在事务提交 Run 后用独立 Tokio Task 执行，HTTP 返回/断开只丢失响应通道，不取消 Run；ACP Connection Drop 只解除 Client Attachment，不调用 `release_session` 或取消 Token。`ActiveRunDropGuard` 只在独立执行 Task 自身异常退出时回收注册表。新增回归证明 Client Disconnect 后 Run Registry、Cancel Token 和 SQLite Run 均继续存在，因此 `L2-003` 已完成。
- Event Log 已成为恢复唯一事实源：Run、Message、Approval 状态变化先在 SQLite 事务内写入 `workspace_events`，提交后内存广播只充当唤醒信号；List API 按 `afterSequence` 分页，SSE 在订阅广播后先从 SQLite 回放，广播 Lag 时再次从 SQLite 补齐。新增 Runtime 重启回归证明新 `SessionManager` 可从同一 SQLite 按 Cursor 恢复连续 Event。
- 修复了 SSE 的并发发布乱序漏洞：过去两个事务可能按 Sequence N、N+1 提交，却在 Commit 后按 N+1、N 顺序广播；旧逻辑收到 N+1 会直接推进游标并永久跳过 N。现在只有恰好 `last+1` 才直接发送，发现任何 Sequence Gap 都从 SQLite 反查并按序补齐，因此广播不再是事实源，`L2-004` 已完成。
- Runtime 不再拥有外部业务投影 Client 或专用 Code Event Outbox；Run/Message/Approval 状态与对应 `workspace_events` 在同一个 SQLite `BEGIN IMMEDIATE` 事务提交，`workspace_events` 就是 Runtime 唯一的事实 Outbox/Event Log。Enterprise Adapter 只能在 Runtime 外按 Cursor 消费并建设 Console/Audit/Monitoring/Notification 投影，消费失败只能重试和告警，不能回滚已完成的 Coding Run。根本原因是为已经移出 Runtime 的每个 Enterprise 消费者保留专用 Outbox，会重新把 Enterprise Source Owner 和失败语义耦合进 Runtime；通用可重放事实日志才是正确边界。
- 新增源码边界回归，要求 Durable Runtime 事务保留 `append_event_in_transaction`，同时禁止出现 `reqwest`、Guard、Code Event、Usage、Notification、Monitoring、Audit Client 或 `tokio::spawn`；结合 Prompt/Steer/Stop/Approval 原子事务与 Event 重启回放测试，证明事务内没有网络或外部投影副作用。目标测试、严格 Clippy、Format 和 Diff 通过，因此 `L2-007` 已完成。
- Message Prompt/Steer 使用 Message ID + Canonical Digest 账本；Approval 保存完整 `ResolveApprovalCommand`；Stop 在提交 `04a82cf` 后把当前 Protocol 的 `commandId` 持久化为主键，并把 Run、Session、Reason 与 Workspace 绑定在同一 `BEGIN IMMEDIATE` 事务。相同 ID/内容精确重放，替换 ID 或任一绑定字段稳定冲突，重放不重复追加 Event 或再次取消 Agent，因此 L2-005 完成。
- 本轮 Runtime 验证：`cargo clippy -p goose --features acp-http --all-targets -- -D warnings`、`cargo fmt --check`、`git diff --check`、2294 个 Goose Library Test、40 个 Domainry/ACP 数据面鉴权测试、Stop/Approval 精确重放与篡改冲突测试、Legacy Risk/Trusted Device 不参与决策的负向测试、原 ACP Cancel 并发回归测试均通过。第二轮全量 Integration 已通过运行到 External Provider Test 之前的全部测试；`test_claude_code_provider` 与 `test_codex_provider` 在各自运行超过 2 分钟且依赖外部 Provider 进程时人工停止，不能记为全量通过，后续需要在具备稳定 Provider 测试环境时补齐。
- L2-003/004 新增的 Disconnect 不取消 Run、Runtime 重启 Event Replay 两项测试均通过，Clippy/Format/Diff 继续通过。加入两项测试后的 2296 项全库并发运行在完成 2295 项后，既有 `streamed_error_after_bare_retry_consumes_handoff_context` 用例等待超过 2 分钟被人工停止；该用例随即单独执行 0.49 秒通过，因此记录为并发测试抖动，不能把这一次 2296 项运行记为全量通过。
- Durable Run、Event Log、Approval 和重启恢复路径已不含 Guard/Usage/Console Client 或专用业务表；外部服务故障只影响新的企业边界调用，不参与 `fail_incomplete_runs_after_restart`、Queued/Running 状态恢复或 Event Replay，因此 `L2-008` 已完成。
- Protocol v9 的 `RuntimeBootstrap` 唯一结构只包含 Version、当前 Runtime Access Secret、Runtime ID、不可解释的 Runtime Owner Key 和一次性 Runtime Identity Bootstrap；Workspace ID、Coding Agent、Model 与 Repository 已移到 Runtime Ready 后的独立 Workspace Ensure 合同。旧 Guard/Conversation/Usage/Code Event、Model Secrets 与 Git Credential 字段通过 `deny_unknown_fields` 直接拒绝，`Debug` 对两类 Bootstrap Secret 固定脱敏。
- 同一协议同时从 Control→Node 的 `RuntimeLaunchPolicy` 删除 Usage Scope、Credential Reference、Pricing 和 Max Output Token；生成的 JSON Schema/TypeScript 已更新，未上线阶段的 v2 开发兼容基线已一次性重置，没有保留旧字段、双写或迁移逻辑。
- 协议已把带业务判断歧义的 `DeliveryEvidence` 替换成原始 `ExecutionEvidence`，只报告 terminal Run、Git 和可选 PR 观察，不再伪造 Tests/Deployment/Release 的 `not_verified` 结论；TypeScript Package 增加 `prepack` Build，避免发布时携带本地旧 Dist。
- Protocol v9.0.1 已以提交/标签 `9f02ae9` / `v9.0.1` 与 `go/v9.0.1` 正式发布，Code/Node/Control/Relay 均消费正式包；Runtime CLI 只从 `0600`、`O_NOFOLLOW`、`O_CLOEXEC` 的一次性文件读取并删除新 Bootstrap，唯一 HTTP 路径为 `/praxis/v1`。源码中不存在旧 `/domainry/v1`、`_domainry/*`、v2.8 包或并行启动入口，因此 L2-009/010 完成；阶段 B 仍需统一执行最终协议/恢复/攻击验收。
- Runtime 数据面已补齐确定性安全边界：所有 Token Header 必须唯一，ACP Header/Query 双来源、重复 Query、Approval Control/Secret 双来源一律 `401`；Runtime HTTP Body 固定上限 `2 MiB`，Terminal Command `64 KiB`、Workspace Path `4 KiB`，Message Admission 固定 `256` 个 Content Block、`16` 个附件、累计 `1 MiB` 文本和 `1 MiB` 二进制上限。响应统一加入 `no-store`、`nosniff`、`no-referrer`、Permissions Policy 和禁止脚本/表单/Frame 的 CSP；这些边界只拒绝超限或歧义输入，不删除 `<script>`、JSX、Diff、Tool Result 或代码文本。
- OAuth Browser Callback 只接受唯一非空 State，网络错误不再格式化可能含 `code/state` 的 URL，下游返回的任意 HTML 不再转发，成功只返回 Runtime 固定静态页面。原 `/domainry/v1/workspaces/{workspace_id}/logs` 已物理删除：根本原因是 Runtime 自身日志可能包含 Provider 诊断、Token、宿主路径或其他调用内容，不能作为 Coding 数据面 API。Git Remote 只返回结构化解析后的公开 `http/https/git/ssh` URL，并清除 Username、Password、Query 和 Fragment；本地路径、SCP 歧义语法和 `file:` Remote 不返回。`git/gh` 失败不再反射 Stderr。
- Managed Runtime 启动前会拒绝继承的云访问密钥、Workload Identity Token、Provider/API Token、数据库 DSN、代理控制、Docker/Kubernetes 控制入口、SSH Agent/AskPass，以及 Docker Socket、Containerd Socket、Kubernetes/EKS/Azure Workload Token 挂载；错误只返回稳定文案且不格式化 Value。Runtime Access Secret 仍只从 `0600`、`O_NOFOLLOW`、`O_CLOEXEC` 的一次性 Bootstrap 文件读入内存并立即删除，不放入环境变量。该代码级门禁不能替代 Node 的容器 Network/Metadata/Volume/Seccomp 隔离，相关 `S0/I1` 项仍保持未完成。
- `L2-011` 验证已通过：2 个 Remote URL 脱敏测试、8 个 Runtime Bootstrap/环境/仓库安全测试、10 个 Message Admission 资源上限测试、46 个 Runtime/ACP 鉴权与 HTTP 安全集成测试、完整 Goose Library `2307 passed; 0 failed`、严格 `cargo clippy -p goose --features acp-http --all-targets -- -D warnings`、Format 和 Diff Gate。内部日志路由的正向不可达、重复凭据、Header/Query 歧义、Body 超限、Security Header、OAuth 固定响应及错误不反射均有代码或负向回归约束，因此本项完成。

验收标准：Runtime 在 Enterprise 服务全部关闭时仍能启动、执行、断线恢复和重启恢复。

### I1：重构 Runtime Driver 和 Node 拓扑

根本原因：当前把 Praxis Node 当成所有部署的统一前置层，混淆了云编排 API 与远程宿主机代理。

- [x] I1-001 在 Go Control 定义最小 `RuntimeDriver`：Provision、Stop、Remove、Inspect。
- [x] I1-002 可选能力使用独立小接口，不把 Snapshot、Exec、Quota、Relay 强塞进基础接口。
- [x] I1-003 实现 Kubernetes Runtime Driver，由 Control 直接管理 Pod、PVC、资源限制和镜像 Digest。
- [x] I1-004 Kubernetes Driver 不依赖通用 Praxis Node 完成 Pod 生命周期。
- [x] I1-005 只有 HostPath、XFS/Volume Quota、宿主机快照等本地能力才使用 Thin Node Agent。
- [x] I1-006 把现有 Rust Node 收敛成 Remote Docker Runtime Driver 的远端代理。
- [x] I1-007 Remote Node 只开放受限 Praxis Runtime Driver 命令，不暴露 Docker Socket。
- [x] I1-008 同机开发提供 Local Docker Driver，可直接使用本机 Docker，不走远程 Node 协议。
- [x] I1-009 Relay 只服务 NAT 后远程 Runtime；Kubernetes 内网连接不强制使用 Relay。
- [x] I1-010 把 Runtime 分配键改成用户执行主体（建议 `tenant_id + user_id + execution_profile`），不再以 Workspace 分配容器。
- [x] I1-011 建立状态漂移检测、幂等 Provision 和失败清理，不依赖 HTTP 请求生命周期维持创建过程。
- [x] I1-012 为不同 Driver 明确故障域、权限、连接和数据持久化模型。
- [x] I1-013 在用户 Volume 下建立 `/workspaces/{workspace_id}`，Session/Run 必须绑定 Workspace，并把文件、Git、终端和工具的默认工作目录及事件归属指向该 Workspace。
- [x] I1-014 将 Agent 登录态、Provider 缓存和 Runtime SQLite 放在用户级目录；Repository、Git 状态按 Workspace 组织，但不把相同 UID 下的目录划分描述成强安全隔离。
- [x] I1-015 Workspace 删除只清理自己的目录和数据；只有用户全部 Workspace 无活动 Run 且达到空闲策略时才停止用户 Runtime。
- [x] I1-016 如果产品后来要求同一用户的 Workspace 相互不可信，为每个 Run 增加子容器、Mount Namespace 或等价沙箱；不能只靠路径前缀检查。
- [x] I1-017 明确一个 Remote Docker Host 一个 Node、一个 Node 管理多个用户 Runtime；禁止把 Node 生命周期绑定到用户或 Workspace。
- [x] I1-018 定义签名的声明式 `EnsureRuntime`，固定字段和安全模板，禁止传入任意 Docker 参数、HostPath、Socket、Privilege、Capability 或 Host Network。
- [x] I1-019 Runtime Identity Bootstrap 由 Identity/Control 签发并绑定 Tenant/User/Runtime/Node/Image Digest/Fencing/TTL；Node 只能一次性交付，不能签发或扩大身份。
- [x] I1-020 Runtime 首次启动生成自己的密钥对并兑换短期 Runtime Principal；Node 不接触 Runtime 私钥，重建后重新 Bootstrap。
- [x] I1-021 Remote Docker Node 回报可验证 Launch Receipt：Runtime/Node、Image Digest、Security/Network Policy Revision、Fencing、Owner Volume ID、隔离 Network ID、Container ID 和启动时间，不回报 Tenant/User 自报值、Endpoint、Token、Prompt、代码、Tool Result 或业务 Secret。Kubernetes 不经过 Node，Pod UID 及等价回执由 Control 的 Kubernetes Driver 直接观测和持久化。
- [x] I1-026 为 Kubernetes Driver 建立与 Remote Docker 同等的 Control-attested Launch Receipt，精确绑定 Pod UID、PVC UID、Service/NetworkPolicy UID、Image Digest、Security/Network Policy Revision、Fencing 和启动时间；不伪造 Node 或复用 Node 签名。
- [x] I1-022 从 Node 删除 `RuntimeSources`、Secret Lease/Redeem、Usage Grant 和 Guard/Code Event Credential 组装；这些能力移到 Runtime 外的 Enterprise Broker/Adapter。
- [x] I1-023 Client/Control 连接票据由 Identity/Control 签发并绑定 User/Runtime/Audience/TTL；Node 只提供 Endpoint/Relay 通道，不成为用户授权 Source Owner。
- [x] I1-024 Snapshot/Artifact 上传使用单 Runtime、单对象、短期的上传 Capability；Node 不持有平台对象存储或云账号长期凭据。
- [x] I1-025 `praxis-control` 的 Workspace、Environment、Placement、Command Queue 和 Runtime 路由事实使用 DB0 Host Database 合同；开发 SQLite、生产 PostgreSQL/MySQL/TiDB 共用同一 typed binding，调度/授权逻辑不得按 Driver 分叉。

验收标准：同一用户打开多个 Workspace 时只存在一个 Runtime 容器，Session/Run 能稳定路由到正确 Workspace；不同用户的 Runtime、Volume、SQLite、登录态、缓存、Secret 和网络身份严格隔离；Kubernetes 环境无需通用 Node 即可创建用户 Runtime，远程 Docker 环境通过 Thin Node 安全运行，两者复用同一 Control 领域状态和 Runtime Port。

- **Local Docker Driver 已进入 Go Control 组合（2026-12-10）：** `local_docker` 仅在 `PRAXIS_CONTROL_DEVELOPMENT=true` 时允许，直接调用同机 Docker CLI，不经过远程 Node 命令协议。Driver 使用不可变 Runtime/Egress Broker 镜像、用户级 Quota Volume、独立 `internal` Network、loopback 动态端口、非 root/Drop ALL/No New Privileges/Seccomp/只读根和固定资源上限；Bootstrap 仅通过 stdin 交付，敏感命令输出和错误会清零且不进入日志。公网只允许经过固定 Egress Broker，Policy 以 Runtime Container IP 绑定十分钟 Destination Capability，拒绝 IP/Metadata 目的地；Identity/Model/Git 开发容器是显式配置的唯一额外 Peer。每次 Reconcile 都重新核对 Image/Spec Digest、Fencing、Mount Subpath、Volume Quota、环境变量、Port Binding、Network Peer 和 Broker 拓扑，漂移会停止 Runtime 并 fail closed。Go Unit/Security Test 源码已补齐，本阶段只执行 `go test -run '^$' ./...` 类型编译和 Diff Gate，真实 Docker 生命周期、Quota Driver、网络逃逸、Bootstrap 泄漏和并发故障用例保留 Stage B。该历史检查点只完成 `I1-008`，当时 `I1-015/024` 仍开放；`I1-015` 已由下一条空闲停机检查点关闭，`I1-024` 已由后续 Snapshot/Artifact 检查点关闭。

- **用户 Runtime 空闲停机与唤醒闭环已发布源码检查点（2026-12-10）：** `praxis-protocol v8.0.1`（`cde1148`）把 `WorkspaceActivity.activeRuns/lastActivityAt/safeCheckpoint` 固定为跨语言严格合同；Praxis Code `38940d1` 在 Runtime 私有 SQLite 中单例、单调持久化 Runtime 活动时间，并从全部 Workspace 的事件、Session、Run 和元数据聚合用户级活动。Workspace 删除先拒绝活动 Run，再只把 `/workspaces/{workspace_id}` 原子改名到 Runtime 私有 Trash；数据库事务只删除对应 Workspace 记录，失败会恢复目录，最后删除 Tombstone，不删除用户 Runtime、兄弟 Workspace、用户级登录态或 Provider 缓存。Control `92e11ac` 只扫描 Ready 的用户 Runtime，先读活动事实，达到 IdleTimeout 后再次 Quiesce 全部 Workspace，并且只有二次事实仍为零活动 Run 且具有全量 Safe Checkpoint 才停机；活动变化会 Resume，Prompt/Steer 与停机竞态因此在 Runtime 侧被封闭。Kubernetes/Local Driver 直接 Stop 并持久化 Stopped Observation，Remote Docker 通过签名 Stop Command 与 Node Observation 完成状态闭环；后续会话或 Workspace Start/Resume/Reserve 会把同一用户 Runtime 原子转为 Provisioning 并复用用户 Volume 唤醒。Node `b9d1866` 消费当时的 v8 合同。Rust `cargo check --tests`、Go `go test -run '^$' ./...` 和格式/Diff Gate 已通过，未执行测试用例；真实 Docker/Kubernetes、远程 Node 离线/重放、Prompt-vs-Stop 竞态和多副本故障验证保留 Stage B。因此 `I1-015` 源码闭环完成；`I1-024` 在该历史检查点仍开放，后续由下一条检查点完成。
- **Snapshot/Artifact 单次能力链已发布源码检查点（2026-12-10）：** Protocol `v9.0.0`（`0952ac4`）把 Snapshot Command/Receipt 精确绑定 `Runtime + Node + Fencing + SafeCheckpoint + NodeSnapshotID`，并新增单用途、单对象、最大字节数、两分钟 TTL 的 Artifact Upload Capability；`v9.0.1`（`9f02ae9`）进一步让 Rust `Debug` 与 Go `String/GoString/Format` 全部固定脱敏 Bearer Token。Control `0a1feb7` 从 Human Principal 派生 Tenant，用 Tenant-scoped 外部 Snapshot ID 映射全局不透明 NodeSnapshotID；Capability Token 只保存 SHA-256 Digest，领取使用 CAS 从 `issued→uploading` 单次消费，Ready Observation 必须匹配已完成上传的 Upload ID、Digest、Size、Runtime、Node 与 Fencing，Failed Observation 在同一事务吊销未完成能力。Node `275d999` 不接收 Bucket、对象存储 URL、云账号或可复用凭据，只把快照流式上传到由本地配置固定的同源 Control 路径；Bearer 进入可清零内存且不落 Node SQLite，失败只上报无 Artifact 元数据的 Failed。Control `6dda450` 在生产只监听 TLS 1.3，Node 生产只接受 HTTPS 并可加载显式 CA，禁用代理和重定向；Deploy `415753a` 为 Node/Edge 挂载同一 CA、把对象写入 Control 私有 PVC、保持内部 Artifact/Node 路径不经 Edge 暴露，本地 Compose 只有显式 `--development` 才允许 HTTP。Code `5ca860e` 与 Relay `2b659b8` 已统一到 v9.0.1。跨 Tenant 同名 Snapshot、一次性 Token、失败吊销、Digest/Size 绑定、自报 Tenant/幂等错配、Token 不回显/CORS/复用/超限等测试源码已写入；Stage A 只执行 Rust/Go/TypeScript 生成与最小编译、Compose/Helm 静态边界和 Diff Gate，没有执行测试用例、真实大文件传输、对象存储故障或攻击验收。因此 `I1-024` 的源码与生产 Adapter 接线完成，Stage B 验收仍开放。

- **Go Control 已成为唯一镜像与部署入口，Driver 链仍未接线（2026-12-09）：** `cmd/praxis-control` 固定单端口 `31900`，组合 DB Host、Migration、SQL Repository、Human Identity、管理 API、`/live`、`/ready` 和 Source Owner 前端制品；`deploy/Containerfile` 只复制 Go Module、`cmd` 与 `internal`，以非 root `10002:10002` 运行，不构建旧 Rust Binary。Compose/Helm 已删除 Rust CLI 参数、Console Context HMAC、Control Node Enrollment/Model/Conversation/Relay 密钥挂载，改为显式 Identity Endpoint/Issuer、精确 `praxis-control` Audience 和管理 Origin；Compose Config、Helm Render、部署边界脚本和 Diff Gate 均通过。纯领域层继续定义 `tenant_id + user_id + execution_profile` Owner、Opaque Owner Key、Runtime/Workspace、不可变 Image Digest、资源上限、Security/Network Policy Revision、Fencing Revision 和确定性 Spec Digest；`RuntimeDriver` 只暴露 Provision/Stop/Remove/Inspect，Snapshot、Diagnostic Exec、Quota、Relay 使用独立小接口，因此 `I1-001/002` 完成。实际 Local Docker/Kubernetes/Remote Node Driver、Runtime Bootstrap 和 v3 Connection Ticket 尚未进入 Go Composition，不能把“Go 入口切换”误报为 Runtime 编排闭环。
- **Control DB0 已进入 Go 运行入口，但 `I1-025` 仍开放：** Go Binding 已建立 SQLite/PostgreSQL/MySQL/TiDB 共用的 Domainry ORM Profile/Renderer、Checksum/Dirty Migration Ledger，以及显式 `runtime_owners`、`runtimes`、`control_workspaces`、`runtime_commands` 表；不存在 Prompt、代码、Secret、Token、HostPath、Docker Socket 或 Privileged 列。Owner 唯一键是 `tenant_id + user_id + execution_profile`，Runtime 唯一键是 `tenant_id + owner_key`，所有读取、更新、Observation 和 Workspace 删除都带 Tenant/Owner/Fencing 谓词。SQLite 集成测试证明同租户同 User/Profile 重复请求复用一个 Runtime，不同租户即使 User ID 相同也分配不同 Owner/Runtime；配置变化只提升当前租户 Fencing；跨 Tenant Observation/Failure/Workspace Delete 零行命中；Workspace 路径只能从 ID 派生为 `/workspaces/{workspace_id}`，删除 Workspace 不删除 Runtime 或兄弟 Workspace。四方言 DDL/Query Contract、全量 Test/Race/Vet/Build、Govulncheck 和 Diff Gate 已通过。Environment、Repository、Session、Placement、Node、Command Worker 和 Runtime 路由事实仍未全部迁入 Go 组合，真实 PostgreSQL/MySQL/TiDB 容器合同也未完成，所以不能提前勾选 `I1-010/011/013/015/025`。
- **Control Human 管理读取已接入 Go Binary 与部署（2026-12-09）：** `/api/control-management/v1/runtimes` 与 `/api/control-management/v1/workspaces` 只从已验证 Human Principal 派生 Tenant，请求自报 `tenant_id`、Tenant/User Header、Cookie 或重复 Bearer 在业务查询前拒绝。当前管理页要求精确 `code.control_resources.read` 且必须具有 Tenant-wide `all` Data Scope；Owner/Org Scope 不会因为只有 Capability 字符串而自动扩大为全租户。Runtime/Workspace SQL 在四种方言上均强制 Principal Tenant，响应物理省略内部 Endpoint、Owner Key、Secret、Token、Prompt、代码和 Tool Output。Exact-Origin CORS、无 Credential CORS、数据库时间 + Revision CAS 的多副本共享限流、低敏 Security Event 与并发限流反例均已建立；事件不保存原始 Origin、IP、Cookie、Body 或 Token。Human Identity 组合只使用请求自身 Bearer 做 Principal/Access Bundle，显式拒绝长期 Identity Service Token 环境变量；因此 `UI-006/009` 已完成。旧 Rust HMAC Source 已物理删除，Go Binary 是唯一入口，`CLEANUP-007` 已完成；生产签名目录/Edge、Permission Reconcile、Runtime Bootstrap 和 Connection Ticket 仍 fail closed，`UI-017`、`SEC0-025`、`CLEANUP-016` 和 `I1-025` 继续开放。
- **Local Docker/Kubernetes Driver 仍继续 fail closed；Remote Node 的 v4 Runtime/Relay 连接链已接线（2026-12-09）：** `praxis-protocol` 已以唯一 v4 合同同时提供 Rust、TypeScript、JSON Schema 和正式 Go Module，Go Control 不再复制 DTO。Control 从已验证 Human Principal 和 Tenant-scoped Workspace 解析 Runtime，只使用 Node 心跳回报且经 Runtime `/praxis/v1/runtime/identity` 再验证的 Runtime Principal；Connection Ticket 由 Identity 使用 Runtime Principal 签发，分别固定 `relay_node_tunnel`/`relay_client_proxy` Purpose、`praxis-relay` Audience、Tenant/User/Runtime/Node/Route/Authorization Revision、Holder Key Thumbprint 和最长 60 秒 TTL。Node Tunnel 绑定已注册 Node Ed25519 Key，Client Ticket 绑定客户端独立 Ed25519 Key；Node 只执行 `ConnectRelay/DisconnectRelay`，不签票、不决定 Tenant/User/Capability。Relay 对 Node/Client DPoP、`ath`、Method、Canonical URI、Purpose、Route 和一次性重放缓存逐项验真，Runtime Access Token 仅用于 Client↔Node AES-256-GCM 密文，不交给 Relay。桌面端 DPoP 私钥只存在 Tauri Rust 内存，前端只取得 Thumbprint；原生请求只允许规范 Relay HTTPS 路径、固定 Content-Type、无重定向、32 并发、6 MiB 请求和 64 MiB 流上限，错误正文不反射。Web 不获得跨域 Relay 放行。Kubernetes NetworkPolicy 现精确允许 Node→Control、Node→Relay 和 DNS；修复了旧 Helm 条件块把 Control/Console/Node/Gateway 策略整段跳过的语义缺陷，并默认启用 NetworkPolicy。Control/Node/Desktop 已完成 Stage A 最小类型编译，Helm Lint、Render 和部署边界静态门禁通过；测试执行保留到 Stage B。因此 `I1-023` 源码与生产 Adapter 完成，`I1-009` 仍等待 Kubernetes Direct Driver，`I1-003~008/010~021/024~025` 不因 Relay 链路顺带关闭。
- **Protocol v4 已发布、Control Workspace 操作主链已落到 Go 生产入口（2026-12-09）：** `praxis-protocol v4.0.0` 已发布 GitHub Release 与 npm Tarball，Go Module 消费固定到包含 Node Directory 合同的已发布 Commit；Control 新增 `/api/code/v1/config`、`/nodes`、`/workspaces/command`，只接受唯一 Bearer、精确 `code.workspaces.read|manage` 权限和 Principal 派生的 Tenant/User，拒绝 Cookie、自报 Tenant/User/Principal、客户端指定 Node、镜像、资源、直接 Repository URL、Environment/Binding/Budget 以及歧义 Header。创建流程按 `tenant_id + user_id + execution_profile` 复用一个 Runtime，Node/镜像/资源/Security/Network Revision 全由 Control 的只读发布配置决定；Workspace 只映射用户 Volume 下的 `/workspaces/{workspace_id}`。Workspace Desired State、命令指纹、删除数据语义、Placement 与 Reconcile Cursor 持久化到 DB0 Typed Schema，后台 Reconciler 使用 CAS 将 `ensure/quiesce/resume/delete` 发给精确 Runtime；删除 Workspace 不删除共享 Runtime。创建命令在任何 Runtime 分配前先用 `tenant + user + command_id + request_digest` 对账，HTTP `Idempotency-Key` 必须与协议 `commandId` 一致，观察写回必须先命中同一用户命令记录，避免重放请求分配额外 Runtime 或同租户跨用户更新。Runtime 配置以不可变镜像 Digest、服务端 Profile 和 Agent Allowlist 进入 Compose/Helm；缺少 Digest 时部署 fail closed。应用层、HTTP 与数据库负向测试源码已写入，本阶段只执行 `go test -run '^$' ./...` 类型编译、TypeScript Typecheck、Helm/Compose/静态边界 Gate，未执行测试用例。`I1-010` 的生产分配键与 Workspace 主链已实现，但 Kubernetes/Local Driver、Runtime 失败清理、Environment/Repository Broker、Idle 停机和完整 DB0 事实仍开放，因此不提前勾选 `I1-011/013/015/025`。
- **Kubernetes Driver、恢复循环与直连数据面已进入生产组合（2026-12-09）：** Control 只接受显式 `kubernetes` 或 `remote_docker` Driver；Kubernetes 模式不选择、不伪造 Node，直接创建并持续 Inspect Pod/PVC/Service/NetworkPolicy。数据库按 Driver 分批读取待协调 Runtime，后台每两秒执行一次有界 Reconcile；相同 Spec 幂等复用，Failed/Stopped 或启动超时对象先安全删除再以新的一次性 Bootstrap 重建，Ready 后才绑定 Connection。Kubernetes Connection 不经过 Relay：Control 只把已验证的固定 `.svc:3000` Endpoint 映射为同源 `/api/runtime/v1/runtimes/<scope>`，受限 Gateway 再解析到唯一 Runtime Service。Runtime 根访问密钥不持久化、不返回客户端；连接只签发最长 60 秒的 Runtime Access Capability。Identity Bootstrap 在 Kubernetes 下允许 Node 为空但仍绑定 Tenant/User/Runtime/Image Digest/Security/Network/Fencing/Audience/TTL，Runtime 内生成 Ed25519 私钥并以 DPoP 兑换 Principal；重建重新 Bootstrap，Control、Node、PVC 和响应都不接触私钥。因此 `I1-003/004/009/010/011/019/020` 源码完成；Stage B 仍需真实 Kubernetes、并发、多副本、故障注入和攻击验证，`I1-005~008/012~018/021/024/025` 不因本链路顺带关闭。Node/Control/Deploy 源码检查点已分别发布为 `d0cc3fe`、`dc2a670`、`923f2d6`。
- **Remote Docker 用户级 Volume 与 Agent 状态目录已收口（2026-12-09）：** Node 不再以 Runtime ID 命名数据盘，而以 Opaque Owner Key 的 SHA-256 派生稳定 `praxis-owner-<digest>-data`，同一用户 Runtime 重建继续使用同一 Volume 且名称不暴露 Owner。Volume 初始化只用无网络、只读根、Drop ALL + CHOWN 的有界辅助容器建立 `workspaces/runtime/home` 三个 `0700` 子目录；主 Runtime 只把精确 `volume-subpath` 分别挂到 `/workspaces`、`/var/lib/praxis`、`/home/praxis`，并固定 HOME/GOOSE/XDG 环境。Inspect 同时核对 Docker 顶层 Mount 和 HostConfig Mount Spec 的 Volume Name、Target、ReadOnly 与 Subpath，错误子目录、整盘挂载、额外挂载或其他用户盘都 fail closed。Snapshot 继续只读打包 `workspaces` 子目录，不包含 Runtime SQLite、Provider Cache、HOME 或 Codex Token。Node `bd02df3` 已推送；Praxis Code 已把 Codex Home 从 Workspace/`/run` 改为用户 Runtime 的 `/var/lib/praxis/coding-agents/codex`，多 Workspace 共享同一认证管理器且删除 Workspace 不删除用户登录态，但该改动仍处于未发布的 Praxis Code Stage A 工作集，只完成 Cargo Check。因此 `I1-014/S0-014/S0-015` 暂不勾选，必须先形成 Praxis Code 可审计发布边界并在 Stage B 验证重启、跨用户、Snapshot 与恶意 Mount 反例。
- **Remote Docker 签名 Launch Receipt 已发布源码检查点（2026-12-10）：** `praxis-protocol v5.0.0` 已作为不兼容协议正式发布，Runtime Spec 必须同时携带 Security/Network Policy Revision，不保留 v4/v5 双读。Node `65aeb93` 从 Docker inspect 取得并校验 Container ID、StartedAt、隔离 Network ID 和 Owner Volume，只在完整 Volume/Network/Mount/Capability/Seccomp/资源隔离复核通过后把低敏 Receipt 纳入 Ed25519 签名 Heartbeat。Control `4f1d252` 只从已验证 Assignment 派生 Tenant/Owner，精确比对 Runtime/Node/Image/Policy/Fencing/Owner Volume/启动时间，Ready 缺少 Receipt、非 Ready 携带 Receipt、资源 ID 重复或任一漂移均拒绝整个 Heartbeat；Receipt 与 Heartbeat Sequence 在 DB0 同一事务替换，持久层没有 Endpoint、Access Token、Principal Token、Prompt、代码或 Tool Result 列。Rust/Go/TypeScript 协议、Node 和 Control 均只完成代码生成与类型编译，未执行测试用例；真实 Docker 资源替换、Heartbeat 重放/并发、四数据库约束与安全攻击验证保留到 Stage B。Kubernetes 使用独立的 Control-attested Receipt，不复用或伪造 Node 签名。
- **Kubernetes Control-attested Launch Receipt 已发布源码检查点（2026-12-10）：** Control `befc0b1` 把 `RuntimeDriver.Inspect` 改为接收完整期望 `RuntimeSpec`，不再只用 Identity 看 Pod 状态。Ready 前会重新核对 Pod 完整安全 Spec、Owner PVC 容量/存储类/标签、ClusterIP Service 和 Runtime NetworkPolicy，然后只从 Kubernetes API Server 对象取得 Pod/PVC/Service/NetworkPolicy UID 与主容器 `StartedAt`。证据不经 Runtime 或 Node 自报，不携带 Endpoint、Token、Secret、Prompt、代码或 Tool Result；Ready Observation 缺少或脱离 Receipt 即 fail closed。Observation 与 Receipt 在 DB0 同一事务提交，Provision 失败、Spec/Fencing 变更或非 Ready 状态会删除旧 Receipt，不允许用上一个 Pod 的成功证据冒充当前实例。此处是受信 Control 对 API Server 的直接观测，因此不新增共享 HMAC，不伪造 Node 签名。测试源码已覆盖 UID/StartedAt、Receipt 脱离、SQLite 原子持久和失败清理；本阶段只执行 `go test -run '^$' ./...` 类型编译，真实 API Server/CNI/四数据库和攻击用例仍保留 Stage B。
- **Control→Node 签名声明式命令已正式发布（2026-12-10）：** 源码审计确认旧链只有 Node→Control 的 Enrollment HMAC/Heartbeat Ed25519 证明，Control 返回的 `NodeHeartbeatResponse.commands` 没有任何独立认证，Node 收到成功 HTTP 后即递增序号并执行；网络劫持者因此可以伪造合法形状的 Create/Start/Stop/Delete/Relay 指令。`praxis-protocol v6.0.0` 现强制每份下行响应携带专用 Control Command Ed25519 证明，签名载荷精确绑定 Key ID、目标 Node、Heartbeat Sequence、签发/过期时间和完整强类型命令列表，Trust Bundle 固定 `issuer=praxis-control`、`audience=praxis-node` 且支持多公钥轮换；不保留 v5/v6 双读。Control `906eb9b` 只从私密文件加载 32-byte Seed，以独立 Key 签名，并且只有签名成功后才把 Durable Command 标为已投递；Enrollment HMAC、Node Heartbeat Key 和 Service Workload Key 都不能冒充该 Key。Node `b32c018` 通过正式 v6 Git 包依赖加载只读公钥 Bundle，严格核对目标 Node、当前 Sequence、30 秒寿命、Canonical Base64url、Key ID、Ed25519 签名和命令上限；任一失败时不递增 Sequence、不执行 Runtime/Relay/Snapshot 命令。Linux/macOS/Windows 安装器要求 HTTPS Control URL，并显式安装 Control Command 与 Guard Admission 两份公钥 Bundle。Deploy `42bb0dd` 为 Compose/Helm 分离挂载 Control 私钥和 Node 公钥，开发身份生成器同时产出同源 Key ID/Bundle，静态门禁拒绝漏挂。Stage A 只完成代码生成、格式化、`cargo check --all-targets`、`go test -run '^$' ./...` 最小编译和 Compose/Helm 静态渲染，没有执行测试用例；篡改、重放、时钟偏移、Key Rotation 和真实 TLS 链路统一留到 Stage B。签名只解决完整性与来源认证，Bootstrap Secret 的传输保密仍必须由生产 HTTPS/mTLS 或后续 Node 公钥加密保证，不能把“已签名”误写成“明文链路可安全传 Secret”。
- **Human Token 精确 Audience 阻塞已在源码层解除，但不是整产品发布完成（2026-12-09）：** Domainry Identity SDK `v0.1.58` 已支持私密文件 Browser Credential；Control、Identity、Usage、Secret 分别拥有自己的 `/auth/code/exchange|refresh|logout` Source Owner 边界，生产凭据以私密文件挂载。Console 使用 Authorization Code + PKCE/State，为模块声明的精确 Audience 调用对应 Source Owner Broker；目标 Access Token 只存在于闭包内存，401 只串行刷新一次，退出与刷新使用代际防竞态，Refresh Credential 不暴露给模块、LocalStorage、URL、DOM 或日志。Identity Catalog 精确限制 Source/Target Application、Redirect 与 Owner，统一 Edge 只发布同源固定路径。因此原先“把 Console Token 横向复用到所有服务”的根因已消除，不能再通过共享 `aud=user`、BFF Service Token、Header 改写或放宽 Audience 跑通。剩余发布阻塞转为 Stage A 其他开放项和 Stage B 全量验证；`ID0-004/005/014/015` 等更宽的企业认证/JWKS/全服务验收仍不能因 Browser Token Broker 顺带勾选。

#### I1 当前实施记录（2026-12-08）

- 已先冻结 Control → Node → Runtime → Node → Control 的身份协议：一次性 Bootstrap 是启动命令必填项，Runtime Principal 回报是独立 DPoP 类型，不复用现有本地 HMAC `RuntimeAccess`，也不允许私钥穿过协议。
- 当前完成了 v3 协议 Source Owner、`v3.0.0` 正式发布、Identity 签票边界和 Relay 本地验票/路由边界，尚未完成 Control/Node/Runtime 消费端接线，因此不提前勾选 `I1-019/020/023`。下一步依次是：消费端切换唯一 v3.0.0 正式包；Control 按 Principal 派生 Runtime Owner 并使用 Identity Service Principal 申请 Bootstrap；Node 仅通过 tmpfs/stdin 一次性交付；Runtime 内生成 Ed25519 密钥并兑换 DPoP Principal；Runtime Ready 后由 Control 单独 Ensure Workspace；Node 只回报非私钥 Principal 状态；Control 用该 Principal 分别申请 Node Tunnel 与 Client Proxy Purpose Ticket；Node 执行 `ConnectRelayCommand`，Client 只消费 `RelayClientProxyAccess`。旧 Control/Node HMAC 已删除，不再列为后续步骤。
- `praxis-relay`、Control 和 Node 的旧共享 HMAC 签发/消费代码都已物理删除；当前安全地返回无 Relay，而不是保留不可达兼容实现。v3 链路完成前不得为了“先跑起来”恢复共享 HMAC、把变量改名后保留、让 Node 代 Runtime 生成密钥、把 Bootstrap/DPoP/Connection Ticket 放入环境变量、用户 Volume、镜像层、日志或错误响应，也不得以本地 path 依赖把未发布协议偷偷接入其他仓库。
- `praxis-node` 已完成第一段职责收缩：删除 Secret Endpoint/Token/Caller、Lease/Redeem 和 Provider/Git Credential 解析；Model Credential Reference 以及需要 Credential 的首次私有 Clone 都在 Usage 调用和 Runtime Bootstrap 前拒绝，Repository Bootstrap 永不携带 Credential，旧协议 Secret Map 固定为空。Package、CLI、安装器和默认数据目录已改为 Praxis 命名，同时保留了用户原有的容器镜像 Digest 固定和“本地已有镜像不重复 Pull”改动。
- Node 已删除 `RuntimeSources` 并以只处理 Coding Agent/Model Metadata/无凭据 Repository 的 `RuntimeLaunchBindings` 取代；Secret Lease/Redeem、Usage Endpoint/Token/Grant/Pricing、Guard 配置/Token、Identity/Code Event Endpoint 与 Notification Service Credential 均已从 CLI、进程状态和 Runtime Bootstrap 组装路径删除，`I1-022` 已完成。`praxis-code` 同步删除 Runtime Usage 客户端和 Code Event 投影客户端。已发布 v2.8 协议仍把 Secret/Usage/Guard/Code Event 字段定义成必填项，Node 只能暂时序列化全空、无能力字段与非敏感 Workspace ID；Runtime 不读取这些字段，下个协议制品必须物理删除，不能把空字段重新解释成 No-op 授权。
- Node 本地 HTTP 暴露面已同步收口：只有 `/health` 匿名，`GET /v1/node` 与 Runtime Command 统一要求 `x-praxis-node-token`；缺失、错误及旧 `x-domainry-node-token` 均返回 401，避免同机低权限进程枚举 Node ID、容量与全部 Runtime。该 Token 仍是过渡期本地凭据，最终 Node/Control 合同必须使用 Service Principal/签名命令，不能把它开放给 Console 浏览器。
- **Node 敏感文件读取与内存生命周期已加固（2026-12-09）：** Control Enrollment Credential、Node Signing Key、本地 API Token、Runtime Admission 公钥 Bundle 和 Egress Policy 原文统一进入 `secure_file`。原边界已经具备父目录权限与 Unix `O_NOFOLLOW|O_CLOEXEC`，但私密内容仍经过普通 `String/Vec`，且只在打开时对账、读取完成后不复核文件/最终路径/父目录。现已拒绝多硬链接并在读取后重新核对身份、权限、大小与修改状态；Unix 使用 Device/Inode/Link/Mode/Owner/Size/Mtime/Ctime，Windows 使用 `OPEN_REPARSE_POINT` 与 `GetFileInformationByHandle` 的 Volume/File Index/Link Count/Size/LastWriteTime，防止用 Reparse Point 或同长文件替换绕过。私钥编码/解码缓存、Enrollment HMAC Key、本地 API Token 和 Egress Policy 原文使用可清零内存，Router 建立 SHA-256 Digest 后立即释放原 Token；新私密文件在 Unix 固定 `0600`。Node 数据目录与 Snapshot 目录继续拒绝符号链接和宽权限并以 `0700` 创建。安全反例新增多硬链接和可写父目录；29 项单元测试、1 项退役 Relay Gate、Format、严格 Clippy、Build、Diff Gate，以及只编译真实 `secure_file.rs` 的 Windows GNU 最小目标检查通过。Windows 全仓检查仍被本机缺少 `x86_64-w64-mingw32-gcc` 的 SQLite C 构建链阻断，不把最小目标证据冒充成完整 Windows 制品验证。
- Runtime 创建参数已删除显式 Host Gateway；使用 Runtime Image 执行的 Workspace Ownership Helper 只保留 `CHOWN` Capability，Snapshot Helper 固定非 root，两者均使用 `--network none`、`no-new-privileges`、只读根文件系统和独立 CPU/Memory/PID 上限。主 Runtime 已切换按 Runtime 唯一的 internal bridge，并只允许当前 Runtime 与 Node 管理的受限 Egress Broker；Runtime 直连公网/Metadata 失败，显式批准 HTTPS Host 才能经 Broker 出站，`S0-008` 完成。由于当前 v2.8 仍是一 Workspace 一 Runtime，`S0-007` 的用户级 Volume/Network 尚未完成；宿主 nftables、Admission、完整敏感资源反例也尚未完成，因此 `S0-009/016/018` 保持开放，`S0-010` 仍只按已记录的进程/文件系统/资源 Sandbox 证据完成。
- Node 的 `cargo test --locked --offline`（9 tests）、`cargo fmt --check` 和 `cargo clippy --locked --offline --all-targets -- -D warnings` 已在 macOS Sandbox 中通过：网络被拒绝、环境清空、源码/Registry/Rust Toolchain 只读、仅独立临时目录可写；宿主用户目录只允许路径祖先元数据，读取 `~/.ssh/config` 的反例稳定拒绝。安全反例覆盖 Secret fail-closed、退役 Enterprise Bootstrap 无 Usage/Guard/Event Endpoint、Grant、Pricing 或 Service Credential、本地 API 鉴权、敏感文件符号链接/宽权限、私有目录符号链接/宽权限、Runtime 固定安全参数与已有 Docker 镜像回归；尚未覆盖真实 Gateway/Git Broker 和 Egress 隔离集成。
- Node 安装器不再接收、复制或写入 Guard/Usage/Console/Code Event 的 Endpoint、Token、Public Key 或 Credential，只安装 Node 自己的 Control Enrollment Key；旧 `runtime-guard.example.json` 与 `runtime-notification.example.json` 已删除。当前锁定的 v2.8 类型迫使 `launch.rs` 暂时构造全空退役字段；v3 已正式发布，消费端切换时必须物理删除这些字段，不能把部署清理误报为 `CLEANUP-004/010/011` 全部完成。
- Node 新增可选 `--runtime-admission-trust-bundle-file`/`PRAXIS_RUNTIME_ADMISSION_TRUST_BUNDLE_FILE`，只接受绝对路径、非符号链接、非 group/other 可写且父目录安全、大小受限的 JSON 对象，并以只读 Bind Mount 放到 Runtime 固定路径 `/run/praxis/admission-trust-bundle.json`；Coding-only 不配置该文件。Node 不解释企业策略、不联网取 Key、不持有 Guard Token，Bundle 也不进入 Runtime Bootstrap。Node 当前 11 个离线测试及 Clippy/Format/Diff 已通过；部署控制面原子落盘和 Runtime 验签包消费仍未完成。
- Node 本地 API 除 `/health` 外只接受恰好一个 `x-praxis-node-token`；Middleware State 只保存 Token 的 SHA-256 Digest 并以常量时间比较，重复 Header、非法 UTF-8、错误 Token 和旧 Header 一律拒绝，避免同机进程利用宽松 Header 或普通字符串比较探测凭据。

### E1：Model Gateway 和 Secret 服务端适配

根本原因：旧设计中的 `praxis-llm-gateway` 只有模型目录和路由控制面，没有可信 Provider 数据面；`praxis-node` 反而负责兑换 Secret、解析 Credential 并把明文交给低信任 Runtime。Node 侧旧泄漏链虽然已经删除并 fail closed，但可信 Gateway 数据面尚未接线，当前仍不能完成 Native Model 调用；如果恢复旧链路，会同时失去可信计量和 Secret 隔离。

实现参考 `verdent-private` Enterprise 的模型代理、服务端凭据解析和 Usage 结算边界，但只复制不变量，不复制明文 Secret 存储、忽略结算错误或 Verdent 产品工作流。

Model 控制面：

- [x] E1-001 在同一个 Go `praxis-llm-gateway` 服务内明确 Control Plane 与 Data Plane，不额外创建第二个通用代理服务。
- [x] E1-002 定义 `ModelConnection`：Tenant、Provider、Protocol、Upstream、Credential Reference、状态和版本；这些字段不得返回 Runtime。
- [x] E1-003 定义 `ModelRoute`：可见范围、能力、允许模型、参数约束、输出上限、Connection Revision 和 Pricing Revision。
- [x] E1-004 Resolve 返回不可变 `RouteDecision`，冻结 Route/Connection/Pricing Revision 和能力边界。
- [x] E1-005 员工模型目录只返回当前 Principal 可见且已发布的非敏感字段，不返回 Upstream、Credential Reference 和价格内部结构。
- [x] E1-006 管理 API 从 Identity Principal 推导 Tenant/Data Scope，不相信 Query/Body 自报 Tenant/User。
- [x] E1-007 Gateway 使用独立 Service Principal，只能对本次已批准 Route 对应的 Credential 执行服务端使用。

Model 数据面：

- [x] E1-008 Gateway 校验 Runtime Principal、Tenant/User、Route 可见性、Method、Path、Protocol、Model、参数和输出上限。
- [x] E1-009 第一阶段只发布可可信计量的协议：OpenAI Responses、OpenAI Chat Completions、Anthropic Messages；Google 协议有实际需求时再加入。
- [x] E1-010 Gateway 对 Request、Response、SSE、Cancel 和 Provider Error 做透明代理，不改写消息、Tool Call 或跨协议语义。
- [x] E1-011 Runtime 只接收 Gateway 地址、Route Key、Capabilities、Invocation Protocol 和 Runtime Principal；删除 Upstream、Secret、Credential Reference、Pricing 和 Usage Token。
- [x] E1-012 Gateway 在 Usage Admit 成功后才通过 `praxis-secret` 服务端取得 Credential，用完立即清除内存引用。
- [x] E1-013 Provider Secret、Credential Reference 和 Upstream 不得进入 Runtime、Client、Event、日志；Evidence 只记录非敏感 Connection Key/Revision。
- [x] E1-014 Gateway 冻结 Pricing Snapshot，包括 Input、Output 和 Cache Read/Write 价格。
- [x] E1-015 每次 Provider Attempt 使用稳定 Request ID，并先写 Durable Settlement Outbox；不得因为 Usage 暂时不可用而静默丢失结算。
- [x] E1-016 用单次输出上限、速率和并发约束最大越线；单进程 Limiter 不能冒充多副本全局限流。
- [x] E1-017 External Agent Route 与 Native Model Route 使用独立合同；External Agent 不强制 Model Connection、Secret 或 Native Gateway。
- [x] E1-017A `praxis-llm-gateway` 的 Route、Connection Metadata、Pricing Revision、Invocation/Settlement Outbox 与 Idempotency 使用 DB0 Host Database 合同；开发 SQLite、生产 PostgreSQL/MySQL/TiDB 不改变 Admit/Provider/Settlement 语义。

Secret Source Owner：

- [x] E1-018 Secret Metadata 增加 `owner_type`、`owner_tenant_id`、`owner_user_id` 和显式 Grant。
- [x] E1-019 Secret 服务端使用授权绑定 Principal、Owner、Audience、Purpose、Resource、Secret Version 和 TTL；知道 `secret_id` 不构成授权。
- [x] E1-020 Node 不再申请模型 Secret Lease，Runtime 不直接调用 Secret；Native Model Credential 只允许 Gateway 服务端使用。
- [x] E1-021 定义可替换 `SecretValueStore` 与 `KeyEncryptionProvider`，Praxis Owner/Grant 不能下沉到云厂商适配器。
- [x] E1-022 默认 Encrypted Database Backend 使用 Envelope Encryption；生产根密钥来自 KMS、Vault Transit 或 HSM。
- [ ] E1-023 可选 AWS Secrets Manager Backend 只保存完整 ARN 映射并强制不含 PII 的 Tenant/Owner/Secret Scope ResourceTag，不与 Praxis 密文库重复存同一 Envelope Value；默认部署不依赖该 Backend，也不存在跨 Tenant 共享或 fallback。
- [ ] E1-024 只有 Secret Broker 可以 AssumeRole/TagSession；Session Tag 只从已验证并持久化的 Tenant/Owner/Secret Scope 派生，Runtime/Node/Console/Gateway 都不能自报 Tag 或取得 AWS Credential。预置模式和值访问 Session Policy 必须收窄到完整 Secret ARN；托管创建只能使用独立的一次性 Provision Session，并在取得完整 ARN 后切换为精确 ARN Session，禁止通配读、List、Batch Get、Resource Policy 和 Replica。
- [x] E1-025 明确禁止复制 Verdent 私有化实现中的明文 Secret 数据库存储方式。
- [ ] E1-026 默认不向 Runtime 返回原始长期 Secret；Git/Artifact 等非模型凭据使用各自 Broker 或用户级短期 Capability。
- [x] E1-027 Tenant-owned Secret 与 User-private Secret 使用不同 Owner/Grant；Tenant 管理员不能枚举或管理其他用户的私有 Secret，且不存在跨 Tenant 共享。
- [x] E1-028 `praxis-secret` 固定为 Go 应用服务，拆分 Human、Service、Runtime 三类 Principal 和各自能力。
- [x] E1-029 Runtime 不能 List/Get/Create/Rotate/Revoke/Lease 模型 Secret；Gateway 只能使用当前 Route 明确绑定的 Credential。
- [x] E1-030 `praxis-secret` 使用 DB0 Host Database 合同；所有方言查询统一强制 Scope Predicate，覆盖跨 Tenant/User/List/Get/Use/Rotate/Revoke 的负向测试，PostgreSQL RLS 仅作附加防线。
- [x] E1-031 Audit 记录 Principal Type、Tenant、User、Runtime、Route、Connection、Secret、Grant、Purpose 和结果，不记录 Secret Value、Token、Prompt 或输出。

#### E1 Gateway 当前实施记录（2026-12-08）

- **员工模型目录已形成独立最小投影（2026-12-09）：** `praxis-llm-gateway` 新增精确 `model.catalog.read` 能力和 `GET /api/model-management/v1/catalog`；Human Principal 只从已验证 Identity Context 派生 Tenant、Subject 和 Authorization Revision，Handler 对返回记录再次执行 Tenant 对账。SQL Reader 只查询当前 Tenant 且 `status=published` 的 Route，并只物化 Route Key/Revision、Invocation Protocol、展示 Model 与 Max Output Tokens；HTTP DTO 不包含 Tenant、Connection、Upstream、Credential/Grant/Secret 引用、Pricing 或内部限流结构。分页使用稳定 Route Key Cursor，跨 Tenant 记录和缺少精确能力均 fail closed。测试源码覆盖非敏感响应、能力拒绝、跨 Tenant 拒绝、Published-only 查询和 SQLite/PostgreSQL/MySQL 方言合同；阶段 A 仅完成源码编译检查，没有把测试源码存在或 compile-only 结果冒充阶段 B 运行证据，因此 `E1-005` 完成、最终统一验证仍由 `V0-002/003/006` 执行。
- **Runtime 执行路由已用 v4 类型物理拆分（2026-12-09）：** `praxis-protocol v4` 删除旧 `RuntimeModelRoute`，`RuntimeWorkspacePolicy.execution` 只允许互斥的 `ExternalAgent(RuntimeCodingAgentRoute)` 或 `NativeModel(RuntimeNativeModelRoute)`。External Agent 只有 Provider、Mode 和可选 Model，不出现 Gateway、Connection、Secret；Native Model 只有 Gateway Origin、Route Key、Route Revision、Invocation Protocol、Capabilities 和 Coding Mode，不存在 Upstream Model、Credential Reference、任意 Params、Pricing 或 Usage Token。Rust/JSON Schema/TypeScript 与 Go v4 的严格 Tagged Union 同源生成，Go 侧用私有 Payload 和构造器防止调用方伪造混合路由；Runtime、Node 和目标 Go Control 均固定消费远程精确 Commit `4e7da4ff83f8e1e210058668f8e38f038fe1d647`，没有 `replace`、Path、Vendor 或兼容 v3 DTO。
- **Native Model Gateway 调用边界已接线（2026-12-09）：** Runtime 用 Runtime Principal 的 Ed25519 Key 为每次 HTTP 尝试生成新 DPoP Proof，逻辑调用保持稳定 Request ID，并固定传入 Route Revision；只支持三种枚举协议和显式 Tool Calling Capability。Gateway 以 `Route Key + Route Revision` 精确解析当前 Tenant 的发布 Route，要求 Runtime Body 的 `model` 只能是非敏感 Route Key，再在服务端把顶层 Model 改写为可信 Upstream Model；Runtime 因而不能知道或覆盖上游模型。生产 Origin 只允许无 Credential/Query/Path 的 HTTPS，禁止 Redirect，且通过 Runtime 环境中由 Node 精确钉死的 HTTPS Egress Broker 访问；旧客户端错误地 `no_proxy()` 绕过 Broker 的行为已删除。开发 HTTP 不做通用放开：Node 必须显式指定唯一 Gateway 容器，把它以固定 `praxis-model` Alias 接入单个 Runtime 的 Dedicated Internal Network，并给 Runtime 传入且重新核对唯一 `--development-gateway-host` 参数；Runtime 只接受该精确 DNS Host 和非默认端口，无配置、Host 后缀欺骗、IP、Localhost、80 端口、Userinfo、Query、Path 或 Redirect 均失败。Compose 使用这条本地边界，生产 Helm 不传 HTTP 例外，只配置不可变 Egress Broker 镜像与目标域名白名单。相关负向测试源码已写入，`cargo check`、Format、Compose Config、Helm Lint 与部署边界静态门禁在阶段 A 通过；真实 DPoP/Gateway/Provider、故障和攻击测试仍由阶段 B 执行。因此 `E1-011` 与 `E1-017` 完成，但这不代表整套 Native Model 端到端已经发布。

- **旧危险控制面已物理删除，正式 Human 管理面已接入：** Go Module、Binary、Container 和环境变量已统一使用 `praxis-llm-gateway` 命名；Binary 在同一端口注册 `/live`、`/ready` 和 `/api/model-management/v1/{connections,pricing-revisions,routes}` 正式管理路由。接受请求自报 `tenant_id` 并依赖静态 Caller Token 的旧模型目录/策略/路由 Handler、SQLite-only Store、通用 Service、Caller Registry 和旧 SDK Client/DTO 已从源码物理删除，不存在兼容路径；新数据面曾复用旧 Handler 的 JSON 响应工具，已将该无状态能力迁入当前 `httpapi/response.go` 后删除旧 Handler。Runtime 模型调用 HTTP/SSE 数据面继续保持未注册。
- **Identity Human Principal 与 Management Security Chain 已完成 Gateway 接线：** 组合根通过发布版 `domainry-identity-sdk` Remote Binding 做 Discovery/Issuer/精确 `praxis-llm-gateway` Audience 校验，并以全局 Application Binding 对账 `model.connection.manage`、`model.pricing.manage`、`model.route.manage` 三项 Source-owned 权限定义；三项定义均提供英/中/日文案。Identity Endpoint 只允许生产 HTTPS 或显式 Development Loopback，Transport 不读取 Proxy、不跟随 Redirect、固定配置 Host/Port、单次解析后固定允许地址，并拒绝 Loopback/Link-local/Metadata/CGNAT 偏移。每个管理路由都有机器可检查 Policy，统一要求唯一 Bearer、Human Principal、`must_change_password=false`、精确 Capability；所有写动作额外要求 Exact-Origin、Idempotency Key、严格 JSON 和在线 Reauthorization，在线决定必须回绑同一 User/Object/Action/Authorization Revision。每条 Policy 同时声明 `tenant + user + endpoint` 固定窗口限流，读每分钟 120 次、写每分钟 30 次；Limiter 使用 Host Database 时间、可串行化事务与 Revision CAS，多副本共享状态，能力拒绝不消耗额度，429 返回有界 `Retry-After`，数据库异常 fail closed，Bucket 不保存 IP、Origin、Token、Body 或 Secret。Cookie 不构成认证且 CORS 不开放 Credential，因此该 Bearer-only API 不使用 Cookie CSRF Token；恶意/`null`/后缀 Origin、未知 Preflight Header/Route 和缺 Origin 写入均 fail closed。请求中的 Tenant/User/Authorization Revision Header 被拒绝，Command/Query 不提供 Tenant，Secret Connection DTO 只接受 Secret/Grant 引用而没有 Secret Value/Token 字段。认证、授权、限流、CORS、身份头和 Handler 二次跨 Tenant 拒绝写独立低敏 Security Audit，仅保存稳定 Policy/Reason、Principal Scope、Origin Digest 和时间，不保存原始 Origin、IP、Body、Cookie、Token、Credential、Prompt 或 Output。管理 PlainText 使用类型化 Identifier/HTTPS Origin/Provider Model ID 合同，不增加会破坏 Code/Prompt 的全局 XSS Sanitizer；JSON 响应使用 `no-store + nosniff + default-src 'none'` 且只反射稳定错误码。
- **新数据面领域核心已建立但尚未生产接线：** 新调用链固定为“Runtime Principal + Exact Route → Strict Input → Request Meter → Usage Admit → Durable Ledger Begin → Secret Use → Provider Transport → Completion Evidence”。Invoke 不接收 Tenant/User/Secret/Upstream/Pricing；Principal 必须带 `model.invoke`，Route 必须精确绑定 Tenant、Route Key/Revision、Protocol、Connection Key/Revision、Pricing Revision、Secret Grant 和 `native_model_provider` Purpose。Runtime Authorization Revision 只固化调用者身份快照和 Attempt，不再错误传给 Secret 冒充 Gateway Service Authorization Revision。Usage 拒绝发生在 Secret/Provider 之前，Ledger Begin 发生在外部副作用之前，完成事实写失败返回 `settlement_pending`。
- **Secret HTTP Adapter 已实现但尚未进入 Binary（历史中间态）：** Gateway 新增动作级 `ServiceTokenSource` 与 `SecretClient`，每次只为当前 Tenant 请求固定 `praxis-secret` Audience 和精确 `secret_value.use` Grant 的短期 `praxis-llm-gateway` Service Token；返回 Token 必须回绑 Tenant/Application/Audience/唯一 Grant/最长五分钟 TTL。Secret Use Body 只包含 Grant ID、Secret ID、Route Key/Revision、Connection Key/Revision 和 `native_model_provider` Purpose，不携带 Tenant/User/Runtime 或 Runtime Authorization Revision。Endpoint 只来自启动配置，生产只允许 HTTPS、开发只允许 Loopback HTTP；DNS 单次解析后固定地址，任一 Loopback（生产）、Link-local、Metadata、CGNAT、AWS IPv6 Metadata 或混合危险 Answer 都拒绝，Transport 不读 Proxy、不跟随 Redirect、TLS 最低 1.2。响应只接受 200、无参数 `application/octet-stream`、无 Content-Encoding 和最大 4 KiB，错误 Body/Token 不反射。Identity 包发布阻塞已由 `v0.2.0` 关闭；本段的“尚未进入 Binary”已经被后文“生产模型数据面已完成源码装配”记录替代，不再作为当前状态。
- **Source-owned HTTP/SSE Adapter 已完成但保持未注册（历史中间态）：** 新 Adapter 只接受三条固定 `POST /api/llm/routes/{routeKey}/...` 路径、唯一 `Authorization: DPoP`、唯一 DPoP Proof、显式 Body 长度、无 Query/RawPath/Transfer-Encoding 和稳定 Request ID；身份验证目标 URI只由配置的 Canonical HTTPS Origin + 当前固定路径组成，不相信 Host/Forwarded。认证成功后立即从请求删除 Authorization/DPoP，Provider 输入永远拿不到 Runtime Access Token/Proof；重复身份 Header、Bearer 降级、Host 欺骗、Query Tenant 篡改和歧义 Framing 在 Invoke 前拒绝。HTTP 错误只输出稳定码，未知内部/Provider 错误不能反射 Token；SSE Sink 同步写入并为每次 Flush 设置写超时，客户端断流自然取消上游。Runtime Authenticator 已随 `praxis-identity v0.2.0` 发布；本段的“只挂 Health”已经被后文生产 Binary 装配记录替代，仍禁止 path/replace/vendor/复制源码以及“只验 JWT/只调 Introspection”的降级实现。
- **协议和凭据边界已冻结：** 第一阶段只允许 OpenAI Responses `/v1/responses`、OpenAI Chat Completions `/v1/chat/completions` 和 Anthropic Messages `/v1/messages`。输入拒绝 Query、错误 Method/Path、重复顶层字段、歧义/非整数/非正数 Token Limit 和尾随 JSON；客户端 `Authorization`、`x-api-key`、Cookie、Forwarded 和 Hop-by-Hop Header 在 Route/Secret/Provider 前拒绝，不能把 Runtime 自带凭据走私给上游。Provider Credential 以可清零脱敏值表达并在 Transport 返回后立即清理；Evidence 不包含 Prompt、请求体、模型输出、Secret 或 Provider 原始错误。
- **受限 Provider Transport 已实现但尚未接入 Binary：** Route Upstream 只接受 HTTPS/443 并拒绝 Userinfo、Query、Fragment、非根 Path、Loopback、私网、Link-local、Multicast、文档网段和云 Metadata 地址；Transport 不读取代理环境、不跟随 Redirect，DNS 返回任一私有/特殊地址即 fail closed，并把实际连接固定到已验证公网 IP，阻断二次解析和混合 DNS Rebinding。请求只转发唯一、无参数 JSON Content-Type，由 Gateway 注入认证、Request ID 和固定协议 Header；缺失/重复/带参数 Content-Type 在 Route Lookup、Usage、Secret 前拒绝。成功响应也必须是 JSON，响应 Header/Body/Event 有上限，Provider 错误正文不向调用方返回，三类非流式响应按原始字节解析可信 Usage。Transport 进一步阻断 Provider Credential 在成功正文、Request-ID Header 或 SSE 原始事件中的精确回显，并跨 OpenAI/Anthropic 文本 Delta 保存有界匹配状态，Credential 被拆分到多个事件也不会完整到达 Runtime；这是纵深防护，不能替代 Provider 信任、每 Tenant/Connection 独立 Credential 和轮换。SSE 按完整事件有界缓冲并同步写入 Typed Sink，不建立异步无界队列；Sink 阻塞形成上游背压，Context Cancel 取消 Provider。只有 OpenAI Responses `response.completed`、Chat `[DONE]`、Anthropic `message_stop` 才确认终止；缺终止、读写中断和超限均形成稳定流中断。Chat 流强制 `stream_options.include_usage=true`，Responses/Anthropic 按各自终止/累计事件解析 Usage；Provider SSE Error 事件原文在写 Sink 前拦截并只保留稳定分类。实现依据 [OpenAI Responses Streaming Events](https://developers.openai.com/api/reference/resources/responses/streaming-events)、[OpenAI streamed Chat usage](https://help.openai.com/en/articles/10478918-reviewing-api-usage-and-costs) 与 [Anthropic Streaming Messages](https://platform.claude.com/docs/en/build-with-claude/streaming)。Binary 尚未注册正式模型 HTTP/SSE 路由，因此 `E1-010` 仍不勾选。
- **Durable Invocation Ledger/Settlement Outbox 与 Dispatcher 核心已实现但生产循环未接线：** Gateway 不再接收或保存 Account ID、Balance 副本或 Scope Proof/Grant Token，只保存 Usage `AdmissionDigest`；Policy/Account/Balance 事实仍由 Usage 独占。Provider 前在同一事务写入不可变 Invocation Attempt 和 `awaiting_completion` Outbox；Request ID 明确是 Tenant 内幂等键，Attempt、Completion 和 Outbox 使用 `(tenant_id, request_id)` 复合主键，Complete、Claim、Envelope Load 与 Worker Ack 全程同时匹配 Tenant 和 Request。不同 Tenant 可安全复用同一 Request ID，同 Tenant 的相同 Scope 重放返回 in-progress/completed、不同 Scope 返回 conflict，不能再次进入 Secret/Provider。Completion 明确区分 Credential 等未到上游失败的 `reached_provider=false + not_reached`，以及取消、超时、非 2xx、响应损坏等已尝试调用的 `reached_provider=true + unavailable`，同时固化状态、Usage Source/Trusted、Token、Provider Reference、首 Token/总延迟和发生时间。Attempt+Completion 可纯函数映射为 Usage Settlement Evidence；Dispatcher 支持 Worker Lease、成功确认、指数退避重试、不可重试死信、错误 Worker 拒绝和过期重领，只持久化稳定错误分类，不保存 Usage 原始错误。进程在 Provider 调用中崩溃会留下不可自动重放的 in-flight/awaiting 事实供对账，不会为了“恢复”重复产生 Provider 费用。
- **输出、速率与并发边界已进入强制调用链：** `RouteDecision` 必须同时给出 `MaxOutputTokens`、每分钟请求数、同时在途数和最大调用时长，缺任一限制即在 Meter/Admit 前拒绝；请求输出超过上限同样在 Admit 前拒绝。Usage Admit 与 Ledger Begin 成功后、Secret Use 前必须取得数据库协调的执行 Permit；固定窗口 Bucket 与短期 Permit 使用 `(tenant_id, route_key)`/`(tenant_id, request_id)` 范围、数据库时间、Host Database 可串行化写事务和 Revision CAS，多副本共享同一限制状态。并发拒绝不消耗速率，精确重放不重复计数，进程崩溃仅由有界执行租约到期回收；跨 Tenant/Route 的 Release 不能释放其他 Permit。拒绝也写可信零调用 Completion，调用取消后的 Completion 使用脱离客户端取消且有时限的持久化上下文。该 Permit 只约束执行容量，不冻结额度、不扣费、不包含 Amount/Commit/Release 计费语义，因此不是 Reservation。E1-016 已完成；Binary 数据面尚未接线仍由 E1-001/E2-002 保持开放。
- **Binary 已切换新 Host Database，Route 读写与止损边界已落地：** 组合根使用一个数据库句柄、Dialect/Profile 和 Checksum/Dirty Migration Ledger；开发 SQLite 文件强制私有目录、拒绝符号链接/宽权限并固定 `0600`，连接合同支持 PostgreSQL、MySQL 和 TiDB，DSN 不进入错误。Baseline 新增正规化的 `model_routes`、不可变 `model_provider_connection_revisions`、`model_pricing_revisions`、配置幂等 Receipt、成功 Audit、管理安全拒绝 Audit 和管理限流 Bucket；Route 固定精确 Connection/Pricing Revision，Connection 只保存本 Tenant 命名空间内的 Secret ID/Grant ID 引用而不保存 Value。`SQLRouteResolver` 只接受已认证 Runtime Principal 的 Tenant，以一条 JOIN 同时强制 Route、Connection、Pricing 三处 Tenant 相等并要求 `published/active/published`，不存在请求自报 Tenant、跨 Tenant fallback 或跨 Tenant Secret 引用；解析后的领域对象还会二次拒绝错误协议、私网/Metadata Upstream、错误 Purpose、危险认证 Header、无效限额和定价。配置 Command 和管理 List Query 都没有 Tenant 字段，只从 Management Principal 派生 Tenant；SQL 列表再次使用精确 Tenant Predicate，Handler 会拒绝 Binding 返回的跨 Tenant/非法对象。列表已使用最大 200 条的 Keyset 分页：Connection 以 `(connection_key, connection_revision)` 复合游标稳定翻页，Pricing/Route 使用各自主键游标，多取一条生成类型化不透明 Next Cursor，不使用 OFFSET 或静默截断。Connection/Pricing/Route 现在分别拥有独立单调数值 `revision`；业务 `connection_revision/pricing_revision/route_revision` 继续表示配置事实，不承担并发版本职责。Connection/Pricing 不可变创建只有相同 Idempotency Key 和完整事实才能精确重放，换 Key 或内容即冲突；Route 创建要求 Expected Version 0，后续 Route 更新/禁用、Connection 撤销和 Pricing 停用都必须携带当前数值版本，并在可串行化事务中以 Tenant + Resource + Revision CAS，同时确认引用的 Connection/Pricing 属于同一 Tenant。Mutation ID 同时绑定 Operation、Tenant、Human Subject、Authorization Revision、Expected Revision 和完整命令摘要，换 Actor/授权版本/版本/Payload 会冲突；真正重放不重复状态和 Audit，也不能在 Route 已推进后回滚当前头。Connection Revision 只能单向 `active→revoked`，Pricing Revision 只能单向 `published→retired`，Route 以新的业务 Revision 和递增资源版本执行 `published→disabled`；Resolver 随即 fail closed，已撤销/停用 Revision 不能重新发布激活。成功状态、Receipt 和 Audit 同事务提交，Audit 只含 Principal、Scope、Revision、Secret/Grant 引用、Purpose 与稳定结果，不含 Credential、Token、Prompt 或请求响应正文。此前 SQLite 与 PostgreSQL 16.16、MySQL 8.4.13、TiDB 8.5.8 的真实合同已证明两个 Tenant 可拥有同名 Route 但只解析各自 Connection/Pricing/Secret 引用、混合 Tenant 依赖无法 Join、Tenant-local Request ID、Outbox 并发领取不重复、错误 Tenant/Worker 不能确认、执行 Permit 和管理提交限流在 20 个并发请求竞争 3 个额度时恰好放行 3 个；迁移在四种数据库上可重放。TiDB 使用 Praxis-local Profile 按真实隔离能力启动事务，不伪装 MySQL `SERIALIZABLE`；Bucket 使用 Tenant-scoped 行锁当前读，Outbox 使用 `SKIP LOCKED` 与有界序列化/死锁重试。真实引擎 Gate 同时修复了 MySQL 索引 `IF NOT EXISTS` 能力误用、PostgreSQL Serializable 快照暂时不可见及 TiDB 写冲突误判。本轮新增的独立资源版本/强 ETag 基线只完成 Stage A 编译、Vet 和 Build，尚未执行这组新测试或真实数据库矩阵，不能把旧证据冒充新栅栏已运行验收。旧 SQLite-only Store、静态 Caller Handler、Caller Registry 和旧 SDK 已物理删除；`E1-017A` 已完成，但跨服务安全中间件 Conformance Gate 仍由 `SEC0-024` 保持开放，`DB0-009` 也必须等待其他持久化服务逐仓通过。
- **Verdent Enterprise 只作为不变量参考：** 复用现有 Client/Provider 负责协议构造、Gateway 同协议透明传输、企业会话与 Provider API Key 分离、服务端剥离客户端认证并注入 Provider Credential、三类首期协议、Request ID/Meter/Admit/Settlement 和不记录 Prompt/Output 的原则；明确不复制 Verdent 私有化中的同库明文 Secret 存储、产品工作流或忽略结算失败的做法。
- **Gateway Handler 已按 Builder 约束收敛：** 删除持有六个端口的通用 `Service`，改为 `Invoke` 与 `DispatchSettlements` 函数式用例、动作级 Typed Port 和受信 Clock；静态架构门禁拒绝 Handler 导入 HTTP、SQL、ORM、Runtime Binding 或恢复通用 Service/Manager/Repository 对象图。
- **验证证据：** `go test ./...`、`go vet ./...` 和 `git diff --check` 已通过；Go 测试与 Vet 还在断网、空环境、源码只读、仅 Go Module Cache 可读、独立临时目录可写且禁止读取用户目录、AWS Credential 和 Kubernetes ServiceAccount Token 的 macOS Sandbox 中通过。管理面反例覆盖恶意/`null`/后缀 Origin、未知 Preflight Header/Route、Cookie-only、缺失/重复 Bearer、隐式 HEAD、伪造 Tenant Header、缺 Capability、强制改密、在线决定 User/Revision 混淆、未知/尾随/超限 JSON、自报 Tenant、提交 Credential Value、无正文 Action 走私 Body、跨类型/超限 Cursor、跨租户 Binding、Model ID Markup、错误反射、能力拒绝不消耗限流、限流数据库异常 fail closed、429 低敏 Audit、Tenant/User/Endpoint 隔离、新窗口恢复和 20 个并发请求竞争 3 个额度时恰好 3 个放行；Rate Limit Schema 反射证明不能保存 Token、Secret、Credential、Body、Origin、Cookie、IP 或 Email。Route/Configuration SQL 反例覆盖两个 Tenant 使用同名 Route 仍只返回各自 Connection/Pricing/Secret 引用、管理列表只返回 Principal Tenant、Binding 越界对象二次拒绝、非法/超限 Cursor 在 Binding 前拒绝、复合 Connection Revision 和跨键 Keyset 翻页、Pricing 停用立即阻断 Route 且不能重新发布、相同 Pricing Revision 的其他 Tenant 不受影响、混合 Tenant 依赖无法 Join、Route/Connection/Pricing 任一未发布即拒绝、错误协议/限额/Purpose/认证 Header/定价和私网/Metadata Upstream fail closed、Connection Schema 不保存 Credential Value，以及 SQLite/PostgreSQL/MySQL 三方言 Tenant/Cursor Predicate、Limit 与参数绑定。既有反例继续覆盖错误 Principal/Scope、重复/错误 DPoP、Bearer 降级、Host/Forwarded 欺骗、Query Tenant 篡改、Transfer-Encoding 歧义、身份 Header 与 Provider Header 隔离、客户端凭据走私、缺失/重复/带参数 Content-Type、混合 DNS Answer、连接 IP Pin、Proxy/Redirect/TLS 安全参数、Provider 错误正文与 Set-Cookie 过滤、Provider Credential 在正文/Request-ID/SSE Delta 的回显、响应/事件大小、Usage 缺失/重复/小数、Usage 拒绝后不得用密、Provider 取消/超时/非 2xx/响应损坏/未到上游失败分类、取消后 Evidence 持久化、三协议 SSE 原始字节、同步 Sink、终止事件、流中断、非 SSE 响应、Provider SSE Error 脱敏、Chat Usage Option、凭据清零、三类协议 Meter、重复/歧义/尾随输入、SQLite 文件/目录权限、Migration 重放/Checksum Drift/Dirty、Tenant-local Request ID、跨 Tenant Completion/Outbox、跨 Tenant/Route Permit、并发 Permit 争抢、速率窗口、输出上限、崩溃 Permit 到期、Outbox Worker 盗领、延迟重试、不可重试死信、原始 Usage 错误不落重试表、并发领取和崩溃租约恢复。
- **生产模型数据面已完成源码装配（2026-12-09，替代上方“未接线”历史状态）：** `praxis-llm-gateway` 的同一 `31940` Binary 已组合 Runtime DPoP Authenticator、Tenant-scoped SQL Route Resolver、可信 Meter、Praxis Workload-Key Service Token Source、Usage Admit Client、Durable Attempt/Completion/Settlement Outbox、数据库全局速率/并发 Permit、Secret Use Client、Provider Transport 和 Settlement Worker；只发布三条固定 Native Model 路由。Runtime Token/DPoP 使用 `github.com/domainry/praxis-identity/runtimeidentity` 的固定远程 Go Module 版本本地验签，要求精确 `praxis-llm-gateway` Audience、`model.invoke` 与 `owner` Data Scope；Proof 防重放键只以 SHA-256 摘要进入共享 Host Database，跨副本原子消费并到期清理。Gateway Workload私钥只从安全只读文件加载，经 Identity Exchange 换取最长五分钟、精确 Tenant/Audience/唯一 Grant 的 Service Token，不进入 Runtime、HTTP Body、数据库、日志或错误。`praxis-secret` 已删除 Domainry Application Service 远程 Verifier 凭据，改为本地 JWKS 验证唯一 `secret_value.use` Grant、Workload-Key Assurance、Gateway Application 和五分钟 TTL；`praxis-llm-usage` 生产 `Build` 也已从永远传 `nil` Verifier 改为强制本地 JWKS 验证并挂载 Admit/Settlement。三个仓库均不使用 `replace`、`go.work`、Vendor 或源码复制，本轮只执行 Stage A 的格式化、源码生成和类型编译。结合随后完成的员工目录与 v4 Runtime 路由，E1-001~017（不含独立 DB0 子项的最终全仓 Gate）、E1-020、E1-029 与 E2-002 的源码实现/生产 Adapter 接线已经完成；E1-023~024 的真实 AWS 账号 Gate、E1-026 的非模型 Broker、Trust Bundle 热轮换、真实 Provider/数据库/攻击/故障与 Runtime 端到端验收仍开放，不能宣称 A5 或整套发布完成。

#### E1 Secret 当前实施记录（2026-12-08）

- **旧泄漏链已 fail-closed 删除，Human Identity 路由已接入（历史中间态）：** `praxis-secret` 已统一 Module/Binary/环境变量命名，静态 Caller Registry、长期 Bearer Token、`/v1/secret-leases`、Node Redeem SDK 和旧 SQLite Store 已从源码删除；`POST /v1/secrets` 继续稳定 404。Binary 在同一个 `31942` 端口注册 `/live`、`/ready`、14 条 `/api/secret-management/v1/{user-secrets,tenant-secrets}` 管理路由、唯一 `/api/secret-service/v1/use` 服务端用密路由和版本固定的 Source Owner 静态模块，不创建第二个端口或兼容入口。组合根使用正式 `domainry-identity-sdk v0.1.54` 全局 Application Binding，对账英/中/日三语 `secret.own.manage`、`secret.tenant.manage`、`secret_value.use` 权限，并取得 Human Principal Authenticator 和在线 Authorization。Praxis Service Identity 包已随 `v0.2.0` 发布；Service Use 的当前生产接线状态以后文更新记录为准，不能再把“无正式消费坐标”当作阻塞。
- **Human 管理安全链已接线：** User-private 与 Tenant-owned 使用不同路径和精确 Capability；HTTP Adapter 只把当前 Endpoint Capability 收窄进领域 Principal，所以同时持两项 Capability 也不能让 User 路由误列 Tenant-owned Secret。Tenant/User/Authorization Revision 只来自 Identity Context，请求 Body/Query 不提供 Tenant，伪造身份 Header、未知/尾随/超限 JSON、重复 Bearer、错误 Content-Type/Encoding、歧义 Framing和非法 Idempotency Key均在业务用例前拒绝。List Query 只接受唯一 `limit/cursor`，默认 50、最大 200；版本化 Base64URL Cursor 绑定 User-private/Tenant-owned 类型，并以不可变 `(created_at_ms DESC, secret_id ASC)` 做稳定 Keyset Pagination，不接受 OFFSET 或跨类型 Cursor。写操作要求精确允许 Origin、数据库 `tenant + user + endpoint` 限流和在线 Reauthorization，决定必须回绑相同 User/Object/Action/Authorization Revision；Cookie 不参与认证、CORS 不开放 Credential，因此不使用 Cookie CSRF Token。Name/Reason 使用拒绝控制字符与 Markup 的 PlainText 合同，Secret Value 保持不透明字节，不经过会破坏值的 XSS 清洗。管理响应只返回 Secret ID、Owner Type、Name、Kind、Status、Version、时间和不透明 Next Cursor，不返回 Tenant/User、Key Version、Grant、Token 或 Value。拒绝 Audit 只保存随机 Event ID、可选 Principal Scope、Endpoint、Method、封闭 Reason、Origin Digest 和时间；限流 Bucket 不保存 IP、Origin、Token、Body、Cookie、Secret 或 Email。
- **受信 Use Grant 签发、首次激活与独立撤销已接线：** User/Tenant 管理路由可为当前 Principal 有权管理的 Secret 签发 Pending Grant，固定 Grant ID、Tenant、Secret、Owner、Secret Version、Gateway Application、`praxis-secret` Audience、Route Key + Route Revision、Connection Key + Connection Revision、`native_model_provider` Purpose 和最长 24 小时 TTL；浏览器没有 Authorization Revision 字段。服务面拒绝 Origin、Cookie、Forwarded、自报 Tenant/User、Query、重复 Bearer、错误 Content-Type/Accept 和歧义 Framing，只让当前 Verifier 已验证且最长五分钟、Application/Subject 为 `praxis-llm-gateway`、Grant 精确为 `secret_value.use` 的 Service Principal 进入用例。首次精确 Use 在同一数据库事务中锁定 Pending Grant，把验证所得 Service Authorization Revision 原子固定后再加载当前 Secret；并发同 Revision 会重新读取已激活 Grant，不同 Service Revision、Tenant、Secret、Route Key/Revision、Connection Key/Revision、Purpose 或已轮换 Secret 都失败，新 Route/Connection Revision 必须重新签发 Grant。Pending/Active Grant 都能由有权管理其 Secret Owner 的 Human 独立撤销；`revoked_at_ms` 与 Pending 状态物理区分，撤销 CAS 同时匹配 Tenant/Secret/Grant/Version/复合 Route/Connection Scope 和激活状态，状态、Audit 与回执同事务提交，相同 Idempotency Key 返回原撤销时间，不同 Key 不能再次改写。Tenant Manager 不能用已知 Grant ID 撤销 User-private Grant。直接写入 Active Grant 的 `PutUseGrant` 旁路已删除。成功值只以 `application/octet-stream`、`no-store, no-transform` 返回，写完立即清零，不进入 JSON、日志、Audit 或错误。Gateway Adapter 已实现但尚未由 Binary 组合正式 Praxis Service Token Source 后调用该路由；Praxis Service Identity 仍未完成，因此不能宣称 Native Model 端到端完成；`E1-012/020/029` 继续开放。
- **成功与拒绝 Audit 已形成完整低敏闭环：** 成功 Audit Actor 不再使用含义模糊的 `subject_id`，而是互斥的 Human `user_id`、Runtime `runtime_id` 或 Service `application_key`；每条成功记录固化 Tenant、Audience、Authorization Revision、Secret ID/Version、Grant、Route Key/Revision、Connection Key/Revision、Purpose、稳定 Result 和时间。`LoadForUse` 在同一事务内先核对 Grant 与当前 Owner/Version，再写 `secret.use_authorized`，避免异常绑定留下假授权审计。Management 安全中间件和 Handler 内部的非法 JSON、Not Found、Conflict、Invalid、Dependency Error 现在统一写低敏拒绝事件，Reason 是领域封闭枚举；部分解码后失败的 Secret Value 会立即清零。Service HTTP 的请求形状、Authorization、验票、Principal Scope、JSON、Grant/Secret 状态和依赖故障写独立拒绝事件：认证前失败匿名，只有结构完整的已验证 Service Principal 才记录 Tenant、Application 和 Authorization Revision。两类拒绝事件都不保存 Token、Credential ID、请求体、Secret/Grant/Route/Connection、Cookie、IP 或底层错误，审计写失败不改变拒绝响应；Management 仅额外保存原始 Origin 的不可逆摘要。Domain/SQL Schema/列反射和 SQLite/PostgreSQL/MySQL 参数绑定门禁证明这些限制，因此 `E1-031` 完成。
- **Secret Handler 已按 Builder 约束收敛：** 删除通用 `Service` 和含全部操作的 `Repository` 大接口，改为 `Create/List/Rotate/Revoke/IssueUseGrant/Use` 六个函数式用例与逐动作 Typed Capability；架构门禁拒绝 Handler 导入 HTTP、SQL、ORM、Runtime Binding 或重新声明 Service/Manager/Repository 对象图。Tenant-owned Secret 回归发现并修复了真实缺陷：`OwnerTenant` 合法的空 `owner_user_id` 曾被幂等指纹器错误拒绝；现在长度前缀 HMAC 能无歧义编码空 Owner User，并用测试证明“空字段”和“省略字段”不会碰撞。进一步删除了会让 Tenant Manager 枚举全部 Owner 的 `AllOwners` 路径：`secret.tenant.manage` 现在只管理 `OwnerTenant`，`secret.own.manage` 只管理 Principal 自己的 `OwnerUser`；Tenant Manager 对其他用户的 List/Rotate/Revoke/IssueUseGrant 在进入持久化动作前 fail closed。领域、Handler、三种方言查询合同与 SQLite 集成回归覆盖 User-private、Tenant-owned、跨用户/跨 Tenant 拒绝及 Runtime 在进入任何持久化能力前被拒绝。因此 E1-018、E1-027、E1-028 完成。
- **Envelope Encryption 与生产 AWS KMS 已接线：** 每个 Secret Version 生成独立随机 256-bit Data Key，以 Tenant + Secret + Version 作为 Data Ciphertext 和 Encrypted Data Key 的认证上下文；`KeyEncryptionProvider` 只包裹/解包 Data Key。生产组合根必须显式选择 `aws_kms`，缺失 Provider 或选择 Local 都拒绝启动；Local KEK 仅在 `PRAXIS_SECRET_DEVELOPMENT=true` 时可用。AWS KMS Adapter 只接受完整 Key ARN，不接受 Alias/裸 Key ID；`GenerateDataKey(AES_256)` 与 `Decrypt` 都显式绑定精确 Key ARN、Key Version 和同一份 Encryption Context，Tenant/Secret 使用摘要避免原始 ID 进入 CloudTrail。KMS 返回的明文 Data Key 无论成功、响应异常或 SDK 同时返回 Error 都会清零，SDK 原始错误不向上逃逸。AWS 客户端不加载环境静态凭据、共享配置、Instance Role、代理或自定义 Endpoint，只使用指定的私有 Web Identity Token、固定官方 STS/KMS HTTPS Endpoint 和无代理 TLS Client；STS Session Policy 进一步把权限收窄为配置中精确 Key ARN 上的 `kms:GenerateDataKey + kms:Decrypt` 及 Praxis Encryption Context。Key Version→ARN 映射保留旧版本解密能力，当前 Active Version 只负责新 Envelope，因此 E1-022 完成。Vault Transit/HSM Adapter 仍可作为后续可选实现，不影响生产必须使用外部根密钥的已完成约束。
- **Secret Value 与授权元数据已物理拆分：** `praxis_secrets` 只保存 Owner/Metadata 与 `value_store_backend + value_store_reference + key_version`，不再保存 Ciphertext、Nonce 或 Encrypted Data Key；默认 `EncryptedDatabaseStore` 使用独立表和独立 Migration Owner 保存 Envelope。`SecretValueStore` 端口只接收 Tenant/Secret/Version Value Key、Envelope 与不透明 Reference，`KeyEncryptionProvider` 只接收 Data Key 与加密上下文；反射和 Schema 门禁证明两个适配边界都不能接收 Principal、Owner、Use Grant、Use Scope 或 Audit。默认数据库 Store 通过内部窄事务能力与 Metadata/Receipt/Audit 共用同一次 Host Database 写事务，幂等回放先查 Receipt，Metadata 冲突会同时回滚密文；外部 Store 失败路径执行有界补偿删除。SQLite 回归进一步证明错误 Tenant/Secret/Version/Reference/Backend 不能读取 Value，幂等回放、指纹冲突和 Metadata 唯一键冲突都不会增加孤儿密文，因此 E1-021 完成。
- **明文持久化被明确禁止：** `praxis-secret` 文档和 Schema 合同禁止数据库明文 Secret；默认 Encrypted Database Backend 只保存 Envelope Ciphertext、Nonce、Encrypted Data Key 与非敏感 Key Version。采用 AWS Secrets Manager 等外部 Value Backend 时，Praxis Metadata 表只保存不透明引用，不能再重复保存同一 Envelope Value；因此 E1-025 完成。
- **AWS Secrets Manager 托管创建链路已实现但 E1-023~024 继续开放：** 可选 `AWSSecretsManagerStore` 已通过唯一启动入口选择，默认仍为 `encrypted_database`；选择 AWS 时必须显式配置独立 Bootstrap Role、Access Role、完整 KMS Key ARN、私有 Web Identity Token 和第三把 32-byte Scope HMAC Key，Scope Key 不能复用 KEK 或幂等 Key，缺项或角色分区/账号不一致即拒绝启动。AWS Name、ResourceTag、SessionTag 和 SourceIdentity 只携带四维 HMAC Scope，不携带原始 Tenant/User/Secret/Mutation；内部 Tag Key 压缩为 `prx_tenant/prx_owner_type/prx_owner/prx_secret`，实际测试证明四个原长 Key 在 RequestTag、ResourceTag、PrincipalTag 中展开后会超过 STS Inline Policy 2048-byte 硬限制。Provision Policy 只允许一个确定性 Name ARN Pattern 上的 `CreateSecret + TagResource + DescribeSecret` 和精确 KMS Context；取得最终 ARN 后重新 AssumeRole，Read/Delete Policy 只允许该完整 ARN，且没有 List、Batch Get、Resource Policy、Replica、通配读、代理、自定义 Endpoint 或环境静态 AWS Credential。每个 Praxis Version 使用稳定 Name/Version ID 和版本化 Binary Envelope；幂等 Mutation Fingerprint 只在 KMS 保护的 Envelope Header 中，`ResourceExists` 时必须用精确 ARN/Version 读回并常量时间比较，内容变化返回 Conflict。数据库 Commit 歧义会从独立连接核对 Metadata、完整引用和幂等回执：确认已提交则绝不误删，确认未提交才精确补偿，暂时无法确认则保留外部值供同一确定性操作恢复。统一 Secret Value 上限收窄为 48 KiB，保证最坏 Envelope/KMS Data Key 仍低于 AWS 64 KiB `SecretBinary` 上限；Envelope、Store、KEK Provider 和 Fingerprinter 的格式化统一脱敏。代码合同、IAM Policy、崩溃恢复、越权 Scope、错误脱敏和故障注入测试已通过，但客户预置完整 ARN 模式和真实 AWS 账号集成 Gate 尚未完成，不能提前勾选 E1-023~024。
- **新数据库边界与真实引擎 Gate 已建立：** 组合根只打开一个 Host Database，显式支持 `sqlite|postgres|mysql|tidb` Config、DSN 脱敏、Dialect/Profile、Checksum/Dirty Migration Ledger 和新鲜 Secret/Use Grant/Idempotency/Audit 基线 Schema；旧 Lease/Redeem 表不再迁移。TiDB 复用 MySQL Renderer/Driver，但使用 Praxis-local 薄 Profile 把写事务固定为其真实支持的 Pessimistic + Repeatable Read；启动时核对实际数据库引擎，MySQL/TiDB 配置混用或请求 `tidb_skip_isolation_level_check` 都 fail closed，不能把被数据库忽略的 Serializable 冒充事务保证。Repository 的 List/Metadata/Create/Rotate/Revoke/IssueUseGrant/ListUseGrants/Use 查询全部携带 Tenant；Secret List 永远同时携带精确 `owner_type + owner_tenant_id + owner_user_id`，不存在“全部 Owner”查询，并在这些谓词之后用参数化 `(created_at_ms DESC, secret_id ASC)` Keyset Predicate 和 `limit+1` 翻页。Grant List 必须先通过当前 Principal 管理的 Metadata，再用 `tenant_id + secret_id + owner_type + owner_tenant_id + owner_user_id` 和 `(issued_at_ms DESC, grant_id ASC)` Keyset 翻页；不接受跨 Owner/Secret 复用 Cursor，Handler 二次校验 Owner、顺序、页边界和最大返回量。Use 携带 Grant、Route Key/Revision、Connection Key/Revision、Purpose、Service Authorization Revision、Audience 和有效时间谓词，并从同一事务加载 Owner/Version 绑定。PostgreSQL 16.16、MySQL 8.4.13 和 TiDB 8.5.8 的真实容器执行同一合同，覆盖迁移及重放、Tenant-scoped 幂等键、User-private/Tenant-owned 隔离、跨 Tenant Metadata/Get、跨 Tenant/User List/Rotate/Revoke、错误 Tenant/Route Use、同 Revision 并发首次激活、Rotate/Revoke 立即失效、唯一冲突事务回滚，以及同毫秒 Keyset Pagination 不重不漏；SQLite 继续覆盖相同领域链路。真实引擎发现并修复了 MySQL/TiDB UTF-8 复合索引超长：移除重复的 `owner_tenant_id` 唯一键列和无查询收益的超长 Grant Route 索引，授权查询仍由 `(tenant_id, grant_id)` 主键读取后逐字段精确校验。统一 Dialect/Placeholder/Scope Predicate 合同测试继续覆盖 SQLite/PostgreSQL/MySQL 生成结果，因此 `E1-030` 完成；`DB0-009` 仍需其他持久化服务逐仓通过，不能由 Secret 单仓代替。
- **验证证据：** `go test ./...`、`go vet ./...`、`go build ./...`、`bash -n scripts/test-databases.sh` 与 `git diff --check` 通过；`scripts/test-databases.sh` 使用 Loopback 随机端口和本次运行唯一命名的容器/网络，已让 PostgreSQL 16.16、MySQL 8.4.13、TiDB 8.5.8 三个真实引擎通过 `TestExternalDatabaseSecretVaultContract`。Go 测试、Vet 和 Build 另在断网、空环境、源码只读、只允许 Go Module Cache 读取和独立临时目录写入、拒绝读取用户目录与 ServiceAccount Secret 路径的 macOS Sandbox 中通过，并实际确认沙箱不能读取本机存在的 Codex、SSH、AWS 和 Kubernetes 配置。安全反例覆盖 Tenant Manager 枚举/轮换/吊销/签发或撤销 User-private Secret Grant、User 枚举 Tenant-owned Secret、Owner 越权、Runtime 用密、错 Grant/Tenant/Route/Connection/Purpose/Revision/Audience、Pending Grant 跨 Scope 激活、Pending/Active Grant 撤销后继续使用或激活、不同 Idempotency Key 重复撤销、跨 Tenant Grant Lookup、Service Revision 轮换复用、过期 Principal/Grant、过长 Grant TTL、错误 Owner/Secret Version、Binding 越界、Value Store 错误 Tenant/Secret/Version/Reference/Backend、Value Adapter 授权类型渗透、Metadata/Value Schema 混合、幂等/冲突孤儿密文、KMS Alias/裸 Key/跨 Region/跨 Partition/重复 ARN、未知 Key Version、错误 KMS Key/Algorithm/响应长度、SDK 错误信息逃逸、KMS 明文清零、原始 Tenant/Secret 进入 Encryption Context、环境静态 AWS 凭据与自定义 Endpoint、宽权限 Web Identity Token、通配 Session Policy、生产缺失 Provider/Local KEK 回退、Audit Actor 混用、Audit Pending Version 落盘、Audit 错误 Audience、Audit 敏感载荷字段、Management 非法 JSON 与 Not Found/Conflict/Invalid/Dependency 拒绝、封闭 Reason 枚举、部分解码 Secret 清零、Service Use 匿名/可信归因拒绝、非法 Method/形状/Authorization/验票/Principal/JSON/Grant 状态、拒绝事件敏感列缺失、两类拒绝事件的三方言参数绑定、审计存储失败不改变或泄漏拒绝响应、Secret/Data Key/Value Reference 格式化、AAD 字段边界与调包、KEK 轮换、HMAC Key 复用、Key/SQLite 文件及目录符号链接/权限、旧业务路由残留和迁移 Checksum/Dirty 状态。
- **新增 Secret 安全与跨方言回归证据：** KMS 与 Secrets Manager 已统一使用同一个安全 Web Identity Token File 组件：绝对规范路径、父目录不可组/其他写、文件必须为非符号链接普通文件且 `0600`、打开前后 `SameFile`、64 KiB 上限并拒绝 NUL/内嵌换行；KMS Role 与全部 Key ARN 还必须同分区、同 Region、同账号，AWS HTTP Redirect 一律拒绝。`govulncheck v1.10.0` 首次发现 Go 标准库、`x/net`、OpenTelemetry 和 gRPC 调用图中 15 个可达漏洞；工具链已升级到 Go 1.27.4，`x/net` 到 0.60.0、OpenTelemetry 到 1.47.0、gRPC 到 1.83.2，复扫为 0 个可达漏洞。`go test -race ./...`、Vet、Build、三种真实数据库和严格 macOS Sandbox 全部通过；沙箱 `deny network*`，源码只读，只允许 Module/SumDB Cache 读取和独立 Scratch 写入，并实际拒绝读取本机存在的 AWS、Kubernetes 与 Codex 凭据。真实 PostgreSQL/MySQL Gate 还发现确定性 Base64URL `secret_id` 的大小写排序会与 Go Keyset 比较不一致；项目未上线，已直接改成固定小写十六进制摘要，不做旧 ID 兼容，PostgreSQL/MySQL/TiDB 复跑均通过。
- **Node 泄漏链与模型目标链已分离：** Node 不调用 Secret，也不向 Runtime 交付模型/Git Credential；模型调用已经改为 Runtime Principal + DPoP 访问服务端 Gateway，Gateway 再按当前 Tenant/Route/Revision 使用 Secret。Node 只持有自己的 Enrollment、公开 Admission Trust Bundle、Runtime 生命周期材料和 Egress 配置；开发模式额外只持有 Gateway 容器名，不持有 Gateway Token、Provider Token 或 Secret。非模型 Git/Artifact Broker 尚未完成，因此 `E1-026` 与相关 Cleanup 继续开放，不能把 Native Model 链路的完成误写成所有 Secret 出 Runtime 均已完成。
- **剩余生产门：** Human Identity 包依赖、Human/Service 路由分面、受信 Pending Use Grant 签发/首次激活、独立撤销、Management/Service Use 低敏拒绝审计、Secret/Grant Keyset Pagination、自有前端模块和真实 PostgreSQL/MySQL/TiDB 数据库合同已完成；Praxis Service Identity 消费包仍必须先正式发布，再替换当前 Domainry Application Service Verifier，不能用本地源码依赖绕过。随后必须让 Gateway 的 Route/Connection 发布流程持有并消费该 Grant 引用，把已实现 Secret Client 与正式 Token Source 装入 Binary；AWS Secrets Manager 还需客户预置完整 ARN 模式和真实 AWS 账号集成 Gate。只有对应生产链路完成后才勾选 `E1-012/020/023~024/026/029`。Runtime 旧 Credential Bootstrap Schema、统一 Edge 正式发布和 Git Broker 接线也必须完成，不能仅凭 Secret 服务与 Node 各自 fail closed 就宣称端到端完成。

验收标准：Runtime 容器中不存在 Provider Secret、Credential Reference、Upstream、Pricing 和 Usage Token；Gateway 能按可信 Principal+Route 服务端用密、透明调用 Provider、可信计量并从 Outbox 恢复结算；伪造 Tenant/User/Route/Secret Scope 均稳定拒绝。`domainry-*` 框架仓库不需要导入或调用 `praxis-secret`。

### E2：Usage 可信结算适配

根本原因：原 Runtime 自行估算 Token、读取价格并提交费用，属于不可信执行环境自报账单；Reservation/Commit/Release 又把简单的“结算后下次拒绝”做成复杂预算状态机。

实现参考 `verdent-private` Enterprise 的 Gateway Admit、Meter 和 Settlement 链路，但 `praxis-llm-usage` 只保留 Praxis 当前需要的账户、策略、Invocation 与 Ledger，不复制审批或产品工作流。

- [x] E2-001 删除 Runtime Reservation/Commit/Release、Runtime Cost 计算和 Runtime Usage Grant。
- [x] E2-002 Native Model 固定为 `Gateway → Admit → Provider → Settlement Outbox → Settle/Fail`，Runtime 不直接调用 Usage。
- [x] E2-003 Gateway 是 Native Model Usage Evidence 的唯一权威生产者；Usage 拒绝 Runtime 自报 Pricing、Account、Token 和 Cost。
- [x] E2-004 Admit 只检查已经结算的余额和策略，不预测、不预留、不提前扣减本次费用。
- [x] E2-005 Admit 返回轻量 `AdmissionSnapshot`，绑定 Request、Principal、Policy、Account、Route 和 Pricing Revision；它不是 Reservation，没有 Amount 和 Release。
- [x] E2-006 当前调用允许使余额越线；该调用结算完成后，下一次 Admit 才拒绝。
- [x] E2-007 Settle 引用 Admission/Request ID 和 Gateway Evidence；Usage 按冻结 Pricing Snapshot 计算费用，并在一个事务内写 Invocation、Account Balance 和 Immutable Ledger。
- [x] E2-008 Provider 失败、取消、超时、非 2xx 和流中断都写 Invocation Evidence；尚未到达上游时可以是可信零调用。
- [x] E2-009 Provider 未返回可信 Usage 时，`usage_trusted=false`；若请求设置了输出上限，按最大可能输出计费或进入明确人工/策略处理，禁止可信零值。
- [x] E2-010 Evidence 至少包含 Principal、Request、Route/Connection/Pricing Revision、Provider/Model、Input/Output/Cache Token、Usage Source/Trusted、HTTP Status、错误分类、延迟和时间。
- [x] E2-011 分开产品 Credits 与 Provider Cost Micros，禁止混用同一字段或单位。
- [x] E2-012 Request ID 是结算幂等键；同一 ID 相同 Evidence 返回原结果，不同 Evidence 稳定冲突。
- [x] E2-013 `praxis-llm-usage` 独占 Policy、Account、Billing Invocation 和 Immutable Credit Ledger 事实，Console/Gateway/Runtime 不维护余额副本。
- [x] E2-014 第一阶段只实现简单 Tenant/User Scope、周期、基础额度和管理员调整，不引入 Verdent 审批、预留或复杂工作流。
- [ ] E2-015 External Agent 只有可验证 Provider Receipt 才强结算；否则记录 `usage_trusted=false` 的建议性观测，不与 Native Gateway 账单混淆。
- [x] E2-016 并发导致的有限越线通过输出上限、速率和并发控制，不重新引入 Reservation。
- [x] E2-017 管理/查询 API 从 Identity Principal 派生 Scope；普通用户只能看自己，租户管理员只能看授权租户范围。
- [x] E2-018 提供 Invocation、Ledger、余额和聚合查询；Console 只展示投影，不计算费用或余额。
- [x] E2-019 `praxis-llm-usage` 的 Policy、Account、Invocation、Immutable Ledger、Idempotency 和 Settlement 使用 DB0 Host Database 合同；三种方言保持同一事务原子性、唯一冲突和“结算后下次拒绝”语义。

#### E2 当前实施记录（2026-12-08）

- **Runtime 旧计费链已物理删除：** `praxis-code` 已删除 `runtime_usage.rs` 及 Agent Loop 中的 Reservation/Commit/Release/Meter，`praxis-node` 已删除 Usage Endpoint、长期 Token、Runtime Grant HTTP 和 Pricing Bootstrap，`praxis-llm-usage` 也不存在 Runtime Grant API。本轮继续删除 State Machine 残留的公开价格估算、`Estimated` Cost Source 和 `Pricing::estimate_cost`；Provider 原始 Usage 仍由 Coding Core 作为执行事实发布，Provider 明确返回的 Cost 仅作为 `provider_reported` 原始事实透传。Runtime 不再估 Token、读取价格、计算 Cost、预留或直接访问 Usage，因此 `E2-001` 已完成。
- **不可信旧链已物理删除：** 代码审计确认本轮开始前的重写已删除 Reservation/Commit/Release 和 Runtime Grant，但 Binary 仍使用 SQLite-only Binding，旧业务 Handler 依赖静态 Bearer Caller 与请求自报 `X-Praxis-Tenant-ID`，Admit 通过扫描历史 Invocation 求和而不是读取权威 Account。当前已删除旧 Domain/Handler/SQLite Binding、静态 Caller、Caller 配置、旧 HTTP 路由和旧 SDK；组合根只注册 `/live`、`/ready`，不暴露 Admit、Settlement、Policy、Ledger 或报表路由，在 Identity Service Principal 和新 Gateway Adapter 完成前保持安全地不可用。
- **可信领域核心已建立但尚未 HTTP 接线：** 新 `usageledger` 领域只接受精确的 `praxis-llm-gateway` Service Principal，Tenant/Application/Authorization Revision/Capability 均来自认证上下文；Runtime 即使伪造全部 Usage Capability 也会在进入事务能力前拒绝。Admission Command 不接受 Tenant、Account、最终 Token 或 Cost，冻结 User、Runtime、Route/Connection/Pricing Revision、Protocol、Provider、Model、输出上限，以及显式的 `Policy ID + Policy Revision + Account ID`。Admission Digest 同时覆盖 Principal、完整 Request、Policy/Account Binding 和判定；读取到的持久化 Binding 被改写时 Admit 重放与 Settle 都稳定冲突。相同 Request ID 同 Scope 返回原 Admission，Principal Revision 或任一 Scope 改变返回冲突；无 Policy 的拒绝结果同样持久化，不能在后续补 Policy 后复用旧 Request ID 绕过。因此 E2-003~005 已完成。
- **“结算后下次拒绝”已由 Account 表达：** Admit 只读取当前权威 Account 的 `base + adjusted - consumed`，并由测试直接断言 Admit 后 `consumed=0`，不预测本次费用、不预留、不提前扣减；当前调用可以越线。Settlement 锁定 Admission 对应账户，按冻结 Pricing Snapshot 使用整数向上取整分别计算 Provider Cost Micros 与 Product Credit Units，并在同一事务更新 Account、写 Invocation 和追加不可变 Ledger Entry；结算完成后下一次 Admit 才因已消费额度拒绝。因此 E2-006/007 已完成。
- **不可信 Usage 已 fail closed：** Evidence 必须精确匹配 Admission 的 Route、Connection、Pricing、Protocol、Provider 和 Model。请求未到达 Provider 时只能结算可信零调用；已经到达 Provider 但 Usage 缺失或不可信时忽略自报 Token，强制使用冻结的最大输出 Token 上限并标记 `request_limit`，不能提交可信零值少报。Invocation 显式保存 Gateway Application ID、Authorization Revision、Tenant/User/Runtime、Request、路由、模型、Token、来源/可信度、状态、错误分类、首 Token/总延迟和时间；Provider Cost Micros 与 Product Credit Units 由不同费率计算并存入不同字段。Usage 数据结构不包含 Prompt、请求正文、模型输出、Tool Call/Result、Provider Token 或 Secret。因此 E2-009~011 已完成。
- **幂等结算与应用架构已收敛：** Request ID 是 Tenant 内 Settlement 幂等键；同 Evidence 返回原 Settlement，任一 Evidence 字段改变稳定冲突，并发 SQLite 重放只产生一次扣减。Handler 已删除通用 `Service`、`TransactionManager` 和全操作 `Transaction`，改为 `Admit`/`Settle` 函数式用例、`AdmitCapabilities`/`SettleCapabilities` 及各自窄事务端口；静态架构门禁拒绝 Handler 导入 HTTP、SQL、ORM、Runtime Binding 或重新声明通用 Service/Manager/Repository/Transaction 对象图。因此 E2-012 完成。
- **新 Host Database 已进入唯一启动路径并通过真实引擎 Gate：** 组合根只打开一个 Database Host，使用 Domainry ORM 的 Dialect/Profile、Checksum/Dirty Migration Ledger 和归属 Schema，支持 SQLite、PostgreSQL、MySQL/TiDB；开发 SQLite 拒绝符号链接和宽权限并固定 `0600`，DSN 不进入错误。新 SQL Store 的所有 Admission、Policy、Account、Invocation 和 Ledger 查询均显式带 Tenant，Account 锁与 Settlement 保持同一事务；仓库内已不存在可回退的旧 SQLite-only Binding 或静态 Caller 路由。PostgreSQL 16.16、MySQL 8.4.13 和 TiDB 8.5.8 已执行同一合同：迁移重放、Tenant-local Request ID、跨 Tenant Settlement 拒绝、当前请求越线结算后下一次 Admit 拒绝、并发精确 Settlement 重放只扣一次及 Adjustment 重放。真实引擎 Gate 修复了 MySQL 索引能力声明、TiDB 不支持 MySQL `SERIALIZABLE`，以及 Settlement 在请求串行化点之前检查幂等导致的快照冲突；现在先锁 Tenant-scoped Admission，并对序列化/唯一冲突做有界整事务重试，因此 `E2-019` 完成。
- **Gateway Evidence/Outbox 已与新 Usage 语义对齐但尚未生产接线：** Gateway 已删除旧 `AccountIDs + PrincipalScopeProof` 副本，只保存 `AdmissionDigest`；Route/Admission/Attempt 冻结 Provider、Model、Pricing Revision 和完整 Pricing Snapshot 输入。修复了 Gateway 曾把 `request_id` 错当全局主键的租户边界缺陷：Completion 自身携带并验证 Tenant，Envelope 要求 Attempt/Completion Tenant 一致，三张事实表与全部 Worker 操作都以 `(tenant_id, request_id)` 定位；SQLite 集成测试证明两个 Tenant 可以使用相同 Request ID 且各自产生独立 Evidence。Attempt/Completion/Settlement Evidence 继续冻结 `streaming/stream_started/stream_completed`；Credential 等未到上游失败保存可信零调用，取消、超时、非 2xx、响应损坏、Provider SSE Error、缺终止事件和 Sink/上游流中断保存可判定的到达状态、Usage 信任和稳定错误分类。客户端取消后 Completion 使用 `context.WithoutCancel + 5s` 的有界持久化上下文，不能因断连跳过 Evidence；三类协议的成功、中断和 Usage 已由 Transport→Handler→SQLite Outbox 回归覆盖。因此 E2-008 已完成。Attempt+Completion 可纯函数映射为 Settlement Evidence；Dispatcher 核心支持成功、重试和死信且不会把 Usage 原始错误写入 Outbox。Usage HTTP Adapter 与 Gateway Typed Client 已实现但未取得正式 Praxis Service Identity Verifier/Token Source，Gateway Binary Worker Loop 也未接线，所以 E2-002 保持开放。
- **Usage 内部 HTTP Adapter 已安全收口但默认启动仍关闭（历史中间态）：** 新增 `/api/usage-service/v1/admissions` 与 `/api/usage-service/v1/settlements`，只接受 `praxis-llm-gateway` 的已验证 Service Principal，并从 Principal 派生 Tenant/Application/Authorization Revision/Capability；Body、Query 和 Header 均不能自报 Tenant/User/Principal。Adapter 明确拒绝浏览器 Origin/Cookie、Forwarded 身份、重复 Authorization、DPoP/Idempotency 歧义 Header、非精确 JSON Content-Type/Accept、未知字段、重复 JSON Member、尾随 JSON 和超限 Body；DTO 不存在 Prompt、模型输入输出、Tool Result、Provider Token、Secret、Account、Balance 或最终 Cost 字段，错误只返回稳定低敏码。Admit 响应返回 Request/Allowed/Reason、后续结算防换绑所必需的 Admission Digest、Replay/Time；Settlement 只返回 Request/Invocation/Replay/Time，不暴露 Account Binding、Token、Cost 或余额。正式 `praxis-identity/serviceidentity` 已随 `v0.2.0` 发布；本段的默认关闭状态已被后文生产 `Build` 强制 Verifier 与路由装配记录替代，仍禁止静态 Token、`replace`、Vendor 或复制验签器。
- **Gateway Usage Typed Client 已安全收口但未进入 Binary：** Admit/Settlement 各自为当前 Tenant 请求精确 `praxis-llm-usage` Audience 与 `usage.admit`/`usage.settle` Grant 的短期 Gateway Service Token；Token 必须回绑 Tenant、`praxis-llm-gateway` Application、Audience、唯一 Grant 和五分钟内 TTL。Tenant 只用于 Token Request，不进入 HTTP Body；Admit Body 只携带 User/Runtime、Route/Connection/Pricing/Provider/Model 与输出上限，Settlement Body 只携带可信计量和路由事实，不包含 Prompt、模型请求/响应正文、Secret、Provider Token、Account、Balance、Admission Digest 或 Runtime Authorization Revision。Endpoint 使用与 Secret Client 相同的固定 HTTPS Origin、单次 DNS 解析与地址钉扎、无 Proxy/Redirect、Metadata/Loopback/Link-local/CGNAT 拒绝；开发仅允许 Loopback HTTP。响应只接受有界、无 Content-Encoding、无参数且无未知/重复字段的 JSON，并精确回绑 Request ID 和有效 Admission Digest/Settlement Receipt。状态码被压缩为稳定可重试/不可重试分类，Usage 原始错误 Body、Token 和内部错误不进入 Outbox。
- **Settlement Worker Runner 已完成但生产装配仍关闭：** Runner 直接组合现有 `SettlementQueue + UsageSettler + Clock`，满批时连续排空，非满批按固定间隔轮询，数据库或 Usage Dispatch 临时失败按有界 Error Backoff 重试，Context 取消时干净退出；非法 Worker ID、Lease、Batch、Retry 或轮询参数在启动前拒绝。原始 Dispatch 错误不会写入日志，测试使用包含 Bearer Token 的故障证明仅产生固定低敏消息。SQL Ledger、Typed Client、Dispatcher 与 Runner 已具备完整源码组合边界，但 Binary 仍等待正式 Workload Key Token Source，不能用 Domainry 旧 Application Service Exchange 的全局静态服务凭据绕过。
- **并发越线边界不再依赖财务预留：** Gateway 在调用链上强制 Route 单次输出上限，并通过 Host Database 的 Tenant+Route 固定窗口和短期执行 Permit 控制速率与同时在途数；数据库时间、可串行化事务和 Revision CAS 使多副本共享状态，单进程 semaphore 没有被包装成“全局限流”。Permit 在 Ledger Begin 后、Secret Use 前取得；拒绝会完成零调用 Evidence，成功/失败后主动释放，进程崩溃则有界到期。并发拒绝不占速率、重放不重复计数、跨 Tenant/Route 不能互相释放。Permit 不接触 Usage Account、Balance、Credit 或费用，因此没有重新引入 Reservation。E2-016 已完成。
- **Usage 事实所有权与第一阶段额度管理已收敛：** 跨仓库搜索与源码核对确认 `praxis-llm-usage` 是 Policy、Account、Billing Invocation、Credit Adjustment 和 Immutable Credit Ledger 的唯一 Source Owner。Policy 只允许 Tenant/User Scope 与 UTC Daily/Monthly 周期，基础额度在当前周期账户创建时冻结；Policy Revision 影响后续周期，当前周期只能通过正负管理员调整改变。调整由可信 Management Principal 派生 Tenant，绑定 Actor 与 Authorization Revision，使用完整命令摘要和派生结果摘要防篡改，并在一个事务内更新 Account Revision、写不可变 Adjustment 与 Ledger Entry；相同 Adjustment ID 精确重放，不同命令冲突，并发重放只生效一次。Console 已删除 `reserved_micros`、有效预留、Commit/Release 和提交预留文案，只展示已结算事实与投影，不计算余额。Gateway 只保存 Operational Attempt/Completion、`AdmissionDigest` 与 Settlement Outbox，Runtime 本地 `usage_ledger` 仍只是 Coding Session 原始执行事实。因此 E2-013/014 完成，没有引入审批、Reservation 或复杂工作流。
- **Human 管理查询已完成且 Scope 不能由请求扩大（2026-12-09）：** `praxis-llm-usage` 使用正式 `domainry-identity-sdk v0.1.54` 的全局 Application Binding，在启动时对账英/中/日三语 `usage.own.read`、`usage.tenant.read`、`usage.policy.manage`、`usage.credit.adjust` 权限；只读管理面显式开启后与健康接口共用唯一 `31941` 端口，不启动第二个服务。六条 `/api/usage-management/v1/{me,tenant}/{overview,invocations,ledger}` 路由分别绑定固定 Own/Tenant Endpoint Policy；Tenant/User/Authorization Revision 只从 Human Principal 与未过期 Access Bundle 取得，Query、Header、Body 均不能自报 Scope，Workflow Workload 不能冒充 Human。Own SQL 始终包含 `tenant_id + subject_id + scope_type=user`，不会把 Tenant-shared Account 汇入个人余额；Tenant 管理查询始终包含 Principal Tenant Predicate，普通用户即使构造 `/tenant/*`、Tenant Header、Tenant Query 或复用 Own Cursor 也在 SQL 前拒绝。返回 DTO 不包含 Tenant、Access Bundle、Token、Connection、Provider Reference 或原始错误；Own 投影还省略 User ID 与 Provider Cost，Tenant 管理投影才包含这两项。Exact-Origin CORS 只允许 `GET + Authorization`、不启用 Cookie Credential；重复 Bearer、Cookie/DPoP/Forwarded/自报身份 Header、请求 Body、未知 Query、隐式 HEAD、Origin 后缀和跨 Scope/Resource Cursor 均拒绝。JSON Encoder、CSP、`nosniff/no-store/no-referrer` 负责只读投影展示边界，不对模型名、路由名等合法数据套全局 XSS 正则。Invocation、Ledger、余额和聚合都由 Source Owner SQL 投影计算，Console 只消费结果，因此 E2-017/018 完成。该段是只读纵切完成时的历史记录；`UI-014` 与 Policy/Adjustment 管理面现已由下方后续记录完成。本轮已以 Go 1.27.4 通过全量 Test、Race、Vet、Build、Module Verify 和 Diff Gate；固定 `govulncheck v1.10.0` 首轮为 0 个可达漏洞但仍有两个 `x/net` 模块图漏洞，现已升级至 `x/net 0.62` 并复扫为模块图与可达漏洞均为 0；真实 PostgreSQL 16.16、MySQL 8.4.13、TiDB 8.5.8 再次通过包含 Own/Tenant 查询投影和 Keyset Pagination 的同一合同。
- **已验证的行为：** Unit/SQLite Integration 覆盖 Runtime 自报在事务前拒绝、Admit 不扣减、当前请求越线后下一次拒绝、Tenant+User 双账户扣减、无 Policy 拒绝、Principal/Request/Policy Revision/Account Digest 冻结、持久化 Binding 篡改拒绝、Admission/Settlement 幂等、变更 Evidence 冲突、跨 Tenant 不可见、冻结 Route/Pricing/Provider、不可信 Usage 强制最大输出上限、Provider Cost/Credit Units 分离、未到 Provider 的零调用、并发重复结算只扣一次、Migration 重放/Checksum Drift/Dirty、SQLite 符号链接/宽权限、默认业务路由 404，以及 Service Adapter 的浏览器/自报身份/重复 Header/未知与重复 JSON/Prompt/Secret/错误反射负向用例。`scripts/test-databases.sh` 已让 PostgreSQL 16.16、MySQL 8.4.13 和 TiDB 8.5.8 通过相同事务合同。Gateway Client 继续覆盖错误 Tenant/Application/Audience/Grant/TTL、Scope 错误时禁止联网、Tenant/Prompt/Secret/Authorization Revision 不入 Body、错误 Request/Digest/Receipt、未知/重复 JSON、Content-Type/Encoding/状态、敏感错误 Body 不反射，以及稳定 Retry/Dead-letter 分类。`praxis-llm-usage` 与 `praxis-llm-gateway` 的 `go test ./...`、`go test -race ./...`、`go vet ./...`、`go build ./...` 和 `git diff --check` 均已通过；敏感值模式扫描只命中显式安全反例，没有在生产源码或配置发现硬编码凭据。
- **Usage Policy/Adjustment 管理纵切已完成（2026-12-09）：** `praxis-llm-usage` 新增 Tenant Policy Keyset Query、Policy Create/Expected-Revision Update 和 Current-period Credit Adjustment 三类 Source-owned 管理合同。所有 Tenant 只来自 Human Principal；请求体、Query 和身份 Header 没有 Tenant 选择入口。每条管理路由声明 Exact Capability、Body Limit、数据库 `tenant+user+endpoint` 限流和稳定 Endpoint Policy；写入额外要求白名单 Origin、唯一 Bearer、严格 JSON、命令绑定 Idempotency-Key 与 Identity 在线 Reauthorization，Decision 必须回绑同一 User/Object/Action/Authorization Revision。Policy Create/Update 与不可变 `PolicyChange` 在同一数据库事务提交，成功事实绑定 Actor、Authorization Revision、命令摘要、结果摘要和 Policy Revision；审计写入失败会回滚 Policy，重放还必须匹配原 Actor/授权版本，不能把另一管理员提交的相同目标值冒充原命令。Adjustment 继续以完整命令摘要和不可变 Ledger 保证重放。低敏拒绝审计和 Policy 成功审计均不保存 Token、Body、Payload、Secret、Credential、Cookie 或 Idempotency Key；Reason 使用 PlainText 字段合同拒绝控制字符与 Markup，未引入会破坏 Code/Prompt 的全局 XSS Sanitizer。SQLite 单元/并发测试证明限流桶跨 Tenant/User/Endpoint 隔离、同桶不超额，Policy Query 与成功审计不跨 Tenant，Policy Audit 冲突会原子回滚业务写入；真实 Docker PostgreSQL 16.16、MySQL 8.4.13、TiDB 8.5.8 已通过相同 Policy/Rate/多租户合同。该本地实现不等于全局 `SEC0-001~027` 的共享发布包/跨语言 Conformance 已完成，因此 SEC0 条目继续保持开放。
- **Usage 生产 Service 链已接线（2026-12-09，替代上方默认关闭历史状态）：** `praxis-llm-usage` 的生产 `Build` 现在强制从 `PRAXIS_IDENTITY_RUNTIME_ISSUER + PRAXIS_IDENTITY_TRUST_BUNDLE_FILE` 加载 Praxis Service Principal 本地验证器，并始终在同一 `31941` 端口挂载 Admit/Settlement；只允许 `praxis-llm-gateway`、Workload-Key Assurance、最长五分钟 TTL、精确 Audience，以及端点唯一的 `usage.admit` 或 `usage.settle` Grant。Gateway 使用远程固定版本的 `praxis-identity/serviceidentity` Workload-Key Client 换取同一 Tenant 的短期 Token，Typed Client、SQL Ledger/Outbox、Dispatcher 和 Worker 已进入 `31940` Binary，Worker 异常会触发服务收敛而不是静默停结算。因此 E2-002 的生产源码接线完成。E2-015 External Agent Receipt 仍未实现；本次新链尚未执行 Stage B 测试、真实数据库/多副本重放、断网恢复和端到端验收，所以不能宣称 A5 完成或发布。

验收标准：每个 Native Provider Attempt 都有完整可信 Evidence；Runtime 无法通过伪造 Token、价格或费用影响账本；当前调用可以越线但下一次 Admit 必须拒绝；Usage 暂时不可用时 Gateway Outbox 可恢复且不重复扣费。

### E3：Guard Admission 适配

原根本原因：Guard 直接嵌入 Runtime 并用自己的业务表承担 Runtime 幂等事实，既阻塞 Coding-only 主链路，也让 Enterprise Adapter 反向依赖 Runtime SQLite；该具体耦合已删除，剩余工作是实现 Runtime 外的真实 Guard Adapter 和可验证 Admission 合同。

- [x] E3-001 定义与具体 Guard 无关的 Message Admission Contract。
- [x] E3-002 Coding 开发组合不注入 Guard，也不伪造 No-op AdmissionToken。
- [x] E3-003 Enterprise 启用 Guard 后，Enterprise Adapter 缺 Guard Service Credential/Endpoint/分类模型，或 Runtime 缺签名 Admission Artifact/受信公钥，必须 fail closed；Guard Service Credential 不得进入 Runtime。
- [x] E3-004 Runtime 外的 Enterprise Adapter 在 Runtime Command 边界前完成 Guard Evaluate、企业 Principal 事实核对和一次性 Nonce 消费；Runtime 只离线验签，不修改 Agent Loop。
- [x] E3-005 Runtime 精确核对 Admission Artifact 与 Workspace、Session、Conversation Revision、Message ID、`prompt|steer` Use、Run ID 和 Canonical Message Digest 的绑定；任一事实不同均拒绝。
- [x] E3-006 人工复核后只能用原 Message ID 和相同事实精确重试。
- [x] E3-007 工具结果、Web、KB、代码库和附件的 Context Admission 单独设计，不与 Prompt Admission 混为一个超大请求。
- [x] E3-008 Guard 故障不能破坏已持久化 Run/Event 的本地恢复。
- [x] E3-009 `praxis-llm-guard` 的策略、分类结果摘要、人工复核状态和幂等事实若需要持久化，必须使用 DB0 Host Database 合同；Prompt/Context 原文不得因数据库适配而落库，若服务保持无业务数据库则明确标记 Not Applicable。
- [x] E3-010 发布 `praxis-llm-guard` 的纯 Admission 验签包并让 Enterprise Runtime 以正式版本包依赖接入；禁止 Path/Replace/Vendor/复制源码。只读公钥 Trust Bundle 由受信控制面交付，Artifact 自带公钥和 Runtime 持有 Guard Service Credential 两种方案都禁止。
- [x] E3-011 定义 Conversation Revision Preflight/Commit 合同：Adapter 取得 Runtime 当前 Revision 后评估，Runtime 在提交 `message_commands` 前重新核对同一 Revision，Revision 竞争变化返回稳定冲突并用同一 Message ID 重新评估，关闭 Evaluate→Commit 的 TOCTOU 窗口。
- [x] E3-012 为 Detector/Policy 发布门禁定义独立 Simulation Contract：Evaluation Caller 不具备 Admission 签发/消费能力，Simulation 不返回 Artifact、不消费 Nonce、不写生产 Decision/Finding/Review 账本，避免评测凭据被用来签发可执行消息。

#### E3 当前实施记录（2026-12-08）

- `praxis-code` 已定义与 Guard 实现无关的异步 `MessageAdmission` Port，输入为规范化 `CanonicalMessage + Digest + MessageAdmissionUse + Runtime-owned Bindings + Conversation Revision + opaque Admission Artifact`，输出只有 allow/reject；Adapter 不能访问 Runtime SQLite，也不能选择或改写 Message/Run 标识。错误只暴露稳定 Code/HTTP Status/Retryable，不格式化底层 Source Error，避免 Provider/Guard Token、Admission Artifact 或原始内容进入客户端错误。
- ACP 与 Domainry HTTP 的 Prompt/Steer 都只面向该 Port；Coding 组合明确使用 `None` 并有真实 Prompt 测试，没有 No-op Token。启用 Adapter 时拒绝即停止在 Message Command 提交和 Agent Loop 之前，未注入 Adapter 不改变 Managed Runtime 的其他能力限制。
- 注入 Admission Adapter 时，Runtime 现在在调用 Adapter 前统一要求非空签名 Artifact；ACP 与仍受远端 v2.8 `conversationContext` 字段名约束的 Domainry HTTP 都由 Runtime 自己 fail closed，不能把“空 Artifact 是否可放行”委托给 Adapter。新增负向测试使用一个会无条件放行的伪 Adapter，证明空 Artifact 在 Adapter 调用次数仍为 0 时即被拒绝，且不会持久化 Run；Coding-only 未注入 Adapter 时仍允许协议省略/空旧字段。
- `praxis-llm-guard` 的 Admission Claim/HTTP Schema 已补齐 Workspace、Session、Conversation Revision、Message ID、Prompt/Steer Use、Run ID 和 Canonical Message Digest；Guard 由规范化 Content+Attachment 自行计算 Canonical Digest，不能相信调用方自报摘要。公开的 `AdmissionVerifier` 只接受受信 Ed25519 Key Set，严格拒绝未知 Key/Algorithm、错误签名、额外 Claim、过长 Artifact、过期/超长 TTL、Runtime Binding 任一项不同以及当前未实现净化链路的 `sanitize` Verdict。
- Guard 的签名 Artifact 已用 `AdmissionArtifact` Newtype 包装，`Debug` 固定脱敏但 JSON Wire Value 保持字符串；避免 Response/Consume DTO 被调试日志直接打印后泄漏短期放行能力。Guard 已拆出 Library 组合面，服务签名器与未来 Runtime 验签器复用同一 Contract/Verifier，不复制验签逻辑。
- Guard 仓库已一次性把 Cargo Package/Crate/目录、二进制、Container、默认数据目录、环境变量、Prometheus 指标、签名 Domain Separation、示例 Caller/Secret 路径和文档从 `domainry-guard/DOMAINRY_GUARD_*` 收敛为 `praxis-llm-guard/PRAXIS_LLM_GUARD_*`，不保留兼容别名；Runtime Caller 示例改成 Runtime 外的 `praxis-enterprise-adapter`。当前 11 个 Guard 测试、Clippy/Format/JSON/Diff 均通过。
- 已关闭 Evaluation Caller 可取得签名 Admission Artifact 的权限混淆：生产 `/evaluate` 要求同一 Service Principal 同时具备 `evaluate + admission`；Evaluation Caller 只具有 `simulation`。独立 `conversation-message-simulation-v1` 接受未发布 Policy/Detector Definition 做只读判定，响应只返回摘要、风险、原因码和 Release 身份，不回显正文、企业身份、Artifact、Nonce、Decision 或 Finding；实现不调用签名/消费路径，也不写 Decision/Finding/Review/Release/Audit 账本，因此 E3-012 已完成。
- 已发布的 `praxis-protocol` v3 Conversation Request 使用可选 `admissionArtifact`，Coding-only 请求不再发送空字符串占位；旧 `conversationContext` 和旧 `RuntimeConversationContextClaims/Access` 直接删除并由负向测试拒绝。`praxis-code` 通用 Port 与 ACP Metadata/Steer Extension 同步改名为 Admission Artifact，且 Steer DTO 的 Debug 固定脱敏；Domainry HTTP 仍受消费端锁定的 v2.8 字段名约束，必须切换正式 v3 包，不能用 Path Dependency 假切换。
- `praxis-control` 已删除 `/v1/workspaces/{workspace_id}/conversation-context`、`RuntimeConversationSigner`、专用 Ed25519 私钥参数/环境变量和中间件 Extension，不再由 Control 签发与 Guard Artifact 并行的第二套“消息可执行”证明。Control 当前 6 个测试、Clippy/Format/Diff 通过；正式 Enterprise Adapter 仍未实现，因此 E3-003~007、E3-009~011 继续保持未完成。
- Runtime 已实现 E3-011 的 Commit 侧防竞态：Prompt/Steer 在评估前读取 Session 当前 `conversation_revision`，`commit_message_*_handoff` 在同一个 `BEGIN IMMEDIATE` 事务内、写入 `message_commands`/Run 之前重新核对 Revision；变化时返回稳定 `conversation_revision_conflict`，不持久化 Run，并要求调用方保留 Message ID 重新取得 Revision 和评估。精确的既有 Message Command 重放先按原绑定返回，因此不会因后续 Revision 前进破坏幂等重试。新增回归测试证明“旧 Revision 拒绝且无 Run、当前 Revision 原子成功”；公开 Preflight API、正式 v3 合同切换和 Enterprise Adapter 重评估流程仍未完成，所以 E3-011 暂不勾选。
- Guard 已把零散的“当前 Key/按 Key ID 拉取”接口收敛成带权限的完整 `admission-trust-bundle-v1`：Bundle 固定 `issuer=praxis-llm-guard`、`audience=praxis-code-runtime`，限制最多 32 把唯一 Ed25519 公钥；Admission Claim 同时签名并核对相同 Trust Domain。Runtime 不按未知 Key ID 联网取钥；Node 已具备部署文件安全检查和只读挂载，但部署/控制面尚未实现“使用自身 Guard 凭据拉取 → 原子落盘”，Runtime 也尚未接入正式验签包。E3-010 因此仍不勾选。
- Guard 的签名私钥、Caller Token、分类器 Token 和安全模型 Token 已统一使用句柄级安全读取：拒绝符号链接、硬链接、非普通文件、可写父目录、组/其他用户可访问的私密文件、打开/读取换文件竞态和超限内容，Unix 使用 `O_NOFOLLOW|O_CLOEXEC` 并在读取后重新核对句柄、原路径和父目录；配置文件允许只读共享但同样拒绝硬链接、组/其他用户可写和换文件竞态。Caller Token 启动读取后只保留 SHA-256 摘要，签名种子、上游 Token 和 Admission Artifact 中间缓冲区使用清零内存；重复/非文本 Authorization Header、尾随空白和含空白 Token 均拒绝。风险模型 HTTP Client 不继承环境代理、不跟随重定向，只接受唯一 `application/json`、无 `Content-Encoding` 的精确 200 响应，并对有无 `Content-Length` 的响应统一流式限长，避免 Prompt/LLM Token 被代理或超限响应带走资源。完整 Admission Artifact 不再写入 SQLite：Decision 只保存移除 Artifact 后的响应、Artifact 摘要、Nonce 和不可变事实，精确重试确定性重建相同签名 Artifact；新增负向测试证明数据库不含可用 Token。当前 Guard 16 项测试、Build、严格 Clippy、Format/Diff 与 RustSec 201 个锁定依赖零已知漏洞复扫均通过。该加固没有把静态 Caller Operation 冒充成正式 Human/Service Identity，`E3-003~007/009~011` 继续保持未完成。
- Guard/Adapter 只参与新 Prompt/Steer 在 `message_commands` 提交之前的准入；Durable Run、Event Log、Approval 和重启恢复路径不持有 Guard Client、Service Credential、Artifact Consumer 或 Guard 专用表。Guard 故障只会让启用了 Adapter 的新消息 fail closed，不能阻断已经持久化的 Run/Event 本地恢复，因此 E3-008 已完成。
- Runtime 与 Guard 各有一条固定 Canonical Message Fixture，当前共同摘要为 `d81665...01528`，防止两仓库 JSON 字段或跳空规则漂移后出现“Guard 评估 A、Runtime 执行 B”。Guard 的 11 个 Unit Test、Clippy `-D warnings`、格式、JSON 和 Diff Check，以及 Runtime 对应 Fixture Test 已通过；Simulation 回归额外断言六张生产账本表均保持空表。
- **Enterprise Message Admission 生产源码链已收口（2026-12-09，替代上述未接线历史状态）：** `praxis-control` 新增 Tenant+User+Workspace 权威 Runtime Resolver 和 `/api/code/v1` Prompt/Steer Adapter；Human Bearer 只由 Identity 中间件验证，Tenant/User 不能自报。Adapter 固定使用 `praxis-control` Workload Identity 换取精确 Guard Evaluate/Consume Grant，先读取 Runtime Conversation Revision，再以相同 Message ID、稳定 Run ID 和 Canonical Digest 完成 Evaluate→Consume→Runtime Submit；Revision 竞争时最多三次完整重读、重评估和重新消费。Guard Token 与 Admission Artifact 均不返回浏览器，Guard Service Credential 不进入 Node/Runtime。
- Runtime 新增公开 Revision Preflight，并把 Revision 冲突升级为严格 JSON `conversation_revision_conflict` 合同；Control 不再匹配易漂移的文本错误。Runtime 通过远程固定 Commit `622bb7e...` 的 `praxis-llm-guard-admission 0.1.0` 纯包离线验签，重新计算 Canonical Digest 并精确绑定 Workspace、Session、Revision、Message、Use、Run 与 Digest。该包已在公开 `domainry/praxis-llm-guard` 仓库以 `praxis-llm-guard-admission-v0.1.0` 标签和 GitHub Release 正式发布，不使用 Path/Replace/Vendor/复制源码。
- Control 管理的 Node 现在强制要求只读 Admission Trust Bundle；Node 在签名注册/心跳能力中声明 `io.praxis.runtime-message-admission=signed-artifact-v1`，Control 对缺失能力的 Node fail closed。Compose 开发材料由同一次生成同时产出 Guard 私有 Signing Seed 和公开 Trust Bundle；Helm 分别使用 Secret 与 ConfigMap，Runtime 只得到公开公钥。缺 Guard Endpoint/Workload Key/必需分类模型、缺 Node Trust Bundle、缺 Runtime Artifact 或任一绑定变化均不会进入 Agent Loop。因此 `E3-003/004/005/010/011` 完成。Context Admission 已由下方独立合同与 Gateway 生产接线补齐；`E3-009` DB0 多数据库仍开放。完整测试仍属于 Stage B。
- **人工复核精确重试链已经存在且边界完整（2026-12-09）：** Guard 的最终 Review 同时绑定 Tenant、Finding、Decision、Session、Conversation Revision、Message ID、Message Digest、Attachment Digest 和 Context Digest；Review Idempotency Key 换事实会冲突，同一 Finding 只能形成一次最终结论。原 Prompt 重新 Evaluate 时仍先经过 Decision 的 Request Fingerprint 与 `tenant + session + message_id` Message Fingerprint 对账；只有批准且全部不可变事实相同，才签发带 `admission_kind=human_review`、Review ID 和一次性 Nonce 的 Artifact。拒绝、换 Message ID、换正文/附件/上下文、换 Revision 或复用不同事实均不能取得 Admission；Artifact 不返回 Review 管理端，必须由原 Enterprise Adapter 提交相同 Message ID 重试。因此 `E3-006` 完成。该判断基于当前生产源码与已写负向测试源码，最终执行仍按 Stage B 统一完成；`E3-009` DB0 多数据库继续开放。
- **Context Admission 已拆成独立合同并接入 Native Model 可信边界（2026-12-09）：** `praxis-llm-guard` 新增独立 `context-admission-v1` Request/Response Schema、`guard_context:evaluate` Service Permission 和 `/v1/contexts/evaluate`；Tenant 只从验证后的 Service Principal 注入，输入精确绑定 Runtime、Workspace、Request、Route Revision、Context ID、Source、Media Type 和正文，存储只保留 SHA-256 Digest、幂等指纹与低敏判定，原始 Context 不写数据库、Audit、Log、Metric、Trace 或错误。Source Owner 设计明确区分 Tool Result、Web、KB、Repository 与 Attachment；Web/KB/Repository/Attachment 必须由各自可信 Broker 在进入 Runtime/模型前调用，二进制缺可信提取器时安全不可用。`praxis-llm-gateway` 在 Usage Admit、Ledger Begin、Secret Use 和 Provider Transport 之前从 OpenAI Responses `function_call_output`、OpenAI Chat `role=tool|function`、Anthropic `tool_result` 逐项提取文本并调用 Guard；错误 Audience/Grant/TTL、Guard 故障、拒绝、响应 Digest/Source/ID 变化、未知 Tool Output Wire Type以及图片/文件全部 fail closed，且不会取得 Provider Credential。Runtime 只增加当前 Workspace ID Header，不持有 Guard Credential；Compose/Helm 已接 Guard Endpoint、开发精确主机、Service Grant 与 Gateway→Guard NetworkPolicy，并由静态部署门禁验证。因此 `E3-007` 完成；Stage B 仍需统一执行新增负向测试和端到端攻击链。
- **Guard DB0 Host Database 已接入生产组合根（2026-12-09）：** 旧 `Mutex<rusqlite::Connection>`、SQLite 专用 `json_extract`、BLOB JSON 和业务层文件路径绑定已删除；组合根现在只打开一个 typed `HostDatabase`/SQLx Any Pool，支持 SQLite、PostgreSQL、MySQL 与显式 TiDB Profile。Dialect 只在 Adapter 内渲染占位符，动态表名来自封闭 Allowlist；迁移使用版本+SHA-256 账本，PostgreSQL Advisory Lock、MySQL/TiDB `GET_LOCK` 和 TiDB 悲观事务，DSN/驱动错误统一映射为不含 SQL、用户名、密码或原始驱动信息的稳定错误。Decision/Finding/Review/Release 查询已把 Principal 派生的 Tenant 条件下沉到 SQL，不再先跨租户读取再由 API 丢弃；Admission Consume 使用条件更新保证并发单赢家。Prompt、附件、近期消息和 Context/Tool Result 原文均不落库，只保存规范摘要和低敏判定。SQLite 在连接前拒绝符号链接、硬链接、宽权限文件和非私有目录并以 `0600` 创建；Compose 固定单一 SQLite 文件，Helm 可从 Secret 装配 PostgreSQL/MySQL/TiDB DSN。SQLite 并发消费、租户隔离、无原文持久化及三种外部数据库契约测试源码已写入，当前 Stage A 只完成 `cargo check --all-targets`、严格 Clippy、Helm 四方言渲染、Compose Config 和部署边界静态 Gate；真实数据库矩阵与全量测试保留到 Stage B。Guard 源码已以提交 `7d9a6da` 和版本 `praxis-llm-guard-v0.2.0` 正式发布，固定 Rust 1.99 工具链以避免宿主默认 1.92 低于 SQLx 0.9.1 的 MSRV。因此 `E3-009` 完成，但全局 `DB0-004/008/009` 仍等待其他 Rust 服务和统一验收，不能连带勾选。
- 已通过 Canonical Resource 绑定、空消息、错误 Source 脱敏、稳定 Run ID、非法 Message ID、无 Admission Adapter 的 HTTP Prompt、无 Adapter 时 Managed Runtime 能力仍受限，以及 Artifact 篡改/错误 Binding/未知 Claim/错误 Key/错误 Lifetime/Sanitize Bypass/Debug 脱敏的负向测试。

验收标准：Coding 主链路不依赖 Guard；Enterprise 开启 Guard 时所有受保护入口都无法绕过 Admission。

### E4：Tool Policy 和 Trusted Device

根本原因：Runtime Approval 状态机与企业风险判断容易被混成一层。

- [ ] E4-001 Runtime 发布类型化 ToolRequest Fact。
- [ ] E4-002 Enterprise Tool Policy 决定 allow/deny/require_approval。
- [ ] E4-003 风险等级不能由模型、Adapter 标题或提示文本自行下调。
- [ ] E4-004 Trusted Device 归 Identity 或明确的 Device Source Owner，不归 Console 壳。
- [ ] E4-005 高风险批准绑定 Device、User、Tenant、Workspace、Run、Tool Request Digest 和有效期。
- [ ] E4-006 Runtime 只消费最终审批结果，不读取 Device 数据库或角色策略。
- [ ] E4-007 多设备竞争仍只接受第一个有效审批结果。

验收标准：移除 Enterprise Policy Adapter 后，Runtime Approval 状态机仍然完整；启用后，未经策略和设备验证的决定无法恢复 Tool Call。

### E5：事件、Audit、Monitoring、Notification 和 Delivery

根本原因：Runtime 产生事实后直接调用 Console，导致执行事务和企业投影耦合。

- [ ] E5-001 Runtime Application 通过自身 typed local-state port 在同一个用户级加固 SQLite 事务内写 Event Log 和事实 Outbox；生产仍使用该本地 SQLite，不接中央 PostgreSQL/MySQL。Node 负责用户级状态卷和 Checkpoint/Restore，Tool Sandbox 不得看见该卷；事件顺序和原子性由 Runtime Application 保证。
- [ ] E5-002 Enterprise Adapter 按事件游标消费 Outbox。
- [ ] E5-003 Console Projection 只接收生命周期摘要，不接收 Prompt、代码、工具输出或 Secret。
- [ ] E5-004 Notification 只消费需要通知的业务事件。
- [ ] E5-005 Audit 保存不可变治理证据，不复制完整会话正文。
- [ ] E5-006 Monitoring 只观察 Typed Snapshot、Metrics 和 Trace/Log Deep Link，不参与同步准入。
- [ ] E5-007 Delivery 使用已验证 Git/PR/Test/Deploy Receipt 判定完成，禁止使用 Agent 文本代替证据。
- [ ] E5-008 外部投影失败只产生重试和告警，不回滚已经完成的 Coding Run。

验收标准：Console、Notification、Audit 或 Monitoring 停机不会阻塞 Coding；恢复后可以从 Outbox/Event Cursor 补齐投影。

### MON：按既定监控目标建设 `praxis-monitoring`

根本原因：Praxis 当前只有零散健康接口和 Guard `/metrics`，没有容量、队列、依赖、SLO、确定性诊断、告警、Runbook、受权处置与恢复验证的完整产品闭环。实现必须以 `../domainry-plane/DOMAINRY_MONITORING_TODO.md` 为目标基线，不能把“装了 Grafana”或“有 `/metrics`”当作完成。

- [ ] MON-000 冻结 Praxis 监控目标：首页必须回答故障、容量/余量、耗尽/排空时间、告警根因/影响、Metrics→Trace→Logs 下钻和恢复收敛六个问题；任何删减先回到本文确认，不由实现自行弱化。
- [ ] MON-001 新建 Go `praxis-monitoring` 应用服务和唯一应用监听端口；开发使用固定 SQLite，生产支持 PostgreSQL 与 MySQL/TiDB，只保存 Tenant-scoped Incident Acknowledgement、Append-only Operator Note、Maintenance Window 和 Idempotency Receipt，不复制 Metrics、Span、Log、Alert 或 Owner 业务状态。业务/Handler 不依赖具体 Driver，数据库差异只存在于注入的 Dialect/Profile、迁移和 runtime binding。
- [ ] MON-002 只通过已发布 Go Package 依赖复用 `domainry-monitoring-sdk` 的强类型合同或抽取后的稳定协议；不 vendor、不使用跨仓库 path/replace、不复制 Domainry/Verdent 源码。
- [ ] MON-003 删除 `map[string]any` 主合同，定义版本化 Descriptor、ObservationEnvelope、Capacity、Queue、Dependency、SLOInput、Control 和 CollectionError；缺字段、重复 Key、未知 Owner 和版本不兼容启动或注册时 fail closed。
- [ ] MON-004 每个 Observation 显式携带 `known/unknown/stale/not_configured`、Owner `observed_at`、Freshness Deadline 和 Source；Monitor 接收时间不得冒充观察时间，缺测不得变成 0 或绿色。
- [ ] MON-005 容量模型统一提供 Limit、Current、Headroom、Rate、ProjectedExhaustionAt、Threshold、Unit 和 Source；没有 Source Owner 权威 Limit 时发布 unknown/not_configured，不按当前值伪造上限。
- [ ] MON-006 Queue 模型统一提供 Depth、OldestAge、ArrivalRate、CompletionRate、ProjectedDrainAt、Worker Capacity、Retry/Dead-letter；静态待办不能伪装成 Worker Queue。
- [ ] MON-007 Prometheus 直接 Pull 每个目标同一服务端口的受保护 `/metrics`；Typed Snapshot 使用受保护 `/internal/monitoring/v2/snapshot`，两个接口都只允许管理网络或 Monitoring Service Principal，不再为 Ops 随机增加第二端口。
- [ ] MON-008 Trace 通过 OTLP Collector 进入 Tempo，JSON stdout/stderr 通过 Alloy/Collector 进入 Loki；Grafana 负责专家 Metrics/Trace/Logs 查询，Monitor 负责业务结论、确定性诊断和服务端约束 Deep Link。
- [ ] MON-009 统一 Trace 生命周期：`traceparent` 是跨进程唯一 Trace 父子身份，`request_id` 只做本地检索；所有 Queue/Outbox 保存最小 Trace Context，Consumer 记录 attempt、queue wait 和稳定 Owner Execution ID。
- [ ] MON-010 建立低基数 Metrics/Span/Log Allowlist Gate；Tenant、User、Session、Run、Workspace、Repository、Secret、Credential、Prompt、代码、Diff、工具输入输出、Provider Payload 和 Raw URL 不得成为 Metric Label 或未授权遥测正文。
- [ ] MON-011 为 Metrics Histogram 写 Trace Exemplar；Monitor 可以从告警/指标跳转准确 Trace，再通过 Grafana Datasource Correlation 跳到同 Trace 日志和 Owner 详情。
- [ ] MON-012 `praxis-code` 发布 Runtime/Run/Event/Approval/Provider Session/Outbox 的容量、队列、依赖和 SLO；不把 Prompt、Tool Payload 或代码放入 Observation。
- [ ] MON-013 `praxis-control` 发布 Runtime Provision/Stop/Remove 命令队列、Placement、Node Freshness、Driver Dependency、User Runtime Capacity、Provision/Recovery SLO。
- [ ] MON-014 `praxis-node` 发布本机 Runtime Slot、CPU/Memory/Disk/Volume Capacity、Image Pull、EnsureRuntime、Snapshot/Upload、Control/Relay Dependency 和安全模板拒绝计数；不暴露其他用户路径或容器环境。
- [ ] MON-015 `praxis-relay` 发布 Tunnel/Connection/Backpressure/Bandwidth Capacity、Ticket 验证结果、Stale Tunnel 和转发 SLO；不解密或记录转发正文。
- [ ] MON-016 `praxis-identity` 发布 Session/Token Exchange/SSO Dependency、Key Rotation、Revocation Lag、认证 SLO 和安全失败；禁止把账号、Email、Token、SAML Assertion、OIDC Code/Claim 放入遥测。
- [ ] MON-017 `praxis-llm-gateway` 发布全局/Provider Concurrency、Rate、Circuit/Dependency、Provider Attempt、Settlement Outbox、Usage/Secret Dependency 和 Model Call SLO；Provider Endpoint、Prompt、Response 和 Credential 不进遥测。
- [ ] MON-018 `praxis-secret` 发布 KMS/Value Store Dependency、Lease/Rotation/Revoke Queue、Encryption/Decryption 失败和 Secret Operation SLO；Secret ID 只在受权限日志中使用脱敏引用，Value/Key/Ciphertext 不进入遥测。
- [ ] MON-019 `praxis-llm-usage` 发布 Admit/Settle/Fail Rate、Ledger Write、Idempotency Conflict、DB Capacity 和 Settlement SLO；不使用 Tenant/User/Request/Model 作为 Metrics Label，不记录 Pricing/Token Evidence 正文。
- [ ] MON-020 `praxis-llm-guard` 把现有 `/metrics` 收敛到统一命名和低基数合同，并发布 Classification/Review Queue、Model Dependency、Admission SLO、Fail-closed 状态；Prompt/Context/Finding 原文不进入遥测。
- [ ] MON-021 `praxis-console` 发布登录壳、Module Catalog/Asset Load、Identity Dependency 和页面可用性 SLO；模块业务状态继续由各 Source Owner 发布，Console 不聚合伪造领域健康值。
- [ ] MON-022 Monitor 统一拥有 Recording Rule、Alert Rule、Dashboard、Runbook、Severity、Owner、Business Impact、Firing/Resolved 验收和 Notification Routing；规则不得散落回 Plane、Console 或业务仓库部署目录。
- [ ] MON-023 实现确定性 Diagnosis：先根据 Typed Capacity/Queue/Dependency/SLO/Alert 生成根因、影响、证据和下一步，缺证据返回 unknown；不得用 AI 补造数值、依赖状态或恢复结论。
- [ ] MON-024 可选 AI Diagnosis 只消费 Allowlist 的 `monitoring.diagnosis.evidence.v1`，严格输出 Schema、标记 inference、有界缓存；上游错误或注入文本不能覆盖确定性诊断。
- [ ] MON-025 Monitor Control 只发布 Owner 声明的暂停/恢复/重试/重放/对账能力；Human Principal 必须具备精确 Capability/Data Scope、Idempotency Key 和必要 Assurance，Monitor 不直写 Owner 数据库。
- [ ] MON-026 每次 Control 绑定准确 Alert Fingerprint、Owner Target、操作输入 Digest 和审计记录；Owner 执行后 Monitor 验证同一告警消失、队列/依赖恢复和业务状态重新收敛，缺 Alertmanager/Owner 证据保持 pending/unknown。
- [ ] MON-027 Monitor UI 归 `praxis-monitoring` 前端模块，至少包含 Overview、Services/Modules、Capacity、Queues、Dependencies、SLO/Error Budget、Alerts/Incidents、Diagnosis、Traces/Logs Entry、Controls 和 Monitoring Pipeline。
- [ ] MON-028 Grafana Trace/Explore 通过服务端固定 Base URL、Datasource UID、查询模板和最大时间窗生成新标签页 Deep Link；不 iframe，不接受浏览器任意 PromQL/TraceQL/LogQL/Datasource。
- [ ] MON-029 监控自身：Target/Scrape、Rule Load、Alert Delivery、Collector Receive/Drop/Queue、Prometheus/Tempo/Loki Read/Write、Grafana Datasource、Snapshot Freshness 都有 Dashboard、Alert、Runbook 和真实 Firing/Resolved 证据。
- [ ] MON-030 建立故障隔离验收：分别停止 Collector、Prometheus、Alertmanager、Tempo、Loki、Grafana 和 Monitor，业务请求/Worker/Runtime/结算继续；相关信号显示 unknown/unavailable，恢复后同一实例收敛，不启动第二实例或临时端口。
- [ ] MON-031 建立真实闭环验收：制造至少一条容量耗尽、一条队列不收敛、一条依赖故障和一条 SLO Burn，证明 Alert firing、通知、Monitor 确定性诊断、Metrics→Trace→Logs、受权 Owner Control、Audit 和 resolved 全链路。

验收标准：运维人员不打开数据库、不拼接内部 API 就能从 Monitor 首页得到六个核心答案；所有结论可下钻到 Metrics、准确 Trace、同链路日志和 Owner 权威状态；所有处置由 Owner 执行并经 Monitor 验证恢复；任一监控后端停机都不阻塞 Praxis 业务，未知信号不会伪装成健康。

### UI：Console 壳与 Code 前端归位

根本原因：当前 Code、Identity、Model、Usage、Secret、Guard 等页面和 API Client 都写在 Console，和“有管理面的 Source Owner 拥有自己的前端”目标冲突。Console 发布会同时牵动所有领域，Shell 也获得了超出菜单和会话所需的 DTO、Token 与业务权限。

- [ ] UI-001 每个有管理面的 Source Owner 在自己的仓库维护前端源码、类型 Contract、测试和版本化制品；基础设施进程无 Human 管理面时不创建空壳 UI。
- [x] UI-002 模块描述至少包含 Module/Owner/Version、Shell Contract Version、Route/Navigation、Frontend Entry、Content Digest/Integrity、Required Capability、API Audience、Locale 和最小 Console 版本。
- [x] UI-003 Console 登录后读取 Identity 权限和模块描述生成菜单。
- [x] UI-004 Console 在统一外壳内加载签名、Digest 固定、版本 Pin 的 ES Module，不使用 iframe，不跳转内部服务端口，不执行 Tenant 上传或运行时返回的任意 JavaScript。
- [x] UI-005 Code 前端调用 Code API，不调用 Console `/api/code/*` BFF。
- [x] UI-006 Code API 自己验证 Identity Token、Tenant、Capability 和 Data Scope。
- [x] UI-007 删除 Console 中 Repository、Blueprint、Environment、Session 页面和 Code DTO。
- [x] UI-008 删除 Console→Control 自定义业务 BFF 路由。
- [x] UI-009 Control 不再依赖 Console 自定义 HMAC 身份作为唯一用户入口。
- [ ] UI-010 Console 不再拥有 DeviceRegistration 或其他 Code 业务事实。
- [x] UI-011 Secret 管理前端由 `praxis-secret` 发布，Console 只根据 Identity Capability 加载模块；浏览器只能管理脱敏元数据和 Grant，不能兑换 Runtime Lease。
- [ ] UI-012 Identity 管理前端由 `praxis-identity` 发布，包含 Organization、Member、Role、Service Account、SSO、Access Policy、Device 和账号安全；Console 只保留登录、Callback、Tenant 选择和全局账号入口。
- [ ] UI-013 Model 管理前端由 `praxis-llm-gateway` 发布，Console 删除 Model Connection/Route/Catalog DTO 和代理接口。
- [x] UI-014 Usage 管理前端由 `praxis-llm-usage` 发布，Console 删除 Budget/Ledger/Analytics 计算与 DTO，只加载模块。
- [ ] UI-015 Guard 管理前端由 `praxis-llm-guard` 发布，Console 删除 Policy/Finding/Review DTO 和 Guard BFF。
- [ ] UI-016 Monitoring 管理前端由 `praxis-monitoring` 发布，Console 不聚合健康值、不直接查询 Prometheus/Tempo/Loki/Alertmanager/Grafana。
- [ ] UI-017 Control/Code 管理模块拥有 Repository、Environment、Workspace、Runtime、Session Index、Node/Relay 状态页面；Node/Relay 不单独发布空壳前端。
- [ ] UI-018 Domainry Owner Module 仍通过自己的发布包/模块前端提供 Integration、Notification、Audit、Knowledge、Lifecycle 等页面；Praxis Console 不复制其业务页面源码。
- [x] UI-019 模块目录只接受部署签名配置或可信 Control Plane 聚合；Tenant 管理员不能登记任意 Entry URL、Origin、Digest 或 API Audience。
- [ ] UI-020 为每个待实现管理功能建立 `docs/ui-design/<feature>.md`，先写清角色、JTBD、主任务、频率、风险、Source Owner、数据/权限边界和可度量成功判据；没有此文档不得开始页面编码。
- [ ] UI-021 每个 Feature Design Brief 必须联网调研至少 `2` 个直接相关的企业产品/官方 Design System/可访问性来源，记录 URL、访问日期、可借鉴点、不适用点和最终设计取舍；搜索结果、截图或流行度本身不构成设计结论。
- [ ] UI-022 为每个功能产出信息架构、主/异常/危险流程、低保真线框、桌面/窄屏布局和完整交互状态矩阵；必须覆盖加载、空态、字段错误、服务错误、无权限、跨 Tenant 拒绝、冲突、过期、超时、重试和恢复。
- [ ] UI-023 建立实现前 Design Review Gate，由产品目标、交互合理性、视觉层级、组件语义、可访问性、国际化和安全最小披露七项共同签字；发现纵向堆砌、职责不清或未设计状态时退回设计阶段，禁止边写代码边猜页面。
- [ ] UI-024 对 Secret、Service Account、Provider Connection、SSO、Policy、预算和受权 Control 等高风险功能单独设计 Reveal/Copy、Re-auth、Confirmation、Reason、Audit Feedback、过期和撤销流程；默认不显示完整 Secret/Token，不把敏感值写入 URL、DOM 属性、埋点或错误消息。
- [ ] UI-025 每个实现完成后把实际截图、键盘路径、状态矩阵结果和与 Design Brief 的偏差写回设计文档；未经记录的偏差不能以“前端实现方便”为理由进入主线。
- [ ] UI-026 以用户提供的 Enterprise Console 参考图和现有 `praxis-console/frontend/DESIGN.md` 建立统一 Praxis Design Contract；先统一 Semantic Tokens、字体、Focus、控件原语，再实现 Shell、表格/指标/图表/抽屉模式，禁止页面级散落原始颜色和尺寸。
- [ ] UI-027 Console Shell 桌面侧栏使用 `220–240px`（基准 `236px`）并可折叠，顶栏使用 `48–56px`（基准 `56px`）；小于约 `900px` 时侧栏变为可访问 Drawer，内容按任务优先级重排而不是缩小桌面布局。
- [ ] UI-028 统一技术基线为 React + TypeScript + Tailwind CSS + themed Shadcn UI/Radix；Owner 模块的记录集合使用 TanStack Table，分析/趋势使用 ECharts，并通过 Shell Semantic Theme Contract 保持色彩、字体、密度、Focus 和 Overlay 一致。
- [ ] UI-029 表格必须支持服务端筛选、排序、分页和列显示选择；搜索/筛选/排序/页大小变化回到第一页，空页在删除后自动收敛。详情和常规编辑优先右侧 Sheet/Drawer，可分享的详情可同步稳定 URL，但不得为此复制第二份页面状态。
- [ ] UI-030 指标、图表、表格和详情只使用 Source Owner 授权投影；Console/浏览器不得遍历分页记录计算权威总量。薄边框面板有明确分组职责，禁止重阴影、嵌套卡片和等权卡片墙。
- [ ] UI-031 每个管理路由定义唯一主工作面，禁止从上到下平铺管理区块、列表、详情和表单。基线组合为 `Page Header + Toolbar/Filter + Table/List + Right Drawer`；次级视图使用 Tab、分栏或同一工作面切换，并通过桌面/窄屏截图验收信息层级。
- [ ] UI-032 所有新增操作必须在当前工作面打开 Shadcn/Radix Dialog；不允许内联新增表单或独立新增路由。复杂新增使用同一 Dialog 内的分步流程；成功后关闭、刷新并定位新记录，失败保留输入。详情/编辑使用 Sheet/Drawer，危险确认使用 AlertDialog。
- [ ] UI-033 国际化完全由前端负责，首批支持 `zh-CN`、`en-US`、`ja-JP`；Shell 和每个 Owner 模块分别维护 `locales/zh-CN.ts`、`locales/en-US.ts`、`locales/ja-JP.ts` 三个独立文件，不把模块翻译集中回 Console。
- [ ] UI-034 建立类型化 Message Key 和三语言 Key Parity Gate；缺失 Key、额外 Key、可见业务文案硬编码、跨 Owner 导入翻译文件、运行时下载任意翻译 JavaScript 均使构建失败。未知 Locale 只回退 `en-US`，不得显示原始 Key 或后端错误文本。
- [ ] UI-035 Shell 统一解析并注入 Locale，优先级为用户显式前端选择 → 已保存前端偏好 → 浏览器语言 → `en-US`；模块只读消费，不得各自漂移。语言切换无需刷新登录态或重新取得业务 Token。
- [ ] UI-036 后端只返回稳定错误码、Unix 毫秒、数值和币种代码；前端按 Owner 翻译错误码，并通过 `Intl.DateTimeFormat`/`Intl.NumberFormat` 使用用户时区格式化日期、时间、数字、百分比和货币。禁止后端按 Locale 拼接管理 UI 文案。
- [ ] UI-037 建立 `zh-CN`、`en-US`、`ja-JP` 的桌面与窄屏视觉/交互矩阵，覆盖登录、强制改密、Shell、导航、搜索、表格、筛选、ECharts、Drawer、Dialog、空/加载/错误/拒绝/冲突状态；验证 CJK 换行、英文长词、日文标签、混合脚本、键盘焦点和非颜色状态提示。
- [x] UI-038 统一 Edge 以同源不可变路径发布已批准制品并设置严格 CSP、SRI/Integrity、MIME、Cache 和回滚策略；各 Go/Rust 服务仍保持一个应用服务/固定端口，不为静态资源随机增加端口。
- [x] UI-039 Shell 不向模块暴露 Refresh Token、Service Token 或 Runtime Principal；模块通过受限 Fetch Broker 调用声明的 API Audience，后端仍独立校验 Capability/Data Scope。
- [x] UI-040 建立负向测试：篡改模块制品、Digest、Origin、Descriptor、Required Capability、API Audience、版本和 CSP 时拒绝加载；隐藏菜单、直接路由和直接 API 三条路径的授权结果一致。
- [ ] UI-041 模块独立版本发布和回滚不要求重新发布 Console；模块缺失/不兼容只影响自己的菜单和页面，不能破坏登录、Tenant 切换和其他模块。

- **精确 Audience 浏览器会话与统一 Edge 已完成生产接线（2026-12-09）：** Console 的签名目录合同为每个 API Binding 固定 `browser_session_path`，Shell 使用 PKCE + State 通过 Console 自己的 `/api/auth/authorize` 获取一次性 Code，再由目标 Source Owner 的同源 Browser Gateway 换取只属于目标 Audience 的短期 Access Token；Control、Identity、Usage、Secret 分别只接受 `praxis-control`、`praxis-identity`、`praxis-llm-usage`、`praxis-secret`，Refresh Cookie 为 HttpOnly 且 Path 只覆盖各自认证端点。目标 Token 只存在于 Shell 闭包，不进入模块、Storage 或 URL；错误 State、跨 Origin、路径穿越、自带 Credential Header、错误 Audience/Tenant 和 Logout 竞态均有负向测试源码。生产长期 Browser Application Credential 只从每服务独享的私密文件读取，直接值与文件同时存在时 fail closed；Identity 单独持有注册校验所需的聚合凭证文件，并对 Console/Control 的 Catalog Source Owner 使用精确白名单而非通配符。
- **Docker 与 Kubernetes 统一使用专用 `praxis-edge`（2026-12-09）：** Edge 是唯一 Console HTTP 公网入口，固定把 Identity、Control/Code、Usage、Secret 的模块、管理 API 与 Browser Gateway 路径直达对应 Source Owner，默认流量才进入 Console；Console 不转发业务 DTO，也不持有目标 Refresh Token。Kubernetes Ingress 只连接非 root、只读根、Drop ALL、无 ServiceAccount Token 的 Edge Pod；业务 Service 均为 ClusterIP，Guard 的旧 NodePort 已删除。NetworkPolicy 只允许 Edge 访问五个浏览器 Source Owner 的精确端口，并只允许 Ingress Controller 访问 Edge。Edge 统一设置 CSP、HSTS、`nosniff`、`frame-ancestors`、Permissions Policy 和版本化模块 Immutable Cache；Console 启动只接受部署生成的 Ed25519 签名目录、固定公钥和实际 Bundle Digest/SRI。Compose 展开、Helm lint/template 与最小编译检查已通过，真实浏览器、篡改攻击和回滚演练仍统一保留到 Stage B。

- **Control 资源管理只读 Source Owner 前端、同端口制品与 Go 部署入口已实现（2026-12-09）：** `praxis-control/docs/ui-design/control-resource-management.md` 在编码前冻结 Tenant 运维管理员/只读审计员的 JTBD、频率、风险、Source Owner、授权边界、成功判据、状态矩阵、桌面/窄屏线框和 Design Review Gate；官方调研 Docker Desktop Containers、GitHub Codespaces 生命周期、Carbon Data Table 与 WAI-ARIA Dialog 并记录取舍。`praxis-control/frontend` 自持 React/TypeScript、Scoped Tailwind、Radix Sheet、TanStack Table、严格 API Parser、测试和 `en-US/zh-CN/ja-JP` 三个独立 Locale；页面只有 `Code / Resources` 一个入口和 Runtime/Workspace 两个 Tab，桌面是 Toolbar + 服务端 Table，窄屏是紧凑列表，详情进入右侧 Sheet。模块 Fetch 只声明 `praxis-control` Audience，不读取 Bearer、不提交 Tenant；Parser 对 `tenant_id`、Owner Key、内部 Endpoint、Runtime Token、Secret、Tool Output 等额外字段 fail closed。Runtime Sheet 的关联 Workspace 通过 Tenant-bound `runtime_id` 服务端过滤读取前 100 条并使用后端 Total，不遍历全租户分页；SQL 反例证明其他 Tenant 即使猜中 Runtime ID 也得到空结果。没有 KPI 卡片墙、纵向平铺表单、Stop/Rebuild/Delete、Exec、文件或日志正文入口。Go Embed 在初始化时精确校验 Descriptor、Route、Capability、Audience、Digest/SRI；单一 Router 在同一个 Handler 下发布管理 API 与不可变制品，不增加端口、CORS 或内部跳转。Console 已增加同源开发代理、精确 `praxis-control` Audience/GET Prefix Broker 反例、Capability 导航和 Descriptor 合同测试，并物理删除旧 Code 页面、DTO、Client 与 `/api/code/*` BFF。Go Containerfile、Compose 与 Helm 已切换到同一 Go 入口，移除 Console HMAC 和无关密钥挂载；部署静态门禁全部通过，因此 `UI-005~009` 完成。Typecheck、Control 9 项与 Console 42 项前端测试、Production Build、npm 官方 Registry Audit 0，以及 Go Test/Race/Vet/Build/Module Verify/`govulncheck` 模块图与可达漏洞均为 0 已通过；`x/net` 已提升至 `v0.62.0`。真实 Identity、生产签名目录/Edge、浏览器截图和写操作合同尚未完成，`UI-017/025/037/038`、`CLEANUP-007/016` 和 `I1-025` 继续开放。
- **Console 最后的 Control HMAC 链已物理删除（2026-12-09）：** 在旧浏览器 BFF 删除后，Console 仍残留一个用全局 HMAC 伪造 Runtime/Human Service Context 的内部 Client，同时把 Runtime 事件同步写入已经不存在的 Control SessionIndex 路由，并为 Agent/Automation/Integration 暴露失效的服务消息代理。该链既无法被新版 Control 接受，又能让 Console 成为跨租户 Confused Deputy。现已删除 `code_control.go`、Service Conversation Adapter/Actions/Bindings、HMAC Endpoint/Key 配置、Console-owned `code_message_binding` 表/权限/页面/Client 和 Runtime→Control Session 投影；Notification 入口只消费 Enterprise Adapter 已脱敏的完成/取消/失败/待审批事实，不处理 `run.created`，也不再调用 Control。架构 Gate 禁止旧文件、Header、环境变量、路由和 Model 对象恢复。`CLEANUP-006/007` 已完成；`CLEANUP-016` 仍等待其他服务与部署中的全局静态 Service Token/Caller Registry 全部清理，不能由 Console 单仓提前勾选。

- **Secret Source Owner 前端已归位（2026-12-09）：** `praxis-secret/frontend` 自持 React/TypeScript 源码、严格 API Parser、Tailwind Scoped Styles、项目自有 Shadcn/Radix Dialog/Drawer/AlertDialog、TanStack Table 和 `en-US/zh-CN/ja-JP` 三个独立 Locale。模块发布 `/secrets/mine` 与 `/secrets/tenant` 两条路由，分别只接受 `secret.own.manage` 与 `secret.tenant.manage`；没有 Tenant Selector、跨 Tenant 共享入口、Reveal/Copy、Runtime Lease 或 Service Token 能力。主工作面是 Header + 明确权限边界 + 轻量摘要 + Filter/Table；行详情进入右侧 Drawer，新增/轮换/Grant 发放进入 Dialog，Secret/Grant 撤销进入 AlertDialog，不把管理表单纵向平铺在列表下方。Secret Value 只存在于受控 Password Input 和一次 POST Body，关闭/成功后清空，不进入 URL、Storage、DOM 属性、错误、响应或遥测；保存后只能轮换，不能查看。
- **Secret Grant 管理闭环已补齐：** 原后端能签发和撤销 Grant，却不能按 Secret 列出当前 Grant，UI 若要求用户记住 Grant ID 才能撤销会产生不可操作且容易误授权的安全缺口。现新增 User/Tenant 两条 `GET .../{secretID}/use-grants`：先以认证 Principal 读取并校验同 Tenant 的精确 Owner Metadata，再用 `tenant_id + secret_id + owner_type + owner_tenant_id + owner_user_id` 查询；Keyset Cursor 同时绑定 Owner Type 与 Secret ID，不能跨 Owner、跨 Secret 或跨 Tenant 复用。响应只含 Grant ID、Secret Version、Route/Connection Key+Revision、Purpose、稳定状态和时间，不含 Tenant/User、Authorization Revision、Secret Value 或 Credential。应用层会拒绝适配器返回的跨 Tenant、跨 Owner、跨 Secret、乱序或超量结果；三方言参数化 Query Contract、SQLite 真实集成、HTTP Cursor/低敏响应和跨边界负向测试均通过。
- **同端口制品与 Console 装载已闭环：** Secret Binary 在唯一 `31942` 端口嵌入固定 `module.json` 和版本化 ES Module；启动前精确核对 Module/Owner/Version、两条 Route/Navigation/Capability/Export、三语言、`praxis-secret` Audience、`GET|POST /api/secret-management/v1/` Binding、SHA-256 与 SRI。静态路由只允许 GET/HEAD 和精确路径，设置不可变 Cache、ETag、CSP、CORP、`nosniff`、`DENY`、`no-referrer` 与 `noindex`，不开放 CORS。Console 开发代理新增 `VITE_PRAXIS_SECRET_PROXY_TARGET`，生产仍由统一 Edge 同源发布；真实 Secret Descriptor/Bundle 已通过 Console `module-catalog-sign` 的 Ed25519 Digest/SRI/签名/再加载流程。Console 不保存 Secret Endpoint Token，也不恢复旧 BFF，因此 `UI-011` 完成，`CLEANUP-015` 仍因 Model/Guard/Monitoring 等页面未全部下沉保持开放。
- **Secret 设计与验证证据：** `praxis-secret/docs/ui-design/secret-management.md` 在编码前记录角色/JTBD、Tenant 绝对边界、User-private/Tenant-owned 分路由、信息架构、Drawer/Dialog/AlertDialog 选择、状态矩阵和 AWS/Vault/WAI-ARIA 官方调研；`frontend/preview.html` 复用真实模块、样式和 Parser。Node 24 Alpine 官方 Registry Audit 为 0，7 项前端测试、Typecheck、Production Build 和二次构建逐字节一致性通过；Go 全量 Test、Race、Vet、Build、`govulncheck` 0 和 Diff Gate 通过。Console 40 项前端测试（另 1 项既有 Runtime Test 跳过）、Typecheck、Production Build 和官方 Audit 0 通过。当前浏览器工具仍明确返回 `Local browser access is unavailable for this chat`，因此没有伪造桌面/窄屏截图；真实三语言视觉、CJK 换行、几何、横向滚动和键盘焦点截图仍按 `UI-025/UI-037` 保持开放。

- **Usage Source Owner 前端已归位（2026-12-09）：** `praxis-llm-usage` 现在拥有 `frontend/` 源码、Usage API 类型与严格响应解析、Shadcn/Radix 交互原语、Tailwind Scoped Styles、TanStack Table、英/中/日三个独立 Locale、测试、设计文档和版本固定的浏览器制品。模块发布 `/usage/me`、`/usage/tenant` 与 `/usage/policies` 三个独立 Export，分别要求 `usage.own.read`、`usage.tenant.read` 与 `usage.policy.manage`；额度调整按钮还要求 `usage.credit.adjust`。Policy 页面使用紧凑表格、状态/Scope/文本筛选和 Keyset Pagination；创建、编辑、额度调整全部使用带焦点管理、错误摘要、字段错误和防重复提交的 Dialog，不在页面纵向平铺表单。所有 POST 使用 Console Fetch Broker、命令绑定 Idempotency-Key 和固定 Audience/Path，浏览器既不读取 Bearer，也没有 Tenant Selector。读证据页继续不伪造时间趋势、货币或浏览器权威聚合。
- **同端口制品与 Console 清理已完成：** Usage Binary 在唯一 `31941` 端口始终提供严格 `module.json` 和不可变 JS；Go Embed 在启动前精确校验 Module/Owner/Version、三个 Route/Capability/Export、三语言、`GET|POST` API Binding、SHA-256 与 SRI，静态响应设置 CSP、CORP、`nosniff`、`DENY`、`no-referrer`、`noindex` 和精确 Cache Policy。`praxis-console` 已物理删除硬编码 Usage/Budget 导航、Budget/Usage 页面、DTO、浏览器分析/预测/趋势/异常/分摊/导出计算、静态 Usage Source Client、`DOMAINRY_USAGE_*` 配置以及 `/api/sources/usage/*` BFF；Console 仅以同源 Fetch Broker 注入 Human Bearer，并由签名描述符限制 Audience/Prefix/Method。永久回归使用真实 Usage 三路由描述符和 `GET|POST` Binding 通过摘要固定的 Ed25519 Catalog 签名与加载合同。因此 `UI-014` 完成；`CLEANUP-015` 仍因 Model/Secret/Guard/Monitoring 未全部下沉保持开放。
- **设计与验证证据：** `praxis-llm-usage/docs/ui-design/usage.md` 与 `usage-policy.md` 记录只读证据和管理写入两套角色/JTBD/风险、官方 Radix/GOV.UK/Cloud Billing 调研、信息架构、主/异常流程、桌面/窄屏规则、状态矩阵、Design Review 和安全提交合同。新增不进入 Production Library Build 的 `frontend/preview.html`，复用真实模块/CSS/严格 Parser，在代表性 `236px` Sidebar 与 `56px` Topbar 中可切换英/中/日、loaded/empty/loading/error/conflict、权限和 Adjustment Capability。源码与自动化验收实际发现并修复 Modal `z-index` 低于 Overlay、Focus 使用未定义 CSS Token、受控 Dialog Escape 后焦点不返回触发按钮三项缺陷；16 项 Frontend Test 新增 Overlay 层级、CSS 变量完整性、错误摘要聚焦和 Escape Focus Restore 门禁，Typecheck、Production Build 与 npm 官方 Registry Audit 0 漏洞通过。当前浏览器库存仍明确返回 `Local browser access is unavailable for this chat`，所以没有伪造桌面/窄屏截图；真实浏览器三语言/几何/CJK 换行/横向滚动与截图仍按设计文档列为待验收，`UI-025/UI-037` 保持开放。

验收标准：移除任一业务前端模块后 Console 仍能登录、切换 Tenant 并加载其他模块；移除 Console 所有业务 BFF 后，各模块仍通过 Identity 授权直接访问自己的 Source Owner API；Console 仓库不再包含 Identity/Code/Model/Usage/Secret/Guard/Monitoring 业务页面和 DTO。

### CLEANUP：删除旧耦合

- [x] CLEANUP-001 删除 `runtime_usage.rs` 中 Reservation 和 Runtime Cost 计算。
- [x] CLEANUP-002 删除 Runtime 对具体 `ConversationGuard` 客户端的启动依赖。
- [x] CLEANUP-003 删除 Runtime `CodeEventClient` 直连 Console。
- [x] CLEANUP-004 删除旧 `RuntimeBootstrap` Enterprise 必填字段。
- [x] CLEANUP-005 删除 Node 内 Provider 名称特例和 Credential JSON 业务解析。
- [x] CLEANUP-006 删除 Console Code 页面、Code Client 和 `/api/code/*` BFF。
- [x] CLEANUP-007 删除 Control 对 Console HMAC Context 的唯一信任依赖。
- [ ] CLEANUP-008 删除旧配置、Helm 挂载和未使用环境变量。
- [ ] CLEANUP-009 确认没有 `go.work`、源码 vendor、跨仓库 path/replace 或双轨兼容实现。
- [x] CLEANUP-010 删除 Node 模型 Secret Lease/Redeem、`RuntimeModelBootstrap.secrets` 和 Runtime Usage Grant 组装。
- [x] CLEANUP-011 删除 Runtime Bootstrap 中的 Provider Upstream、Credential Reference、Pricing 和 Usage Token；Native Model 只保留 Gateway Route 与 Runtime Principal。
- [ ] CLEANUP-012 删除 `praxis-llm-usage` Reservation 表、TTL、Reserve/Commit/Release API 和 Runtime 自报 Cost 路径。
- [ ] CLEANUP-013 将残留 `domainry-code-*` Cargo/CLI 名、`github.com/domainry/domainry-*` Go module、`DOMAINRY_*` 配置和部署资源一次性改成 Praxis 命名，不保留兼容别名。
- [ ] CLEANUP-014 删除 Console 中 Organization、Member、Role、Service Account、SSO、Access Policy、Device 和账号安全业务页面/DTO，只保留 Identity 登录壳入口。
- [ ] CLEANUP-015 删除 Console 中 Model、Usage、Secret、Guard、Monitoring 业务页面、Client 和代理路由，改由对应 Source Owner 前端模块发布。
- [ ] CLEANUP-016 删除 Control/Secret/Gateway/Usage/Console 的全局静态 Service Token、自定义 Console HMAC 和可替任意 Tenant 的 Caller Registry 路径，统一使用 Identity Service Principal 与显式 Tenant Delegation。
- [ ] CLEANUP-017 删除散落在 Plane/Console/业务仓库部署目录中的重复 Dashboard、Alert Rule 和 Runbook；统一归 `praxis-monitoring`，Owner 仓库只保留埋点和 Typed Provider 定义。
- [ ] CLEANUP-018 删除任意 `map[string]any` Monitoring Snapshot、把 unknown 转 0/healthy 的兼容逻辑、从 `X-Request-ID` 派生 Trace ID 的路径和重复 Trace Explorer。
- [ ] CLEANUP-019 删除 Relay `Origin/Method/Header = Any` CORS、各服务 Origin 反射/通配符和 Internal/Runtime/Provider/Ops 接口的多余 CORS Header。
- [ ] CLEANUP-020 删除 Secret/Gateway/Usage/Guard 的宽松 Bearer 解析、静态 Caller Operation 作为 Human 管理授权的路径和 Console 自定义 HMAC 管理入口，改为 Identity Principal + Exact Capability。
- [ ] CLEANUP-021 禁止新增全局 XSS 正则、统一请求转义、静默删标签和 `X-XSS-Protection` 兼容逻辑；已有 RichText 只能保留经 Allowlist Sanitizer 验证的唯一实现。
- [ ] CLEANUP-022 逐仓删除 Praxis Go 服务的根目录 `go.mod/go.sum/cmd/internal` 和旧命名入口；迁移至唯一 `backend/go.mod`、`backend/cmd/runtime`、`backend/internal`，同步修复 Containerfile、Compose、Helm、CI、脚本、测试夹具和文档的构建上下文与相对路径。`praxis-console` 同步把 `backend/cmd/console` 收敛为 `backend/cmd/runtime`；`praxis-identity` 必须先把跨服务公共验证/客户端包拆成独立已发布 SDK，再迁移自身 backend，禁止双 Module 或跨仓源码依赖。

## 7. 最终整体测试与验收

只有阶段 A 的 A1～A8 全部开发完成后，才按下列顺序执行一次最终测试批次：

- [ ] V0-001 冻结全仓源码与依赖清单，运行所有格式化、生成一致性、架构依赖、禁止旧路径、禁止源码依赖和 Secret 扫描 Gate。
- [ ] V0-002 统一运行全部 Go/Rust/TypeScript 的 Unit、Integration、Contract、Race、Vet、Clippy、Build、Typecheck 和依赖漏洞扫描；不得按仓库零散宣布系统通过。
- [ ] V0-003 统一运行 SQLite、PostgreSQL、MySQL、TiDB 真实数据库矩阵，覆盖迁移、事务、锁、幂等、并发、分页和跨 Tenant 谓词。
- [ ] V0-004 构建全部正式镜像并运行 Compose、Helm/Kubernetes 整体部署；验证每个服务只有一个进程/端口、非 root、只读根、最小 Secret/ServiceAccount/NetworkPolicy 和健康/就绪合同。
- [ ] V0-005 运行 Coding 主链和 Enterprise 主链端到端：Prompt/Steer/Stop、Tool、Git/Test/PR Facts、重启恢复、Runtime Provision、Native Model、Secret Use、Usage Settlement、Guard、Approval、Notification 和 Delivery Decision。
- [ ] V0-006 一次性运行完整安全攻击矩阵：Prompt/Indirect Injection、Tool Call/Result 污染、Confused Deputy、SSRF、Metadata、跨 Tenant、错误 Audience/Scope/Purpose/Revision、重放、并发、Header/JSON 歧义、XSS/CSRF/CORS/CSP/SRI 和错误反射。
- [ ] V0-007 在 Runtime 已获得任意代码执行的前提下验证 LLM Token、平台 Service Token、云/Kubernetes 身份、宿主机、Docker Socket、其他用户 Volume/Secret/网络均不可达。
- [ ] V0-008 统一执行英/中/日三语言桌面/窄屏浏览器矩阵，覆盖登录、Shell、菜单、Table、筛选、Drawer、Dialog、危险确认、键盘焦点、模块篡改和独立回滚。
- [ ] V0-009 统一执行 Monitoring 故障演练：Collector、Prometheus、Alertmanager、Tempo、Loki、Grafana、Monitor 和各 Owner 依赖逐一停机/恢复，验证业务不阻塞、unknown 不伪装健康、告警与同一实例恢复收敛。
- [ ] V0-010 按第 8 节逐条完成证据审计；任何条目只有间接证据、测试替身、未接生产 Adapter 或仍有兼容路径时均保持未完成。

下面的矩阵是 V0-005～V0-009 的统一场景清单，不在阶段 A 中逐行提前执行。

| 场景 | Coding Core | Runtime App | Enterprise Adapter | 预期 |
| --- | --- | --- | --- | --- |
| 本地纯 Coding | 开启 | 开启 | 关闭 | 可完成 Prompt、Tool、Git/Test Facts |
| Runtime 断线恢复 | 开启 | 开启 | 可关闭 | Run 继续，Event 可补拉 |
| Runtime 重启恢复 | 开启 | 开启 | 可关闭 | Session/Run/Provider Session 精确恢复 |
| Native Model/Secret | 开启 | 开启 | 开启 | Runtime 只访问 Gateway，Secret 仅在服务端使用 |
| Usage 超额 | 开启 | 开启 | 开启 | 当前调用结算，下一次 Admit 拒绝 |
| Provider 已完成但 Usage 暂时不可用 | 开启 | 开启 | Gateway Outbox 重试 | Evidence 不丢失，恢复后幂等结算 |
| External Agent 无可信 Usage Receipt | 开启 | 开启 | 观测模式 | 标记不可信，不执行 Native 等级强扣费 |
| Guard 不可达且未启用 | 开启 | 开启 | 未注入 | Coding 正常 |
| Guard 不可达且已启用 | 开启 | 开启 | 开启 | 新消息 fail closed，已有事实可恢复 |
| Console 停机 | 开启 | 开启 | 投影失败 | Coding 不阻塞，Outbox 等待重试 |
| Monitoring 停机 | 开启 | 开启 | 观察失败 | Coding 不阻塞，状态为 unavailable |
| Identity 短时不可用 | 开启 | 已有短期身份 | 新签发失败 | 已签名短期 Token 按 TTL/Audience 本地验证；登录、换租户和新身份签发 fail closed |
| Service Account 伪造 Tenant Delegation | 不接触 | 不扩大 Scope | Identity/目标服务校验 | Tenant、Audience、Capability 或 TTL 不匹配即拒绝并审计 |
| Runtime Bootstrap 重放或换公钥 | 不接触 | 启动失败 | Identity 拒绝 | 一次性 Bootstrap 只能绑定原 Runtime/Node/Image/Fencing 和首次公钥兑换 |
| OIDC/SAML 回调重放或篡改 | 不接触 | 不接触 | Identity 拒绝 | State/Nonce/InResponseTo/Audience/Recipient/签名/Replay Cache 任一失败即拒绝 |
| 前端模块 Entry/Digest/Origin 被篡改 | 不受影响 | 不受影响 | Console 拒绝加载 | 登录和其他模块正常；受影响模块不执行，产生安全审计 |
| 管理写接口使用错误 Permission/Audience/Principal Type | 不受影响 | 不受影响 | Source Owner Middleware 拒绝 | Handler 不执行、数据库不变化，返回稳定 401/403 并审计低敏原因 |
| Tenant A 管理请求篡改 Body/Path/Query Tenant B | 不受影响 | 不受影响 | Principal/Data Scope 校验 | 在目标查询/写入前拒绝，不泄漏 Tenant B 资源是否存在 |
| 恶意 Origin、`null`、后缀域名或 Preflight 绕过 | 不受影响 | 不受影响 | Exact-Origin CORS 拒绝 | 不返回 Allow-Origin，不执行管理写入；Internal/Data Plane 不开放 CORS |
| Cookie Session 跨站管理提交 | 不受影响 | 不受影响 | CSRF 校验拒绝 | 缺少/错误 Origin、Referer 或 Session-bound CSRF Token 时不执行写入 |
| 管理 PlainText/URL/RichText 注入 XSS | 不受影响 | 不受影响 | Typed Content Policy + CSP | 标签/危险 URL/未允许节点拒绝或按明确 RichText Allowlist 处理，错误不反射 Payload |
| Code/Prompt 中合法包含 `<script>`/JSX/攻击样例 | 原样处理 | 原样持久化事实 | 不进入管理 XSS 策略 | Coding 数据不被删标签或统一转义；前端只以 Text/Code Viewer 展示 |
| Prometheus/Tempo/Loki/Collector 单点停机 | 开启 | 开启 | 对应信号 unknown | 业务不阻塞；恢复后同一实例重新收敛，不显示假绿色 |
| Owner Snapshot 过期或未配置 | 开启 | 开启 | Monitoring stale/not_configured | Capacity/SLO 不显示 0，不执行无证据恢复控制 |
| Monitor 发起恢复控制 | 不接触业务表 | 只消费明确端口 | Owner 执行并回证 | 绑定 Alert Fingerprint、权限、幂等和 Audit；Monitor 验证告警 resolved 与状态收敛 |
| 高风险 Tool | 开启 | 等待 Approval | Policy/Device 开启 | 通过有效审批后恢复 |
| Agent 声称测试成功 | 开启 | 记录文本 | Delivery 验证 | 无真实测试事实则不能完成 |
| Runtime 内任意代码执行 | 已攻破假设 | 仅当前用户数据 | Broker 定向授权 | 无云/K8s/平台身份，无法访问其他用户资源 |
| Runtime 伪造 `tenant_id/user_id/secret_id` | 不可信输入 | 不扩大 Scope | 按 Runtime Principal 校验 Owner | 稳定拒绝并记录安全审计 |
| Runtime 请求 Git/Model/Artifact | 开启 | 发起受控请求 | Broker 注入当前用户、资源和用途绑定的短期授权 | Runtime 不得到平台级长期凭据或任何其他用户/租户的 Secret Value |
| Metadata/宿主机/管理网段访问 | 发起连接 | 网络拒绝 | Node/CNI/节点防火墙拒绝 | 无法取得 Node Instance Role 或管理面凭据 |
| Tenant A/User A 请求其他用户 Secret | 不可信输入 | 不接触 Secret Value | Secret 按 Principal+Owner/Grant 校验 | List/Get/Lease/Rotate/Revoke 均拒绝并审计 |

## 8. 完成定义

只有同时满足以下条件，三层改造才算完成：

- [ ] Coding Core 可以独立完成编码主链路，且依赖图中不存在 Enterprise 服务。
- [ ] `praxis-identity` 是 Human、Service、Runtime Principal、Tenant/Organization/Membership、Role/Capability、SSO、Session、Service Account 和 Runtime Bootstrap 的唯一 Source Owner。
- [ ] 所有服务验证 Identity Signature、Audience、Tenant、Capability 和 Authorization Revision，再执行自己的 Data Scope；不存在全局静态 Token/HMAC 可替任意 Tenant 操作。
- [ ] Identity、Control、Gateway、Secret、Usage、Guard、Monitoring 的每条管理写路由都有机器可检查的 Management Endpoint Policy，并接入统一 Go/Rust 安全中间件 Conformance Gate。
- [ ] 管理 API 使用 Exact-Origin CORS；Cookie 写请求使用 Session/Tenant-bound CSRF；Internal、Runtime、Provider、Relay 和 Ops 接口默认无 CORS。
- [ ] 管理 PlainText/URL/RichText 使用类型化内容策略和输出上下文防护；系统不存在会修改 Code、Prompt、Diff、Tool Result 或 Provider Payload 的全局 XSS Sanitizer。
- [ ] 认证、授权、跨 Tenant、CORS、CSRF、Stored/Reflected/DOM XSS、危险 URL、错误反射和 CSP/SRI 均有负向集成测试。
- [ ] 按 Runtime 已获得任意命令执行验证后，云身份、Kubernetes 身份、平台服务凭据和其他用户数据仍不可达。
- [ ] Runtime Principal 唯一绑定 Tenant/User/Runtime；所有 Broker 和 Secret 授权都从该身份推导，不信任自报归属。
- [ ] Docker 与 Kubernetes 均默认拒绝出站并阻断 Metadata、宿主机、管理网段和其他 Runtime 网络。
- [ ] Runtime Bootstrap、环境变量、挂载、Volume 和 SQLite 中不存在平台共享服务凭据。
- [ ] Runtime Application 可以独立启动、恢复和提供 HTTP/SSE。
- [ ] Runtime 不直接调用 Guard、Usage、Secret、Console、Notification、Audit 和 Monitoring；Native Model 只调用可信 Gateway。
- [ ] Runtime Bootstrap、环境变量、挂载、Volume 和 SQLite 中不存在 Provider Secret、Credential Reference、Upstream、Pricing 和 Usage Token。
- [x] Runtime 不计算企业 Cost，不实现预算状态机。
- [ ] Gateway 冻结 Route/Connection/Pricing Revision，服务端使用 Secret，生成可信 Provider Usage，并通过 Settlement Outbox 可恢复结算。
- [ ] Model Route、Connection Revision、Pricing Revision 和 Provider Usage 形成完整 Invocation Evidence。
- [ ] External Agent 与 Native Model 使用独立路由、认证和 Usage Evidence 合同。
- [ ] Enterprise Policy 只能通过稳定 Runtime Port 影响执行。
- [ ] Node 不复制 Source Owner 业务规则。
- [ ] Console 只作为登录和模块壳，不拥有 Code 页面或 Code BFF。
- [ ] Identity、Code/Control、Model、Usage、Secret、Guard、Monitoring 前端、API 和业务 DTO 分别归自己的 Source Owner；Console 不包含这些业务页面或 BFF。
- [ ] 每个已实现管理功能都有实现前完成的 Feature Design Brief、至少两个联网调研来源、信息架构、主/异常/危险流程、低保真线框、桌面/窄屏方案和状态矩阵；不存在先编码后补设计文档的页面。
- [ ] 每个管理路由只有一个主工作面，没有从上到下堆叠管理区块、列表、详情和表单；所有新增使用可访问 Dialog，详情/常规编辑优先 Drawer，危险确认使用 AlertDialog，并通过键盘、Focus 恢复和三语言视觉验收。
- [ ] 所有前端模块都有签名/固定 Digest、CSP/Integrity、Required Capability 和 API Audience；篡改制品或 Descriptor 时稳定拒绝加载。
- [ ] 每个 Praxis 服务发布低基数 Metrics、完整同步/异步 Trace、脱敏 JSON Log 和强类型 Capacity/Queue/Dependency/SLO/Control Snapshot。
- [ ] `praxis-monitoring` 能从首页回答故障、容量/余量、耗尽/排空时间、告警根因/影响、Metrics→Trace→Logs 下钻和恢复收敛六个问题。
- [ ] Monitoring 的确定性诊断、告警、Runbook、受权 Owner Control、Audit 和 Firing/Resolved 恢复验证形成真实闭环；缺测保持 unknown/stale/not_configured。
- [ ] Prometheus、Alertmanager、Collector、Tempo、Loki、Grafana 或 Monitor 任一停机不阻塞业务；恢复后同一实例重新收敛且监控自身告警清除。
- [ ] 没有旧路径兼容、双写或迁移代码。
- [ ] 没有 `go.work`、vendor 或源码依赖。
- [ ] 所有持久化 Praxis 微服务的领域层和 Handler 均不依赖 SQL/ORM/Driver；SQLite、PostgreSQL、MySQL/TiDB 通过同一 Host Database/Dialect/Profile 合同装配，至少有 SQLite 全链路测试和 PostgreSQL/MySQL 方言、迁移、查询合同测试。

## 9. 实施纪律

- 先按 A1/A2 完成 Coding Core 与 Runtime，再按 A3 完成执行基础设施；Enterprise 生产入口必须等待 A4 的 ID0/SEC0/S0，随后完成 A5/A6，最后执行 A7/A8。
- 阶段 A 以完整纵向开发为目标，不在每个小任务后运行全量测试、容器验收、漏洞扫描或回写一轮测试证据；测试源码随实现完成，执行统一推迟到阶段 B。
- 所有服务在 A7 结束前必须完成对应 MON Provider/Metrics/Trace/Log；不能等进入阶段 B 后再补监控实现，但真实故障演练只在阶段 B 运行。
- 每个管理功能先完成 Product/UX Research、Feature Design Brief、线框、状态矩阵和 Design Review，再开始前端编码；必须联网查找该业务功能的当前最佳实践并记录取舍，禁止凭字段列表直接铺页面或先实现再补设计。
- `praxis-monitoring` 的产品目标以 `../domainry-plane/DOMAINRY_MONITORING_TODO.md` 为准；不得弱化成 Dashboard 集合、通用日志查询页或只展示 `/metrics` 的薄壳。
- 每个阶段只修改该阶段明确列出的职责边界。
- 发现需要修改 Agent Loop 时，必须先证明无法通过 Core/Runtime Port 表达。
- 不因为 Enterprise 服务暂时不可用而在 Coding Core 内增加假实现。
- 不用 No-op Token、伪造 Usage、占位分类模型或浏览器聚合数据冒充完成。
- 不创建历史兼容层；尚未上线，直接收敛到唯一正确实现。
- 不使用 worktree、新分支、`go.work`、vendor 或源码依赖。
- `domainry-*` 框架仓库不使用 Domainry Builder Skill 开发。
