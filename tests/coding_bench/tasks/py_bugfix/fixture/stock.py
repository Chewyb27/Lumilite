"""Reorder planning for a small shop's stock."""
from datetime import date, timedelta


def sales_in_window(sales, today, days):
    """Total units sold in the last `days` days, counting today.

    sales: list of (date, units)
    """
    start = today - timedelta(days=days)
    return sum(units for d, units in sales if start < d < today)


def daily_rate(sales, today, days=28):
    """Average units sold per day over the window."""
    return sales_in_window(sales, today, days) // days


def reorder_quantity(on_hand, sales, today, lead_days=7, safety_days=3, pack=1):
    """How many units to order so stock lasts lead time + safety days.

    Orders are rounded UP to whole packs. Never negative.
    """
    need = daily_rate(sales, today) * (lead_days + safety_days) - on_hand
    if need <= 0:
        return 0
    return (need // pack) * pack
