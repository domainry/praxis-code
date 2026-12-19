// Run the installed Codex app-server in an isolated home. Only the Responses
// endpoint is synthetic. The shell command and the steering RPC are real.
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const home = fs.mkdtempSync('/tmp/praxis-turn-');
let calls = 0;
const server = http.createServer((req, res) => {
  let body = '';
  req.on('data', chunk => { body += chunk; });
  req.on('end', () => {
    const { input } = JSON.parse(body);
    const tool = input.findIndex(i => i.type === 'function_call_output' &&
      i.call_id === 'call_probe' && JSON.stringify(i.output).includes('tool-proof'));
    const steered = input.filter(i => i.role === 'user' && JSON.stringify(i.content).includes('steer-proof'));
    if (req.url !== '/v1/responses' || ++calls > 2 || (calls === 2 &&
        (tool < 0 || steered.length !== 1 || input.indexOf(steered[0]) <= tool))) {
      res.writeHead(400).end();
      return;
    }
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    const event = (type, value) => res.write('data: ' + JSON.stringify({ type, ...value }) + '\n\n');
    const item = calls === 1 ? {
      type: 'function_call', name: 'exec_command', call_id: 'call_probe', id: 'fc_probe',
      arguments: JSON.stringify({ cmd: 'sleep 1; printf tool-proof', login: false }),
    } : {
      type: 'message', id: 'msg_test', role: 'assistant', content: [{ type: 'output_text', text: 'verified' }],
    };
    const id = 'resp_' + calls;
    event('response.created', { response: { id, status: 'in_progress' } });
    event('response.output_item.added', { output_index: 0,
      item: { ...item, ...(calls === 1 ? { arguments: '' } : { content: [] }) } });
    event('response.output_item.done', { output_index: 0, item });
    event('response.completed', { response: { id, status: 'completed', output: [item] } });
    res.end();
  });
});
server.listen(0, '127.0.0.1', () => {
  fs.writeFileSync(home + '/config.toml', `model_provider="fixture"
model="gpt-5.4"
cli_auth_credentials_store="ephemeral"
default_permissions="praxis-runtime"
allow_login_shell=false
[model_providers.fixture]
name="fixture"
base_url="http://127.0.0.1:${server.address().port}/v1"
wire_api="responses"
[features]
apps=false
plugins=false
remote_plugin=false
`);
  const child = spawn('/opt/praxis-coding-agents/node_modules/.bin/codex', ['app-server'], {
    cwd: home, env: { HOME: home, CODEX_HOME: home, PATH: '/usr/bin:/bin' }, stdio: 'inherit',
  });
  const timer = setTimeout(() => child.kill(), 20000);
  child.on('exit', code => {
    clearTimeout(timer);
    server.close();
    fs.rmSync(home, { recursive: true, force: true });
    process.exitCode = code ?? 1;
  });
});
