// A function behind an API Gateway REST API (ADR 0048): a proxy route invokes it with payload format 1.0,
// and a mock route answers browsers' preflight requests without it.
service echo {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "function.js"]

  platform lambda {
    timeout = 2s
  }
}

dependency gateway {
  imitate api_gateway at "execute-api.test:80"
  rest_api public

  route proxy {
    api = public
    key = "ANY /\{proxy+\}"
    function = echo
  }

  route preflight {
    api = public
    key = "OPTIONS /\{proxy+\}"
    mock_status = 204
    response_headers = {"Access-Control-Allow-Origin": "*"}
  }

  gateway_response cors {
    api = public
    type = "DEFAULT_4XX"
    headers = {"Access-Control-Allow-Origin": "*"}
  }
}

random texts = text matching /[a-z]{1,8}/
random not_json = text matching /[a-z]{1,8}/

action echo(words from texts) {
  do http POST "/echo" to gateway.public with body {"text": words}
  expect response with status 200, body {"text": words, "proxy": "echo"}
}

action send_invalid(body from not_json) {
  do http POST "/echo" to gateway.public with body body
  expect response with status 400, body {"error": "invalid_json"}
}

action preflight() {
  do http OPTIONS "/echo" to gateway.public
  expect response with status 204, headers {"Access-Control-Allow-Origin": "*", ...}
}

// The API has no route for the root.
action root() {
  do http GET "/" to gateway.public
  expect response with
    status 403,
    headers {"Access-Control-Allow-Origin": "*", ...},
    body {"message": "Missing Authentication Token"}
}
