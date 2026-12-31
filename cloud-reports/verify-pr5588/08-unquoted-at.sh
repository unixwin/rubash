RANDOM_Z=user
set -- ${!RANDOM@} ${!SRANDOM@}
printf '%d\n' "$#"
printf '<%s>\n' "$@"
