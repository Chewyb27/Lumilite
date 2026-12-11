"""Item definitions and player inventories."""
import json
import os

from . import config

DATA = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "data", "items.json")


class Item:
    def __init__(self, item_id, name, kind, weight, durability):
        self.id = item_id
        self.name = name
        self.kind = kind
        self.weight = weight
        self.durability = durability
        self.max_durability = durability

    def wear(self, amount=1):
        self.durability = max(0, self.durability - amount)
        return self.durability > 0


def make_item(entry):
    return Item(entry["id"], entry["name"], entry["kind"], float(entry.get("weight", 1.0)), int(entry["durability"]))


def load_all(path=DATA):
    with open(path, encoding="utf-8") as f:
        entries = json.load(f)
    return {e["id"]: make_item(e) for e in entries}


class Inventory:
    def __init__(self, capacity=30.0):
        self.capacity = capacity
        self.items = []

    def weight(self):
        return sum(i.weight for i in self.items)

    def add(self, item):
        if self.weight() + item.weight > self.capacity:
            return False
        self.items.append(item)
        return True
