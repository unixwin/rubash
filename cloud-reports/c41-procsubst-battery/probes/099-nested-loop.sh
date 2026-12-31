cat <(while read -r n; do cat <(echo "$((n+2))"); done < <(printf '7\n5\n'))
