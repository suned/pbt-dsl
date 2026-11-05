// Package referrals is what the two functions share: the redemption record, and clients for the store and
// the bank, found through STORE_URL and BANK_URL.
package referrals

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"time"
)

const (
	Reward       = 100 // paid to the referred user on their first filled order
	SharerReward = 50  // paid to the user who shared the link, at the same time

	Awaiting = "awaiting_first_trade"
	Granted  = "granted"
)

// A Redemption is the one referral a user signed up with.
type Redemption struct {
	User         string `json:"user"`
	Sharer       string `json:"sharer"`
	Reward       string `json:"reward"`
	SharerReward string `json:"sharer_reward"`
}

var client = &http.Client{Timeout: 5 * time.Second}

// ErrExists is a create of a redemption the store already has.
var ErrExists = errors.New("redemption exists")

// ErrRefused is a grant the bank refused because the account is not open.
var ErrRefused = errors.New("account not ready")

func call(method, url string, body any, header map[string]string) (int, []byte, error) {
	var reader *bytes.Reader
	if body != nil {
		b, _ := json.Marshal(body)
		reader = bytes.NewReader(b)
	} else {
		reader = bytes.NewReader(nil)
	}
	req, err := http.NewRequest(method, url, reader)
	if err != nil {
		return 0, nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	for k, v := range header {
		req.Header.Set(k, v)
	}
	resp, err := client.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer resp.Body.Close()
	var buf bytes.Buffer
	_, err = buf.ReadFrom(resp.Body)
	return resp.StatusCode, buf.Bytes(), err
}

func itemURL(user string) string {
	return os.Getenv("STORE_URL") + "/items/redemption-" + user
}

// Get reads a user's redemption; ok is false when there is none.
func Get(user string) (r Redemption, ok bool, err error) {
	status, body, err := call("GET", itemURL(user), nil, nil)
	switch {
	case err != nil:
		return r, false, err
	case status == 404:
		return r, false, nil
	case status != 200:
		return r, false, fmt.Errorf("store answered %d", status)
	}
	return r, true, json.Unmarshal(body, &r)
}

// Create writes a redemption for a user who has none, and ErrExists otherwise.
func Create(r Redemption) error {
	status, _, err := call("PUT", itemURL(r.User), r, map[string]string{"If-None-Match": "*"})
	switch {
	case err != nil:
		return err
	case status == 412:
		return ErrExists
	case status != 200:
		return fmt.Errorf("store answered %d", status)
	}
	return nil
}

// Put replaces a redemption.
func Put(r Redemption) error {
	status, _, err := call("PUT", itemURL(r.User), r, nil)
	if err == nil && status != 200 {
		err = fmt.Errorf("store answered %d", status)
	}
	return err
}

// Grant asks the bank to pay amount to user under a transaction id, which the bank credits at most once.
func Grant(user string, amount int, transactionID string) error {
	body := map[string]any{"user": user, "amount": amount, "transaction_id": transactionID}
	status, _, err := call("POST", os.Getenv("BANK_URL")+"/grants", body, nil)
	switch {
	case err != nil:
		return err
	case status == 409:
		return ErrRefused
	case status != 200 && status != 201:
		return fmt.Errorf("bank answered %d", status)
	}
	return nil
}
