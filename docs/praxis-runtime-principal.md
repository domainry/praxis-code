# Praxis Runtime Principal 合同

## 安全目标

Runtime 从用户代码或外部 Coding Agent 启动起就按已被完全攻破处理。Runtime 不能自报 Tenant、User 或隔离等级来换取平台权限；所有平台资源授权只能基于 `praxis-identity` 签发并验证通过的短期 Runtime Principal。

Runtime Principal 是 DPoP 绑定的 Ed25519 JWT。它不是普通 Bearer Token：Runtime 在容器内生成临时 Ed25519 密钥，私钥不得离开 Runtime；Identity 只把签名令牌绑定到公钥 Thumbprint。仅窃取 Access Token 不能构成有效工作负载身份。

## 必须绑定的身份

一次性 Bootstrap、Runtime Principal、持久化的 Active Principal 和从 Principal 派生的 Connection Ticket 必须形成同一条不可扩权身份链。共同的身份事实至少包括：

- `tenant_id`
- `user_id`
- `runtime_id`
- `execution_profile`
- `node_id`
- `image_digest`
- `audience`
- `authorization_revision` 与 Capability/Data Scope 快照
- `issued_at`、`expires_at`
- Runtime 临时公钥 Thumbprint

基础 Principal 的 Audience 固定为 `praxis-runtime`，Capability 固定为 `code.runtime.execute`，Data Scope 固定为 `owner`。模型和 Git 数据面不能复用这个 Token：Runtime 只能用同一临时私钥与当前有效基础 Principal，向 Identity 换取 `praxis-llm-gateway/model.invoke` 或 `praxis-git-broker/git_repository.proxy` 的单 Audience、单 Capability、Owner-only DPoP Token。

原始 `fencing_token` 只存在于 Control → Identity 的生命周期命令和 Identity Active Principal 持久化中。Runtime Principal JWT 只能携带其单向派生的 `fencing_revision`；Introspection 用 Active Principal 的原始值重新派生并比较。Exchange、JWT、Introspection、Connection Ticket 和资源服务 Principal 均不得返回原始 Fencing Token。Connection Ticket 通过已 Introspect 的 Active Principal、Runtime、Node、Audience、Route、Purpose 和 Authorization Revision 间接绑定当前代际，不复制原始 Fencing Token。

`execution_profile` 是 Control 选择的执行隔离配置标识，不是 Runtime 提交的自由参数。Identity 只接受非空、规范化、长度受限的标识。同一个 `tenant_id + runtime_id` 一旦激活，不允许后续 Bootstrap 更换 `user_id` 或 `execution_profile`；尝试更换必须返回冲突，避免低隔离 Runtime 冒充高隔离配置或把 Runtime 转移给其他用户。

## 签发流程

1. Control 使用短期 Service Principal 调用 Identity，提交可信的 Tenant、User、Runtime、Execution Profile、Node、Image Digest、Fencing Token、Audience 和请求能力。
2. Identity 从自己的授权事实解析 Capability/Data Scope 快照，不接受 Control 直接提交授权快照；随后创建最长五分钟、一次性消费的 Bootstrap Secret。
3. Control 只把 Bootstrap 通过启动命令交给目标 Runtime。协议中的 `RuntimeIdentityBootstrap.execution_profile` 是 Runtime 校验交换结果的预期值。
4. Runtime 在容器内生成临时 Ed25519 密钥，用私钥签名 Bootstrap ID、公钥和随机 Nonce，并向 Identity 交换 DPoP Access Token。
5. Identity 原子消费 Bootstrap，保存公钥、Thumbprint 和 Active Principal，签发最长一小时的 Runtime Principal。相同 Bootstrap 与相同公钥允许幂等重放；换公钥、过期、错误 Secret、旧序列或身份替换全部拒绝。
6. Runtime 必须校验返回的 Tenant、User、Runtime、Execution Profile、Audience 和 Thumbprint 与启动上下文一致。Node/Control 只能观察脱敏的 `RuntimePrincipalAccess`；私钥不得进入协议、环境变量、日志、用户卷或快照。
7. Runtime 在基础 Principal 到期前，使用当前有效基础 Token 和同一 DPoP 私钥请求续期。Identity 必须重新验证 Active Principal、Fencing Revision 和当前 Authorization Revision；续期不能更换 Tenant、User、Runtime、Execution Profile、Thumbprint 或 Owner-only Grant。已过期 Token 不能续期。
8. Runtime 调用 Model/Git 前按固定服务器映射换取目标 Audience Token；调用方只能提交 Audience，不能自报 Capability。目标 Token 的 TTL 不得超过当前基础 Token，续期和交换都使用持久化 Replay Store、按 Runtime 限速和全局并发上限。

## 验证和授权规则

- 验证方必须校验唯一 Authorization Header、`alg=EdDSA`、可信 `kid`、精确 `typ/principal_type`、Issuer、Audience、Subject、时间窗、字段格式、授权快照、Assurance 和 DPoP Thumbprint。
- Runtime Principal、Service Principal 和 Connection Ticket 即使共享签名根，也必须使用互斥的 Token Type 和 Claim 集合，不能相互降级替代。
- 每次 Introspection 必须把令牌中的 User、Execution Profile、Node、Image、Fencing Revision、Audience、授权快照和 Thumbprint 与 Active Principal 逐项比较；Fencing Revision 必须由服务端保存的原始 Fencing Token 重新派生，撤销或任一不一致均返回 Inactive。
- 资源服务必须执行 RFC 9449 请求级校验：唯一 `Authorization: DPoP`、唯一 Proof、`ath/htm/htu/iat/jti`、Proof 公钥与 `cnf.jkt` 一致，并原子消费 Replay Key。只验证 Access Token JWT 或把它降级为 Bearer 一律拒绝。
- Connection Ticket 必须继续携带 `execution_profile`，并受精确 Audience、Purpose、Route、Authorization Revision 和不超过两分钟的 TTL 约束。
- Broker、Secret、Model、Git 和 Artifact 服务只能使用验证后的 Principal 派生 Owner 与 Data Scope，必须忽略请求正文自报的 Tenant/User/Execution Profile。
- `praxis-runtime`、`praxis-llm-gateway` 与 `praxis-git-broker` Token 互不替代。资源服务必须拒绝错误 Audience，即使签名、Holder Key、Tenant、User 和 Runtime 都相同。

## Fail-closed 与秘密处理

Identity、Trust Bundle、签名验证、Active Principal 状态或授权版本不可用时，不得签发或继续使用平台能力。Bootstrap Secret 和 DPoP Access Token 不得写日志、错误正文或 `Debug`；响应使用 `Cache-Control: no-store`。未知 Bootstrap 与错误 Secret 返回等价错误，避免存在性探测。

本合同只完成工作负载身份本身，不等价于完成 Broker 授权、每用户 Volume/Network、云 Metadata 阻断、Kubernetes Admission 或全链路 Runtime 启动接线；这些仍由各自 TODO 独立验收。
