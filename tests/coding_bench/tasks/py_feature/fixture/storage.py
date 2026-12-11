import json
import os

DEFAULT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "todo.json")


def path():
    return os.environ.get("TODO_FILE", DEFAULT)


def load():
    try:
        with open(path(), encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return []


def save(items):
    with open(path(), "w", encoding="utf-8") as f:
        json.dump(items, f, indent=2)
