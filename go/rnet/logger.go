package rnet

/*
#include "native.h"
*/
import "C"

import (
	"runtime/cgo"
	"unsafe"
)

//export rnet_go_log_bridge
func rnet_go_log_bridge(
	userData unsafe.Pointer,
	timestampUnixMillis C.uint64_t,
	level C.uint32_t,
	eventName *C.uint8_t,
	eventNameLen C.size_t,
	runtimeID C.rnet_runtime_t,
	endpoint C.rnet_endpoint_t,
	session C.rnet_session_t,
	transport C.uint32_t,
	errorCode C.int32_t,
	correlationID C.uint64_t,
	message *C.uint8_t,
	messageLen C.size_t,
) {
	var gameSink *gameLoggerSink
	defer func() {
		if recover() != nil && gameSink != nil {
			gameSink.panics.Add(1)
		}
	}()
	value := cgo.Handle(uintptr(userData)).Value()
	var logger func(LogRecord)
	switch sink := value.(type) {
	case func(LogRecord):
		logger = sink
	case *gameLoggerSink:
		gameSink = sink
		logger = sink.callback
	default:
		return
	}
	name, nameErr := goString(eventName, eventNameLen)
	text, textErr := goString(message, messageLen)
	if nameErr != nil || textErr != nil {
		return
	}
	logger(LogRecord{
		TimestampUnixMillis: uint64(timestampUnixMillis),
		Level:               LogLevel(level),
		EventName:           name,
		Runtime:             uint64(runtimeID),
		Endpoint:            Endpoint(endpoint),
		Session:             Session(session),
		Transport:           Transport(transport),
		ErrorCode:           int32(errorCode),
		CorrelationID:       uint64(correlationID),
		Message:             text,
	})
}

// Native lengths are size_t; narrowing them to C.int before validation can
// wrap and read the wrong memory. Share the event-buffer boundary checks.
func goString(data *C.uint8_t, length C.size_t) (string, error) {
	bytes, err := copyNativeBytes(data, length)
	if err != nil {
		return "", err
	}
	return string(bytes), nil
}
