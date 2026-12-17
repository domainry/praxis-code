#!/bin/sh
set -eu
work=$(mktemp -d /workspaces/stack.XXXXXX)
trap 'rm -rf "$work"' EXIT
cd "$work"
echo '{"scripts":{"start":"node index.ts"}}' > package.json
echo 'const message: string = "node"; console.log(message)' > index.ts
npm run --silent start > frontend
python3 -m venv .venv
.venv/bin/python -m pip --version
echo 'print(open("frontend").read().strip() + "+python")' > main.py
.venv/bin/python main.py > backend
go mod init example.org/stack
cat > main.go <<'GO'
package main
import ("fmt"; "os"; "strings")
func main() { b, err := os.ReadFile("backend"); if err != nil {panic(err)}; fmt.Println(strings.TrimSpace(string(b)) + "+go") }
GO
test "$(go run .)" = "node+python+go"
go build -o app .
test "$(./app)" = "node+python+go"
./app
