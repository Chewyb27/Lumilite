from datetime import date, timedelta
import stock

T = date(2026, 3, 1)


def test_window_exact():
    sales = [(T, 3), (T - timedelta(days=6), 4), (T - timedelta(days=7), 100), (T + timedelta(days=1), 50)]
    assert stock.sales_in_window(sales, T, 7) == 7


def test_rate_fraction():
    sales = [(T - timedelta(days=i), 1) for i in range(7)]
    assert abs(stock.daily_rate(sales, T, days=28) - 0.25) < 1e-9


def test_fractional_need_rounds_up():
    sales = [(T - timedelta(days=i), 1) for i in range(14)]  # 0.5/day -> need 5 - 0 = 5.0 -> pack 4 -> 8
    assert stock.reorder_quantity(0, sales, T, pack=4) == 8


def test_exact_pack_not_inflated():
    sales = [(T - timedelta(days=i), 3) for i in range(28)]  # 3/day * 10 = 30 - 6 = 24, pack 6 -> 24
    assert stock.reorder_quantity(6, sales, T, pack=6) == 24


def test_result_is_int():
    sales = [(T - timedelta(days=i), 1) for i in range(14)]
    assert isinstance(stock.reorder_quantity(0, sales, T, pack=1), int)
