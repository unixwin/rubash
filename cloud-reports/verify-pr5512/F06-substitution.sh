trap 'echo P' EXIT
saved=$(trap 'new' INT; trap -p)
printf '<%s>\n' "$saved"
trap -p
