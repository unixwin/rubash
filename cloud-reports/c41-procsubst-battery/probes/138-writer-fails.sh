(printf 'ore\n'; exit 24) > >(read x; printf 'mine=%s' "$x")
echo "writer=$?" >&2
