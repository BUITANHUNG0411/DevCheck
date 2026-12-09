"""Forward HTTPS CONNECT only to this provider's fixed upstream authorities."""

import asyncio
import ipaddress
import socket
import os
import sys

path, *authorities = sys.argv[1:]
assert all(authority.endswith(":443") for authority in authorities)
slots = 0


async def copy(reader, writer):
    while data := await reader.read(65536):
        writer.write(data)
        await writer.drain()
    if writer.can_write_eof():
        writer.write_eof()


async def dial(host):
    addresses = await asyncio.get_running_loop().getaddrinfo(
        host, 443, type=socket.SOCK_STREAM, proto=socket.IPPROTO_TCP
    )
    for family, _, _, _, address in addresses:
        ip = ipaddress.ip_address(address[0])
        if ip.is_global and not ip.is_multicast:
            try:
                return await asyncio.open_connection(str(ip), 443, family=family)
            except OSError:
                continue
    raise OSError("no public route for approved authority")


def sni(hello):
    """Validate ClientHello framing and extract its sole DNS server name."""
    def take(size):
        nonlocal hello
        if len(hello) < size:
            raise ValueError("truncated ClientHello")
        field, hello = hello[:size], hello[size:]
        return field

    def vector(width):
        return take(int.from_bytes(take(width), "big"))

    if take(2) != b"\x03\x03":
        raise ValueError("invalid ClientHello version")
    take(32)
    session, ciphers, compression = vector(1), vector(2), vector(1)
    if len(session) > 32 or not ciphers or len(ciphers) % 2 or 0 not in compression:
        raise ValueError("invalid ClientHello fields")
    extensions = vector(2)
    if hello:
        raise ValueError("unexpected ClientHello data")
    hello = extensions
    seen = set()
    name = None
    while hello:
        kind = take(2)
        data = vector(2)
        if kind in seen or kind == b"\xfe\x0d":  # ECH can conceal a different name.
            raise ValueError("duplicate or encrypted TLS extension")
        seen.add(kind)
        if kind == b"\0\0":
            if (len(data) < 6 or int.from_bytes(data[:2], "big") != len(data) - 2
                    or data[2] != 0 or int.from_bytes(data[3:5], "big") != len(data) - 5):
                raise ValueError("invalid server name list")
            name = data[5:]
    return name


async def client_hello(reader, hostname):
    wire = bytearray()
    handshake = bytearray()
    while len(wire) < 65536:
        header = await reader.readexactly(5)
        size = int.from_bytes(header[3:], "big")
        if (header[0] != 22 or header[1] != 3 or header[2] not in (1, 2, 3)
                or not 0 < size <= 16384 or len(wire) + size + 5 > 65536):
            raise ValueError("invalid TLS record")
        data = await reader.readexactly(size)
        wire.extend(header + data)
        handshake.extend(data)
        if len(handshake) >= 4:
            length = int.from_bytes(handshake[1:4], "big") + 4
            if handshake[0] != 1 or length > 65536 or len(handshake) > length:
                raise ValueError("invalid TLS handshake")
            if len(handshake) == length:
                if sni(bytes(handshake[4:])) != hostname.encode("ascii"):
                    raise ValueError("unapproved TLS server name")
                return wire
    raise ValueError("oversized TLS handshake")


def denied():
    # This file lives on the read-only side of the provider's chroot.
    with open("denied", "wb") as status:
        status.write(b"1")


async def connect(reader, writer):
    global slots
    if slots >= 16:
        denied()
        writer.close()
        return
    slots += 1
    upstream = None
    try:
        try:
            header = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=3)
            request = header.partition(b"\r\n")[0].split(b" ")
            if (len(request) != 3 or request[0] != b"CONNECT"
                    or request[2] not in (b"HTTP/1.0", b"HTTP/1.1")
                    or request[1].decode("ascii") not in authorities):
                raise ValueError("unapproved CONNECT authority")
        except (ValueError, EOFError, asyncio.LimitOverrunError, TimeoutError):
            denied()
            writer.write(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            await writer.drain()
            return
        host = request[1].decode("ascii").removesuffix(":443")
        writer.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        await writer.drain()
        try:
            hello = await asyncio.wait_for(client_hello(reader, host), timeout=5)
        except (ValueError, EOFError, TimeoutError):
            denied()
            return
        server, upstream = await asyncio.wait_for(dial(host), timeout=10)
        upstream.write(hello)
        await upstream.drain()
        tasks = [asyncio.create_task(copy(reader, upstream)), asyncio.create_task(copy(server, writer))]
        try:
            await asyncio.gather(*tasks)
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
    except (OSError, ValueError, EOFError, asyncio.LimitOverrunError):
        pass
    finally:
        slots -= 1
        writer.close()
        if upstream is not None:
            upstream.close()


async def main():
    server = await asyncio.start_unix_server(connect, path=path, limit=8192)
    print("READY", flush=True)
    loop = asyncio.get_running_loop()
    closed = loop.create_future()
    loop.add_reader(0, lambda: closed.done() or closed.set_result(None))
    async with server:
        await closed


if __name__ == "__main__":
    os.umask(0o077)
    asyncio.run(main())
