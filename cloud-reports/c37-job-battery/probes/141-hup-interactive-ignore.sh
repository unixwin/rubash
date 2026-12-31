{ tick watch & } 2>/dev/null
tick ready
trap "" HUP
kill -HUP $$
exit 8
