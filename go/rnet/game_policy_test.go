package rnet

import (
	"testing"
	"time"
)

func TestGameQualityAndResumeOptions(t *testing.T) {
	for _, field := range []string{"rtt", "udp", "kcp", "ratio", "ttl"} {
		policy := DefaultGameQualityPolicy()
		config := GameConfig{QualityPolicy: &policy, ResumeTicketTTL: time.Second, MaxResumeTickets: 1}
		switch field {
		case "rtt":
			policy.MinimumRTTSamples = 0
		case "udp":
			policy.MinimumUDPPackets = 65
		case "kcp":
			policy.MinimumKCPSegments = 129
		case "ratio":
			policy.FairUDPLossPerMille = 1001
		case "ttl":
			config.ResumeTicketTTL = 301 * time.Second
		}
		if runtime, err := NewGameRuntime(nil, config); err == nil {
			_ = runtime.Close()
			t.Fatalf("invalid %s accepted", field)
		}
	}
	policy := DefaultGameQualityPolicy()
	policy.ExcellentRTTUs = 0
	runtime, err := NewGameRuntime(nil, GameConfig{QualityPolicy: &policy, ResumeTicketTTL: time.Millisecond, MaxResumeTickets: 1})
	if err != nil {
		t.Fatal(err)
	}
	defer runtime.Close()
	if count, err := runtime.FlushScheduled(0); count != 0 || err != nil {
		t.Fatalf("flush=%d err=%v", count, err)
	}
	if _, err := runtime.FlushScheduled(-1); err == nil {
		t.Fatal("negative flush accepted")
	}
}

func checkGameLatencyAndFlush(t *testing.T, runtime *GameRuntime, session Session) {
	t.Helper()
	if err := runtime.Send(session, []byte{0, 255}); err != nil {
		t.Fatal(err)
	}
	if n, err := runtime.FlushScheduled(0); n != 0 || err != nil {
		t.Fatalf("zero flush=%d %v", n, err)
	}
	if n, err := runtime.FlushScheduled(1); n != 1 || err != nil {
		t.Fatalf("flush=%d %v", n, err)
	}
	before, err := runtime.LatencyMetrics()
	if err != nil {
		t.Fatal(err)
	}
	window, err := runtime.DrainLatencyMetrics()
	if err != nil {
		t.Fatal(err)
	}
	after, err := runtime.LatencyMetrics()
	if err != nil {
		t.Fatal(err)
	}
	if len(before) != 8 || len(window) != 8 || len(after) != 8 {
		t.Fatal("wrong histogram layout")
	}
	var handshake uint64
	for i, metric := range before {
		if metric.Kind != LatencyKind(i+1) || after[i].SampleCount < metric.SampleCount {
			t.Fatal("drain reset lifetime totals")
		}
		if metric.Kind == LatencyCryptoHandshake {
			handshake = metric.SampleCount
		}
	}
	if handshake == 0 {
		t.Fatal("game handshake latency not sampled")
	}
}
