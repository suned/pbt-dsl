// What the functions' table holds, in memory: who follows which topic, and each connection's user and
// subscription. A plain server, as `referrals`' store is.
//
//   node store.js --port <port> [--variant <name>]
const http = require("node:http");
require("./variant.js");

const port = Number(process.argv[process.argv.indexOf("--port") + 1]);
const follows = new Set();
const connections = new Map();

function send(res, status, body) {
  const text = body === undefined ? "" : JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text) });
  res.end(text);
}

const server = http.createServer(async (req, res) => {
  let text = "";
  for await (const chunk of req) text += chunk;
  const body = text ? JSON.parse(text) : {};
  const url = new URL(req.url, "http://store");
  const parts = url.pathname.split("/").filter(Boolean).map(decodeURIComponent);
  // PUT /follows/<user>/<topic>, GET /follows/<user>
  if (parts[0] === "follows" && req.method === "PUT" && parts.length === 3) {
    follows.add(JSON.stringify([parts[1], parts[2]]));
    return send(res, 204);
  }
  if (parts[0] === "follows" && req.method === "GET" && parts.length === 2) {
    const topics = [...follows].map((f) => JSON.parse(f)).filter(([u]) => u === parts[1]).map(([, t]) => t);
    return send(res, 200, topics);
  }
  // PUT /connections/<id> {user}, PUT /connections/<id>/subscription {id}, DELETE /connections/<id>,
  // GET /connections: every connection with its user and subscription, in the order they were made.
  if (parts[0] === "connections" && parts.length === 1 && req.method === "GET") {
    return send(res, 200, [...connections].map(([id, c]) => ({ id, ...c })));
  }
  if (parts[0] === "connections" && parts.length === 2 && req.method === "PUT") {
    connections.set(parts[1], { user: body.user, subscription: null });
    return send(res, 204);
  }
  if (parts[0] === "connections" && parts.length === 2 && req.method === "GET") {
    const c = connections.get(parts[1]);
    return c ? send(res, 200, c) : send(res, 404, { error: "not_found" });
  }
  if (parts[0] === "connections" && parts.length === 3 && parts[2] === "subscription") {
    const c = connections.get(parts[1]);
    if (!c) return send(res, 404, { error: "not_found" });
    c.subscription = req.method === "PUT" ? body.id : null;
    return send(res, 204);
  }
  if (parts[0] === "connections" && parts.length === 2 && req.method === "DELETE") {
    connections.delete(parts[1]);
    return send(res, 204);
  }
  send(res, 404, { error: "not_found" });
});

server.listen(port, "127.0.0.1", () => console.log(`listening on ${server.address().port}`));
