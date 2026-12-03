//go:build linux && rnet_test_faults

package rnet

/*
#include "native.h"
static uint8_t *logger_test_data(void) { static uint8_t bytes[] = {65, 0, 255}; return bytes; }
*/
import "C"

func testNativeLogString(length uint64, null bool) (string, error) {
	pointer := C.logger_test_data()
	if null {
		pointer = nil
	}
	return goString(pointer, C.size_t(length))
}
