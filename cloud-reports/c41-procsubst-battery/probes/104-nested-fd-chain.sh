printf 'ibis\n' > >(read w; cat <(printf '%s?' "$w") > >(tr i I))
