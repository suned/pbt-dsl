// store keeps JSON items by key, with a write that succeeds only for a new key. It stands in for the
// DynamoDB table the referral functions would use, since a function keeps nothing between invocations
// (SPEC.md).
package main

import (
	"encoding/json"
	"net/http"
	"sync"

	"pbt-dsl/corpus/referrals/internal/variant"
	"pbt-dsl/corpus/referrals/internal/web"
)

func main() {
	_, port := variant.Parse(true)
	var mu sync.Mutex
	items := map[string]json.RawMessage{}

	mux := http.NewServeMux()
	mux.HandleFunc("GET /items/{key}", func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		item, ok := items[r.PathValue("key")]
		mu.Unlock()
		if !ok {
			web.Error(w, 404, "not_found")
			return
		}
		web.Reply(w, 200, item)
	})
	mux.HandleFunc("PUT /items/{key}", func(w http.ResponseWriter, r *http.Request) {
		var item map[string]any
		if err := json.NewDecoder(r.Body).Decode(&item); err != nil {
			web.Error(w, 400, "invalid_item")
			return
		}
		raw, _ := json.Marshal(item)
		key := r.PathValue("key")
		mu.Lock()
		defer mu.Unlock()
		if _, exists := items[key]; exists && r.Header.Get("If-None-Match") == "*" {
			web.Error(w, 412, "exists")
			return
		}
		items[key] = raw
		web.Reply(w, 200, json.RawMessage(raw))
	})
	web.Serve(port, mux)
}
