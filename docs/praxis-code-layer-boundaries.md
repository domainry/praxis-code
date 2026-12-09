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
| Runtime transport | `crates/goose/src/acp/transport/praxis.rs`, `transport/auth.rs`, Runtime router assembly in `transport/mod.rs` | Exact route, authentication envelope, body/path limits, JSON extraction, HTTP status, SSE encoding, security headers | Agent loop calls, direct SessionManager/SQLite access, Enterprise policy |
| Runtime composition | `crates/goose/src/runtime.rs`, `runtime_gateway.rs`, `runtime_git.rs`, Runtime command/bootstrap reader in `crates/goose-cli/src/cli.rs` | Locked Runtime startup, one-time Bootstrap consumption, holder-bound Runtime Principal renewal, audience-scoped Model/Git transport, provider binary selection, server assembly | Platform Service credentials, Secret values, policy evaluation, user authorization |
| Enterprise adapter | Not linked into the `goose` crate; owned by Praxis Control/Identity/Guard/Usage/Gateway/Secret/Monitoring services | Principal validation, admission artifact issuance, budget/policy, projection, audit and monitoring | Direct mutation of Goose Agent Loop or Runtime SQLite |

`praxis-node`, `praxis-control`, `praxis-protocol`, `praxis-console`, `praxis-identity`, `praxis-secret`, `praxis-llm-gateway`, `praxis-git-broker`, `praxis-llm-usage`, `praxis-llm-guard`, and `praxis-monitoring` are separate products or Source Owners. They are not Coding Core modules merely because they participate in a Coding workflow.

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

The published `praxis-protocol v7.0.0` contract names the opaque field `admissionArtifact` and contains no Approval risk or trusted-device policy fields. Runtime receives its base DPoP Principal through the one-time Bootstrap, while Workspace, execution route, Model route and repository binding arrive later through `RuntimeWorkspacePolicy`. The repository route contains only Broker origin, binding/revision, checkout revision and access; it never contains an upstream URL or credential. These transport facts do not authorize Runtime to parse Tenant, User, Role, risk, device trust, budget or policy claims.

## Forbidden Coding Core dependencies

Coding Core cannot import or construct:

- Guard/ConversationGuard clients or policy DTOs;
- Usage reservation, pricing, settlement or budget clients;
- Identity, Tenant, Organization, Role or Enterprise authorization clients;
- Console/Code Event, Notification, Audit or Monitoring clients;
- Praxis Node, Control, Protocol transport or Console shell behavior;
- RuntimeApplication itself.

The machine gate rejects known removed clients/modules and reverse RuntimeApplication imports. Adding a new Enterprise dependency requires first changing this document and the gate, which is an architecture review rather than an incidental import.

Each packaged external Agent Provider owns a typed `ManagedRuntimeProvider` descriptor. It declares its locked executable and either `BrowserLoopback` authentication (Runtime brokers a user browser flow without persisting a token) or `AgentManaged` authentication (the Provider owns its user login protocol). Runtime composition consumes this capability and is forbidden from branching on `codex-acp`, `claude-acp`, `copilot-acp`, `amp-acp` or `pi-acp` names. This capability declaration does not prove user login-state isolation; that remains an S0 requirement.

`ProviderExecutionRoute` is the compile-time split between the two inference paths. `NativeModel` means Goose owns model invocation, context and its tool loop; it is the default for ordinary model Providers. `ExternalAgent` means a session-bound external Agent process owns context and its complete tool loop; every ACP/CLI Agent Provider must opt in explicitly. Managed Workspace Runtime accepts only `ExternalAgent` entries that also declare a `ManagedRuntimeProvider` package capability. Native Gateway route and repository binding are typed Workspace execution facts, not Bootstrap credentials. Runtime exchanges its holder-bound base Principal only for fixed `praxis-llm-gateway/model.invoke` and `praxis-git-broker/git_repository.proxy` audiences. Connection credentials, Secret identifiers, Pricing and Usage policy never enter Runtime; Git only sees a loopback Runtime proxy URL and Native Model only sees the trusted Gateway route.

## Change rules

- New Coding behavior starts in Coding Core and exposes a stable Runtime port only when durable remote operation needs it.
- New Enterprise policy starts outside this repository and can affect execution only through an explicit Runtime port such as Message Admission or Approval resolution.
- Runtime transactions write Runtime facts and `workspace_events`; external projections consume those facts after commit.
- No old/new DTO dual write, compatibility alias, local path dependency, `go.work`, vendor source or copied service client is allowed.
- Protocol consumers use the published v7 source revision. Reintroducing legacy Bootstrap fields, raw Clone URLs, model secrets or compatibility aliases is forbidden.
