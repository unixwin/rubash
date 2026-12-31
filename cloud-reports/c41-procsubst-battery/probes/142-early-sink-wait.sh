printf 'post\n' > >(read item; exit 26)
wait "$!"
