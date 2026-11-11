// Takes notices from an SQS event source and posts each one to every subscription in the store, through the
// Management API (ADR 0048). A connection that answers 410 has gone, whether or not `$disconnect` said so:
// it is removed, and the others still hear of the notice.
//
//   node publisher.js [--variant <name>]
//
//   stale-stops-fanout  fails at the first connection that answers 410, so that every subscriber after it
//                       hears nothing, and the notice comes again
const serve = require("./runtime.js");

const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";
const store = process.env.STORE_URL;

serve(async (event) => {
  for (const record of event.Records) {
    const notice = JSON.parse(record.body);
    const subscriptions = await (await fetch(`${store}/subscriptions`)).json();
    for (const [connection, { id }] of Object.entries(subscriptions)) {
      const r = await fetch(`${process.env.CONNECTIONS_URL}/@connections/${encodeURIComponent(connection)}`, {
        method: "POST",
        body: JSON.stringify({ id, type: "next", payload: { data: { noticePosted: notice } } }),
      });
      if (r.status === 410) {
        if (variant === "stale-stops-fanout") {
          throw new Error(`connection ${connection} is gone`);
        }
        await fetch(`${store}/subscriptions/${encodeURIComponent(connection)}`, { method: "DELETE" });
      } else if (!r.ok) {
        throw new Error(`posting to ${connection} answered ${r.status}`);
      }
    }
  }
  return {};
});
