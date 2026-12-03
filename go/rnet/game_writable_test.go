package rnet

import (
	"testing"
	"time"
)

// The verifier fixture uses one staging slot, so backpressure is deterministic
// without depending on kernel socket-buffer sizes or slow remote consumers.
func checkGameWritable(t *testing.T, runtime *GameRuntime, session Session) {
	t.Helper()
	if err := runtime.Send(session, []byte("first")); err != nil {
		t.Fatal(err)
	}
	err := runtime.Send(session, []byte("retry"))
	if failure, ok := err.(StatusError); !ok || failure.Code != -4 {
		t.Fatalf("expected WouldBlock: %v", err)
	}
	if count, err := runtime.FlushScheduled(1); err != nil || count != 1 {
		t.Fatalf("flush: %d %v", count, err)
	}
	deadline := time.Now().Add(3 * time.Second)
	writable := 0
	for writable == 0 && time.Now().Before(deadline) {
		events, err := runtime.Poll(1, 5*time.Millisecond)
		if err != nil {
			t.Fatal(err)
		}
		for _, event := range events {
			if event.Type == GameWritable {
				if event.Session != session {
					t.Fatal("wrong writable session")
				}
				writable++
			}
		}
	}
	if writable != 1 {
		t.Fatal("game queue recovery was not observable in Go")
	}
	if err := runtime.Send(session, []byte("retry")); err != nil {
		t.Fatal(err)
	}
}
