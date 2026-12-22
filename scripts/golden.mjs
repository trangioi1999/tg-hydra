// Records what tg-gateway (TypeScript) answers for a set of inputs, so the Rust port can be
// compared with it: node --experimental-strip-types scripts/golden.mjs ../tg-gateway
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
const root = resolve(process.argv[2] ?? "../tg-gateway");
const load = (f) => import(pathToFileURL(resolve(root, "src", f)).href);
const P = await load("protocol.ts"), C = await load("context.ts"), S = await load("stream.ts"), K = await load("clients.ts");
const { threadKey } = await load("sessions.ts"), { responseKey } = await load("cache.ts"), { defaults } = await load("types.ts");
const { Assembler, LiveOutput } = await load("stream-text.ts");
const model = "claude-sonnet-4-5-20250929";
const read = { name: "Read", description: "Read a file", input_schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] } };
const odd = { name: "mcp__máy.chủ:" + "x".repeat(70), input_schema: { type: "object" } };
const dotted = { name: "my.tool", description: "dots" };
const user = (content) => ({ role: "user", content }), bot = (content) => ({ role: "assistant", content });
const use = (id, name = "Read", input = { path: "a.ts" }) => ({ type: "tool_use", id, name, input });
const res = (id, content = "ok", extra = {}) => ({ type: "tool_result", tool_use_id: id, content, ...extra });
const session = (rounds, size = 4000, prompts = []) => {
  const messages = [user("fix the bug")];
  for (let i = 0; i < rounds; i++) {
    messages.push(bot([{ type: "text", text: `step ${i}` }, use(`t${i}`, "Read", { path: `f${i}.ts`, note: "y".repeat(500), n: i })]));
    messages.push(user([res(`t${i}`, `${i}:` + "x".repeat(size))]));
    if (prompts.includes(i)) messages.push(bot("done"), user(`next task ${i}`));
  }
  return { model, system: "Sys.", tools: [read], messages };
};
const cases = [
  ["plain", "anthropic", { model, messages: [user("Xin chào")] }],
  ["system blocks", "anthropic", { model, system: [{ type: "text", text: "A" }, { type: "text", text: "B", cache_control: {} }], messages: [user([{ type: "text", text: "hi" }, { type: "text", text: "there" }])], stream: true, max_tokens: 10, temperature: 1, thinking: { type: "enabled" } }],
  ["tool round trip", "anthropic", { model, tools: [read, dotted, odd, read], messages: [user("go"), bot([{ type: "thinking", thinking: "x" }, { type: "text", text: "ok" }, use("a"), use("b", "my.tool", {}), use("c", odd.name, { x: 1 })]), user([res("a"), res("b", [{ type: "text", text: "one" }, { type: "image", source: {} }]), res("c", null, { is_error: true }), { type: "text", text: "continue" }])] }],
  ["unpaired tools become text", "anthropic", { model, messages: [user("go"), bot([use("a"), use("z", "Gone", { q: "w".repeat(5000) })]), user([res("a", "r".repeat(4100)), res("lost", "x", { is_error: true })])] }],
  ["duplicate ids", "anthropic", { model, tools: [read], messages: [user("go"), bot([use("a"), use("a")]), user([res("a"), res("a", "again")])] }],
  ["starts and ends with assistant", "anthropic", { model, messages: [bot("hello"), bot("again")] }],
  ["merged user turns", "anthropic", { model, messages: [user("a"), user("b"), { role: "system", content: "late" }, user("")] }],
  ["long tool docs", "anthropic", { model, tools: [{ ...read, description: "d".repeat(10001) }], messages: [user("x")] }],
  ["stop sequences", "anthropic", { model, stop_sequences: ["</b>", "</b>", "x"], messages: [user("x")] }],
  ["session", "anthropic", session(3)],
  ["openai", "openai", { model: "claude-haiku-4.5", stream: true, stream_options: { include_usage: true }, stop: "END", tools: [{ type: "function", function: { name: "f", description: "d", parameters: { type: "object" } } }], messages: [{ role: "system", content: "S" }, { role: "developer", content: "D" }, user("q"), { role: "assistant", content: null, tool_calls: [{ id: "c1", type: "function", function: { name: "f", arguments: "{\"a\":1}" } }] }, { role: "tool", tool_call_id: "c1", content: "42" }] }],
  ["tool lists", "anthropic", { model, tools: [read, { name: "Bash" }, { name: "mcp__gh__pr" }, { name: "mcp__gh__issue" }], messages: [user("x"), bot([use("a", "Bash", {})]), user([res("a")])] }, { toolAllowlist: ["Read", "mcp__*"], toolDenylist: ["*issue"] }],
  // Errors
  ["no messages", "anthropic", { model, messages: [] }], ["unknown model", "anthropic", { model: "gpt-4", messages: [user("x")] }],
  ["bad stream", "anthropic", { model, stream: "yes", messages: [user("x")] }], ["seed", "openai", { model, seed: 1, messages: [user("x")] }],
  ["n", "openai", { model, n: 2, messages: [user("x")] }], ["tool choice", "anthropic", { model, tool_choice: { type: "any" }, messages: [user("x")] }],
  ["max tokens", "anthropic", { model, max_tokens: 0, messages: [user("x")] }], ["image", "anthropic", { model, messages: [user([{ type: "image" }])] }],
  ["bad args", "openai", { model, messages: [user("x"), { role: "assistant", tool_calls: [{ id: "1", function: { name: "f", arguments: "{" } }] }] }],
  ["bad role", "anthropic", { model, messages: [{ role: "robot", content: "x" }] }], ["empty stop", "anthropic", { model, stop_sequences: [""], messages: [user("x")] }],
  ["schema", "anthropic", { model, tools: [{ name: "a", input_schema: [] }], messages: [user("x")] }], ["tool name", "anthropic", { model, tools: [{ name: "" }], messages: [user("x")] }],
  ["not an object", "anthropic", []],
];
const strip = (p) => { const x = structuredClone(p); delete x.conversationState.conversationId; return x; };
const out = { settings: defaults };
out.prepare = cases.map(([name, mode, body, over = {}]) => {
  const settings = { ...defaults, ...over };
  try {
    const p = P.prepare(body, mode, settings);
    return { name, mode, body, over, ok: { model: p.model, stream: p.stream, includeUsage: p.includeUsage, ignored: p.ignored, maxTokens: p.maxTokens ?? null, stopSequences: p.stopSequences, toolNames: Object.fromEntries(p.toolNames), toolSizes: p.toolSizes, payload: strip(p.payload), estimatedInput: p.estimatedInput } };
  } catch (e) { return { name, mode, body, over, error: { status: e.status, code: e.code, message: e.message } }; }
});
const conv = (body) => P.prepare(body, "anthropic", defaults).conversation;
out.context = [];
for (const [rounds, size, prompts] of [[3, 4000, []], [6, 4000, [2]], [10, 4000, [1, 4, 7]], [8, 150, [3]]]) {
  const body = session(rounds, size, prompts), c = conv(body);
  const clear = [{ triggerTokens: 1000, keepToolUses: 2, clearInputs: false }, { triggerTokens: 100, keepToolUses: 0, clearInputs: true }, { triggerTokens: 1e6, keepToolUses: 1, clearInputs: false }]
    .map((o) => ({ options: o, ...C.clearToolResults(c, o) }));
  const cuts = [3000, 100, 1e6].flatMap((keep) => [0, 2].map((from) => ({ keep, from, cut: C.chooseCut(c.turns, keep, from) })));
  const cut = cuts[0].cut;
  out.context.push({ body, clear, cuts, tokens: C.conversationTokens(c), history: C.historyTokens(c.turns), breakdown: C.contextBreakdown(c),
    hashes: await C.prefixHashes(c.turns), thread: await threadKey("subagent", c), responseKey: await responseKey(P.buildPayload(c), ["x"]),
    transcript: C.renderTranscript(c.turns, "OLD"), summary: cut ? C.applySummary(c.turns, cut, "SUMMARY") : null });
}
out.summaryRequest = C.summaryRequest("T");
out.names = ["ok-name", "a.b", "x".repeat(65), odd.name, "á".repeat(20)].map((n) => [n, P.kiroToolName(n)]);
out.models = [model, "claude-opus-4-1", "claude-sonnet-5.5", "gpt-4-20250101"].map((m) => [m, P.modelId(m)]);
const ev = (type, data) => ({ headers: { ":event-type": type }, data });
const flows = {
  text: [ev("assistantResponseEvent", { content: "Xin " }), ev("assistantResponseEvent", { content: "chào" }), ev("meteringEvent", { usage: 0.125 }), ev("contextUsageEvent", { contextUsagePercentage: 12.5 })],
  tool: [ev("assistantResponseEvent", { content: "Run" }), ev("toolUseEvent", { name: "my_tool", toolUseId: "u1" }), ev("toolUseEvent", { name: "my_tool", toolUseId: "u1", input: "{\"a\":" }), ev("toolUseEvent", { name: "my_tool", toolUseId: "u1", input: "1}" }), ev("toolUseEvent", { name: "my_tool", toolUseId: "u1", stop: true }), ev("messageMetadataEvent", { usage: { inputTokens: 9, outputTokens: 3 } })],
  stop: [ev("assistantResponseEvent", { content: "one <" }), ev("assistantResponseEvent", { content: "/b> two" }), ev("assistantResponseEvent", { content: "three" })],
  held: [ev("assistantResponseEvent", { content: "one <" })],
};
out.flows = Object.entries(flows).flatMap(([name, events]) => ["anthropic", "openai"].map((mode) => {
  const r = new P.Completion(77), f = new S.Formatter(mode, "id_1", "m"); f.created = 5;
  r.toolNames = new Map([["my_tool", "my.tool"]]);
  if (name === "stop" || name === "held") r.stopSequences = ["</b>"];
  let sse = f.start(r.inputTokens);
  for (const e of events) { const d = r.accept(e); if (d.text) sse += f.text(d.text); if (d.tool) sse += f.tool(d.tool); }
  const held = r.flush(); if (held) sse += f.text(held);
  r.validateEnd(); sse += f.finish(r, true);
  const pieces = []; new Assembler(); const live = new LiveOutput(); for (const part of sse.match(/[^]{1,37}/g)) live.append(part);
  return { name, mode, events, sse, json: f.json(r), live: live.since(0), errorEvent: f.error("boom") };
}));
out.clients = [["claude-cli/2.1.325 (external, cli)", {}], ["claude-cli/2.1 (external, claude-vscode)", {}], ["Cursor/1", {}], ["curl/8", {}], ["x", { "x-stainless-lang": "js", "anthropic-version": "1" }], ["x", { "x-title": "Roo Code" }], ["", {}]]
  .map(([ua, h]) => ({ headers: { "user-agent": ua, ...h }, client: K.detectClient(new Headers({ "user-agent": ua, ...h })) }));
const cc = "You are Claude Code, Anthropic's official CLI for Claude.", uuid = "0F8FAD5B-D9CB-469F-A165-70867728950E";
out.agents = [{ system: cc, tools: [read] }, { system: cc }, { system: [{ type: "text", text: "x [agent: Coder] y" }] }, { system: "You are a security monitor for autonomous AI coding agents" }, { system: "An agent for Claude Code" }, { messages: [{ role: "system", content: cc }], tools: [1] }, { system: "other" }, {}]
  .map((body) => ({ body, agent: K.detectAgent(body) }));
out.sessions = [[{ "x-claude-code-session-id": uuid }, {}], [{}, { metadata: { user_id: "user_x_account__session_" + uuid } }], [{}, { metadata: { user_id: JSON.stringify({ session_id: uuid }) } }], [{ "x-claude-code-session-id": "nope" }, { metadata: {} }]]
  .map(([headers, body]) => ({ headers, body, session: K.detectSession(new Headers(headers), body) }));
writeFileSync(new URL("../crates/hydra-core/tests/fixtures/golden.json", import.meta.url), JSON.stringify(out));
console.log("golden:", out.prepare.length, "requests,", out.context.length, "conversations,", out.flows.length, "streams");
