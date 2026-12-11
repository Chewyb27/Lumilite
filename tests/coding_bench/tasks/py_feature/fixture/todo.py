"""A tiny to-do list on the command line.

    python todo.py add "buy milk"
    python todo.py list
    python todo.py done 2

The list lives in todo.json next to this file (or the path in the TODO_FILE environment variable).
"""
import argparse
import sys

import storage


def cmd_add(args):
    items = storage.load()
    items.append({"text": args.text, "done": False})
    storage.save(items)
    print(f"Added #{len(items)}: {args.text}")


def cmd_list(args):
    items = storage.load()
    shown = [(i, it) for i, it in enumerate(items, 1) if args.all or not it["done"]]
    if not shown:
        print("Nothing to do.")
        return
    for i, it in shown:
        mark = "x" if it["done"] else " "
        print(f"{i:>3}. [{mark}] {it['text']}")


def cmd_done(args):
    items = storage.load()
    if not 1 <= args.number <= len(items):
        print(f"No item #{args.number}.", file=sys.stderr)
        return 1
    items[args.number - 1]["done"] = True
    storage.save(items)
    print(f"Done: {items[args.number - 1]['text']}")


def main(argv=None):
    p = argparse.ArgumentParser(prog="todo")
    sub = p.add_subparsers(dest="cmd", required=True)
    a = sub.add_parser("add")
    a.add_argument("text")
    a.set_defaults(fn=cmd_add)
    l = sub.add_parser("list")
    l.add_argument("--all", action="store_true")
    l.set_defaults(fn=cmd_list)
    d = sub.add_parser("done")
    d.add_argument("number", type=int)
    d.set_defaults(fn=cmd_done)
    args = p.parse_args(argv)
    return args.fn(args) or 0


if __name__ == "__main__":
    sys.exit(main())
