package authz

import (
	"context"
	"sync"

	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/library/go/unisono"
)

// A pass is what whoever calls may do in this program, for as long as the work of one call lasts. It goes from component
// to component through the memory and has no form in bytes: nothing that comes over the network can be one, and a neighbour
// in another program asks by itself.
type pass struct {
	// It holds for nobody else, for nothing else, and not for another program in the same process. The caller is a copy:
	// the logic can write on the one that it has.
	of     *Authz
	caller auth.Caller
	within string
	// begun is the call in which it was made, and with whose work it ends.
	begun *unisono.Call

	mu     sync.Mutex
	isOver bool
	// said are the answers by their permissions, and asking is the question that is on its way.
	said   map[string]decision
	asking *reply
}

// A reply is what comes to one question, for all permissions that stand in it.
type reply struct {
	// come is closed when it is there.
	come chan struct{}
	said map[string]decision
	err  error
	// isLeft tells that whoever has asked has gone before it was there, so it says nothing to those who wait for it.
	isLeft bool
}

type passKey struct{}

// asksKey stands in the context while whoever decides is asked. They may ask a neighbour, which needs a permission too. That
// one gets no pass, for it would wait for the answer that waits for it, and it asks for its own permission alone: for all of
// them whoever decides would ask the neighbour again. So it is for all that are called on the way.
type asksKey struct{}

func isAsking(ctx context.Context) bool { return ctx.Value(asksKey{}) != nil }

// passOf gives the pass of whoever has made this call: the one that came along with it, or a new one. It is nil when
// nobody is known. Who calls, and within what, is what has been found out here, and not what whoever calls says.
func (a *Authz) passOf(ctx context.Context, call *unisono.Call) *pass {
	caller, err := auth.CallerOf(ctx)
	if err != nil {
		return nil
	}
	within := a.within(ctx)
	if come := passIn(ctx); come != nil && come.of == a && come.caller.IsSame(caller) && come.within == within {
		return come
	}
	return &pass{of: a, caller: *caller, within: within, begun: call, said: map[string]decision{}}
}

// passIn gives the one in this context, and nil when there is none or its call has ended: the logic may have kept the
// context for longer.
func passIn(ctx context.Context) *pass {
	one, _ := ctx.Value(passKey{}).(*pass)
	if one == nil {
		return nil
	}
	one.mu.Lock()
	defer one.mu.Unlock()
	if one.isOver {
		return nil
	}
	return one
}

func (p *pass) ends() {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.isOver = true
}

// says tells whether whoever calls has this permission on everything. The first who needs to know asks for all that there
// are, and those who come meanwhile wait for the same answer. What is none is not kept, and whoever needs to know next asks
// again.
func (p *pass) says(ctx context.Context, permission string) (decision, error) {
	for {
		p.mu.Lock()
		if said, has := p.said[permission]; has {
			p.mu.Unlock()
			return said, nil
		}
		one := p.asking
		isFirst := one == nil
		if isFirst {
			one = &reply{come: make(chan struct{})}
			p.asking = one
		}
		p.mu.Unlock()
		if isFirst {
			p.asks(ctx, one, permission)
		}
		select {
		case <-one.come:
		case <-ctx.Done():
			return decision{}, ctx.Err()
		}
		if said, has := one.said[permission]; has {
			return said, nil
		}
		// Else whoever decides takes one permission at a time, and that was another one.
		if one.err != nil && (isFirst || !one.isLeft) {
			return decision{}, one.err
		}
	}
}

// asks gets the reply.
func (p *pass) asks(ctx context.Context, one *reply, permission string) {
	// So it stays when the function of the application panics.
	one.isLeft = true
	defer func() {
		p.mu.Lock()
		defer p.mu.Unlock()
		p.asking = nil
		for name, said := range one.said {
			if !said.isNone {
				p.said[name] = said
			}
		}
		close(one.come)
	}()
	// Without one there is no pass.
	caller, _ := auth.CallerOf(ctx)
	asked := &Question{Caller: caller, Permissions: []string{permission}, Within: p.within}
	if !isAsking(ctx) {
		asked.Permissions = p.of.named()
	}
	one.said, one.err = p.of.ask(ctx, asked, permission)
	one.isLeft = ctx.Err() != nil
}
