# Praxis Runtime threat model

This is the source-owned security model for the untrusted Coding Runtime. It is normative for Praxis Code, Node, Control, Identity, Secret, Model Gateway, Relay and deployment drivers.

## Compromise assumption

The Runtime is assumed completely compromised from the moment user code or an external Coding Agent starts. An attacker may control prompts, repository files, dependencies, tool arguments and results, terminal commands, child processes, provider output and every byte writable by the Runtime user. The design must remain safe if the attacker can read Runtime process memory, environment variables, mounted files, Agent login state and all Runtime-local SQLite data, and can attempt arbitrary network connections.

Prompt instructions, an LLM Guard, approval text, XSS filtering, content sanitization, file modes inside the same container, hidden identifiers and log redaction are not credential or tenant-isolation boundaries. They may reduce accidental disclosure but cannot protect a platform credential that enters the compromised Runtime security domain.

## Protected assets

The Runtime must never gain ambient access to:

- cloud instance, workload-identity or Kubernetes ServiceAccount credentials;
- Docker/containerd sockets, host files, devices or control-plane namespaces;
- Praxis Control, Node, Identity, Secret, Guard, Usage, Monitoring or Console service credentials;
- platform-shared LLM, Git, artifact, cloud or external Coding Agent accounts and tokens;
- another tenant's or user's Volume, Workspace, SQLite data, cache, snapshot, Agent login state, encryption key or Secret;
- unrestricted internal-service, metadata/fabric, host-private or peer-Runtime networks.

An LLM/provider token is a protected asset even when it is never printed. Suppressing diagnostics or redacting logs does not make it safe to place a shared token in Runtime environment, Bootstrap, files, command arguments, stdin or child-process memory.

## Trust boundaries

Runtime is a low-trust data plane. Node and Control are outside it and must derive placement and resource ownership from a trusted Runtime Principal rather than Runtime-supplied tenant or user fields. Identity signs that Principal. Secret and Model/Git/Artifact Brokers authorize it server-side and inject upstream credentials only on their trusted side. Other user Runtimes are separate hostile peers.

Every allowed capability must be bound to the current tenant, user, Runtime, audience, purpose and exact resource, have a short expiry, and be revocable. A resource identifier or caller-supplied `tenant_id`, `user_id`, `workspace_id`, `secret_id` or route is never proof of authorization.

## Required containment

The complete system must enforce all of the following independently of Agent behavior:

1. Bootstrap contains only one-time Runtime access/identity material and non-secret execution metadata. Guard, Usage, Console, Secret and upstream provider credentials stay outside Runtime.
2. Runtime rejects inherited credential/control-plane environment, workload-token mounts, container sockets, model Secret values and repository credentials before opening its port.
3. External Agent child processes receive a cleared, explicitly rebuilt environment. No platform-shared Agent account is installed; any accepted login state belongs only to the current user. The Runtime owns one Codex ACP connection per managed provider and user. Conversation sessions use distinct ACP session IDs, working directories, stream receivers and approval queues. The desktop forwards the short-lived browser callback and does not receive the Codex refresh token. Runtime-mode Codex credentials remain in the Agent process's ephemeral memory store and require login again after process or Runtime restart; the user Volume may hold provider configuration and non-secret state, but must not be described or used as persistent token storage. The Codex tool sandbox may read only its minimal system roots and current Workspace roots; it explicitly denies each Workspace's `.praxis` Runtime state subtree, the user-level Runtime state root, user home, Runtime control paths and conventional Docker/Kubernetes Secret mount paths. This blocks prompt-driven reads or writes of Token/Run/Approval/Event state but does not protect an in-process OAuth token after a full Agent-process or container-memory compromise. Satisfying that stronger threat requires the long-lived provider credential to move outside the Runtime trust domain and the Runtime to receive only short-lived, purpose-bound Broker authority.
4. Docker and Kubernetes drivers provide per-user Volume and network isolation, no host namespace/socket/device/privilege, non-root execution, no privilege escalation, read-only root filesystem, dropped capabilities, seccomp and bounded resources.
5. Kubernetes disables ServiceAccount token automount and has no RoleBinding or cloud workload-identity annotation. Docker and Kubernetes both default-deny egress.
6. Node and host firewalls block link-local, IPv4/IPv6 metadata/fabric, host-private, control-plane, peer-Runtime and unapproved internal-service destinations. Network policy failure is a scheduling failure.
7. Model, Git and Artifact access uses a trusted Broker wherever possible. The Broker validates the trusted Runtime Principal and injects the upstream credential without returning it to Runtime.
8. Security audit records stable identity, resource, purpose and result metadata, never Secret values, raw tokens, prompts, tool output or provider payloads.

No single item proves containment. Application startup checks cannot substitute for Node/container policy, and container policy cannot substitute for network/identity authorization.

## AI and prompt-injection consequences

All Prompt, repository, Web/KB content, MCP output and tool result data is adversarial. Guard classification may decide whether an enterprise action is allowed, but it cannot turn untrusted content into a trusted Principal or authorize Secret use. Tool requests are typed facts; an external Enterprise policy decides whether to allow them. Tool output is never granted a new authority. Egress policy limits exfiltration even after a model or Agent follows malicious instructions.

The Runtime may use a current user's narrowly scoped external Agent session to perform the requested Coding work. It must not expose raw login tokens through HTTP, events, logs, error strings or Agent tool filesystem access, and must not contain a platform-shared LLM account. User-specific login-state isolation and revocation remain mandatory deployment acceptance criteria. An ephemeral in-memory OAuth store limits persistence; it is not a confidentiality boundary against arbitrary reads of the Agent process memory.

## Fail-closed rule

Runtime startup, Node scheduling and Broker authorization fail closed when the required identity, ownership, credential isolation, network isolation, metadata blocking or security template cannot be proven. Falling back to direct credentials, broad egress, a shared account, a host mount, a legacy Bootstrap or caller-supplied tenant scope is forbidden.

## Acceptance evidence

Completion requires negative probes from inside a running user Runtime proving that Kubernetes/cloud tokens, metadata endpoints, host/container sockets, platform-service credentials and other-user data are unreachable, plus positive probes proving only the current user's explicitly authorized Workspace, repository, model and artifact are accessible through the intended Broker. Source checks in Praxis Code cover only the in-process startup boundary; S0-002 through S0-019 remain open until their owning services and deployment drivers provide this runtime evidence.
