// The WebSocket API's function (ADR 0048): it speaks graphql-transport-ws to each client behind `$connect`,
// `$disconnect` and `$default`, sending everything through the Management API at CONNECTIONS_URL, since a
// function's result does not reach the client. It checks the ID token in `connection_init` itself
// (verify.js, with its variants), as the WebSocket API has no Cognito authorizer, and closes the
// connection of a client whose token it refuses.
//
//   ack-in-response  returns `connection_ack` as its result instead of posting it, which a unit test that
//                    calls the handler accepts and API Gateway never sends to the client
const { variant } = require("./variant.js");
const { verify } = require("./verify.js");

const store = process.env.STORE_URL;
const connections = process.env.CONNECTIONS_URL;

const at = (connection) => `${connections}/@connections/${encodeURIComponent(connection)}`;
const post = (connection, message) => fetch(at(connection), { method: "POST", body: JSON.stringify(message) });
const ours = (connection) => `${store}/connections/${encodeURIComponent(connection)}`;

exports.handler = async (event) => {
  const { routeKey, connectionId } = event.requestContext;
  if (routeKey === "$connect") {
    const wanted = (event.headers?.["Sec-WebSocket-Protocol"] ?? "").split(",").map((p) => p.trim());
    if (!wanted.includes("graphql-transport-ws")) return { statusCode: 400 };
    return { statusCode: 200, headers: { "Sec-WebSocket-Protocol": "graphql-transport-ws" } };
  }
  if (routeKey === "$disconnect") {
    await fetch(ours(connectionId), { method: "DELETE" });
    return { statusCode: 200 };
  }
  const message = JSON.parse(event.body);
  switch (message.type) {
    case "connection_init": {
      const user = await verify(message.payload?.authorization);
      if (user === null) {
        await fetch(at(connectionId), { method: "DELETE" });
        return { statusCode: 403 };
      }
      await fetch(ours(connectionId), { method: "PUT", body: JSON.stringify({ user }) });
      if (variant === "ack-in-response") {
        return { statusCode: 200, body: JSON.stringify({ type: "connection_ack" }) };
      }
      await post(connectionId, { type: "connection_ack" });
      break;
    }
    case "ping":
      await post(connectionId, { type: "pong" });
      break;
    case "subscribe": {
      const known = await fetch(ours(connectionId));
      if (!known.ok) {
        await fetch(at(connectionId), { method: "DELETE" });
        break;
      }
      await fetch(`${ours(connectionId)}/subscription`, { method: "PUT", body: JSON.stringify({ id: message.id }) });
      break;
    }
    case "complete":
      await fetch(`${ours(connectionId)}/subscription`, { method: "DELETE" });
      break;
  }
  return { statusCode: 200 };
};
