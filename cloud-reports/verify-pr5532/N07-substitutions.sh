cat <<E
$(printf '%s' abc) $((6*7))
E
echo rc=$?
