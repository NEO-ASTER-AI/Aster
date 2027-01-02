// Aster's Pi tool permission gate. With ASTER_PI_ACL_ENFORCED=0 (no [access]
// policy configured for the agent), permission modes follow Kettu's runtime
// gate: built-in tools stay declared and each call is allowed, confirmed or
// denied by tier. With ACL enforced, host ACL flags remain a hard ceiling.
import path from "node:path";

const MODES = new Set(["default", "accept-edits", "auto", "plan", "full-access"]);
const LS_FLAGS = new Set(["-l", "-a", "-la", "-al", "-h", "-1", "--long", "--all"]);
const GIT_READ_SUBCOMMANDS = new Set(["status", "diff", "log"]);
const GIT_READ_FLAGS = new Set([
  "--short",
  "--branch",
  "--porcelain",
  "--stat",
  "--name-only",
  "--name-status",
  "--cached",
  "--staged",
  "--oneline",
  "--decorate",
  "--no-color",
]);

export default function (pi) {
  const env = process.env;
  const aclEnforced = env.ASTER_PI_ACL_ENFORCED !== "0";
  const allowRead = env.ASTER_PI_ALLOW_READ === "1";
  const allowWrite = env.ASTER_PI_ALLOW_WRITE === "1";
  const allowCommands = env.ASTER_PI_ALLOW_COMMANDS === "1";
  const mode = MODES.has(env.ASTER_PI_PERMISSION_MODE)
    ? env.ASTER_PI_PERMISSION_MODE
    : "default";
  const workspace = env.ASTER_PI_WORKSPACE || "";
  const usableWorkspace = workspace !== "" && path.isAbsolute(workspace);

  const inside = (value) => {
    if (typeof value !== "string" || value.length === 0 || value.includes("\0")) {
      return false;
    }
    // Pi expands ~ and file:// URLs. Neither can be proven inside the workspace
    // by lexical resolution, so fail closed for the inside-workspace fast path.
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

  const sensitiveWrite = (value) => {
    if (typeof value !== "string") return true;
    const segments = value.toLowerCase().split(/[\\/]+/);
    if (segments.includes(".git") || segments.includes(".ssh")) return true;
    const base = segments[segments.length - 1] || "";
    if (
      base === ".env" ||
      base.startsWith(".env.") ||
      base === "id_rsa" ||
      base === "id_dsa" ||
      base === "id_ecdsa" ||
      base === "id_ed25519" ||
      base === "credentials" ||
      base === "credentials.json" ||
      base === "host.token"
    ) {
      return true;
    }
    return [".pem", ".key", ".p12", ".pfx"].some((ext) => base.endsWith(ext));
  };

  // Conservative deterministic subset of safe read-only shell commands for
  // `auto`. Anything with shell composition, redirection, quoting tricks or
  // unknown flags falls back to an explicit user confirmation.
  const safeCommand = (command) => {
    if (
      typeof command !== "string" ||
      command.length === 0 ||
      command.length > 4096 ||
      /[\0\r\n;&|><`$(){}!#\\'"~*?[\]]/.test(command)
    ) {
      return false;
    }
    const tokens = command.trim().split(/\s+/);
    if (tokens.length > 32) return false;
    if (tokens[0] === "pwd") return tokens.length === 1;
    if (tokens[0] === "ls" || tokens[0] === "dir") {
      return tokens.slice(1).every((arg) => LS_FLAGS.has(arg) || inside(arg));
    }
    if (tokens[0] === "git" && GIT_READ_SUBCOMMANDS.has(tokens[1])) {
      return tokens.slice(2).every((arg) => {
        if (GIT_READ_FLAGS.has(arg)) return true;
        if (/^-\d+$/.test(arg) || /^-n\d+$/.test(arg)) return true;
        return !arg.startsWith("-") && inside(arg);
      });
    }
    return false;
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
    // The gateway also scopes its catalog to read-only tools in plan mode.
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

    if (!aclEnforced && mode === "full-access") {
      return undefined;
    }

    if (name === "read" || name === "grep" || name === "find" || name === "ls") {
      if (aclEnforced) {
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
      const target =
        name === "read"
          ? input.path
          : input.path === undefined
            ? workspace
            : input.path;
      if (typeof target !== "string" || target.length === 0 || target.includes("\0")) {
        return { block: true, reason: "Aster: invalid path" };
      }
      const sensitive = sensitiveWrite(target);
      const autoRead =
        !sensitive && (mode === "auto" || mode === "plan" || inside(target));
      if (autoRead) return undefined;
      if (!(await confirm(ctx, "Aster 审批 · 读取文件", `路径  ${clip(target, 4096)}`))) {
        return { block: true, reason: "Aster: rejected by user" };
      }
      return undefined;
    }

    if (mode === "plan") {
      return {
        block: true,
        reason:
          "Plan mode is read-only. Use read-only tools to analyze and present a Markdown plan.",
      };
    }

    if (name === "edit" || name === "write") {
      const target = typeof input.path === "string" ? input.path : "";
      if (target.includes("\0")) {
        return { block: true, reason: "Aster: invalid path" };
      }
      if (aclEnforced) {
        if (!allowWrite) return { block: true, reason: "Aster: write disabled" };
        if (!inside(target)) {
          return { block: true, reason: "Aster: path outside workspace" };
        }
      } else if (target.length === 0) {
        return { block: true, reason: "Aster: invalid path" };
      }
      const autoEdit = aclEnforced
        ? mode === "full-access" ||
          ((mode === "accept-edits" || mode === "auto") && !sensitiveWrite(target))
        : (mode === "accept-edits" || mode === "auto") &&
          !sensitiveWrite(target) &&
          inside(target);
      if (autoEdit) return undefined;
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
      if (!aclEnforced) {
        const note = !inside(target)
          ? "目标在工作区外，请确认是否允许写入。\n\n"
          : sensitiveWrite(target)
            ? "目标属于敏感路径，请核对内容。\n\n"
            : "";
        detail = note + detail;
      }
      if (!(await confirm(ctx, "Aster 审批 · 修改文件", detail))) {
        return { block: true, reason: "Aster: rejected by user" };
      }
      return undefined;
    }

    if (name === "bash" || name === "powershell") {
      const command = typeof input.command === "string" ? input.command : "";
      if (command.trim() === "") {
        return { block: true, reason: "Aster: invalid command" };
      }
      if (aclEnforced) {
        if (!allowCommands) {
          return { block: true, reason: "Aster: commands disabled" };
        }
        if (mode === "full-access" || (mode === "auto" && safeCommand(command))) {
          return undefined;
        }
      } else if (mode === "auto" && safeCommand(command)) {
        return undefined;
      }
      const detail =
        `允许后可能在只读沙箱外执行。请核对完整命令。\n\n工作目录  ${workspace}\n\n` +
        clip(command, 64 * 1024);
      if (!(await confirm(ctx, "Aster 审批 · 执行命令", detail))) {
        return { block: true, reason: "Aster: rejected by user" };
      }
      return undefined;
    }

    if (aclEnforced) {
      return { block: true, reason: "Aster: unsupported tool" };
    }
    let args = "";
    try {
      args = JSON.stringify(input);
    } catch {
      args = "";
    }
    if (
      !(await confirm(
        ctx,
        "Aster 审批 · 其他工具",
        `工具  ${clip(name, 128)}\n\n参数\n${clip(args, 32 * 1024)}`
      ))
    ) {
      return { block: true, reason: "Aster: rejected by user" };
    }
    return undefined;
  });
}
