x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  if (( i == 2 )); then break; fi
  v=$(
    case "$x$1" in
      a*)
        (
          (
            x+=z
            printf '%s\0' "82:$x:$i:$j"
            echo "err:$x" >&2
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
  echo "iter:$?:$i"
done
