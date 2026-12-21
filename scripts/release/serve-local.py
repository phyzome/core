#!/usr/bin/env python3
"""Serve a folder on 127.0.0.1 at a free port, for the release workflow's
install check. Standard library only.

  python3 -I scripts/release/serve-local.py DIR PORT_FILE

Writes the port to PORT_FILE once the server listens, then serves until it is
killed. Binds only 127.0.0.1: nothing outside the machine can reach it.
"""

import functools
import http.server
import os
import sys


def main():
    args = sys.argv[1:]
    if len(args) != 2:
        sys.exit("usage: serve-local.py DIR PORT_FILE")
    root, port_file = args
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=root)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    with open(port_file + ".tmp", "w") as f:
        f.write(f"{server.server_address[1]}\n")
    os.replace(port_file + ".tmp", port_file)
    server.serve_forever()


if __name__ == "__main__":
    main()
