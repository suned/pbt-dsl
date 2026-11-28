// A users service as a Lambda function behind a function URL (ADR 0063): a signup adds the person to the
// people service, and a lookup asks it. It needs no packages.
//
//   node users.js [--variant <name>]
//
//   misspelt   adds a person at `/adds`
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

async function handler(event) {
  const { userId } = JSON.parse(event.body);
  if (event.rawPath === "/signup") {
    const path = variant === "misspelt" ? "/adds" : "/add";
    const answer = await fetch(`${process.env.PEOPLE_URL}${path}`, {
      method: "POST",
      body: JSON.stringify({ userId }),
    });
    return { statusCode: answer.ok ? 200 : 502, body: "{}" };
  }
  const answer = await fetch(`${process.env.PEOPLE_URL}/profile`, {
    method: "POST",
    body: JSON.stringify({ userId }),
  });
  return { statusCode: 200, body: JSON.stringify({ found: answer.status === 200 }) };
}

(async () => {
  for (;;) {
    const next = await fetch(`${api}/next`);
    const id = next.headers.get("lambda-runtime-aws-request-id");
    const event = await next.json();
    try {
      const result = await handler(event);
      await fetch(`${api}/${id}/response`, { method: "POST", body: JSON.stringify(result) });
    } catch (e) {
      await fetch(`${api}/${id}/error`, { method: "POST", body: JSON.stringify({ errorMessage: String(e) }) });
    }
  }
})();
