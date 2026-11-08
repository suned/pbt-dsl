# notes

Notes kept for each user in an Amazon DynamoDB table. It uses the AWS SDK for JavaScript v3, as services in
production do, and finds its table the way a deployed service does: from its environment. It exercises
what the other entries do not: infrastructure that the framework runs from its own image rather than
imitates, whose table a setup program creates, under a generated name, before the service starts, and
which another writer shares.

Every planted bug passes a unit test that stands in for the table with a dictionary, which refuses
nothing, returns everything, filters before it limits and holds only what the service put in it. Each
shows only against what DynamoDB does: a `PutItem` that replaces an item, a `Limit` that ends a page
before the last item, a `Limit` counted before a filter, an item another writer put in the table, or a
`BatchWriteItem` that leaves items unprocessed.

## Configuration

The service is started with `node server.js --port <n>`, and reads from its environment:

| Variable | Meaning |
|---|---|
| `AWS_ENDPOINT_URL` | Where DynamoDB is, such as `http://dynamodb.test:8000`. The SDK reads it itself. |
| `AWS_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Read by the SDK. Any values do. |
| `NOTES_TABLE` | The table's name. |
| `PAGE_SIZE` | The most items one `Query` or `Scan` reads, from 1 to 100; 100 when unset. |

At start it reads the table's description, and exits with a non-zero status if it cannot. It is ready
once it listens. The SDK is configured not to retry, so every call is one request, and the retries this
document states are the only ones.

## The table

It is created before the service starts by `setup/create.sh`, which takes the endpoint as its argument,
names the table `notes-` followed by eight random lower-case letters and digits, as a deployment that
generates names does, and writes the name to `/pbt/outputs.json` as `table`. The table has the partition
key `user` and the sort key `id`, both strings, and on-demand capacity.

An item is a note: `user`, `id` and `text`, all strings. The service adds `created_at`, the time it
created the note in milliseconds since the Unix epoch, as a number. **Other services write notes into the
table too**, with only `user`, `id` and `text`; the service treats them as its own.

## Interface

Request and response bodies are JSON (`application/json`). A failed request answers with
`{"error": <code>}`. The gateway in front of the service names the user in `X-User`, 1 to 32 of
`A-Z a-z 0-9 _ -`; a request without one is answered `401 unauthorized`. A note id is 1 to 64 of the same
characters; a note's text is 0 to 1000 characters.

| Request | Response |
|---|---|
| `POST /notes` with `{"id": <id>, "text": <text>}` | `201 {"id": <id>, "text": <text>}`: creates the user's note. `409 exists` when the user has a note with that id, whoever wrote it, which is left as it is. `400 invalid_note` unless the body is an object with exactly `id` and `text`, valid as above. |
| `POST /notes/import` with `{"notes": [{"id": <id>, "text": <text>}, …]}` | `200 {"imported": <n>}`: writes every note, 1 to 25 with distinct ids, replacing any the user has with the same id. `400 invalid_import` otherwise. |
| `GET /notes/<id>` | `200 {"id": <id>, "text": <text>}`, or `404 not_found` when the user has no note with that id. |
| `GET /notes` | `200 {"notes": [{"id": <id>, "text": <text>}, …]}`: every note of the user, in order of id, however many DynamoDB requests that takes. |

A user sees only their own notes. Two users may each have a note with the same id.

## What DynamoDB does

The table is DynamoDB Local, AWS's own, and behaves as DynamoDB does in AWS. The service must be correct under
all of it:

- **`PutItem` replaces an item with the same key**, unless its `ConditionExpression` says otherwise.
- **A `Query` or `Scan` reads at most `Limit` items**, and returns `LastEvaluatedKey` whenever it stopped
  before the end, even when it returned fewer items than `Limit`, or none. It may also stop before `Limit`,
  at 1 MB.
- **A `Scan`'s `FilterExpression` applies after `Limit`**: the items read count towards it, whether the
  filter keeps them or not.
- **An item may lack any attribute but its key**, when another writer put it there.
- **A `BatchWriteItem` may leave items unprocessed**, and lists them in `UnprocessedItems`. The service
  writes them again, until none are left.
- **Any call may be throttled or fail**; the service answers `503 unavailable` when one does.

## Out of scope

Updating and deleting notes, concurrent requests, transactions, secondary indexes, streams and eventually
consistent reads, which a local DynamoDB does not show and which an imitation would make choices.
