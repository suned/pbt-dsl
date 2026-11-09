// Package web holds what the two HTTP services share: listening as ADR 0006 asks, JSON answers and ids.
package web

import (
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"os"
	"regexp"
)

// An id of an order, a customer or a parcel: 1 to 32 of A-Z a-z 0-9 _ -.
var ID = regexp.MustCompile(`^[A-Za-z0-9_-]{1,32}$`)

// Serve listens on 127.0.0.1:port, prints `listening on <port>` as its first line, and serves h.
func Serve(port int, h http.Handler) {
	l, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", port))
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("listening on %d\n", l.Addr().(*net.TCPAddr).Port)
	if err := http.Serve(l, h); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

// Reply writes v as JSON with the status.
func Reply(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

// Error writes {"error": code} with the status.
func Error(w http.ResponseWriter, status int, code string) {
	Reply(w, status, map[string]string{"error": code})
}
