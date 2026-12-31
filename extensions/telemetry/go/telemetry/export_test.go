package telemetry

import "context"

// Flush sends what there is, and the program goes on.
func (t *Telemetry) Flush() {
	_ = t.steps.ForceFlush(context.Background())
	_ = t.lines.ForceFlush(context.Background())
}
