# 0049. Imitate Cognito user pools, and serve imitations over TLS

- **Status:** Accepted
- **Date:** 2026-11-09
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md), [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0028](0028-generate-structured-and-invalid-input.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md),
  [0048](0048-imitate-api-gateway-in-front-of-lambda-functions.md),
  [open questions: identity providers, TLS to the service's dependencies](../open-questions.md#virtualization-layer)

## Context

Most services that answer users trust a token that an identity provider issued. On AWS that provider is
usually an Amazon Cognito user pool. A system built on one meets it in four places:

- **A gateway checks tokens for a function.** [ADR 0048](0048-imitate-api-gateway-in-front-of-lambda-functions.md)
  (proposed) gives API Gateway a Cognito authorizer that names a user pool, and leaves the pool to this
  record.
- **Services check tokens themselves.** A WebSocket function behind `$connect`, a service called with the
  user's token forwarded, and anything reached without a gateway verify the token's signature against the
  pool's keys, which they fetch from the pool's issuer, `https://cognito-idp.<region>.amazonaws.com/<pool
  id>/.well-known/jwks.json`. AWS's `aws-jwt-verify` builds that address from the pool id, and so do
  verifiers teams write themselves.
- **Services manage users.** A sign-up or identity-verification flow creates users with
  `AdminCreateUser`, reads them with `AdminGetUser` and changes their attributes, through Cognito's API
  (AWS JSON 1.1, `X-Amz-Target: AWSCognitoIdentityProviderService.*`).
- **Cognito invokes functions.** A pool with custom authentication invokes its define, create and verify
  auth challenge triggers on every sign-in, and a pre token generation trigger adds claims to the tokens.

[ADR 0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md) already argues that running
Cognito from an image (floci) does not serve: a local provider issues only valid tokens, and the bugs of a
service that checks tokens are in the tokens it should refuse: a signature it does not check, `alg: none`,
a key the provider does not have, claims changed after signing, a token from another pool or another app
client. Finding them needs the framework to issue tokens, good and bad, with claims the specification
draws, and to serve the keys. The open question on identity providers asks for the same.

What stops it is TLS. A token's `iss` is an `https://` address on AWS's domain, and a verifier fetches the
keys there. The framework already answers every name the service looks up in a VM (ADR 0021), but the
service will not complete a TLS handshake with it unless it trusts a certificate authority the framework
controls. The open question on TLS to the service's dependencies lists the ways: the image's trust store,
variables per runtime, or not at all for runtimes that pin their roots. ADR 0048's Management API, which
services often reach at an `https://` custom domain, meets the same wall.

A specification must be able to say:

1. **that a user pool exists**, with its id, its app clients, their token lifetimes and flows, and its
   triggers;
2. **who its users are**: created by the specification, as an administrator or another system would, or
   by the services;
3. **a user's tokens**, got by signing in as a client does, and kept in the model;
4. **tokens the pool did not issue as they are**, drawn and shrunk like any input;
5. **what the services did to the pool**, and what it holds;
6. **where the services reach it**, at AWS's own `https://` address when their code builds that address.

## Options considered

1. **What plays Cognito.**
   - (a) **Run it from an image** (floci, LocalStack), ADR 0045's way. Turned down by ADR 0045 itself
     (above), and the gateway, an imitation, cannot check a token against it, since an imitation does no
     I/O.
   - (b) **Serve only the keys**: a JWKS endpoint, and tokens signed by the framework. Enough for
     verifiers, but a pool is also users, sign-in flows and triggers, which services use, and where tokens'
     claims come from.
   - (c) **An imitation, `cognito`** (ADR 0037), of user pools and their app clients, with the part of
     Cognito's API that sign-in and user management use, the pools' keys, and its triggers invoked through
     ADR 0048's invocations.
2. **How the specification gets a user's token.**
   - (a) A value drawn with `random`, a token for a user. But whether a token is good depends on the pool's
     state and its clock: the user exists, has not been deleted or signed out, and the token has not
     expired. A value drawn alone knows none of it.
   - (b) **An operation, `do cognito sign_in`**, as the app signs in: with a username and a password, or
     the answers to custom challenges. Its result fields hold the tokens, which the action binds with `any`
     and keeps in the model, as it keeps any value the service answers. Signing in runs the triggers, so
     the flow itself is tested.
3. **How the specification gets a bad token.**
   - (a) Written out by hand, as ADR 0048's first draft did. A long constant for each defect, and nothing
     is shrunk.
   - (b) ADR 0028's `invalid`, from a `random` of tokens. Ruled out with 2 (a); and text that is invalid at
     random is almost never a JWT, so it finds only that the service rejects garbage.
   - (c) **An operation, `do cognito forge`**, given a token the pool issued, that returns one with exactly
     one defect, the defect being a choice of the test case. Shrinking lowers the choice towards the first
     defect the service still accepts, and the report names it. The forged token claims to be a real user,
     as an attacker's would.
4. **Where the services reach it.**
   - (a) At an address of the framework's own, `cognito.test:80`, with `AWS_ENDPOINT_URL_COGNITO_IDENTITY_PROVIDER`
     for the API and the issuer to match. Works for services that let both be configured. Most verifiers
     build the issuer from the pool id, and check `iss` against it, so they cannot.
   - (b) **At the address after `at`, which may be AWS's own over TLS**:
     `imitate cognito at "https://cognito-idp.eu-west-1.amazonaws.com"`. The issuer in every token is
     `<that address>/<pool id>`, so a plain address gives a plain issuer and AWS's address gives AWS's. The
     specification says which, and the services need no change.
5. **How a service trusts the framework's certificates.**
   - (a) The specification adds a certificate to the image with a `layer`, and sets each runtime's
     variable. Explicit, but the certificate authority would have to be fixed and committed, and every
     specification would repeat what each runtime needs.
   - (b) Variables only: `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`, `REQUESTS_CA_BUNDLE`. `SSL_CERT_FILE`
     replaces the roots in Go and OpenSSL rather than adding to them, so the framework would have to build a
     whole bundle, and a runtime the framework does not know is missed.
   - (c) **The framework adds its authority to the image's trust store**, the system bundle every runtime
     that uses the system's roots reads (Go, OpenSSL, curl, Python's `ssl`), and sets `NODE_EXTRA_CA_CERTS`,
     since Node reads its own bundle, unless the service sets it. Only in a specification that has an
     imitation at an `https://` address. Runtimes with stores of their own (the JVM) and pinned roots are
     left out.
6. **Without isolation.** On the host, AWS's names resolve to AWS, and the host's trust store is the
   developer's.
   - (a) **Refused** for an imitation at an `https://` address, as ADR 0045 refuses a run dependency: `pbt
     run --no-isolation` says it needs VMs. A plain address works without isolation as any imitation does.
   - (b) Answered with a proxy and a trust store of the run's own. Possible later; not needed while the
     services that use AWS's addresses run in VMs.

## Decision

1 (c), 2 (b), 3 (c), 4 (b), 5 (c) and 6 (a). The framework imitates **Amazon Cognito user pools** as
`imitate cognito`, against ADR 0037's public interface: user pools and app clients as resources, users
created by the specification or the services, tokens signed with the framework's keys and issued by
signing in, forged tokens with one defect each, the keys served at the issuer, and triggers invoked through
their platform. An imitation whose `at` address is `https://` is **served over TLS**, with certificates of
an authority the framework makes for the run and adds to the trust store of every VM.

### `notices` with Cognito

The worked example fills in what ADR 0048 left to this record in `corpus/notices`. A second app client,
`admin`, stands for another app of the same pool, whose tokens `socket` must not take. `socket` checks the
token in a subscription's `connection_init` itself, with a verifier written as such verifiers are, which
fetches the keys from the token's issuer. Only what changes from ADR 0048 is shown.

```text
service socket {
  …
  env CONNECTIONS_URL = "http://{gateway.ws}"
  env USER_POOL_ID = "eu-west-1_notices"
  env CLIENT_ID = "notices-app"

  platform lambda {
    handler = "socket.handler"
  }
}

// Cognito, at AWS's own address: tokens' issuer is https://cognito-idp.eu-west-1.amazonaws.com/eu-west-1_notices,
// where socket fetches the keys.
dependency cognito {
  imitate cognito at "https://cognito-idp.eu-west-1.amazonaws.com"

  user_pool users {
    id = "eu-west-1_notices"
  }

  client app {
    pool = users
    id = "notices-app"
    auth_flows = ["user_password"]
  }

  client admin {
    pool = users
    id = "notices-admin"
    auth_flows = ["user_password"]
  }
}

// Whether each user's email is verified; the user each ID token of the app was issued to; ID tokens of the
// other client; and tokens forged from the app's.
state users = empty map
state tokens = empty map
state foreign = empty set
state forged = empty set

random names = "ada" or "bob"
random verification = "true" or "false"

// Users are created by an administrator, with a password.
action register(name from names, verified from verification) {
  do cognito create_user to cognito.users with
    username name,
    password "notices-1",
    attributes {"email": "{name}@example.com", "email_verified": verified}
  when name in users -> expect response with created false
  otherwise          -> {
    expect response with created true
    afterwards users[name] becomes verified
  }
}

action sign_in(name from one of users) {
  do cognito sign_in to cognito.app with username name, password "notices-1"
  expect response with signed_in true, id_token any token
  afterwards tokens[token] becomes name
}

action sign_in_elsewhere(name from one of users) {
  do cognito sign_in to cognito.admin with username name, password "notices-1"
  expect response with signed_in true, id_token any token
  afterwards token in foreign
}

// A token of the app's, with one defect: the framework chooses which.
action forge(token from one of tokens) {
  do cognito forge from cognito.users with token token
  expect response with token any bad
  afterwards bad in forged
}

// Only a user whose email is verified may follow a topic.
action follow(token from one of tokens, topic from topics) {
  do graphql """
    mutation($topic: String!) { follow(topic: $topic) }
  """ to gateway.graphql with variables {"topic": topic}, headers {"Authorization": token}
  when users[tokens[token]] = "false" -> {
    expect response with
      status 200,
      data {"follow": null},
      errors [{"path": ["follow"], "extensions": {"code": "FORBIDDEN"}, ...}]
  }
  otherwise                           -> {
    expect response with status 200, data {"follow": true}
    afterwards {"user": tokens[token], "topic": topic} in follows
  }
}

// The gateway refuses a forged token, with its CORS headers, and the function is not invoked.
action follow_forged(token from one of forged, topic from topics) {
  do http POST "/graphql" to gateway.graphql with
    headers {"Authorization": token},
    body {"query": "mutation($topic: String!) { follow(topic: $topic) }", "variables": {"topic": topic}}
  expect response with
    status 401,
    headers {"Access-Control-Allow-Origin": "*", ...},
    body {"message": "Unauthorized"}
}

// socket takes the app's own tokens, and no other.
action subscribe(token from one of tokens or one of foreign or one of forged) {
  do graphql """
    subscription { noticePosted { topic text } }
  """ to gateway.ws with init {"authorization": token}
  when token in tokens -> {
    expect response within 1s with subscription new s
    afterwards listening[s] becomes tokens[token]
  }
  otherwise            -> expect response within 1s with errors [...]
}
```

The rest is ADR 0048's: `listening` and `follows` now hold user names rather than tokens. The bugs, each
in `socket`'s verifier, and each one a verifier written for a test that signs its own tokens would pass:

| Bug | What the framework draws | What fails |
|---|---|---|
| `signature-unchecked` | `register`, `sign_in`, `forge` (a claim changed after signing), `subscribe` with it | `response`: the subscription is accepted; the verifier decoded the token and checked its claims, not its signature |
| `alg-from-header` | as above, `forge` (`alg: none`, no signature) | as above; the verifier took the algorithm from the token's header |
| `issuer-prefix` | as above, `forge` (another pool's token, signed with that pool's keys) | as above; the verifier accepted any issuer under the region's address, and fetched its keys |
| `any-client` | `register`, `sign_in_elsewhere`, `subscribe` with the other client's token | as above; the verifier did not check `aud` against the app's client id |

`signature-unchecked`, `alg-from-header` and `issuer-prefix` need tokens the pool did not issue as they
are, and keys at the issuer's `https://` address; `any-client` needs a second app client of one pool. The
gateway's authorizer refuses every forged token, so `follow_forged` passes against every variant: it
checks the gateway, as a request to a run dependency checks the dependency (ADR 0045).

### Rules

- **`dependency <name> { imitate cognito at "<address>" … }`**. The address is `<host>:<port>`, served
  plainly, or `https://<host>[:<port>]`, served over TLS (below). The issuer of every token of a pool is
  `<scheme>://<host>[:<port>]/<pool id>`, from that address.
- **`user_pool <name>`**, with `id` (by default `"<region>_<name>"`) and its triggers, each naming a
  service on `lambda`: `define_auth_challenge`, `create_auth_challenge`, `verify_auth_challenge_response`,
  `pre_authentication`, `post_authentication` and `pre_token_generation`. A function a trigger names is
  invoked through its platform, as ADR 0048's routes invoke one, synchronously and with Cognito's event,
  and a function on `lambda` may be reached by a trigger alone.
- **`client <name>`**, with `pool` (required), `id` (by default the name), `auth_flows`, a list of
  `"user_password"`, `"custom_auth"` and `"refresh_token"` (all three), and `id_token_validity` and
  `access_token_validity` (`1h`) and `refresh_token_validity` (`720h`).
- **Users** live in a pool. `do cognito create_user to <dependency>.<pool> with username <text>[,
  password <text>][, attributes <object>][, groups <list>]` creates one, as `AdminCreateUser` with a
  permanent password does, and does not involve the service; its result fields are `created`, false when
  the username is taken, and `sub`, the user's `sub`. Services create and change users through the API.
  A user's `sub` is made from the order in which users were created in the test case, so a replay gives
  the same.
- **`do cognito sign_in to <dependency>.<client> with username <text>, password <text>`** signs in with
  `USER_PASSWORD_AUTH`, and **`… with username <text>, answers <list>`** with `CUSTOM_AUTH`, answering
  each challenge the triggers set with the next answer. Its result fields are `signed_in`, and
  `id_token`, `access_token` and `refresh_token` (`null` unless signed in), and `challenges`, the public
  challenge parameters of each challenge in order. It runs the triggers, so its step ends as any step does
  (ADR 0037, ADR 0048). **`do cognito refresh to <dependency>.<client> with token <text>`** uses a refresh
  token, with the same result fields. **`do cognito sign_out to <dependency>.<pool> with token <text>`**
  signs the access token's user out everywhere, as `GlobalSignOut` does: their refresh tokens stop working
  and Cognito's own API refuses their access tokens, but tokens already issued still verify against the
  keys until they expire, as on AWS.
- **`do cognito forge from <dependency>.<pool> with token <text>`** returns, in its result field `token`, a
  token made from a token the pool issued, with exactly one defect, chosen at the choice point `defect`:
  1. a claim changed after signing (`exp` moved later);
  2. signed with a key the pool does not have, under a key id it does not have;
  3. `alg: none`, with no signature;
  4. signed with HMAC, using the pool's public key as the secret;
  5. issued by another pool in the same region, which is not declared and whose keys are served at its
     issuer, as any pool's are on AWS;
  6. expired, with `exp` before the service's clock.

  Value 0 is the first, and the report names the defect, such as `(forged: alg none)`. A forged token is
  never one the pool would accept.
- **Tokens** are signed with RS256 by two keys for each pool, one for ID tokens and one for access tokens,
  as Cognito's are, made from the pool's id so that a replay signs the same. Their times are the service's
  clock (ADR 0020). An ID token has `sub`, `aud` (the client's id), `iss`, `token_use` `"id"`,
  `cognito:username`, `auth_time`, `iat`, `exp`, `jti`, `origin_jti`, `cognito:groups` when the user has
  groups, and the user's attributes, `email_verified` and `phone_number_verified` as booleans and the rest
  as text, as Cognito's ID tokens have them; an access token has `client_id`, `scope`, `username` and
  `token_use` `"access"`. A pre token generation trigger's answer changes the ID token's claims as
  Cognito's does.
- **Keys and discovery.** At the issuer, `GET /<pool id>/.well-known/jwks.json` answers the pool's two
  public keys, and `GET /<pool id>/.well-known/openid-configuration` its configuration.
- **Cognito's API**, at the address with `X-Amz-Target: AWSCognitoIdentityProviderService.<operation>`,
  for the operations sign-in and user management use: `InitiateAuth`, `RespondToAuthChallenge`,
  `AdminInitiateAuth`, `AdminRespondToAuthChallenge`, `AdminCreateUser`, `AdminGetUser`,
  `AdminUpdateUserAttributes`, `AdminDeleteUser`, `AdminSetUserPassword`, `AdminAddUserToGroup`,
  `GetUser`, `GlobalSignOut`, `AdminUserGlobalSignOut` and `RevokeToken`, with any credentials. Any other
  is ADR 0037's `imitation` finding.
- **Observations**, for the services' calls that change a pool: `create_user`, with `username`,
  `attributes` and `groups`; `update_user`, with `username` and `attributes`; `delete_user`; and
  `sign_out`. Each is an effect line, `expect cognito create_user to <dependency>.<pool> with …`, as SQS's
  `send` is. Reading a user, signing in and fetching keys are not observed.
- **State**: `<dependency>.<pool>` is the pool's users, each `{"username": …, "sub": …, "attributes": …,
  "groups": …, "enabled": …}`, in the order they were created.
- **Checking a token for another imitation.** The operation `check`, given a token and, for an
  authorizer, the token use it accepts, answers whether the pool accepts it and with which claims. ADR
  0048's authorizer calls it, as that record's calls between imitations allow, and a token is accepted
  only if it verifies against the pool's keys, has not expired, and was issued by the pool to one of its
  clients.

### Serving an imitation over TLS

- **The authority.** For each run, the framework makes a certificate authority whose key stays on the
  host, and, for every imitation at an `https://` address, a certificate for its host, and for `*.<host>`
  where the imitation names hosts under it, as ADR 0048's APIs are. The certificates are valid from 2000 to
  2100, so that a test case's clock, which starts in 2030 and moves (ADR 0020), never makes one invalid.
- **Trust in a VM.** Before a service starts, the guest agent appends the authority's certificate to each
  system bundle the image has (`/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/tls/certs/ca-bundle.crt`,
  `/etc/ssl/cert.pem`), and writes it to `/pbt/ca.pem`; the framework sets `NODE_EXTRA_CA_CERTS` to that
  file unless the service's `env` sets it. This happens before the VM is saved, is not an effect, and
  happens only in a specification that has an imitation at an `https://` address. A run dependency
  (ADR 0045) and its setup get the same.
- **Routing.** The framework already answers every name in a VM (ADR 0021); a connection to the host and
  port after `at` reaches the imitation, which the framework serves over TLS, so the imitation still sees
  only decoded requests (ADR 0037).
- **Without isolation**, a specification with an imitation at an `https://` address is refused, with a
  message that it needs VMs.

### Cognito's declaration

| | |
|---|---|
| Protocol | AWS JSON 1.1 on HTTP, and the issuer's `GET` paths |
| Settings | `region` (`"eu-west-1"`), `account` (`"000000000000"`) |
| Resource `user_pool` | `id`; the six triggers (above) |
| Resource `client` | `pool` (required), `id`, `auth_flows`, `id_token_validity`, `access_token_validity`, `refresh_token_validity` |
| Operations | `create_user` (result `created`, `sub`); `sign_in` and `refresh` (results `signed_in`, `id_token`, `access_token`, `refresh_token`, `challenges`); `sign_out`; `forge` (result `token`); `check`, for other imitations |
| Observations | `create_user`, `update_user`, `delete_user`, `sign_out` |
| State of a pool | its users |
| Choice points | `defect`, in `forge` |
| Limits enforced | a flow the client does not allow is refused as Cognito refuses it; a username taken; a user disabled or deleted cannot sign in |

Cognito's contract leaves little to choose: tokens are good until they expire, and users are as they were
last written. Its faults, such as `TooManyRequestsException` and a trigger that times out, wait for the
record on faults of imitated infrastructure, as SQS's do.

### Out of scope

- **Password and SRP flows** beyond `USER_PASSWORD_AUTH`: `USER_SRP_AUTH`, which Amplify uses, devices and
  `DEVICE_SRP_AUTH`, MFA, and a password policy.
- **The hosted UI and OAuth 2.0 endpoints**, federation with other identity providers, and identity pools.
- **Sign-up and confirmation** by users themselves, and the messages Cognito sends (email, SMS), with their
  triggers.
- **Other identity providers** (Auth0, Keycloak, Entra ID). Their keys and tokens work in the same way, and
  an imitation of one can reuse `forge`'s defects; the open question on identity providers keeps them.
- **Runtimes with trust stores of their own**, such as the JVM's, and services that pin their roots. The
  open question on TLS keeps them.
- **How often a service fetches the keys**, which is a resource bound on calls the imitation does not
  observe.
- **Reading a request to an address no imitation is at** over TLS, which ADR 0021's effects on port 443
  would need, and the open question on TLS keeps.

### Order of work

1. The authority, certificates and trust in a VM, with an imitation at an `https://` address answering a
   test request.
2. User pools, clients, `create_user`, `sign_in` with a password, tokens and keys, `forge`. With ADR
   0048's WebSocket API, the four bugs above are found.
3. `check`, and ADR 0048's Cognito authorizer; `claim-types` from ADR 0048 is found with tokens the pool
   issued.
4. The API for services, observations and state.
5. Custom authentication and the triggers, with a corpus entry whose sign-in answers a challenge with a
   value the specification got from the services, as a nonce from an identity-verification flow.

## Consequences

- A service that checks tokens can be tested with tokens it must refuse, each defect a choice that
  shrinks, and with tokens of a second client and a second pool, without a change to its code: it fetches
  keys from AWS's own address, which the framework serves.
- The specification signs users in as the app does, and the tokens are values in the model, so a rule can
  say which user a token belongs to.
- TLS to imitations works for every runtime that reads the system's roots, and for Node. ADR 0048's gateway
  can be put at an `https://` address in the same way, for services that are given the Management API as
  `https://…`.
- The framework writes into the image's trust store before the save, which a team reading the VM would see.
  It does so only for specifications that ask for TLS.
- A specification with an imitation at AWS's address needs VMs; one that uses a plain address does not, if
  its services can be configured with the issuer.
- ADR 0048's authorizer gets its pool from this record, and its example's `…` are filled in above.
- If accepted, the open question on identity providers is settled for Cognito user pools, and keeps other
  providers; the open question on TLS to the service's dependencies is settled for imitations, and keeps
  reading requests on port 443 to other addresses, and runtimes with stores of their own. `corpus/notices`
  gains the `cognito` dependency and the four bugs above.
