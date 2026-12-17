# Praxis Code Runtime image

Runtime 镜像把 Goose 二进制、Developer/MCP 能力和 ACP/Event API 作为一个不可拆分版本发布。一个用户、一个执行配置对应一个 Runtime 容器；同一 Runtime 内可以承载多个 Workspace。容器只启动一个服务：

```text
goose runtime
```

固定契约：

- 用户 Runtime Volume 挂载到 `/workspaces`；每个 Workspace 只使用 `/workspaces/{workspace_id}`，不能把整个 Runtime Volume 当成一个 Workspace。
- 容器内服务端口固定为 `3000`。
- 容器以 UID/GID `10001:10001` 运行。
- 托管 ACP 会话使用 `codex-acp`，并且只从 `/opt/praxis-coding-agents` 启动；Codex CLI 与 ACP Adapter 使用 `package.json` 精确版本和 `package-lock.json` SHA-512 integrity 锁定，镜像构建阶段会核对实际安装版本与可执行文件。Environment Blueprint 把 `coding_agent_provider` 与对应 Runtime 镜像成对冻结，Node 只拉取客户所选 Agent 的镜像；其他 Coding Agent 等各自登录链路完成后使用独立镜像交付。
- Rust 与 Node 基础镜像均使用不可变 `sha256` digest；Runtime 启动时拒绝不在镜像允许列表内、逃逸版本锁定目录或没有执行权限的 Provider 二进制。
- Node 在每次启动后只把 Runtime ID、不可解释的 Runtime Owner Key、短期 Runtime Access Secret 和一次性 Identity Bootstrap 写入归 Runtime UID 独占、单硬链接、非符号链接且权限为 `0600` 的 `/tmp/praxis-runtime-bootstrap`；Goose 以 `O_NOFOLLOW/O_NONBLOCK` 打开并二次核对 Owner、链接数、权限、普通文件与 64 KiB 上限，Windows 等价拒绝 Reparse Point，读取后立即删除、清零读取缓冲区，并写入 `/tmp/praxis-runtime-bootstrap-consumed`。Provider、Model、Repository 和 Workspace 策略必须在 Runtime Ready 后通过 `RuntimeWorkspaceCommand` 下发，不能重新塞回启动 Bootstrap。
- Runtime 在开放端口前生成进程内 Ed25519 私钥，用一次性 Bootstrap Secret 向 `praxis-identity` 换取与 Runtime/User/Execution Profile 绑定的 DPoP Principal；Bootstrap Secret 不进入环境变量、磁盘状态或日志，Runtime 也会禁止同 UID 进程读取自身内存。
- Runtime 将元数据保存在用户卷的 `/workspaces/.praxis-runtime/runtime-metadata.sqlite3`，将项目、会话、消息、运行事件和审批保存在 `/workspaces/{workspace_id}/.praxis/state/sessions/sessions.sqlite3`。每个文件使用 SQLite WAL、FULL 同步、一个排队写入的连接和最多四个只读连接。用户卷必须支持本地文件锁和共享内存。在线备份使用 SQLite 备份接口，不能只复制主文件。Codex 禁止访问这两个目录。
- 不允许挂载 Docker Socket，也不接受其他 Host Path。
- 文件、Diff、Git 和终端 API 都从已注册 Workspace 解析 canonical path，拒绝绝对路径、`..` 和跨 Workspace 符号链接；终端命令只在对应的 `/workspaces/{workspace_id}` 内启动。
- Control 命令、Node Activity 命令和用户数据面使用三个不同的短期 HMAC 域与 Header；管理命令不能用用户数据面 Secret 直接调用。

构建上下文必须是 `praxis-code` 仓库根目录，不复制协议或其他仓库源码：

```bash
docker build \
  --build-context verdent-enterprise=../verdent-private/verdent-deck/packages/agent-base/artifacts/bin \
  --file deploy/runtime/Containerfile \
  --build-arg PRAXIS_CODE_VERSION=1.0.0 \
  --tag praxis/code-runtime:1.0.0 \
  .
```

不构建镜像时，可执行下面的静态锁文件检查；完整镜像构建还会在 `npm ci` 后使用 `--installed` 复核安装结果：

```bash
node deploy/runtime/verify-coding-agents.mjs
```

Node 创建用户 Runtime Volume 时需要把根目录所有者设为 `10001:10001`。镜像 tag、OCI version label 和内含 Goose 二进制来自同一次构建，禁止在运行中的容器里替换二进制。

## 员工插件

构建前在 Verdent Enterprise 的 agent-base 目录用 `bash scripts/build-bin.sh linux-arm64` 或 `bash scripts/build-bin.sh linux-x64` 生成对应平台的 CLI。命名构建上下文仅包含编译产物。Claude Code 来自 npm 锁文件，Antigravity 下载后校验固定版本的 SHA-512。四个 CLI 是安装目标，ACP 提供方仍由运行时策略指定。

员工在就绪工作区安装后，容器按用户保存安装记录并回读对应文件。同一用户同一执行配置下的工作区共享这些文件。新会话会重新发现技能和工具。位置均相对 `/home/praxis`，Codex 的配置除外。

|客户端|Skill 根目录|MCP 配置|
|---|---|---|
|Codex|.agents/skills|/run/praxis-runtime/state/codex/config.toml|
|Claude Code|.claude/skills|.claude.json|
|Antigravity|.gemini/config/skills|.gemini/config/mcp_config.json|
|Verdent|.verdent/skills|.verdent/mcp.json|

Skill 分发独立的 `SKILL.md`。MCP 需要插件服务已有运行绑定，并由镜像维护者在 `/opt/praxis-coding-agents/node_modules/.bin/managed-mcp/<包 SHA-256>/` 提供可信的 stdio 可执行文件 `server` 和 `tools.json`。后者是工具名称到定义哈希的映射，必须与服务端为该用户发现并授权的工具完全一致。服务自身也须按用户校验每次调用权限。请勿把服务密钥打入镜像。客户端不会执行员工提交的命令或接收插件服务密钥。撤销授权会阻止后续下载和工作台试运行，已分发到用户卷的内容不会自动删除。
