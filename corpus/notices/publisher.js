// Takes notices other services send to an SQS queue, and posts each one, through the Management API, to
// every subscription whose user follows its topic (ADR 0048). A connection that answers 410 has gone,
// whether or not `$disconnect` said so: it is removed, and the others still hear of the notice.
//
//   stale-stops-fanout  fails at the first connection that answers 410, so that the notice is not deleted
//                       and every subscriber after it hears nothing
const { variant } = require("./variant.js");

const store = process.env.STORE_URL;

async function follows(user) {
  return (await fetch(`${store}/follows/${encodeURIComponent(user)}`)).json();
}

exports.handler = async (event) => {
  for (const record of event.Records) {
    const notice = JSON.parse(record.body);
    const connections = await (await fetch(`${store}/connections`)).json();
    for (const c of connections) {
      if (c.subscription === null || !(await follows(c.user)).includes(notice.topic)) continue;
      const r = await fetch(`${process.env.CONNECTIONS_URL}/@connections/${encodeURIComponent(c.id)}`, {
        method: "POST",
        body: JSON.stringify({ id: c.subscription, type: "next", payload: { data: { noticePosted: notice } } }),
      });
      if (r.status === 410) {
        if (variant === "stale-stops-fanout") throw new Error(`connection ${c.id} is gone`);
        await fetch(`${store}/connections/${encodeURIComponent(c.id)}`, { method: "DELETE" });
      } else if (!r.ok) {
        throw new Error(`posting to ${c.id} answered ${r.status}`);
      }
    }
  }
  return {};
};
