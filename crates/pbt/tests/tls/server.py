"""Answers GET /queue with SQS's answer to GetQueueUrl for the queue `jobs`, asked of SQS's own address."""

import json
import sys
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/queue":
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        request = urllib.request.Request(
            "https://sqs.eu-west-1.amazonaws.com/",
            data=json.dumps({"QueueName": "jobs"}).encode(),
            headers={
                "Content-Type": "application/x-amz-json-1.0",
                "X-Amz-Target": "AmazonSQS.GetQueueUrl",
            },
            method="POST",
        )
        try:
            with urllib.request.urlopen(request, timeout=5) as answer:
                status, body, kind = answer.status, answer.read(), "application/json"
        except urllib.error.HTTPError as e:
            status, body, kind = e.code, e.read(), "application/json"
        except Exception as e:  # noqa: BLE001 - the reason is the answer
            status, body, kind = 502, str(e).encode(), "text/plain"
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
