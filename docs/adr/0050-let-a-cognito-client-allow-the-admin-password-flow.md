# 0050. Let a Cognito client allow the admin password flow

- **Status:** Proposed
- **Date:** 2026-11-10
- **Deciders:** project owner
- **Related:** [0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md)

## Context

[ADR 0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md) gives a Cognito `client` an
`auth_flows` setting, a list of `"user_password"`, `"custom_auth"` and `"refresh_token"` (all three by
default), and lists `AdminInitiateAuth` among the operations services may call. A service calls it from a
backend, with the flow `ADMIN_USER_PASSWORD_AUTH` (or its old name, `ADMIN_NO_SRP_AUTH`), and on AWS the
client must allow that flow on its own: Terraform's `explicit_auth_flows` has
`ALLOW_ADMIN_USER_PASSWORD_AUTH` beside `ALLOW_USER_PASSWORD_AUTH`, and a client with only one of them
refuses the other with `InvalidParameterException` ("… flow not enabled for this client").

ADR 0049 has no value for the admin flow. Until this is decided, the imitation lets `"user_password"`
allow both, which is more lenient than AWS: a client whose Terraform forgets
`ALLOW_ADMIN_USER_PASSWORD_AUTH` works against the imitation and fails when deployed, the kind of
difference the framework exists to rule out.

## Options considered

1. **Keep it lenient**: `"user_password"` allows both flows. Nothing changes for specifications, but the
   imitation accepts a call AWS refuses, and a specification cannot say which a client allows.
2. **A fourth value, `"admin_user_password"`**, for `ALLOW_ADMIN_USER_PASSWORD_AUTH`, independent of
   `"user_password"`; the default, a client that sets no `auth_flows`, allows all four. Each value is one of
   Terraform's, so a client is written as its Terraform declares it; a specification that leaves
   `auth_flows` out behaves as today.
3. **Terraform's own names**, `"ALLOW_USER_PASSWORD_AUTH"` and so on, for every value. Copying from
   Terraform is easier, but it changes the three values ADR 0049 settled for one that was missing, and the
   rest of a specification's settings are written in lower case.

## Decision

Option 2. A Cognito client's `auth_flows` is a list of `"user_password"`, `"admin_user_password"`,
`"custom_auth"` and `"refresh_token"`, all four by default. `InitiateAuth` with `USER_PASSWORD_AUTH`
needs `"user_password"`; `AdminInitiateAuth` with `ADMIN_USER_PASSWORD_AUTH` or `ADMIN_NO_SRP_AUTH` needs
`"admin_user_password"`; a client without the flow refuses it as Cognito does, with
`InvalidParameterException` and "<flow> flow not enabled for this client". `do cognito sign_in` signs in
as the app does, with `"user_password"`, as before.

## Consequences

- A client is checked against AWS's rule, and `pbt check` reports a value outside the four.
- A specification that lists `auth_flows` and whose services call `AdminInitiateAuth` must add
  `"admin_user_password"`, as its Terraform must; one that leaves `auth_flows` out is unchanged.
- This amends one rule of ADR 0049, which is otherwise as accepted.
