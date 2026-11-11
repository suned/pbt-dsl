// Runs a function's handler as a Lambda custom runtime does: it asks the Runtime API at
// AWS_LAMBDA_RUNTIME_API for each invocation and posts the handler's result or error, so that the functions
// need no runtime interface client.
//
//   node runtime.js <module> [--variant <name>]
const handler = require(`./${process.argv[2]}`).handler;
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

(async () => {
  for (;;) {
    const next = await fetch(`${api}/next`);
    const id = next.headers.get("lambda-runtime-aws-request-id");
    const event = await next.json();
    let result;
    try {
      result = await handler(event);
    } catch (e) {
      await fetch(`${api}/${id}/error`, {
        method: "POST",
        body: JSON.stringify({ errorType: e.name ?? "Error", errorMessage: String(e.message ?? e) }),
      });
      continue;
    }
    await fetch(`${api}/${id}/response`, { method: "POST", body: JSON.stringify(result ?? null) });
  }
})();
