// A Lambda function fed by an SQS queue of tasks, which names each task's kind in its `taskName` attribute,
// as a shared task queue does (ADR 0055). It greets for a `greet` task by sending a message to the done
// queue, with attributes of its own, and fails any other, so that the message stays. It asks the Lambda
// Runtime API for work and calls SQS itself, so that it needs no packages.
//
//   node function.js [--variant <name>]
//
//   body-route      routes by a `taskName` in the body, which has none
//   string-attempt  sends the attempt as a `String` attribute rather than a `Number`
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

async function send(body, attributes) {
  const answer = await fetch(process.env.AWS_ENDPOINT_URL_SQS, {
    method: "POST",
    headers: { "Content-Type": "application/x-amz-json-1.0", "X-Amz-Target": "AmazonSQS.SendMessage" },
    body: JSON.stringify({
      QueueUrl: process.env.DONE_QUEUE_URL,
      MessageBody: JSON.stringify(body),
      MessageAttributes: attributes,
    }),
  });
  if (!answer.ok) {
    throw new Error(`SendMessage: ${answer.status} ${await answer.text()}`);
  }
}

async function handler(event) {
  for (const record of event.Records) {
    const body = JSON.parse(record.body);
    const task = variant === "body-route" ? body.taskName : record.messageAttributes.taskName?.stringValue;
    if (task !== "greet") {
      throw new Error(`no handler for task ${task}`);
    }
    await send(
      { greeting: `hello ${body.name}` },
      {
        taskName: { DataType: "String", StringValue: "greeted" },
        attempt: { DataType: variant === "string-attempt" ? "String" : "Number", StringValue: "1" },
      },
    );
  }
  return null;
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
