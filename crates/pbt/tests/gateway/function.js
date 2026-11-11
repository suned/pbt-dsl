// A Lambda function behind an API Gateway REST API, with a Lambda proxy integration (ADR 0048): POST /echo
// answers the text of its JSON body and the path parameter its route gave, and refuses a body that is not
// JSON with 400. It asks the Lambda Runtime API for work itself, as a custom runtime does, so that it needs
// no packages.
//
//   node function.js [--variant <name>]
//
//   status-left-out  refuses a body that is not JSON without a `statusCode`, which a function URL answers
//                    with 200 and API Gateway with 502
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

function handler(event) {
  let input;
  try {
    input = JSON.parse(event.body ?? "");
  } catch {
    const refusal = { body: JSON.stringify({ error: "invalid_json" }) };
    return variant === "status-left-out" ? refusal : { statusCode: 400, ...refusal };
  }
  return {
    statusCode: 200,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text: input.text, proxy: event.pathParameters?.proxy ?? null }),
  };
}

(async () => {
  for (;;) {
    const next = await fetch(`${api}/next`);
    const id = next.headers.get("lambda-runtime-aws-request-id");
    const event = await next.json();
    let result;
    try {
      result = await handler(event);
    } catch (e) {
      await fetch(`${api}/${id}/error`, { method: "POST", body: JSON.stringify({ errorMessage: String(e) }) });
      continue;
    }
    await fetch(`${api}/${id}/response`, { method: "POST", body: JSON.stringify(result) });
  }
})();
