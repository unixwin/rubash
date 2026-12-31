cat <(while IFS=: read -r l r; do printf '%s=%s\n' "$r" "$l"; done <<'PAIRS'
north:5
east:3
PAIRS
)
