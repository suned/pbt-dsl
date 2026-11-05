// The shop's orders: the `checkout` service of the `shop` entry (../SPEC.md). It reserves stock with the
// inventory service and charges the customer with the payments service, both over HTTP, with Node's own
// `http` and `fetch` and no packages. Every service of the entry accepts every variant of the entry, and
// each planted bug is one branch on the variant name in the service it belongs to.
//
//   node server.js --port <n> --inventory http://<host>:<port> --payments http://<host>:<port> [--variant <name>]

import { createServer } from "node:http";

export const VARIANTS = [
  "correct",
  "no-release-on-refusal",
  "stale-price",
  "charge-unit-price",
  "oversell",
  "exact-balance-declined",
  "refund-not-idempotent",
  "retry-new-key",
];

const TEXT = /^[A-Za-z0-9_-]{1,32}$/;
const MAX_QUANTITY = 100;
const TIMEOUT_MS = 1000;
const CHARGE_ATTEMPTS = 2;

function parseArgs(argv) {
  const args = { port: null, variant: "correct", inventory: null, payments: null };
  for (let i = 0; i < argv.length; i += 2) {
    const value = argv[i + 1];
    if (argv[i] === "--port") args.port = Number(value);
    else if (argv[i] === "--variant") args.variant = value;
    else if (argv[i] === "--inventory") args.inventory = baseUrl(value);
    else if (argv[i] === "--payments") args.payments = baseUrl(value);
    else throw new Error(`unknown argument ${argv[i]}`);
  }
  if (!Number.isInteger(args.port)) throw new Error("--port <n> is required");
  if (!args.inventory || !args.payments) throw new Error("--inventory and --payments are required");
  if (!VARIANTS.includes(args.variant)) throw new Error(`unknown variant ${args.variant}`);
  return args;
}

// `http://<host>[:<port>]`, without a path.
function baseUrl(text) {
  const url = new URL(text);
  if (url.protocol !== "http:" || (url.pathname !== "/" && url.pathname !== "")) {
    throw new Error(`not an http URL without a path: ${text}`);
  }
  return url.origin;
}

function isObject(v) {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function hasExactly(v, keys) {
  const own = Object.keys(v);
  return own.length === keys.length && keys.every((k) => own.includes(k));
}

class Unavailable extends Error {}

// One call to another service: its status and JSON body, or Unavailable when there is no answer within the
// timeout, the connection is closed without one, or the answer is a `5xx` or `429`.
async function call(base, method, path, body, headers = {}) {
  let res;
  try {
    res = await fetch(base + path, {
      method,
      headers: body === undefined ? headers : { "Content-Type": "application/json", ...headers },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
  } catch (err) {
    throw new Unavailable(`${method} ${path}: ${err.message}`);
  }
  const text = await res.text().catch(() => {
    throw new Unavailable(`${method} ${path}: the answer was cut off`);
  });
  if (res.status >= 500 || res.status === 429) throw new Unavailable(`${method} ${path}: ${res.status}`);
  return [res.status, text ? JSON.parse(text) : null];
}

class Checkout {
  constructor(variant, inventory, payments) {
    this.variant = variant;
    this.inventory = inventory;
    this.payments = payments;
    this.orders = new Map(); // by id: account, sku, quantity, amount, status
    this.counter = 0;
    this.prices = new Map(); // stale-price: the first price seen for each SKU
  }

  async price(sku) {
    if (this.variant === "stale-price" && this.prices.has(sku)) return this.prices.get(sku);
    const [status, answer] = await call(this.inventory, "GET", `/stock/${encodeURIComponent(sku)}`);
    if (status !== 200) return null;
    this.prices.set(sku, answer.price);
    return answer.price;
  }

  // Charges the order, retrying once with the same idempotency key when a call fails. Returns the status.
  async charge(id, account, amount) {
    for (let attempt = 0; attempt < CHARGE_ATTEMPTS; attempt++) {
      const key = this.variant === "retry-new-key" && attempt > 0 ? `${id}-retry` : id;
      try {
        const [status] = await call(this.payments, "POST", "/charges", { order: id, account, amount }, {
          "Idempotency-Key": key,
        });
        return status;
      } catch (err) {
        if (!(err instanceof Unavailable) || attempt + 1 === CHARGE_ATTEMPTS) throw err;
      }
    }
  }

  async release(id) {
    await call(this.inventory, "DELETE", `/reservations/${encodeURIComponent(id)}`);
  }

  async place(body) {
    let req;
    try {
      req = JSON.parse(body);
    } catch {
      return [400, { error: "invalid_order" }];
    }
    if (
      !isObject(req) ||
      !hasExactly(req, ["account", "sku", "quantity"]) ||
      typeof req.account !== "string" ||
      !TEXT.test(req.account) ||
      typeof req.sku !== "string" ||
      !TEXT.test(req.sku) ||
      !Number.isInteger(req.quantity) ||
      req.quantity < 1 ||
      req.quantity > MAX_QUANTITY
    ) {
      return [400, { error: "invalid_order" }];
    }
    const { account, sku, quantity } = req;
    const price = await this.price(sku);
    if (price === null) return [404, { error: "unknown_sku" }];
    const amount = price * quantity;
    this.counter += 1;
    const id = `ord_${this.counter}`;

    const [reserved] = await call(this.inventory, "POST", "/reservations", { order: id, sku, quantity });
    if (reserved === 409) return [409, { error: "out_of_stock" }];
    if (reserved === 404) return [404, { error: "unknown_sku" }];
    if (reserved !== 201) throw new Error(`reservation answered ${reserved}`);

    const charged = await this.charge(id, account, this.variant === "charge-unit-price" ? price : amount);
    if (charged !== 201) {
      if (this.variant !== "no-release-on-refusal") await this.release(id);
      if (charged === 404) return [404, { error: "unknown_account" }];
      if (charged === 402) return [402, { error: "insufficient_funds" }];
      throw new Error(`charge answered ${charged}`);
    }
    const order = { id, account, sku, quantity, amount, status: "placed" };
    this.orders.set(id, order);
    return [201, order];
  }

  // Cancelling releases the stock and refunds the charge every time: both are idempotent, so a second
  // cancellation changes nothing.
  async cancel(id) {
    const order = this.orders.get(id);
    if (order === undefined) return [404, { error: "not_found" }];
    await this.release(id);
    const [refunded] = await call(this.payments, "POST", "/refunds", { order: id });
    if (refunded !== 200) throw new Error(`refund answered ${refunded}`);
    order.status = "cancelled";
    return [200, order];
  }

  async handle(method, url, body) {
    const path = new URL(url, "http://checkout").pathname;
    try {
      if (path === "/orders") {
        if (method === "POST") return await this.place(body);
        return [405, { error: "method_not_allowed" }];
      }
      const get = /^\/orders\/([^/]+)$/.exec(path);
      if (get && method === "GET") {
        const order = this.orders.get(decodeURIComponent(get[1]));
        if (order === undefined) return [404, { error: "not_found" }];
        return [200, order];
      }
      const cancel = /^\/orders\/([^/]+)\/cancel$/.exec(path);
      if (cancel && method === "POST") return await this.cancel(decodeURIComponent(cancel[1]));
      return [404, { error: "not_found" }];
    } catch (err) {
      if (err instanceof Unavailable) return [503, { error: "unavailable" }];
      console.error(err);
      return [500, { error: "internal" }];
    }
  }
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const checkout = new Checkout(args.variant, args.inventory, args.payments);
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", async () => {
      const [status, answer] = await checkout.handle(req.method, req.url, body);
      const text = JSON.stringify(answer);
      res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text) });
      res.end(text);
    });
  });
  server.listen(args.port, "127.0.0.1", () => {
    console.log(`listening on ${server.address().port}`);
  });
}

main();
