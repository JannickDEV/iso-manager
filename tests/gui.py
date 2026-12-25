"""Checks what unit tests cannot: that the program starts, and that the download window saves the right file.

Usage: python tests/gui.py <program> [<screenshot.png>]
Needs a desktop (or xvfb-run). The download window talks only to a small web server in this script.
"""
import http.server
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

NAME = "en-us_windows_test_x64_dvd_1234abcd.iso"
IMAGE = bytearray(40_000_000)
IMAGE[0x8001:0x8006] = b"CD001"
IMAGE = bytes(IMAGE)


def popup(path):
    # Another host name, because popups on the same site are opened in the visible window.
    return f"window.open(location.href.replace('127.0.0.1', 'localhost').replace(/[^/]*$/, '{path}'))"


PAGES = {
    "/direct": "setTimeout(() => location.href = '/iso', 800)",
    "/popup": f"setTimeout(() => {popup('iso')}, 800)",
    "/advert": "setTimeout(() => location.href = '/ad', 800)",
}


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, kind, body, name=None):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        if name:
            self.send_header("Content-Disposition", f'attachment; filename="{name}"')
        self.end_headers()
        try:
            for start in range(0, len(body), 1_000_000):
                self.wfile.write(body[start : start + 1_000_000])
                time.sleep(0.05)
        except OSError:
            pass  # cancelled

    def do_GET(self):
        if self.path in PAGES:
            self.answer("text/html", f"<h1>Test</h1><script>{PAGES[self.path]}</script>".encode())
        elif self.path == "/iso":
            self.answer("application/octet-stream", IMAGE, NAME)
        elif self.path == "/ad":
            self.answer("application/octet-stream", b"MZ" * 500, "setup.exe")
        else:
            self.send_error(404)


def download(program, port, page, folder, cancel):
    target = os.path.join(folder, "New.iso.isoupdate-part")
    command = [program, "--download-window", f"http://127.0.0.1:{port}/{page}", NAME, target]
    window = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    limit = threading.Timer(60, window.kill)
    limit.start()
    events = []
    for line in window.stdout:
        event = line.split()[0]
        if event not in events:
            events.append(event)
        if event == cancel and not window.stdin.closed:
            window.stdin.close()
    window.wait()
    limit.cancel()
    saved = os.path.exists(target) and open(target, "rb").read() == IMAGE
    return events, saved, os.listdir(folder)


def check_downloads(program):
    server = http.server.ThreadingHTTPServer(("", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    cases = [
        ("direct", "direct", None, lambda e, saved, left: "done" in e and saved and len(left) == 1),
        ("popup", "popup", None, lambda e, saved, left: "done" in e and saved and len(left) == 1),
        ("cancel", "direct", "progress", lambda e, saved, left: "done" not in e and not left),
        ("advert", "advert", "blocked", lambda e, saved, left: e == ["blocked"] and not left),
    ]
    good = True
    for name, page, cancel, expected in cases:
        with tempfile.TemporaryDirectory() as folder:
            result = download(program, server.server_port, page, folder, cancel)
        passed = expected(*result)
        good &= passed
        print("ok  " if passed else "FAIL", name, *result, flush=True)
    return good


def check_start(program, screenshot):
    with tempfile.TemporaryDirectory() as folder:
        image = bytearray(0x8800)
        image[0x8000:0x8006] = b"\x01CD001"
        image[0x8028:0x8048] = b"alpine-standard 3.20.1 x86_64".ljust(32)
        with open(os.path.join(folder, "Test image.iso"), "wb") as file:
            file.write(image)
        window = subprocess.Popen([program, folder], stderr=subprocess.PIPE, text=True, errors="replace")
        time.sleep(15)
        running = window.poll() is None
        if screenshot:
            tool = next((t for t in (["screencapture", "-x"], ["import", "-window", "root"]) if shutil.which(t[0])), None)
            if tool:
                subprocess.run([*tool, screenshot], check=False)
        window.kill()
        problem = window.communicate()[1].strip()
    if running:
        print("ok   start", flush=True)
    elif "OpenGL" in problem or "glutin" in problem.lower():
        # Virtual machines without a graphics driver, such as GitHub's Windows runners
        print("skip start, no usable OpenGL here:", problem, flush=True)
        return True
    else:
        print("FAIL start:", problem, flush=True)
    return running


if __name__ == "__main__":
    program = os.path.abspath(sys.argv[1])
    started = check_start(program, sys.argv[2] if len(sys.argv) > 2 else None)
    sys.exit(0 if check_downloads(program) and started else 1)
