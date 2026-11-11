// Checks the notices corpus entry itself, not the framework (ADR 0006).
//
// Every minimal case in expected.json is replayed against the correct variant and against its bug. The
// correct variant must answer the failing step as `failure.expected` says, and the bug as
// `failure.observed` says. The check plays what is around the functions: API Gateway, which invokes `api`
// with payload format 1.0 and the authorizer's claims as text, reads its response as a REST API does,
// invokes `socket` for each WebSocket's `$connect`, messages and `$disconnect`, and serves the Management
// API; Cognito, which signs ID tokens with RS256 keys of its own, serves them at the pool's issuer, and
// forges tokens with one defect; and SQS, which delivers a notice to `publisher`. `store` runs as its own
// process.
//
// Steps name what earlier steps made: `t0` is the first token issued or forged, `subscription#0` the first
// subscription that came into effect, and `message#0` the first notice sent.
//
//   node test_variants.js
const assert = require("node:assert");
const { spawn, execFileSync } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const HERE = __dirname;
const MANIFEST = JSON.parse(fs.readFileSync(path.join(HERE, "expected.json"), "utf8"));

const POOL = "eu-west-1_notices";
const OTHER_POOL = "eu-west-1_OTHERPOOL";
const ORIGIN = "https://cognito-idp.eu-west-1.amazonaws.com";
const CONNECTIONS = "http://ws.execute-api.test";

function parent() {
  let checked = 0;
  for (const [name, v] of Object.entries(MANIFEST.variants)) {
    if (v.violation === null) continue;
    for (const [variant, want] of [
      ["correct", v.failure.expected],
      [name, v.failure.observed],
    ]) {
      const out = execFileSync(process.execPath, [__filename, "--case", name, "--variant", variant], {
        encoding: "utf8",
      });
      const outcomes = JSON.parse(out);
      const got = outcomes[v.failure.step];
      assert.ok(matches(got, want), `${name}, against ${variant}: step ${v.failure.step} is ${JSON.stringify(got)}, not ${JSON.stringify(want)}`);
      checked++;
    }
  }
  console.log(`ok: ${checked} replays`);
}

// Whether an outcome has every field the manifest records: errors by their `path` and `extensions`, and a
// refusal by being one.
function matches(got, want) {
  return Object.entries(want).every(([k, w]) => {
    if (k === "refused") return got.refused !== undefined;
    if (k === "errors") return JSON.stringify(normalise(got.errors ?? [])) === JSON.stringify(w);
    return JSON.stringify(got[k]) === JSON.stringify(w);
  });
}

const normalise = (errors) => errors.map((e) => Object.fromEntries(["path", "extensions"].filter((k) => k in e).map((k) => [k, e[k]])));

async function child() {
  const name = process.argv[process.argv.indexOf("--case") + 1];
  const steps = MANIFEST.variants[name].minimal_case;

  // store, as a process of its own.
  const store = spawn(process.execPath, [path.join(HERE, "store.js"), "--port", "0"], { stdio: ["ignore", "pipe", "inherit"] });
  const port = await new Promise((resolve) => {
    store.stdout.once("data", (d) => resolve(Number(String(d).match(/listening on (\d+)/)[1])));
  });
  process.env.STORE_URL = `http://127.0.0.1:${port}`;
  process.env.CONNECTIONS_URL = CONNECTIONS;
  process.env.USER_POOL_ID = POOL;
  process.env.CLIENT_ID = "notices-app";

  const cognito = new Cognito();
  const gateway = new Gateway();
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    url = String(url);
    if (url.startsWith(ORIGIN)) return cognito.serve(url);
    if (url.startsWith(CONNECTIONS)) return gateway.manage(url, init);
    return realFetch(url, init);
  };
  const api = require("./api.js");
  const socket = require("./socket.js");
  const publisher = require("./publisher.js");
  gateway.socket = socket.handler;

  const tokens = [];
  const subscriptions = [];
  const messages = [];
  const outcomes = [];
  for (const s of steps) {
    const token = () => tokens[Number(s.token.slice(1))];
    switch (s.op) {
      case "register":
        outcomes.push({ created: cognito.register(s.user, s.verified) });
        break;
      case "sign_in":
      case "sign_in_elsewhere": {
        const t = cognito.signIn(s.user, s.op === "sign_in" ? "notices-app" : "notices-admin");
        tokens.push(t);
        outcomes.push({ token: `t${tokens.length - 1}` });
        break;
      }
      case "forge":
        tokens.push(cognito.forge(token(), s.defect));
        outcomes.push({ token: `t${tokens.length - 1}` });
        break;
      case "follow": {
        const query = "mutation($topic: String!) { follow(topic: $topic) }";
        const r = await gateway.rest(api.handler, cognito, token(), JSON.stringify({ query, variables: { topic: s.topic } }));
        const body = JSON.parse(r.body);
        outcomes.push({ status: r.status, data: body.data ?? null, errors: body.errors ?? [] });
        break;
      }
      case "send_invalid": {
        const r = await gateway.rest(api.handler, cognito, token(), s.body);
        outcomes.push({ status: r.status, body: JSON.parse(r.body) });
        break;
      }
      case "subscribe": {
        const client = await gateway.subscribe(token());
        if (client.acknowledged) {
          subscriptions.push(client);
          outcomes.push({ subscription: `subscription#${subscriptions.length - 1}` });
        } else {
          outcomes.push({ refused: "no connection_ack came" });
        }
        break;
      }
      case "leave": {
        const client = subscriptions[Number(s.subscription.split("#")[1])];
        await gateway.leave(client, s.disconnect);
        outcomes.push({});
        break;
      }
      case "notice":
        messages.push({ topic: s.topic, text: s.text });
        outcomes.push({ message: `message#${messages.length - 1}` });
        break;
      case "deliver": {
        let deleted = true;
        for (const m of s.messages) {
          const notice = messages[Number(m.split("#")[1])];
          try {
            await publisher.handler({ Records: [{ messageId: m, body: JSON.stringify(notice) }] });
          } catch {
            deleted = false;
          }
        }
        outcomes.push({ deleted });
        break;
      }
      default:
        throw new Error(`unknown op ${s.op}`);
    }
  }
  store.kill();
  process.stdout.write(JSON.stringify(outcomes));
}

const b64 = (v) => Buffer.from(typeof v === "string" ? v : JSON.stringify(v)).toString("base64url");

// Cognito: one pool with RS256 keys, another pool's keys for a token `forge` says is another pool's.
class Cognito {
  constructor() {
    this.keys = {};
    for (const pool of [POOL, OTHER_POOL]) {
      const { privateKey, publicKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
      const kid = `${pool}-key`;
      this.keys[pool] = { kid, privateKey, jwk: { ...publicKey.export({ format: "jwk" }), kid, alg: "RS256", use: "sig" } };
    }
    this.users = new Map();
  }

  register(name, verified) {
    if (this.users.has(name)) return false;
    this.users.set(name, verified);
    return true;
  }

  sign(pool, claims) {
    const k = this.keys[pool];
    const input = `${b64({ kid: k.kid, alg: "RS256" })}.${b64(claims)}`;
    return `${input}.${crypto.sign("RSA-SHA256", Buffer.from(input), k.privateKey).toString("base64url")}`;
  }

  signIn(name, client) {
    const now = Math.floor(Date.now() / 1000);
    return this.sign(POOL, {
      sub: name,
      iss: `${ORIGIN}/${POOL}`,
      "cognito:username": name,
      aud: client,
      token_use: "id",
      iat: now,
      exp: now + 3600,
      email: `${name}@example.com`,
      email_verified: this.users.get(name) === "true",
    });
  }

  forge(token, defect) {
    const [h, c, s] = token.split(".");
    const claims = JSON.parse(Buffer.from(c, "base64url"));
    switch (defect) {
      case "claim changed":
        return `${h}.${b64({ ...claims, exp: claims.exp + 86400 })}.${s}`;
      case "alg none":
        return `${b64({ kid: this.keys[POOL].kid, alg: "none" })}.${b64(claims)}.`;
      case "another pool":
        return this.sign(OTHER_POOL, { ...claims, iss: `${ORIGIN}/${OTHER_POOL}` });
      default:
        throw new Error(`unknown defect ${defect}`);
    }
  }

  // What a REST API's Cognito authorizer accepts: an ID token of the pool, for one of its clients, signed
  // with its key and not expired. Its claims as text.
  authorize(token) {
    const parts = (token ?? "").split(".");
    if (parts.length !== 3) return null;
    let header, claims;
    try {
      header = JSON.parse(Buffer.from(parts[0], "base64url"));
      claims = JSON.parse(Buffer.from(parts[1], "base64url"));
    } catch {
      return null;
    }
    const k = this.keys[POOL];
    const signed =
      header.alg === "RS256" &&
      header.kid === k.kid &&
      crypto.verify("RSA-SHA256", Buffer.from(`${parts[0]}.${parts[1]}`), crypto.createPublicKey({ key: k.jwk, format: "jwk" }), Buffer.from(parts[2], "base64url"));
    const ok =
      signed &&
      claims.iss === `${ORIGIN}/${POOL}` &&
      claims.token_use === "id" &&
      ["notices-app", "notices-admin"].includes(claims.aud) &&
      claims.exp > Date.now() / 1000;
    return ok ? Object.fromEntries(Object.entries(claims).map(([n, v]) => [n, typeof v === "string" ? v : JSON.stringify(v)])) : null;
  }

  serve(url) {
    const pool = Object.keys(this.keys).find((p) => url === `${ORIGIN}/${p}/.well-known/jwks.json`);
    if (!pool) return new Response("{}", { status: 404 });
    return new Response(JSON.stringify({ keys: [this.keys[pool].jwk] }), { status: 200 });
  }
}

// API Gateway: the REST API with its authorizer, and the WebSocket API with its Management API.
class Gateway {
  constructor() {
    this.connections = new Map();
    this.made = 0;
  }

  async rest(handler, cognito, token, body) {
    const claims = cognito.authorize(token);
    if (claims === null) return { status: 401, body: JSON.stringify({ message: "Unauthorized" }) };
    const event = {
      resource: "/{proxy+}",
      path: "/graphql",
      httpMethod: "POST",
      headers: { Authorization: token, "Content-Type": "application/json" },
      pathParameters: { proxy: "graphql" },
      requestContext: { stage: "default", authorizer: { claims } },
      body,
      isBase64Encoded: false,
    };
    let r;
    try {
      r = await handler(event);
    } catch {
      return { status: 502, body: JSON.stringify({ message: "Internal server error" }) };
    }
    if (!r || !Number.isInteger(r.statusCode)) {
      return { status: 502, body: JSON.stringify({ message: "Internal server error" }) };
    }
    return { status: r.statusCode, body: r.body ?? "" };
  }

  context(id, routeKey) {
    return { requestContext: { routeKey, connectionId: id, stage: "default", domainName: "ws.execute-api.test" } };
  }

  // A client opens a WebSocket, sends `connection_init` with the token and, once acknowledged,
  // `subscribe`. A function's result is not sent to it.
  async subscribe(token) {
    const id = `c${this.made++}=`;
    const connect = await this.socket({ ...this.context(id, "$connect"), headers: { "Sec-WebSocket-Protocol": "graphql-transport-ws" } });
    if (!(connect?.statusCode >= 200 && connect.statusCode < 300)) return { acknowledged: false };
    const client = { id, open: true, received: [] };
    this.connections.set(id, client);
    await this.socket({ ...this.context(id, "$default"), body: JSON.stringify({ type: "connection_init", payload: { authorization: token } }) });
    client.acknowledged = client.open && client.received.some((m) => m.type === "connection_ack");
    if (client.acknowledged) {
      const subscribe = { id: "1", type: "subscribe", payload: { query: "subscription { noticePosted { topic text } }" } };
      await this.socket({ ...this.context(id, "$default"), body: JSON.stringify(subscribe) });
    }
    return client;
  }

  // The client goes away; `$disconnect` comes, unless it is left out.
  async leave(client, disconnect) {
    client.open = false;
    if (disconnect) await this.socket(this.context(client.id, "$disconnect"));
  }

  manage(url, init) {
    const id = decodeURIComponent(url.slice(`${CONNECTIONS}/@connections/`.length));
    const client = this.connections.get(id);
    if (!client || !client.open) return new Response(JSON.stringify({ message: null }), { status: 410 });
    if ((init.method ?? "GET") === "POST") client.received.push(JSON.parse(init.body));
    if (init.method === "DELETE") client.open = false;
    return new Response(null, { status: init.method === "DELETE" ? 204 : 200 });
  }
}

// Run as a child for one case and one variant: replay it and print each step's outcome.
if (process.argv.includes("--case")) {
  child().catch((e) => {
    console.error(e);
    process.exit(1);
  });
} else {
  parent();
}
