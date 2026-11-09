// loyalty is the function a rule on the shop's bus invokes asynchronously with every large order delivered
// or refunded: it awards the order's total as points, and revokes them on a refund (SPEC.md).
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"time"

	"github.com/aws/aws-lambda-go/events"
	"github.com/aws/aws-lambda-go/lambda"

	"pbt-dsl/corpus/loyalty/internal/variant"
)

// How long an award lasts.
const lifetime = 365 * 24 * time.Hour

var (
	name   string
	ledger string
	// How many times this environment has been invoked with each order delivered; only award-per-delivery
	// uses it.
	seen = map[string]int{}
)

var errNotEnrolled = errors.New("the customer is not enrolled")

type outcome struct {
	Order    string `json:"order"`
	Customer string `json:"customer"`
	Total    int64  `json:"total"`
}

type entry struct {
	ID        string `json:"id"`
	Customer  string `json:"customer"`
	Points    int64  `json:"points"`
	ExpiresAt *int64 `json:"expires_at,omitempty"`
}

// exists says whether the ledger has the entry `id`.
func exists(id string) (bool, error) {
	resp, err := http.Get(ledger + "/entries/" + id)
	if err != nil {
		return false, err
	}
	defer resp.Body.Close()
	switch resp.StatusCode {
	case 200:
		return true, nil
	case 404:
		return false, nil
	}
	return false, fmt.Errorf("GET /entries/%s: %d", id, resp.StatusCode)
}

// record records an entry; recording one the ledger has already is not an error.
func record(e entry) error {
	body, _ := json.Marshal(e)
	resp, err := http.Post(ledger+"/entries", "application/json", bytes.NewReader(body))
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	switch resp.StatusCode {
	case 200, 201:
		return nil
	case 409:
		if name == "error-swallowed" {
			// Logged and dropped: Lambda takes the invocation as a success and never retries it.
			fmt.Fprintf(os.Stderr, "%s: not enrolled\n", e.ID)
			return nil
		}
		return errNotEnrolled
	}
	return fmt.Errorf("POST /entries: %d", resp.StatusCode)
}

func award(o outcome, at time.Time) error {
	id := "award-" + o.Order
	if name == "award-per-delivery" {
		// Each attempt numbered, so that a retry is never taken for an earlier attempt's award.
		seen[o.Order]++
		if n := seen[o.Order]; n > 1 {
			id = fmt.Sprintf("%s-%d", id, n)
		}
	}
	for _, other := range []string{id, "revoke-" + o.Order} {
		if done, err := exists(other); err != nil || done {
			return err
		}
	}
	if name == "expiry-from-now" {
		at = time.Now()
	}
	expires := at.Add(lifetime).Unix()
	return record(entry{ID: id, Customer: o.Customer, Points: o.Total, ExpiresAt: &expires})
}

func revoke(o outcome) error {
	id := "revoke-" + o.Order
	if done, err := exists(id); err != nil || done {
		return err
	}
	awarded, err := exists("award-" + o.Order)
	if err != nil {
		return err
	}
	points := int64(0)
	if awarded {
		points = -o.Total
	} else if name == "refund-before-award" {
		// Nothing to revoke yet, so nothing is recorded.
		return nil
	}
	return record(entry{ID: id, Customer: o.Customer, Points: points})
}

func handle(_ context.Context, ev events.EventBridgeEvent) error {
	var o outcome
	if json.Unmarshal(ev.Detail, &o) != nil || o.Order == "" {
		return nil
	}
	switch ev.DetailType {
	case "OrderDelivered":
		return award(o, ev.Time)
	case "OrderRefunded":
		return revoke(o)
	}
	return nil
}

func main() {
	name, _ = variant.Parse(false)
	ledger = os.Getenv("LEDGER_URL")
	lambda.Start(handle)
}
