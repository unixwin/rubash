echo before
{ cat; } <<E
${x
E
echo rc=$?
echo after
