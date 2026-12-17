#!/bin/sh
set -eu

apk add --no-cache npm-12 go-1.27 python-3.13 py3.13-pip py3.13-virtualenv-bin
node --version
npm --version
python3 --version
python3 -m pip --version
go version

# Managed ACP commands start with an empty environment and a fixed PATH.
# Keep caches writable even when HOME and the image ENV have been stripped.
for tool in go npm npx; do
    test -x "/usr/bin/$tool"
    cat > "/usr/local/bin/$tool" <<'WRAPPER'
#!/bin/sh
export GOCACHE="${GOCACHE:-/home/praxis/.cache/go-build}"
# /tmp is mounted noexec. Go runs test and command binaries from both directories.
if [ "${0##*/}" = go ]; then
    export GOTMPDIR="${GOTMPDIR:-/home/praxis/.cache/go-tmp}"
    mkdir -p "$GOTMPDIR" || exit 1
fi
export GOMODCACHE="${GOMODCACHE:-/tmp/praxis/go-mod}"
export npm_config_cache="${npm_config_cache:-/tmp/praxis/npm}"
exec "/usr/bin/${0##*/}" "$@"
WRAPPER
    chmod 0755 "/usr/local/bin/$tool"
done
