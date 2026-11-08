// Notes kept for each user in a DynamoDB table, with the AWS SDK for JavaScript v3 (SPEC.md). Each planted
// bug is one branch on the variant name.
//
//   node server.js --port <n> [--variant <name>]
//
// The SDK finds its endpoint, region and credentials in the environment, as a deployed service's does
// (AWS_ENDPOINT_URL, AWS_REGION, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY), and the service its table in
// NOTES_TABLE and the most items one Query or Scan reads in PAGE_SIZE.

import {
  BatchWriteItemCommand,
  ConditionalCheckFailedException,
  DescribeTableCommand,
  DynamoDBClient,
  GetItemCommand,
  PutItemCommand,
  QueryCommand,
  ScanCommand,
} from "@aws-sdk/client-dynamodb";
import { createServer } from "node:http";

export const VARIANTS = [
  "correct",
  "create-overwrites",
  "first-page-only",
  "limit-before-filter",
  "foreign-item-fails",
  "unprocessed-ignored",
];

const USER = /^[A-Za-z0-9_-]{1,32}$/;
const ID = /^[A-Za-z0-9_-]{1,64}$/;
const MAX_TEXT = 1000;
const MAX_IMPORT = 25;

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

// A note as a request gives it, or null when it is not one.
function parseNote(v) {
  if (!isObject(v) || !hasExactly(v, ["id", "text"])) return null;
  if (typeof v.id !== "string" || !ID.test(v.id)) return null;
  if (typeof v.text !== "string" || [...v.text].length > MAX_TEXT) return null;
  return { id: v.id, text: v.text };
}

class HttpError extends Error {
  constructor(status, code) {
    super(code);
    this.status = status;
    this.code = code;
  }
}

class Notes {
  constructor(variant, dynamodb, table, pageSize) {
    this.variant = variant;
    this.dynamodb = dynamodb;
    this.table = table;
    this.pageSize = pageSize;
  }

  item(user, note) {
    return {
      user: { S: user },
      id: { S: note.id },
      text: { S: note.text },
      created_at: { N: String(Date.now()) },
    };
  }

  // The note an item holds. Other services write items with only the key and the text (SPEC.md).
  note(item) {
    if (this.variant === "foreign-item-fails") {
      // A strict mapper: every attribute the service itself writes must be there.
      if (!Number.isInteger(Number(item.created_at.N))) throw new Error(`bad created_at in ${item.id.S}`);
      return { id: item.id.S, text: item.text.S };
    }
    return { id: item.id.S, text: item.text?.S ?? "" };
  }

  async create(user, note) {
    const put = { TableName: this.table, Item: this.item(user, note) };
    if (this.variant !== "create-overwrites") put.ConditionExpression = "attribute_not_exists(id)";
    try {
      await this.dynamodb.send(new PutItemCommand(put));
    } catch (e) {
      if (e instanceof ConditionalCheckFailedException) throw new HttpError(409, "exists");
      throw e;
    }
    return note;
  }

  // Writes every note, in one BatchWriteItem, and writes again whatever DynamoDB leaves unprocessed.
  async import(user, notes) {
    let requests = { [this.table]: notes.map((n) => ({ PutRequest: { Item: this.item(user, n) } })) };
    for (;;) {
      const result = await this.dynamodb.send(new BatchWriteItemCommand({ RequestItems: requests }));
      const unprocessed = result.UnprocessedItems ?? {};
      if (this.variant === "unprocessed-ignored" || Object.keys(unprocessed).length === 0) break;
      requests = unprocessed;
    }
    return { imported: notes.length };
  }

  async get(user, id) {
    const result = await this.dynamodb.send(
      new GetItemCommand({ TableName: this.table, Key: { user: { S: user }, id: { S: id } }, ConsistentRead: true }),
    );
    if (!result.Item) throw new HttpError(404, "not_found");
    return this.note(result.Item);
  }

  async list(user) {
    if (this.variant === "limit-before-filter") return this.listByScan(user);
    const items = [];
    let start;
    do {
      const page = await this.dynamodb.send(
        new QueryCommand({
          TableName: this.table,
          KeyConditionExpression: "#user = :user",
          ExpressionAttributeNames: { "#user": "user" },
          ExpressionAttributeValues: { ":user": { S: user } },
          Limit: this.pageSize,
          ConsistentRead: true,
          ExclusiveStartKey: start,
        }),
      );
      items.push(...(page.Items ?? []));
      start = page.LastEvaluatedKey;
      if (this.variant === "first-page-only") break;
    } while (start);
    return { notes: items.map((i) => this.note(i)) };
  }

  // limit-before-filter: scans the whole table for the user's items, and takes a page with fewer items
  // than the limit as the last one.
  async listByScan(user) {
    const items = [];
    let start;
    for (;;) {
      const page = await this.dynamodb.send(
        new ScanCommand({
          TableName: this.table,
          FilterExpression: "#user = :user",
          ExpressionAttributeNames: { "#user": "user" },
          ExpressionAttributeValues: { ":user": { S: user } },
          Limit: this.pageSize,
          ConsistentRead: true,
          ExclusiveStartKey: start,
        }),
      );
      const found = page.Items ?? [];
      items.push(...found);
      start = page.LastEvaluatedKey;
      if (!start || found.length < this.pageSize) break;
    }
    items.sort((a, b) => (a.id.S < b.id.S ? -1 : a.id.S > b.id.S ? 1 : 0));
    return { notes: items.map((i) => this.note(i)) };
  }
}

async function readBody(req) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const text = Buffer.concat(chunks).toString("utf8");
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

async function handle(notes, req) {
  const user = req.headers["x-user"];
  if (typeof user !== "string" || !USER.test(user)) throw new HttpError(401, "unauthorized");
  const path = new URL(req.url, "http://localhost").pathname;

  if (req.method === "POST" && path === "/notes") {
    const note = parseNote(await readBody(req));
    if (!note) throw new HttpError(400, "invalid_note");
    return [201, await notes.create(user, note)];
  }
  if (req.method === "POST" && path === "/notes/import") {
    const body = await readBody(req);
    if (!isObject(body) || !hasExactly(body, ["notes"]) || !Array.isArray(body.notes)) {
      throw new HttpError(400, "invalid_import");
    }
    const parsed = body.notes.map(parseNote);
    const ids = new Set(parsed.map((n) => n?.id));
    if (parsed.length < 1 || parsed.length > MAX_IMPORT || parsed.includes(null) || ids.size !== parsed.length) {
      throw new HttpError(400, "invalid_import");
    }
    return [200, await notes.import(user, parsed)];
  }
  if (req.method === "GET" && path === "/notes") return [200, await notes.list(user)];
  const one = /^\/notes\/([^/]+)$/.exec(path);
  if (req.method === "GET" && one) {
    let id;
    try {
      id = decodeURIComponent(one[1]);
    } catch {
      throw new HttpError(404, "not_found");
    }
    if (!ID.test(id)) throw new HttpError(404, "not_found");
    return [200, await notes.get(user, id)];
  }
  throw new HttpError(404, "not_found");
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const table = process.env.NOTES_TABLE;
  const pageSize = Number(process.env.PAGE_SIZE ?? "100");
  if (!table) throw new Error("NOTES_TABLE is required");
  if (!Number.isInteger(pageSize) || pageSize < 1 || pageSize > 100) throw new Error("PAGE_SIZE is 1 to 100");

  // Every call is one request: the retries SPEC.md states are the service's own.
  const dynamodb = new DynamoDBClient({ maxAttempts: 1 });
  // A deployed service checks that its table is there before it takes requests.
  await dynamodb.send(new DescribeTableCommand({ TableName: table }));
  const notes = new Notes(args.variant, dynamodb, table, pageSize);

  const server = createServer(async (req, res) => {
    let status;
    let body;
    try {
      [status, body] = await handle(notes, req);
    } catch (e) {
      // A call to DynamoDB that fails is the table being unavailable; anything else is the service's own.
      if (e instanceof HttpError) [status, body] = [e.status, { error: e.code }];
      else if (e?.$fault || e?.$metadata || e?.code === "ECONNRESET") [status, body] = [503, { error: "unavailable" }];
      else [status, body] = [500, { error: "internal" }];
    }
    const data = JSON.stringify(body);
    res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(data) });
    res.end(data);
  });
  server.listen(args.port, "127.0.0.1", () => {
    console.log(`listening on ${server.address().port}`);
  });
}

main().catch((e) => {
  console.error(e.message ?? e);
  process.exit(1);
});
