// A Lambda function behind an API Gateway REST API with a Cognito authorizer, and an HTTP API with a JWT
// authorizer (ADR 0048): POST /follow lets a user whose email is verified follow a topic, by the claims the
// authorizer passes on, in payload format 1.0 or 2.0. It asks the Lambda
// Runtime API for work itself, as a custom runtime does, so that it needs no packages.
//
//   node function.js [--variant <name>]
//
//   claim-types  compares `email_verified` with `true`, as a unit test with a hand-written event passes, where
//                both authorizers pass every claim on as text
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

function handler(event) {
  const authorizer = event.requestContext.authorizer;
  const claims = event.version === "2.0" ? authorizer.jwt.claims : authorizer.claims;
  const verified = variant === "claim-types" ? claims.email_verified === true : claims.email_verified === "true";
  const json = (statusCode, body) => ({
    statusCode,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!verified) {
    return json(403, { error: "forbidden" });
  }
  const { topic } = JSON.parse(event.body);
  return json(200, { follow: topic, user: claims["cognito:username"] });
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
