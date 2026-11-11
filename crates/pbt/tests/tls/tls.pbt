// Two services that reach an imitated SQS at AWS's own address, over TLS (ADR 0049), as an AWS SDK does when
// no endpoint is configured. node trusts the run's certificate authority through NODE_EXTRA_CA_CERTS, and
// python through the image's system bundle.
service node {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "{api}"]

  platform server {
    port api = 8080
  }
}

service python {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "{api}"]

  platform server {
    port api = 8080
  }
}

dependency sqs {
  imitate sqs at "https://sqs.eu-west-1.amazonaws.com"
  queue jobs
}

action node_queue() {
  do http GET "/queue" to node.api
  expect response with
    status 200,
    body {"QueueUrl": "https://sqs.eu-west-1.amazonaws.com/000000000000/jobs"}
}

action python_queue() {
  do http GET "/queue" to python.api
  expect response with
    status 200,
    body {"QueueUrl": "https://sqs.eu-west-1.amazonaws.com/000000000000/jobs"}
}
