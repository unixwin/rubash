# Use element append on a populated index and an absent index
typeset -a book=(aa bb)
book[1]+=!
book[6]+=z
printf '<%s>\n' "${book[@]}"
