"""Accept the local sample plug-in's JPEGs and save them in a new directory."""

import argparse
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import tempfile


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        size = self.headers.get("Content-Length", "")
        if self.path != "/upload" or self.headers.get_content_type() != "image/jpeg":
            self.send_error(404)
            return
        if not size.isascii() or not size.isdecimal() or len(size) > 8 or not 2 <= int(size) <= 32 * 1024 * 1024:
            self.send_error(413)
            return
        self.connection.settimeout(10)
        data = self.rfile.read(int(size))
        if len(data) != int(size) or not data.startswith(b"\xff\xd8"):
            self.send_error(400)
            return
        with tempfile.NamedTemporaryFile(dir=self.server.output, suffix=".jpg", delete=False) as output:
            output.write(data)
        self.send_response(201)
        self.end_headers()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory for received JPEGs")
    args = parser.parse_args()
    with HTTPServer(("127.0.0.1", 8765), Receiver) as server:
        args.output.mkdir()
        server.output = args.output
        print(f"Receiving JPEGs at http://127.0.0.1:8765/upload into {args.output}", flush=True)
        server.serve_forever()
