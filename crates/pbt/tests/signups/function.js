// Two Lambda functions in one file, by ROLE (ADR 0062). `users` answers a signup through its function URL
// by putting `UserCreated` on the shared bus; `people` gets those events from its queue, through an
// EventBridge rule, and announces each person on the done queue. They call EventBridge and SQS themselves,
// so that they need no packages.
//
//   ROLE=users|people node function.js [--variant <name>]
//
//   no-user-id   users puts `UserCreated` without its `userId`
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

async function call(url, target, version, body) {
  const answer = await fetch(url, {
    method: "POST",
    headers: { "Content-Type": `application/x-amz-json-${version}`, "X-Amz-Target": target },
    body: JSON.stringify(body),
  });
  if (!answer.ok) {
    throw new Error(`${target}: ${answer.status} ${await answer.text()}`);
  }
}

async function users(event) {
  const { userId } = JSON.parse(event.body);
  const detail = variant === "no-user-id" ? { user: userId } : { userId };
  await call(process.env.AWS_ENDPOINT_URL_EVENTBRIDGE, "AWSEvents.PutEvents", "1.1", {
    Entries: [
      { EventBusName: "bus", Source: "test.users", DetailType: "UserCreated", Detail: JSON.stringify(detail) },
    ],
  });
  return { statusCode: 200, body: JSON.stringify({ userId }) };
}

async function people(event) {
  for (const record of event.Records) {
    const { detail } = JSON.parse(record.body);
    await call(process.env.AWS_ENDPOINT_URL_SQS, "AmazonSQS.SendMessage", "1.0", {
      QueueUrl: process.env.DONE_QUEUE_URL,
      MessageBody: JSON.stringify({ created: detail.userId }),
    });
  }
  return null;
}

const handler = process.env.ROLE === "users" ? users : people;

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
