package main

import (
	"bytes"
	"fmt"
	"net"
	"os"
	"strconv"
	"sync"
	"sync/atomic"
)

var (
	mu    sync.Mutex
	store = make(map[string]string, 4096)
	stop  atomic.Bool
	wg    sync.WaitGroup
)

func handleClient(conn net.Conn, ln net.Listener) {
	defer wg.Done()
	defer conn.Close()
	if tc, ok := conn.(*net.TCPConn); ok {
		_ = tc.SetNoDelay(true)
	}
	inbuf := make([]byte, 0, 16384)
	outbuf := make([]byte, 0, 16384)
	tmp := make([]byte, 16384)

	for {
		n, err := conn.Read(tmp)
		if n <= 0 || err != nil {
			return
		}
		inbuf = append(inbuf, tmp[:n]...)
		outbuf = outbuf[:0]
		pos := 0
		doShutdown := false

		for pos < len(inbuf) {
			if inbuf[pos] != '*' {
				break
			}
			crlf := bytes.Index(inbuf[pos:], []byte("\r\n"))
			if crlf < 0 {
				break
			}
			nargs, _ := strconv.Atoi(string(inbuf[pos+1 : pos+crlf]))
			cur := pos + crlf + 2
			var args [4][]byte
			complete := true
			for i := 0; i < nargs; i++ {
				if cur >= len(inbuf) || inbuf[cur] != '$' {
					complete = false
					break
				}
				lend := bytes.Index(inbuf[cur:], []byte("\r\n"))
				if lend < 0 {
					complete = false
					break
				}
				blen, _ := strconv.Atoi(string(inbuf[cur+1 : cur+lend]))
				cur += lend + 2
				if cur+blen+2 > len(inbuf) {
					complete = false
					break
				}
				if i < 4 {
					args[i] = inbuf[cur : cur+blen]
				}
				cur += blen + 2
			}
			if !complete {
				break
			}
			pos = cur

			if nargs >= 1 {
				cmd := string(args[0])
				switch cmd {
				case "PING":
					outbuf = append(outbuf, "+PONG\r\n"...)
				case "SET":
					if nargs >= 3 {
						k := string(args[1])
						v := string(args[2])
						mu.Lock()
						store[k] = v
						mu.Unlock()
						outbuf = append(outbuf, "+OK\r\n"...)
					}
				case "GET":
					if nargs >= 2 {
						k := string(args[1])
						mu.Lock()
						v, ok := store[k]
						mu.Unlock()
						if !ok {
							outbuf = append(outbuf, "$-1\r\n"...)
						} else {
							outbuf = append(outbuf, '$')
							outbuf = strconv.AppendInt(outbuf, int64(len(v)), 10)
							outbuf = append(outbuf, "\r\n"...)
							outbuf = append(outbuf, v...)
							outbuf = append(outbuf, "\r\n"...)
						}
					}
				case "DEL":
					if nargs >= 2 {
						k := string(args[1])
						mu.Lock()
						_, ok := store[k]
						if ok {
							delete(store, k)
						}
						mu.Unlock()
						if ok {
							outbuf = append(outbuf, ":1\r\n"...)
						} else {
							outbuf = append(outbuf, ":0\r\n"...)
						}
					}
				case "INCR":
					if nargs >= 2 {
						k := string(args[1])
						mu.Lock()
						curV, _ := strconv.ParseInt(store[k], 10, 64)
						nv := curV + 1
						store[k] = strconv.FormatInt(nv, 10)
						mu.Unlock()
						outbuf = append(outbuf, ':')
						outbuf = strconv.AppendInt(outbuf, nv, 10)
						outbuf = append(outbuf, "\r\n"...)
					}
				case "SHUTDOWN", "QUIT":
					outbuf = append(outbuf, "+OK\r\n"...)
					doShutdown = true
				default:
					outbuf = append(outbuf, "-ERR unknown\r\n"...)
				}
			}
		}
		if pos > 0 {
			copy(inbuf, inbuf[pos:])
			inbuf = inbuf[:len(inbuf)-pos]
		}
		if len(outbuf) > 0 {
			if _, werr := conn.Write(outbuf); werr != nil {
				return
			}
		}
		if doShutdown {
			stop.Store(true)
			_ = ln.Close()
			return
		}
	}
}

func main() {
	port := "16379"
	if len(os.Args) > 1 {
		port = os.Args[1]
	} else if s := os.Getenv("OSS_RESP2_PORT"); s != "" {
		port = s
	}
	ln, err := net.Listen("tcp4", "127.0.0.1:"+port)
	if err != nil {
		os.Exit(1)
	}
	actualPort := ln.Addr().(*net.TCPAddr).Port
	fmt.Printf("RESP2_READY port=%d\n", actualPort)

	for !stop.Load() {
		conn, aerr := ln.Accept()
		if aerr != nil {
			break
		}
		wg.Add(1)
		go handleClient(conn, ln)
	}
	wg.Wait()
	fmt.Printf("RESP2_DONE open_sockets=0\n")
}
