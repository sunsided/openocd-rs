// The VS Code extension for the debug type `ocdctl`.
//
// VS Code finds a debug adapter only through an extension that declares the debug type.
// This extension declares the type in package.json and starts `ocdctl dap` for each debug
// run. All debug work is in `ocdctl`: this file only gives VS Code the command line.
"use strict";

const vscode = require("vscode");

/**
 * Registers the factory that gives VS Code the command line of the debug adapter.
 *
 * @param {vscode.ExtensionContext} context The context of the extension.
 */
function activate(context) {
  const factory = {
    createDebugAdapterDescriptor(session) {
      const settings = vscode.workspace.getConfiguration("ocdctl", session.workspaceFolder);
      const command = settings.get("path", "ocdctl");
      const args = settings.get("args", ["dap"]);

      // The debug adapter resolves a relative `program` against its working directory.
      const cwd = session.workspaceFolder ? session.workspaceFolder.uri.fsPath : undefined;
      return new vscode.DebugAdapterExecutable(command, args, { cwd });
    },
  };

  context.subscriptions.push(
    vscode.debug.registerDebugAdapterDescriptorFactory("ocdctl", factory),
  );
}

/** Does nothing: VS Code stops the debug adapter at the end of each debug run. */
function deactivate() {}

module.exports = { activate, deactivate };
