"""The local API server's port, once it is chosen (so events.py can skip our own loopback calls)."""

_port = 0


def set(port: int) -> None:   # noqa: A001 -- module-level accessor pair
    global _port
    _port = int(port)


def get() -> int:
    return _port
