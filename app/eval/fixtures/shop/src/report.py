from src.tax import calculate_tax


def tax_report(orders):
    return sum(calculate_tax(o) for o in orders)
