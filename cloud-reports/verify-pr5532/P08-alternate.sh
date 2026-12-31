x=present
cat <<E
prefix
${x:+${x}
suffix
E
echo rc=$?
