---
sidebar_position: 8
title: CLI Providers
sidebar_label: CLI Providers
description: Use Cursor Agent as a Praxis Code provider
---

# CLI Providers

Praxis Code currently supports Cursor Agent as its direct CLI provider. Claude Code and Codex integrations use the typed [Agent Client Protocol providers](/docs/guides/acp-providers); Gemini uses the [Google provider](/docs/getting-started/providers#google-gemini) or Vertex AI.

Direct CLI providers run an external agent that owns its tool loop. Praxis Code therefore does not pass its own MCP extension set into that process. Use an ACP or native model provider when the agent must consume Praxis Code extensions.

## Cursor Agent

1. Install Cursor Agent by following the [Cursor CLI installation guide](https://docs.cursor.com/en/cli/installation).
2. Authenticate the `cursor-agent` command and verify it works independently.
3. Select `Cursor Agent` in `goose configure`, or set:

```bash
export GOOSE_PROVIDER=cursor-agent
```

The provider accepts these settings:

| Environment variable | Meaning | Default |
| --- | --- | --- |
| `GOOSE_PROVIDER` | Selects the provider | none |
| `GOOSE_MODEL` | Selects a Cursor-supported model | `default` |
| `CURSOR_AGENT_COMMAND` | Path or command used to start Cursor Agent | `cursor-agent` |

Start an interactive session after configuration:

```bash
goose session
```

Provider startup, authentication, or protocol failures stop session initialization. Praxis Code does not silently switch a saved session to another provider.
