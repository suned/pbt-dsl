// bank keeps a balance for each open account, and credits grants idempotently by transaction id. It stands
// in for the core service that pays referral rewards (SPEC.md).
package main

import (
	"encoding/json"
	"net/http"
	"sync"

	"pbt-dsl/corpus/referrals/internal/variant"
	"pbt-dsl/corpus/referrals/internal/web"
)

type grant struct {
	TransactionID string `json:"transaction_id"`
	User          string `json:"user"`
	Amount        int    `json:"amount"`
}

func main() {
	_, port := variant.Parse(true)
	var mu sync.Mutex
	balances := map[string]int{}
	grants := map[string]grant{}

	account := func(w http.ResponseWriter, user string, status int) {
		web.Reply(w, status, map[string]any{"user": user, "balance": balances[user]})
	}

	mux := http.NewServeMux()
	mux.HandleFunc("PUT /accounts/{user}", func(w http.ResponseWriter, r *http.Request) {
		user := r.PathValue("user")
		if !web.User.MatchString(user) {
			web.Error(w, 400, "invalid_user")
			return
		}
		mu.Lock()
		defer mu.Unlock()
		if _, open := balances[user]; !open {
			balances[user] = 0
		}
		account(w, user, 200)
	})
	mux.HandleFunc("GET /accounts/{user}", func(w http.ResponseWriter, r *http.Request) {
		user := r.PathValue("user")
		mu.Lock()
		defer mu.Unlock()
		if _, open := balances[user]; !open {
			web.Error(w, 404, "not_found")
			return
		}
		account(w, user, 200)
	})
	mux.HandleFunc("POST /grants", func(w http.ResponseWriter, r *http.Request) {
		var g grant
		dec := json.NewDecoder(r.Body)
		dec.DisallowUnknownFields()
		if err := dec.Decode(&g); err != nil || g.TransactionID == "" || !web.User.MatchString(g.User) || g.Amount <= 0 {
			web.Error(w, 400, "invalid_grant")
			return
		}
		mu.Lock()
		defer mu.Unlock()
		// A transaction id already credited is answered as it was, and credits nothing.
		if seen, ok := grants[g.TransactionID]; ok {
			web.Reply(w, 200, seen)
			return
		}
		if _, open := balances[g.User]; !open {
			web.Error(w, 409, "account_not_ready")
			return
		}
		balances[g.User] += g.Amount
		grants[g.TransactionID] = g
		web.Reply(w, 201, g)
	})
	web.Serve(port, mux)
}
