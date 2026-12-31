// Aster agent tool gateway extension for Pi. Reads the scoped bearer token
// from the process environment, deletes it immediately so Pi's own bash/edit
// children cannot inherit it, then registers every gateway tool as
// `mcp__aster__<name>` so the model can call Aster workbench tools.
import { createHash } from "node:crypto";

const url = process.env.ASTER_AGENT_MCP_URL || "";
const token = process.env.ASTER_AGENT_MCP_TOKEN || "";
delete process.env.ASTER_AGENT_MCP_URL;
delete process.env.ASTER_AGENT_MCP_TOKEN;

const PREFIX = "mcp__aster__";
const MAX_NAME = 64;

function publicName(raw) {
  const clean = (PREFIX + raw).replace(/[^A-Za-z0-9_-]/g, "_");
  if (clean.length <= MAX_NAME) return clean;
  const hash = createHash("sha256").update(raw).digest("hex").slice(0, 8);
  return clean.slice(0, MAX_NAME - 9) + "_" + hash;
}

function schemaOf(tool) {
  const schema = tool && tool.inputSchema;
  if (schema && typeof schema === "object" && !Array.isArray(schema)) {
    return schema;
  }
  return { type: "object", properties: {}, additionalProperties: true };
}

async function rpc(method, params, signal) {
  const res = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
      Authorization: `Bearer ${token}`,
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: Date.now() + Math.random(),
      method,
      params,
    }),
    signal,
  });
  if (!res.ok) {
    throw new Error(`Aster gateway HTTP ${res.status}`);
  }
  const message = await res.json();
  if (message && message.error) {
    throw new Error(message.error.message || "Aster gateway error");
  }
  return message ? message.result : undefined;
}

function textOf(result) {
  const blocks = (result && Array.isArray(result.content) && result.content) || [];
  const parts = [];
  for (const block of blocks) {
    if (block && block.type === "text" && typeof block.text === "string") {
      parts.push(block.text);
    } else if (block && typeof block.type === "string") {
      parts.push(`[${block.type} omitted]`);
    }
  }
  const text = parts.join("\n");
  return text || "(empty)";
}

export default async function (pi) {
  if (!url || !token) return;
  let tools = [];
  try {
    await rpc(
      "initialize",
      {
        protocolVersion: "2025-11-25",
        capabilities: {},
        clientInfo: { name: "Aster-Pi", version: "1" },
      },
      AbortSignal.timeout(3000),
    );
    await fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
        Authorization: `Bearer ${token}`,
      },
      body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }),
      signal: AbortSignal.timeout(3000),
    }).catch(() => {});
    const listed = await rpc("tools/list", {}, AbortSignal.timeout(5000));
    tools = (listed && Array.isArray(listed.tools) && listed.tools) || [];
  } catch {
    return;
  }
  const seen = new Set();
  for (const tool of tools) {
    if (!tool || typeof tool.name !== "string" || tool.name.length === 0) continue;
    let name = publicName(tool.name);
    if (seen.has(name)) {
      const hash = createHash("sha256").update(tool.name).digest("hex").slice(0, 8);
      name = name.slice(0, MAX_NAME - 9) + "_" + hash;
    }
    seen.add(name);
    pi.registerTool({
      name,
      label: tool.name,
      description: typeof tool.description === "string" ? tool.description : "",
      parameters: schemaOf(tool),
      // The caller (Pi) owns cancellation; approval waits are bounded by the
      // server deadline so a short client timeout would abandon live work.
      execute: async (toolCallId, params, signal) => {
        try {
          const result = await rpc(
            "tools/call",
            { name: tool.name, arguments: params && typeof params === "object" ? params : {} },
            signal,
          );
          return {
            content: [{ type: "text", text: textOf(result) }],
            details: { tool: tool.name },
            isError: Boolean(result && result.isError === true),
          };
        } catch (error) {
          return {
            content: [
              {
                type: "text",
                text: `Aster tool failed: ${error && error.message ? error.message : String(error)}`,
              },
            ],
            details: { tool: tool.name },
            isError: true,
          };
        }
      },
    });
  }
}
