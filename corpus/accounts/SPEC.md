# accounts

Bank accounts over HTTP with JSON bodies. It exercises what kv-store does not: JSON request and response
bodies, numbers and arithmetic in the model, ids assigned by the service, and actions on two accounts at
once.

## Interface

Request and response bodies are JSON (`application/json`). Account ids are positive integers chosen by the
service. Amounts are integers. A failed request answers with `{"error": <code>}`, where the code is one of
those below.

| Request | Response |
|---|---|
| `POST /accounts` | `201 {"id": <id>, "balance": 0}`. The id has never been returned before. |
| `GET /accounts/<id>` | `200 {"id": <id>, "balance": <balance>}` |
| `POST /accounts/<id>/deposit` with `{"amount": <n>}` | `200 {"balance": <new balance>}` |
| `POST /accounts/<id>/withdraw` with `{"amount": <n>}` | `200 {"balance": <new balance>}`, or `409 insufficient_funds` if `n` is greater than the balance |
| `POST /transfers` with `{"from": <id>, "to": <id>, "amount": <n>}` | `200 {"from_balance": <balance>, "to_balance": <balance>}`, the balances after the transfer, or `409 insufficient_funds` if `n` is greater than the balance of `from` |
| `DELETE /accounts/<id>` | `204` with an empty body, or `409 balance_not_zero` if the balance is not 0 |

Errors are checked in this order, and the first that applies is the answer:

1. `400 invalid_request`: the body is not a JSON object with the fields above, or a field has the wrong
   type (a number where an id or amount is expected, not a string or boolean).
2. `400 invalid_amount`: the amount is 0 or negative.
3. `404 not_found`: an account in the path or body does not exist, or was closed. Any other path is also
   `404 not_found`.
4. `409`: as in the table.

A transfer from an account to itself is allowed. It changes no balance, and both balances in the response
are that account's balance.

## State

The service starts with no accounts and loses them when the process exits. After any sequence of requests:

- an account's balance is its deposits and incoming transfers minus its withdrawals and outgoing transfers;
- no balance is negative;
- ids are never reused, also not after an account is closed;
- **invariant:** the balances of all open accounts add up to all deposits minus all withdrawals;
- no request returns a `5xx` status.

## Running

```sh
devbox run -- python3 corpus/accounts/server.py --port 0 --variant correct   # from the repository root
```

The server prints `listening on <port>` as its first line. `--variant` selects a planted bug. The variants
and their expected failures are listed in [`expected.json`](expected.json).

In `expected.json`, a step names an account by the `open` step that created it: `"account": 1` is the
account the first `open` returned, whatever its id. `"id": 1` is the id 1 itself, for an account that was
never opened. An `open` step's expected id is `"new"`: an id not returned before.
