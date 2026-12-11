"""The world: zones and the tick loop."""
import logging

from . import config, inventory

log = logging.getLogger("world")


class World:
    def __init__(self):
        self.zones = {}
        self.tick = 0
        self.items = {}

    def start(self):
        try:
            self.items = inventory.load_all()
        except Exception as e:  # keep the server up; zones without items still work
            log.error("failed to load items: %r", e)
            self.items = {}
        log.info("world started with %d items", len(self.items))

    def step(self):
        self.tick += 1
        if self.tick % config.SAVE_EVERY_TICKS == 0:
            log.info("autosave at tick %d", self.tick)
