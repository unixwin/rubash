cat <(exec 7< <(printf 'bud\n'); read -u 7 x; printf 'leaf/%s' "$x")
