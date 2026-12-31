set -e
cat <(printf first; false; printf last)
echo kept
