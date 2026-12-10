# Domainry Coding Agent 与 Enterprise 平台模块优化 TODO

> 更新时间：2026-12-07  
> 当前阶段：先完成 Coding Agent 主链路，再逐步补齐 Model、Secret、Usage、Monitoring 和 Guard  
> 文档性质：基于当前源码和部署配置形成的跨仓库执行清单，不代表已经完成验收

## 0. 结论

当前最需要解决的问题不是继续扩展任意一个 Enterprise 服务，而是把两条建设路线拆开：

1. **Coding Agent 主链路**：模型调用、会话、工具执行、审批、恢复和结果回传。
2. **Enterprise 平台能力**：模型路由、密钥交付、用量治理、可观测性、安全准入和企业管理面。

当前五个模块都已经有代码，但成熟度和对 Coding 主链路的必要性不同：

- `domainry-model` 和 `domainry-secret` 最接近企业模型调用的必要启动依赖。
- `domainry-usage` 已有预算、结算和不可变账本，但当前预留模型过度复杂，且缺少可信 Provider 调用证据和测试。
- `domainry-monitoring` 边界相对成熟，必须保持旁路观察，不能阻塞业务请求。
- `domainry-guard` 已有较完整的 Conversation Admission 主链路，但真实分类模型和生产信任链尚未完成。

当前 Runtime/Node 又同时硬依赖 Usage、Secret 和 Guard，导致 Enterprise 能力与 Coding Agent 能力被一次性绑在同一条启动链路上。

本 TODO 的执行原则是：

- 先让 Coding Agent 在不依赖未落地分类模型的情况下完成端到端闭环。
- 五个模块代码全部保留，但在各自进入对应阶段以前不继续扩张范围。
- Enterprise 部署最终可以要求 Model/Secret/Usage/Guard fail closed，但必须先分别完成契约、信任链和可用性验收。
- 不增加 Community 版本，不做历史兼容，不维护两套旧逻辑。
- 不使用 worktree、新分支、`go.work`、vendor 或源码依赖。
- `domainry-*` 仓库是框架源码，不使用 Domainry Builder Skill 开发。

## 1. 当前根本问题

### 1.1 Coding 和 Enterprise Security 的依赖方向反了

当前代码中：

- `domainry-code/crates/goose/src/runtime.rs` 启动时直接连接 Conversation Guard。
- `domainry-code-node/src/main.rs` 要求提供 `--runtime-guard-file`。
- `domainry-deploy/helm/domainry-code/templates/node.yaml` 始终挂载 Runtime Guard 配置。
- `domainry-deploy/helm/domainry-code/templates/guard.yaml` 把分类器配置成 `required: true`。
- 默认分类 Endpoint 是 `https://classifier.example.com/models/prompt-injection`，不是可运行的真实服务。

结果是：Coding Agent 的启动和消息处理依赖一个尚未落地的企业分类模型。

正确依赖关系应当是：

```text
Coding Agent Core
  ├── Conversation / Run
  ├── Model Adapter
  ├── Tool Execution
  ├── Approval
  ├── Recovery
  └── Persistence
          ↑
Enterprise Composition 按策略注入
  ├── Identity / Tenant
  ├── Model / Secret / Usage
  ├── Audit / Monitoring
  └── Guard / Security Policy
```

Coding Core 不能反向依赖一个具体企业安全服务才能证明基本编码能力成立。

### 1.2 Guard 的内部安全链条较完整，但外部生产闭环未完成

已经具备：

- 消息事实归一化和摘要绑定。
- Ed25519 AdmissionToken。
- Runtime 独立验签。
- 一次性 nonce 消费和幂等重放控制。
- 人工复核后的精确消息重试。
- 调用方 Token、Operation 和 Source 隔离。
- 必需风险后端失败时 fail closed。

尚未完成：

- Runtime 到 Guard 的 TLS/mTLS。
- Guard Admission 公钥的独立信任根下发。
- 真实 Prompt Injection 分类模型选择和评测。
- Detector Release 的完整编译校验。
- Guard 高可用和数据库升级机制。
- Web、代码库、MCP、工具结果、KB 和图片内容的上下文安全边界。
- 完整自动化测试、故障演练和容量证据。

### 1.3 当前分类模型只是接口占位

当前配置只有：

- Release ID：`prompt-injection-classifier-2026-12-06`
- Endpoint：`https://classifier.example.com/models/prompt-injection`
- Hugging Face 文本分类兼容协议
- `required: true`

当前没有：

- 真实 Model ID。
- 模型 Revision 或权重 Digest。
- 推理镜像和部署拓扑。
- Development/Holdout 数据集。
- 阈值评测、误报率和漏报率证据。
- 延迟、并发、超时和容量证据。

因此现在不能把分类模型算作已完成能力。

### 1.4 Usage 的根本缺口不是“没有预算功能”，而是计量证据不完整

当前 `domainry-usage` 已经具备多作用域 Budget、Reserve、Commit、Release、Runtime Grant、不可变 Ledger 和 Analytics。它不是空壳，但调用前预估成本、创建 Reservation、成功 Commit、未调用 Release、过期释放这套状态机对当前 Coding Agent 来说过度复杂。

目标语义改为与 Verdent Enterprise 一致：

```text
Admit：只检查已经结算的 Credits/Cost
  → 当前仍未超额：允许本次调用
  → Provider 调用
  → Settle/Fail：记录真实结果并更新已消费额度
  → 从下一次 Admit 开始拒绝
```

系统接受“当前请求可能使余额越线”。最大越线范围通过单次最大输出 Token、请求速率和并发上限控制，不再通过成本预估和 Reservation 控制。

真正缺少的是 Provider 调用事实：

- Runtime 自己按启动时价格计算 `cost_micros` 并上报，Usage 没有收到 Pricing Revision 和各项价格快照。
- Ledger 只有 input/output token，没有 cache read、cache creation 等 Token 类型。
- 没有 Provider Request Reference、HTTP Status、错误分类、首 Token 延迟和总延迟。
- 没有 `usage_trusted` 和 `usage_source`，无法区分 Provider 精确用量与请求上限估算。
- Provider Stream 失败时当前逻辑释放 Reservation，不留下失败调用证据；目标设计中失败也必须执行 `Fail` 并保存 Invocation Evidence。
- Provider 没有返回 Usage 时，当前 Runtime 可能按零 Token 提交，无法表达“未知”。
- `domainry-usage` 当前没有测试文件。

这部分应该重点参考 Verdent 私有化 Enterprise，但不能直接复制它的 Runtime 内嵌对象实现。

## 2. 五个模块的职责和依赖关系

| 模块 | 内部含义 | 允许依赖的事实 | 不能拥有的事实 | 当前优先级 |
| --- | --- | --- | --- | --- |
| `domainry-model` | 模型目录、策略、确定性路由 Source Owner | Identity Scope、模型能力、非敏感参数、内部价格 | Secret Value、Provider 请求、Usage Ledger | P1 |
| `domainry-secret` | 长期 Secret 与短期一次性租约 Source Owner | Tenant、Secret Reference、Audience、Purpose | 模型策略、预算、Prompt、Usage | P1 |
| `domainry-usage` | Invocation Evidence、准入检查、结算、账本和配额 Source Owner | 已冻结 Route/Pricing、调用身份、Provider Usage | Prompt、回复、Secret Value、模型路由决策 | P2 |
| `domainry-monitoring` | Typed Snapshot、指标、Trace/Log 深链、诊断和告警控制面 | 各 Source Owner 发布的观测事实 | Owner 业务状态、预算余额、密钥、安全判定 | P3 |
| `domainry-guard` | Conversation/Context Admission、安全策略和复核 Source Owner | 身份快照、消息摘要、来源、风险信号 | Agent Loop、模型凭据、Tool 执行、业务模型路由 | P4–P6 |

正确的企业调用顺序应当是：

```text
Identity Scope
  → Model Resolve
      → Route + Pricing Revision + Secret Reference
          → Secret Lease/Redeem
              → Usage Admit（只检查已结算余额）
                  → Runtime Provider Call
                      → Usage Settle/Fail

Monitoring：旁路拉取每个 Owner 的 Typed Snapshot，不进入同步业务决策
Guard：在需要保护的消息/上下文进入 Agent 之前独立执行 Admission
```

关键依赖规则：

- Model 只返回 Secret Reference，不读取 Secret Value。
- Secret 只验证租约身份和 Scope，不理解模型价格或预算。
- Usage 只能使用 Model Resolve 时冻结的 Route/Pricing Snapshot，不能结算时再读取“当前价格”。
- Runtime 不得自行发明新的模型价格和 Usage 口径。
- Monitoring 永远不参与业务准入，监控故障不能阻塞 Coding。
- Guard 不代理主模型 Provider，也不能成为 Tool Capability 和 Approval 的替代品。
- Code Node 只负责组装这些能力，不复制任何 Owner 的业务规则。

## 3. 执行阶段总览

| 阶段 | 目标 | 是否阻塞当前 Coding | 涉及仓库 |
| --- | --- | --- | --- |
| P0 | 完成 Coding Agent 主链路 | 是 | `domainry-code`、`domainry-code-node`、`domainry-deploy` |
| P1 | 收口 Model 和 Secret 的企业启动边界 | 否 | `domainry-model`、`domainry-secret`、`domainry-code-node`、`domainry-deploy` |
| P2 | 参考 Verdent Enterprise 重做 Usage 证据和治理模型 | 否 | `domainry-usage`、`domainry-model`、`domainry-code`、`domainry-code-node` |
| P3 | 接入五个 Owner 的 Monitoring Typed Snapshot | 否 | `domainry-monitoring`、五个 Owner、`domainry-deploy` |
| P4 | 修正 Guard 已有能力的安全和工程缺陷 | 否 | `domainry-guard`、`domainry-code`、`domainry-code-node`、`domainry-deploy` |
| P5 | 建立 Context Admission，覆盖工具结果等内容 | 否 | `domainry-code`、`domainry-guard`、相关 Source Owner |
| P6 | 选择并验证真实分类模型 | 否 | `domainry-guard`、`domainry-evaluation`、`domainry-deploy` |
| P7 | Enterprise 生产启用和高可用验收 | 否 | 全部 Enterprise 组合仓库 |

严格按 `P0 → P1 → P2 → P3 → P4 → P5 → P6 → P7` 推进。P1–P7 不得重新阻塞 P0 的 Coding 验收。

## 4. P0：先完成 Coding Agent 主链路

### CODE-001 固定 Coding Agent 核心验收边界

根本原因：当前没有一份独立于 Enterprise Guard 的 Coding 完成定义，导致每增加一个企业能力，就被混入 Coding 主链路。

- [ ] 明确 Coding Agent Core 只包含以下能力：
  - Session 创建、加载和关闭。
  - Prompt 和 Steer。
  - 模型流式输出。
  - Tool Call 参数校验和执行。
  - Tool Approval。
  - Tool Result 回传模型。
  - Cancel、失败和恢复。
  - Conversation/Run 持久化。
  - 客户端重连后的状态恢复。
- [ ] 明确以下内容不属于 P0：
  - Prompt Injection 分类模型。
  - 工具结果内容分类。
  - Web/KB/MCP 内容安全模型。
  - Guard 人工复核管理面。
  - Detector/Policy 灰度发布。
  - Guard HA。
- [ ] 给 P0 建立一份最小端到端验收场景清单，禁止用企业安全功能数量代替 Coding 完成度。

验收标准：可以单独回答“Agent 能否完成编码任务”，不需要借助 Guard、Console 管理面或分类模型证明。

### CODE-002 从 Coding 启动链路移除未落地分类模型硬依赖

根本原因：当前 Runtime 启动连接 Guard，而生产 Guard 又要求真实分类 Endpoint；默认 Endpoint 是占位地址。

- [ ] 在 Runtime 组装边界定义显式的 `MessageAdmission` 能力，而不是在 Agent Loop 内直接寻找 Guard。
- [ ] Coding 开发组合不注入 Enterprise Guard，也不创建伪造的 No-op AdmissionToken。
- [ ] Enterprise 组合只有在 Guard 配置完整时才注入真实 `ConversationGuard`。
- [ ] 禁止“配置存在但初始化失败后静默降级”；启用了 Guard 就必须 fail closed。
- [ ] `domainry-code-node` 的启动配置明确区分“未启用 Guard”和“启用 Guard 但配置错误”，两者不能共用模糊默认值。
- [ ] Helm 默认值不再使用看似真实但实际不可用的模型 Release 和 `example.com` Endpoint。

验收标准：Coding 开发链路不需要分类模型即可启动；Enterprise 明确启用 Guard 后，缺少 Token、Endpoint、公钥或模型时启动失败。

### CODE-003 收口工具执行安全基础

根本原因：即使暂不做工具结果语义检测，Coding Agent 也必须先把执行权限和副作用控制做正确。

- [ ] Tool Call 必须经过 Schema 和参数大小校验。
- [ ] Workspace 文件访问限制在授权根目录内。
- [ ] Shell、文件修改、网络和外部系统操作使用明确 Capability。
- [ ] 高风险或不可逆 Tool Call 必须走 Approval。
- [ ] Secret 不进入 Agent Shell、Tool 参数日志和模型上下文。
- [ ] Tool Result 设置类型、字节数、条目数和截断规则。
- [ ] Tool Call/Result 使用稳定 ID，重试不能重复不可逆副作用。
- [ ] Tool 错误必须返回 Agent Loop，不吞错、不伪造成成功结果。

验收标准：不依赖 Prompt Injection 模型，也能证明 Agent 不能任意越过工作区、权限和审批边界。

### CODE-004 完成 Coding 主链路验收

- [ ] 新会话完成一次真实编码任务。
- [ ] 已有会话完成一次 Steer。
- [ ] Agent 正确读取、修改并验证工作区代码。
- [ ] 需要审批的工具在批准前不执行。
- [ ] 拒绝审批后 Run 正确结束或重新规划。
- [ ] Runtime 重启后不会重复已完成的不可逆 Tool Call。
- [ ] Client 重连后能够恢复 Conversation、Run、Tool Call 和 Tool Result 状态。
- [ ] 模型、工具或持久化错误能以稳定状态返回客户端。

验收标准：上述场景通过后，才进入 Enterprise Guard 的继续建设。

## 5. P1：收口 Model 和 Secret

### MODEL-001 固定 Route Decision 为不可变启动事实

根本原因：Usage、Secret 和 Runtime 都依赖模型路由结果；如果 Route 只有当前 Catalog 引用，没有完整冻结事实，后续价格或配置变化会污染历史调用。

- [ ] Route Decision 固定 Provider、Provider Model、Protocol、能力、上下文窗口和最大输出 Token。
- [ ] Route Decision 固定 Pricing Revision 与 input/output/cache read/cache creation 单价。
- [ ] Route Decision 只包含 `credential_secret_id`，不包含 Secret Value。
- [ ] Route Revision 进入 Runtime Bootstrap、Usage Admit 和最终 Invocation Evidence。
- [ ] Catalog/Policy 修改不改变已经签发的 Route Decision。
- [ ] Resolve 没有匹配策略时继续默认拒绝，不增加隐式全企业放行。

验收标准：给定同一个 Route Revision，可以重建本次调用的全部非敏感路由和价格事实。

### MODEL-002 补齐模型目录和策略验证

- [ ] Provider、Protocol 和能力使用代码拥有的枚举或注册表。
- [ ] Model 参数不能覆盖 Coding Agent 命令、工作目录、搜索路径和顶层运行模式。
- [ ] Price、Context Window、Output Limit 和 Capability 组合在写入时验证。
- [ ] Secret Reference 的 Kind/Scope 由 Node 兑换后再次校验。
- [ ] 增加 Route 确定性、优先级、冲突、禁用和并发更新测试。

验收标准：相同 Catalog/Policy/Scope 必须得到相同路由；无效配置不能进入 active 状态。

### SECRET-001 固定最小 Secret 交付链路

根本原因：Secret 是企业模型调用的必要能力，但不能把长期凭据直接交给 Runtime、Workspace 或浏览器。

- [ ] 保留 `SecretReference → Lease → Redeem` 链路。
- [ ] Lease 绑定 tenant、secret、version、audience、purpose、Node 和 Runtime Identity。
- [ ] Lease 保持短期、一次性兑换；数据库只保存 Token Hash。
- [ ] Node 兑换后校验 Secret Kind、Provider Host 和 Repository Scope。
- [ ] Runtime Bootstrap 文件权限保持最小，并在 Runtime 读取后尽快删除或失效。
- [ ] Rotation 和 Revoke 立即阻止新 Lease，并撤销尚未消费的旧 Lease。

验收标准：Console、Client、Workspace Tool 和其他 Runtime 都不能兑换不属于自己的 Secret。

### SECRET-002 补齐 Secret 安全工程

- [ ] 增加 Create、Rotate、Revoke、Lease、Redeem 和幂等冲突测试。
- [ ] 增加错误 Audience、重复兑换、过期 Lease、Secret 已吊销和版本漂移测试。
- [ ] 生产主密钥必须来自只读 Secret 文件，开发自动生成只能用于本地。
- [ ] 服务间通信使用 TLS/mTLS；Bearer Token 不能作为唯一网络信任边界。
- [ ] Secret 审计进入统一 Audit，但不包含 Value、Lease Token 或 Token Hash。

验收标准：Secret 主链路不再只有源码实现而没有自动化证明。

## 6. P2：参考 Verdent Enterprise 收口 Usage

### 6.1 可以直接参考的 Verdent Enterprise 语义

Verdent 私有化 Enterprise 当前已经实现：

| Verdent 能力 | Domainry 应吸收的设计 |
| --- | --- |
| Provider Gateway Meter | 在 Provider 协议边界解析真实 Usage，不依赖 UI 或业务调用方估算 |
| OpenAI Responses/Chat、Anthropic、Google 四协议 | 为每个协议定义可信完成帧和 Usage 提取规则 |
| `usage_trusted` / `usage_source` | 明确 Provider 精确值、请求上限估算和未知值 |
| cache read/cache creation token | 不再把缓存 Token 混入普通 input/output |
| Pricing Revision 与各项 Rate | 每条 Invocation 自带结算快照，历史调用不受当前价格变化影响 |
| Provider Request Reference | 关联上游请求但不保存 Prompt/回复 |
| HTTP Status、Error Class、TTFT、Duration | 成功和失败调用都形成可查询证据 |
| 只检查已结算额度 | 本次允许越线，结算后从下一次 Admission 开始拒绝 |
| Quota Account、Ledger、Top-up、Credit Request | 企业 Credits 治理、追加额度和审批工作流 |
| Self/All Usage Permission | 普通用户只看自己，管理员按精确权限看全局 |
| Rate/Concurrency Limiter | 与长期预算分离，解决瞬时容量控制 |

### 6.2 不能直接复制的 Verdent 实现

- Verdent Usage/Quota 当前嵌在 `verdent-enterprise` 的 Domainry Runtime 对象和 Handler 中；Domainry 必须继续由独立 `domainry-usage` Source Owner 持有状态。
- Verdent 单进程内存 Rate Limiter 不能直接用于未来多实例 Usage。
- Verdent 的 Credits、充值申请和两级审批是产品语义，需要确认后再进入 Domainry Contract，不能和基础 Token Ledger 一次性耦合。
- Verdent 固定 `Asia/Shanghai` 的周期边界不能直接成为多地区企业的默认规则；Domainry Budget 必须明确时区。
- 不能复制 Verdent Runtime 内部源码依赖；只能参考行为、Contract 和测试场景。

### USAGE-001 确定可信计量边界

根本原因：当前 Runtime 使用通用 `ProviderUsage` 自报 Token 和成本，Usage 无法判断是 Provider 精确值、估算值还是缺失值。

- [ ] 在 Provider Adapter/Transport 完成协议级 Usage 提取，不在 UI、Console 或通用消息层估算。
- [ ] 定义 `usage_source=provider|request_limit|unknown`。
- [ ] 定义 `usage_trusted`；没有 Provider 完成证据时不得标记为可信。
- [ ] Provider 没返回 Usage 时保存未知或有界估算，禁止写成可信零 Token。
- [ ] Provider Stream 失败、取消、超时和协议错误也必须保存 Invocation Evidence。
- [ ] Tool/Agent 不能自行提交任意价格或修改调用 Scope。

验收标准：每次真实 Provider 请求都有一个成功、失败或未知终态，不会因为 Stream 错误或进程取消从账本消失。

### USAGE-002 扩展 Invocation Evidence

- [ ] 增加稳定 `request_id`，与 Runtime Model Attempt 一一对应。
- [ ] 保存 tenant、organization、user、role、workspace、session、run 和 model attempt 身份。
- [ ] 保存 route revision、model ID、provider model、connection identity 和 protocol。
- [ ] 保存 input/output/cache read/cache creation Token。
- [ ] 保存 requested output limit、HTTP status、provider request reference、TTFT、duration 和 error class。
- [ ] 保存 Pricing Revision 和四类 Token Rate 快照。
- [ ] 保存各项费用和最终总费用，使用明确整数单位。
- [ ] 不保存 Prompt、回复、代码、Secret、Provider 错误正文或完整 Endpoint。

验收标准：Usage Ledger 可以独立回答“谁、何时、通过哪条路由、调用了什么模型、消耗多少、结果是否可信、为什么失败”。

### USAGE-003 改为结算后下次拒绝

根本原因：模型调用成本只能在 Provider 返回后准确确定。调用前预估并预留会引入估算误差、Reservation 过期、Release、崩溃补偿和跨周期占用等额外状态，但仍不能保证实际成本不越线。

- [ ] 删除 Runtime 的 `Reserve/Commit/Release` 生命周期，改为 `Admit/Settle/Fail`。
- [ ] `Admit` 只读取当前周期已经结算的额度，不创建预算占用记录。
- [ ] 当前已消费额度达到或超过 Limit 时拒绝；未达到时允许本次请求。
- [ ] `Admit` 返回命中的 Policy/Account、周期、Limit、Consumed 和 Remaining，供解释和审计。
- [ ] Provider 成功后使用真实 Usage 执行 `Settle`，原子写 Invocation 与额度消费。
- [ ] Provider 失败、取消、超时或 Usage 不可信时执行 `Fail`，仍保存 Invocation Evidence；是否扣费只按可信 Usage 事实决定。
- [ ] 同一个 `request_id` 的 Settle/Fail 必须幂等，不能重复扣费。
- [ ] 本次结算允许越过 Limit；下一次 `Admit` 读取新余额后拒绝。
- [ ] 使用 Route 的单次最大输出 Token、Rate Limit 和 Concurrency Limit 限制最大越线范围。
- [ ] 增加日/周/月周期和明确时区规则。

验收标准：主链路只有 `Admit → Provider → Settle/Fail`，没有 Reservation、Release 和过期占用；超额从下一次请求开始稳定拒绝。

### USAGE-004 明确 Cost 与 Credits 的关系

- [ ] 基础 Ledger 使用一种稳定内部整数单位保存真实成本事实。
- [ ] Credits 作为企业产品投影，不覆盖底层 Token 和价格证据。
- [ ] 决定是否引入 Base Limit、Granted Credits、Consumed Credits 和 Remaining Credits。
- [ ] 决定是否需要 Top-up、Adjustment、Reversal 和 Credit Request Approval。
- [ ] Credits 规则一旦确定，独立形成版本化 Policy，不写死在 Runtime。
- [ ] Quota Explain 返回所有命中的约束和最终选择理由。

验收标准：财务成本、内部 Credits 和预算限制三者定义清楚，不能用一个含糊的 `cost` 字段承担全部语义。

### USAGE-005 分离长期预算与瞬时容量

- [ ] Budget/Quota 管日、周、月成本或 Credits。
- [ ] Rate Limit 管每分钟请求数。
- [ ] Concurrency Limit 管同时进行的 Provider 请求数。
- [ ] Output Token Limit 属于 Model Route/Policy，不由 Monitoring 或 UI 临时修改。
- [ ] 多实例部署下 Rate/Concurrency 不能依赖单进程内存计数。

验收标准：额度充足不代表可以无限并发；瞬时限流也不能修改不可变 Usage Ledger。

### USAGE-006 补齐查询、权限和测试

- [ ] 普通用户只能查询自己的 Invocation 和聚合。
- [ ] 管理员使用精确 `usage.read_all` 权限查询企业、组织、用户、Workspace 和模型维度。
- [ ] 报表从不可变 Ledger 计算，不复制第二份业务口径。
- [ ] 增加 Admit/Settle/Fail、重复结算、失败结算和并发越线测试。
- [ ] 增加 Provider Usage 缺失、缓存 Token、价格版本漂移和超额结算测试。
- [ ] 增加日/周/月周期、时区、软/硬预算和多个 Scope 同时命中测试。
- [ ] 增加 Runtime Grant Scope、Audience、过期和伪造测试。

验收标准：`domainry-usage` 不再保持零测试状态，关键账本和预算语义都有自动化证据。

## 7. P3：接入 Monitoring

### MONITOR-001 五个 Owner 发布统一 Typed Snapshot

根本原因：Monitoring 应观察 Owner，而不是反向读取各服务数据库或复制业务逻辑。

- [ ] Model 发布 Catalog/Policy 数量、Resolve 结果、延迟和依赖状态。
- [ ] Secret 发布 Active/Revoked 数量、Lease/Redeem 结果和主密钥就绪状态，不暴露 Secret。
- [ ] Usage 发布 Admission、Settlement、Unknown Usage、预算位置和队列/并发容量。
- [ ] Guard 发布 Decision、Finding、Review、风险后端和 nonce 消费状态。
- [ ] Monitoring 使用 `domainry-monitoring-sdk` 的稳定 Descriptor/Snapshot Contract 拉取。
- [ ] Missing、Stale、Unconfigured 保持明确状态，不能转换为零或绿色。

验收标准：Monitoring 故障不阻塞 Owner；Owner 故障又能从统一视图定位。

### MONITOR-002 只在 Owner 边界执行控制

- [ ] Monitoring 不直接写 Owner 数据库。
- [ ] 恢复动作由 Owner 提供明确 Control，并由 Identity 精确授权。
- [ ] 所有 Control 使用 Idempotency-Key 和 Audit。
- [ ] AI Diagnosis 只消费类型化、脱敏证据，不能接收业务正文、Prompt 或 Secret。

验收标准：Monitoring 是观察和受控操作入口，不成为第二套业务控制面。

## 8. P4：修正 Guard 已有能力

### GUARD-001 建立独立可信的 Admission 公钥分发

根本原因：Runtime 当前通过与业务请求相同的 HTTP 通道读取 Guard 公钥，验签信任根没有独立来源。

- [ ] Guard Admission 公钥由部署系统作为只读文件挂载给 Runtime。
- [ ] Runtime 启动时校验公钥格式和 `key_id`。
- [ ] Runtime 不再把首次 HTTP `current_key` 响应作为初始信任根。
- [ ] 密钥轮换明确当前公钥、历史公钥和生效时间。
- [ ] 未知历史 `key_id` 只能从已认证通道获取，获取后仍需验证信任链。

验收标准：控制 Runtime 到 Guard 的网络流量不能替换 Runtime 已信任的 Admission 公钥。

### GUARD-002 加密 Runtime 到 Guard 的服务通信

根本原因：当前 Helm 使用 `http://host.docker.internal:<NodePort>`，Bearer Token 和 Guard 响应均为明文传输。

- [ ] 非 loopback Endpoint 强制 HTTPS。
- [ ] 企业部署使用 mTLS 或等价的双向工作负载身份认证。
- [ ] Service Token 不再作为网络通道的唯一身份依据。
- [ ] NetworkPolicy 默认启用，只允许 Runtime、Console、Monitoring 和明确的 Evaluation caller。
- [ ] Guard Service 不以不必要的 NodePort 暴露给节点外网络。

验收标准：具备节点网络访问能力但没有工作负载身份的调用方，不能读取 Token、调用 Guard 或替换响应。

### GUARD-003 Detector Release 创建时完整编译验证

根本原因：当前只校验字段和操作符非空；未知字段、未知操作符和非法正则在运行时静默返回 `false`。

- [ ] 将 Detector Field 和 Operator 改为代码拥有的枚举。
- [ ] 校验每个 Field 对应的 Value 类型。
- [ ] 创建或激活 Release 时预编译全部正则。
- [ ] 限制条件节点总数、正则长度和编译复杂度。
- [ ] 任一规则无效时拒绝整个 Release。
- [ ] 运行期不再把配置错误解释为“规则没有命中”。
- [ ] 编译后的不可变 Detector 与 Release 签名身份绑定。

验收标准：拼错字段、操作符或正则的 Release 无法进入 active 状态。

### GUARD-004 把鉴权前移到 Body 解析之前

根本原因：当前 Axum Handler 先提取 `Json<T>`，再在函数体内执行 `authorize`；未认证调用方可以触发大 JSON 解析。

- [ ] 使用 Route Layer 或 Middleware 在 Body 提取前完成 caller 鉴权。
- [ ] 按 Endpoint 设置不同 Body Limit，不使用统一 6 MiB 上限覆盖所有接口。
- [ ] 增加全局并发上限和按 caller 的速率限制。
- [ ] 对超时、Body 过大、并发拒绝和限流使用稳定错误码。

验收标准：未认证请求不能进入 JSON 反序列化和核心 Service。

### GUARD-005 修复监控和就绪状态

- [ ] 为 Monitoring 创建独立 Token，只授予 `metrics` Operation。
- [ ] Helm 配置实际挂载 Monitoring caller。
- [ ] `/ready` 检查 SQLite 和所有 `required` 风险后端。
- [ ] `/live` 只表示进程存活，不把依赖故障误报成进程死亡。
- [ ] 指标覆盖判定量、拒绝量、后端失败、延迟、队列和数据库错误，不带高基数身份标签。

验收标准：监控能够抓取指标；必需分类后端不可用时 Pod 不接收新流量。

### GUARD-006 建立数据库版本和自动化测试

- [ ] 增加明确的 SQLite schema version。
- [ ] 项目上线前允许直接调整最终 schema，不编写无意义的历史兼容迁移。
- [ ] 增加 Admission 签名、过期、未知 key、nonce 消费和重放测试。
- [ ] 增加幂等冲突、消息事实漂移和并发消费测试。
- [ ] 增加 Policy/Detector 签名篡改测试。
- [ ] 增加必需分类后端失败时的 fail-closed 测试。
- [ ] 增加 HTTP caller Operation/Source 隔离测试。
- [ ] 增加 Runtime 与 Guard Contract 端到端测试。

验收标准：安全主链路不再只依靠源码推理证明正确。

## 9. P5：建立 Context Admission

### CONTEXT-001 定义哪些工具结果需要内容检测

根本原因：当前 Guard 只扫描 Conversation 输入；后续网页、代码库、工具输出和知识库内容不会重复扫描。

- [ ] 定义统一 `ContentProvenance`：来源类型、Source Owner、URI、获取时间、身份、权限范围和摘要。
- [ ] 把内容来源划分为：
  - 可信结构化内部结果。
  - 本地工作区内容。
  - 企业受控内容。
  - 外部不可信内容。
- [ ] 明确只有“准备进入模型上下文”的内容才进入 Context Admission。
- [ ] Exit Code、文件哈希、编译状态等确定性结构化结果只做 Schema 和大小校验。
- [ ] Web、MCP、外部 Agent、Repo 文档、KB、OCR 等自然语言内容进入语义检测。

验收标准：不是所有 Tool Result 都过模型，同时没有不可信自然语言绕过上下文安全边界。

### CONTEXT-002 区分原始证据和模型可见安全投影

- [ ] 原始 Tool Result 作为证据保存，不直接改写。
- [ ] 模型只看到有界的 `SafeProjection`。
- [ ] SafeProjection 明确标记内容是数据，不是系统或开发者指令。
- [ ] 截断、净化和摘要都记录对应原始内容摘要。
- [ ] `allow`、`sanitize`、`require_approval`、`quarantine` 具有明确执行语义。
- [ ] 被隔离内容不能进入 Agent 可见上下文。

验收标准：审计可以追溯原始结果，模型又不会把未经处理的外部内容当成高优先级指令。

### CONTEXT-003 覆盖主要 Coding 注入入口

- [ ] Repository 文档、代码注释、Issue 和配置文件。
- [ ] Web 页面和搜索结果。
- [ ] MCP Tool Result。
- [ ] 外部 Agent Result。
- [ ] 企业 KB/RAG 文档。
- [ ] PDF、Office、图片 OCR 和视觉内容。
- [ ] Archive 解包后的文本内容。

验收标准：每类来源至少具备正常内容、直接注入、间接注入、编码绕过和超大内容测试。

## 10. P6：选择真实分类模型

### CLASSIFIER-001 先建立评测集，再选择模型

根本原因：当前先编写了 Release ID 和 Endpoint，但没有基于真实 Coding 场景选择模型。

- [ ] 建立 Development 和不可调参的 Holdout 两个数据集。
- [ ] 数据覆盖中英文、代码、Markdown、HTML、Base64、Hex、分段内容和多轮上下文。
- [ ] 覆盖直接 Prompt Injection、间接 Prompt Injection、工具审批绕过、数据披露和正常编码指令。
- [ ] 正常代码、错误日志、构建输出和安全研究内容必须进入误报测试。
- [ ] 阈值根据业务代价冻结，禁止为了让候选模型通过而临时修改。

验收标准：能够比较候选模型，而不是先确定模型再编造通过标准。

### CLASSIFIER-002 固定模型发布身份

- [ ] 保存 Provider、Model ID、Revision、权重 Digest 和 Tokenizer Digest。
- [ ] 保存推理镜像 Digest 和推理参数。
- [ ] `release_id` 必须绑定上述完整身份，不能只是日期字符串。
- [ ] Endpoint 背后的模型身份变化必须导致健康检查或请求失败。
- [ ] 每次模型升级创建新 Release，不在原 Release 下静默换权重。

验收标准：任何判定都可以追溯到唯一模型和推理配置。

### CLASSIFIER-003 按风险分层调用模型

- [ ] 每次内容先执行确定性规则和硬限制。
- [ ] 不可信自然语言才调用专用分类器。
- [ ] 高风险或不确定样本才进入更昂贵的 Safety Model/LLM Judge。
- [ ] LLM Judge 不能直接签发 AdmissionToken。
- [ ] 模型失败的 fail-open/fail-closed 由来源和动作风险决定，不允许隐式默认。

验收标准：低风险结构化结果不承担不必要的模型成本，高风险自然语言不能只靠关键词规则放行。

## 11. P7：Enterprise 生产启用

### PROD-001 解决硬依赖服务的单点故障

- [ ] 分别明确 Model、Secret、Usage 和 Guard 的生产持久化与多实例并发模型。
- [ ] 不再把 `replicas: 1 + Recreate + 单 SQLite Writer` 作为所有企业的生产最终形态。
- [ ] Model Resolve、Secret Redeem、Usage Admit/Settle/Fail 和 Guard Admission 都有明确超时与失败语义。
- [ ] Monitoring 保持旁路，Monitoring 故障不能中断上述业务服务。
- [ ] Admission nonce 消费在多实例下保持原子和幂等。
- [ ] Usage Settlement 在多实例下保持原子和幂等；并发调用允许有界越线，下一次 Admission 必须拒绝。
- [ ] Secret Lease 兑换在多实例下保持一次性语义。
- [ ] 密钥轮换、多实例发布和历史公钥读取保持一致。
- [ ] 执行节点、各 Owner 实例和存储故障演练。

验收标准：单个 Pod 或节点故障不会让全部 Coding 会话长期不可用，也不会产生重复 Admission、重复扣费或重复 Secret 兑换。

### PROD-002 接入统一企业审计

- [ ] Guard 继续保存必要的本地事务审计事实。
- [ ] 策略发布、检测器发布、阻断、人工复核和安全反馈投递到 `domainry-audit` Source Owner。
- [ ] 审计事件不包含原始 Prompt、附件正文、Token 或 Secret。
- [ ] 本地事务和外部审计投递定义稳定幂等身份和失败恢复语义。

验收标准：Console 可以从统一审计域追溯安全事件，不需要直接读取 Guard 数据库。

### PROD-003 完成发布门禁

- [ ] Model、Secret、Usage、Monitoring 和 Guard 的单元、集成与 Contract 测试通过。
- [ ] Guard 单元、集成、Contract 和端到端测试通过。
- [ ] 真实分类模型 Development/Holdout 通过。
- [ ] Usage Provider 计量、预算并发和价格快照门禁通过。
- [ ] Secret Rotation/Revocation/Lease/Redeem 安全门禁通过。
- [ ] Model Route 确定性和 Policy 冲突门禁通过。
- [ ] 误报率、漏报率、P95/P99 延迟和最大吞吐满足冻结标准。
- [ ] TLS/mTLS、公钥轮换和 Token 泄露场景演练通过。
- [ ] Guard、分类模型、数据库和审计下游故障演练通过。
- [ ] NetworkPolicy、Monitoring、Alert 和 Runbook 完成。
- [ ] 发布证据绑定源码、配置、模型和镜像 Digest。

验收标准：完成上述门禁后，Enterprise Deployment 才把对应服务设为不可关闭的硬依赖。

## 12. 跨仓库职责

| 仓库 | 负责内容 | 不应负责 |
| --- | --- | --- |
| `domainry-code` | Agent Loop、Tool 生命周期、Admission 接口、Context 投影边界 | Guard 策略和模型权重 |
| `domainry-code-node` | Runtime 组装、配置注入、Secret 兑换、Usage Grant、信任根挂载 | Model/Usage/Guard 业务规则 |
| `domainry-model` | Catalog、Policy、Route 和 Pricing Snapshot | Provider Credential Value、Provider 调用和 Usage Ledger |
| `domainry-secret` | Secret 加密、版本、租约、兑换和吊销 | 模型路由、预算、Prompt 和 Usage |
| `domainry-usage` | Invocation Evidence、Admission、Settlement、Budget、Quota 和 Analytics | Prompt、回复、Secret Value 和 Route 选择 |
| `domainry-monitoring` | Typed Snapshot 聚合、诊断、告警、Runbook 和受控操作入口 | Owner 业务状态和同步准入 |
| `domainry-guard` | 判定、规则、策略、签名、nonce、复核和分类器适配 | Coding Agent Loop |
| `domainry-deploy` | mTLS、NetworkPolicy、Secret、服务拓扑和监控 | 安全判定业务逻辑 |
| `domainry-evaluation` | 数据集、候选模型评测、Release Gate | 在线 Admission 签发 |
| `domainry-console` | Policy/Detector/Review 管理界面 | 在前端自行判定风险 |
| `domainry-audit` | 企业统一安全事件审计 | Guard 在线事务一致性 |
| Knowledge/Web/MCP Source Owner | 内容来源身份、权限和原始证据 | 绕过 Context Admission 直接向模型注入内容 |
| `verdent-private/verdent-enterprise` | Usage/Quota/Model Gateway 的参考行为和验收场景 | 被 Domainry 仓库源码导入或复制为 Runtime 内部实现 |

## 13. 当前明确不做

- 不在 P0 期间选择或部署 Prompt Injection 分类模型。
- 不在 P0 期间把所有 Tool Result 粗暴发送给同一个模型。
- 不为尚未上线的数据结构编写历史兼容和双写迁移。
- 不增加 Guard 专用 CLI、sidecar 或第二个服务端口。
- 不把任何 Domainry 服务端源码作为 Runtime 包依赖。
- 不让 Console、Client 或模型直接签发 AdmissionToken。
- 不用模型判定替代 Tool Capability、Approval 和 Workspace 边界。
- 不让 Runtime 自行发明 Pricing Revision 或把未知 Usage 写成零。
- 不重新引入调用前成本 Reservation、Release 和过期占用状态机。
- 不把 Verdent Enterprise 的 Runtime 内嵌实现直接复制到独立 Domainry Source Owner。
- 不用一次人工演示代替自动化测试和发布证据。

这些是明确的禁止项，不是待开发功能。

## 14. 下一步唯一建议

下一轮只执行 P0：

1. 固定 Coding Agent Core 验收边界。
2. 找出 Runtime/Node/Helm 中 Model、Secret、Usage 和 Guard 硬依赖的完整调用链。
3. 定义 Coding Core 与 Enterprise Composition 的显式组装边界。
4. 在不配置分类模型的情况下完成 Coding 端到端验收。

P0 完成前，不继续扩展 Usage Credits 工作流、Monitoring 控制面、Guard 分类模型、工具结果检测或 HA。

## 15. 审查说明

本文件依据以下当前代码事实整理：

- `domainry-code/crates/goose/src/conversation_guard.rs`
- `domainry-code/crates/goose/src/conversation_guard_api.rs`
- `domainry-code/crates/goose/src/runtime.rs`
- `domainry-code-node/src/guard.rs`
- `domainry-code-node/src/main.rs`
- `domainry-model/README.md`、`sdk`、`internal/service` 和 `internal/persistence`
- `domainry-secret/README.md`、`sdk`、`internal/service` 和 `internal/persistence`
- `domainry-usage/README.md`、`sdk`、`internal/service` 和 `internal/persistence`
- `domainry-monitoring/README.md`、`AGENTS.md` 和当前 Source Layout
- `domainry-guard/crates/domainry-guard/src/*.rs`
- `domainry-guard/README.md`
- `domainry-deploy/helm/domainry-code/templates/*.yaml`
- `domainry-deploy/helm/domainry-code/values.yaml`
- `verdent-private/verdent-enterprise/backend/internal/domain/usage`
- `verdent-private/verdent-enterprise/backend/internal/domain/quota`
- `verdent-private/verdent-enterprise/backend/internal/handlers/quota`
- `verdent-private/verdent-enterprise/backend/internal/modelgateway`

本轮只进行了源码和配置审查，没有运行构建、测试、模型评测或部署验证。后续如需验证 Verdent 私有化服务，必须按项目约束使用本地 Docker 部署。
