#!/usr/bin/env python3
"""Hand chat-delivery.ts one plan and save what it measures."""
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

plan, output = json.dumps(json.loads(sys.argv[1])).encode(), sys.argv[2]
state = {"plan": plan, "complete": False}


class Handler(BaseHTTPRequestHandler):
    def reply(self, status, body=b""):
        self.send_response(status)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        body, state["plan"] = state["plan"], None
        self.reply(200 if body else 204, body or b"")

    def do_POST(self):
        result = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with open(output, "w") as file:
            json.dump(result, file, indent=1)
        state["complete"] = result["complete"]
        self.reply(204)

    def log_message(self, *_):
        pass


server = HTTPServer(("127.0.0.1", 18431), Handler)
while not state["complete"]:
    server.handle_request()
result = json.load(open(output))
print(json.dumps(result.get("error") or result["summary"], indent=1))
