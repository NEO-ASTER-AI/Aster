// Aster's Pi tool permission gate. Pi has no built-in approval policy, so
// every tool call is checked here against the policy in the process env and
// routed through Pi's RPC extension UI for per-call confirmation.
import path from "node:path";

export default function (pi) {
  const env = process.env;
  const allowRead = env.ASTER_PI_ALLOW_READ === "1";
  const allowWrite = env.ASTER_PI_ALLOW_WRITE === "1";
  const allowCommands = env.ASTER_PI_ALLOW_COMMANDS === "1";
  const workspace = env.ASTER_PI_WORKSPACE || "";
  const usableWorkspace = workspace !== "" && path.isAbsolute(workspace);

  const inside = (value) => {
    if (typeof value !== "string" || value.length === 0 || value.includes("\0")) {
      return false;
    }
    // Pi expands ~ and file:// URLs. Neither can be proven inside the workspace
    // by lexical resolution, so fail closed.
    if (
      value === "~" ||
      value.startsWith("~/") ||
      value.startsWith("~\\") ||
      value.startsWith("file://")
    ) {
      return false;
    }
    const absolute = path.resolve(workspace, value);
    const relative = path.relative(workspace, absolute);
    return (
      relative === "" ||
      (relative !== ".." &&
        !relative.startsWith(`..${path.sep}`) &&
        !path.isAbsolute(relative))
    );
  };

  const clean = (value) => {
    if (typeof value !== "string") return "";
    return value
      .replace(/\r\n?/g, "\n")
      .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, " ");
  };
  const clip = (value, limit) => {
    const text = clean(value);
    return text.length <= limit ? text : text.slice(0, limit);
  };
  const confirm = async (ctx, title, message) => {
    try {
      return (await ctx.ui.confirm(title, message)) === true;
    } catch {
      return false;
    }
  };

  pi.on("tool_call", async (event, ctx) => {
    const name = event && typeof event.toolName === "string" ? event.toolName : "";
    // Gateway tools are authorized and approved by the Aster server (the
    // local MCP gateway) so they must not trigger a second Pi-side dialog.
    if (name.startsWith("mcp__aster__")) {
      return undefined;
    }
    if (!ctx || ctx.hasUI !== true) {
      return { block: true, reason: "Aster: approval UI unavailable" };
    }
    if (!usableWorkspace) {
      return { block: true, reason: "Aster: workspace unavailable" };
    }
    const input = (event && event.input) || {};

    if (name === "read" || name === "grep" || name === "find" || name === "ls") {
      if (!allowRead) return { block: true, reason: "Aster: read disabled" };
      if (name === "read") {
        if (!inside(input.path)) {
          return { block: true, reason: "Aster: path outside workspace" };
        }
      } else if (input.path !== undefined && !inside(input.path)) {
        return { block: true, reason: "Aster: path outside workspace" };
      }
      return undefined;
    }

    if (name === "edit" || name === "write") {
      if (!allowWrite) return { block: true, reason: "Aster: write disabled" };
      const target = input.path;
      if (!inside(target)) {
        return { block: true, reason: "Aster: path outside workspace" };
      }
      let detail;
      if (name === "edit") {
        let edits = "";
        try {
          edits = JSON.stringify(input.edits);
        } catch {
          edits = "";
        }
        detail = `path ${target}\nedits ${clip(edits, 64 * 1024)}`;
      } else {
        detail = `path ${target}\ncontent\n${clip(input.content, 64 * 1024)}`;
      }
      if (!(await confirm(ctx, "Aster 审批 · 修改文件", detail))) {
        return { block: true, reason: "Aster: rejected by user" };
      }
      return undefined;
    }

    if (name === "bash" || name === "powershell") {
      if (!allowCommands) return { block: true, reason: "Aster: commands disabled" };
      const command = typeof input.command === "string" ? input.command : "";
      if (command.trim() === "") {
        return { block: true, reason: "Aster: invalid command" };
      }
      const detail =
        `允许后可能在只读沙箱外执行。请核对完整命令。\n\n工作目录  ${workspace}\n\n` +
        clip(command, 64 * 1024);
      if (!(await confirm(ctx, "Aster 审批 · 执行命令", detail))) {
        return { block: true, reason: "Aster: rejected by user" };
      }
      return undefined;
    }

    return { block: true, reason: "Aster: unsupported tool" };
  });
}
