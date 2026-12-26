from src.tax import calculate_tax


def checkout(items):
    subtotal = sum(price * qty for price, qty in items)
    return subtotal + calculate_tax(subtotal)
