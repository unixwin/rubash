cat <(printf 'bark\n'; exec 1>&-; sleep .04; exit 13)
wait "$!"
