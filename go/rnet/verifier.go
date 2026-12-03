package rnet

/*
#include "native.h"
*/
import "C"

import (
	"fmt"
	"runtime/cgo"
	"unsafe"
)

// The numeric cgo handle is the only Go-owned value retained by native code.
// The runtime releases it only after native workers/callbacks have joined.
func clientTrust(security *ClientSecurity) (private, pin *C.uint8_t, verifier cgo.Handle, err error) {
	if security == nil {
		return
	}
	if security.VerifyServer != nil {
		if len(security.ExpectedServerPublicKey) != 0 {
			err = fmt.Errorf("rnet: supply either server pin or verifier, not both")
			return
		}
		verifier = cgo.NewHandle(security.VerifyServer)
	} else if len(security.ExpectedServerPublicKey) != 32 {
		err = fmt.Errorf("rnet: expected server public key must contain 32 bytes")
		return
	}
	private = (*C.uint8_t)(unsafe.Pointer(&security.LocalKey.Private[0]))
	pin = bytePointer(security.ExpectedServerPublicKey)
	return
}

//export rnet_go_verify_bridge
func rnet_go_verify_bridge(user unsafe.Pointer, key *C.uint8_t, length C.size_t) (accepted C.uint32_t) {
	// No panic may unwind through C/Rust, including invalid callback state.
	defer func() {
		if recover() != nil {
			accepted = 0
		}
	}()
	if key == nil || length != 32 {
		return 0
	}
	var copied [32]byte
	copy(copied[:], unsafe.Slice((*byte)(unsafe.Pointer(key)), 32))
	if cgo.Handle(uintptr(user)).Value().(func([32]byte) bool)(copied) {
		return 1
	}
	return 0
}
