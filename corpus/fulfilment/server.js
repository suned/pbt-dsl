// A warehouse that consumes orders from an SQS queue and sends shipment requests to a FIFO queue, with the
// AWS SDK for JavaScript v3 (SPEC.md). Each planted bug is one branch on the variant name.
//
//   node server.js --port <n> [--variant <name>]
//
// The SDK finds its endpoint, region and credentials in the environment, as a deployed service's does
// (AWS_ENDPOINT_URL_SQS, AWS_REGION, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY), and the service its queues
// in ORDERS_QUEUE_URL and SHIPMENTS_QUEUE_URL.

import {
  DeleteMessageBatchCommand,
  ReceiveMessageCommand,
  SendMessageBatchCommand,
  SQSClient,
} from "@aws-sdk/client-sqs";
import { createServer } from "node:http";

export const VARIANTS = [
  "correct",
  "duplicate-reserve",
  "cancel-before-place",
  "first-of-batch",
  "delete-before-send",
  "failed-entries-ignored",
  "skip-seen-messages",
  "content-dedup",
  "poison-stops-consumer",
];

const ORDER = /^[A-Za-z0-9_-]{1,64}$/;
const SKU = /^[A-Za-z0-9_-]{1,32}$/;
const MAX_LINES = 10;
const MAX_LINE_QUANTITY = 1000;
const MAX_STOCK = 1000000;
const SEND_ATTEMPTS = 2;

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

function isObject(v) {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function hasExactly(v, keys) {
  const own = Object.keys(v);
  return own.length === keys.length && keys.every((k) => own.includes(k));
}

function isCount(v, min, max) {
  return Number.isInteger(v) && v >= min && v <= max;
}

// The message a body holds, or null when it is not one SPEC.md describes. Throws on text that is not JSON.
function parseOrderMessage(body) {
  const m = JSON.parse(body);
  if (!isObject(m) || typeof m.order !== "string" || !ORDER.test(m.order)) return null;
  if (m.type === "cancelled" && hasExactly(m, ["type", "order"])) return m;
  if (m.type !== "placed" || !hasExactly(m, ["type", "order", "lines"])) return null;
  if (!Array.isArray(m.lines) || m.lines.length < 1 || m.lines.length > MAX_LINES) return null;
  const skus = new Set();
  for (const line of m.lines) {
    if (!isObject(line) || !hasExactly(line, ["sku", "quantity"])) return null;
    if (typeof line.sku !== "string" || !SKU.test(line.sku) || skus.has(line.sku)) return null;
    if (!isCount(line.quantity, 1, MAX_LINE_QUANTITY)) return null;
    skus.add(line.sku);
  }
  return m;
}

class Warehouse {
  constructor(variant, sqs, ordersQueue, shipmentsQueue) {
    this.variant = variant;
    this.sqs = sqs;
    this.ordersQueue = ordersQueue;
    this.shipmentsQueue = shipmentsQueue;
    this.stock = new Map(); // by sku: the quantity available
    this.orders = new Map(); // by id: status, lines
    this.seen = new Set(); // skip-seen-messages: every message id received
  }

  available(sku) {
    return this.stock.get(sku) ?? 0;
  }

  // Receives batches of up to ten messages for as long as the service runs, and applies each in the
  // order received. A message is deleted once it has been applied and its shipments sent.
  async consume() {
    for (;;) {
      let received;
      try {
        received = await this.sqs.send(
          new ReceiveMessageCommand({ QueueUrl: this.ordersQueue, MaxNumberOfMessages: 10, WaitTimeSeconds: 20 }),
        );
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 1000));
        continue;
      }
      const messages = received.Messages ?? [];
      if (this.variant === "delete-before-send") {
        await this.delete(messages);
        for (const message of messages) await this.apply(message);
        continue;
      }
      if (this.variant === "first-of-batch") {
        if (messages.length > 0 && (await this.apply(messages[0]))) await this.delete(messages);
        continue;
      }
      const done = [];
      for (const message of messages) {
        if (await this.apply(message)) done.push(message);
      }
      await this.delete(done);
    }
  }

  // Applies one message, and answers whether it may be deleted: false only when its shipments could not
  // all be sent, so that the queue delivers it again.
  async apply(message) {
    if (this.variant === "skip-seen-messages") {
      if (this.seen.has(message.MessageId)) return true;
      this.seen.add(message.MessageId);
    }
    let m;
    if (this.variant === "poison-stops-consumer") {
      m = parseOrderMessage(message.Body);
    } else {
      try {
        m = parseOrderMessage(message.Body);
      } catch {
        m = null;
      }
    }
    if (m === null) return true;
    return m.type === "placed" ? this.placed(m) : this.cancelled(m);
  }

  async placed(m) {
    const known = this.orders.get(m.order);
    if (known !== undefined && !(this.variant === "duplicate-reserve" && known.status === "reserved")) {
      // A placement delivered again sends the reserved order's shipments again, which the FIFO queue
      // drops as duplicates of those it already holds.
      return known.status === "reserved" ? this.ship(m.order, known.lines) : true;
    }
    const enough = m.lines.every((line) => line.quantity <= this.available(line.sku));
    if (known !== undefined) {
      // duplicate-reserve: the stock is taken again, and the order stays reserved.
      if (enough) for (const line of m.lines) this.stock.set(line.sku, this.available(line.sku) - line.quantity);
      return this.ship(m.order, known.lines);
    }
    if (!enough) {
      this.orders.set(m.order, { status: "rejected", lines: m.lines });
      return true;
    }
    for (const line of m.lines) this.stock.set(line.sku, this.available(line.sku) - line.quantity);
    this.orders.set(m.order, { status: "reserved", lines: m.lines });
    return this.ship(m.order, m.lines);
  }

  async cancelled(m) {
    const known = this.orders.get(m.order);
    if (known === undefined) {
      // A cancellation can arrive before its placement; it is remembered, and the placement ignored.
      if (this.variant !== "cancel-before-place") this.orders.set(m.order, { status: "cancelled", lines: [] });
      return true;
    }
    if (known.status === "reserved") {
      for (const line of known.lines) this.stock.set(line.sku, this.available(line.sku) + line.quantity);
    }
    known.status = "cancelled";
    return true;
  }

  // Sends one shipment request for each line, in one batch, and sends the entries that failed once more.
  // Answers whether every entry was sent.
  async ship(order, lines) {
    let pending = lines.map((line, i) => ({
      Id: String(i),
      MessageBody: JSON.stringify({ order, sku: line.sku, quantity: line.quantity }),
      MessageGroupId: order,
      MessageDeduplicationId:
        this.variant === "content-dedup" ? `${line.sku}:${line.quantity}` : `${order}:${i}`,
    }));
    for (let attempt = 0; attempt < SEND_ATTEMPTS && pending.length > 0; attempt++) {
      let answer;
      try {
        answer = await this.sqs.send(new SendMessageBatchCommand({ QueueUrl: this.shipmentsQueue, Entries: pending }));
      } catch {
        continue;
      }
      if (this.variant === "failed-entries-ignored") return true;
      const failed = new Set((answer.Failed ?? []).map((f) => f.Id));
      pending = pending.filter((entry) => failed.has(entry.Id));
    }
    return pending.length === 0;
  }

  // Deletes messages in one batch. A message that is not deleted is delivered again, and applied again.
  async delete(messages) {
    if (messages.length === 0) return;
    try {
      await this.sqs.send(
        new DeleteMessageBatchCommand({
          QueueUrl: this.ordersQueue,
          Entries: messages.map((message, i) => ({ Id: String(i), ReceiptHandle: message.ReceiptHandle })),
        }),
      );
    } catch {
      // Delivered again later.
    }
  }

  // The HTTP interface: PUT /stock/<sku>, GET /stock/<sku>, GET /orders/<id>.
  async handle(method, path, body) {
    const stock = /^\/stock\/([^/]+)$/.exec(path);
    if (stock && SKU.test(stock[1])) {
      const sku = stock[1];
      if (method === "GET") return [200, { sku, available: this.available(sku) }];
      if (method === "PUT") {
        let b;
        try {
          b = JSON.parse(body);
        } catch {
          b = null;
        }
        if (!isObject(b) || !hasExactly(b, ["quantity"]) || !isCount(b.quantity, 0, MAX_STOCK)) {
          return [400, { error: "invalid_quantity" }];
        }
        this.stock.set(sku, b.quantity);
        return [200, { sku, available: b.quantity }];
      }
      return [405, { error: "method_not_allowed" }];
    }
    const order = /^\/orders\/([^/]+)$/.exec(path);
    if (order && method === "GET") {
      const known = ORDER.test(order[1]) ? this.orders.get(order[1]) : undefined;
      if (known === undefined) return [404, { error: "not_found" }];
      return [200, { id: order[1], status: known.status }];
    }
    return [404, { error: "not_found" }];
  }
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const ordersQueue = process.env.ORDERS_QUEUE_URL;
  const shipmentsQueue = process.env.SHIPMENTS_QUEUE_URL;
  if (!ordersQueue || !shipmentsQueue) throw new Error("ORDERS_QUEUE_URL and SHIPMENTS_QUEUE_URL are required");
  // Every call is one request: the SDK does not retry, so that SPEC.md's retries are the only ones.
  const sqs = new SQSClient({ maxAttempts: 1 });
  const warehouse = new Warehouse(args.variant, sqs, ordersQueue, shipmentsQueue);

  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", async () => {
      const [status, answer] = await warehouse.handle(req.method, req.url, body);
      const text = JSON.stringify(answer);
      res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text) });
      res.end(text);
    });
  });
  server.listen(args.port, "127.0.0.1", () => {
    console.log(`listening on ${server.address().port}`);
    warehouse.consume().catch((err) => {
      console.error(`consumer stopped: ${err.message}`);
    });
  });
}

main();
