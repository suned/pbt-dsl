// Package variant reads the arguments every service of the entry takes: the variant, and for a service that
// listens, its port.
package variant

import (
	"flag"
	"fmt"
	"os"
	"slices"
)

// Every service accepts every variant (ADR 0041); each planted bug is a branch in the service it belongs to.
var Variants = []string{
	"correct",
	"parcels-over-ten",
	"count-not-set",
	"award-per-delivery",
	"refund-before-award",
	"error-swallowed",
	"expiry-from-now",
}

// Parse reads `--variant <name>` and, with listens, `--port <n>`. An unknown variant exits with status 2.
func Parse(listens bool) (name string, port int) {
	flag.StringVar(&name, "variant", "correct", "the planted bug to run, or correct")
	if listens {
		flag.IntVar(&port, "port", 0, "the port to listen on; 0 picks a free one")
	}
	flag.Parse()
	if !slices.Contains(Variants, name) {
		fmt.Fprintf(os.Stderr, "unknown variant %q\n", name)
		os.Exit(2)
	}
	return name, port
}
