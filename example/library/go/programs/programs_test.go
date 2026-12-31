package programs

import (
	"context"
	"testing"
	"time"

	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Else it would answer at any address that the system has free, to everybody.
func TestAProgramThatIsNotToldWhereToAnswerDoesNotStart(t *testing.T) {
	t.Parallel()
	arguments := &Arguments{
		SignIn:  signin.Settings{Issuer: "http://issuer.test", Audience: "library", MCPAddress: "https://library.test/mcp"},
		Journal: t.TempDir() + "/journal",
	}
	nothing := func(*unisono.Program) ([]*unisono.Component, error) { return nil, nil }
	ctx, stop := context.WithTimeout(t.Context(), time.Second)
	defer stop()
	if err := run(ctx, "library", arguments, nil, nothing); err == nil || err.Error() != "the address at which the program answers is not said: --listen" {
		t.Error(err)
	}
}
