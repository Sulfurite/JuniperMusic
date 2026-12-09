// Juniper: the native helper asks for Apple Music sign-in through the embedding app.
package service

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"sync"
)

type authFields struct {
	Username string
	Password string
	Code     string
}

type embeddedPrompt struct {
	mu     sync.Mutex
	stage  string
	input  chan authFields
	cancel context.CancelFunc
}

func (p *embeddedPrompt) Status(stage string) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.stage = stage
}

func (p *embeddedPrompt) status() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.stage
}

func (p *embeddedPrompt) request(ctx context.Context, stage string) (authFields, error) {
	p.mu.Lock()
	p.stage = stage
	input := make(chan authFields, 1)
	p.input = input
	p.mu.Unlock()
	select {
	case fields := <-input:
		if err := ctx.Err(); err != nil {
			return authFields{}, err
		}
		return fields, nil
	case <-ctx.Done():
		return authFields{}, ctx.Err()
	}
}

func (p *embeddedPrompt) Credentials(ctx context.Context) (string, string, error) {
	fields, err := p.request(ctx, "credentials")
	return fields.Username, fields.Password, err
}

func (p *embeddedPrompt) Code(ctx context.Context) (string, error) {
	fields, err := p.request(ctx, "code")
	return fields.Code, err
}

func (p *embeddedPrompt) submit(raw json.RawMessage) error {
	var fields authFields
	if json.Unmarshal(raw, &fields) != nil {
		return errors.New("invalid")
	}
	fields.Username = strings.TrimSpace(fields.Username)
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.input == nil {
		return errors.New("invalid")
	}
	switch p.stage {
	case "credentials":
		if fields.Username == "" || len(fields.Username) > 320 || fields.Password == "" || len(fields.Password) > 4096 || fields.Code != "" {
			return errors.New("invalid")
		}
	case "code":
		if len(fields.Code) != 6 || strings.Trim(fields.Code, "0123456789") != "" || fields.Username != "" || fields.Password != "" {
			return errors.New("invalid")
		}
	default:
		return errors.New("invalid")
	}
	p.input <- fields
	p.input = nil
	p.stage = "working"
	return nil
}
