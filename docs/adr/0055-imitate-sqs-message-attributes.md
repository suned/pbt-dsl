# 0055. Imitate SQS message attributes

- **Status:** Proposed
- **Date:** 2026-11-24
- **Deciders:** project owner
- **Related:** [0021](0021-effects-in-the-dsl.md), [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0040](0040-make-the-dsl-s-syntax-consistent.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md); open question "Message attributes"

## Context

[ADR 0038](0038-imitated-infrastructure-in-the-dsl.md) left SQS's message attributes out of its slice. The
imitation refuses a send that carries them as not implemented, which is an `imitation` finding, so a
service that sends them cannot run against it at all.

A specification of a real system ran into this. Its services share one task queue per service, and the
sender names each task's kind in a `taskName` attribute: the consumer routes on that attribute, and fails a
message without one. core-service sends such a task whenever it grants a referral's cash, so it could not
run live in that specification, and was imitated from a specification of its own instead. The shared code
also adds a `latencyOrigin` attribute to a send when the request it serves carries one, with a value that
differs from call to call.

What a specification needs to say:

1. **what a send of the service's must carry**: the kind of task, beside the body. A body alone does not
   say whether the consumer will route the message where it should;
2. **what another producer sends**, with attributes, so that a consumer that routes on them can be driven;
3. **attributes it does not care about**, such as `latencyOrigin`, left open.

SQS's own shape for an attribute is `{"DataType": "String", "StringValue": "…"}`: a data type, `String`,
`Number` or `Binary`, optionally followed by a custom suffix such as `String.json`, and a value of the
matching kind. A `Number` is a decimal of up to 38 digits, carried as text. SQS answers a send with an MD5
digest of the attributes, and a receive with the digest and the attributes the receive asked for by name.
The AWS SDKs check both digests, so an imitation that accepts attributes has to compute them as SQS does.
Lambda's poller asks for every attribute, and passes them to the function in each record's
`messageAttributes`.

## Options considered

1. **The field's name.**
   - (a) `headers`, the word HTTP's fields use. A reader of SQS code knows them as attributes, and an
     imitation declares its own words (ADR 0032, ADR 0038).
   - (b) **`attributes`**, SQS's word, on `do sqs send` and on the `send` effect line, beside `body`,
     `group` and `deduplication`.
2. **How an attribute is written.**
   - (a) SQS's shape: `{"taskName": {"DataType": "String", "StringValue": "ApproveReferralGrant"}}`.
     Says everything, including custom types, but repeats the type on every line for what is nearly always
     text.
   - (b) **The value alone, its kind giving the type**: text is a `String` attribute and an integer a
     `Number` attribute, `{"taskName": "ApproveReferralGrant"}`. A `Number` that is not a 64-bit integer,
     a `Binary` attribute and a custom type cannot be written, and a send that carries one stays an
     `imitation` finding.
   - (c) Every attribute as text, whatever its type. Simplest, but a `Number` sent as a `String`, which a
     consumer may treat differently, would match.
3. **How the effect line matches them.**
   - (a) Like HTTP headers, as a subset: attributes the line does not name are allowed.
   - (b) **As the language matches any object** (ADR 0021, ADR 0040): exactly the attributes the line
     names, and others too only when it ends with `...`. A line that leaves the field out does not check
     attributes, as a line that leaves out `group` does not check the group.
4. **What the queue's state holds.** `sqs.<queue>` is the bodies of its messages (ADR 0038).
   - (a) Each message as an object of its body and attributes. Changes every specification that reads a
     queue, for a need none has shown.
   - (b) **The bodies, as now.** What a send carried is stated by its effect line.

## Decision

1b, 2b, 3b and 4b. In SQS's declaration (ADR 0038), the operation `send` and the observation `send` gain
the field `attributes`.

A service's send, with the attribute that routes it and anything else allowed:

```text
expect sqs send to sqs.core_tasks with
  body {"fundingTransactionId": "referral-grant-{user}"},
  attributes {"taskName": "ApproveReferralGrant", ...}
```

Another producer's send:

```text
do sqs send new t to sqs.core_tasks with
  body {"fundingTransactionId": transaction},
  attributes {"taskName": "ApproveReferralGrant"}
```

### Rules

- **`attributes <object>`** on `do sqs send` gives the message its attributes: each field is one, text as
  a `String` and an integer as a `Number`. Any other value, or empty text, is a mistake in the
  specification, reported when the send is performed, since its values are not known before. Without the
  field the message has none.
- **`attributes <pattern>`** on `expect sqs send` matches the attributes of the message the call sent, as
  an object pattern matches an object: exactly the attributes it names unless it ends with `...`; a value,
  or `any <name>`, for each. A `String` attribute is text and a `Number` an integer, so `"5"` does not
  match a `Number` of 5. A line without the field does not check attributes.
- **The imitation** keeps a message's attributes, answers a send with their MD5 digest, and answers a
  receive with the attributes it names in `MessageAttributeNames` (`All`, `.*`, a name, or a prefix
  ending in `.*`) and their digest, as SQS does. A message's attributes count towards its size. Lambda's
  poller (ADR 0043) passes every attribute to the function in the record's `messageAttributes`.
- **Still not implemented**, and an `imitation` finding: a `Binary` attribute, a custom type, a `Number`
  that is not a 64-bit integer, more than ten attributes on one message, and message system attributes
  such as `AWSTraceHeader`.

### Out of scope

- A send's `DelaySeconds` in an effect line. The imitation honours it, but a line cannot state it.
- Attributes on messages that EventBridge sends to a queue (ADR 0047): a target that names a queue sends
  none, as AWS's does.
- Reading a queue's attributes in `sqs.<queue>`.

## Consequences

- A service that sends tasks with attributes runs against the imitation, and the specification states
  what each task must carry. core-service can then run live in the referral specification, with each
  grant's task stated by an effect line.
- A consumer that routes on attributes can be driven by `do sqs send`.
- Specifications that use SQS today do not change: none sends or expects attributes.
- `pbt-sqs` stores attributes and computes SQS's digest of them; `pbt-lambda`'s event source fills
  `messageAttributes`, which it now leaves empty.
- If accepted, the open question "Message attributes" is settled, and `docs/language.md`'s SQS section
  gains the field.
