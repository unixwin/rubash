idx=(0)
items=(ok)
cat <<E
${items[idx[0]]:-missing
E
echo rc=$?
