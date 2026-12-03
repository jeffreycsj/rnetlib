package rnet

import (
	"fmt"
	"net"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func TestGameCustomServerVerifier(t *testing.T) {
	for _, transport := range []Transport{TransportTCP, TransportUDP, TransportKCP} {
		for _, mode := range []string{"accept", "reject", "panic"} {
			t.Run(fmt.Sprint(transport)+"/"+mode, func(t *testing.T) {
				server, err := GenerateKeypair()
				if err != nil {
					t.Fatal(err)
				}
				client, err := GenerateKeypair()
				if err != nil {
					t.Fatal(err)
				}
				var called atomic.Int32
				var guarded atomic.Int32
				var active *GameRuntime
				active, err = NewGameRuntime(&ClientSecurity{LocalKey: client, VerifyServer: func(key [32]byte) bool {
					called.Add(1)
					if key != server.Public {
						return false
					}
					// Shutdown from an I/O callback must be rejected before it can join itself.
					if err := active.Stop(0); err != nil {
						guarded.Add(1)
					}
					if mode == "panic" {
						panic("verification failure")
					}
					return mode == "accept"
				}}, GameConfig{ScheduledQueue: GameScheduledQueueConfig{MaxQueuedMessages: 1}})
				if err != nil {
					t.Fatal(err)
				}
				defer func() {
					if err := active.Close(); err != nil {
						t.Error(err)
					}
				}()
				listener, err := active.Listen(GameServerConfig{Transport: transport, Host: "127.0.0.1", Keypair: server, InitialSecurity: SecurityEncrypted, Protocol: GameProtocol{ID: 73, MinVersion: 1, MaxVersion: 1}})
				if err != nil {
					t.Fatal(err)
				}
				port, err := active.LocalPort(listener)
				if err != nil {
					t.Fatal(err)
				}
				reserved, err := net.ListenPacket("udp4", "127.0.0.1:0")
				if err != nil {
					t.Fatal(err)
				}
				bindPort := uint16(reserved.LocalAddr().(*net.UDPAddr).Port)
				if err := reserved.Close(); err != nil {
					t.Fatal(err)
				}
				connector, err := active.Connect(GameClientConfig{BindHost: "127.0.0.1", BindPort: bindPort, Transport: transport, Host: "127.0.0.1", Port: port, Protocol: GameProtocol{ID: 73, MinVersion: 1, MaxVersion: 1}})
				if err != nil {
					t.Fatal(err)
				}
				actualPort, err := active.LocalPort(connector)
				if err != nil || actualPort != bindPort {
					t.Fatalf("explicit bind lost: %d %v", actualPort, err)
				}
				ready, failed, authorized := 0, false, false
				var readySession Session
				deadline := time.Now().Add(3 * time.Second)
				for time.Now().Before(deadline) && ready < 2 && !failed {
					events, err := active.Poll(32, 5*time.Millisecond)
					if err != nil {
						t.Fatal(err)
					}
					for _, event := range events {
						switch event.Type {
						case GameAuthRequest:
							authorized = true
							if err := active.AuthDecide(event.Session, true); err != nil {
								t.Fatal(err)
							}
						case GameSessionReady:
							ready++
							readySession = event.Session
						case GameJoinFailed:
							failed = true
						}
					}
				}
				if called.Load() != 1 || guarded.Load() != 1 {
					t.Fatalf("verifier calls=%d", called.Load())
				}
				if mode == "accept" {
					checkGameLatencyAndFlush(t, active, readySession)
					checkGameWritable(t, active, readySession)
					if ready != 2 || failed {
						t.Fatal("accepted verifier did not connect")
					}
				} else if !failed || authorized || ready != 0 {
					t.Fatal("rejected verifier reached business authorization")
				}
			})
		}
	}
}

// A stalled verifier is intentionally released by the test, never by the runtime.
// Close must wait without locking out callback queries or freeing its cgo root.
func TestVerifierConcurrentCallsAndClose(t *testing.T) {
	for _, game := range []bool{false, true} {
		t.Run(fmt.Sprint(game), func(t *testing.T) {
			serverKey, err := GenerateKeypair()
			if err != nil {
				t.Fatal(err)
			}
			clientKey, err := GenerateKeypair()
			if err != nil {
				t.Fatal(err)
			}
			entered := make(chan struct{}, 2)
			release := make(chan struct{})
			var once sync.Once
			unblock := func() { once.Do(func() { close(release) }) }
			defer unblock()
			var query func() error
			security := &ClientSecurity{LocalKey: clientKey, VerifyServer: func(key [32]byte) bool {
				entered <- struct{}{}
				<-release
				_ = query() // must not deadlock against wrapper Close's mutex
				return key == serverKey.Public
			}}
			config := DefaultConfig()
			config.WorkerThreads = 4
			var closeRuntime func() error
			if game {
				active, err := NewGameRuntime(security, GameConfig{Network: &config})
				if err != nil {
					t.Fatal(err)
				}
				closeRuntime = active.Close
				listener, err := active.Listen(GameServerConfig{Transport: TransportTCP, Host: "127.0.0.1", Keypair: serverKey, Protocol: GameProtocol{ID: 73, MinVersion: 1, MaxVersion: 1}})
				if err != nil {
					t.Fatal(err)
				}
				port, err := active.LocalPort(listener)
				if err != nil {
					t.Fatal(err)
				}
				query = func() error { _, err := active.LocalPort(listener); return err }
				for i := 0; i < 2; i++ {
					if _, err := active.Connect(GameClientConfig{Transport: TransportTCP, Host: "127.0.0.1", Port: port, Protocol: GameProtocol{ID: 73, MinVersion: 1, MaxVersion: 1}}); err != nil {
						t.Fatal(err)
					}
				}
			} else {
				config.ClientSecurity = security
				active, err := NewRuntime(config)
				if err != nil {
					t.Fatal(err)
				}
				closeRuntime = active.Close
				listener, err := active.Listen(ServerConfig{Transport: TransportTCP, Host: "127.0.0.1", Keypair: serverKey, InitialSecurity: SecurityEncrypted})
				if err != nil {
					t.Fatal(err)
				}
				port, err := active.LocalPort(listener)
				if err != nil {
					t.Fatal(err)
				}
				query = func() error { _, err := active.LocalPort(listener); return err }
				for i := 0; i < 2; i++ {
					if _, err := active.Connect(ClientConfig{Transport: TransportTCP, Host: "127.0.0.1", Port: port}); err != nil {
						t.Fatal(err)
					}
				}
			}
			defer func() { unblock(); _ = closeRuntime() }()
			for i := 0; i < 2; i++ {
				select {
				case <-entered:
				case <-time.After(3 * time.Second):
					t.Fatal("verifiers did not run concurrently")
				}
			}
			closed := make(chan error, 1)
			go func() { closed <- closeRuntime() }()
			select {
			case err := <-closed:
				t.Fatalf("closed before verifier returned: %v", err)
			case <-time.After(30 * time.Millisecond):
			}
			unblock()
			select {
			case err := <-closed:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(3 * time.Second):
				t.Fatal("close deadlocked with verifier query")
			}
		})
	}
}
