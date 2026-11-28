// A people service over HTTP (ADR 0063): people are added, and asked after. It needs no packages.
//
//   node people.js --port <port> [--variant <name>]
//
//   created   answers an addition with 201
const http = require("node:http");
const arg = (name, otherwise) => {
  const at = process.argv.indexOf(name);
  return at > 0 ? process.argv[at + 1] : otherwise;
};
const variant = arg("--variant", "correct");
const persons = new Set();

http
  .createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", () => {
      const { userId } = JSON.parse(body || "{}");
      if (req.url === "/add") {
        persons.add(userId);
        res.writeHead(variant === "created" ? 201 : 200, { "Content-Type": "application/json" });
        res.end("{}");
      } else if (persons.has(userId)) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ found: true }));
      } else {
        res.writeHead(404);
        res.end();
      }
    });
  })
  .listen(Number(arg("--port", "8081")), "127.0.0.1");
