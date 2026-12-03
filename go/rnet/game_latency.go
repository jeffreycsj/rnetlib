package rnet

/*
#include "native.h"
*/
import "C"

import "fmt"

// LatencyMetrics returns cumulative per-kind histograms without rotating them.
// Check SampleCount before interpreting P95/P99; these are not all end-to-end message latencies.
func (r *GameRuntime) LatencyMetrics() ([]LatencyMetric, error) {
	return r.latencyMetrics(false)
}

// DrainLatencyMetrics reads and rotates per-kind interval histograms.
// Kinds rotate independently, not as one atomic window; concurrent consumers split samples.
func (r *GameRuntime) DrainLatencyMetrics() ([]LatencyMetric, error) {
	return r.latencyMetrics(true)
}

func (r *GameRuntime) latencyMetrics(drain bool) ([]LatencyMetric, error) {
	defer lockNativeThread()()
	handle, err := r.handleValue()
	if err != nil {
		return nil, err
	}
	var count C.size_t
	drainWindow := C.uint32_t(0)
	if drain {
		drainWindow = 1
	}
	if err := statusError(C.rnet_game_latency_snapshot(handle, nil, 0, &count, drainWindow)); err != nil {
		return nil, err
	}
	if count == 0 {
		return nil, nil
	}
	native := make([]C.rnet_latency_metric_t, int(count))
	if err := statusError(C.rnet_game_latency_snapshot(handle, &native[0], count, &count, drainWindow)); err != nil {
		return nil, err
	}
	result := make([]LatencyMetric, 0, int(count))
	for _, metric := range native[:int(count)] {
		result = append(result, LatencyMetric{
			Kind: LatencyKind(metric.kind), SampleCount: uint64(metric.sample_count),
			P50: microseconds(metric.p50_us), P90: microseconds(metric.p90_us),
			P95: microseconds(metric.p95_us), P99: microseconds(metric.p99_us),
			P999: microseconds(metric.p999_us),
			Max:  microseconds(metric.max_us),
		})
	}
	return result, nil
}

// FlushScheduled attempts at most capacity ordinary/priority messages, returning
// transport admissions, not delivery. Zero validates without sending. Does not
// drive timers/events; continue positive-capacity Poll. Pending backpressure is retained.
func (r *GameRuntime) FlushScheduled(capacity int) (int, error) {
	if capacity < 0 {
		return 0, fmt.Errorf("rnet: flush capacity must not be negative")
	}
	defer lockNativeThread()()
	handle, err := r.handleValue()
	if err != nil {
		return 0, err
	}
	var forwarded C.size_t
	if err := statusError(C.rnet_game_flush_scheduled(handle, C.size_t(capacity), &forwarded)); err != nil {
		return 0, err
	}
	return int(forwarded), nil
}
