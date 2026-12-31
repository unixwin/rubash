unset ref
cat <<E
${!ref:-fallback
E
echo rc=$?
