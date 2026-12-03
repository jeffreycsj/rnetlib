//go:build linux && rnet_test_faults

package rnet

import "testing"

func TestLogStringRejectsInvalidNativeLength(t *testing.T) {
	for _, tc := range []struct {
		length uint64
		null   bool
	}{{1 << 32, false}, {1, true}} {
		if _, err := testNativeLogString(tc.length, tc.null); err == nil {
			t.Errorf("accepted invalid native log buffer %+v", tc)
		}
	}
	if value, err := testNativeLogString(3, false); err != nil || value != "A\x00\xff" {
		t.Fatalf("binary log changed: %q %v", value, err)
	}
	if value, err := testNativeLogString(0, true); err != nil || value != "" {
		t.Fatalf("empty log rejected: %q %v", value, err)
	}
}
