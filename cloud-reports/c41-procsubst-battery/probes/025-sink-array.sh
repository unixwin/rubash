printf 'robin\nwren\n' > >(mapfile -t birds; printf '%s\n' "${birds[1]}" "${birds[0]}")
