x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  trap 'echo "DEBUG:$?:$x"' DEBUG
  (
    (
      (( $# == 0 )) && {
        v=$(
          case "$x" in
            a|b?)
              printf '%s\0' "95:$x" >&2
              echo "err:$x" >&2
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        )
        echo "sub:$?:$v"
      } || echo "fallback:$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
  trap - DEBUG
  if (( i == 2 )); then continue; fi
done
