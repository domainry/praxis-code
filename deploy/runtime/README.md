# Praxis Code Runtime image

Runtime 镜像把 Goose 二进制、Developer/MCP 能力和 ACP/Event API 作为一个不可拆分版本发布。一个用户、一个执行配置对应一个 Runtime 容器；同一 Runtime 内可以承载多个 Workspace。容器只启动一个服务：

```text
goose runtime
```

固定契约：

- 用户 Runtime Volume 挂载到 `/workspaces`；每个 Workspace 只使用 `/workspaces/{workspace_id}`，不能把整个 Runtime Volume 当成一个 Workspace。
- 容器内服务端口固定为 `3000`。
- 容器以 UID/GID `10001:10001` 运行。
- 当前发布镜像只安装 `codex-acp`，并且只从 `/opt/praxis-coding-agents` 启动；Codex CLI 与 ACP Adapter 使用 `package.json` 精确版本和 `package-lock.json` SHA-512 integrity 锁定，镜像构建阶段会核对实际安装版本与可执行文件。Environment Blueprint 把 `coding_agent_provider` 与对应 Runtime 镜像成对冻结，Node 只拉取客户所选 Agent 的镜像；其他 Coding Agent 等各自登录链路完成后使用独立镜像交付。
- Rust 与 Node 基础镜像均使用不可变 `sha256` digest；Runtime 启动时拒绝不在镜像允许列表内、逃逸版本锁定目录或没有执行权限的 Provider 二进制。
- Node 在每次启动后只把 Runtime ID、不可解释的 Runtime Owner Key、短期 Runtime Access Secret 和一次性 Identity Bootstrap 写入归 Runtime UID 独占、单硬链接、非符号链接且权限为 `0600` 的 `/tmp/praxis-runtime-bootstrap`；Goose 以 `O_NOFOLLOW/O_NONBLOCK` 打开并二次核对 Owner、链接数、权限、普通文件与 64 KiB 上限，Windows 等价拒绝 Reparse Point，读取后立即删除、清零读取缓冲区，并写入 `/tmp/praxis-runtime-bootstrap-consumed`。Provider、Model、Repository 和 Workspace 策略必须在 Runtime Ready 后通过 `RuntimeWorkspaceCommand` 下发，不能重新塞回启动 Bootstrap。
- Runtime 在开放端口前生成进程内 Ed25519 私钥，用一次性 Bootstrap Secret 向 `praxis-identity` 换取与 Runtime/User/Execution Profile 绑定的 DPoP Principal；Bootstrap Secret 不进入环境变量、磁盘状态或日志，Runtime 也会禁止同 UID 进程读取自身内存。
- 每个用户容器内只有一个 PostgreSQL。数据目录是用户存储卷下的 `/workspaces/.praxis-runtime/postgres`，每个 Workspace 的 Session、Run、Approval 和 Event Log 通过独立 schema 保存。只使用容器内的 `/tmp/praxis-postgres` Unix Socket，启用 peer 认证并关闭 TCP。Codex 的 root-owned Requirements 禁止读取 Socket 和数据目录。
- 不允许挂载 Docker Socket，也不接受其他 Host Path。
- 文件、Diff、Git 和终端 API 都从已注册 Workspace 解析 canonical path，拒绝绝对路径、`..` 和跨 Workspace 符号链接；终端命令只在对应的 `/workspaces/{workspace_id}` 内启动。
- Control 命令、Node Activity 命令和用户数据面使用三个不同的短期 HMAC 域与 Header；管理命令不能用用户数据面 Secret 直接调用。

构建上下文必须是 `praxis-code` 仓库根目录，不复制协议或其他仓库源码：

```bash
docker build \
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
