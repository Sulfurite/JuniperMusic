package service

import (
	"context"
	"testing"
	"time"
)

func awaitStage(t *testing.T, prompt *embeddedPrompt, stage string) {
	t.Helper()
	for deadline := time.Now().Add(time.Second); time.Now().Before(deadline); {
		if prompt.status() == stage {
			return
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatalf("prompt did not reach %s", stage)
}

func TestEmbeddedPrompt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	prompt := &embeddedPrompt{stage: "working", cancel: cancel}
	done := make(chan bool, 1)
	go func() {
		username, password, err := prompt.Credentials(ctx)
		if err != nil || username != "test@example.com" || password != "mock-password" {
			done <- false
			return
		}
		code, err := prompt.Code(ctx)
		done <- err == nil && code == "123456"
	}()
	awaitStage(t, prompt, "credentials")
	if prompt.submit([]byte("{\"code\":\"123456\"}")) == nil {
		t.Fatal("accepted a code during the credentials stage")
	}
	if err := prompt.submit([]byte("{\"username\":\"test@example.com\",\"password\":\"mock-password\"}")); err != nil {
		t.Fatal("rejected mock credentials")
	}
	awaitStage(t, prompt, "code")
	if err := prompt.submit([]byte("{\"code\":\"123456\"}")); err != nil {
		t.Fatal("rejected mock code")
	}
	if !<-done {
		t.Fatal("unexpected prompt result")
	}
}
