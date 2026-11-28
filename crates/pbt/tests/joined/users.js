// A users service as a Lambda function behind a function URL (ADR 0061): a signup puts `UserCreated` on the
// shared bus, and a lookup asks the people service. It needs no packages.
//
//   node users.js [--variant <name>]
//
//   no-user-id   puts `UserCreated` without its `userId`
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

async function handler(event) {
  const { userId } = JSON.parse(event.body);
  if (event.rawPath === "/signup") {
    const detail = variant === "no-user-id" ? { user: userId } : { userId };
    const answer = await fetch(process.env.AWS_ENDPOINT_URL_EVENTBRIDGE, {
      method: "POST",
      headers: { "Content-Type": "application/x-amz-json-1.1", "X-Amz-Target": "AWSEvents.PutEvents" },
      body: JSON.stringify({
        Entries: [{ EventBusName: "bus", Source: "test.users", DetailType: "UserCreated", Detail: JSON.stringify(detail) }],
      }),
    });
    if (!answer.ok) {
      throw new Error(`PutEvents: ${answer.status}`);
    }
    return { statusCode: 200, body: "{}" };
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
