"""usage: http_bench.py <port> <label> <reps> <game> [impl]  -- median HTTP latency per endpoint"""
import http.client, json, statistics, sys, time
port, label, reps, game = int(sys.argv[1]), sys.argv[2], int(sys.argv[3]), sys.argv[4]
impl = sys.argv[5] if len(sys.argv) > 5 else None
mid = json.load(open(sys.argv[6])) ["mid_year"] if len(sys.argv) > 6 else 2241
suffix = f"&impl={impl}" if impl else ""
paths = [
    ("graph compute (nocache)", f"/api/graph/{game}?nocache=1{suffix}"),
    ("graph cached", f"/api/graph/{game}?x=1{suffix}"),
    ("ledger page notable", f"/api/ledger/{game}?level=notable&mode=page{suffix}"),
    ("ledger page everything", f"/api/ledger/{game}?level=everything&mode=page{suffix}"),
    ("ledger year everything", f"/api/ledger/{game}?level=everything&mode=year&year={mid}{suffix}"),
    ("ledger all everything", f"/api/ledger/{game}?level=everything&mode=all{suffix}"),
]
c = http.client.HTTPConnection("127.0.0.1", port)
for name, p in paths:
    ts = []; size = 0
    for i in range(reps + 1):
        t = time.perf_counter(); c.request("GET", p); r = c.getresponse(); b = r.read(); dt = (time.perf_counter() - t) * 1000
        assert r.status == 200, (p, r.status, b[:200])
        if i: ts.append(dt)
        size = len(b)
    # conditional request
    print(json.dumps(dict(label=f"{label} http {name}", median_ms=round(statistics.median(ts), 2), min_ms=round(min(ts), 2), bytes=size)))
c.request("GET", paths[1][1]); r = c.getresponse(); r.read(); et = r.getheader("ETag")
ts = []
for i in range(reps):
    t = time.perf_counter(); c.request("GET", paths[1][1], headers={"If-None-Match": et}); r = c.getresponse(); r.read(); ts.append((time.perf_counter() - t) * 1000)
print(json.dumps(dict(label=f"{label} http graph 304 (etag)", median_ms=round(statistics.median(ts), 2), status=r.status)))
