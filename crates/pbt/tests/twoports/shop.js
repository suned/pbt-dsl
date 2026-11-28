// A shop as a Lambda function behind a function URL (ADR 0061): it restocks through the store's `admin`
// function and checks stock through its `api`, each at its own URL. It asks the Lambda Runtime API for work
// and needs no packages.
//
//   node shop.js [--variant <name>]
//
//   swapped   asks `admin` whether an item is stocked
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const api = `http://${process.env.AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation`;

async function post(url, body) {
  const answer = await fetch(url, { method: "POST", body: JSON.stringify(body) });
  const text = await answer.text();
  return { status: answer.status, body: text ? JSON.parse(text) : null };
}

async function handler(event) {
  const { item } = JSON.parse(event.body);
  if (event.rawPath === "/restock") {
    await post(`${process.env.STORE_ADMIN_URL}/stock`, { item });
    return { statusCode: 200, body: "{}" };
  }
  const store = variant === "swapped" ? process.env.STORE_ADMIN_URL : process.env.STORE_API_URL;
  const answer = await post(`${store}/has`, { item });
  return { statusCode: 200, body: JSON.stringify({ stocked: answer.body?.stocked === true }) };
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
