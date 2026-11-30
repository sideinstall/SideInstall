//go:build js

// Added for Sideinstall Web: raw-ish probes through the node's gVisor stack
// (ICMP echo with a hop limit, UDP probes that report ICMP errors, for ping
// and traceroute) and a structured peer list.

package network

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"net/netip"
	"reflect"
	"sort"
	"time"
	"unsafe"

	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv4"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv6"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/icmp"
	"gvisor.dev/gvisor/pkg/tcpip/transport/udp"
	"gvisor.dev/gvisor/pkg/waiter"
)

// ProbeResult is what one ICMP echo or UDP probe found.
type ProbeResult struct {
	// Kind is "reply" (an echo reply, or data back on UDP), "time_exceeded"
	// (a router on the way dropped it: the hop limit ran out),
	// "port_unreachable" (the destination answered that nothing listens:
	// it was reached), "unreachable" (another ICMP destination-unreachable),
	// or "timeout".
	Kind string `json:"kind"`
	// From is who answered: the destination, or the router that sent the
	// ICMP error. Empty on a timeout.
	From  string  `json:"from"`
	RttMs float64 `json:"rttMs"`
	// ICMPType and ICMPCode of the error, for time_exceeded and unreachable.
	ICMPType int `json:"icmpType"`
	ICMPCode int `json:"icmpCode"`
}

// gvisorStack is the netstack's gVisor stack. tailscale's netstack.Impl
// keeps it in an unexported field (ipstack); read it by reflection rather
// than fork tailscale. Checked against tailscale.com v1.102.3: a later
// version that renames the field makes this fail loudly, not misbehave.
func (n *Network) gvisorStack() (*stack.Stack, error) {
	if n.stack == nil {
		return nil, errors.New("netstack not running")
	}
	f := reflect.ValueOf(n.stack).Elem().FieldByName("ipstack")
	if !f.IsValid() || f.Type() != reflect.TypeOf((*stack.Stack)(nil)) || f.IsNil() {
		return nil, errors.New("this tailscale version has no netstack ipstack field")
	}
	return (*stack.Stack)(unsafe.Pointer(f.Pointer())), nil
}

func protocols(dst netip.Addr, transport4, transport6 tcpip.TransportProtocolNumber) (tcpip.NetworkProtocolNumber, tcpip.TransportProtocolNumber, bool) {
	if dst.Is4() || dst.Is4In6() {
		return ipv4.ProtocolNumber, transport4, false
	}
	return ipv6.ProtocolNumber, transport6, true
}

func setHopLimit(ep tcpip.Endpoint, v6 bool, ttl int) error {
	if ttl <= 0 {
		return nil
	}
	opt := tcpip.IPv4TTLOption
	if v6 {
		opt = tcpip.IPv6HopLimitOption
	}
	if terr := ep.SetSockOptInt(opt, ttl); terr != nil {
		return fmt.Errorf("hop limit %d: %v", ttl, terr)
	}
	return nil
}

func fullAddress(ap netip.AddrPort) tcpip.FullAddress {
	return tcpip.FullAddress{Addr: tcpip.AddrFromSlice(ap.Addr().Unmap().AsSlice()), Port: ap.Port()}
}

func addrString(a tcpip.Address) string {
	if a.Len() == 0 {
		return ""
	}
	if ip, ok := netip.AddrFromSlice(a.AsSlice()); ok {
		return ip.Unmap().String()
	}
	return a.String()
}

func millis(d time.Duration) float64 { return float64(d.Microseconds()) / 1000 }

// ICMPEcho sends one ICMP echo request to dst with the given hop limit (0 =
// default) and waits for the reply. gVisor's ICMP sockets get no ICMP
// errors, so a hop limit that runs out shows as a timeout: use UDPProbe for
// traceroute.
func (n *Network) ICMPEcho(ctx context.Context, dst netip.Addr, ttl int, timeout time.Duration, seq uint16) (*ProbeResult, error) {
	s, err := n.gvisorStack()
	if err != nil {
		return nil, err
	}
	netProto, transProto, v6 := protocols(dst, icmp.ProtocolNumber4, icmp.ProtocolNumber6)
	var wq waiter.Queue
	ep, terr := s.NewEndpoint(transProto, netProto, &wq)
	if terr != nil {
		return nil, fmt.Errorf("ICMP socket: %v", terr)
	}
	defer ep.Close()
	if err := setHopLimit(ep, v6, ttl); err != nil {
		return nil, err
	}
	if terr := ep.Connect(fullAddress(netip.AddrPortFrom(dst, 0))); terr != nil {
		return nil, fmt.Errorf("connect %v: %v", dst, terr)
	}

	payload := []byte("sideinstall-web")
	var msg []byte
	if v6 {
		h := header.ICMPv6(make([]byte, header.ICMPv6EchoMinimumSize+len(payload)))
		h.SetType(header.ICMPv6EchoRequest)
		h.SetSequence(seq)
		copy(h[header.ICMPv6EchoMinimumSize:], payload)
		msg = h
	} else {
		h := header.ICMPv4(make([]byte, header.ICMPv4MinimumSize+len(payload)))
		h.SetType(header.ICMPv4Echo)
		h.SetSequence(seq)
		copy(h[header.ICMPv4MinimumSize:], payload)
		msg = h
	}

	entry, ready := waiter.NewChannelEntry(waiter.ReadableEvents)
	wq.EventRegister(&entry)
	defer wq.EventUnregister(&entry)
	start := time.Now()
	if _, terr := ep.Write(bytes.NewReader(msg), tcpip.WriteOptions{}); terr != nil {
		return nil, fmt.Errorf("send to %v: %v", dst, terr)
	}
	deadline := time.NewTimer(timeout)
	defer deadline.Stop()
	for {
		var buf bytes.Buffer
		res, terr := ep.Read(&buf, tcpip.ReadOptions{NeedRemoteAddr: true})
		if terr == nil {
			return &ProbeResult{Kind: "reply", From: addrString(res.RemoteAddr.Addr), RttMs: millis(time.Since(start))}, nil
		}
		if _, wouldBlock := terr.(*tcpip.ErrWouldBlock); !wouldBlock {
			return nil, fmt.Errorf("read: %v", terr)
		}
		select {
		case <-ready:
		case <-deadline.C:
			return &ProbeResult{Kind: "timeout"}, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
}

// UDPProbe sends one small UDP datagram to dst with the given hop limit and
// reports what came back: an ICMP time-exceeded from a router on the way, a
// port-unreachable (or other unreachable) from the end, data, or nothing.
// The traceroute probe: raise the hop limit until the destination answers.
func (n *Network) UDPProbe(ctx context.Context, dst netip.AddrPort, ttl int, timeout time.Duration) (*ProbeResult, error) {
	s, err := n.gvisorStack()
	if err != nil {
		return nil, err
	}
	netProto, transProto, v6 := protocols(dst.Addr(), udp.ProtocolNumber, udp.ProtocolNumber)
	var wq waiter.Queue
	ep, terr := s.NewEndpoint(transProto, netProto, &wq)
	if terr != nil {
		return nil, fmt.Errorf("UDP socket: %v", terr)
	}
	defer ep.Close()
	if v6 {
		ep.SocketOptions().SetIPv6RecvError(true)
	} else {
		ep.SocketOptions().SetIPv4RecvError(true)
	}
	if err := setHopLimit(ep, v6, ttl); err != nil {
		return nil, err
	}
	if terr := ep.Connect(fullAddress(dst)); terr != nil {
		return nil, fmt.Errorf("connect %v: %v", dst, terr)
	}

	entry, ready := waiter.NewChannelEntry(waiter.ReadableEvents | waiter.EventErr)
	wq.EventRegister(&entry)
	defer wq.EventUnregister(&entry)
	start := time.Now()
	if _, terr := ep.Write(bytes.NewReader([]byte("sideinstall-web probe")), tcpip.WriteOptions{}); terr != nil {
		return nil, fmt.Errorf("send to %v: %v", dst, terr)
	}
	deadline := time.NewTimer(timeout)
	defer deadline.Stop()
	for {
		if se := ep.SocketOptions().DequeueErr(); se != nil {
			r := &ProbeResult{From: addrString(se.Offender.Addr), RttMs: millis(time.Since(start))}
			if se.Cause != nil {
				r.ICMPType, r.ICMPCode = int(se.Cause.Type()), int(se.Cause.Code())
			}
			r.Kind = classifyICMPError(v6, r.ICMPType, r.ICMPCode)
			return r, nil
		}
		var buf bytes.Buffer
		res, terr := ep.Read(&buf, tcpip.ReadOptions{NeedRemoteAddr: true})
		if terr == nil {
			return &ProbeResult{Kind: "reply", From: addrString(res.RemoteAddr.Addr), RttMs: millis(time.Since(start))}, nil
		}
		switch terr.(type) {
		case *tcpip.ErrWouldBlock:
		case *tcpip.ErrConnectionRefused:
			// The error queue normally says more; this is the plain form.
			return &ProbeResult{Kind: "port_unreachable", From: dst.Addr().String(), RttMs: millis(time.Since(start))}, nil
		default:
			return nil, fmt.Errorf("read: %v", terr)
		}
		select {
		case <-ready:
		case <-deadline.C:
			return &ProbeResult{Kind: "timeout"}, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
}

// classifyICMPError names an ICMP error by type and code (RFC 792, RFC 4443).
func classifyICMPError(v6 bool, typ, code int) string {
	if v6 {
		switch {
		case typ == int(header.ICMPv6TimeExceeded):
			return "time_exceeded"
		case typ == int(header.ICMPv6DstUnreachable) && code == int(header.ICMPv6PortUnreachable):
			return "port_unreachable"
		case typ == int(header.ICMPv6DstUnreachable):
			return "unreachable"
		}
		return "error"
	}
	switch {
	case typ == int(header.ICMPv4TimeExceeded):
		return "time_exceeded"
	case typ == int(header.ICMPv4DstUnreachable) && code == int(header.ICMPv4PortUnreachable):
		return "port_unreachable"
	case typ == int(header.ICMPv4DstUnreachable):
		return "unreachable"
	}
	return "error"
}

// PeerInfo is one tailnet peer, for the page's lists (instead of parsing
// `tailscale status` text).
type PeerInfo struct {
	ID             string   `json:"id"`
	HostName       string   `json:"hostName"`
	DNSName        string   `json:"dnsName"`
	OS             string   `json:"os"`
	IPs            []string `json:"ips"`
	PrimaryRoutes  []string `json:"primaryRoutes"`
	Online         bool     `json:"online"`
	Active         bool     `json:"active"`
	ExitNode       bool     `json:"exitNode"`
	ExitNodeOption bool     `json:"exitNodeOption"`
	// CurAddr is the direct endpoint in use, if any; Relay is the DERP region otherwise.
	CurAddr string `json:"curAddr"`
	Relay   string `json:"relay"`
}

// Peers lists the tailnet's other nodes, sorted by MagicDNS name.
func (n *Network) Peers() []PeerInfo {
	st := n.backend.Status()
	out := make([]PeerInfo, 0, len(st.Peer))
	for _, p := range st.Peer {
		info := PeerInfo{
			ID:             string(p.ID),
			HostName:       p.HostName,
			DNSName:        p.DNSName,
			OS:             p.OS,
			IPs:            []string{},
			PrimaryRoutes:  []string{},
			Online:         p.Online,
			Active:         p.Active,
			ExitNode:       p.ExitNode,
			ExitNodeOption: p.ExitNodeOption,
			CurAddr:        p.CurAddr,
			Relay:          p.Relay,
		}
		for _, ip := range p.TailscaleIPs {
			info.IPs = append(info.IPs, ip.String())
		}
		if p.PrimaryRoutes != nil {
			for i := 0; i < p.PrimaryRoutes.Len(); i++ {
				info.PrimaryRoutes = append(info.PrimaryRoutes, p.PrimaryRoutes.At(i).String())
			}
		}
		out = append(out, info)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].DNSName < out[j].DNSName })
	return out
}
