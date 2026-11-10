// Asks the Lambda Runtime API for work and answers it with `handler`, as a custom runtime does, so that the
// functions need no packages.
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

module.exports = async function serve(handler) {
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
        body: JSON.stringify({ errorType: "Error", errorMessage: String(e) }),
      });
      continue;
    }
    await fetch(`${api}/${id}/response`, { method: "POST", body: JSON.stringify(result ?? null) });
  }
};
