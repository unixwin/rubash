name=abc
cat <<E
${missing:-${name^^}}
E
echo rc=$?
