#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} != status || $# -ne 1 ]]; then
    printf '%s\n' 'Usage: goose-db-helper.sh status' >&2
    exit 2
fi

exec psql -X --set=ON_ERROR_STOP=1 --command='
SELECT current_database() AS database, current_setting('"'"'server_version'"'"') AS version;
'
