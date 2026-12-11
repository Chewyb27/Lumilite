"""Networking."""


def handshake(packet):
    """True when the client's protocol version is one the server speaks."""
    return packet.get("version") == 3
