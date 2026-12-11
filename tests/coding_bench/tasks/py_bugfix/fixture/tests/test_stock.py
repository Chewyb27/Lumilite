from datetime import date, timedelta
import stock

TODAY = date(2026, 12, 11)


def daily(units, days):
    return [(TODAY - timedelta(days=i), units) for i in range(days)]


def test_window_counts_today_and_edges():
    sales = daily(1, 40)
    assert stock.sales_in_window(sales, TODAY, 7) == 7


def test_rate_keeps_fractions():
    sales = daily(1, 14)  # 14 units in 28 days
    assert abs(stock.daily_rate(sales, TODAY) - 0.5) < 1e-9


def test_reorder_rounds_up_to_packs():
    sales = daily(2, 28)  # 2/day
    # need 2*10 - 5 = 15 -> packs of 6 -> 18
    assert stock.reorder_quantity(5, sales, TODAY, pack=6) == 18


def test_no_order_when_plenty():
    assert stock.reorder_quantity(500, daily(2, 28), TODAY) == 0
