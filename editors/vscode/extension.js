// Minimal zero-bloat VS Code LSP 3.17 client entrypoint spawning `arvel-lsp` over stdio.
const cp = require("child_process");

function activate(context) {
  const vscode = require("vscode");
  const cfg = vscode.workspace.getConfiguration("arvel");
  const serverPath = cfg.get("lsp.path", "arvel-lsp");
  const out = vscode.window.createOutputChannel("ARVEL Language Server");

  const proc = cp.spawn(serverPath, [], { stdio: ["pipe", "pipe", "pipe"] });
  proc.stderr.on("data", (d) => out.append(d.toString()));
  proc.on("error", (err) => {
    out.appendLine(`Failed to start ${serverPath}: ${err.message}`);
  });

  // Send LSP initialize request
  const initPayload = JSON.stringify({
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: { processId: process.pid, rootUri: null, capabilities: {} },
  });
  proc.stdin.write(
    `Content-Length: ${Buffer.byteLength(initPayload, "utf8")}\r\n\r\n${initPayload}`
  );

  context.subscriptions.push({
    dispose: () => {
      try {
        const shutdown = JSON.stringify({ jsonrpc: "2.0", id: 999999, method: "shutdown", params: null });
        proc.stdin.write(`Content-Length: ${Buffer.byteLength(shutdown, "utf8")}\r\n\r\n${shutdown}`);
        proc.kill();
      } catch (_) {}
      out.dispose();
    },
  });
}

function deactivate() {}

module.exports = { activate, deactivate };
