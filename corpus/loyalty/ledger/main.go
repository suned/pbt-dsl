// ledger keeps each enrolled customer's points as entries, recorded idempotently by entry id. It stands in
// for the service that holds the loyalty programme's balances (SPEC.md).
package main

import (
	"encoding/json"
	"net/http"
	"regexp"
	"sync"

	"pbt-dsl/corpus/loyalty/internal/variant"
	"pbt-dsl/corpus/loyalty/internal/web"
)

// An entry's id, such as `award-<order>`: 1 to 64 of A-Z a-z 0-9 _ -.
var entryID = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)

type entry struct {
	ID        string `json:"id"`
	Customer  string `json:"customer"`
	Points    *int64 `json:"points"`
	ExpiresAt *int64 `json:"expires_at,omitempty"`
}

func main() {
	_, port := variant.Parse(true)
	var mu sync.Mutex
	balances := map[string]int64{}
	entries := map[string]entry{}

	customer := func(w http.ResponseWriter, c string) {
		web.Reply(w, 200, map[string]any{"customer": c, "balance": balances[c]})
	}

	mux := http.NewServeMux()
	mux.HandleFunc("PUT /customers/{customer}", func(w http.ResponseWriter, r *http.Request) {
		c := r.PathValue("customer")
		if !web.ID.MatchString(c) {
			web.Error(w, 400, "invalid_customer")
			return
		}
		mu.Lock()
		defer mu.Unlock()
		if _, ok := balances[c]; !ok {
			balances[c] = 0
		}
		customer(w, c)
	})
	mux.HandleFunc("GET /customers/{customer}", func(w http.ResponseWriter, r *http.Request) {
		c := r.PathValue("customer")
		mu.Lock()
		defer mu.Unlock()
		if _, ok := balances[c]; !ok {
			web.Error(w, 404, "not_found")
			return
		}
		customer(w, c)
	})
	mux.HandleFunc("POST /entries", func(w http.ResponseWriter, r *http.Request) {
		var e entry
		dec := json.NewDecoder(r.Body)
		dec.DisallowUnknownFields()
		if err := dec.Decode(&e); err != nil || !entryID.MatchString(e.ID) || !web.ID.MatchString(e.Customer) ||
			e.Points == nil {
			web.Error(w, 400, "invalid_entry")
			return
		}
		mu.Lock()
		defer mu.Unlock()
		// An entry already recorded is answered as it was, and changes nothing.
		if seen, ok := entries[e.ID]; ok {
			web.Reply(w, 200, seen)
			return
		}
		if _, ok := balances[e.Customer]; !ok {
			web.Error(w, 409, "not_enrolled")
			return
		}
		balances[e.Customer] += *e.Points
		entries[e.ID] = e
		web.Reply(w, 201, e)
	})
	mux.HandleFunc("GET /entries/{id}", func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()
		e, ok := entries[r.PathValue("id")]
		if !ok {
			web.Error(w, 404, "not_found")
			return
		}
		web.Reply(w, 200, e)
	})
	web.Serve(port, mux)
}
