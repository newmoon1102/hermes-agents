// Mock Hermes API server for manual QA. Node only, no dependencies.
// Env: MOCK_PORT (8642), MOCK_KEY (test-key), MOCK_MODE (ok|401|409|429|slow|drop).
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dir = path.dirname(fileURLToPath(import.meta.url));
const fx = (n) => JSON.parse(fs.readFileSync(path.join(dir, "fixtures", n), "utf8"));
const PORT = Number(process.env.MOCK_PORT || 8642);
const KEY = process.env.MOCK_KEY || "test-key";
const MODE = process.env.MOCK_MODE || "ok";

const json = (res, code, body) => {
  res.writeHead(code, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
};
const chunk = (text, fin) => ({
  id: "chatcmpl-mock", object: "chat.completion.chunk", model: "hermes-agent",
  choices: [{ index: 0, delta: fin ? {} : { content: text }, finish_reason: fin ? "stop" : null }],
});

const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://127.0.0.1");
  const p = url.pathname;
  if (p === "/health") return json(res, 200, { status: "ok" });
  if (req.headers.authorization !== `Bearer ${KEY}`) return json(res, 401, { error: "unauthorized" });
  if (req.method === "GET") {
    if (p === "/v1/models") return json(res, 200, fx("models.json"));
    if (p === "/api/sessions") return json(res, 200, { items: fx("sessions.json").items });
    let m = p.match(/^\/api\/sessions\/([^/]+)\/messages$/);
    if (m) {
      const msgs = fx("sessions.json").messages[decodeURIComponent(m[1])];
      return msgs ? json(res, 200, { items: msgs }) : json(res, 404, { error: "not found" });
    }
    if (p === "/api/jobs") return json(res, 200, fx("jobs.json"));
    if (p === "/v1/skills") return json(res, 200, fx("skills.json"));
    return json(res, 404, { error: "not found" });
  }
  if (req.method === "POST" && p === "/v1/chat/completions") {
    req.resume();
    if (MODE === "401") return json(res, 401, { error: "unauthorized" });
    if (MODE === "409") return json(res, 409, { error: "session owned by another client" });
    if (MODE === "429") return json(res, 429, { error: "busy" });
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    res.write(": keepalive\n\n");
    res.write(`event: hermes.tool.progress\ndata: ${JSON.stringify({ tool: "mock", status: "running" })}\n\n`);
    const parts = ["Xin", " chào", "!"];
    const delay = MODE === "slow" ? 5000 : 150;
    let i = 0;
    const timer = setInterval(() => {
      if (MODE === "drop" && i === 1) { clearInterval(timer); return res.socket.destroy(); }
      if (i < parts.length) res.write(`data: ${JSON.stringify(chunk(parts[i++], false))}\n\n`);
      else {
        clearInterval(timer);
        res.write(`data: ${JSON.stringify(chunk("", true))}\n\n`);
        res.write("data: [DONE]\n\n");
        res.end();
      }
    }, delay);
    res.on("close", () => clearInterval(timer));
    return;
  }
  json(res, 404, { error: "not found" });
});

server.listen(PORT, "127.0.0.1", () =>
  console.log(`hermes-mock listening on http://127.0.0.1:${PORT} (mode=${MODE})`));
