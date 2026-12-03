package rnet

import (
	"fmt"
	"sync/atomic"
	"testing"
)

// Measure the full binding boundary (TLS pinning, FFI registry and game poll),
// rather than subtracting correctness guards using an artificial no-op C call.
// No sessions are active: this is boundary overhead, not packet throughput.
func BenchmarkGameEmptyPoll(b *testing.B) {
	for _, count := range []int{1, 4} {
		b.Run(fmt.Sprintf("runtimes=%d", count), func(b *testing.B) {
			runtimes := make([]*GameRuntime, count)
			for i := range runtimes {
				runtime, err := NewGameRuntime(nil)
				if err != nil {
					b.Fatal(err)
				}
				runtimes[i] = runtime
				b.Cleanup(func() {
					if err := runtime.Close(); err != nil {
						b.Error(err)
					}
				})
				if _, err := runtime.Poll(64, 0); err != nil {
					b.Fatal(err)
				}
			}
			var next atomic.Uint64
			b.ReportAllocs()
			b.ResetTimer()
			b.RunParallel(func(pb *testing.PB) {
				runtime := runtimes[(next.Add(1)-1)%uint64(count)]
				for pb.Next() {
					if _, err := runtime.Poll(0, 0); err != nil {
						b.Error(err)
						return
					}
				}
			})
		})
	}
}
