# Praxis Code layer boundaries

This document is the source-owned inventory for the three-layer Praxis Code architecture. It describes the current source tree, not a future service diagram. The executable gate is `crates/goose/tests/praxis_layer_boundaries.rs`.

## Dependency direction

The only allowed direction is:

```text
enterprise adapter (out of process)
  -> Runtime HTTP/ACP transport
  -> RuntimeApplication
  -> coding core ports and implementations
```

Coding core never imports RuntimeApplication or an Enterprise service. RuntimeApplication may retain opaque calling context required for correlation and admission, but it cannot decode that context into Tenant policy, roles, budgets, risk, trust or delivery decisions. Enterprise services consume Runtime ports; Runtime never calls back into their HTTP clients from a Run transaction.

## Coding core contract

Coding Core accepts only execution inputs:

- a concrete Workspace root and file/Git/shell operation;
- an external Agent Provider descriptor, model option and Provider Session resume token;
- Prompt/Steer/Stop content after Runtime idempotency and optional admission;
- Tool capability, Tool arguments and a typed Allow/Deny/Cancel decision;
- local cancellation, timeout and process/resource limits.

Coding Core produces only execution facts:

- Agent text/reasoning/tool request/tool result events;
- raw Provider usage and Provider-owned cost only when the Provider explicitly reports it;
- Workspace file changes, Git branch/head/status, terminal/test output and observed PR metadata;
- Provider Session identity, Run terminal outcome and errors safe for Runtime mapping.

Tenant, Organization, Human/Service Principal, Enterprise role, budget, price, policy, audit projection, notification and delivery completion are not Coding Core inputs or outputs. Workspace, Git, Shell, Tool Execution and Provider Session remain Core even when Enterprise policy controls whether a caller may reach their Runtime port.

Provider-owned account routing remains a Core transport concern when it is sent unchanged to the selected Provider. For example, `OPENAI_ORGANIZATION` identifies an OpenAI API account header; it is not a Praxis Tenant, Organization membership or Enterprise role and cannot participate in Runtime authorization.

## Current source ownership

| Owner | Current source | Owns | Must not own |
| --- | --- | --- | --- |
| Coding core | `crates/goose/src/agents/**`, `providers/**`, `session/**`, `agents/platform_extensions/developer/**`, `acp/provider.rs`, `acp/praxis_workspace.rs` | Agent loop, external Agent Provider process/session, Workspace file/Git/shell facts, Tool execution, raw Provider usage, local Session data | Tenant/Organization roles, Enterprise Guard, budgets/settlement, Console projection, Notification, Audit, Monitoring policy |
| Runtime application | `crates/goose/src/acp/server/praxis_http.rs`, `message_admission.rs`, Durable Run/Event/Approval methods in `session/durable.rs` | Session/Run/Message/Approval use cases, idempotency, transaction boundary, recovery, Event Log, opaque Admission port | HTTP/CORS encoding, Enterprise role/risk/budget decisions, external projection clients |
| Runtime transport | `crates/goose/src/acp/transport/praxis.rs`, `transport/auth.rs`, Runtime router assembly in `transport/mod.rs` | Exact route, authentication envelope, body/path limits, JSON extraction, HTTP status, SSE encoding, security headers | Agent loop calls, direct SessionManager/PostgreSQL access, Enterprise policy |
| Runtime composition | `crates/goose/src/runtime.rs`, `runtime_gateway.rs`, `runtime_git.rs`, Runtime command/bootstrap reader in `crates/goose-cli/src/cli.rs`, signed-artifact consumer in `crates/goose-cli/src/runtime_admission.rs` | Locked Runtime startup, one-time Bootstrap consumption, holder-bound Runtime Principal renewal, audience-scoped Model/Git transport, provider binary selection, offline verification of an opaque Admission Artifact, server assembly | Platform Service credentials, Secret values, Guard network clients, policy evaluation, user authorization |
| Enterprise adapter | Not linked into the `goose` crate; owned by Praxis Control/Identity/Guard/Usage/Gateway/Secret/Monitoring services | Principal validation, admission artifact issuance, budget/policy, projection, audit and monitoring | Direct mutation of Goose Agent Loop or Runtime PostgreSQL |

`praxis-node`, `praxis-control`, `praxis-protocol`, `praxis-console`, `praxis-identity`, `praxis-secret`, `praxis-llm-gateway`, `praxis-git-broker`, `praxis-llm-usage`, `praxis-llm-guard`, and `praxis-monitoring` are separate products or Source Owners. They are not Coding Core modules merely because they participate in a Coding workflow.

The `goose` crate has no Guard package dependency. Its default feature set therefore builds Coding Core and RuntimeApplication ports without downloading or linking Guard code. Only the `goose-cli/praxis-runtime` composition feature links the released, verifier-only `praxis-llm-guard-admission` consumer; the managed Runtime container enables that feature explicitly and the Runtime command refuses to start without `PRAXIS_ADMISSION_TRUST_BUNDLE_FILE`. This consumer can verify signature, lifetime and Runtime-owned bindings from a read-only public-key bundle, but it has no Guard endpoint, credential, detector, policy or persistence access.

## Runtime-owned and opaque context

Runtime may persist or forward only the context needed to establish local identity, ordering and replay:

| Field | Runtime meaning | Forbidden interpretation |
| --- | --- | --- |
| `workspace_id` | Local data partition and route scope | Tenant ownership or Organization policy |
| `session_id` | Conversation identity inside the Workspace | Enterprise Task ownership |
| `run_id` | Durable execution identity | Billing or delivery decision |
| `message_id` / command ID | Idempotency identity | Caller authorization |
| conversation revision / event sequence | Optimistic concurrency and replay ordering | Enterprise authorization revision |
| `admission_artifact` | Opaque, short-lived proof passed to the injected admission port | Role, risk, budget or trusted-device policy inside Runtime |
| Provider session ID | Resume the external Coding Agent session | Human/Service Principal identity |
| raw Provider usage | Provider execution fact | Price, budget or settlement |
| Git/Test/PR observations | Raw execution evidence | Task completion or release approval |

The published `praxis-protocol v9.0.1` contract names the opaque field `admissionArtifact` and contains no Approval risk or trusted-device policy fields. Runtime receives its base DPoP Principal through the one-time Bootstrap, while Workspace, execution route, Model route and repository binding arrive later through `RuntimeWorkspacePolicy`. The repository route contains only Broker origin, binding/revision, checkout revision and access; it never contains an upstream URL or credential. These transport facts do not authorize Runtime to parse Tenant, User, Role, risk, device trust, budget or policy claims.

## Forbidden Coding Core dependencies

Coding Core cannot import or construct:

- Guard/ConversationGuard clients or policy DTOs;
- Usage reservation, pricing, settlement or budget clients;
- Identity, Tenant, Organization, Role or Enterprise authorization clients;
- Console/Code Event, Notification, Audit or Monitoring clients;
- Praxis Node, Control, Protocol transport or Console shell behavior;
- RuntimeApplication itself.

The machine gate rejects known removed clients/modules and reverse RuntimeApplication imports. Adding a new Enterprise dependency requires first changing this document and the gate, which is an architecture review rather than an incidental import.

An external Agent Provider may expose a typed `ManagedRuntimeProvider` descriptor only after its packaged binary and short-lived in-band authentication boundary are both implemented. Runtime composition consumes this capability and is forbidden from selecting Providers through a name switch. The current Runtime image implements that contract only for Codex through an ephemeral `BrowserLoopback` session; Claude, Copilot, Amp and Pi remain desktop Providers and cannot be admitted merely because their binaries exist. `AgentManaged` persistent authentication is rejected by managed Runtime validation until an equivalent isolated session contract exists. A capability declaration still does not prove user login-state isolation; that remains an S0 requirement.

External Agent Providers and their authentication state machine use source-owned Rust types. They cannot construct or match `praxis_protocol` HTTP DTOs; only Runtime transport maps the local authentication Status/Challenge/Decision to the published protocol. This keeps a browser/device login request as a Coding transport fact without making the Provider depend on the Runtime wire contract.

External Agent authentication sessions are owned by a `PraxisRuntimeHost` instance. Runtime prepares each Provider once, caches the typed session for the lifetime of that user Runtime, and explicitly injects it through `AcpServerFactoryConfig` → `ProviderManager` → `ProviderDef`. Workspace transport reads the session from its Runtime-owned Workspace entry. Process-global authentication registries and Workspace-path reverse lookup are forbidden: they hide ownership, can leak state across embedded Runtime instances and make Workspace deletion accidentally control user-level login state.

`ProviderExecutionRoute` is the compile-time split between the two inference paths. `NativeModel` means Goose owns model invocation, context and its tool loop; it is the default for ordinary model Providers. `ExternalAgent` means a session-bound external Agent process owns context and its complete tool loop; every ACP/CLI Agent Provider must opt in explicitly. Managed Workspace Runtime currently accepts only `ExternalAgent` entries that also declare a `ManagedRuntimeProvider` package capability. Although the Native Gateway contract and client remain typed and credential-free, Runtime policy admission rejects `NativeModel` until Goose Developer Tool execution has an OS-enforced boundary that cannot read `.praxis` durable state; approval prompts are not a substitute for that boundary. Runtime exchanges its holder-bound base Principal only for fixed `praxis-llm-gateway/model.invoke` and `praxis-git-broker/git_repository.proxy` audiences. Connection credentials, Secret identifiers, Pricing and Usage policy never enter Runtime; Git only sees a loopback Runtime proxy URL.

The Runtime HTTP transport exposes read-only Workspace listing/file content and derived Git facts, but no arbitrary shell endpoint. Direct `sh -lc` execution would run as the Runtime UID, inherit the Runtime process environment and share the process namespace with the Coding Agent, so an access-token compromise would become a credential and durable-state compromise. Shell execution for the current Coding-first path therefore remains inside the selected External Agent's enforced sandbox. The root `.praxis` directory is a Runtime-private namespace: directory listing and file access both start from an opened Workspace directory handle, traverse components with no-follow semantics and reject direct private paths. Listing uses descriptor-relative enumeration plus no-follow metadata, hides root `.praxis`, reports symlinks without resolving them and rejects ambiguous non-UTF-8 names. File content is accepted only when the final handle is a single-link regular file; validation and reading never reopen an attacker-controlled path. Reintroducing a direct terminal port requires a separately authenticated, OS-enforced executor that cannot observe Runtime state, Provider login memory or platform credentials.

Runtime-derived Git status and patch facts use the in-process, network-disabled libgit2 adapter against a real, non-bare `.git` directory whose canonical Worktree and Git directory must both be the current Workspace. Repository discovery cannot walk above the Workspace; linked common directories and alternate object databases are rejected before the object database is loaded and checked again afterwards. They never spawn `git`, `gh`, a pager, AskPass, fsmonitor, textconv or repository-configured filter processes, and `.praxis` deltas are removed from the fact surface. Non-UTF-8 or structurally invalid paths and status cardinality above the fixed observation limit fail closed instead of being omitted from a supposedly complete fact; patch bytes must be valid UTF-8 and stop at the declared truncation boundary. Pull-request observation is unavailable inside Runtime until an authorized Repository Broker owns that provider call; Runtime must not acquire GitHub credentials or turn repository configuration into an executable program.

`RuntimeApplication` reaches durable Runs, events, approvals, and checkpoints through the typed `RuntimeLocalState` port. `SessionStorage` commits state transitions and their `workspace_events` in the same PostgreSQL transaction. A transaction-scoped lock preserves ordering and concurrency within the workspace schema. The event log is the replayable fact outbox. Each managed user Runtime runs its own PostgreSQL cluster on a private Unix socket. The snapshot includes that user's cluster after the Runtime stops, and workspace deletion removes its schema when the caller requests data deletion.

## Change rules

- New Coding behavior starts in Coding Core and exposes a stable Runtime port only when durable remote operation needs it.
- New Enterprise policy starts outside this repository and can affect execution only through an explicit Runtime port such as Message Admission or Approval resolution.
- Runtime transactions write Runtime facts and `workspace_events`; external projections consume those facts after commit.
- No old/new DTO dual write, compatibility alias, local path dependency, `go.work`, vendor source or copied service client is allowed.
- Protocol consumers use the published v9.0.1 source revision. Reintroducing legacy Bootstrap fields, raw Clone URLs, model secrets or compatibility aliases is forbidden.
