items=(a b)
cat <<E
${items[1]:-fallback
E
echo rc=$?
