# Domainry Code Runtime image

Runtime 镜像把 Goose 二进制、Developer/MCP 能力和 ACP/Event API 作为一个不可拆分版本发布。容器只启动一个服务：

```text
goose runtime
```

固定契约：

- Workspace Volume 挂载到 `/workspace`。
- 容器内服务端口固定为 `3000`。
- 容器以 UID/GID `10001:10001` 运行。
- 当前发布镜像只安装 `codex-acp`，并且只从 `/opt/domainry-coding-agents` 启动；Codex CLI 与 ACP Adapter 使用 `package.json` 精确版本和 `package-lock.json` SHA-512 integrity 锁定，镜像构建阶段会核对实际安装版本与可执行文件。Environment Blueprint 把 `coding_agent_provider` 与对应 Runtime 镜像成对冻结，Node 只拉取客户所选 Agent 的镜像；其他 Coding Agent 等各自登录链路完成后使用独立镜像交付。
- Rust 与 Node 基础镜像均使用不可变 `sha256` digest；Runtime 启动时拒绝不在镜像允许列表内、逃逸版本锁定目录或没有执行权限的 Provider 二进制。
- Node 必须注入 `DOMAINRY_WORKSPACE_ID`，并在每次启动后把 Runtime 访问密钥、Provider 配置和 Guard 服务凭据写入一次性、非符号链接且权限为 `0600` 的 `/tmp/domainry-runtime-bootstrap`；Goose 读取后立即删除并写入 consumed 标记，禁止通过环境变量传递长期密钥。
- SQLite、Session、Event Log 和 Runtime 服务日志位于 `/workspace/.domainry`，删除 Runtime 不会删除它们。
- 不允许挂载 Docker Socket，也不接受其他 Host Path。
- 文件、Diff、Git 和终端 API 都先校验 canonical path；终端命令只在容器内的 `/workspace` 执行。

构建上下文必须是同时包含 `domainry-code` 和 `domainry-code-protocol` 的父目录；两者仍然是独立包/仓库，没有复制依赖源码：

```bash
docker build \
  --file domainry-code/deploy/runtime/Containerfile \
  --build-arg DOMAINRY_CODE_VERSION=1.0.0 \
  --tag domainry/code-runtime:1.0.0 \
  .
```

不构建镜像时，可执行下面的静态锁文件检查；完整镜像构建还会在 `npm ci` 后使用 `--installed` 复核安装结果：

```bash
node domainry-code/deploy/runtime/verify-coding-agents.mjs
```

Node 创建 Workspace Volume 时需要把根目录所有者设为 `10001:10001`。镜像 tag、OCI version label 和内含 Goose 二进制来自同一次构建，禁止在运行中的容器里替换二进制。
