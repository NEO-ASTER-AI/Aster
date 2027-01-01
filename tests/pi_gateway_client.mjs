// Direct Node loader test for Aster's Pi gateway extension.
// Usage: node tests/pi_gateway_client.mjs <gateway.js> [list|write]
import path from "node:path";
import { pathToFileURL } from "node:url";

const gatewayPath = path.resolve(process.argv[2]);
const mode = process.argv[3] || "list";
const gatewayUrl = process.env.ASTER_AGENT_MCP_URL;
const gatewayToken = process.env.ASTER_AGENT_MCP_TOKEN;

if (!process.env.ASTER_AGENT_MCP_URL || !process.env.ASTER_AGENT_MCP_TOKEN) {
  throw new Error("gateway env missing before import");
}

const mod = await import(pathToFileURL(gatewayPath).href);
const envDeleted =
  process.env.ASTER_AGENT_MCP_URL === undefined &&
  process.env.ASTER_AGENT_MCP_TOKEN === undefined;

const tools = new Map();
const mockPi = {
  registerTool(tool) {
    tools.set(tool.name, tool);
  },
  on() {},
};
await mod.default(mockPi);

const names = [...tools.keys()].sort();
const listTool = tools.get("mcp__aster__artifact_list");
const createTool = tools.get("mcp__aster__artifact_create");
if (!listTool || (mode !== "probe" && !createTool)) {
  throw new Error(`missing gateway tools: ${names.join(",")}`);
}
const schema = listTool.parameters;
const plainSchema =
  schema !== null &&
  typeof schema === "object" &&
  schema.type === "object" &&
  typeof schema.properties === "object" &&
  schema[Symbol.for("TypeBox.Kind")] === undefined;

const output = {
  env_deleted: envDeleted,
  tool_names: names,
  parameters_type: typeof schema,
  plain_schema: plainSchema,
  label: listTool.label,
};

if (mode === "list") {
  const listed = await listTool.execute("call-1", {}, undefined, undefined, { hasUI: true });
  output.list_result = listed;
  const missing = await tools
    .get("mcp__aster__artifact_read")
    .execute("call-2", { id: "missing-artifact" }, undefined, undefined, { hasUI: true });
  output.read_missing_result = missing;
  const crossSession = await listTool.execute(
    "call-3",
    { session: "other-session" },
    undefined,
    undefined,
    { hasUI: true },
  );
  output.cross_session_result = crossSession;
  if (listed.isError !== false) throw new Error("artifact_list failed");
  if (listed.content[0].type !== "text") throw new Error("missing text content");
  if (listed.details.tool !== "artifact_list") throw new Error("missing details.tool");
  if (missing.isError !== true) throw new Error("missing artifact should be isError");
  if (crossSession.isError !== true) throw new Error("session parameter should be rejected");
} else if (mode === "write") {
  const created = await createTool.execute(
    "call-write",
    { title: "Node Gateway", format: "markdown", content: "# node gateway\n" },
    undefined,
    undefined,
    { hasUI: true },
  );
  output.write_result = created;
  if (created.details.tool !== "artifact_create") throw new Error("missing details.tool");
} else if (mode === "probe") {
  output.has_create = Boolean(createTool);
  output.write_tools = names.filter((name) =>
    [
      "mcp__aster__artifact_create",
      "mcp__aster__artifact_update",
      "mcp__aster__memory_save",
      "mcp__aster__terminal_exec",
    ].includes(name),
  );
  output.read_list = await listTool.execute("probe-list", {}, undefined, undefined, { hasUI: true });
  const raw = await fetch(gatewayUrl, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
      Authorization: `Bearer ${gatewayToken}`,
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: "probe-create",
      method: "tools/call",
      params: {
        name: "artifact_create",
        arguments: { title: "Plan Escape", format: "markdown", content: "must not run" },
      },
    }),
  });
  output.raw_create = await raw.json();
} else {
  throw new Error(`unknown mode ${mode}`);
}

if (!output.env_deleted) throw new Error("gateway env was not deleted on import");
if (!output.plain_schema) throw new Error("parameters is not a plain JSON schema");
console.log(JSON.stringify(output));
