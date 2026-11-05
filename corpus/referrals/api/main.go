// api is the referral function behind a function URL: it answers a user's own referral (SPEC.md).
package main

import (
	"context"
	"encoding/json"
	"regexp"

	"github.com/aws/aws-lambda-go/events"
	"github.com/aws/aws-lambda-go/lambda"

	"pbt-dsl/corpus/referrals/internal/referrals"
	"pbt-dsl/corpus/referrals/internal/variant"
)

var route = regexp.MustCompile(`^/referrals/([A-Za-z0-9_-]{1,32})$`)

func reply(status int, v any) events.LambdaFunctionURLResponse {
	body, _ := json.Marshal(v)
	return events.LambdaFunctionURLResponse{
		StatusCode: status,
		Headers:    map[string]string{"Content-Type": "application/json"},
		Body:       string(body),
	}
}

func main() {
	name, _ := variant.Parse(false)

	lambda.Start(func(_ context.Context, req events.LambdaFunctionURLRequest) (any, error) {
		m := route.FindStringSubmatch(req.RawPath)
		if req.RequestContext.HTTP.Method != "GET" || m == nil {
			return reply(404, map[string]string{"error": "no_route"}), nil
		}
		user := m[1]

		// A function URL gives header names in lower case.
		viewer := req.Headers["x-user"]
		if name == "header-case" {
			viewer = req.Headers["X-User"]
		}
		if viewer != user {
			return reply(403, map[string]string{"error": "forbidden"}), nil
		}

		r, ok, err := referrals.Get(user)
		if err != nil {
			return nil, err
		}
		if !ok {
			if name == "status-inferred" {
				// Returned as it is, not as a response: the function URL answers it with 200.
				return map[string]string{"error": "not_found"}, nil
			}
			return reply(404, map[string]string{"error": "not_found"}), nil
		}
		return reply(200, r), nil
	})
}
