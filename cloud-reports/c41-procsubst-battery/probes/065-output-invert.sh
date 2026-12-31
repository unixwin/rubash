{ echo A; echo B >&2; } 2>&1 > >(tr A Z >&2)
