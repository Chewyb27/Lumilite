"""Server settings."""
TICK_RATE = 20
MAX_PLAYERS = 64
SAVE_EVERY_TICKS = 6000
# Items whose data doesn't say how durable they are start at this.
DEFAULT_DURABILITY = 100
# Client protocol versions the server talks to.
SUPPORTED_VERSIONS = (3, 4)
LOG_PATH = "logs/server.log"
