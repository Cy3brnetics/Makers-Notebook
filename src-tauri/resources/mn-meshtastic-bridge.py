#!/usr/bin/env python3
"""Maker's Notebook ⇄ Meshtastic bridge.

Runs as a separate program using the official `meshtastic` Python package
(pip install meshtastic). Prints one JSON object per line on stdout and reads
one JSON command per line on stdin:

  out: {"type":"ready","my_id":"!abcd1234"}  {"type":"node",...}  {"type":"text",...}
       {"type":"position",...}  {"type":"telemetry",...}  {"type":"ack","id":N,"ok":true}
       {"type":"traceroute","to":"!..","route":["!..",...]}  {"type":"error","message":"..."}
  in:  {"cmd":"send","text":"hi","channel":0,"to":"^all"}   {"cmd":"nodes"}
       {"cmd":"traceroute","to":"!abcd1234","hops":5}       {"cmd":"quit"}
"""
import argparse
import json
import sys
import threading


def out(obj):
    sys.stdout.write(json.dumps(obj, default=str) + "\n")
    sys.stdout.flush()


def node_obj(n):
    u = n.get("user", {}) or {}
    p = n.get("position", {}) or {}
    m = n.get("deviceMetrics", {}) or {}
    return {
        "type": "node",
        "id": u.get("id") or n.get("num"),
        "long_name": u.get("longName", ""),
        "short_name": u.get("shortName", ""),
        "hw": u.get("hwModel", ""),
        "snr": n.get("snr"),
        "hops": n.get("hopsAway"),
        "last_heard": n.get("lastHeard"),
        "battery": m.get("batteryLevel"),
        "voltage": m.get("voltage"),
        "lat": p.get("latitude"),
        "lon": p.get("longitude"),
        "alt": p.get("altitude"),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port")
    ap.add_argument("--host")
    a = ap.parse_args()
    try:
        from pubsub import pub
        import meshtastic.serial_interface
        import meshtastic.tcp_interface
    except ImportError:
        out({"type": "error", "message": "the meshtastic Python package is not installed (pip install meshtastic)"})
        return 2

    def on_receive(packet, interface):
        d = packet.get("decoded", {}) or {}
        port = d.get("portnum")
        base = {"from": packet.get("fromId") or packet.get("from"), "to": packet.get("toId") or packet.get("to"), "channel": packet.get("channel", 0),
                "snr": packet.get("rxSnr"), "rssi": packet.get("rxRssi"), "hops": (packet.get("hopStart") or 0) - (packet.get("hopLimit") or 0), "rx_time": packet.get("rxTime")}
        if port == "TEXT_MESSAGE_APP":
            out({"type": "text", "text": d.get("text", ""), **base})
        elif port == "POSITION_APP":
            p = d.get("position", {}) or {}
            out({"type": "position", "lat": p.get("latitude"), "lon": p.get("longitude"), "alt": p.get("altitude"), **base})
        elif port == "TELEMETRY_APP":
            t = d.get("telemetry", {}) or {}
            out({"type": "telemetry", "device": t.get("deviceMetrics"), "environment": t.get("environmentMetrics"), **base})
        elif port == "ROUTING_APP":
            r = d.get("routing", {}) or {}
            out({"type": "ack", "id": d.get("requestId"), "ok": r.get("errorReason", "NONE") == "NONE", "reason": r.get("errorReason")})
        elif port == "TRACEROUTE_APP":
            r = d.get("traceroute", {}) or {}
            out({"type": "traceroute", "to": base["from"], "route": [f"!{x:08x}" if isinstance(x, int) else x for x in r.get("route", [])]})

    pub.subscribe(on_receive, "meshtastic.receive")
    try:
        iface = meshtastic.tcp_interface.TCPInterface(hostname=a.host) if a.host else meshtastic.serial_interface.SerialInterface(devPath=a.port)
    except Exception as e:  # noqa: BLE001
        out({"type": "error", "message": f"could not open the node: {e}"})
        return 1
    my = iface.getMyNodeInfo() or {}
    out({"type": "ready", "my_id": (my.get("user") or {}).get("id"), "channels": [c.settings.name or f"ch{c.index}" for c in (iface.localNode.channels or []) if c.role]})
    for n in (iface.nodes or {}).values():
        out(node_obj(n))

    def commands():
        for line in sys.stdin:
            try:
                c = json.loads(line)
            except ValueError:
                continue
            try:
                if c.get("cmd") == "send":
                    p = iface.sendText(c["text"][:228], destinationId=c.get("to", "^all"), wantAck=True, channelIndex=int(c.get("channel", 0)))
                    out({"type": "sent", "id": getattr(p, "id", None), "text": c["text"], "to": c.get("to", "^all"), "channel": c.get("channel", 0)})
                elif c.get("cmd") == "nodes":
                    for n in (iface.nodes or {}).values():
                        out(node_obj(n))
                elif c.get("cmd") == "traceroute":
                    threading.Thread(target=lambda: iface.sendTraceRoute(c["to"], int(c.get("hops", 5))), daemon=True).start()
                elif c.get("cmd") == "quit":
                    break
            except Exception as e:  # noqa: BLE001
                out({"type": "error", "message": str(e)})
        iface.close()

    commands()
    return 0


if __name__ == "__main__":
    sys.exit(main())
