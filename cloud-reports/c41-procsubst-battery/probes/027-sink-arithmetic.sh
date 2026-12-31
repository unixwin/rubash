printf '4 8\n' > >(read a b; if ((a<b)); then echo "$((a*b))"; fi)
