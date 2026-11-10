// Each connection's subscription, in the order they were made, as the functions' table would hold them.
//
//   node store.js --port <port>
const http = require("http");

const port = Number(process.argv[process.argv.indexOf("--port") + 1]);
const subscriptions = new Map();

http
  .createServer((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      const match = req.url.match(/^\/subscriptions(?:\/(.+))?$/);
      const id = match && match[1] ? decodeURIComponent(match[1]) : null;
      if (match && !id && req.method === "GET") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify(Object.fromEntries(subscriptions)));
      } else if (id && req.method === "PUT") {
        subscriptions.set(id, JSON.parse(body));
        res.writeHead(204).end();
      } else if (id && req.method === "DELETE") {
        subscriptions.delete(id);
        res.writeHead(204).end();
      } else {
        res.writeHead(404).end();
      }
    });
  })
  .listen(port);
