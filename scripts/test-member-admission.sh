#!/bin/sh
# Check signed messages with a fresh Guard key against the managed Runtime verifier.
set -eu
cd "$(dirname "$0")/.."
artifacts=$(mktemp)
trap 'rm -f "$artifacts"' EXIT
cargo test --locked -p goose-cli --no-default-features --features praxis-runtime,rustls-tls \
  --lib --no-run --message-format=json-render-diagnostics >"$artifacts"
PRAXIS_GOOSE_ADMISSION_TEST=$(python3 - "$artifacts" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    binary, = [a["executable"] for a in map(json.loads, f)
               if a.get("executable") and a["target"]["name"] == "goose_cli" and a["profile"]["test"]]
print(binary)
PY
)
export PRAXIS_GOOSE_ADMISSION_TEST
"$PRAXIS_GOOSE_ADMISSION_TEST" --exact runtime_admission::tests::signed_admission_rejects_any_runtime_binding_change
cd ../praxis-llm-guard
cargo test --locked -p praxis-llm-guard --lib service::tests::guard_member_wire -- --ignored --exact --nocapture
