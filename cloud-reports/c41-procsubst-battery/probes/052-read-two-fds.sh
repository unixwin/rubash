{ read -u 4 a; read -u 5 b; printf '%s:%s' "$a" "$b"; } 4< <(echo egg) 5< <(echo nest)
