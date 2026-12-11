"""Damage and hits."""
import random


def damage(attacker_level, weapon):
    base = 4 + attacker_level * 1.5
    if weapon is None:
        return base
    if not weapon.wear():
        return base * 0.5
    return base * (1.0 + weapon.weight * 0.1)


def roll_hit(accuracy):
    return random.random() < accuracy
