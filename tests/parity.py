#!/usr/bin/env python3
"""Black-box parity check: sends the same requests to a reference server (the
Rust ollama-mock-rs) and to this one, and compares status, content type and
body. Times, tool-call ids and the version are normalized first.

    tests/parity.py http://127.0.0.1:11436 http://127.0.0.1:11437

Run both servers with OLLAMA_MOCK_TOKEN_DELAY=0 and OLLAMA_MOCK_TOOL_DELAY=0.
Exits 1 if any case differs. Standard library only.
"""

import http.client
import json
import re
import socket
import sys
from pathlib import Path
from urllib.parse import urlparse

SCENARIOS = Path(__file__).resolve().parent.parent / "scenarios"
TIME = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{3}|\.\d{6}|\.\d{9})?Z$")
CALL_ID = re.compile(r"^toolcall-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")


def normalize(value, problems, where="$"):
    """Replaces times and tool-call ids with placeholders, after checking their
    format, so two runs can be compared."""
    if isinstance(value, dict):
        out = {}
        for key, item in value.items():
            path = f"{where}.{key}"
            if key in ("created_at", "timestamp") and isinstance(item, str):
                if not TIME.match(item):
                    problems.append(f"{path}: bad time {item!r}")
                out[key] = "<time>"
            elif key == "id" and isinstance(item, str) and item.startswith("toolcall-"):
                if not CALL_ID.match(item):
                    problems.append(f"{path}: bad tool call id {item!r}")
                out[key] = "<call-id>"
            elif key == "version" and where == "$":
                out[key] = "<version>"
            else:
                out[key] = normalize(item, problems, path)
        return out
    if isinstance(value, list):
        return [normalize(item, problems, f"{where}[{i}]") for i, item in enumerate(value)]
    return value


def request(base, method, path, body=None, headers=None, raw_body=None):
    url = urlparse(base)
    connection = http.client.HTTPConnection(url.hostname, url.port, timeout=30)
    data = raw_body if raw_body is not None else (None if body is None else body.encode())
    all_headers = {"Content-Type": "application/json"} if data is not None else {}
    all_headers.update(headers or {})
    connection.request(method, path, body=data, headers=all_headers)
    response = connection.getresponse()
    payload = response.read()
    result = {
        "status": response.status,
        "content-type": response.getheader("content-type"),
        "allow": response.getheader("allow"),
        "body": payload,
    }
    connection.close()
    return result


def decode(result, problems):
    """The body as JSON, or a list of JSON lines for NDJSON, normalized."""
    body = result["body"]
    if not body:
        return None
    text = body.decode("utf-8")
    if result["content-type"] == "application/x-ndjson":
        lines = [json.loads(line) for line in text.split("\n") if line.strip()]
        return normalize(lines, problems)
    try:
        return normalize(json.loads(text), problems)
    except json.JSONDecodeError:
        return text


def error_shape(decoded):
    """Error messages may be worded differently; only the shape must match."""
    if isinstance(decoded, dict) and set(decoded) == {"error"} and isinstance(decoded["error"], str):
        return {"error": "<message>"}
    return decoded


def raw_exchange(base, data, read_until_close=True):
    """Sends raw bytes and returns everything the server answers."""
    url = urlparse(base)
    with socket.create_connection((url.hostname, url.port), timeout=10) as sock:
        sock.sendall(data)
        chunks = []
        while True:
            try:
                chunk = sock.recv(65536)
            except socket.timeout:
                break
            if not chunk:
                break
            chunks.append(chunk)
            if not read_until_close:
                break
        return b"".join(chunks)


def cases():
    generate = json.loads((SCENARIOS / "generate-scenarios.json").read_text())["scenarios"]
    dialog = json.loads((SCENARIOS / "chat-dialog-scenarios.json").read_text())["scenarios"]
    tools = json.loads((SCENARIOS / "chat-scenarios.json").read_text())["scenarios"]
    m = "qwen3.5:2b"

    yield "version", "GET", "/api/version", None, {}
    yield "definitions", "GET", "/api/chat/tools/definitions", None, {}
    yield "head version", "HEAD", "/api/version", None, {}
    yield "unknown path", "GET", "/api/tags", None, {}
    yield "trailing slash", "GET", "/api/version/", None, {}
    yield "query string", "GET", "/api/version?x=1", None, {}
    yield "wrong method get", "GET", "/api/generate", None, {}
    yield "wrong method post", "POST", "/api/version", "{}", {}

    for scenario in generate + [{"prompt": "no such prompt"}]:
        for think in (False, True):
            for stream in (False, True):
                body = json.dumps({"model": m, "prompt": scenario["prompt"], "think": think, "stream": stream})
                yield f"generate {scenario['prompt'][:30]} think={think} stream={stream}", "POST", "/api/generate", body, {}
    prompt = generate[0]["prompt"]
    for name, body in [
        ("case and spaces", {"model": m, "prompt": "  " + prompt.upper() + " "}),
        ("stream default", {"model": m, "prompt": prompt}),
        ("nulls", {"model": m, "prompt": prompt, "think": None, "stream": None}),
        ("missing model", {"prompt": prompt}),
        ("blank model", {"model": " ", "prompt": prompt}),
        ("missing prompt", {"model": m}),
        ("blank prompt", {"model": m, "prompt": "  "}),
        ("unknown model", {"model": "gpt-4", "prompt": prompt, "stream": False}),
        ("tagless model", {"model": "QWEN3.5:2B", "prompt": prompt, "stream": False}),
        ("extra model", {"model": "hf.co/unsloth/Qwen3.5-2B-GGUF:Q4_K_M", "prompt": prompt, "stream": False}),
        ("wrong type stream", {"model": m, "prompt": prompt, "stream": "yes"}),
        ("wrong type prompt", {"model": m, "prompt": 5}),
        ("extra fields", {"model": m, "prompt": prompt, "stream": False, "options": {"temperature": 0}, "system": "x"}),
        ("unicode prompt", {"model": m, "prompt": "Zażółć gęślą jaźń 🦀", "stream": False}),
    ]:
        yield f"generate {name}", "POST", "/api/generate", json.dumps(body), {}
    for name, raw in [
        ("invalid json", "{not json"),
        ("empty body", ""),
        ("array body", "[1,2]"),
        ("trailing garbage", json.dumps({"model": m, "prompt": prompt}) + " x"),
    ]:
        yield f"generate {name}", "POST", "/api/generate", raw, {}
    yield "generate no content type", "POST", "/api/generate", json.dumps({"model": m, "prompt": prompt}), {"Content-Type": "text/plain"}
    yield "generate charset", "POST", "/api/generate", json.dumps({"model": m, "prompt": prompt, "stream": False}), {"Content-Type": "application/json; charset=utf-8"}
    yield "generate too large", "POST", "/api/generate", json.dumps({"model": m, "prompt": "x" * (2 * 1024 * 1024 + 10)}), {}

    for scenario in dialog + [{"prompt": "no such chat prompt"}]:
        for think in (False, True):
            for stream in (False, True):
                body = json.dumps({"model": m, "messages": [{"role": "user", "content": scenario["prompt"]}], "think": think, "stream": stream})
                yield f"chat {scenario['prompt'][:30]} think={think} stream={stream}", "POST", "/api/chat", body, {}
    chat_prompt = dialog[0]["prompt"]
    for name, body in [
        ("history fallback", {"messages": [{"role": "user", "content": chat_prompt}, {"role": "assistant", "content": "ok"}, {"role": "USER", "content": "And what else?"}], "stream": False}),
        ("no messages", {"model": m, "stream": False}),
        ("null messages", {"model": m, "messages": None, "tools": None, "stream": False}),
        ("message nulls", {"model": m, "messages": [{"role": None, "content": None}], "stream": False}),
        ("unknown model", {"model": "gpt-4", "messages": [], "stream": False}),
        ("bad messages", {"model": m, "messages": "hi"}),
        ("bad message", {"model": m, "messages": [3]}),
        ("tools switch", {"model": m, "messages": [{"role": "user", "content": tools[0]["prompt"]}], "tools": [{"type": "function"}], "stream": False}),
    ]:
        yield f"chat {name}", "POST", "/api/chat", json.dumps(body), {}

    products = {"products": [
        {"id": 7, "name": "iPhone 15", "price": 999.99, "stockQuantity": 3},
        {"id": 8, "name": "iPhone 15 Pro", "price": 1199.5, "stockQuantity": 0},
        {"id": 9, "name": "MacBook Air", "price": 1499.0},
        {"id": 10, "name": "Gaming Laptop", "price": 2499.99, "stockQuantity": 2},
    ]}
    unpriced = {"products": [{"id": 3, "name": "Lipstick"}, {"id": 4, "name": "Mascara"}]}
    snapshot = {"name": "iPhone 15", "price": 999.0, "stockQuantity": 12}
    results = {
        "list_products": [
            json.dumps(products), json.dumps(unpriced), json.dumps({"products": []}),
            json.dumps({"error": "Catalog is down."}), "not json", "[1]", "", None,
            json.dumps({"products": [{"id": "x", "name": "Odd"}]}),
            json.dumps({"products": [{"id": -4, "name": "Negative", "price": 0.005, "stockQuantity": 1.5}]}),
        ],
        "get_product_snapshot": [
            json.dumps(snapshot), json.dumps({"error": "Unknown product"}), json.dumps({"name": None}),
            json.dumps({"name": "Thing", "price": "cheap", "stockQuantity": "many"}),
        ],
    }
    for scenario in tools + [{"prompt": "no such tool prompt", "stages": []}]:
        user = {"role": "user", "content": scenario["prompt"]}
        for stream in (False, True):
            yield f"tools {scenario['prompt'][:30]} user stream={stream}", "POST", "/api/chat/tools", json.dumps({"model": m, "messages": [user], "stream": stream}), {}
        for list_result in results["list_products"]:
            turn = [user, {"role": "assistant", "content": ""}, {"role": "tool", "tool_name": "list_products", "content": list_result}]
            for stream in (False, True):
                yield f"tools {scenario['prompt'][:30]} list={str(list_result)[:20]} stream={stream}", "POST", "/api/chat/tools", json.dumps({"model": m, "messages": turn, "stream": stream}), {}
            for snapshot_result in results["get_product_snapshot"]:
                full = turn + [{"role": "assistant"}, {"role": "TOOL", "tool_name": "GET_PRODUCT_SNAPSHOT", "content": snapshot_result}]
                yield f"tools {scenario['prompt'][:30]} list={str(list_result)[:20]} snap={str(snapshot_result)[:20]}", "POST", "/api/chat/tools", json.dumps({"model": m, "messages": full, "stream": False}), {}
        weird = [user, {"role": "tool", "tool_name": "unknown_tool", "content": "{}"}]
        yield f"tools {scenario['prompt'][:30]} unknown tool", "POST", "/api/chat/tools", json.dumps({"model": m, "messages": weird, "stream": False}), {}
        system_last = [user, {"role": "system", "content": "hi"}]
        yield f"tools {scenario['prompt'][:30]} system last", "POST", "/api/chat/tools", json.dumps({"model": m, "messages": system_last, "stream": False}), {}


def compare(reference, candidate):
    failures = 0
    total = 0
    for name, method, path, body, headers in cases():
        total += 1
        problems = []
        try:
            expected = request(reference, method, path, body, headers)
            actual = request(candidate, method, path, body, headers)
        except Exception as error:  # noqa: BLE001 - report and go on
            print(f"FAIL {name}: {error!r}")
            failures += 1
            continue
        if expected["status"] != actual["status"]:
            problems.append(f"status {actual['status']} != {expected['status']}")
        if expected["content-type"] != actual["content-type"]:
            problems.append(f"content-type {actual['content-type']!r} != {expected['content-type']!r}")
        if expected["allow"] != actual["allow"]:
            problems.append(f"allow {actual['allow']!r} != {expected['allow']!r}")
        left = decode(expected, [])
        right = decode(actual, problems)
        if expected["status"] >= 400:
            left, right = error_shape(left), error_shape(right)
        if left != right:
            problems.append(f"body differs:\n    expected {json.dumps(left)[:600]}\n    actual   {json.dumps(right)[:600]}")
        if expected["status"] < 400 and expected["body"] and expected["content-type"] == "application/json":
            # Not only the same JSON: the same bytes, field order included.
            normalized_expected = re.sub(rb'"(created_at|timestamp)":"[^"]*"', b'"T"', expected["body"])
            normalized_actual = re.sub(rb'"(created_at|timestamp)":"[^"]*"', b'"T"', actual["body"])
            normalized_expected = re.sub(rb'toolcall-[0-9a-f-]+', b'ID', normalized_expected)
            normalized_actual = re.sub(rb'toolcall-[0-9a-f-]+', b'ID', normalized_actual)
            normalized_expected = re.sub(rb'"version":"[^"]*"', b'"V"', normalized_expected)
            normalized_actual = re.sub(rb'"version":"[^"]*"', b'"V"', normalized_actual)
            if normalized_expected != normalized_actual:
                problems.append(f"bytes differ:\n    expected {normalized_expected[:400]!r}\n    actual   {normalized_actual[:400]!r}")
        if problems:
            failures += 1
            print(f"FAIL {name} ({method} {path})")
            for problem in problems:
                print(f"    {problem}")
    return total, failures


def protocol_checks(candidate):
    """HTTP details checked on the candidate alone."""
    failures = 0
    body = json.dumps({"model": "qwen3.5:2b", "prompt": "x" * 3000, "stream": False}).encode()
    answer = raw_exchange(candidate, b"POST /api/generate HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n"
                          b"Expect: 100-continue\r\nConnection: close\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
    if not answer.startswith(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200"):
        print(f"FAIL expect-continue: {answer[:80]!r}")
        failures += 1
    chunked = b"POST /api/generate HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    payload = b'{"model":"qwen3.5:2b","prompt":"hello","stream":false}'
    chunked += b"%x\r\n" % 10 + payload[:10] + b"\r\n" + b"%x\r\n" % (len(payload) - 10) + payload[10:] + b"\r\n0\r\n\r\n"
    answer = raw_exchange(candidate, chunked)
    if not answer.startswith(b"HTTP/1.1 200"):
        print(f"FAIL chunked request: {answer[:80]!r}")
        failures += 1
    two = b"GET /api/version HTTP/1.1\r\nHost: x\r\n\r\nGET /api/version HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    answer = raw_exchange(candidate, two)
    if answer.count(b"HTTP/1.1 200 OK") != 2:
        print(f"FAIL pipelined keep-alive: {answer[:200]!r}")
        failures += 1
    answer = raw_exchange(candidate, b"GET /api/version HTTP/1.0\r\n\r\n")
    if not answer.startswith(b"HTTP/1.0 200") or b'"mockModel"' not in answer:
        print(f"FAIL http/1.0: {answer[:120]!r}")
        failures += 1
    stream10 = json.dumps({"model": "qwen3.5:2b", "prompt": "hello"}).encode()
    answer = raw_exchange(candidate, b"POST /api/generate HTTP/1.0\r\nContent-Type: application/json\r\nContent-Length: "
                          + str(len(stream10)).encode() + b"\r\n\r\n" + stream10)
    if b"transfer-encoding" in answer.lower() or not answer.rstrip().endswith(b"}"):
        print(f"FAIL http/1.0 stream: {answer[-120:]!r}")
        failures += 1
    answer = raw_exchange(candidate, b"BROKEN\r\n\r\n")
    if not answer.startswith(b"HTTP/1.1 400"):
        print(f"FAIL malformed request line: {answer[:80]!r}")
        failures += 1
    failures += stream_time_checks(candidate)
    return 6 + len(STREAMS), failures


# One streamed answer per endpoint, each with several lines.
STREAMS = [
    ("/api/generate", {"model": "qwen3.5:2b", "prompt": "Summarize the release plan", "think": True}),
    ("/api/chat", {"model": "qwen3.5:2b", "think": True,
                   "messages": [{"role": "user", "content": "Give me a quick status update on the Ollama mock"}]}),
    ("/api/chat/tools", {"model": "qwen3.5:2b", "messages": [
        {"role": "user", "content": "What iphones do we have available? Tell me the details about them"}]}),
]


def stream_time_checks(base):
    """Each line's created_at is when it was sent, so they never go back in time.

    The other checks normalize times, so a done line stamped when the stream
    began (before its tokens) would pass them.
    """
    failures = 0
    parsed = urlparse(base)
    for path, request in STREAMS:
        connection = http.client.HTTPConnection(parsed.hostname, parsed.port, timeout=30)
        connection.request("POST", path, json.dumps(request), {"Content-Type": "application/json"})
        lines = [json.loads(line) for line in connection.getresponse().read().splitlines() if line.strip()]
        connection.close()
        times = [line["created_at"] for line in lines]
        # RFC 3339 in UTC with up to 9 fraction digits: pad to compare as text.
        padded = [re.sub(r"(\.\d+)?Z$", lambda m: (m.group(1) or ".").ljust(10, "0") + "Z", t) for t in times]
        if len(lines) < 2 or not lines[-1].get("done") or padded != sorted(padded):
            print(f"FAIL created_at order in {path}: {len(times)} lines, second to last {times[-2:-1]}, last {times[-1:]}")
            failures += 1
    return failures


def main():
    if len(sys.argv) != 3:
        print(__doc__)
        return 2
    reference, candidate = sys.argv[1], sys.argv[2]
    total, failures = compare(reference, candidate)
    extra_total, extra_failures = protocol_checks(candidate)
    total += extra_total
    failures += extra_failures
    print(f"{total - failures}/{total} cases match")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
