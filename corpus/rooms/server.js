// Chat rooms over GraphQL with subscriptions, served by Apollo Server and graphql-ws (SPEC.md). Each
// planted bug is one branch on the variant name.
//
//   node server.js --port <n> [--variant <name>]

import { ApolloServer } from "@apollo/server";
import { ApolloServerPluginDrainHttpServer } from "@apollo/server/plugin/drainHttpServer";
import { expressMiddleware } from "@as-integrations/express5";
import { makeExecutableSchema } from "@graphql-tools/schema";
import express from "express";
import { GraphQLError } from "graphql";
import { useServer } from "graphql-ws/use/ws";
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { WebSocketServer } from "ws";

export const VARIANTS = [
  "correct",
  "foreign-subscribe",
  "first-missing",
  "heard-after-close",
  "double-delivery",
  "stale-edit",
  "delete-keeps-open",
];

const typeDefs = readFileSync(new URL("./schema.graphql", import.meta.url), "utf8");

function parseArgs(argv) {
  const args = { port: null, variant: "correct" };
  for (let i = 0; i < argv.length; i += 2) {
    if (argv[i] === "--port") args.port = Number(argv[i + 1]);
    else if (argv[i] === "--variant") args.variant = argv[i + 1];
    else throw new Error(`unknown argument ${argv[i]}`);
  }
  if (!Number.isInteger(args.port)) throw new Error("--port <n> is required");
  if (!VARIANTS.includes(args.variant)) throw new Error(`unknown variant ${args.variant}`);
  return args;
}

function error(code, message, status) {
  const extensions = status ? { code, http: { status } } : { code };
  return new GraphQLError(message, { extensions });
}

// The viewer is the user named by `Bearer <name>`, from the `Authorization` header of a request, or the
// `authorization` of a WebSocket's connection_init payload.
function viewerOf(authorization) {
  const match = /^Bearer ([a-z]{1,16})$/.exec(authorization ?? "");
  return match ? match[1] : null;
}

// A subscription's events, as an async iterator that graphql-js maps to results. `listener.push` queues an
// event, `listener.end` ends it, and the iterator's `return` is how a client's `complete` stops it.
function listen(variant, viewer, register, unregister) {
  const queue = [];
  let waiting = null;
  let done = false;
  let dropped = false;
  const settle = (result) => {
    const w = waiting;
    waiting = null;
    w(result);
  };
  const listener = {
    viewer,
    push(message) {
      if (done) return;
      if (variant === "first-missing" && !dropped) {
        dropped = true;
        return;
      }
      if (waiting) settle({ value: message, done: false });
      else queue.push(message);
    },
    end() {
      done = true;
      if (waiting) settle({ value: undefined, done: true });
    },
  };
  register(listener);
  return {
    [Symbol.asyncIterator]() {
      return this;
    },
    next() {
      if (queue.length) return Promise.resolve({ value: queue.shift(), done: false });
      if (done) return Promise.resolve({ value: undefined, done: true });
      return new Promise((resolve) => {
        waiting = resolve;
      });
    },
    return() {
      if (variant !== "heard-after-close") {
        unregister(listener);
        listener.end();
      }
      return Promise.resolve({ value: undefined, done: true });
    },
  };
}

function makeResolvers(variant) {
  const rooms = new Map(); // id -> {id, name, owner}
  const messages = new Map(); // id -> {id, text, room}
  const listeners = new Map(); // room id -> [listener]
  let nextRoom = 1;
  let nextMessage = 1;

  // A room the viewer owns.
  const ownRoom = (viewer, id) => {
    const r = rooms.get(id);
    return r && r.owner === viewer ? r : null;
  };

  const text = (value, field, longest) => {
    if (value.length < 1 || [...value].length > longest) {
      throw error("BAD_USER_INPUT", `${field} must be 1 to ${longest} characters`);
    }
  };

  const publish = (roomId, message) => {
    for (const l of listeners.get(roomId) ?? []) l.push({ messageChanged: { ...message } });
  };

  return {
    Query: {
      room: (_, { id }, { viewer }) => ownRoom(viewer, id),
    },
    Mutation: {
      createRoom: (_, { name }, { viewer }) => {
        text(name, "name", 50);
        const r = { id: `r${nextRoom++}`, name, owner: viewer };
        rooms.set(r.id, r);
        return r;
      },
      post: (_, { room, text: body }, { viewer }) => {
        if (!ownRoom(viewer, room)) throw error("NOT_FOUND", `room ${room} not found`);
        text(body, "text", 100);
        const m = { id: `m${nextMessage++}`, text: body, room };
        messages.set(m.id, m);
        publish(room, m);
        return m;
      },
      edit: (_, { message, text: body }, { viewer }) => {
        const m = messages.get(message);
        if (!m || !ownRoom(viewer, m.room)) {
          throw error("NOT_FOUND", `message ${message} not found`);
        }
        text(body, "text", 100);
        if (variant === "stale-edit") publish(m.room, m);
        m.text = body;
        if (variant !== "stale-edit") publish(m.room, m);
        return m;
      },
      deleteRoom: (_, { room }, { viewer }) => {
        if (!ownRoom(viewer, room)) return false;
        rooms.delete(room);
        for (const [id, m] of messages) if (m.room === room) messages.delete(id);
        if (variant !== "delete-keeps-open") {
          for (const l of listeners.get(room) ?? []) l.end();
          listeners.delete(room);
        }
        return true;
      },
    },
    Subscription: {
      messageChanged: {
        subscribe: (_, { room }, { viewer }) => {
          const r = rooms.get(room);
          const allowed = variant === "foreign-subscribe" ? r : ownRoom(viewer, room);
          if (!allowed) throw error("NOT_FOUND", `room ${room} not found`);
          const register = (l) => {
            const list = listeners.get(room) ?? [];
            // The viewer's earlier subscriptions to the room are registered again.
            if (variant === "double-delivery") list.push(...list.filter((o) => o.viewer === viewer));
            list.push(l);
            listeners.set(room, list);
          };
          const unregister = (l) => {
            const list = (listeners.get(room) ?? []).filter((o) => o !== l);
            listeners.set(room, list);
          };
          return listen(variant, viewer, register, unregister);
        },
      },
    },
  };
}

async function main() {
  let args;
  try {
    args = parseArgs(process.argv.slice(2));
  } catch (e) {
    console.error(e.message);
    process.exit(2);
  }
  const schema = makeExecutableSchema({ typeDefs, resolvers: makeResolvers(args.variant) });
  const app = express();
  const httpServer = createServer(app);
  const wsServer = new WebSocketServer({ server: httpServer, path: "/graphql" });
  const wsCleanup = useServer(
    {
      schema,
      // A connection without a viewer is refused before any subscription.
      onConnect: (ctx) => viewerOf(ctx.connectionParams?.authorization) !== null,
      context: (ctx) => ({ viewer: viewerOf(ctx.connectionParams?.authorization) }),
    },
    wsServer,
  );
  const server = new ApolloServer({
    schema,
    includeStacktraceInErrorResponses: false,
    plugins: [
      ApolloServerPluginDrainHttpServer({ httpServer }),
      {
        async serverWillStart() {
          return {
            async drainServer() {
              await wsCleanup.dispose();
            },
          };
        },
      },
    ],
  });
  await server.start();
  app.use(
    "/graphql",
    express.json(),
    expressMiddleware(server, {
      context: async ({ req }) => {
        const viewer = viewerOf(req.headers.authorization);
        if (viewer === null) throw error("UNAUTHENTICATED", "no valid Authorization header", 401);
        return { viewer };
      },
    }),
  );
  httpServer.listen(args.port, "127.0.0.1", () => {
    console.log(`listening on ${httpServer.address().port}`);
  });
}

main();
