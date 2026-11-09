// orders takes orders, dispatches their parcels, and publishes what happens to each order on the shop's
// EventBridge bus. It learns that a parcel was delivered from its inbox queue, which a rule fills with the
// carrier's events (SPEC.md).
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"slices"
	"sync"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/config"
	"github.com/aws/aws-sdk-go-v2/service/eventbridge"
	ebtypes "github.com/aws/aws-sdk-go-v2/service/eventbridge/types"
	"github.com/aws/aws-sdk-go-v2/service/sqs"

	"pbt-dsl/corpus/loyalty/internal/variant"
	"pbt-dsl/corpus/loyalty/internal/web"
)

const (
	source        = "shop.orders"
	maxPutEntries = 10
	maxParcels    = 20
)

type order struct {
	Customer string   `json:"customer"`
	Total    *int64   `json:"total"`
	Parcels  []string `json:"parcels"`
	status   string
	// The parcels that have arrived; count-not-set counts deliveries instead.
	arrived    map[string]bool
	deliveries int
}

type event struct {
	detailType string
	detail     any
}

type service struct {
	name     string
	bus      string
	inbox    string
	events   *eventbridge.Client
	queue    *sqs.Client
	mu       sync.Mutex
	orders   map[string]*order
	internal context.Context
}

// put publishes events on the bus, at most ten to a call, as PutEvents allows. It fails if a call fails or
// any entry is not accepted.
func (s *service) put(events []event) error {
	batch := maxPutEntries
	if s.name == "parcels-over-ten" {
		batch = len(events)
	}
	for start := 0; start < len(events); start += batch {
		end := min(start+batch, len(events))
		var entries []ebtypes.PutEventsRequestEntry
		for _, e := range events[start:end] {
			detail, err := json.Marshal(e.detail)
			if err != nil {
				return err
			}
			entries = append(entries, ebtypes.PutEventsRequestEntry{
				EventBusName: aws.String(s.bus),
				Source:       aws.String(source),
				DetailType:   aws.String(e.detailType),
				Detail:       aws.String(string(detail)),
			})
		}
		out, err := s.events.PutEvents(s.internal, &eventbridge.PutEventsInput{Entries: entries})
		if s.name == "parcels-over-ten" {
			// Taken as sent: the answer is not read.
			continue
		}
		if err != nil {
			return err
		}
		if out.FailedEntryCount > 0 {
			return fmt.Errorf("%d entries failed", out.FailedEntryCount)
		}
	}
	return nil
}

func (s *service) place(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	var o order
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	if err := dec.Decode(&o); err != nil || !web.ID.MatchString(id) || !web.ID.MatchString(o.Customer) ||
		o.Total == nil || *o.Total < 1 || len(o.Parcels) < 1 || len(o.Parcels) > maxParcels {
		web.Error(w, 400, "invalid_order")
		return
	}
	for i, p := range o.Parcels {
		if !web.ID.MatchString(p) || slices.Contains(o.Parcels[:i], p) {
			web.Error(w, 400, "invalid_order")
			return
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.orders[id]; ok {
		web.Error(w, 409, "exists")
		return
	}
	var dispatched []event
	for _, p := range o.Parcels {
		dispatched = append(dispatched, event{"ParcelDispatched", map[string]string{"order": id, "parcel": p}})
	}
	if err := s.put(dispatched); err != nil {
		web.Error(w, 503, "unavailable")
		return
	}
	o.status = "dispatched"
	o.arrived = map[string]bool{}
	s.orders[id] = &o
	web.Reply(w, 201, map[string]string{"id": id, "status": o.status})
}

func (s *service) get(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	o, ok := s.orders[id]
	if !ok {
		web.Error(w, 404, "not_found")
		return
	}
	web.Reply(w, 200, map[string]string{"id": id, "status": o.status})
}

func (s *service) outcome(id string, o *order, detailType string) event {
	return event{detailType, map[string]any{"order": id, "customer": o.Customer, "total": *o.Total}}
}

func (s *service) refund(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	s.mu.Lock()
	defer s.mu.Unlock()
	o, ok := s.orders[id]
	if !ok {
		web.Error(w, 404, "not_found")
		return
	}
	if o.status != "delivered" {
		web.Error(w, 409, "not_delivered")
		return
	}
	if err := s.put([]event{s.outcome(id, o, "OrderRefunded")}); err != nil {
		web.Error(w, 503, "unavailable")
		return
	}
	o.status = "refunded"
	web.Reply(w, 200, map[string]string{"id": id, "status": o.status})
}

// arrival applies one message from the inbox. An error leaves the message to be delivered again.
func (s *service) arrival(body string) error {
	var m struct {
		Order  string `json:"order"`
		Parcel string `json:"parcel"`
	}
	if json.Unmarshal([]byte(body), &m) != nil {
		return nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	o, ok := s.orders[m.Order]
	if !ok || o.status != "dispatched" || !slices.Contains(o.Parcels, m.Parcel) {
		return nil
	}
	if s.name == "count-not-set" {
		o.deliveries++
		if o.deliveries < len(o.Parcels) {
			return nil
		}
	} else {
		if o.arrived[m.Parcel] {
			return nil
		}
		if len(o.arrived)+1 < len(o.Parcels) {
			o.arrived[m.Parcel] = true
			return nil
		}
	}
	if err := s.put([]event{s.outcome(m.Order, o, "OrderDelivered")}); err != nil {
		if s.name == "count-not-set" {
			o.deliveries--
		}
		return err
	}
	o.arrived[m.Parcel] = true
	o.status = "delivered"
	return nil
}

// consume long-polls the inbox, applies each message, and deletes those it applied.
func (s *service) consume() {
	for {
		out, err := s.queue.ReceiveMessage(s.internal, &sqs.ReceiveMessageInput{
			QueueUrl:            aws.String(s.inbox),
			MaxNumberOfMessages: 10,
			WaitTimeSeconds:     20,
		})
		if err != nil {
			time.Sleep(100 * time.Millisecond)
			continue
		}
		for _, m := range out.Messages {
			if s.arrival(aws.ToString(m.Body)) != nil {
				continue
			}
			_, _ = s.queue.DeleteMessage(s.internal, &sqs.DeleteMessageInput{
				QueueUrl:      aws.String(s.inbox),
				ReceiptHandle: m.ReceiptHandle,
			})
		}
	}
}

func main() {
	name, port := variant.Parse(true)
	ctx := context.Background()
	cfg, err := config.LoadDefaultConfig(ctx)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	s := &service{
		name:     name,
		bus:      os.Getenv("EVENT_BUS_NAME"),
		inbox:    os.Getenv("INBOX_QUEUE_URL"),
		events:   eventbridge.NewFromConfig(cfg),
		queue:    sqs.NewFromConfig(cfg),
		orders:   map[string]*order{},
		internal: ctx,
	}
	if s.bus == "" || s.inbox == "" {
		fmt.Fprintln(os.Stderr, errors.New("EVENT_BUS_NAME and INBOX_QUEUE_URL are required"))
		os.Exit(1)
	}
	go s.consume()

	mux := http.NewServeMux()
	mux.HandleFunc("PUT /orders/{id}", s.place)
	mux.HandleFunc("GET /orders/{id}", s.get)
	mux.HandleFunc("POST /orders/{id}/refund", s.refund)
	web.Serve(port, mux)
}
