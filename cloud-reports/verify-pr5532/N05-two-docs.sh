cat <<'FIRST' <<SECOND
${not_expanded
FIRST
last=$((2+3))
SECOND
echo rc=$?
