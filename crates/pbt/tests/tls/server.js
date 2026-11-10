// Answers GET /queue with SQS's answer to GetQueueUrl for the queue `jobs`, asked of SQS's own address.
const http = require("node:http");

const port = Number(process.argv[2]);

http
  .createServer(async (req, res) => {
    if (req.method !== "GET" || req.url !== "/queue") {
      res.writeHead(404).end();
      return;
    }
    try {
      const answer = await fetch("https://sqs.eu-west-1.amazonaws.com/", {
        method: "POST",
        headers: {
          "Content-Type": "application/x-amz-json-1.0",
          "X-Amz-Target": "AmazonSQS.GetQueueUrl",
        },
        body: JSON.stringify({ QueueName: "jobs" }),
      });
      res.writeHead(answer.status, { "Content-Type": "application/json" });
      res.end(await answer.text());
    } catch (e) {
      res.writeHead(502, { "Content-Type": "text/plain" });
      res.end(String(e.cause ?? e));
    }
  })
  .listen(port, "127.0.0.1");
