SECONDS=17
RANDOM=123
printf 'set=[%s][%s]\n' "${!SECONDS*}" "${!RANDOM*}"
unset SECONDS RANDOM
printf 'unset=[%s][%s]\n' "${!SECONDS*}" "${!RANDOM*}"
SECONDS=7 RANDOM=8
printf 'plain=[%s][%s]\n' "${!SECONDS*}" "${!RANDOM*}"
