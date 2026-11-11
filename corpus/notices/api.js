// The GraphQL API behind a REST API with a Cognito authorizer (ADR 0048): `follow` lets a user whose email
// is verified follow a topic, by the claims the authorizer passes on in payload format 1.0.
//
//   claim-types      compares `email_verified` with `true`, as a unit test with a hand-written event passes;
//                    the authorizer passes every claim on as text, so no one may follow anything
//   status-left-out  refuses a body that is not JSON without a `statusCode`, which a function URL answers
//                    with 200 and API Gateway with 502
const fs = require("node:fs");
const path = require("node:path");
const { buildSchema, graphql, GraphQLError } = require("graphql");
const { variant } = require("./variant.js");

const schema = buildSchema(fs.readFileSync(path.join(__dirname, "schema.graphql"), "utf8"));
const store = process.env.STORE_URL;

const root = {
  follows: async (_, { claims }) => {
    const r = await fetch(`${store}/follows/${encodeURIComponent(claims["cognito:username"])}`);
    return r.json();
  },
  follow: async ({ topic }, { claims }) => {
    const verified = variant === "claim-types" ? claims.email_verified === true : claims.email_verified === "true";
    if (!verified) {
      throw new GraphQLError("verify your email first", { extensions: { code: "FORBIDDEN" } });
    }
    const user = encodeURIComponent(claims["cognito:username"]);
    await fetch(`${store}/follows/${user}/${encodeURIComponent(topic)}`, { method: "PUT" });
    return true;
  },
};

const json = (statusCode, body) => ({
  statusCode,
  headers: { "Content-Type": "application/json", "Access-Control-Allow-Origin": "*" },
  body: JSON.stringify(body),
});

exports.handler = async (event) => {
  let request;
  try {
    request = JSON.parse(event.body ?? "");
  } catch {
    const refusal = json(400, { errors: [{ message: "the body is not JSON" }] });
    if (variant === "status-left-out") delete refusal.statusCode;
    return refusal;
  }
  const result = await graphql({
    schema,
    source: request.query,
    rootValue: root,
    contextValue: { claims: event.requestContext.authorizer.claims },
    variableValues: request.variables,
  });
  return json(200, result);
};
