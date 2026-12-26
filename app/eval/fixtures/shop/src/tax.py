"""Tax rules."""

STANDARD_RATE = 0.10


def calculate_tax(amount, rate=STANDARD_RATE):
    return round(amount * rate)
