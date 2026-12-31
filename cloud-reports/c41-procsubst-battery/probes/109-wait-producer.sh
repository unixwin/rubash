cat <(printf torn; exit 19)
wait "$!"
