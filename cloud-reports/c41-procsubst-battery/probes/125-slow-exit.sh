cat <(sleep .02; printf dew; exit 42)
wait "$!"
