"""Networking stubs."""
def handshake(packet):
    return packet.get("version") == 3
