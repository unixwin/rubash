printf 'axe\n' | tee >(tr a-z A-Z) >(rev >&2) >/dev/null
