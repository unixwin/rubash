name=abc
cat <<E
${#name:-fallback
E
echo rc=$?
