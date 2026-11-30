//go:build js

package main

import (
	"errors"
	"io"
	"net"
	"sync"
	"syscall/js"

	"github.com/adrianosela/tailscale-web/pkg/jsutil"
	"github.com/adrianosela/tailscale-web/pkg/promise"
)

// writeReq is one write() call, settled once its bytes are written.
type writeReq struct {
	data            []byte
	resolve, reject js.Value
}

// writeQueue keeps writes in the order JS made them. (Changed for Sideinstall
// Web: upstream started a goroutine per write, so writes could interleave
// and nothing said when one was done.)
type writeQueue struct {
	mu     sync.Mutex
	items  []writeReq
	closed bool
	wake   chan struct{}
}

func (q *writeQueue) push(w writeReq) bool {
	q.mu.Lock()
	if q.closed {
		q.mu.Unlock()
		return false
	}
	q.items = append(q.items, w)
	q.mu.Unlock()
	select {
	case q.wake <- struct{}{}:
	default:
	}
	return true
}

func (q *writeQueue) close() {
	q.mu.Lock()
	q.closed = true
	q.mu.Unlock()
	select {
	case q.wake <- struct{}{}:
	default:
	}
}

// run writes queued data in order; after close (or a failed write) it fails
// whatever is left.
func (q *writeQueue) run(conn net.Conn) {
	var failed error
	for {
		q.mu.Lock()
		if len(q.items) == 0 {
			if q.closed {
				q.mu.Unlock()
				return
			}
			q.mu.Unlock()
			<-q.wake
			continue
		}
		w := q.items[0]
		q.items = q.items[1:]
		closed := q.closed
		q.mu.Unlock()
		switch {
		case failed != nil:
			w.reject.Invoke(promise.Error(failed))
		case closed:
			w.reject.Invoke(promise.Error("connection closed"))
		default:
			if _, err := conn.Write(w.data); err != nil {
				failed = err
				w.reject.Invoke(promise.Error(err))
			} else {
				w.resolve.Invoke()
			}
		}
	}
}

// newJSConn wraps a net.Conn (TCP, or a connected UDP socket: then each
// read and write is one datagram) in a JS object:
//
//	{ write(data) → Promise<void>, onData(fn), onClose(fn(error|null)), close() }
//
// onClose fires once when reading ends: null for a clean end of stream, else
// the reason (a reset, a refused port, a timeout).
func newJSConn(conn net.Conn) js.Value {
	var onDataCb, onCloseCb js.Value
	var writeFn, onDataFn, onCloseFn, closeFn js.Func
	// Data that arrives before onData is registered waits here (upstream
	// dropped it).
	var cbMu sync.Mutex
	var early [][]byte
	// How reading ended, kept until onClose is registered.
	var ended bool
	var endReason js.Value
	q := &writeQueue{wake: make(chan struct{}, 1)}
	go q.run(conn)

	writeFn = js.FuncOf(func(this js.Value, args []js.Value) any {
		if len(args) == 0 {
			return promise.Reject("write: data required")
		}
		data := jsutil.ToBytes(args[0])
		var resolve, reject js.Value
		executor := js.FuncOf(func(this js.Value, a []js.Value) any {
			resolve, reject = a[0], a[1]
			return nil
		})
		// The executor runs right here, so the write is queued in call order.
		p := js.Global().Get("Promise").New(executor)
		executor.Release()
		if !q.push(writeReq{data: data, resolve: resolve, reject: reject}) {
			reject.Invoke(promise.Error("connection closed"))
		}
		return p
	})

	onDataFn = js.FuncOf(func(this js.Value, args []js.Value) any {
		if len(args) > 0 && args[0].Type() == js.TypeFunction {
			cbMu.Lock()
			onDataCb = args[0]
			pending := early
			early = nil
			cbMu.Unlock()
			for _, chunk := range pending {
				onDataCb.Invoke(jsutil.ToUint8Array(chunk))
			}
		}
		return nil
	})

	onCloseFn = js.FuncOf(func(this js.Value, args []js.Value) any {
		if len(args) > 0 && args[0].Type() == js.TypeFunction {
			cbMu.Lock()
			onCloseCb = args[0]
			done, reason := ended, endReason
			cbMu.Unlock()
			if done {
				onCloseCb.Invoke(reason)
			}
		}
		return nil
	})

	closeFn = js.FuncOf(func(this js.Value, args []js.Value) any {
		q.close()
		conn.Close()
		return nil
	})

	jsConn := jsutil.NewObject()
	jsConn.Set("write", writeFn)
	jsConn.Set("onData", onDataFn)
	jsConn.Set("onClose", onCloseFn)
	jsConn.Set("close", closeFn)

	go func() {
		buf := make([]byte, 64*1024)
		var readErr error
		for {
			n, err := conn.Read(buf)
			if n > 0 {
				cbMu.Lock()
				cb := onDataCb
				if cb.Type() != js.TypeFunction {
					early = append(early, append([]byte(nil), buf[:n]...))
				}
				cbMu.Unlock()
				if cb.Type() == js.TypeFunction {
					cb.Invoke(jsutil.ToUint8Array(buf[:n]))
				}
			}
			if err != nil {
				readErr = err
				break
			}
		}
		q.close()
		reason := js.Null()
		if readErr != nil && !errors.Is(readErr, io.EOF) && !errors.Is(readErr, net.ErrClosed) {
			reason = js.ValueOf(readErr.Error())
		}
		cbMu.Lock()
		ended, endReason = true, reason
		cb := onCloseCb
		cbMu.Unlock()
		if cb.Type() == js.TypeFunction {
			cb.Invoke(reason)
		}
		// The four functions are not released: JS may still call any of
		// them (close() after the end is normal), and a released js.Func
		// throws. They are small; one set per connection.
	}()

	return jsConn
}
