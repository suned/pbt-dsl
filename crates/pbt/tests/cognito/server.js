// Answers GET /me with the username of the ID token in `Authorization: Bearer <token>`, checked as a
// verifier of Cognito's tokens checks it, against keys fetched from the issuer. Each variant other than
// `correct` leaves out one check, as a verifier tested only with tokens it signed itself might:
//
//   signature-unchecked  checks the claims, not the signature
//   alg-from-header      takes the algorithm from the token's header: `none` needs no signature, and HS256
//                        is checked with the key's PEM as the secret
//   issuer-prefix        accepts any issuer under the region's address, and fetches its keys
//   any-client           does not check the audience
//
//   node server.js <port> [--variant <name>]
const crypto = require("node:crypto");
const http = require("node:http");

const port = Number(process.argv[2]);
const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : "correct";

const POOL = process.env.USER_POOL_ID;
const CLIENT = process.env.CLIENT_ID;
const REGION = POOL.split("_")[0];
const PREFIX = `https://cognito-idp.${REGION}.amazonaws.com/`;
const ISSUER = PREFIX + POOL;

const keys = new Map();

async function keysOf(issuer) {
  if (!keys.has(issuer)) {
    const answer = await fetch(`${issuer}/.well-known/jwks.json`);
    if (!answer.ok) throw new Error(`keys: ${answer.status}`);
    keys.set(issuer, (await answer.json()).keys);
  }
  return keys.get(issuer);
}

const decode = (part) => JSON.parse(Buffer.from(part, "base64url").toString());

// The token's username, or null if it is not one of the app's ID tokens.
async function verify(token) {
  const parts = token.split(".");
  if (parts.length !== 3) return null;
  let header, claims;
  try {
    header = decode(parts[0]);
    claims = decode(parts[1]);
  } catch {
    return null;
  }
  const issuerOk =
    variant === "issuer-prefix"
      ? typeof claims.iss === "string" && claims.iss.startsWith(PREFIX)
      : claims.iss === ISSUER;
  if (!issuerOk) return null;
  const jwk = (await keysOf(claims.iss)).find((k) => k.kid === header.kid);
  const input = Buffer.from(`${parts[0]}.${parts[1]}`);
  const signature = Buffer.from(parts[2], "base64url");
  let signed;
  if (variant === "signature-unchecked") {
    signed = jwk !== undefined;
  } else if (variant === "alg-from-header" && header.alg === "none") {
    signed = true;
  } else if (variant === "alg-from-header" && header.alg === "HS256") {
    const pem = crypto.createPublicKey({ key: jwk, format: "jwk" }).export({ type: "spki", format: "pem" });
    const mac = crypto.createHmac("sha256", pem).update(input).digest();
    signed = jwk !== undefined && mac.equals(signature);
  } else {
    signed =
      header.alg === "RS256" &&
      jwk !== undefined &&
      crypto.verify("RSA-SHA256", input, crypto.createPublicKey({ key: jwk, format: "jwk" }), signature);
  }
  if (!signed) return null;
  if (claims.token_use !== "id") return null;
  if (variant !== "any-client" && claims.aud !== CLIENT) return null;
  if (!(claims.exp > Date.now() / 1000)) return null;
  return claims["cognito:username"];
}

function send(res, status, body) {
  const text = JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text) });
  res.end(text);
}

http
  .createServer(async (req, res) => {
    if (req.method !== "GET" || req.url !== "/me") return send(res, 404, { error: "not_found" });
    const auth = req.headers.authorization ?? "";
    try {
      const username = auth.startsWith("Bearer ") ? await verify(auth.slice(7)) : null;
      if (username === null) return send(res, 401, { error: "unauthorized" });
      send(res, 200, { username });
    } catch (e) {
      send(res, 500, { error: String(e.cause ?? e) });
    }
  })
  .listen(port, "127.0.0.1");
