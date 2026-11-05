// events is the referral function behind an SQS event source: it records signups that came through a
// referral, and pays both rewards on the referred user's first filled order (SPEC.md).
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/aws/aws-lambda-go/events"
	"github.com/aws/aws-lambda-go/lambda"

	"pbt-dsl/corpus/referrals/internal/referrals"
	"pbt-dsl/corpus/referrals/internal/variant"
	"pbt-dsl/corpus/referrals/internal/web"
)

var name string

// Grants made since this environment started; only counter-ids uses it.
var granted int

type message struct {
	Type string  `json:"type"`
	User string  `json:"user"`
	Ref  *string `json:"ref"`
}

// parse reads a signup or a filled order. ok is false for any other body, which is dropped.
func parse(body string) (m message, ok bool) {
	var fields map[string]json.RawMessage
	if json.Unmarshal([]byte(body), &fields) != nil {
		return m, false
	}
	dec := json.NewDecoder(bytes.NewReader([]byte(body)))
	dec.DisallowUnknownFields()
	if dec.Decode(&m) != nil || !web.User.MatchString(m.User) {
		return m, false
	}
	switch m.Type {
	case "signed_up":
		_, hasRef := fields["ref"]
		return m, len(fields) == 3 && hasRef && (m.Ref == nil || web.User.MatchString(*m.Ref))
	case "order_filled":
		return m, len(fields) == 2
	}
	return m, false
}

func transactionID(id string) string {
	if name == "counter-ids" {
		granted++
		return fmt.Sprintf("referral-%d", granted)
	}
	return id
}

// pay pays one leg, unless it is paid already, and records it as granted.
func pay(r *referrals.Redemption, leg *string, user string, amount int, id string) error {
	if *leg != referrals.Awaiting {
		return nil
	}
	err := referrals.Grant(user, amount, transactionID(id))
	if errors.Is(err, referrals.ErrRefused) && name == "refusal-deleted" {
		// Taken as done: the message is deleted and the leg is never paid.
		return errDropped
	}
	if err != nil {
		return err
	}
	*leg = referrals.Granted
	return referrals.Put(*r)
}

var errDropped = errors.New("dropped")

// handle applies one message; an error leaves it to be delivered again.
func handle(body string) error {
	if name == "poison-hangs" {
		// Waits for a body that parses, which a message's body never becomes.
		for json.Unmarshal([]byte(body), new(any)) != nil {
			time.Sleep(100 * time.Millisecond)
		}
	}
	m, ok := parse(body)
	if !ok {
		return nil
	}
	switch m.Type {
	case "signed_up":
		if m.Ref == nil || *m.Ref == m.User {
			return nil
		}
		err := referrals.Create(referrals.Redemption{
			User:         m.User,
			Sharer:       *m.Ref,
			Reward:       referrals.Awaiting,
			SharerReward: referrals.Awaiting,
		})
		if errors.Is(err, referrals.ErrExists) {
			return nil
		}
		return err
	default:
		r, ok, err := referrals.Get(m.User)
		if err != nil || !ok {
			return err
		}
		if err := pay(&r, &r.Reward, r.User, referrals.Reward, "referral-grant-"+r.User); err != nil {
			return err
		}
		return pay(&r, &r.SharerReward, r.Sharer, referrals.SharerReward, "referral-sharer-"+r.User)
	}
}

func main() {
	name, _ = variant.Parse(false)

	lambda.Start(func(_ context.Context, ev events.SQSEvent) (events.SQSEventResponse, error) {
		var resp events.SQSEventResponse
		for _, record := range ev.Records {
			err := handle(record.Body)
			if err == nil || errors.Is(err, errDropped) {
				continue
			}
			id := record.MessageId
			if name == "item-id-receipt" {
				id = record.ReceiptHandle
			}
			resp.BatchItemFailures = append(resp.BatchItemFailures, events.SQSBatchItemFailure{ItemIdentifier: id})
		}
		return resp, nil
	})
}
