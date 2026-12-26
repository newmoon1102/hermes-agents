from src.tax import calculate_tax


def test_standard():
    assert calculate_tax(1000) == 100
