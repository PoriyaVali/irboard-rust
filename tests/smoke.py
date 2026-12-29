"""Run after cargo build, from the project root. No network outside localhost."""
import http.client
import http.server
import json
import os
import re
import subprocess
import threading
import unittest


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(422)
        self.send_header("Set-Cookie", "a=1")
        self.send_header("Set-Cookie", "b=2")
        self.end_headers()
        self.wfile.write(json.dumps([self.path, self.headers["Authorization"],
                                     self.headers["X-Forwarded-For"], body.decode()]).encode())


class Smoke(unittest.TestCase):
    def start(self, **extra):
        env = {k:v for k,v in os.environ.items() if not k.startswith("IRBOARD_")}
        p = subprocess.Popen([os.getenv("BIN", "./target/debug/irboard-rust")],
                             env=dict(env, IRBOARD_LISTEN="127.0.0.1:0", **extra),
                             stderr=subprocess.PIPE, text=True)
        self.addCleanup(p.stderr.close)
        self.addCleanup(p.wait, 5)
        self.addCleanup(p.terminate)
        self.port = int(p.stderr.readline().split()[2].split(":")[1])

    def request(self, path, method="GET", body=None, headers=None, status=200):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        self.addCleanup(c.close)
        c.request(method, path, body, headers or {})
        response = c.getresponse()
        self.assertEqual(response.status, status, path)
        return response.headers, response.read()

    def test_native(self):
        self.start()
        page = self.request("/")[1]
        assets = re.findall(rb'(?:src|href)="(/theme/[^"]+)"', page)
        self.assertGreater(len(assets), 10)
        for path in assets:
            self.assertTrue(self.request(path.decode())[1])
        for route, key in [("config","data"), ("appConfig","settings")]:
            payload = self.request("/api/v1/guest/comm/" + route)[1]
            self.assertTrue(json.loads(payload)[key])
        self.request("/api/v1/user/info", status=503)
        self.request("/assets/%2e%2e/index.php", status=404)

    def test_backend(self):
        server = http.server.HTTPServer(("127.0.0.1",0), Fixture)
        self.addCleanup(server.server_close)
        threading.Thread(target=server.serve_forever,daemon=True).start()
        self.addCleanup(server.shutdown)
        self.start(IRBOARD_BACKEND="127.0.0.1:%d" % server.server_port)
        path = "/payment/notify/test/id?a=one%20two"
        headers, data = self.request(path,"POST","payload",{"Authorization":"Bearer test",
                                     "X-Forwarded-For":"203.0.113.1"},422)
        self.assertEqual(headers.get_all("Set-Cookie"), ["a=1","b=2"])
        self.assertEqual(json.loads(data), [path,"Bearer test","127.0.0.1","payload"])


if __name__ == "__main__":
    unittest.main()
