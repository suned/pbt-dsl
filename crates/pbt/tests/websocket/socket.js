// The WebSocket API's function (ADR 0048): it speaks graphql-transport-ws to each client, posting what it
// sends through the Management API at CONNECTIONS_URL, and keeps each connection's subscription in the
// store at STORE_URL.
//
//   node socket.js [--variant <name>]
//
//   ack-in-response  returns `connection_ack` as its result instead of posting it, which a unit test that
//                    calls the handler accepts and API Gateway never sends to the client
const serve = require("./runtime.js");

const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const store = process.env.STORE_URL;

async function post(connection, message) {
  const r = await fetch(`${process.env.CONNECTIONS_URL}/@connections/${encodeURIComponent(connection)}`, {
    method: "POST",
    body: JSON.stringify(message),
  });
  return r.status;
}

serve(async (event) => {
  const { routeKey, connectionId } = event.requestContext;
  if (routeKey === "$connect") {
    return { statusCode: 200, headers: { "Sec-WebSocket-Protocol": "graphql-transport-ws" } };
  }
  if (routeKey === "$disconnect") {
    await fetch(`${store}/subscriptions/${encodeURIComponent(connectionId)}`, { method: "DELETE" });
    return { statusCode: 200 };
  }
  const message = JSON.parse(event.body);
  switch (message.type) {
    case "connection_init":
      if (variant === "ack-in-response") {
        return { statusCode: 200, body: JSON.stringify({ type: "connection_ack" }) };
      }
      await post(connectionId, { type: "connection_ack" });
      break;
    case "ping":
      await post(connectionId, { type: "pong" });
      break;
    case "subscribe":
      await fetch(`${store}/subscriptions/${encodeURIComponent(connectionId)}`, {
        method: "PUT",
        body: JSON.stringify({ id: message.id }),
      });
      break;
    case "complete":
      await fetch(`${store}/subscriptions/${encodeURIComponent(connectionId)}`, { method: "DELETE" });
      break;
  }
  return { statusCode: 200 };
});
