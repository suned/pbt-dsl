// Virtualization probe (see README.md), Go build.
package main

import (
	"fmt"
	"io"
	"net"
	"os"
	"strconv"
	"time"
)

func main() {
	args := os.Args[1:]
	for i := 0; i < len(args); i++ {
		switch {
		case args[i] == "clock":
			t := time.Now()
			fmt.Printf("clock %d.%09d\n", t.Unix(), t.Nanosecond())
		case args[i] == "write" && i+2 < len(args):
			if err := os.WriteFile(args[i+1], []byte(args[i+2]), 0o644); err != nil {
				fmt.Printf("error write %s %v\n", args[i+1], err)
				os.Exit(1)
			}
			fmt.Printf("wrote %s\n", args[i+1])
			i += 2
		case args[i] == "rm" && i+1 < len(args):
			if err := os.Remove(args[i+1]); err != nil {
				fmt.Printf("error rm %s %v\n", args[i+1], err)
				os.Exit(1)
			}
			fmt.Printf("removed %s\n", args[i+1])
			i++
		case args[i] == "connect" && i+3 < len(args):
			connect(args[i+1], args[i+2], args[i+3])
			i += 3
		case args[i] == "alloc" && i+1 < len(args):
			mb, _ := strconv.Atoi(args[i+1])
			buf := make([]byte, mb<<20)
			for j := 0; j < len(buf); j += 4096 {
				buf[j] = 1
			}
			fmt.Printf("allocated %s\n", args[i+1])
			i++
		case args[i] == "serve" && i+1 < len(args):
			serve(args[i+1])
		default:
			fmt.Printf("error unknown action %s\n", args[i])
			os.Exit(2)
		}
	}
}

func connect(ip, port, msg string) {
	conn, err := net.DialTimeout("tcp", net.JoinHostPort(ip, port), 5*time.Second)
	if err != nil {
		fmt.Printf("error connect %s %s %v\n", ip, port, err)
		return
	}
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(5 * time.Second))
	conn.Write([]byte(msg))
	conn.(*net.TCPConn).CloseWrite()
	reply, _ := io.ReadAll(conn)
	fmt.Printf("reply %s %s %s\n", ip, port, reply)
}

func serve(port string) {
	ln, err := net.Listen("tcp", ":"+port)
	if err != nil {
		fmt.Printf("error serve %s %v\n", port, err)
		os.Exit(1)
	}
	fmt.Printf("listening on %s\n", port)
	for {
		c, err := ln.Accept()
		if err != nil {
			continue
		}
		go func() {
			defer c.Close()
			io.Copy(c, c)
		}()
	}
}
